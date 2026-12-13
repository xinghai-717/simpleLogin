use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use shipup::{Updater, UpdateEvent};
use std::time::Duration;
use crate::update_manager::{InstallStage, UpdateMessage, UpdateState};

fn get_manifest_url() -> &'static str {
    // 这里必须看编译期：debug 构建指向本地调试服务器，
    // 反过来 release 包不能因为「切到调试模式」就跑去拉 localhost 的清单，那样更新会直接坏掉
    if cfg!(debug_assertions) {
        "http://localhost:8080/last.json"
    } else {
        "https://simplelogin.wrh6.qzz.io/last.json"
    }
}

pub fn run_update_worker(
    tx: std::sync::mpsc::Sender<UpdateMessage>,
    cancel_flag: Arc<AtomicBool>,
    _auto_restart: bool, // 内部不再需要这个参数了
) {
    let _ = tx.send(UpdateMessage::State(UpdateState::Checking));

    let builder = match Updater::builder().current_version(env!("CARGO_PKG_VERSION")) {
        Ok(b) => b,
        Err(e) => {
            let _ = tx.send(UpdateMessage::State(UpdateState::Error(e.to_string())));
            return;
        }
    };
    let updater = match builder.manifest_url(get_manifest_url())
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
            // 发现新版本
            let _ = tx.send(UpdateMessage::State(UpdateState::Downloading {
                progress: 0.0,
                downloaded: 0,
                total: None,
                speed: None,
            }));

            // 使用带进度回调的安装
            let tx_clone = tx.clone();
            let result = update.download_and_install_with_cancellation(
                Some(cancel_flag.clone()),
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
                    // 统一下发对象，交给主线程决定
                    let _ = tx.send(UpdateMessage::ReadyToRestart(update));
                }
                Err(e) => {
                    let _ = tx.send(UpdateMessage::State(UpdateState::Error(e.to_string())));
                }
            }
        }
        Ok(None) => { let _ = tx.send(UpdateMessage::State(UpdateState::UpToDate)); }
        Err(e) => { let _ = tx.send(UpdateMessage::State(UpdateState::Error(e.to_string()))); }
    }
}