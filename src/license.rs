//! 调试模式授权（证书链）
//!
//! 授权文件是一行一张证书的文本链：叶证书在前、根证书在最后，每行
//! `<base64(JSON 载荷)>.<base64(Ed25519 签名)>`，签名覆盖载荷原始字节。
//!
//! 4.0.0 起老的单张授权（v1）已经废除：只认能一路溯源到内置根公钥
//! （`src/certchain.rs` 的 `ROOT_KEYS`）的证书链，签发工具是
//! `tools/certchain.py` 与 `tools/certchain_gui.py`。

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::certchain::{self, Cert};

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
    /// 宣传者：能签发 L2 证书，但自身权限与 L2 完全一致（issue #39）
    L2_5IssueAdmin,
    /// 仅维护者本人
    L3Owner,
}

impl Level {
    pub const ALL: [Level; 4] = [
        Level::L1User,
        Level::L2Admin,
        Level::L2_5IssueAdmin,
        Level::L3Owner,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Level::L1User => "L1-User",
            Level::L2Admin => "L2-Admin",
            Level::L2_5IssueAdmin => "L2.5-IssueAdmin",
            Level::L3Owner => "L3-Owner",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Level::L1User => "学生",
            Level::L2Admin => "老师或其他高级人员",
            Level::L2_5IssueAdmin => "宣传者（可签发 L2，权限同 L2）",
            Level::L3Owner => "仅维护者",
        }
    }

    /// 接受 `L1` / `L1-User` / `l1-user` 这几种写法
    pub fn parse(text: &str) -> Option<Level> {
        let key = text.trim().to_ascii_lowercase();
        let key = key.split(['-', '_', ' ']).next().unwrap_or_default();
        match key {
            "l1" | "l1user" | "user" => Some(Level::L1User),
            // L2.5 要排在 l2 之前判：分段后是 "l2.5"，不会跟 "l2" 撞
            "l2.5" | "l2.5issueadmin" | "l25" | "l25issueadmin" => Some(Level::L2_5IssueAdmin),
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
    data_dir().join("license.lc")
}

/// 4.0.0 之前的老格式授权文件，启动时挪到一边留档
fn legacy_license_path() -> PathBuf {
    data_dir().join("license.key")
}

/// 「见过的最晚时间」记录，用来发现系统时钟被往回调
fn seen_path() -> PathBuf {
    data_dir().join("license.seen")
}

/// 启动时读取并校验授权文件
pub fn load() -> LicenseState {
    // 老格式授权已废除，留着只会让人以为还能用，改名留档即可
    let legacy = legacy_license_path();
    if legacy.is_file() && !license_path().exists() {
        let _ = std::fs::rename(&legacy, data_dir().join("license.key.old"));
    }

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
/// 只认证书链（v2）：一行一张证书，叶在前、根在后，叶证书必须是 L1/L2/L3。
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

    if lines.len() == 1 {
        return Err(if payload_version(lines[0]) == Some(1) {
            "这是老格式授权，4.0.0 起已废除，请改用 .lc 证书链".to_string()
        } else {
            "证书链不完整：.lc 文件应一行一张证书，叶证书在前、根证书在最后".to_string()
        });
    }

    verify_chain_text(&lines.join("\n"))
}

/// 只看载荷里的 `v`，用来认出老格式授权（只用于给出准确的报错）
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

    // 防跳级：没有绑定行、或绑定行与这份文件对不上，一律当无效。
    // 否则把最上面那张证书删掉，剩下的就是上级的合法链，等于直接提权
    let bind = certchain::parse_bind(text)?.ok_or_else(|| {
        "这份授权缺少防跳级绑定行（旧格式）：把第一行那张证书删掉就能冒充上级。\
         请让管理员用 `python tools/certchain.py rebind --chain <文件> --key <你的私钥>` 重新导出一份"
            .to_string()
    })?;
    certchain::verify_bind(&bind, &chain)?;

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


/// 导入授权文本：验签通过才写入 `license.lc`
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