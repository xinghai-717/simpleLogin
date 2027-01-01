//! 自带的更新包下载与安装
//!
//! # 为什么不用 shipup 的下载器
//! 用户实测：同一条清单链接，shipup 只有 443 KB/s（8 路分片版本），手动单线程能到 10 MB/s 以上。
//! 分片慢的原因是边缘缓存不存 206（已改成整包），但整包仍走不到那个速度，剩下的差异在客户端本身：
//! shipup 建的 `reqwest` 客户端什么都没配——不锁 HTTP 版本、64 KiB 小缓冲、超时很短。
//! 这里照 curl 的做法重写一条：
//!
//! - 强制 HTTP/1.1（`http1_only`），单条 TCP 连接，窗口交给系统 TCP 栈自己调
//!   （HTTP/2 的单流吞吐 ≈ 流窗口 / RTT，高 RTT 链路上会被压得很低，锁死 h1.1 就没这问题）
//! - 256 KiB 读缓冲，减少系统调用次数
//! - 断点续传（`Range: bytes=<已有字节>-`），失败可按剩余部分重试
//! - 下完自己算 sha256，清单给的摘要对不上就直接报错，不落盘给安装
//!
//! # 安装
//! Windows 上进程跑起来之后 exe 本体是被锁住的（不能覆盖写），但**可以改名**。
//! 所以安装就是：当前 exe → 改名为 `*.old`（留一份回滚备份）→ 新包挪到原位置 →
//! 交给 `restart` 模块拉起新进程。任何一步失败都把备份改回来，程序还能继续用。

use crate::update_manager::{InstallStage, UpdateMessage, UpdateState};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// 单次 read 的缓冲大小。比 shipup 的 64 KiB 大四倍，系统调用与回调都少
const READ_BUFFER: usize = 256 * 1024;
/// 建连超时：连不上就别干等着
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次请求的总时长上限。失败会带 Range 续传重试，所以这里给得宽松
const TOTAL_TIMEOUT: Duration = Duration::from_secs(1800);
/// 进度推送间隔（界面刷新不用更密）
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
/// 最多尝试次数（每次失败都从已有字节处续传）
const MAX_ATTEMPTS: u32 = 4;

/// 下载过程中的事件，调用方自己决定是喂给界面还是打到 stdout
pub enum Event {
    /// 响应头拿到了，开始读正文
    Started { total: Option<u64>, resumed_from: u64 },
    /// 进度（每 150 ms 最多一次）
    Progress {
        downloaded: u64,
        total: Option<u64>,
        percent: f32,
        speed: u64,
    },
    /// 正文读完了，开始算 sha256
    Verifying,
}

/// 下载结果
pub struct DownloadOutcome {
    /// 校验通过、可以直接安装的临时文件
    pub path: PathBuf,
    /// 包体字节数
    pub bytes: u64,
    /// 下载 + 校验耗时（秒）
    pub seconds: f64,
}

/// 暂存目录：系统 temp 下单独一层，卸载时一起被清掉也无所谓
pub fn staging_dir() -> PathBuf {
    std::env::temp_dir().join("simplelogin_update")
}

fn partial_path(version: &str) -> PathBuf {
    staging_dir().join(format!("simplelogin-{version}.exe.part"))
}

fn final_path(version: &str) -> PathBuf {
    staging_dir().join(format!("simplelogin-{version}.exe"))
}

/// 清掉暂存目录里不属于 `keep_version` 的旧包，防止几十 MB 的包越积越多
pub fn cleanup_staging(keep_version: Option<&str>) {
    let dir = staging_dir();
    let Ok(entries) = fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let keep = match keep_version {
            Some(version) => name.contains(version),
            None => false,
        };
        if !keep {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn build_client() -> Result<reqwest::blocking::Client, String> {
    let ua = format!("SimpleLogin/{}", env!("CARGO_PKG_VERSION"));
    reqwest::blocking::Client::builder()
        // 关键一行：不走 HTTP/2。h2 的单流窗口在高 RTT 链路上就是吞吐天花板
        .http1_only()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .user_agent(ua)
        .build()
        .map_err(|e| format!("创建下载客户端失败：{e}"))
}

fn cancelled(cancel: Option<&Arc<AtomicBool>>) -> bool {
    cancel
        .map(|flag| flag.load(Ordering::Relaxed))
        .unwrap_or(false)
}

/// 下载 + 校验，返回可直接安装的本地文件。
///
/// 每次失败都会从已有字节处续传，最多 [`MAX_ATTEMPTS`] 次；
/// 写文件的顺序是「先 .part，校验通过再改名」，半截的包不会被误当成可安装产物。
pub fn download(
    version: &str,
    url: &str,
    sha256: &str,
    size: Option<u64>,
    cancel: Option<&Arc<AtomicBool>>,
    cb: &mut dyn FnMut(Event),
) -> Result<DownloadOutcome, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("清单里没给下载地址".to_string());
    }
    fs::create_dir_all(staging_dir()).map_err(|e| format!("创建暂存目录失败：{e}"))?;

    let part = partial_path(version);
    let started = Instant::now();
    let client = build_client()?;
    let mut last_error = String::new();

    for attempt in 1..=MAX_ATTEMPTS {
        if cancelled(cancel) {
            return Err("用户取消下载".to_string());
        }
        if attempt > 1 {
            // 退避一下再续传，别把服务端打成重试风暴
            std::thread::sleep(Duration::from_millis(600 * u64::from(attempt - 1)));
        }

        let existing = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        // 清单给了大小且已经下满，直接跳到校验
        if let Some(expected) = size
            && existing == expected
        {
            break;
        }

        let mut request = client.get(url);
        if existing > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={existing}-"));
            tracing::info!("自带下载器：从 {existing} 字节处续传");
        }

        let mut response = match request.send() {
            Ok(response) => response,
            Err(e) => {
                last_error = format!("请求下载地址失败：{e}");
                tracing::warn!("{last_error}（第 {attempt}/{MAX_ATTEMPTS} 次）");
                continue;
            }
        };

        let status = response.status();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            // 本地 .part 比服务端包还长，说明文件坏了，删掉重来
            let _ = fs::remove_file(&part);
            last_error = "HTTP 416：暂存的半截包无效，已删除重下".to_string();
            continue;
        }
        if !status.is_success() {
            last_error = format!("下载地址返回 HTTP {status}");
            // 4xx 重试也没用，直接收工
            if status.is_client_error() {
                return Err(last_error);
            }
            continue;
        }

        let content_len = response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());

        // 206：服务端接受续传，从已有字节往后接；200：忽略 Range 了，整包重写
        let total;
        let start_at;
        let mut file;
        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            start_at = existing;
            total = content_len.map(|len| len + existing).or(size);
            file = match OpenOptions::new().append(true).create(true).open(&part) {
                Ok(file) => file,
                Err(e) => return Err(format!("打开暂存文件失败：{e}")),
            };
        } else {
            start_at = 0;
            total = content_len.or(size);
            file = match OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&part)
            {
                Ok(file) => file,
                Err(e) => return Err(format!("打开暂存文件失败：{e}")),
            };
        }

        cb(Event::Started {
            total,
            resumed_from: start_at,
        });

        let mut downloaded = start_at;
        let mut buffer = vec![0u8; READ_BUFFER];
        let mut window_start = Instant::now();
        let mut window_bytes = downloaded;
        let mut read_error: Option<String> = None;

        loop {
            if cancelled(cancel) {
                let _ = file.flush();
                return Err("用户取消下载".to_string());
            }
            let read = match response.read(&mut buffer) {
                Ok(read) => read,
                Err(e) => {
                    read_error = Some(format!("读取数据失败：{e}"));
                    break;
                }
            };
            if read == 0 {
                break;
            }
            if let Err(e) = file.write_all(&buffer[..read]) {
                return Err(format!("写入暂存文件失败：{e}"));
            }
            downloaded += read as u64;

            let elapsed = window_start.elapsed();
            if elapsed >= PROGRESS_INTERVAL {
                let speed = (downloaded.saturating_sub(window_bytes) as f64 / elapsed.as_secs_f64())
                    .max(0.0) as u64;
                let percent = match total {
                    Some(total) if total > 0 => (downloaded as f64 / total as f64 * 100.0) as f32,
                    _ => 0.0,
                };
                cb(Event::Progress {
                    downloaded,
                    total,
                    percent,
                    speed,
                });
                window_start = Instant::now();
                window_bytes = downloaded;
            }
        }

        let _ = file.flush();
        drop(file);

        if let Some(e) = read_error {
            last_error = e;
            tracing::warn!(
                "{last_error}（第 {attempt}/{MAX_ATTEMPTS} 次，已下 {downloaded} 字节，将续传）"
            );
            continue;
        }

        // 正文读完：核对字节数。对不上说明连接被中途掐了，续传再来
        if let Some(expected) = size
            && downloaded != expected
        {
            last_error = format!("包体不完整：已下 {downloaded} 字节，应为 {expected} 字节");
            tracing::warn!("{last_error}（第 {attempt}/{MAX_ATTEMPTS} 次，将续传）");
            continue;
        }

        break;
    }

    // 循环结束：要么下满了，要么试到次数上限。下满了就在这里校验并落盘
    let existing = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if existing == 0 {
        return Err(if last_error.is_empty() {
            "下载没有拿到任何数据".to_string()
        } else {
            last_error
        });
    }
    if let Some(expected) = size
        && existing != expected
    {
        return Err(if last_error.is_empty() {
            format!("包体不完整：{existing}/{expected} 字节")
        } else {
            last_error
        });
    }

    cb(Event::Verifying);
    verify_sha256(&part, sha256)?;

    let final_file = final_path(version);
    let _ = fs::remove_file(&final_file);
    if let Err(e) = fs::rename(&part, &final_file) {
        // 跨卷之类的情况改名会失败，退回复制
        fs::copy(&part, &final_file).map_err(|e| format!("保存下载文件失败：{e}"))?;
        let _ = fs::remove_file(&part);
        tracing::debug!("改名失败（{e}），改为复制到 {}", final_file.display());
    }

    let bytes = fs::metadata(&final_file).map(|m| m.len()).unwrap_or(0);
    Ok(DownloadOutcome {
        path: final_file,
        bytes,
        seconds: started.elapsed().as_secs_f64(),
    })
}

/// 流式算 sha256，几十 MB 的包不会整读进内存
pub fn verify_sha256(path: &Path, expected: &str) -> Result<(), String> {
    let expected = expected.trim();
    if expected.is_empty() {
        tracing::warn!("清单没给 sha256，跳过校验");
        return Ok(());
    }
    let mut file = File::open(path).map_err(|e| format!("打开下载文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; READ_BUFFER];
    loop {
        let read = file.read(&mut buffer).map_err(|e| format!("读取下载文件失败：{e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !actual.eq_ignore_ascii_case(expected) {
        let _ = fs::remove_file(path);
        return Err(format!(
            "sha256 校验不通过：清单 {expected}，实际 {actual}（已删除该文件）"
        ));
    }
    tracing::info!("sha256 校验通过：{actual}");
    Ok(())
}

/// 用下载好的包替换当前程序文件。
///
/// 运行中的 exe 不能覆盖写，但能改名，所以走「备份改名 → 新包上位 → 失败回滚」。
/// 调用方拿到 `Ok` 之后应当立刻重启（当前进程跑的仍是旧映像）。
pub fn install(downloaded: &Path) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| format!("取当前程序路径失败：{e}"))?;
    if !downloaded.is_file() {
        return Err(format!("待安装的文件不存在：{}", downloaded.display()));
    }

    let name = current
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "simplelogin.exe".to_string());

    // 上一次留下的 .old 可能还被杀软/系统占着删不掉，那就换个带 pid 的名字，别卡在这一步
    let mut backup = current.with_file_name(format!("{name}.old"));
    let _ = fs::remove_file(&backup);
    if backup.exists() {
        backup = current.with_file_name(format!("{name}.{}.old", std::process::id()));
        let _ = fs::remove_file(&backup);
    }

    fs::rename(&current, &backup).map_err(|e| format!("备份当前程序失败：{e}"))?;

    let placed = match fs::rename(downloaded, &current) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(downloaded, &current).map(|_| ()),
    };

    if let Err(e) = placed {
        // 回滚：备份挪回原位，程序照常能用
        if let Err(rollback) = fs::rename(&backup, &current) {
            tracing::error!("回滚失败，备份在 {}：{rollback}", backup.display());
        }
        return Err(format!("替换程序文件失败：{e}"));
    }

    let _ = fs::remove_file(downloaded);
    tracing::info!("程序文件已替换，旧版本备份在 {}", backup.display());
    Ok(())
}

/// 把下载/校验事件翻成界面状态，供后台线程直接推给主线程
pub fn forward_to_ui(
    tx: Sender<UpdateMessage>,
) -> impl FnMut(Event) {
    move |event| match event {
        Event::Started { total, .. } => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
                progress: 0.0,
                downloaded: 0,
                total,
                speed: None,
            }));
        }
        Event::Progress {
            downloaded,
            total,
            percent,
            speed,
        } => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
                progress: percent,
                downloaded,
                total,
                speed: Some(speed),
            }));
        }
        Event::Verifying => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Installing {
                stage: InstallStage::Checksum,
            }));
        }
    }
}
