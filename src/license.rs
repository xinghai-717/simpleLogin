//! 调试模式授权
//!
//! 授权文件是一行文本，格式 `<base64(JSON 载荷)>.<base64(Ed25519 签名)>`，
//! 签名覆盖前半段的原始字节，所以验签前不要重新序列化 JSON。
//!
//! 私钥只放在维护者本机（`keys/license.key`，已被 .gitignore 排除），
//! 软件里内置的只有公钥，别人改 exe 也造不出能过验签的授权——
//! 这和发布清单用 shipup 签名的思路一致。

use base64::{engine::general_purpose::STANDARD, Engine as _};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::certchain::{self, Cert};

/// 内置公钥：key id -> base64(32 字节 Ed25519 公钥)。
/// 换钥时新增一条即可，老授权继续用老 kid 验签。
const PUBLIC_KEYS: &[(&str, &str)] = &[("2026a", "L/dUhnWhdUaHkpRPRfpYbFwSPKBYte6gfAeeWGbxsg0=")];

/// 当前签发的 key id
pub const KEY_ID: &str = "2026a";

/// 载荷里的功能位，目前只有解锁调试模式这一种
pub const FEATURE_DEBUG: &str = "debug";

/// 允许的时钟误差（秒）：系统时间比「见过的最晚时间」倒退超过这个值就认定被改了
const CLOCK_TOLERANCE: i64 = 600;

/// 授权等级，等级本身不改行为，只用来在界面上标明这把钥匙交给谁
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// 学生
    L1User,
    /// 老师或其他高级人员
    L2Admin,
    /// 仅维护者本人
    L3Owner,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::L1User, Level::L2Admin, Level::L3Owner];

    pub fn code(self) -> &'static str {
        match self {
            Level::L1User => "L1-User",
            Level::L2Admin => "L2-Admin",
            Level::L3Owner => "L3-Owner",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Level::L1User => "学生",
            Level::L2Admin => "老师或其他高级人员",
            Level::L3Owner => "仅维护者",
        }
    }

    /// 接受 `L1` / `L1-User` / `l1-user` 这几种写法
    pub fn parse(text: &str) -> Option<Level> {
        let key = text.trim().to_ascii_lowercase();
        let key = key.split(['-', '_', ' ']).next().unwrap_or_default();
        match key {
            "l1" | "l1user" | "user" => Some(Level::L1User),
            "l2" | "l2admin" | "admin" => Some(Level::L2Admin),
            "l3" | "l3owner" | "owner" => Some(Level::L3Owner),
            _ => None,
        }
    }
}

/// 授权载荷
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// 格式版本
    pub v: u32,
    /// 签发用的 key id
    pub kid: String,
    /// 功能位，目前固定 "debug"
    pub feature: String,
    /// 授权人
    pub issuer: String,
    /// 被授权人
    pub licensee: String,
    /// 授权等级，`L1-User` / `L2-Admin` / `L3-Owner`。
    /// 老授权没有这个字段，按 `L3-Owner` 处理
    #[serde(default = "default_level")]
    pub level: String,
    /// 授权信息（自由文本）
    #[serde(default)]
    pub note: String,
    /// 签发时间（Unix 秒）
    pub iat: i64,
    /// 到期时间（Unix 秒），None 表示永久
    #[serde(default)]
    pub exp: Option<i64>,
}

fn default_level() -> String {
    Level::L3Owner.code().to_string()
}

impl Claims {
    pub fn new(
        level: Level,
        issuer: &str,
        licensee: &str,
        note: &str,
        days: Option<i64>,
    ) -> Self {
        let now = now_unix();
        Self {
            v: 1,
            kid: KEY_ID.to_string(),
            feature: FEATURE_DEBUG.to_string(),
            issuer: issuer.to_string(),
            licensee: licensee.to_string(),
            level: level.code().to_string(),
            note: note.to_string(),
            iat: now,
            exp: days.map(|d| now + d.max(1) * 86_400),
        }
    }

    /// 解析后的授权等级，认不出来的一律按最高等级处理（老授权就是这个待遇）
    pub fn level(&self) -> Level {
        Level::parse(&self.level).unwrap_or(Level::L3Owner)
    }

    /// 界面直接显示的等级文本
    pub fn level_label(&self) -> String {
        match Level::parse(&self.level) {
            Some(level) => level.code().to_string(),
            None => format!("{}（未识别的等级）", self.level),
        }
    }

    /// 剩余天数，永久授权返回 None
    pub fn remaining_days(&self) -> Option<i64> {
        self.exp.map(|exp| {
            let left = exp - now_unix();
            (left + 86_399).div_euclid(86_400)
        })
    }

    pub fn is_expired(&self) -> bool {
        self.exp.is_some_and(|exp| now_unix() > exp)
    }
}

/// 一份通过校验的授权：整条证书链，外加由叶证书合成的兼容视图
///
/// 界面和其他模块仍然按 `Claims` 使用（`Deref` 转过去），
/// 需要展示证书链时再取 `chain`。
#[derive(Debug, Clone)]
pub struct License {
    /// 叶在前、根在后的证书链。老格式（v1）没有链，这里为空
    pub chain: Vec<Cert>,
    /// 叶证书对应的授权信息
    pub claims: Claims,
}

impl std::ops::Deref for License {
    type Target = Claims;

    fn deref(&self) -> &Claims {
        &self.claims
    }
}

/// 授权状态，界面只认这一种表示
#[derive(Debug, Clone)]
pub enum LicenseState {
    /// 没导入过
    Missing,
    /// 验签通过且未过期
    Valid(License),
    /// 验签通过但已过期
    Expired(License),
    /// 文件损坏、签名不对、时钟被改
    Invalid(String),
}

impl LicenseState {
    pub fn claims(&self) -> Option<&Claims> {
        match self {
            LicenseState::Valid(l) | LicenseState::Expired(l) => Some(&l.claims),
            _ => None,
        }
    }

    /// 整条证书链；老格式授权或未导入时为空
    pub fn chain(&self) -> Option<&[Cert]> {
        match self {
            LicenseState::Valid(l) | LicenseState::Expired(l) => Some(&l.chain),
            _ => None,
        }
    }

    /// 是否已经解锁调试模式（只有调试功能位的有效授权才算）
    pub fn debug_unlocked(&self) -> bool {
        matches!(self, LicenseState::Valid(l) if l.claims.feature == FEATURE_DEBUG)
    }

    pub fn is_licensed(&self) -> bool {
        matches!(self, LicenseState::Valid(_))
    }
}

/// 数据目录：`%APPDATA%\SimpleLogin`，和日志目录同级
pub fn data_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|d| d.data_dir().join("SimpleLogin"))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn license_path() -> PathBuf {
    data_dir().join("license.key")
}

/// 「见过的最晚时间」记录，用来发现系统时钟被往回调
fn seen_path() -> PathBuf {
    data_dir().join("license.seen")
}

/// 启动时读取并校验授权文件
pub fn load() -> LicenseState {
    let path = license_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return LicenseState::Missing;
    };
    let state = state_from_text(text.trim());
    let license = match state {
        LicenseState::Valid(license) => license,
        other => return other,
    };

    let now = now_unix();
    let seen = std::fs::read_to_string(seen_path())
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0);
    if now + CLOCK_TOLERANCE < seen {
        return LicenseState::Invalid(format!(
            "系统时间早于上次运行（{}），授权按失效处理",
            format_time(seen)
        ));
    }

    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(seen_path(), now.max(seen).to_string());

    LicenseState::Valid(license)
}

/// 校验一段授权文本，不落盘
pub fn state_from_text(text: &str) -> LicenseState {
    match verify_text(text) {
        Ok(license) => {
            if license.claims.is_expired() {
                LicenseState::Expired(license)
            } else {
                LicenseState::Valid(license)
            }
        }
        Err(e) => LicenseState::Invalid(e),
    }
}

/// 验签并解析授权文本
///
/// 两种格式都认：
/// - 证书链（v2）：一行一张证书，叶在前、根在后，只要叶证书是 L1/L2/L3
/// - 老的单张证书（v1）：`<载荷>.<签名>` 自签名
pub fn verify_text(text: &str) -> Result<License, String> {
    // 记事本另存为 UTF-8 会带 BOM，base64 前面多三个字节就解不出来了
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("授权内容为空".to_string());
    }

    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if lines.is_empty() {
        return Err("授权内容为空".to_string());
    }

    let looks_like_chain =
        lines.len() > 1 || payload_version(lines[0]).map(|v| v >= 2).unwrap_or(false);

    if looks_like_chain {
        return verify_chain_text(&lines.join("\n"));
    }

    // 老格式：单张自签名证书，链为空
    let claims = verify_v1(trimmed)?;
    Ok(License {
        chain: Vec::new(),
        claims,
    })
}

/// 只看载荷里的 `v`，用来判断是不是证书链。解析失败返回 None
fn payload_version(line: &str) -> Option<u64> {
    let (payload_b64, _) = line.split_once('.')?;
    let bytes = STANDARD.decode(payload_b64.trim()).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("v")?.as_u64()
}

/// 校验整条证书链，并把叶证书翻译成授权信息
fn verify_chain_text(text: &str) -> Result<License, String> {
    let chain = certchain::parse_chain(text)?;
    certchain::verify_chain(&chain)?;

    let leaf = chain
        .first()
        .ok_or_else(|| "没有找到任何证书".to_string())?;
    let claims = claims_from_cert(&leaf.payload)?;

    Ok(License { chain, claims })
}

/// 叶证书 -> 界面用的授权信息
///
/// 根证书和顶级证书是签发用的，不能直接拿来登录。
fn claims_from_cert(payload: &certchain::CertPayload) -> Result<Claims, String> {
    let level = payload.level().and_then(|l| l.license_level()).ok_or_else(|| {
        format!(
            "“{}”是{}证书，本身不能作为登录授权，请导入它签发的 L1/L2/L3 证书链",
            payload.subject,
            payload
                .level()
                .map(|l| l.code())
                .unwrap_or("未知等级")
        )
    })?;

    Ok(Claims {
        v: 2,
        kid: payload.kid.clone(),
        feature: FEATURE_DEBUG.to_string(),
        issuer: payload.issuer.clone(),
        licensee: payload.subject.clone(),
        level: level.code().to_string(),
        note: payload.note.clone(),
        iat: payload.iat,
        exp: payload.exp,
    })
}

/// 老格式（v1）单张证书的验签
fn verify_v1(text: &str) -> Result<Claims, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("授权内容为空".to_string());
    }

    let (payload_b64, sig_b64) = text
        .split_once('.')
        .ok_or_else(|| "授权格式不对，应为 <载荷>.<签名>".to_string())?;

    let payload = STANDARD
        .decode(payload_b64.trim())
        .map_err(|_| "授权载荷不是合法的 base64".to_string())?;
    let sig_bytes = STANDARD
        .decode(sig_b64.trim())
        .map_err(|_| "签名不是合法的 base64".to_string())?;

    // 先解析出 kid，才能知道该用哪把公钥
    let claims: Claims = serde_json::from_slice(&payload)
        .map_err(|e| format!("授权载荷解析失败: {e}"))?;

    let key_b64 = PUBLIC_KEYS
        .iter()
        .find(|(kid, _)| *kid == claims.kid)
        .map(|(_, k)| *k)
        .ok_or_else(|| format!("未知的密钥编号 {}", claims.kid))?;
    let key_bytes = STANDARD
        .decode(key_b64)
        .map_err(|_| "内置公钥损坏".to_string())?;
    let key_array: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| "内置公钥长度不对".to_string())?;
    let key = VerifyingKey::from_bytes(&key_array).map_err(|e| format!("内置公钥无效: {e}"))?;

    let sig_array: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "签名长度不对（应为 64 字节）".to_string())?;
    let signature = Signature::from_bytes(&sig_array);

    key.verify(&payload, &signature)
        .map_err(|_| "签名验证失败，授权文件可能被改过".to_string())?;

    if claims.v != 1 {
        return Err(if claims.v >= 2 {
            "这是单张的 v2 证书，请导入包含它上级证书的完整证书链".to_string()
        } else {
            format!("不支持的授权格式版本 {}", claims.v)
        });
    }
    Ok(claims)
}

/// 导入授权文本：验签通过才写入 `license.key`
///
/// 证书链按原样多行保存，下次启动照样整链校验。
pub fn import_text(text: &str) -> Result<License, String> {
    let license = verify_text(text)?;
    let claims = &license.claims;
    if claims.is_expired() {
        return Err(format!(
            "这份授权已于 {} 到期",
            claims.exp.map(format_time).unwrap_or_default()
        ));
    }
    if claims.feature != FEATURE_DEBUG {
        return Err(format!("这份授权不包含调试模式: {}", claims.feature));
    }

    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {e}"))?;
    std::fs::write(license_path(), text.trim())
        .map_err(|e| format!("保存授权文件失败: {e}"))?;
    // 刚导入就别拿旧的「最晚时间」挡着了
    let _ = std::fs::write(seen_path(), now_unix().to_string());
    Ok(license)
}

/// 删除已导入的授权
pub fn remove() -> std::io::Result<()> {
    match std::fs::remove_file(license_path()) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// 用私钥签一份授权，供 tools 里的签发程序调用
pub fn sign(claims: &Claims, seed: &[u8; 32]) -> Result<String, String> {
    let payload = serde_json::to_vec(claims).map_err(|e| format!("序列化失败: {e}"))?;
    let key = SigningKey::from_bytes(seed);
    let signature = key.sign(&payload);
    Ok(format!(
        "{}.{}",
        STANDARD.encode(&payload),
        STANDARD.encode(signature.to_bytes())
    ))
}

/// 解析 base64 的 32 字节私钥种子
pub fn decode_seed(text: &str) -> Result<[u8; 32], String> {
    let bytes = STANDARD
        .decode(text.trim())
        .map_err(|_| "私钥不是合法的 base64".to_string())?;
    bytes.try_into().map_err(|_| "私钥长度不对（应为 32 字节）".to_string())
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Unix 秒转本地时间 `yyyy-mm-dd HH:MM`
pub fn format_time(ts: i64) -> String {
    let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(ts) else {
        return "未知时间".to_string();
    };
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let dt = dt.to_offset(offset);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute()
    )
}