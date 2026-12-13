use directories::BaseDirs;
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tracing_appender::rolling;
use tracing_subscriber::{fmt, prelude::*};

/// 界面里保留的最大行数。超了就丢最早的非关键行，保证 WARN / ERROR 不会被刷掉。
const MAX_LINES: usize = 1000;

/// 日志级别。内存缓冲只收 INFO 及以上，DEBUG 只在调试模式下显示，TRACE 一律丢掉。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    /// 只在调试模式下才有的细粒度记录
    Debug,
}

impl LogLevel {
    /// 关键日志：缓冲区满时优先保留
    pub fn important(self) -> bool {
        matches!(self, LogLevel::Warn | LogLevel::Error)
    }
}

pub struct LogLine {
    /// 带 ANSI 颜色码的原始行，界面据此上色
    pub text: String,
    pub level: LogLevel,
}

/// 内存日志缓冲：按行切分、按级别保留、满时先丢 INFO
pub struct LogStore {
    lines: VecDeque<LogLine>,
    /// 还没凑成整行的半截内容（tracing 可能分多次 write）
    pending: String,
    /// 因为缓冲区满被丢弃的行数
    dropped: usize,
}

impl Default for LogStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LogStore {
    pub fn new() -> Self {
        Self {
            lines: VecDeque::with_capacity(MAX_LINES),
            pending: String::new(),
            dropped: 0,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.pending.clear();
        self.dropped = 0;
    }

    /// 收一段写入内容，凑够整行再入库
    fn feed(&mut self, text: &str) {
        self.pending.push_str(text);
        while let Some(pos) = self.pending.find('\n') {
            let line: String = self.pending.drain(..=pos).collect();
            self.push_line(line.trim_end_matches(['\n', '\r']).to_string());
        }
        // 万一某次写入不带换行又一直不补，别让 pending 无限长
        if self.pending.len() > 8192 {
            self.pending.clear();
        }
    }

    fn push_line(&mut self, line: String) {
        if line.trim().is_empty() {
            return;
        }
        let Some(level) = classify(&line) else {
            // TRACE 和其他噪声不进界面（DEBUG 只在调试模式下才认得出来）
            return;
        };

        if self.lines.len() >= MAX_LINES {
            // 先找最早的非关键行丢；全都很关键时才动最老的
            let victim = self
                .lines
                .iter()
                .position(|l| !l.level.important())
                .unwrap_or(0);
            self.lines.remove(victim);
            self.dropped += 1;
        }
        self.lines.push_back(LogLine { text: line, level });
    }
}

pub type LogBuffer = Arc<Mutex<LogStore>>;

#[derive(Clone)]
struct MemoryWriter(LogBuffer);

impl Write for MemoryWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        if let Ok(mut store) = self.0.lock() {
            store.feed(&text);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 日志目录（Windows 上是 %APPDATA%\SimpleLogin\logs）
pub fn log_dir() -> PathBuf {
    BaseDirs::new()
        .map(|d| d.data_dir().join("SimpleLogin").join("logs"))
        .unwrap_or_else(|| PathBuf::from("logs"))
}

/// 每次启动生成一个新的日志文件名：`yy-mm-dd_HH-mm-ss_SimpleLogin.log`
///
/// 原来按天滚动，一天里多次启动都写同一个文件，排查时对不上具体时刻；
/// 文件名里带时分秒后一次启动一个文件。注意 Windows 不允许文件名带冒号，
/// 所以时间部分用连字符分隔。
fn log_file_name() -> String {
    let now = time::OffsetDateTime::now_local()
        .unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:02}-{:02}-{:02}_{:02}-{:02}-{:02}_SimpleLogin.log",
        now.year().rem_euclid(100),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// 只留最近 14 个日志文件，旧的按修改时间删掉
fn prune_old_logs(dir: &std::path::Path) {
    const KEEP: usize = 14;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .ends_with("_SimpleLogin.log")
        })
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, e.path()))
        })
        .collect();

    if files.len() <= KEEP {
        return;
    }

    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(&path);
    }
}

pub fn init_logging(log_buffer: LogBuffer) -> tracing_appender::non_blocking::WorkerGuard {
    let log_dir = log_dir();
    std::fs::create_dir_all(&log_dir).ok();

    // 一次启动一个文件，不再按天合并
    let file_name = log_file_name();
    let file_appender = rolling::Builder::new()
        .rotation(rolling::Rotation::NEVER)
        .filename_prefix(&file_name)
        .build(&log_dir)
        .unwrap_or_else(|_| rolling::daily(&log_dir, "simplelogin.log"));
    prune_old_logs(&log_dir);
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    // 级别策略：
    // - 依赖库只在 WARN 及以上出现，避免 reqwest / eframe 的 INFO 把我们的记录淹掉
    //   （wgpu 的两个 crate 连 WARN 都太吵，压到 ERROR）
    // - 自己的 crate：发布模式记 INFO，调试模式记 DEBUG
    // 用 FilterFn 而不是 EnvFilter，是为了让级别跟着运行时开关走：
    // 设置里切换调试模式后立刻生效，不必重启进程。
    let filter = tracing_subscriber::filter::FilterFn::new(keep_event);

    let memory_writer = MemoryWriter(log_buffer);

    tracing_subscriber::registry()
        .with(fmt::layer().with_writer(std::io::stdout)) // 输出到控制台
        .with(fmt::layer().with_ansi(false).with_writer(non_blocking)) // 输出到文件
        .with(fmt::layer().with_ansi(true).with_writer(move || memory_writer.clone()))
        .with(filter)
        .init();

    tracing::info!("日志系统就绪，文件: {}", log_dir.join(&file_name).display());
    tracing::info!("运行模式: {}", if simple_login::mode::is_debug() { "调试" } else { "发布" });

    // 崩溃这类最关键的信息原本只打去 stderr，GUI 程序根本看不到，这里接管一下
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("程序发生异常: {info}");
        default_hook(info);
    }));

    guard
}

/// 逐条决定某个事件要不要记。调一次开关就换个结果，不需要重建 subscriber。
fn keep_event(meta: &tracing::Metadata<'_>) -> bool {
    use tracing::Level;

    let level = *meta.level();
    let target = meta.target();

    if target.starts_with("wgpu_core") || target.starts_with("wgpu_hal") {
        return level <= Level::ERROR;
    }

    if target.starts_with("simple_login") {
        return match level {
            Level::ERROR | Level::WARN | Level::INFO => true,
            // 调试模式下才收 DEBUG；环境变量保留给「不想改配置只想临时抓一份」的场合
            Level::DEBUG => simple_login::mode::is_debug() || debug_log_requested(),
            Level::TRACE => false,
        };
    }

    level <= Level::WARN
}

/// 发布版是否被显式要求输出 debug 日志（SIMPLELOGIN_DEBUG_LOG=1/true）
fn debug_log_requested() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        std::env::var("SIMPLELOGIN_DEBUG_LOG")
            .map(|v| {
                let v = v.trim();
                v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
            })
            .unwrap_or(false)
    })
}

/// 按 tracing 的固定格式挑级别：`2026-12-11T00:50:57.278094Z  INFO module: msg`
/// 认不出来的一律当噪声丢掉
fn classify(line: &str) -> Option<LogLevel> {
    let plain = strip_ansi(line);
    // 只在前缀里找，避免正文里出现 "ERROR" 字样被误判
    let head: String = plain.chars().take(48).collect();
    if head.contains(" ERROR ") {
        Some(LogLevel::Error)
    } else if head.contains(" WARN ") {
        Some(LogLevel::Warn)
    } else if head.contains(" INFO ") {
        Some(LogLevel::Info)
    } else if head.contains(" DEBUG ") && simple_login::mode::is_debug() {
        Some(LogLevel::Debug)
    } else {
        None
    }
}

/// 去掉 ANSI 颜色码，便于判断级别与做去重比较
pub fn strip_ansi(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for cc in chars.by_ref() {
                    if cc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// 去掉行首的时间戳，用于判断两行是不是同一件事的重复
pub fn message_part(line: &str) -> String {
    let plain = strip_ansi(line);
    match plain.find('Z') {
        Some(pos) if pos < 32 => plain[pos + 1..].trim_start().to_string(),
        _ => plain.trim().to_string(),
    }
}