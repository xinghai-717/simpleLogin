//! 云端证书黑名单：拉取、本地缓存与命中判断
//!
//! 地址是 `simplelogin.wrh6.qzz.io/cert/ban.json`，内容是
//! `{"code":2,"data":{"Ban_1":{"Reason":"..","Key":".."}}}`。
//!
//! 联网失败的策略（已和需求对齐）：
//! - 有缓存且不超过 7 天 → 用缓存
//! - 有缓存但超过 7 天 → 拒绝导入，提示联网
//! - 从来没拉成功过（等于黑名单还没启用）→ 放行，界面上注明未校验

use std::path::PathBuf;
use std::time::Duration;

use crate::certchain::{BanList, Cert};
use crate::license::{data_dir, now_unix};

/// 黑名单地址
pub const BAN_URL: &str = "https://simplelogin.wrh6.qzz.io/cert/ban.json";
/// 缓存最长可用 7 天
pub const CACHE_MAX_AGE: i64 = 7 * 24 * 3600;
/// 拉取超时，导入时同步请求，不能让人等太久
const FETCH_TIMEOUT: Duration = Duration::from_secs(4);

/// 导入时的判定结果
#[derive(Debug, Clone)]
pub enum BanCheck {
    /// 干净，可以导入
    Clean,
    /// 链上有证书被拉黑
    Banned {
        /// 被拉黑那张证书的主体
        subject: String,
        /// 云端给的原因
        reason: String,
        /// 是不是只有上级被拉黑（叶证书本身没中）
        by_parent: bool,
    },
    /// 有缓存但过期，且这次没连上
    Stale(String),
    /// 从未成功拉取过，这次也没连上
    NeverFetched(String),
}

fn cache_path() -> PathBuf {
    data_dir().join("ban_cache.json")
}

/// 缓存文件：拉取时间 + 原始 JSON
fn read_cache() -> Option<(i64, String)> {
    let text = std::fs::read_to_string(cache_path()).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let at = value.get("fetched_at")?.as_i64()?;
    let body = value.get("body")?.as_str()?.to_string();
    Some((at, body))
}

fn write_cache(body: &str) {
    let payload = serde_json::json!({ "fetched_at": now_unix(), "body": body });
    if let Ok(text) = serde_json::to_string(&payload) {
        let _ = std::fs::create_dir_all(data_dir());
        let _ = std::fs::write(cache_path(), text);
    }
}

/// 任意年龄的缓存，用来在界面上给被拉黑的证书打标记
pub fn cached_any() -> Option<BanList> {
    let (_, body) = read_cache()?;
    BanList::from_json(&body).ok()
}

/// 只用本地缓存判断是否被拉黑：不联网、不阻塞。
/// 启动、登录这种不能等 4 秒的地方用它，返回 (被拉黑的主体, 原因, 是否只是上级中招)。
pub fn cached_hit(chain: &[Cert]) -> Option<(String, String, bool)> {
    if chain.is_empty() {
        return None;
    }
    let list = cached_any()?;
    let (cert, reason) = list.first_hit(chain)?;
    let by_parent = chain
        .first()
        .map(|leaf| list.reason_for(leaf).is_none())
        .unwrap_or(false);
    Some((cert.payload.subject.clone(), reason.to_string(), by_parent))
}

/// 被拉黑时的统一提示，登录和导入共用一套说法
pub fn banned_message(subject: &str, reason: &str, by_parent: bool) -> String {
    let head = if by_parent {
        "此证书的上级证书已被软件管理员拉黑,如您有疑问请联系软件管理员."
    } else {
        "您的证书已被软件管理员拉黑,如您有疑问请联系软件管理员."
    };
    format!("{head}（{subject}：{reason}）")
}

/// 联网拉取，成功就刷新缓存
pub fn fetch() -> Result<BanList, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("创建请求失败: {e}"))?;

    let resp = client
        .get(BAN_URL)
        .send()
        .map_err(|e| format!("连接黑名单服务器失败: {e}"))?
        .error_for_status()
        .map_err(|e| format!("黑名单服务器返回异常: {e}"))?;

    let body = resp.text().map_err(|e| format!("读取黑名单失败: {e}"))?;
    let list = BanList::from_json(&body)?;
    write_cache(&body);
    Ok(list)
}

/// 启动时在后台同步一次云端黑名单（issue #32）
///
/// 界面不等它：启动先用本地缓存判断，同步结果通过 channel 回给界面，
/// 拿到后重新判断当前授权是否已被拉黑。拉取失败只记日志，继续用缓存。
pub fn sync_in_background() -> std::sync::mpsc::Receiver<Result<BanList, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = fetch();
        match &result {
            Ok(list) => tracing::info!("启动同步云端黑名单完成，共 {} 条", list.entries.len()),
            Err(e) => tracing::warn!("启动同步云端黑名单失败，继续用本地缓存：{e}"),
        }
        let _ = tx.send(result);
    });
    rx
}

/// 导入前检查整条链
///
/// `chain` 是叶在前、根在后的证书链；老格式（v1）没有链，直接算干净。
pub fn check_chain(chain: &[Cert]) -> BanCheck {
    if chain.is_empty() {
        return BanCheck::Clean;
    }

    let now = now_unix();
    let cached = read_cache();
    let cached_age = cached.as_ref().map(|(at, _)| now - at);

    let list = match cached.as_ref() {
        Some((at, body)) if now - at <= CACHE_MAX_AGE => match BanList::from_json(body) {
            Ok(list) => Some(list),
            Err(_) => fetch().ok(),
        },
        _ => fetch().ok(),
    };

    if let Some(list) = list {
        return match list.first_hit(chain) {
            Some((cert, reason)) => BanCheck::Banned {
                subject: cert.payload.subject.clone(),
                reason: reason.to_string(),
                by_parent: chain
                    .first()
                    .map(|leaf| list.reason_for(leaf).is_none())
                    .unwrap_or(false),
            },
            None => BanCheck::Clean,
        };
    }

    // 没拉到：看有没有过期缓存可以兜一下（只在界面标记用，导入仍然拦）
    match cached_age {
        Some(age) if age > CACHE_MAX_AGE => BanCheck::Stale(format!(
            "黑名单缓存已 {} 天没更新，请联网后再导入",
            age / 86400
        )),
        Some(_) => BanCheck::Stale("黑名单缓存读不出来，也没连上服务器，请联网后重试".to_string()),
        None => BanCheck::NeverFetched(
            "没能连接黑名单服务器，本次未校验黑名单".to_string(),
        ),
    }
}
