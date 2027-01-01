//! 公告：启动时从云端拉取、本地缓存、已读记录
//!
//! 数据源是 `simplelogin.wrh6.qzz.io/notice.json`，正文以仓库里的
//! `notice/notice.json` 为准（改文件推一次 master 就生效）。格式：
//!
//! ```json
//! {
//!   "updated": "2027-01-02T10:00:00+08:00",
//!   "notices": [
//!     {
//!       "id": "2027-01-02-notice",
//!       "title": "公告系统上线",
//!       "level": "info",              // info / warn / critical
//!       "time": "2027-01-02T10:00:00+08:00",
//!       "body": "Markdown 正文",
//!       "link": "https://...",        // 可选
//!       "link_text": "查看详情",       // 可选
//!       "popup": true                 // 可选，启动时是否弹窗，默认 true
//!     }
//!   ]
//! }
//! ```
//!
//! 解析刻意做得很宽松：字段名叫 title / name / headline 都认，
//! 时间写 Unix 秒、毫秒或者 ISO 字符串都认，个别条目写坏了只丢那一条，
//! 不影响整块公告——服务端内容不该因为一个手误把界面搞空。

use std::path::PathBuf;
use std::time::Duration;

use crate::license::{data_dir, now_unix};

/// 公告地址
pub const NOTICE_URL: &str = "https://simplelogin.wrh6.qzz.io/notice.json";
/// 拉取超时。启动时后台跑，不能让界面等
const FETCH_TIMEOUT: Duration = Duration::from_secs(6);
/// 一次最多认这么多条，防止有人往 JSON 里塞一万条把界面拖死
const MAX_NOTICES: usize = 50;
/// 单条正文的最大字符数，超了截断
const MAX_BODY_CHARS: usize = 12000;
/// 已读记录最多留这么多条，再多的旧 id 直接丢掉
pub const MAX_READ_IDS: usize = 200;

/// 公告等级：只影响徽标颜色，不改排版
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Critical,
}

impl Level {
    fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "warn" | "warning" | "注意" | "提醒" => Level::Warn,
            "critical" | "danger" | "error" | "important" | "重要" => Level::Critical,
            _ => Level::Info,
        }
    }

    /// 徽标上的字
    pub fn label(self) -> &'static str {
        match self {
            Level::Info => "公告",
            Level::Warn => "注意",
            Level::Critical => "重要",
        }
    }
}

/// 一条公告
#[derive(Debug, Clone)]
pub struct Notice {
    pub id: String,
    pub title: String,
    pub level: Level,
    /// Unix 秒；迟早不写就是 None，排序时排到最后
    pub time: Option<i64>,
    /// Markdown 正文
    pub body: String,
    pub link: Option<String>,
    pub link_text: String,
    /// 启动时要不要弹窗提醒
    pub popup: bool,
}

/// 一整块公告
#[derive(Debug, Clone, Default)]
pub struct Board {
    pub notices: Vec<Notice>,
    /// 服务端标注的更新时间
    pub updated: Option<i64>,
    /// 这份内容是什么时候拉到的（缓存回落时要用它说明「可能有点旧」）
    pub fetched_at: i64,
}

impl Board {
    /// 解析服务端返回的 JSON，尽量宽松
    pub fn parse(text: &str) -> Result<Board, String> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("公告 JSON 解析失败: {e}"))?;

        // 兼容 {code, data:{notices:[...]}} 和直接用 {notices:[...]}、裸数组
        let root = value.get("data").filter(|v| v.is_object()).unwrap_or(&value);
        let array = root
            .get("notices")
            .or_else(|| root.get("items"))
            .or_else(|| root.get("list"))
            .and_then(|v| v.as_array())
            .or_else(|| value.as_array())
            .ok_or_else(|| "公告 JSON 里没有 notices 数组".to_string())?;

        let updated = root.get("updated").and_then(parse_ts);

        let mut notices = Vec::new();
        for (idx, item) in array.iter().take(MAX_NOTICES).enumerate() {
            let Some(title) = str_field(item, &["title", "name", "headline"]) else {
                // 没标题的条目没法显示，跳过
                continue;
            };
            let time = item
                .get("time")
                .or_else(|| item.get("date"))
                .or_else(|| item.get("created"))
                .or_else(|| item.get("published"))
                .and_then(parse_ts);
            let level = Level::parse(
                &str_field(item, &["level", "type", "severity"]).unwrap_or_default(),
            );
            let body = str_field(item, &["body", "content", "text", "markdown", "desc", "description"])
                .unwrap_or_default();
            let body: String = body.chars().take(MAX_BODY_CHARS).collect();

            // 没有 id 就造一个稳定的：时间和标题都没了就按序号，保证同一份内容每次生成的 id 一致
            let id = str_field(item, &["id", "key", "uid"]).unwrap_or_else(|| {
                format!("auto-{}-{}", time.unwrap_or(0), idx)
            });

            notices.push(Notice {
                id,
                title,
                level,
                time,
                body,
                link: str_field(item, &["link", "url", "href"]),
                link_text: str_field(item, &["link_text", "linkText", "link_label"])
                    .unwrap_or_else(|| "查看详情".to_string()),
                popup: item
                    .get("popup")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            });
        }

        // 新的排前面，没写时间的沉底
        notices.sort_by_key(|n| std::cmp::Reverse(n.time.unwrap_or(i64::MIN)));

        Ok(Board {
            notices,
            updated,
            fetched_at: now_unix(),
        })
    }

    /// 未读的公告（按渲染顺序）
    pub fn unread<'a>(&'a self, read: &'a [String]) -> impl Iterator<Item = &'a Notice> + 'a {
        self.notices
            .iter()
            .filter(move |n| !is_read(read, &n.id))
    }

    /// 未读条数
    pub fn unread_count(&self, read: &[String]) -> usize {
        self.notices.iter().filter(|n| !is_read(read, &n.id)).count()
    }
}

/// 这条公告读过没有
pub fn is_read(read: &[String], id: &str) -> bool {
    read.iter().any(|r| r.as_str() == id)
}

/// 记成已读：去重，并且只保留最近的 MAX_READ_IDS 条
pub fn mark_read(read: &mut Vec<String>, id: &str) {
    if is_read(read, id) {
        return;
    }
    read.push(id.to_string());
    if read.len() > MAX_READ_IDS {
        let excess = read.len() - MAX_READ_IDS;
        read.drain(0..excess);
    }
}

// ==========================================
// 缓存
// ==========================================

fn cache_path() -> PathBuf {
    data_dir().join("notice_cache.json")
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

/// 上次成功拉到的那份公告。启动时先用它顶上，界面不至于空着等网络
pub fn cached() -> Option<Board> {
    let (at, body) = read_cache()?;
    let mut board = Board::parse(&body).ok()?;
    board.fetched_at = at;
    Some(board)
}

/// 联网拉取，成功就刷新缓存
pub fn fetch() -> Result<Board, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .user_agent(concat!("SimpleLogin/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("创建请求失败: {e}"))?;

    let resp = client
        .get(NOTICE_URL)
        .send()
        .map_err(|e| format!("连接公告服务器失败: {e}"))?
        .error_for_status()
        .map_err(|e| format!("公告服务器返回异常: {e}"))?;

    let body = resp.text().map_err(|e| format!("读取公告失败: {e}"))?;
    let board = Board::parse(&body)?;
    write_cache(&body);
    Ok(board)
}

/// 启动时在后台拉一次公告，结果通过 channel 回给界面
///
/// 和黑名单同步一个套路：界面不等它，先用缓存渲染，回来了再换新的。
pub fn sync_in_background() -> std::sync::mpsc::Receiver<Result<Board, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = fetch();
        match &result {
            Ok(board) => tracing::info!("公告拉取完成，共 {} 条", board.notices.len()),
            Err(e) => tracing::warn!("公告拉取失败，继续用本地缓存：{e}"),
        }
        let _ = tx.send(result);
    });
    rx
}

// ==========================================
// 字段解析
// ==========================================

fn str_field(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|v| v.as_str()) {
            let text = text.trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

/// Unix 秒 / 毫秒 / ISO 字符串都认
fn parse_ts(value: &serde_json::Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    if let Some(f) = value.as_f64() {
        let n = f as i64;
        return Some(if n > 100_000_000_000 { n / 1000 } else { n });
    }
    parse_iso(value.as_str()?.trim())
}

/// `2027-01-02T10:00:00+08:00` / `2027-01-02 10:00` / `2027-01-02` 都认
fn parse_iso(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    let (date_part, rest) = match text.find(['T', ' ']) {
        Some(i) => (&text[..i], text[i + 1..].trim()),
        None => (text, ""),
    };

    let mut date = date_part.split('-');
    let year: i64 = date.next()?.trim().parse().ok()?;
    let month: i64 = date.next()?.trim().parse().ok()?;
    let day: i64 = date.next()?.trim().parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (time_part, offset_secs) = split_offset(rest);
    let mut clock = time_part.split(':');
    let hour: i64 = clock.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let minute: i64 = clock.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let second: i64 = clock.next().unwrap_or("0").trim().parse().unwrap_or(0);

    let days = days_from_civil(year, month as u32, day as u32);
    Some(days * 86400 + hour * 3600 + minute * 60 + second - offset_secs)
}

/// 把时间尾巴切成「时刻」和「时区偏移（秒）」
fn split_offset(rest: &str) -> (&str, i64) {
    let rest = rest.trim();
    let rest = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')).unwrap_or(rest);
    // 日期部分已经切掉了，剩下的 +/- 只可能是时区偏移
    if let Some(idx) = rest.rfind(['+', '-']) {
        let (clock, offset) = rest.split_at(idx);
        return (clock.trim(), parse_offset(offset));
    }
    (rest, 0)
}

fn parse_offset(text: &str) -> i64 {
    let sign: i64 = if text.starts_with('-') { -1 } else { 1 };
    let body = text.trim_start_matches(['+', '-']);
    let mut parts = body.split(':');
    let hour: i64 = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
    let minute: i64 = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
    sign * (hour * 3600 + minute * 60)
}

/// 年月日 → 距 1970-01-01 的天数（Howard Hinnant 的算法，省一个日历库）
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_时间能换算成_unix() {
        // 2027-01-02 10:00:00 +08:00 == 2027-01-02 02:00:00 UTC
        assert_eq!(parse_iso("2027-01-02T10:00:00+08:00"), Some(1798855200));
        assert_eq!(parse_iso("2027-01-02T02:00:00Z"), Some(1798855200));
        assert_eq!(parse_iso("2027-01-02 02:00"), Some(1798855200));
        // 只写日期当 0 点算
        assert_eq!(parse_iso("2027-01-02"), Some(1798848000));
        assert_eq!(parse_iso("乱七八糟"), None);
    }

    #[test]
    fn 缺字段的条目被跳过_其余照常() {
        let text = r#"{"notices":[
            {"title":"有标题","level":"warn","time":1798855200},
            {"level":"info"},
            {"name":"用 name 也行","popup":false}
        ]}"#;
        let board = Board::parse(text).unwrap();
        assert_eq!(board.notices.len(), 2);
        assert_eq!(board.notices[0].title, "有标题");
        assert_eq!(board.notices[0].level, Level::Warn);
        assert!(board.notices[0].popup);
        assert_eq!(board.notices[1].title, "用 name 也行");
        assert!(!board.notices[1].popup);
    }

    #[test]
    fn 裸数组和_data_包装都能读() {
        assert_eq!(Board::parse(r#"[{"title":"a"}]"#).unwrap().notices.len(), 1);
        assert_eq!(
            Board::parse(r#"{"code":0,"data":{"notices":[{"title":"b"}]}}"#)
                .unwrap()
                .notices
                .len(),
            1
        );
        assert!(Board::parse(r#"{"code":0,"notices":[]}"#).unwrap().notices.is_empty());
        assert!(Board::parse("不是 json").is_err());
    }

    #[test]
    fn 已读记录会裁到上限() {
        let mut read = Vec::new();
        for i in 0..(MAX_READ_IDS + 20) {
            mark_read(&mut read, &format!("id-{i}"));
        }
        assert_eq!(read.len(), MAX_READ_IDS);
        // 最早的那批已经被丢掉，最新的还在
        assert!(!is_read(&read, "id-0"));
        assert!(is_read(&read, &format!("id-{}", MAX_READ_IDS + 19)));
        // 重复记不会变长
        let before = read.len();
        mark_read(&mut read, &format!("id-{}", MAX_READ_IDS + 19));
        assert_eq!(read.len(), before);
    }
}
