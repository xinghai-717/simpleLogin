use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use shipup::{Updater, UpdateEvent};
use std::time::Duration;
use crate::update_manager::{InstallStage, UpdateMessage, UpdateState, UpdateTestMode};
use crate::update_provider::{lan_manifest_url, pcl_manifest_url, test_manifest_url, ChainProvider, PclProvider};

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

    // 自带下载器的暂存目录（系统 temp 下的 simplelogin_update/）也一起清：
    // 一个 37 MB 的包留在那儿没人管，用户装完还占着几十 MB
    crate::download::cleanup_staging(None);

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

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // 自带下载器装完留下的旧版本备份：`simplelogin.exe.old` / `simplelogin.exe.<pid>.old`。
            // 新版本已经跑起来了，这个 37 MB 的备份留着没用
            let exe_name = exe
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let is_own_backup = !exe_name.is_empty()
                        && name.starts_with(&format!("{exe_name}."))
                        && name.ends_with(".old");
                    if is_own_backup {
                        match std::fs::remove_file(entry.path()) {
                            Ok(_) => {
                                tracing::info!("已清理旧版本备份: {}", name);
                                removed += 1;
                            }
                            Err(e) => tracing::warn!("清理旧版本备份失败 {}: {e}", name),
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

/// shipup 自己兜底去拉的原生格式清单地址
///
/// 这里必须看编译期：debug 构建指向本地调试服务器，
/// 反过来 release 包不能因为「切到调试模式」就跑去拉 localhost 的清单，那样更新会直接坏掉。
/// 强制测试是例外——测试要打真端点，指 localhost 必然拉不到，测试也就无从做起。
fn get_manifest_url(force_test: bool) -> &'static str {
    if force_test {
        "https://simplelogin.wrh6.qzz.io/last.json"
    } else if cfg!(debug_assertions) {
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

/// 构造 Updater。正式更新、强制测试、命令行自检都走这一份配置，
/// 免得三处参数漂移（尤其是分片开关只改了一处这种坑）。
///
/// `force_any_version` 是「强制测试更新」用的：远端版本和本机一样也算有新版本，
/// 否则线上最新版已经装好了，永远测不到下载链路。
fn build_updater(sources: Vec<PclProvider>, force_any_version: bool) -> shipup::Result<Updater> {
    let builder = Updater::builder().current_version(env!("CARGO_PKG_VERSION"))?;
    // 新格式没有签名字段，只能关掉清单验签，完整性靠包体 sha256
    // （清单验签由 update_provider 自己做，这里只关 shipup 那一层）
    let mut builder = builder
        .provider(ChainProvider::new(sources))
        .require_signature(false)
        // 强制测试时把兜底的静态端点也指到线上：目前发布的 4.0.0 清单还没有 sig，
        // PCL 源会被我们自己的验签拦下，靠这个兜底才能真的走到下载
        .manifest_url(get_manifest_url(force_any_version))
        .public_key(include_str!(".././keys/ed25519.pub"))
        // reqwest 的 timeout 是整个请求的总时长（含读完响应体），不是空闲超时。
        // 单流下一个 37 MB 的包按 300 KB/s 也要两分钟，留 600 秒，弱网别被腰斩
        .timeout(Duration::from_secs(600))
        .dangerous_insecure_transport_protocol(true)
        // 单流下载，不切分片：分片走的是 Range/206，边缘缓存不吃 206，
        // 只有整包 GET 才能命中缓存。实测 8 路分片在缓存冷的 PoP 上
        // 反而比单流慢一个量级，所以这里老老实实整包下
        .chunked_download(false);

    if force_any_version {
        // release 包不该有这条路：只在 debug 构建里生效
        if cfg!(debug_assertions) {
            tracing::warn!("强制测试更新：忽略版本号比较，只要有清单就当作有新版本");
            builder = builder.version_comparator(|_current, _remote| true);
        }
    }

    builder.build()
}

pub fn run_update_worker(
    tx: std::sync::mpsc::Sender<UpdateMessage>,
    cancel_flag: Arc<AtomicBool>,
    auto_download: bool,
    test_mode: Option<UpdateTestMode>,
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

    // 清单源顺序：局域网镜像（2 秒短超时）→ 云端 PCL 接口。
    // 强制测试时不走局域网：局域网镜像可能是旧清单，测试要对着真服务端才有意义
    let sources = match test_mode {
        Some(_) => {
            let url = test_manifest_url();
            tracing::warn!("强制测试更新：清单直接打 {url}（跳过局域网源）");
            vec![PclProvider::new(url)]
        }
        None => manifest_sources(),
    };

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

    if test_mode.is_none() {
        tracing::info!("云端清单 {}", pcl_manifest_url());
    }
    tracing::info!("下载策略：自带下载器（HTTP/1.1 单连接 + 256 KiB 缓冲，不走 Range 分片）");
    let updater = match build_updater(sources, test_mode.is_some()) {
        Ok(u) => u,
        Err(e) => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Error(e.to_string())));
            return;
        }
    };

    match updater.check() {
        Ok(Some(update)) => {
            // 服务端要求强制更新时，取消请求一律不作数。
            // 强制测试里不能这样：测试就是要能随时取消，不然卡住只能杀进程
            let mandatory = update.is_mandatory() && test_mode.is_none();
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

            // 强制测试（只测下载）：跑完检查 → 下载 → 校验就停，绝不替换正在跑的程序。
            // 放在自动更新开关前面，是因为测试不受「用户关了自动更新」影响
            if matches!(test_mode, Some(UpdateTestMode::Download)) {
                tracing::warn!("强制测试更新：只跑下载与校验，不安装、不替换程序本体");
                run_download_only_test(&tx, &cancel_flag, &update);
                return;
            }

            // 用户关掉了自动更新：只报一声，别偷偷下载安装
            if !auto_download && test_mode.is_none() {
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

            // 强制更新连下载阶段都不给取消标记，传 None 就直接下到底
            let cancel_for_download = if mandatory { None } else { Some(cancel_flag.clone()) };
            let result = match crate::update_provider::last_release() {
                // 清单细节在手上：走自带下载器（照 curl 的做法，HTTP/1.1 单连接）
                Some(release) if release.version == update.version().to_string() => {
                    download_and_install(&release, &tx, cancel_for_download.as_ref(), true)
                }
                other => {
                    match other {
                        Some(release) => tracing::warn!(
                            "清单版本 {} 与 shipup 报的 {} 对不上，退回内置下载器",
                            release.version,
                            update.version()
                        ),
                        None => tracing::warn!("没拿到清单细节（url/sha256），退回内置下载器"),
                    }
                    update
                        .download_and_install_with_cancellation(
                            cancel_for_download,
                            event_forwarder(tx.clone()),
                        )
                        .map(|_| ())
                        .map_err(|e| describe_update_error(&e))
                }
            };

            match result {
                Ok(_) => {
                    if cancel_flag.load(Ordering::Relaxed) {
                        tracing::warn!("取消指令发出时更新其实已经完成，按完成处理");
                    }
                    // 统一下发对象，交给主线程决定
                    let _ = tx.send(UpdateMessage::ReadyToRestart(update));
                }
                Err(msg) => {
                    // 不管是取消还是出错，半截的包都留着没用
                    cleanup_partial_downloads();
                    if cancel_flag.load(Ordering::Relaxed) {
                        tracing::info!("更新已按用户要求取消");
                        let _ = tx.send(UpdateMessage::State(UpdateState::Cancelled));
                    } else {
                        let _ = tx.send(UpdateMessage::State(UpdateState::Error(msg)));
                    }
                }
            }
        }
        Ok(None) => { let _ = tx.send(UpdateMessage::State(UpdateState::UpToDate)); }
        Err(e) => { let _ = tx.send(UpdateMessage::State(UpdateState::Error(describe_update_error(&e)))); }
    }
}

/// 把 shipup 的事件翻成界面状态。下载和「只测下载」两条路共用同一套映射，
/// 免得两处的进度显示对不上。
fn event_forwarder(tx: std::sync::mpsc::Sender<UpdateMessage>) -> impl FnMut(UpdateEvent) {
    move |event| match event {
        UpdateEvent::DownloadStarted { total_bytes } => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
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
            let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
                progress: percent.unwrap_or(0.0),
                downloaded: downloaded_bytes,
                total: total_bytes,
                speed: speed_bytes_per_sec,
            }));
        }
        // 下载完了才开始安装，这几步单独成阶段，界面上的第二条进度条靠它们推进
        UpdateEvent::VerifyingChecksum => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Installing {
                stage: InstallStage::Checksum,
            }));
        }
        UpdateEvent::VerifyingSignature => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Installing {
                stage: InstallStage::Signature,
            }));
        }
        UpdateEvent::ExtractingArchive => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Installing {
                stage: InstallStage::Extracting,
            }));
        }
        UpdateEvent::Installing => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Installing {
                stage: InstallStage::Replacing,
            }));
        }
        _ => {}
    }
}

/// 用自带下载器跑「下载 → 校验 → 替换程序」
///
/// 为什么不用 shipup 的下载：它建的 reqwest 客户端什么都没配（不锁 HTTP 版本、
/// 64 KiB 小缓冲），用户实测同一条链接只有 443 KB/s，而 curl 有 10 MB/s 以上。
/// `crate::download` 照 curl 的做法来：强制 HTTP/1.1、256 KiB 缓冲、单条连接。
fn download_and_install(
    release: &crate::update_provider::ReleaseInfo,
    tx: &std::sync::mpsc::Sender<UpdateMessage>,
    cancel: Option<&Arc<AtomicBool>>,
    install: bool,
) -> Result<(), String> {
    tracing::info!(
        "自带下载器：HTTP/1.1 单连接 + {} KiB 缓冲，{}（{} 字节）",
        256,
        release.url,
        release
            .size
            .map(|size| size.to_string())
            .unwrap_or_else(|| "未知".to_string())
    );

    let mut forward = crate::download::forward_to_ui(tx.clone());
    let outcome = crate::download::download(
        &release.version,
        &release.url,
        &release.sha256,
        release.size,
        cancel,
        &mut forward,
    )?;

    let mib = outcome.bytes as f64 / 1024.0 / 1024.0;
    let mib_per_sec = if outcome.seconds > 0.0 {
        mib / outcome.seconds
    } else {
        0.0
    };
    tracing::info!(
        "下载完成：{mib:.1} MiB / {:.1}s ≈ {mib_per_sec:.1} MiB/s",
        outcome.seconds
    );

    if !install {
        let _ = std::fs::remove_file(&outcome.path);
        return Ok(());
    }

    let _ = tx.send(UpdateMessage::State(UpdateState::Installing {
        stage: InstallStage::Replacing,
    }));
    crate::download::install(&outcome.path)
}

/// 强制测试用：只下载并校验，把结果报给界面，然后删掉临时包。
///
/// 这条路的用处是**在不替换自己**的前提下验证整条下载链路：清单解析、
/// 大小字段、sha256 校验。真正的安装覆盖另外再点一次。
fn run_download_only_test(
    tx: &std::sync::mpsc::Sender<UpdateMessage>,
    cancel_flag: &Arc<AtomicBool>,
    update: &shipup::Update,
) {
    let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
        progress: 0.0,
        downloaded: 0,
        total: None,
        speed: None,
    }));

    let started = std::time::Instant::now();

    // 有清单细节就走自带下载器，跟真实更新一条路，测出来的速度才有意义
    let release = crate::update_provider::last_release()
        .filter(|release| release.version == update.version().to_string());

    let result = match release {
        Some(release) => {
            let mut forward = crate::download::forward_to_ui(tx.clone());
            crate::download::download(
                &release.version,
                &release.url,
                &release.sha256,
                release.size,
                Some(cancel_flag),
                &mut forward,
            )
            .map(|outcome| (outcome.path, outcome.bytes))
        }
        None => update
            .download_with_cancellation(Some(cancel_flag.clone()), event_forwarder(tx.clone()))
            .map(|downloaded| {
                let path = downloaded.downloaded_path().to_path_buf();
                let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                (path, bytes)
            })
            .map_err(|e| describe_update_error(&e)),
    };

    match result {
        Ok((path, bytes)) => {
            let seconds = started.elapsed().as_secs_f64();
            let speed = if seconds > 0.0 {
                (bytes as f64 / seconds) as u64
            } else {
                0
            };
            tracing::warn!(
                "强制测试更新通过：{} 字节 / {:.1}s ≈ {}/s",
                bytes,
                seconds,
                speed
            );

            // 测试包留着没用（几十 MB），验完就删
            if let Err(e) = std::fs::remove_file(&path) {
                tracing::warn!("删除测试下载的临时包失败 {}: {e}", path.display());
            }
            cleanup_partial_downloads();

            let _ = tx.send(UpdateMessage::State(UpdateState::TestPassed {
                version: update.version().to_string(),
                bytes,
                seconds,
                speed,
            }));
        }
        Err(e) => {
            cleanup_partial_downloads();
            if cancel_flag.load(Ordering::Relaxed) {
                tracing::info!("强制测试更新已取消");
                let _ = tx.send(UpdateMessage::State(UpdateState::Cancelled));
            } else {
                tracing::error!("强制测试更新失败: {e}");
                let _ = tx.send(UpdateMessage::State(UpdateState::Error(e)));
            }
        }
    }
}

/// 命令行自检：不出界面跑一遍「检查 → 下载 → 校验」，把速度打到 stdout。
///
/// 只在 debug 构建里编进去。CI 上没法点 GUI，验证下载链路就靠它
/// （`simple_login.exe --update-selftest`）；`--update-selftest-install` 连安装一起跑。
#[cfg(debug_assertions)]
pub fn run_update_selftest(install: bool) -> i32 {
    let url = test_manifest_url();
    println!("== 更新系统自检 ==");
    println!("当前版本 {}", env!("CARGO_PKG_VERSION"));
    println!("清单地址 {url}");
    println!("下载策略 自带下载器（HTTP/1.1 单连接 + 256 KiB 缓冲）");

    let sources = vec![PclProvider::new(url)];
    let updater = match build_updater(sources, true) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("构造更新器失败: {e}");
            return 1;
        }
    };

    let update = match updater.check() {
        Ok(Some(update)) => update,
        Ok(None) => {
            eprintln!("强制测试模式下仍然没拿到更新（清单版本与本机相同也不该发生）");
            return 2;
        }
        Err(e) => {
            eprintln!("检查更新失败: {e}");
            return 3;
        }
    };
    println!("远端版本 {}（强制忽略版本比较）", update.version());

    let started = std::time::Instant::now();
    let mut last_print = std::time::Instant::now();
    let cancel = Arc::new(AtomicBool::new(false));

    // 有清单细节就走自带下载器（跟真实更新同一条路），拿不到才退回 shipup
    let release = crate::update_provider::last_release()
        .filter(|release| release.version == update.version().to_string());

    let (path, bytes) = match release.as_ref() {
        Some(release) => {
            println!(
                "自带下载器：HTTP/1.1 单连接，{}（{} 字节）",
                release.url,
                release
                    .size
                    .map(|size| size.to_string())
                    .unwrap_or_else(|| "未知".to_string())
            );
            let mut cb = |event: crate::download::Event| match event {
                crate::download::Event::Started { total, resumed_from } => {
                    println!(
                        "开始下载，总大小 {} 字节（续传起点 {}）",
                        total
                            .map(|total| total.to_string())
                            .unwrap_or_else(|| "未知".to_string()),
                        resumed_from
                    );
                }
                crate::download::Event::Progress {
                    downloaded,
                    total,
                    percent,
                    speed,
                } => {
                    // 每半秒打一行，别刷屏
                    if last_print.elapsed() >= Duration::from_millis(500) {
                        last_print = std::time::Instant::now();
                        println!(
                            "  {:>5.1}%  {} / {}  {}/s",
                            percent,
                            downloaded,
                            total
                                .map(|total| total.to_string())
                                .unwrap_or_else(|| "?".to_string()),
                            speed
                        );
                    }
                }
                crate::download::Event::Verifying => println!("校验 sha256…"),
            };
            match crate::download::download(
                &release.version,
                &release.url,
                &release.sha256,
                release.size,
                Some(&cancel),
                &mut cb,
            ) {
                Ok(outcome) => (outcome.path, outcome.bytes),
                Err(e) => {
                    eprintln!("下载失败: {e}");
                    return 4;
                }
            }
        }
        None => {
            println!("没拿到清单细节（url/sha256），退回 shipup 内置下载器");
            let mut total_bytes = 0u64;
            let downloaded = match update.download_with_cancellation(Some(cancel), |event| match event {
                UpdateEvent::DownloadStarted { total_bytes: t } => {
                    total_bytes = t.unwrap_or(0);
                    println!("开始下载，总大小 {} 字节", total_bytes);
                }
                UpdateEvent::DownloadProgress {
                    downloaded_bytes,
                    percent,
                    speed_bytes_per_sec,
                    ..
                } => {
                    if last_print.elapsed() >= Duration::from_millis(500) {
                        last_print = std::time::Instant::now();
                        println!(
                            "  {:>5.1}%  {}  {}/s",
                            percent.unwrap_or(0.0),
                            downloaded_bytes,
                            speed_bytes_per_sec.unwrap_or(0)
                        );
                    }
                }
                UpdateEvent::VerifyingChecksum => println!("校验 sha256…"),
                other => tracing::debug!("自检事件 {other:?}"),
            }) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("下载失败: {e}");
                    return 4;
                }
            };
            let path = downloaded.downloaded_path().to_path_buf();
            let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            (path, bytes)
        }
    };

    let seconds = started.elapsed().as_secs_f64();
    let speed = if seconds > 0.0 { (bytes as f64 / seconds) as u64 } else { 0 };
    println!(
        "下载+校验完成：{} 字节 / {:.1}s ≈ {}/s（{:.1} KB/s，{:.1} MiB/s）",
        bytes,
        seconds,
        speed,
        speed as f64 / 1024.0,
        speed as f64 / 1024.0 / 1024.0
    );
    // 清单里的 size 和实际字节对不上说明 size 字段有问题（必须查）
    if let Some(declared) = release.as_ref().and_then(|release| release.size)
        && declared != bytes
    {
        eprintln!(
            "警告：清单声明 {} 字节，实际下载 {} 字节，两者不一致",
            declared, bytes
        );
    }

    if install {
        println!("开始安装（会替换当前程序）…");
        if let Err(e) = crate::download::install(&path) {
            eprintln!("安装失败: {e}");
            return 5;
        }
        println!("安装完成。重新启动程序即生效。");
        return 0;
    }

    if let Err(e) = std::fs::remove_file(&path) {
        tracing::warn!("删除自检下载的临时包失败 {}: {e}", path.display());
    }
    cleanup_partial_downloads();
    println!("自检通过（未安装，临时包已删除）。");
    0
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