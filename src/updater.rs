use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use shipup::{Updater, UpdateEvent};
use std::time::Duration;
use crate::update_manager::{InstallStage, UpdateMessage, UpdateState};
use crate::update_provider::{lan_manifest_url, pcl_manifest_url, ChainProvider, PclProvider};

/// 是否还有更新线程在跑（取消是异步的，界面放开后线程可能还卡在连接上）
static WORKER_BUSY: AtomicBool = AtomicBool::new(false);

/// 更新线程占位标记，线程结束（含提前 return）自动释放
struct BusyGuard;

impl BusyGuard {
    fn acquire() -> Option<Self> {
        WORKER_BUSY
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| BusyGuard)
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        WORKER_BUSY.store(false, Ordering::SeqCst);
    }
}

/// 上一次更新线程是否还没退出
pub fn is_worker_busy() -> bool {
    WORKER_BUSY.load(Ordering::Relaxed)
}

/// 清掉取消或失败后残留的半截更新包
///
/// shipup 只在下载并校验通过后才删临时文件，中途取消/报错会把
/// `simplelogin.exe.<hash>.<rand>.shipup.tmp`（或跨进程续传用的 `.shipup.partial`）
/// 留在程序目录，另外 %TEMP% 下还会留下 shipup_installer_* 目录。这些文件没有用处，
/// 只会占地方，也不该让用户自己去删。
///
/// Windows 上原地替换还会把旧 exe 改名成 `simplelogin.exe.<version>.shipup.old`
/// 留着，等新进程起来再删。shipup 有专门的入口 `cleanup_old_backups()`，
/// 必须在启动时主动调一次，否则这些 `.old` 会一直堆在程序目录里。
///
/// 除了更新失败/取消时调，启动和正常退出时也各调一次：
/// 更新途中从托盘点「退出」、或者进程被硬杀，线程里的那次清理根本执行不到。
///
/// 注意 `.shipup.history`（回滚历史）和 `.shipup.state`（更新状态）**不在这里清**：
/// 它们是 shipup 的持久数据，删掉会丢掉回滚能力，还可能让启动自检误判崩溃循环。
pub fn cleanup_partial_downloads() {
    let mut removed = 0usize;

    // 先让 shipup 自己收旧 exe 备份（Windows 的 *.shipup.old、macOS 的 .old bundle）
    shipup::cleanup_old_backups();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    // 半截包、续传切片，以及解压用的沙箱目录
                    // （shipup_sandbox_<pid>_<ts>，里面还有 .shipup_decompressed.tar）。
                    // *.shipup.old 交给上面的 cleanup_old_backups()：它会跳过被
                    // .shipup.history 接管、还能用来回滚的备份，这里无脑删会把回滚搞坏
                    let stale = name.ends_with(".shipup.tmp")
                        || name.ends_with(".shipup.partial")
                        || (is_dir && name.starts_with("shipup_sandbox_"));
                    if stale {
                        let result = if is_dir {
                            std::fs::remove_dir_all(entry.path())
                        } else {
                            std::fs::remove_file(entry.path())
                        };
                        match result {
                            Ok(_) => {
                                tracing::info!("已清理更新残留: {}", name);
                                removed += 1;
                            }
                            Err(e) => {
                                // 文件被占用 / 没有写权限，别静默吞掉，留个日志方便排查
                                tracing::warn!("清理更新残留失败 {}: {e}", name);
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let stale = name.starts_with("shipup_installer_")
                || name.starts_with("shipup_sandbox_")
                || name.ends_with(".shipup.tmp")
                || name.ends_with(".shipup.partial");
            if !stale {
                continue;
            }
            let result = if is_dir {
                std::fs::remove_dir_all(entry.path())
            } else {
                std::fs::remove_file(entry.path())
            };
            match result {
                Ok(_) => {
                    tracing::info!("已清理更新临时文件: {}", name);
                    removed += 1;
                }
                Err(e) => tracing::warn!("清理更新临时文件失败 {}: {e}", name),
            }
        }
    }

    if removed == 0 {
        tracing::debug!("没有残留的更新临时文件");
    }
}

fn get_manifest_url() -> &'static str {
    // 这里必须看编译期：debug 构建指向本地调试服务器，
    // 反过来 release 包不能因为「切到调试模式」就跑去拉 localhost 的清单，那样更新会直接坏掉
    if cfg!(debug_assertions) {
        "http://localhost:8080/last.json"
    } else {
        "https://simplelogin.wrh6.qzz.io/last.json"
    }
}

/// 清单源顺序：局域网镜像（2 秒短超时，不通就让位）→ 云端 PCL 接口。
/// shipup 之后还会自己去试静态端点（老的 `last.json`）。
fn manifest_sources() -> Vec<crate::update_provider::PclProvider> {
    let mut sources = Vec::new();
    if let Some(lan) = lan_manifest_url() {
        tracing::info!("检查更新：局域网优先，先请求 {}", lan);
        sources.push(
            crate::update_provider::PclProvider::new(lan).with_timeout(Duration::from_secs(2)),
        );
    } else {
        tracing::info!("局域网更新源已关闭，直接用云端");
    }
    sources.push(crate::update_provider::PclProvider::new(pcl_manifest_url()));
    sources
}

pub fn run_update_worker(
    tx: std::sync::mpsc::Sender<UpdateMessage>,
    cancel_flag: Arc<AtomicBool>,
    auto_download: bool,
) {
    let _ = tx.send(UpdateMessage::State(UpdateState::Checking));

    // 上一次的下载线程可能还卡在连接上，同时开两个会互相踩临时文件
    let Some(_busy) = BusyGuard::acquire() else {
        tracing::warn!("上一次更新线程还没退出，本次检查跳过");
        let _ = tx.send(UpdateMessage::State(UpdateState::Error(
            "上一次更新还没收尾，请稍后再试".to_string(),
        )));
        return;
    };

    // 每次检查更新（自动、手动都走这个线程）顺手把云端证书黑名单拉一遍，
    // 拉黑之后最多等一次更新检查就能生效；拉不到只是没更新到，不影响更新检查本身
    match simple_login::banlist::fetch() {
        Ok(list) => tracing::info!("证书黑名单已刷新：{} 条", list.entries.len()),
        Err(e) => tracing::warn!("刷新证书黑名单失败: {e}"),
    }

    // 顺手把本机证书的公开信息报给云端，管理端网页上能看到谁在用、用的哪一级。
    // 没证书、或证书已失效就直接跳过；网络失败也只是少一条记录，不影响更新
    crate::cert_report::report_if_licensed();

    // 清单源顺序：局域网镜像（2 秒短超时）→ 云端 PCL 接口
    let sources = manifest_sources();

    // macOS / Linux 目前没有发布包：只报「有没有新版本」，不下载、不覆盖自己
    if !cfg!(windows) {
        let current = env!("CARGO_PKG_VERSION");
        match crate::update_provider::fetch_remote_version(&sources) {
            Ok(remote) if remote != current => {
                tracing::info!("远端最新版本 {remote}（当前 {current}），本平台无发布包，提示手动更新");
                let _ = tx.send(UpdateMessage::State(UpdateState::Available { version: remote }));
            }
            Ok(remote) => {
                tracing::info!("已是最新版本 {remote}");
                let _ = tx.send(UpdateMessage::State(UpdateState::UpToDate));
            }
            Err(e) => {
                tracing::warn!("版本探测失败: {e}");
                let _ = tx.send(UpdateMessage::State(UpdateState::Error(
                    describe_update_error(&e),
                )));
            }
        }
        return;
    }

    let builder = match Updater::builder().current_version(env!("CARGO_PKG_VERSION")) {
        Ok(b) => b,
        Err(e) => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Error(e.to_string())));
            return;
        }
    };
    tracing::info!("云端清单 {}", pcl_manifest_url());
    // 新格式没有签名字段，只能关掉清单验签，完整性靠包体 sha256
    let updater = match builder
        .provider(ChainProvider::new(sources))
        .require_signature(false)
        .manifest_url(get_manifest_url())
        .public_key(include_str!(".././keys/ed25519.pub"))
        .timeout(Duration::from_secs(30))
        .dangerous_insecure_transport_protocol(true)
        .build()
    {
        Ok(u) => u,
        Err(e) => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Error(e.to_string())));
            return;
        }
    };

    match updater.check() {
        Ok(Some(update)) => {
            // 服务端要求强制更新时，取消请求一律不作数
            let mandatory = update.is_mandatory();
            let _ = tx.send(UpdateMessage::Mandatory(mandatory));
            if mandatory {
                cancel_flag.store(false, Ordering::Relaxed);
                tracing::info!("清单要求强制更新 {}，忽略取消请求", update.version());
            }

            // 检查阶段就被取消的话，别再开始下载
            if cancel_flag.load(Ordering::Relaxed) {
                tracing::info!("检查更新期间收到取消指令，跳过下载");
                let _ = tx.send(UpdateMessage::State(UpdateState::Cancelled));
                return;
            }
            tracing::info!("发现新版本 {}", update.version());
            // 服务端下发的公告，界面显示在进度条下方
            let _ = tx.send(UpdateMessage::Notes(
                update.notes().map(|s| s.to_string()),
            ));

            // 用户关掉了自动更新：只报一声，别偷偷下载安装
            if !auto_download {
                tracing::info!("自动更新已关闭，仅提示新版本 {}", update.version());
                let _ = tx.send(UpdateMessage::State(UpdateState::Available {
                    version: update.version().to_string(),
                }));
                return;
            }

            // 发现新版本
            let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
                progress: 0.0,
                downloaded: 0,
                total: None,
                speed: None,
            }));

            // 使用带进度回调的安装
            let tx_clone = tx.clone();
            // 强制更新连下载阶段都不给取消标记，传 None 就直接下到底
            let cancel_for_download = if mandatory { None } else { Some(cancel_flag.clone()) };
            let result = update.download_and_install_with_cancellation(
                cancel_for_download,
                move |event| match event {
                    UpdateEvent::DownloadStarted { total_bytes } => {
                        let _ = tx_clone.send(UpdateMessage::State(UpdateState::Downloading {
                            progress: 0.0,
                            downloaded: 0,
                            total: total_bytes,
                            speed: None,
                        }));
                    }
                    UpdateEvent::DownloadProgress {
                        downloaded_bytes,
                        total_bytes,
                        percent,
                        speed_bytes_per_sec,
                        ..
                    } => {
                        let _ = tx_clone.send(UpdateMessage::State(UpdateState::Downloading {
                            progress: percent.unwrap_or(0.0),
                            downloaded: downloaded_bytes,
                            total: total_bytes,
                            speed: speed_bytes_per_sec,
                        }));
                    }
                    // 下载完了才开始安装，这几步单独成阶段，界面上的第二条进度条靠它们推进
                    UpdateEvent::VerifyingChecksum => {
                        let _ = tx_clone.send(UpdateMessage::State(UpdateState::Installing {
                            stage: InstallStage::Checksum,
                        }));
                    }
                    UpdateEvent::VerifyingSignature => {
                        let _ = tx_clone.send(UpdateMessage::State(UpdateState::Installing {
                            stage: InstallStage::Signature,
                        }));
                    }
                    UpdateEvent::ExtractingArchive => {
                        let _ = tx_clone.send(UpdateMessage::State(UpdateState::Installing {
                            stage: InstallStage::Extracting,
                        }));
                    }
                    UpdateEvent::Installing => {
                        let _ = tx_clone.send(UpdateMessage::State(UpdateState::Installing {
                            stage: InstallStage::Replacing,
                        }));
                    }
                    _ => {}
                },
            );

            match result {
                Ok(_) => {
                    if cancel_flag.load(Ordering::Relaxed) {
                        tracing::warn!("取消指令发出时更新其实已经完成，按完成处理");
                    }
                    // 统一下发对象，交给主线程决定
                    let _ = tx.send(UpdateMessage::ReadyToRestart(update));
                }
                Err(e) => {
                    // 不管是取消还是出错，半截的包都留着没用
                    cleanup_partial_downloads();
                    if cancel_flag.load(Ordering::Relaxed) {
                        tracing::info!("更新已按用户要求取消");
                        let _ = tx.send(UpdateMessage::State(UpdateState::Cancelled));
                    } else {
                        let _ = tx.send(UpdateMessage::State(UpdateState::Error(describe_update_error(&e))));
                    }
                }
            }
        }
        Ok(None) => { let _ = tx.send(UpdateMessage::State(UpdateState::UpToDate)); }
        Err(e) => { let _ = tx.send(UpdateMessage::State(UpdateState::Error(describe_update_error(&e)))); }
    }
}

/// 把更新错误翻成用户能看懂的话。
///
/// 安全类失败（签名不对、清单过期、序号倒退）必须说清楚是「被拒绝」，
/// 别让用户以为是网络波动，然后反复重试或者去关杀软。
fn describe_update_error(err: &shipup::UpdateError) -> String {
    match err {
        shipup::UpdateError::InvalidSignature => {
            "更新清单签名校验失败，已拒绝这次更新。可能是更新源被篡改，或发布方漏了签名。".to_string()
        }
        shipup::UpdateError::ManifestExpired(_) => {
            "更新清单已过期，已拒绝这次更新（防止有人重放旧清单）。稍后再试，或到 Releases 手动下载。".to_string()
        }
        shipup::UpdateError::StaleManifestVersion { .. } => {
            "更新清单的序号比本机记录的更旧，已拒绝（疑似重放攻击）。".to_string()
        }
        other => other.to_string(),
    }
}