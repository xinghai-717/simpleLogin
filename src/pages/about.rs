use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use eframe::egui;
use crate::update_manager::{UpdateManager, UpdateState};
use crate::widgets::{ToastLevel, ToastManager};

/// 下载条与安装条统一宽度，避免两条切换时横向跳动
const BAR_WIDTH: f32 = 260.0;

/// 把字节数写成 12.3 MB 这种形式
fn human_bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let v = n as f64;
    if v < K {
        format!("{:.0} B", v)
    } else if v < K * K {
        format!("{:.1} KB", v / K)
    } else if v < K * K * K {
        format!("{:.1} MB", v / (K * K))
    } else {
        format!("{:.2} GB", v / (K * K * K))
    }
}

/// 公告窗口拆成独立系统窗口后的共享状态。
/// viewport 的回调要求 'static，碰不到 AboutPage 自己，只能把要用的东西装进 Arc。
struct NotesWindow {
    /// 窗口被点了关闭后置 false，下一帧就不再往 egui 里注册
    open: Arc<AtomicBool>,
    text: Arc<Mutex<String>>,
    cache: Arc<Mutex<egui_commonmark::CommonMarkCache>>,
}

pub struct AboutPage {
    click_count: u32,
    last_click_time: Option<Instant>,
    /// 彩蛋是否已解锁（解锁后直接把文字插进页面里）
    egg_unlocked: bool,
    /// 公告独立窗口，None 表示没开
    notes_window: Option<NotesWindow>,
    /// 点了「检查更新」，等清单回来再弹窗
    notes_pending: bool,
}

impl Default for AboutPage {
    fn default() -> Self {
        Self {
            click_count: 0,
            last_click_time: None,
            egg_unlocked: false,
            notes_window: None,
            notes_pending: false,
        }
    }
}

impl AboutPage {
    /// 解锁后插在关于页里的那几行字
    fn egg_text(ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new("感谢你使用 SimpleLogin")
                .size(15.0)
                .strong(),
        );
        ui.add_space(4.0);
        ui.label(egui::RichText::new("未来就如星辰大海，").size(13.0).weak());
        ui.label(egui::RichText::new("既遥远莫测又璀璨可期。").size(13.0).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new("——星海").size(12.0).weak());
        });
    }

    /// 公告到手（或者检查收尾了）就开窗。放在 app 每帧调，切页面也不影响。
    pub fn tick(&mut self, update_manager: &UpdateManager) {
        if !self.notes_pending {
            return;
        }
        // 公告到手，或者检查已经收尾（没公告也算收尾），就别一直挂着
        let settled = update_manager.release_notes.is_some()
            || !matches!(
                update_manager.state,
                UpdateState::Checking | UpdateState::Idle
            );
        if settled {
            self.notes_pending = false;
            let text = update_manager.release_notes.clone();
            self.open_notes_window(text.as_deref());
        }
    }

    /// 用一个独立系统窗口显示公告：能拖出主窗口，放到屏幕任意位置
    fn open_notes_window(&mut self, text: Option<&str>) {
        self.notes_window = Some(NotesWindow {
            open: Arc::new(AtomicBool::new(true)),
            text: Arc::new(Mutex::new(text.unwrap_or_default().to_string())),
            cache: Arc::new(Mutex::new(egui_commonmark::CommonMarkCache::default())),
        });
    }

    /// 每帧往 egui 注册一次这个 viewport，不注册窗口就没了
    pub fn render_notes_window(&mut self, ctx: &egui::Context) {
        let Some(window) = self.notes_window.as_ref() else {
            return;
        };
        if !window.open.load(Ordering::Relaxed) {
            self.notes_window = None;
            return;
        }

        let open = window.open.clone();
        let text = window.text.clone();
        let cache = window.cache.clone();

        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of("simplelogin-release-notes"),
            egui::ViewportBuilder::default()
                .with_title("更新公告")
                .with_inner_size([620.0, 540.0])
                .with_min_inner_size([360.0, 240.0])
                .with_resizable(true),
            move |ui, _class| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let empty = text
                        .lock()
                        .map(|t| t.trim().is_empty())
                        .unwrap_or(true);
                    if empty {
                        ui.label("这次检查没有拿到更新公告。");
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "服务器没返回 release_note，或者清单压根没读到（本地调试时记得先起 tools/local-update-server.py）。",
                            )
                            .size(12.0)
                            .weak(),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if let (Ok(t), Ok(mut c)) = (text.lock(), cache.lock()) {
                                    egui_commonmark::CommonMarkViewer::new()
                                        .show(ui, &mut c, t.as_str());
                                }
                            });
                    }
                });

                // 用户点了窗口的关闭按钮：记下来，下一帧不再注册
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    open.store(false, Ordering::Relaxed);
                }
            },
        );
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, toast_manager: &mut ToastManager, update_manager: &mut UpdateManager) {
        // 更新公告是整个 release notes，比一屏长，页面得能滚
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| self.body(ui, toast_manager, update_manager));
    }

    fn body(&mut self, ui: &mut egui::Ui, toast_manager: &mut ToastManager, update_manager: &mut UpdateManager) {
        ui.heading("关于");
        ui.separator();

        // --- 彩蛋逻辑 ---
        let version_text = simple_login::build_info::version_line();
        let text_color = ui.visuals().text_color();
        let version_label = ui.add(
            egui::Label::new(egui::RichText::new(version_text).color(text_color))
                .sense(egui::Sense::click())
                .selectable(false)
        );

        // 如果点击了版本号
        if version_label.clicked() {
            let now = Instant::now();
            // 如果两次点击间隔超过 1 秒，或者第一次点击，重置计数
            if let Some(last_time) = self.last_click_time {
                if now.duration_since(last_time) > Duration::from_secs(1) {
                    self.click_count = 0;
                }
            }

            self.click_count += 1;
            self.last_click_time = Some(now);

            if self.click_count >= 10 {
                self.click_count = 0;
                self.egg_unlocked = true;
                toast_manager.push(ToastLevel::Success, "🎉 恭喜你发现了彩蛋！");
            } else if self.click_count >= 6 {
                toast_manager.push(ToastLevel::Info, format!("还差 {} 次...", 10 - self.click_count));
            }
        };

        ui.horizontal(|ui| {
            ui.add(egui::Label::new("源代码仓库:").selectable(false));
            ui.hyperlink_to("Github", "https://github.com/xinghai-717/simpleLogin");
        });
        ui.horizontal(|ui| {
            ui.add(egui::Label::new("开源协议:").selectable(false));
            ui.hyperlink_to("GPLv3", "https://www.gnu.org/licenses/gpl-3.0.html");
        });
        ui.horizontal(|ui| {
            ui.add(egui::Label::new("管理员邮箱:").selectable(false));
            ui.hyperlink_to("xinghai_717@outlook.com", "mailto:xinghai_717@outlook.com");
        });

        // 连点够次数，直接把话插在页面里
        if self.egg_unlocked {
            Self::egg_text(ui);
        }

        ui.add_space(10.0);

        match &update_manager.state {
            UpdateState::Idle => {
                if ui.button("检查更新").clicked() {
                    // 手动模式：用户主动点的，一定下载，但不自动重启；
                    // 清单回来以后自动弹公告窗口
                    self.notes_pending = true;
                    update_manager.start_check(true, false);
                }
            }
            UpdateState::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在检查更新...");
                });
            }
            UpdateState::Downloading { progress, downloaded, total, speed } => {
                ui.label("正在下载更新...");
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label("下载");
                    ui.add(
                        egui::ProgressBar::new(*progress / 100.0)
                            .desired_width(BAR_WIDTH)
                            .show_percentage(),
                    );
                });
                let size_text = match total {
                    Some(t) => format!("{} / {}", human_bytes(*downloaded), human_bytes(*t)),
                    None => human_bytes(*downloaded),
                };
                let speed_text = match speed {
                    Some(s) if *s > 0 => format!("  ·  {}/s", human_bytes(*s)),
                    _ => String::new(),
                };
                ui.label(
                    egui::RichText::new(format!("{}{}", size_text, speed_text))
                        .size(12.0)
                        .weak(),
                );

                ui.horizontal(|ui| {
                    ui.label("安装");
                    ui.add(
                        egui::ProgressBar::new(0.0)
                            .desired_width(BAR_WIDTH)
                            .text("等待下载完成"),
                    );
                });

                ui.add_space(6.0);
                if update_manager.force_update {
                    // 清单里写了 force_update，这一轮不给取消
                    ui.label(
                        egui::RichText::new("服务端标记为强制更新，本次无法取消。")
                            .size(12.0)
                            .weak(),
                    );
                } else if ui.button("取消下载").clicked() {
                    update_manager.request_cancel();
                }
            }
            UpdateState::Cancelling => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在取消更新...");
                });
                ui.label(
                    egui::RichText::new("正在等当前连接断开，几秒内会自动结束。")
                        .size(12.0)
                        .weak(),
                );
            }
            UpdateState::Cancelled => {
                ui.label("已取消更新。");
            }
            UpdateState::Installing { stage } => {
                ui.label("正在安装更新...");
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label("下载");
                    ui.add(
                        egui::ProgressBar::new(1.0)
                            .desired_width(BAR_WIDTH)
                            .text("已完成"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("安装");
                    ui.add(
                        egui::ProgressBar::new((*stage).fraction())
                            .desired_width(BAR_WIDTH)
                            .text((*stage).label()),
                    );
                });

                ui.add_space(6.0);
                ui.label(egui::RichText::new("安装期间请不要关闭程序，这一步无法取消。").size(12.0).weak());

            }
            UpdateState::ReadyToRestart => {
                ui.colored_label(crate::theme::gh::colors(ui.ctx()).success, "更新已下载完成！");
                ui.add_space(10.0);

                // 区分自动模式与手动模式
                if update_manager.is_auto_restart {
                    // 自动模式：主线程正在倒计时，这里只显示转圈，绝不提供按钮，防止抢占 pending_update
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("程序将在 3 秒后自动重启...");
                    });
                } else {
                    // 手动模式：等待用户主动点击
                    ui.label("是否立即重启以应用更新？");
                    if ui.button("立即重启").clicked() {
                        if let Some(_update) = update_manager.pending_update.take() {
                            // 不用 shipup 的 restart_with：那条路会闪一个 cmd/ping 黑框
                            match crate::restart::schedule_restart_after_install() {
                                Ok(()) => {
                                    tracing::info!("更新安装完成，正在重启以应用新版本");
                                    std::process::exit(0);
                                }
                                Err(e) => {
                                    tracing::error!("重启失败：{e}");
                                    update_manager.state = UpdateState::Error(e);
                                }
                            }
                        }
                    }
                }
            }
            UpdateState::UpToDate => {
                ui.label("当前已是最新版本。");
                if ui.button("再次检查").clicked() {
                    update_manager.state = UpdateState::Idle;
                }
            }
            UpdateState::TestPassed { version, bytes, seconds, speed } => {
                ui.colored_label(
                    crate::theme::gh::colors(ui.ctx()).success,
                    format!("强制测试通过：清单 v{version} 已下载并通过校验"),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} / {:.1}s ≈ {}/s（未安装，临时包已删除）",
                        human_bytes(*bytes),
                        seconds,
                        human_bytes(*speed)
                    ))
                    .size(12.0)
                    .weak(),
                );
                ui.add_space(6.0);
                if ui.button("返回").clicked() {
                    update_manager.state = UpdateState::Idle;
                }
            }
            UpdateState::Available { version } => {
                ui.colored_label(
                    crate::theme::gh::colors(ui.ctx()).warn,
                    format!("发现新版本 v{version}"),
                );
                if cfg!(windows) {
                    ui.label(
                        egui::RichText::new("自动更新已关闭，需要手动更新。")
                            .size(12.0)
                            .weak(),
                    );
                    ui.add_space(6.0);
                    if ui.button("立即更新").clicked() {
                        update_manager.state = UpdateState::Idle;
                        update_manager.start_check(true, false);
                    }
                } else {
                    // macOS / Linux 上更新包不覆盖自身：程序在 .app 里、
                    // 也没有签名公证，直接替换二进制会更糟，一律引导去官网
                    ui.label(
                        egui::RichText::new("当前平台请到官网下载新版本，客户端不自行替换程序。")
                            .size(12.0)
                            .weak(),
                    );
                    ui.add_space(6.0);
                    if ui.button("打开官网").clicked() {
                        if let Err(e) = open::that(crate::update_provider::site_url()) {
                            tracing::warn!("打开官网失败: {e}");
                        }
                    }
                }
            }
            UpdateState::Error(e) => {
                ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, format!("更新失败: {}", e));
                if ui.button("重试").clicked() {
                    update_manager.state = UpdateState::Idle;
                }
            }
        }

        // debug 构建专属的强制测试入口，release 包里这段整个不编
        #[cfg(debug_assertions)]
        Self::debug_update_test_ui(ui, update_manager);
    }

    /// 强制测试更新：忽略版本号比较，只要有清单就跑一遍真实链路。
    ///
    /// 只在 debug 构建里编入。两个强度分开是因为「替换程序本体」这一步
    /// 会把 debug 版顶掉，不该和普通的链路验证混在一个按钮里。
    #[cfg(debug_assertions)]
    fn debug_update_test_ui(ui: &mut egui::Ui, update_manager: &mut UpdateManager) {
        ui.add_space(14.0);
        ui.separator();
        let _ = egui::CollapsingHeader::new(
            egui::RichText::new("调试：强制测试更新系统").size(13.0).weak(),
        )
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "忽略版本号比较，只要有清单就当有新版本，用线上端点跑一遍真实的下载链路。",
                )
                .size(12.0)
                .weak(),
            );
            ui.label(
                egui::RichText::new(format!(
                    "清单：{}（可用 SIMPLELOGIN_UPDATE_URL 覆盖）",
                    crate::update_provider::test_manifest_url()
                ))
                .size(12.0)
                .weak(),
            );
            ui.add_space(6.0);

            // 有任务在跑就不让再点，避免同时开两个更新线程踩临时文件
            let busy = !matches!(
                update_manager.state,
                UpdateState::Idle | UpdateState::TestPassed { .. }
            );
            let _ = ui.add_enabled_ui(!busy, |ui| {
                if ui.button("测试下载（不安装）").clicked() {
                    update_manager
                        .start_test_check(crate::update_manager::UpdateTestMode::Download);
                }
                ui.label(
                    egui::RichText::new(
                        "跑完检查→下载→sha256 校验就停，删掉临时包，不替换当前程序。",
                    )
                    .size(12.0)
                    .weak(),
                );
                ui.add_space(6.0);
                if ui.button("完整测试（会替换当前程序）").clicked() {
                    update_manager
                        .start_test_check(crate::update_manager::UpdateTestMode::Install);
                }
                ui.label(
                    egui::RichText::new(
                        "连安装一起跑：会把程序本体换成 release 版，重启后生效。debug 版自己会被顶掉。",
                    )
                    .size(12.0)
                    .weak(),
                );
            });
        });
    }
}