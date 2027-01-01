//! PCL 风格的更新清单源
//!
//! 服务端在 `serverupdate.wrh6.qzz.io/simple_login` 吐一份这样的 JSON：
//!
//! ```json
//! {
//!   "code": 0,
//!   "data": {
//!     "version_name": "Releases",
//!     "version": "2.3.0",
//!     "sha256": "…",
//!     "release_note": "<summary>修了几个问题</summary>正文",
//!     "url": "https://…/simplelogin.exe"
//!   }
//! }
//! ```
//!
//! 客户端把它翻译成 shipup 的 Manifest，下载、校验、替换、重启还是走 shipup 那一套，
//! 只有清单来源变了。这份格式没有签名字段，所以清单本身不再验 Ed25519，
//! 靠 HTTPS + 包体 sha256 保证完整性；老的 `last.json` 继续留作备用端点。

use std::time::Duration;

use shipup::{Manifest, ReleaseProvider};

/// 发布模式下的清单地址
///
/// 也用于 debug 构建的「强制测试更新」：那片功能要打真端点才有意义，
/// 跟本地 localhost 那套调试服务器脱钩。
pub const PCL_URL_RELEASE: &str = "https://simplelogin.wrh6.qzz.io/simple_login";
/// 调试构建指本地，跟老清单的行为保持一致
pub const PCL_URL_DEBUG: &str = "http://localhost:8080/simple_login";

/// debug 构建里可以临时改写清单地址的环境变量（只做排查和强制测试用）
const ENV_MANIFEST_OVERRIDE: &str = "SIMPLELOGIN_UPDATE_URL";

/// 局域网镜像的默认清单地址，真身在 lib 侧（配置默认值用同一份）
///
/// 局域网里有这台机器时根本不需要出公网，检查更新和下载都快得多；
/// 所以它排在云端之前，只在它不通的时候才回落到云端。
pub const DEFAULT_LAN_UPDATE_URL: &str = simple_login::smp::DEFAULT_LAN_UPDATE_URL;

/// 运行时生效的局域网源：启动和设置页保存时写入，更新线程读
static LAN_MANIFEST: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();

fn lan_slot() -> &'static std::sync::Mutex<String> {
    LAN_MANIFEST.get_or_init(|| std::sync::Mutex::new(DEFAULT_LAN_UPDATE_URL.to_string()))
}

/// 写入用户配置的局域网更新源，空串表示不启用局域网优先
pub fn set_lan_manifest_url(url: &str) {
    if let Ok(mut slot) = lan_slot().lock() {
        *slot = url.trim().to_string();
    }
}

/// 当前生效的局域网清单地址；`None` 表示关闭局域网优先
///
/// 环境变量 `SIMPLELOGIN_LAN_UPDATE_URL` 优先级最高（设成空串可临时关闭），
/// 排查「为什么走了局域网」时很方便。
pub fn lan_manifest_url() -> Option<String> {
    if let Ok(value) = std::env::var("SIMPLELOGIN_LAN_UPDATE_URL") {
        let value = value.trim();
        return if value.is_empty() { None } else { Some(value.to_string()) };
    }
    let value = lan_slot().lock().ok()?.trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}

/// 强制使用某个下载地址（主源下载失败、准备回落到备用源时用）
static FORCED_DOWNLOAD_URL: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();
/// 清单里除主源之外还能用的地址，主源下载失败后由更新线程取走
static DOWNLOAD_FALLBACK: std::sync::OnceLock<std::sync::Mutex<Option<String>>> =
    std::sync::OnceLock::new();

fn forced_slot() -> &'static std::sync::Mutex<Option<String>> {
    FORCED_DOWNLOAD_URL.get_or_init(|| std::sync::Mutex::new(None))
}

fn fallback_slot() -> &'static std::sync::Mutex<Option<String>> {
    DOWNLOAD_FALLBACK.get_or_init(|| std::sync::Mutex::new(None))
}

/// 指定或清除强制的下载地址；`None` 表示恢复按清单里的地址走
pub fn force_download_url(url: Option<&str>) {
    if let Ok(mut slot) = forced_slot().lock() {
        *slot = url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
    }
}

fn current_forced_url() -> Option<String> {
    forced_slot().lock().ok().and_then(|slot| slot.clone())
}

fn set_download_fallback(url: Option<String>) {
    if let Ok(mut slot) = fallback_slot().lock() {
        *slot = url;
    }
}

/// 取走备用下载地址：主源下载失败后由更新线程调用，只生效一次
pub fn take_download_fallback() -> Option<String> {
    fallback_slot().lock().ok().and_then(|mut slot| slot.take())
}

pub fn pcl_manifest_url() -> String {
    if cfg!(debug_assertions) {
        // 调试构建允许临时指到别的清单：强制测试更新、或对着线上端点排查时用
        if let Some(url) = env_manifest_override() {
            return url;
        }
        PCL_URL_DEBUG.to_string()
    } else {
        PCL_URL_RELEASE.to_string()
    }
}

/// 环境变量里指定的清单地址（只认 debug 构建，release 包不许被环境变量引到别处）
fn env_manifest_override() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let value = std::env::var(ENV_MANIFEST_OVERRIDE).ok()?;
    let value = value.trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// 「强制测试更新」要用的清单地址：环境变量优先，没设就打线上端点。
///
/// 调试构建平时走 localhost:8080 的本地调试服务器，但测试更新系统本身
/// 要连真的服务端才有意义（签名、大小、Range、分片都得是真数据）。
pub fn test_manifest_url() -> String {
    env_manifest_override().unwrap_or_else(|| PCL_URL_RELEASE.to_string())
}

/// 官网地址（Worker 根路径），给「当前平台请到官网下载」这类提示用
pub const SITE_URL: &str = "https://simplelogin.wrh6.qzz.io/";

pub fn site_url() -> &'static str {
    SITE_URL
}

#[derive(Clone)]
pub struct PclProvider {
    url: String,
    timeout: Duration,
}

/// 只问「远端最新版本号」，不关心包里是什么。
///
/// 用来给没有发布包的平台（macOS / Linux）报版本：能提示用户有新版本，
/// 但绝不下载、绝不覆盖自己的二进制。清单缺当前平台的包不算错，
/// 所以这里自己解析原始 JSON，不走 `read_raw_update` 那套平台校验。
pub fn fetch_remote_version(sources: &[PclProvider]) -> shipup::Result<String> {
    let mut last_error: Option<shipup::UpdateError> = None;
    for source in sources {
        match fetch_version_from(source.url(), source.timeout) {
            Ok(version) => return Ok(version),
            Err(e) => {
                tracing::warn!("版本探测失败（{}）：{}", source.url(), e);
                last_error = Some(e);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| shipup::UpdateError::Network("没有可用的更新源".to_string())))
}

fn fetch_version_from(url: &str, timeout: Duration) -> shipup::Result<String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| shipup::UpdateError::Network(format!("创建 HTTP 客户端失败: {e}")))?;
    let resp = client
        .get(url)
        .send()
        .map_err(|e| shipup::UpdateError::Network(format!("请求 {url} 失败: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(shipup::UpdateError::HttpStatus {
            status_code: status.as_u16(),
            message: format!("更新清单接口返回 {status}"),
        });
    }
    let body = resp
        .text()
        .map_err(|e| shipup::UpdateError::Network(format!("读取清单内容失败: {e}")))?;
    let root: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| shipup::UpdateError::ManifestParse(format!("更新清单不是合法 JSON: {e}")))?;

    // PCL 风格是 { code, data: { version } }，老格式是 { version }
    let raw = root
        .get("data")
        .and_then(|d| d.get("version"))
        .or_else(|| root.get("version"))
        .map(json_to_text)
        .unwrap_or_default();
    let version = raw.trim().trim_start_matches(['v', 'V']).to_string();
    if version.is_empty() {
        return Err(shipup::UpdateError::ManifestParse(
            "更新清单缺少 version".to_string(),
        ));
    }
    Ok(version)
}

impl PclProvider {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            timeout: Duration::from_secs(30),
        }
    }

    /// 局域网源要用短超时：不通就快点让位给云端，别让用户干等 30 秒
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

/// 按顺序尝试多个清单源，前一个失败才问下一个。
///
/// shipup 只接受一个 provider，所以「局域网优先、云端兜底」靠这里链起来；
/// 全部失败时 shipup 还会再去试静态端点（老的 `last.json`）。
pub struct ChainProvider {
    sources: Vec<PclProvider>,
}

impl ChainProvider {
    pub fn new(sources: Vec<PclProvider>) -> Self {
        Self { sources }
    }
}

impl ReleaseProvider for ChainProvider {
    fn fetch_manifest_blocking(&self) -> shipup::Result<Manifest> {
        let mut last_error: Option<shipup::UpdateError> = None;
        for source in &self.sources {
            match source.fetch_manifest_blocking() {
                Ok(manifest) => {
                    if last_error.is_some() {
                        tracing::info!("更新源回落到 {}", source.url());
                    }
                    return Ok(manifest);
                }
                Err(e) => {
                    tracing::warn!("更新源 {} 不可用: {}", source.url(), e);
                    last_error = Some(e);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            shipup::UpdateError::Network("没有可用的更新源".to_string())
        }))
    }

    fn fetch_manifest_async<'a>(
        &'a self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = shipup::Result<Manifest>> + Send + 'a>,
    > {
        Box::pin(async move {
            let mut last_error: Option<shipup::UpdateError> = None;
            for source in &self.sources {
                match source.fetch_manifest_async().await {
                    Ok(manifest) => return Ok(manifest),
                    Err(e) => {
                        tracing::warn!("更新源 {} 不可用: {}", source.url(), e);
                        last_error = Some(e);
                    }
                }
            }
            Err(last_error.unwrap_or_else(|| {
                shipup::UpdateError::Network("没有可用的更新源".to_string())
            }))
        })
    }
}

impl ReleaseProvider for PclProvider {
    fn fetch_manifest_blocking(&self) -> shipup::Result<Manifest> {
        let client = reqwest::blocking::Client::builder()
            .timeout(self.timeout)
            .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| shipup::UpdateError::Network(format!("创建 HTTP 客户端失败: {e}")))?;

        let resp = client
            .get(&self.url)
            .send()
            .map_err(|e| shipup::UpdateError::Network(format!("请求 {} 失败: {e}", self.url)))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(shipup::UpdateError::HttpStatus {
                status_code: status.as_u16(),
                message: format!("更新清单接口返回 {status}"),
            });
        }

        let body = resp
            .text()
            .map_err(|e| shipup::UpdateError::Network(format!("读取清单内容失败: {e}")))?;

        manifest_from_json_blocking(&body)
    }

    /// shipup 默认同时启用了 async 特性，trait 要求两套都实现。
    /// 我们自己是同步流程，这里给一份等价的异步实现就行。
    fn fetch_manifest_async<'a>(
        &'a self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = shipup::Result<Manifest>> + Send + 'a>,
    > {
        Box::pin(async move {
            let client = reqwest::Client::builder()
                .timeout(self.timeout)
                .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|e| shipup::UpdateError::Network(format!("创建 HTTP 客户端失败: {e}")))?;

            let resp = client
                .get(&self.url)
                .send()
                .await
                .map_err(|e| shipup::UpdateError::Network(format!("请求 {} 失败: {e}", self.url)))?;

            let status = resp.status();
            if !status.is_success() {
                return Err(shipup::UpdateError::HttpStatus {
                    status_code: status.as_u16(),
                    message: format!("更新清单接口返回 {status}"),
                });
            }

            let body = resp
                .text()
                .await
                .map_err(|e| shipup::UpdateError::Network(format!("读取清单内容失败: {e}")))?;

            manifest_from_json(&body)
        })
    }
}

/// 更新清单签名载荷的固定前缀。
///
/// Rust 与 `tools/sign_manifest.py` 两边必须**一字不差**，否则签出来的东西客户端不认。
/// 载荷刻意不含 `url`：局域网镜像会把包地址改写成内网地址，而 sha256 已经把包内容锁死了。
pub(crate) const SIG_PREFIX: &str = "SimpleLogin-Update:v1";

/// 内置更新公钥（base64 的 32 字节 Ed25519 公钥）。
///
/// 对应的私钥只在发布者本机（`keys/ed25519.key`），CI 与仓库都不碰——
/// 这样即使 GitHub 被攻破、有人发了个恶意 Release，也签不出能过验的清单。
const UPDATE_PUBKEY_B64: &str = include_str!("../keys/ed25519.pub");

/// 本地记住的清单序号，用来挡住「把清单换回旧版本」的重放
///
/// 环境变量 `SIMPLELOGIN_UPDATE_SEQ` 可以指定其它路径，测试和排查时用。
fn seq_path() -> std::path::PathBuf {
    if let Ok(custom) = std::env::var("SIMPLELOGIN_UPDATE_SEQ") {
        let custom = custom.trim();
        if !custom.is_empty() {
            return std::path::PathBuf::from(custom);
        }
    }
    simple_login::license::data_dir().join("update_seq.txt")
}

fn load_local_seq() -> u64 {
    std::fs::read_to_string(seq_path())
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn remember_seq(seq: u64) {
    if seq == 0 {
        return;
    }
    let path = seq_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, seq.to_string());
}

/// 拼出待签名文本。字段顺序固定，空值统一写 `-`
fn update_payload(version: &str, sha256: &str, force: bool, expires: &str, seq: u64) -> String {
    let expires = if expires.trim().is_empty() { "-" } else { expires.trim() };
    format!(
        "{SIG_PREFIX}\nversion:{version}\nsha256:{sha256}\nforce:{}\nexpires:{expires}\nseq:{seq}",
        u8::from(force)
    )
}

/// 用内置公钥验清单签名；解不开、对不上都当安全事件处理
fn verify_update_sig(payload: &str, sig_b64: &str, pubkey_b64: &str) -> shipup::Result<()> {
    use base64::Engine as _;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    let engine = base64::engine::general_purpose::STANDARD;
    let pk_raw = engine
        .decode(pubkey_b64.trim())
        .map_err(|e| shipup::UpdateError::ManifestParse(format!("内置更新公钥不是合法 base64: {e}")))?;
    let pk_bytes: [u8; 32] = pk_raw
        .as_slice()
        .try_into()
        .map_err(|_| shipup::UpdateError::ManifestParse("内置更新公钥长度不是 32 字节".to_string()))?;
    let key = VerifyingKey::from_bytes(&pk_bytes)
        .map_err(|e| shipup::UpdateError::ManifestParse(format!("内置更新公钥无效: {e}")))?;

    let sig_raw = engine
        .decode(sig_b64.trim())
        .map_err(|_| shipup::UpdateError::InvalidSignature)?;
    let sig = Signature::from_slice(&sig_raw).map_err(|_| shipup::UpdateError::InvalidSignature)?;

    key.verify_strict(payload.as_bytes(), &sig)
        .map_err(|_| shipup::UpdateError::InvalidSignature)
}

/// 把 `2026-12-20T13:40:53Z` 这种时间转成 Unix 秒；解析不了就当没写时效
fn parse_rfc3339_secs(text: &str) -> Option<i64> {
    let s = text.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let minute: i64 = s.get(14..16)?.parse().ok()?;
    let second: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // 公历转天数（Howard Hinnant 的 civil_from_days 反算）
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hour * 3600 + minute * 60 + second)
}

/// 从清单里抠出来的更新信息，PCL 与 shipup 两种格式都归一到这一份
struct RawUpdate {
    version: String,
    sha256: String,
    /// 主下载地址（发布清单里现在是云端 Worker）
    url: String,
    /// 可选的直连地址（GitHub Release 原始链接），有就优先走它，失败再退回 url
    url_github: Option<String>,
    notes: String,
    force: bool,
    /// 清单签名，必须存在
    sig: String,
    /// 清单有效期（空表示不限）
    expires: String,
    /// 清单序号，用于防重放
    seq: Option<u64>,
    /// shipup 包体自带的签名，有就原样传给 shipup
    package_sig: String,
    /// 包体字节数。分片并发下载靠它切 Range：没有这个值 shipup 只能退回单流
    size: Option<u64>,
}

fn json_bool(value: Option<&serde_json::Value>) -> bool {
    match value {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(serde_json::Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
        }
        _ => false,
    }
}

fn json_u64(value: Option<&serde_json::Value>) -> Option<u64> {
    match value {
        Some(serde_json::Value::Number(n)) => n.as_u64(),
        Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

/// 探一下直连地址能不能用：3 秒内拿不到响应就当作不通。
///
/// 国内直连 GitHub Release 经常被墙或极慢，先探一次再决定走直连还是云端镜像，
/// 比让用户对着 0% 的进度条干等强；探测只取 1 KB，代价很小。
fn probe_download_url(url: &str) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("直连探测建客户端失败: {e}");
            return false;
        }
    };
    match client.get(url).header("range", "bytes=0-1023").send() {
        Ok(resp) => {
            let ok = resp.status().is_success() || resp.status().as_u16() == 206;
            if ok {
                tracing::info!("直连可用（{}），下载优先走直连", resp.status());
            } else {
                tracing::warn!("直连返回 {}，改用云端镜像", resp.status());
            }
            ok
        }
        Err(e) => {
            tracing::warn!("直连探测失败（{e}），改用云端镜像");
            false
        }
    }
}

/// 取一个非空字符串字段，空串/缺失都当作没有
fn non_empty_text(value: Option<&serde_json::Value>) -> Option<String> {
    let text = value.map(json_to_text)?.trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn read_raw_update(root: &serde_json::Value) -> shipup::Result<RawUpdate> {
    // 端点上也允许直接挂老的 last.json（shipup 原生格式）
    if root.get("data").is_none() {
        let version = root.get("version").map(json_to_text).unwrap_or_default();
        let version = version.trim().trim_start_matches(['v', 'V']).to_string();
        if version.is_empty() {
            return Err(shipup::UpdateError::ManifestParse("更新清单缺少 version".to_string()));
        }
        let packages = root
            .get("packages")
            .and_then(|v| v.as_object())
            .ok_or_else(|| shipup::UpdateError::ManifestParse("更新清单缺少 packages".to_string()))?;
        // 只认当前平台的包。以前这里会退而求其次拿「第一个包」，
        // 结果 macOS / Linux 版本会去下载 Windows 的 exe 把自己覆盖掉
        let target = shipup::current_target_triple();
        let pkg = packages
            .get(target)
            .ok_or_else(|| {
                shipup::UpdateError::ManifestParse(format!(
                    "更新清单里没有当前平台（{target}）的包，请手动到官网下载"
                ))
            })?;

        let url = pkg.get("url").map(json_to_text).unwrap_or_default().trim().to_string();
        if url.is_empty() {
            return Err(shipup::UpdateError::ManifestParse("更新清单缺少 url".to_string()));
        }
        let sha256 = pkg
            .get("checksum")
            .map(json_to_text)
            .unwrap_or_default()
            .trim()
            .trim_start_matches("sha256:")
            .to_ascii_lowercase();
        if sha256.is_empty() {
            return Err(shipup::UpdateError::ManifestParse("更新清单缺少 checksum".to_string()));
        }

        return Ok(RawUpdate {
            version,
            sha256,
            url,
            notes: clean_note(&root.get("notes").map(json_to_text).unwrap_or_default()),
            force: json_bool(root.get("force_update")),
            sig: root.get("sig").map(json_to_text).unwrap_or_default().trim().to_string(),
            expires: root.get("expires_at").map(json_to_text).unwrap_or_default().trim().to_string(),
            seq: json_u64(root.get("version_seq")),
            package_sig: pkg
                .get("signature")
                .map(json_to_text)
                .unwrap_or_default()
                .trim()
                .to_string(),
            size: json_u64(pkg.get("size")),
            url_github: non_empty_text(pkg.get("url_github")),
        });
    }

    let data = root
        .get("data")
        .ok_or_else(|| shipup::UpdateError::ManifestParse("更新清单缺少 data 字段".to_string()))?;

    let version = data.get("version").map(json_to_text).unwrap_or_default();
    let version = version.trim().trim_start_matches(['v', 'V']).to_string();
    if version.is_empty() {
        return Err(shipup::UpdateError::ManifestParse("更新清单缺少 version".to_string()));
    }

    let url = data
        .get("url")
        .or_else(|| data.get("download_url"))
        .map(json_to_text)
        .unwrap_or_default();
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err(shipup::UpdateError::ManifestParse("更新清单缺少 url".to_string()));
    }

    let sha256 = data
        .get("sha256")
        .map(json_to_text)
        .unwrap_or_default()
        .trim()
        .trim_start_matches("sha256:")
        .to_ascii_lowercase();
    if sha256.is_empty() {
        return Err(shipup::UpdateError::ManifestParse("更新清单缺少 sha256".to_string()));
    }

    Ok(RawUpdate {
        version,
        sha256,
        url,
        notes: clean_note(&data.get("release_note").map(json_to_text).unwrap_or_default()),
        force: json_bool(data.get("force_update").or_else(|| data.get("force"))),
        sig: data
            .get("sig")
            .map(json_to_text)
            .unwrap_or_default()
            .trim()
            .to_string(),
        expires: data
            .get("expires_at")
            .map(json_to_text)
            .unwrap_or_default()
            .trim()
            .to_string(),
        seq: json_u64(data.get("version_seq")),
        package_sig: String::new(),
        // PCL 格式本身没有大小字段，服务端补了就用，没补就退回单流下载
        size: json_u64(data.get("size")),
        url_github: non_empty_text(data.get("url_github")),
    })
}

/// 把清单翻译成 shipup 的 Manifest，并强制验签
fn manifest_from_json_with_key(body: &str, pubkey_b64: &str) -> shipup::Result<Manifest> {
    parse_manifest(body, pubkey_b64, false)
}

/// 同步路径专用：允许在解析时阻塞探测一下直连地址。异步上下文里调用阻塞客户端会 panic，
/// 单元测试也不想真去连 GitHub，所以探测开关只对同步抓取打开。
fn manifest_from_json_blocking(body: &str) -> shipup::Result<Manifest> {
    parse_manifest(body, UPDATE_PUBKEY_B64, true)
}

fn parse_manifest(
    body: &str,
    pubkey_b64: &str,
    probe_direct: bool,
) -> shipup::Result<Manifest> {
    let root: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| shipup::UpdateError::ManifestParse(format!("更新清单不是合法 JSON: {e}")))?;

    // code 非 0 说明服务端明确表示「没有更新/请求有误」
    if let Some(code) = root.get("code") {
        let code_num = code
            .as_i64()
            .or_else(|| code.as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(0);
        if code_num != 0 {
            return Err(shipup::UpdateError::ManifestParse(format!(
                "更新清单返回 code={code_num}，不是有效的更新信息"
            )));
        }
    }

    let raw = read_raw_update(&root)?;

    // 1. 必须有签名，且必须验得过。没签名一律拒绝，不给「降级放行」的口子
    if raw.sig.is_empty() {
        return Err(shipup::UpdateError::ManifestParse(
            "更新清单缺少签名（sig），已拒绝本次更新".to_string(),
        ));
    }
    let payload = update_payload(&raw.version, &raw.sha256, raw.force, &raw.expires, raw.seq.unwrap_or(0));
    verify_update_sig(&payload, &raw.sig, pubkey_b64)?;
    tracing::info!("更新清单签名校验通过：{}", raw.version);

    // 2. 过了有效期的清单不认，防止有人把旧清单拿出来重放
    if let Some(expires_at) = parse_rfc3339_secs(&raw.expires) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if now > expires_at {
            return Err(shipup::UpdateError::ManifestExpired(raw.expires.clone()));
        }
    }

    // 3. 序号只增不减，挡住「换个旧清单诱导回滚」
    if let Some(remote_seq) = raw.seq {
        let local_seq = load_local_seq();
        if remote_seq < local_seq {
            return Err(shipup::UpdateError::StaleManifestVersion {
                current: local_seq,
                remote: remote_seq,
            });
        }
    }

    let target = shipup::current_target_triple();
    // 下载地址：清单给了直连地址就先走直连（GitHub Release 原始链接），
    // 云端镜像只是失败后的备用——由更新线程在下载出错时自己取走重试。
    // 已经是「用备用源重试」的那一轮，则按强制地址走，不再来回横跳
    let (primary_url, fallback_url) = match current_forced_url() {
        Some(forced) => (forced, None),
        None => match raw.url_github.clone() {
            Some(direct) => {
                // 直连通就不必绕云端；不通就直接用云端，云端地址留作兜底以防中途断
                if !probe_direct || probe_download_url(&direct) {
                    (direct, Some(raw.url.clone()))
                } else {
                    (raw.url.clone(), None)
                }
            }
            None => (raw.url.clone(), None),
        },
    };
    set_download_fallback(fallback_url);

    // 不管服务端声明什么平台，都按当前这台机器的 target 落一条记录
    let mut pkg = serde_json::json!({
        "url": primary_url,
        "checksum": format!("sha256:{}", raw.sha256),
        "package_type": "binary",
    });
    if !raw.package_sig.is_empty() {
        pkg["signature"] = serde_json::Value::String(raw.package_sig.clone());
    }
    // 把包体大小原样交给 shipup：分片并发下载要拿它切 Range，
    // 缺了这一步 chunked 会静默降级成单流，加速等于没开
    match raw.size {
        Some(size) => {
            tracing::info!("更新包大小 {size} 字节，分片下载可用");
            pkg["size"] = serde_json::Value::from(size);
        }
        None => tracing::warn!("清单没给包体大小（size），本次按单流下载"),
    }

    let mut packages = serde_json::Map::new();
    packages.insert(target.to_string(), pkg);

    let mut manifest = serde_json::json!({
        "version": raw.version,
        "force_update": raw.force,
        "notes": raw.notes,
        "packages": packages,
    });
    // 这两个字段 shipup 自己也认，带上等于多一层校验
    if !raw.expires.is_empty() {
        manifest["expires_at"] = serde_json::Value::String(raw.expires.clone());
    }
    if let Some(seq) = raw.seq {
        manifest["version_seq"] = serde_json::Value::from(seq);
    }

    let parsed = Manifest::from_json_str(&manifest.to_string())?;
    // 走到这一步说明这份清单是可信的，记下序号，下次更旧的不认
    if let Some(seq) = raw.seq {
        remember_seq(seq);
    }
    Ok(parsed)
}

/// 用内置公钥验签的入口
fn manifest_from_json(body: &str) -> shipup::Result<Manifest> {
    manifest_from_json_with_key(body, UPDATE_PUBKEY_B64)
}

/// JSON 里的值可能是字符串也可能是数字，统一转成文本
fn json_to_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// 公告里允许写一点 HTML 味道的标签（PCL 的 `<summary>`），界面上只显示纯文本
fn clean_note(raw: &str) -> String {
    let mut out = raw
        .replace("<summary>", "")
        .replace("</summary>", "\n")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");
    out = out.trim().to_string();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use ed25519_dalek::{Signer, SigningKey};

    /// 测试用固定密钥对，跟内置公钥无关；验签入口允许注入公钥就是为了能自测
    const TEST_SEED: [u8; 32] = [7u8; 32];

    fn test_key() -> (SigningKey, String) {
        let sk = SigningKey::from_bytes(&TEST_SEED);
        let pk = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
        (sk, pk)
    }

    fn sign_cli_body(
        sk: &SigningKey,
        version: &str,
        sha256: &str,
        url: &str,
        force: bool,
        expires: &str,
        seq: u64,
    ) -> String {
        let payload = update_payload(version, sha256, force, expires, seq);
        let sig = base64::engine::general_purpose::STANDARD.encode(sk.sign(payload.as_bytes()).to_bytes());
        serde_json::json!({
            "code": 0,
            "data": {
                "version": version,
                "sha256": sha256,
                "release_note": "<summary>更新</summary>正文",
                "url": url,
                "force_update": force,
                "sig": sig,
                "expires_at": expires,
                "version_seq": seq,
            }
        })
        .to_string()
    }

    #[test]
    fn 解析并验签完整清单() {
        let (sk, pk) = test_key();
        let body = sign_cli_body(&sk, "2.3.0", "abc123", "https://example.com/a.exe", false, "", 0);
        let manifest = manifest_from_json_with_key(&body, &pk).expect("签名对就该能解析");
        assert_eq!(manifest.version.to_string(), "2.3.0");
        assert_eq!(manifest.notes.as_deref(), Some("更新\n正文"));
        let pkg = manifest
            .packages
            .get(shipup::current_target_triple())
            .expect("应该有当前平台的包");
        assert_eq!(pkg.checksum.as_deref(), Some("sha256:abc123"));
    }

    #[test]
    fn 版本号省略v前缀() {
        let (sk, pk) = test_key();
        let body = sign_cli_body(&sk, "v1.2.3", "x", "https://e/a.exe", false, "", 0);
        let manifest = manifest_from_json_with_key(&body, &pk).expect("应该能解析");
        assert_eq!(manifest.version.to_string(), "1.2.3");
    }

    #[test]
    fn code_非零要报错() {
        let (_, pk) = test_key();
        let body = r#"{"code":1,"data":{}}"#;
        assert!(manifest_from_json_with_key(body, &pk).is_err());
    }

    #[test]
    fn 缺签名必须拒绝() {
        let (_, pk) = test_key();
        let body = r#"{"code":0,"data":{"version":"1.2.3","sha256":"x","url":"https://e/a.exe"}}"#;
        assert!(manifest_from_json_with_key(body, &pk).is_err());
    }

    #[test]
    fn 包被换掉必须拒绝() {
        let (sk, pk) = test_key();
        let good = sign_cli_body(&sk, "1.2.3", "aaaa", "https://e/a.exe", false, "", 0);
        // 把 sha256 改成攻击者的恶意包，签名还是原来那份
        let tampered = good.replace("\"sha256\":\"aaaa\"", "\"sha256\":\"deadbeef\"");
        assert!(manifest_from_json_with_key(&tampered, &pk).is_err());
    }

    #[test]
    fn 强制更新字段可选() {
        let (sk, pk) = test_key();
        let plain = sign_cli_body(&sk, "1.2.3", "x", "https://e/a.exe", false, "", 0);
        let plain = manifest_from_json_with_key(&plain, &pk).expect("应该能解析");
        assert!(!plain.force_update);

        let forced = sign_cli_body(&sk, "1.2.3", "x", "https://e/a.exe", true, "", 0);
        let forced = manifest_from_json_with_key(&forced, &pk).expect("应该能解析");
        assert!(forced.force_update);
    }

    #[test]
    fn 过期清单要拒绝() {
        let (sk, pk) = test_key();
        let body = sign_cli_body(&sk, "9.9.9", "x", "https://e/a.exe", false, "2020-01-01T00:00:00Z", 0);
        assert!(manifest_from_json_with_key(&body, &pk).is_err());
    }

    #[test]
    fn 序号倒退要拒绝() {
        let (sk, pk) = test_key();

        // 用一个临时文件当序号记录，别污染真实用户目录
        let seq_file = std::env::temp_dir().join(format!("simplelogin-seq-{}.txt", std::process::id()));
        let _ = std::fs::write(&seq_file, "10");
        // SAFETY: 测试里只有一个用例动这个变量，设完就还原
        unsafe { std::env::set_var("SIMPLELOGIN_UPDATE_SEQ", &seq_file) };

        let newer = sign_cli_body(&sk, "2.0.0", "x", "https://e/a.exe", false, "", 5);
        assert!(manifest_from_json_with_key(&newer, &pk).is_err(), "5 < 本地 10，应拒绝");

        let ok = sign_cli_body(&sk, "2.0.0", "x", "https://e/a.exe", false, "", 11);
        assert!(manifest_from_json_with_key(&ok, &pk).is_ok(), "11 > 本地 10，应该放行");

        unsafe { std::env::remove_var("SIMPLELOGIN_UPDATE_SEQ") };
        let _ = std::fs::remove_file(&seq_file);
    }
}