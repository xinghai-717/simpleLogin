use directories::BaseDirs;
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tracing_appender::rolling;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

/// 界面里保留的最大行数。超了就丢最早的非关键行，保证 WARN / ERROR 不会被刷掉。
const MAX_LINES: usize = 1000;

/// 日志级别。内存缓冲只收 INFO 及以上，DEBUG / TRACE 只进文件。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// 关键日志：缓冲区满时优先保留
    pub fn important(self) -> bool {
        !matches!(self, LogLevel::Info)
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
            // DEBUG / TRACE 以及其他噪声不进界面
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

pub fn init_logging(log_buffer: LogBuffer) -> tracing_appender::non_blocking::WorkerGuard {
    let log_dir = log_dir();
    std::fs::create_dir_all(&log_dir).ok();

    // 按天滚动文件输出，只留最近 14 天，免得日志目录越堆越大
    let file_appender = rolling::Builder::new()
        .rotation(rolling::Rotation::DAILY)
        .filename_prefix("simplelogin.log")
        .max_log_files(14)
        .build(&log_dir)
        .unwrap_or_else(|_| rolling::daily(&log_dir, "simplelogin.log"));
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    // 级别策略：
    // - 依赖库只在 WARN 及以上出现，避免 reqwest / eframe 的 INFO 把我们的记录淹掉
    // - 自己的 crate 发布版记 INFO，DEBUG 构建记 DEBUG
    // - 发布版要临时抓细节，启动前设 SIMPLELOGIN_DEBUG_LOG=1
    let filter = if cfg!(debug_assertions) || debug_log_requested() {
        EnvFilter::new("warn,wgpu_core=error,wgpu_hal=error,simple_login=debug")
    } else {
        EnvFilter::new("warn,wgpu_core=error,wgpu_hal=error,simple_login=info")
    };

    let memory_writer = MemoryWriter(log_buffer);

    tracing_subscriber::registry()
        .with(fmt::layer().with_writer(std::io::stdout)) // 输出到控制台
        .with(fmt::layer().with_ansi(false).with_writer(non_blocking)) // 输出到文件
        .with(fmt::layer().with_ansi(true).with_writer(move || memory_writer.clone()))
        .with(filter)
        .init();

    tracing::info!("日志系统就绪，目录: {}", log_dir.display());

    // 崩溃这类最关键的信息原本只打去 stderr，GUI 程序根本看不到，这里接管一下
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("程序发生异常: {info}");
        default_hook(info);
    }));

    guard
}

/// 发布版是否被显式要求输出 debug 日志（SIMPLELOGIN_DEBUG_LOG=1/true）
fn debug_log_requested() -> bool {
    std::env::var("SIMPLELOGIN_DEBUG_LOG")
        .map(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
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