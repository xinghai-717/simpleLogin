use std::sync::mpsc::{channel, Receiver};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use eframe::egui;
use shipup::Update;
use crate::updater::run_update_worker;

/// 下载完成后的安装阶段
///
/// 下载和安装是两件事：下载能给出真实百分比，安装只能知道走到哪一步，
/// 所以界面用两条进度条，安装那条按阶段推进。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStage {
    /// 校验 SHA-256
    Checksum,
    /// 验证 Ed25519 签名
    Signature,
    /// 解压更新包
    Extracting,
    /// 替换程序文件
    Replacing,
}

impl InstallStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checksum => "校验文件完整性",
            Self::Signature => "验证更新签名",
            Self::Extracting => "解压更新包",
            Self::Replacing => "替换程序文件",
        }
    }

    /// 阶段推进用的近似进度（0.0 - 1.0）
    pub fn fraction(self) -> f32 {
        match self {
            Self::Checksum => 0.2,
            Self::Signature => 0.4,
            Self::Extracting => 0.65,
            Self::Replacing => 0.9,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
/// 更新状态
pub enum UpdateState {
    /// 空闲
    Idle,
    /// 正在检查更新
    Checking,
    /// 已是最新版本
    UpToDate,
    /// 正在下载
    Downloading {
        /// 百分比 0.0 - 100.0
        progress: f32,
        /// 已下载字节
        downloaded: u64,
        /// 总字节，未知时为 None
        total: Option<u64>,
        /// 瞬时速度（字节/秒）
        speed: Option<u64>,
    },
    /// 下载完成，正在安装
    Installing { stage: InstallStage },
    /// 准备重启
    ReadyToRestart,
    /// 出错
    Error(String),
}

/// 传递给后台线程的结果/进度消息
pub enum UpdateMessage {
    State(UpdateState),
    ReadyToRestart(Update),
}

pub struct UpdateManager {
    pub state: UpdateState,
    pub cancel_flag: Arc<AtomicBool>,
    update_rx: Option<Receiver<UpdateMessage>>,
    pub pending_update: Option<Update>,
    pub is_auto_restart: bool,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            state: UpdateState::Idle,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            update_rx: None,
            pending_update: None,
            is_auto_restart: false,
        }
    }

    pub fn start_check(&mut self, auto_restart: bool) {
        if self.update_rx.is_some() { return; }

        self.is_auto_restart = auto_restart;
        self.state = UpdateState::Checking;
        self.cancel_flag.store(false, Ordering::Relaxed);

        let (tx, rx) = channel();
        self.update_rx = Some(rx);
        let cancel = self.cancel_flag.clone();

        std::thread::spawn(move || {
            run_update_worker(tx, cancel, auto_restart);
        });
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.update_rx {
            if let Ok(event) = rx.try_recv() {
                match event {
                    UpdateMessage::State(state) => {
                        self.state = state;
                        // 只有 Error 和 UpToDate 才清理通道
                        if matches!(self.state, UpdateState::Error(_) | UpdateState::UpToDate) {
                            self.update_rx = None;
                        }
                    }
                    UpdateMessage::ReadyToRestart(update) => {
                        self.state = UpdateState::ReadyToRestart;
                        self.pending_update = Some(update);
                        self.update_rx = None;
                    }
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }
}