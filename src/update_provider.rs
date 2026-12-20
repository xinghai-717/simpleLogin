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
const PCL_URL_RELEASE: &str = "https://simplelogin.wrh6.qzz.io/simple_login";
/// 调试构建指本地，跟老清单的行为保持一致
const PCL_URL_DEBUG: &str = "http://localhost:8080/simple_login";

/// 局域网镜像的默认清单地址（`tools/lan-update-server.py` 默认监听 8080）
///
/// 局域网里有这台机器时根本不需要出公网，检查更新和下载都快得多；
/// 所以它排在云端之前，只在它不通的时候才回落到云端。
pub const DEFAULT_LAN_UPDATE_URL: &str = "http://10.21.127.206:8080/simple_login";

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

pub fn pcl_manifest_url() -> &'static str {
    if cfg!(debug_assertions) {
        PCL_URL_DEBUG
    } else {
        PCL_URL_RELEASE
    }
}

pub struct PclProvider {
    url: String,
    timeout: Duration,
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

        manifest_from_json(&body)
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

/// 把 PCL 风格 JSON 翻译成 shipup 的 Manifest
fn manifest_from_json(body: &str) -> shipup::Result<Manifest> {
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

    // 端点上也允许直接挂老的 last.json，认出来就按原样用
    if root.get("data").is_none() {
        return Manifest::from_json_str(body);
    }

    let data = root.get("data").ok_or_else(|| {
        shipup::UpdateError::ManifestParse("更新清单缺少 data 字段".to_string())
    })?;

    let version = data
        .get("version")
        .map(json_to_text)
        .unwrap_or_default();
    let version = version.trim().trim_start_matches(['v', 'V']).to_string();
    if version.is_empty() {
        return Err(shipup::UpdateError::ManifestParse(
            "更新清单缺少 version".to_string(),
        ));
    }

    let url = data
        .get("url")
        .or_else(|| data.get("download_url"))
        .map(json_to_text)
        .unwrap_or_default();
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err(shipup::UpdateError::ManifestParse(
            "更新清单缺少 url".to_string(),
        ));
    }

    let sha256 = data
        .get("sha256")
        .map(json_to_text)
        .unwrap_or_default()
        .trim()
        .trim_start_matches("sha256:")
        .to_string();
    if sha256.is_empty() {
        return Err(shipup::UpdateError::ManifestParse(
            "更新清单缺少 sha256".to_string(),
        ));
    }

    let note = data
        .get("release_note")
        .map(json_to_text)
        .map(|s| clean_note(&s))
        .unwrap_or_default();

    // 可选：写了就按强制更新处理，没写就是不强制
    let force_update = data
        .get("force_update")
        .or_else(|| data.get("force"))
        .and_then(|v| match v {
            serde_json::Value::Bool(b) => Some(*b),
            serde_json::Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
            serde_json::Value::String(s) => {
                Some(matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
            }
            _ => None,
        })
        .unwrap_or(false);

    let target = shipup::current_target_triple();
    // 不管服务端声明什么平台，都按当前这台机器的 target 落一条记录
    let mut packages = serde_json::Map::new();
    packages.insert(
        target.to_string(),
        serde_json::json!({
            "url": url,
            "checksum": format!("sha256:{sha256}"),
            "package_type": "binary",
        }),
    );

    let manifest = serde_json::json!({
        "version": version,
        "force_update": force_update,
        "notes": note,
        "packages": packages,
    });

    Manifest::from_json_str(&manifest.to_string())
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

    #[test]
    fn 解析完整清单() {
        let body = r#"{
            "code": 0,
            "data": {
                "version_name": "Releases",
                "version": "2.3.0",
                "sha256": "abc123",
                "release_note": "<summary>更新</summary>正文",
                "url": "https://example.com/a.exe"
            }
        }"#;
        let manifest = manifest_from_json(body).expect("应该能解析");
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
        let body = r#"{"code":0,"data":{"version":"v1.2.3","sha256":"x","url":"https://e/a.exe"}}"#;
        let manifest = manifest_from_json(body).expect("应该能解析");
        assert_eq!(manifest.version.to_string(), "1.2.3");
    }

    #[test]
    fn code_非零要报错() {
        let body = r#"{"code":1,"data":{}}"#;
        assert!(manifest_from_json(body).is_err());
    }

    #[test]
    fn 强制更新字段可选() {
        let base = r#"{"code":0,"data":{"version":"1.2.3","sha256":"x","url":"https://e/a.exe"%}}"#;
        let plain = manifest_from_json(&base.replace("%", "")).expect("应该能解析");
        assert!(!plain.force_update);

        let forced = manifest_from_json(&base.replace("%", r#","force_update":true"#)).expect("应该能解析");
        assert!(forced.force_update);
    }
}