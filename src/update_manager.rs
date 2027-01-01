use std::sync::mpsc::{channel, Receiver};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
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
    /// 发现新版本但没下载（用户关掉了自动更新，只提示）
    Available { version: String },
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
    /// 用户点了取消，正在等下载线程收尾
    Cancelling,
    /// 已按用户要求取消
    Cancelled,
    /// 准备重启
    ReadyToRestart,
    /// debug 构建的「强制测试更新」：下载与校验通过（没安装、没替换程序）
    TestPassed {
        /// 清单里的版本号
        version: String,
        /// 包体字节数
        bytes: u64,
        /// 下载+校验耗时（秒）
        seconds: f64,
        /// 平均速度（字节/秒）
        speed: u64,
    },
    /// 出错
    Error(String),
}

/// 强制测试更新的两种强度（都只在 debug 构建里提供）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateTestMode {
    /// 只跑检查 + 下载 + 校验，不替换程序本体
    Download,
    /// 完整跑一遍，包括替换程序文件（重启后才生效）
    Install,
}

/// 传递给后台线程的结果/进度消息
pub enum UpdateMessage {
    State(UpdateState),
    /// 服务端清单里带的更新公告
    Notes(Option<String>),
    /// 服务端清单标记了强制更新，这一轮不给用户取消
    Mandatory(bool),
    ReadyToRestart(Update),
}

pub struct UpdateManager {
    pub state: UpdateState,
    pub cancel_flag: Arc<AtomicBool>,
    update_rx: Option<Receiver<UpdateMessage>>,
    pub pending_update: Option<Update>,
    pub is_auto_restart: bool,
    /// 服务端下发的更新公告，界面显示在进度条下方
    pub release_notes: Option<String>,
    /// 清单里的 force_update，为真时下载阶段不提供取消
    pub force_update: bool,
    /// 发出取消的时间，用来判断下载线程是不是卡住不回
    cancel_requested_at: Option<Instant>,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            state: UpdateState::Idle,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            update_rx: None,
            pending_update: None,
            is_auto_restart: false,
            release_notes: None,
            force_update: false,
            cancel_requested_at: None,
        }
    }

    /// 用户点了取消：立刻给出反馈，剩下的交给下载线程收尾。
    /// 强制更新时直接不理会，按钮那边也不会显示。
    pub fn request_cancel(&mut self) {
        if self.force_update {
            tracing::info!("服务端要求强制更新，忽略取消请求");
            return;
        }
        if !matches!(self.state, UpdateState::Downloading { .. } | UpdateState::Checking) {
            return;
        }
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.cancel_requested_at = Some(Instant::now());
        self.state = UpdateState::Cancelling;
    }

    /// 取消后迟迟等不到下载线程回话时，直接放开界面，别让用户永远卡在「正在取消」
    pub fn settle_cancel(&mut self, timeout: Duration) -> bool {
        if !matches!(self.state, UpdateState::Cancelling) {
            return false;
        }
        if self
            .cancel_requested_at
            .map_or(true, |t| t.elapsed() >= timeout)
        {
            self.state = UpdateState::Idle;
            self.cancel_requested_at = None;
            // 丢掉通道，下载线程之后发来的进度直接作废
            self.update_rx = None;
            return true;
        }
        false
    }

    /// 更新线程是否正在跑（检查中、下载中、安装中、等取消收尾）。
    ///
    /// 只有这几种状态才算「忙」：UpToDate / Available / Error / TestPassed 都是
    /// 已经收尾的终态，通道也清掉了，这时候再点检查更新或强制测试是安全的。
    /// ReadyToRestart 也算忙：手里已经攥着一个待安装的包，再拉一次会把它顶掉。
    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
                | UpdateState::Cancelling
                | UpdateState::ReadyToRestart
        )
    }

    pub fn start_check(&mut self, auto_download: bool, auto_restart: bool) {
        self.start_check_ext(auto_download, auto_restart, None);
    }

    /// 强制测试更新：忽略版本比较，只要有清单就走一遍流程。
    /// 只在 debug 构建里被调用，release 包没有入口。
    pub fn start_test_check(&mut self, mode: UpdateTestMode) {
        tracing::warn!("强制测试更新（{mode:?}）：忽略版本号比较");
        self.start_check_ext(true, false, Some(mode));
    }

    fn start_check_ext(
        &mut self,
        auto_download: bool,
        auto_restart: bool,
        test_mode: Option<UpdateTestMode>,
    ) {
        if self.update_rx.is_some() { return; }

        self.is_auto_restart = auto_restart;
        self.state = UpdateState::Checking;
        // 上一轮的公告留着会串台，强制标记同理
        self.release_notes = None;
        self.force_update = false;
        // 上一次取消的线程还活着时不要清标志，否则它会把刚收到的取消又忘掉
        if !crate::updater::is_worker_busy() {
            self.cancel_flag.store(false, Ordering::Relaxed);
        }

        let (tx, rx) = channel();
        self.update_rx = Some(rx);
        let cancel = self.cancel_flag.clone();

        std::thread::spawn(move || {
            run_update_worker(tx, cancel, auto_download, test_mode);
        });
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.update_rx {
            if let Ok(event) = rx.try_recv() {
                match event {
                    UpdateMessage::State(state) => {
                        // 取消已经发出、线程还在吐进度时，别让进度条把「正在取消」顶掉
                        let still_cancelling = matches!(self.state, UpdateState::Cancelling)
                            && matches!(
                                state,
                                UpdateState::Downloading { .. } | UpdateState::Installing { .. }
                            );
                        if still_cancelling {
                            ctx.request_repaint_after(Duration::from_millis(100));
                        } else {
                            self.state = state;
                            if !matches!(self.state, UpdateState::Cancelling) {
                                self.cancel_requested_at = None;
                            }
                            // 只有终态才清理通道
                            if matches!(
                                self.state,
                                UpdateState::Error(_)
                                    | UpdateState::UpToDate
                                    | UpdateState::Available { .. }
                                    | UpdateState::Cancelled
                                    | UpdateState::TestPassed { .. }
                            ) {
                                self.update_rx = None;
                            }
                        }
                    }
                    UpdateMessage::Notes(notes) => {
                        self.release_notes = notes.filter(|n| !n.trim().is_empty());
                    }
                    UpdateMessage::Mandatory(forced) => {
                        self.force_update = forced;
                        if forced {
                            // 已经点了取消也不作数了：强制更新得走完
                            if matches!(self.state, UpdateState::Cancelling) {
                                self.state = UpdateState::Downloading {
                                    progress: 0.0,
                                    downloaded: 0,
                                    total: None,
                                    speed: None,
                                };
                            }
                            self.cancel_requested_at = None;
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