use std::sync::Arc;
use std::time::{Duration, Instant};
use eframe::egui;
use eframe::glow::Context;
use sysinfo::{get_current_pid, System, ProcessesToUpdate, ProcessRefreshKind, Pid};
use simple_login::smp::{save_config, AuthStatus};
use crate::logger::LogBuffer;
use crate::admin::{AdminState, Overlay};
use crate::widgets::*;
use crate::pages::about::AboutPage;
use crate::pages::account::AccountPage;
use crate::pages::admin_overlay;
use crate::pages::home::HomePage;
use crate::pages::logs::LogPage;
use crate::pages::notice::NoticePage;
use crate::pages::settings::SettingsPage;
use crate::pages::Page;
use crate::theme::{AccentChoice, AppTheme};
use crate::smp::{SmpConfig, load_config, make_client, do_status};
use reqwest::blocking::Client;
use crate::auto_login_manager::{AutoLoginManager, AutoLoginState, AutoLoginEvent};
use crate::tray::TrayApp;
use crate::update_manager::{UpdateManager, UpdateState};
use crate::single_instance::Instance;

/// 第一次启动时的窗口大小（点）。界面整体有 1.2 倍缩放，内容区约 650x433，
/// 刚好放得下账号页的按钮和日志页的选项。之后就按用户拖出来的尺寸恢复。
pub const DEFAULT_WINDOW: [f32; 2] = [780.0, 520.0];
/// 界面能正常显示的下限。比这还小的窗口（比如老版本默认的 545x355 被记进 app.ron）
/// 无论是新建还是恢复，都会被拉回默认大小。
pub const MIN_WINDOW: [f32; 2] = [700.0, 450.0];

pub struct MyApp {
    /// 托盘；Linux 上缺 appindicator 之类时可能压根没建起来
    tray_app: Option<Arc<TrayApp>>,
    /// 托盘事件：后台线程收到菜单/图标点击后从这里递给主线程
    tray_rx: Option<std::sync::mpsc::Receiver<crate::tray::TrayCmd>>,
    /// 托盘图标当前是否显示（跟着设置里的「托盘图标」开关走）
    tray_icon_shown: bool,
    /// 托盘右键菜单（自己画的，不走系统菜单，见 traymenu.rs）
    tray_menu: crate::traymenu::TrayMenu,
    /// 窗口是否可见
    is_window_visible: bool,
    /// 本次是开机自启拉起来的，且用户要求缩到托盘
    start_minimized: bool,
    /// 窗口还停在屏幕外的停放位置（首帧被 eframe 强制显示时用的）
    parked_offscreen: bool,
    /// 主窗口是为了弹托盘菜单才收起来的：菜单一收起就自动叫回来
    menu_hid_root: bool,
    /// 缩进托盘前窗口的位置，叫回来时按它摆回去
    hidden_pos: Option<egui::Pos2>,
    /// 叫回主窗口的第二步还有几帧：>0 表示窗口已经在屏幕外亮了，等着画完再挪过去
    restore_wait: u8,
    /// 第二步要把窗口挪到的位置
    restore_pos: Option<egui::Pos2>,
    /// 上一帧是不是最小化状态，用来抓「刚点最小化」这一下
    last_minimized: bool,
    /// 启动动画（开机自启直接进托盘时不放）
    splash: Option<crate::splash::Splash>,
    /// 是否正在退出
    is_quitting: bool,
    /// 系统信息
    sys: System,
    /// 当前进程PID
    pid: Pid,
    /// 内存占用
    memory: Option<u64>,
    /// 上次刷新内存时间
    last_memory_refresh: Instant,
    /// 上次刷新网络状态时间
    last_network_refresh: Instant,
    /// 主题样式
    app_theme: AppTheme,
    /// 用户选的界面主题色，改了立刻重刷视觉
    accent: AccentChoice,
    applied_accent: AccentChoice,
    /// 配置文件
    smp_config: SmpConfig,
    /// 弹窗队列
    toast_manager: ToastManager,
    /// 所有页面
    current_page: Page,
    /// 主页
    home: HomePage,
    // 账户页面
    account: AccountPage,
    /// 设置页面
    settings: SettingsPage,
    /// 日志页面
    log: LogPage,
    /// 公告页面：启动时自动拉取，未读会在导航上标出来
    notice: NoticePage,
    /// 关于页面
    about: AboutPage,
    /// 内存中的日志
    log_buffer: LogBuffer,
    /// HTTP客户端
    client: Client,
    /// 后台线程返回的网络状态
    status_rx: Option<std::sync::mpsc::Receiver<AuthStatus>>,
    /// 自动登录管理器
    auto_login_manager: AutoLoginManager,
    /// 上次的自动登录状态
    last_auto_login: bool,
    /// 上次发起的检查失败后，等这么久再试一次，避免每帧都去撞端点
    update_retry_at: Option<Instant>,
    /// 更新管理器
    update_manager: UpdateManager,
    /// 上一次更新检查结果
    last_update_state: UpdateState,
    /// 重启倒计时
    auto_restart_countdown: Option<Instant>,
    /// 单实例句柄：持有互斥体，并接收其他进程发来的“激活窗口”通知
    single_instance: Instance,
    /// 管理员账户：登录、注册、超时锁定
    admin: AdminState,
    /// 环境检测：当前网络连不上本校门户就算异常，账号板块不可用、主页只留提示
    env_abnormal: bool,
    /// 环境检测是否出过结论（首帧还没结果时不限制，免得闪一下）
    env_checked: bool,
    /// 上次环境检测时间（网络换了会重测）
    last_env_check: Option<Instant>,
    /// 后台线程回报环境检测结果
    env_rx: Option<std::sync::mpsc::Receiver<bool>>,
    /// 启动时后台同步云端黑名单的结果通道
    ban_rx: Option<std::sync::mpsc::Receiver<Result<simple_login::certchain::BanList, String>>>,
}

/// 环境检测的重测间隔：网络切换后最多要等这么久才恢复
const ENV_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// 当前 Unix 时间戳（秒）
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 把主窗口立刻挪到屏幕外（必须在首帧绘制前调用，晚了就闪出来了）
#[cfg(windows)]
fn park_window_offscreen_now() {
    use core::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        fn SetWindowPos(
            hwnd: *mut c_void,
            insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;

    let class: Vec<u16> = "Window Class\0".encode_utf16().collect();
    let title: Vec<u16> = "SimpleLogin\0".encode_utf16().collect();
    // SAFETY: 只查本进程自己的窗口并移位置，参数都是合法的 NUL 结尾宽字符串。
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), title.as_ptr());
        if !hwnd.is_null() {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                -16000,
                -16000,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(not(windows))]
fn park_window_offscreen_now() {}

/// 窗口摆到工作区中间偏上（屏幕外停放后归位用）
/// 缩进托盘时主窗口的停放位置（屏幕外，被系统顶出来也看不见）
const PARK_X: f32 = -16000.0;
const PARK_Y: f32 = -16000.0;

/// 叫回主窗口时先在屏幕外的停放位置画几帧，再挪到用户眼前。
///
/// 隐藏期间 egui 根本不画（`glow_integration` 里 `is_visible == false` 会跳过
/// painter），所以窗口一被显示出来，交换链里还是藏之前那张旧内容——
/// 直接挪到屏幕上就是"一个空窗闪一下"。先让它在看不见的地方亮一帧、把内容
/// 画新的，再挪过去。2 帧足够覆盖"显示到绘制完成"这一段。
const RESTORE_FRAMES: u8 = 2;

fn centered_window_pos(ctx: &egui::Context) -> Option<egui::Pos2> {
    let monitor = ctx.input(|i| i.viewport().monitor_size)?;
    let size = ctx
        .input(|i| i.viewport().inner_rect)
        .map(|rect| rect.size())
        .unwrap_or(egui::vec2(DEFAULT_WINDOW[0], DEFAULT_WINDOW[1]));
    Some(egui::pos2(
        ((monitor.x - size.x) * 0.5).max(0.0),
        ((monitor.y - size.y) * 0.42).max(0.0),
    ))
}

impl MyApp {
    /// 托盘到底能不能用：系统托盘建起来了就算。图标常驻，与「最小化到托盘」开关无关
    fn tray_active(&self) -> bool {
        self.tray_app.is_some()
    }

    pub fn new(
        cc: &eframe::CreationContext,
        fonts: egui::FontDefinitions,
        log_buffer: LogBuffer,
        tray_app: Option<Arc<TrayApp>>,
        single_instance: Instance,
    ) -> Self {
        let app_theme = cc.storage
            .and_then(|s| eframe::get_value(s, "app_theme"))
            .unwrap_or(AppTheme::System);

        let accent: AccentChoice = cc
            .storage
            .and_then(|s| eframe::get_value(s, "accent_theme"))
            .unwrap_or_default();

        let config = load_config();
        // 更新线程读的是这份运行时值，配置一加载就先同步过去
        crate::update_provider::set_lan_manifest_url(&config.lan_update_url);
        cc.egui_ctx.set_theme(match app_theme {
            AppTheme::System => egui::ThemePreference::System,
            AppTheme::Light => egui::ThemePreference::Light,
            AppTheme::Dark => egui::ThemePreference::Dark,
        });
        cc.egui_ctx.set_fonts(fonts);
        cc.egui_ctx.set_zoom_factor(1.2);
        // 令牌先落地，后面所有页面取色都走它
        crate::theme::apply(&cc.egui_ctx, accent);

        let mut sys = System::new().unwrap();
        let pid = get_current_pid().ok().expect("无法读取当前PID");
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory());
        let memory = sys.process(pid).map(|p| p.memory());
        let client = make_client();

        let status = if config.auto_login { "开启" } else { "关闭" };
        // 托盘事件交给后台线程阻塞收，窗口藏起来时也能马上响应（见 tray::spawn_event_pump）
        let mut tray_rx = None;
        if let Some(tray) = &tray_app {
            tray.set_guard_status(&format!("守护状态: {}", status));
            let (tx, rx) = std::sync::mpsc::channel();
            tray.spawn_event_pump(cc.egui_ctx.clone(), tx);
            tray_rx = Some(rx);
        }

        // 开机自启 + 用户勾了"最小化到托盘"：这一轮干脆不显示窗口，
        // 只留托盘图标。手动双击启动没有 --autostart，不受影响。
        // 没有托盘还缩到托盘就等于窗口再也找不回来，这种时候老老实实显示主界面。
        // Linux 上窗口一旦隐藏 eframe 就不再跑 logic，托盘事件没人处理，同样不能缩。
        // 托盘图标常驻：系统托盘建起来就一直显示。
        // 「最小化到托盘」只管最小化按钮的行为，不再决定图标显不显示（#29）
        let tray_configured = tray_app.is_some() && config.minimize_to_tray;
        let tray_icon_visible = tray_app.is_some();
        let start_minimized = tray_configured
            && cfg!(not(target_os = "linux"))
            && crate::autostart::launched_by_autostart()
            && config.minimize_on_autostart;
        if start_minimized {
            tracing::info!("开机自启：本次启动直接缩到托盘");
            // eframe 的首帧会强制显示窗口，先把窗口推到屏幕外，视觉上就没有这一下
            park_window_offscreen_now();
        }

        let mut app = Self {
            tray_app,
            tray_rx,
            // 图标常驻，main 里建托盘时已经设过可见性
            tray_icon_shown: tray_icon_visible,
            tray_menu: crate::traymenu::TrayMenu::default(),
            is_window_visible: !start_minimized,
            start_minimized,
            parked_offscreen: start_minimized,
            menu_hid_root: false,
            hidden_pos: None,
            restore_wait: 0,
            restore_pos: None,
            last_minimized: false,
            splash: if start_minimized {
                None
            } else {
                Some(crate::splash::Splash::new())
            },
            is_quitting: false,
            sys,
            pid,
            memory,
            last_memory_refresh: Instant::now(),
            last_network_refresh: Instant::now(),
            app_theme,
            accent,
            applied_accent: accent,
            smp_config: config.clone(),
            toast_manager: ToastManager::new(),
            current_page: Page::default(),
            home: HomePage::new(config.portal_origin.clone()),
            account: AccountPage::new(&config),
            settings: SettingsPage::new(&config),
            log: LogPage::default(),
            notice: NoticePage::new(),
            about: AboutPage::default(),
            log_buffer,
            client,
            status_rx: None,
            auto_login_manager: AutoLoginManager::new(),
            last_auto_login: false,
            update_retry_at: None,
            update_manager: UpdateManager::new(),
            last_update_state: UpdateState::Idle,
            auto_restart_countdown: None,
            single_instance,
            admin: AdminState::new(),
            env_abnormal: false,
            env_checked: false,
            last_env_check: None,
            env_rx: None,
            ban_rx: Some(simple_login::banlist::sync_in_background()),
        };

        // 公告：每次打开都去拉一次，界面先用缓存渲染，拉到了再换（离线也不空着）
        app.notice.start_fetch(&cc.egui_ctx);
        app
    }

    /// 收启动时那次黑名单同步的结果：
    /// 成功了就重新判断授权是否被拉黑，命中的话立刻按未授权处理并提示；
    /// 还没回来就把通道放回去，下一帧再看。
    fn poll_ban_sync(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.ban_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(list)) => {
                tracing::info!("云端黑名单已同步，共 {} 条", list.entries.len());
                if let Some(msg) = self.settings.refresh_after_ban_sync() {
                    // 拉到新黑名单才发现被拉黑：授权立刻失效，调试模式一起收掉
                    simple_login::mode::set_licensed(false);
                    simple_login::mode::set_owner(false);
                    simple_login::mode::set_debug(false);
                    tracing::warn!("启动同步发现授权已被拉黑：{msg}");
                    self.toast_manager.push(ToastLevel::Error, msg);
                }
            }
            Ok(Err(e)) => tracing::warn!("启动黑名单同步失败，继续用本地缓存：{e}"),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                // 4 秒超时的网络请求，别让界面等，先放回去
                self.ban_rx = Some(rx);
                ctx.request_repaint_after(Duration::from_millis(500));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    /// 记一次“检查成功”，按配置的间隔不再重复检查
    fn mark_update_checked(&mut self) {
        self.smp_config.last_update_check = Some(unix_now());
        self.update_retry_at = None;
        if let Err(e) = save_config(&self.smp_config) {
            tracing::warn!("保存更新检查时间失败: {}", e);
        }
    }

    /// 环境检测：连得上本校门户就是正常环境
    ///
    /// 判定很轻（只建 TCP 连接），丢后台线程跑，不占 UI 帧。
    /// L3-Owner 在自己的机器上可能根本不在校园网里，直接放行，别把开发者自己锁在外面。
    fn refresh_env_check(&mut self, ctx: &egui::Context) {
        // 等结果期间保持低频重绘，别让结论卡在没人刷的帧里
        if self.env_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        // 1) 收上次的结果（先把通道取出来，免得借用和赋值打架）
        if let Some(rx) = self.env_rx.take() {
            match rx.try_recv() {
                Ok(ok) => {
                    self.env_checked = true;
                    let abnormal = !ok;
                    if abnormal && !self.env_abnormal {
                        tracing::warn!("环境检测：门户不可达，功能受限");
                        self.toast_manager.push(
                            ToastLevel::Warning,
                            "当前环境异常，主要功能已锁定",
                        );
                    }
                    self.env_abnormal = abnormal;

                    // 限制一生效就别把用户留在账号页，否则表单还在眼前晃
                    let static_ok = self.smp_config.auth_url.is_some();
                    if abnormal && !static_ok && !self.settings.is_l3()
                        && self.current_page == Page::Account
                    {
                        self.current_page = Page::Home;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    // 还没有结果，放回去下一帧再看
                    self.env_rx = Some(rx);
                }
            }
        }

        if !self.env_restricted() {
            // L3 授权当次可能刚导入，先把残留的异常状态清掉
            self.env_abnormal = false;
        }

        // 2) 到点了就重测一次
        let due = match self.last_env_check {
            None => true,
            Some(t) => t.elapsed() >= ENV_CHECK_INTERVAL,
        };
        if !due || self.env_rx.is_some() || self.settings.is_l3() {
            return;
        }

        self.last_env_check = Some(Instant::now());
        let portal = self.smp_config.portal_origin.clone();
        let static_url = self.smp_config.auth_url.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.env_rx = Some(rx);
        std::thread::spawn(move || {
            let ok = crate::env_check::check(portal.as_deref(), static_url.as_deref());
            let _ = tx.send(ok);
        });
        ctx.request_repaint_after(Duration::from_millis(300));
    }

    /// 是否按「环境异常」限制功能。拿到结论之前一律按正常处理。
    fn env_restricted(&self) -> bool {
        self.env_abnormal && self.env_checked && !self.settings.is_l3()
    }

    fn refresh_memory_if_needed(&mut self) {
        if self.last_memory_refresh.elapsed() < Duration::from_millis(self.smp_config.memory_refresh_interval_ms) {
            return;
        }
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            true,
            ProcessRefreshKind::nothing().with_memory());
        self.memory = self.sys.process(self.pid).map(|p| p.memory());
        self.last_memory_refresh = Instant::now();
    }

    // 将 do_status 移入后台线程，防止卡死
    fn refresh_network_status_async(&mut self, ctx: &egui::Context) {
        // 轮询是否拿到了结果
        if let Some(rx) = &self.status_rx {
            if let Ok(new_status) = rx.try_recv() {
                tracing::debug!("网络状态刷新: {new_status:?}");
                self.home.status = Some(new_status);
                self.status_rx = None;
            } else {
                // 等待结果期间，高频重绘
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }

        // 如果正在登录/登出，暂停自动轮询，避免状态冲突
        if self.home.is_processing{
            return;
        }

        if self.last_network_refresh.elapsed() < Duration::from_millis(self.smp_config.network_refresh_interval_ms) {
            return;
        }

        // 如果没有正在跑的检测，就起一个
        if self.status_rx.is_none() {
            let origin = self.smp_config.portal_origin.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.status_rx = Some(rx);
            self.last_network_refresh = Instant::now();

            std::thread::spawn(move || {
                let status = do_status(origin.as_deref());
                let _ = tx.send(status);
            });
        }
    }

    /// 藏进托盘时把窗口一起挪到屏幕外。
    ///
    /// 光 Visible(false) 不够：Windows 上偶尔会在弹托盘菜单的那一刻把主窗口
    /// 顶出来一帧（egui 侧都看不到这个变化），停在屏幕外就算被顶出来也看不见。
    fn park_root_offscreen(&mut self, ctx: &egui::Context) {
        // 又要藏起来了，还没走完的「挪回用户眼前」作废
        self.cancel_restore_move();
        if let Some(rect) = ctx.input(|i| i.viewport().outer_rect)
            && rect.min.x > -8000.0
        {
            self.hidden_pos = Some(rect.min);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            PARK_X, PARK_Y,
        )));
    }

    /// 把主窗口叫出来（托盘左键、菜单「打开主界面」都走这里）
    fn show_main_window(&mut self, ctx: &egui::Context) {
        self.is_window_visible = true;
        // 系统层面先放开：摘掉隐藏时打的 WS_EX_NOACTIVATE 并显式显示
        // （隐藏时窗口被我们直接动过，winit 自己的可见性状态可能已经过时）
        crate::winwatch::show_main();
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        // 但先别挪到用户眼前：这会儿窗口还停在屏幕外的停放位置，亮起来的第一帧
        // 交换链里是隐藏之前的旧内容（egui 隐藏期间跳过绘制）。先在看不见的地方
        // 把内容画新的，restore_wait 数完再挪过去，见 step_restore_move
        self.restore_pos = self.hidden_pos.take().or_else(|| centered_window_pos(ctx));
        self.restore_wait = RESTORE_FRAMES;
        ctx.request_repaint();
    }

    /// 每帧推进一步「把主窗口挪回用户眼前」：等屏幕外那几帧画完再挪
    fn step_restore_move(&mut self, ctx: &egui::Context) {
        if self.restore_wait == 0 {
            return;
        }
        self.restore_wait -= 1;
        if self.restore_wait == 0
            && let Some(pos) = self.restore_pos.take()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        ctx.request_repaint();
    }

    /// 取消还没走完的「叫回来」第二步（又被藏起来了）
    fn cancel_restore_move(&mut self) {
        self.restore_wait = 0;
        self.restore_pos = None;
    }

    /// 退出（托盘菜单「退出」、图标消失后也没别的入口）
    fn quit_from_tray(&mut self, ctx: &egui::Context) {
        // 先把托盘图标摘掉：下面要么 Close 正常退出，要么 600ms 后强制退出，
        // 两条路都不会再回来了，不摘的话 Windows 上会留个点了没反应的残影
        if let Some(tray) = &self.tray_app {
            let _ = tray.tray_icon.set_visible(false);
        }
        crate::updater::cleanup_partial_downloads();
        // 强制退出会跳过 eframe 的 save / on_exit，配置（含登录状态）先自己写一遍，
        // 不然下次启动就没有「在线字段」，退出登录按不动
        if let Err(e) = save_config(&self.smp_config) {
            tracing::error!("退出前保存配置失败: {e}");
        }
        self.is_quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        ctx.request_repaint();
        // Close 只是往视口里塞一个「请求关闭」，eframe 还得再跑一帧才算数；
        // 窗口藏着时那一帧不一定来，所以起个看门狗兜底，别让用户去点窗口
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(600));
            std::process::exit(0);
        });
    }

    /// 托盘菜单里点了一项
    fn handle_tray_menu_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::traymenu::TrayMenuAction,
    ) {
        use crate::traymenu::TrayMenuAction as A;
        match action {
            A::ShowWindow => self.show_main_window(ctx),
            A::OpenSettings => {
                self.current_page = Page::Settings;
                self.show_main_window(ctx);
            }
            A::Quit => self.quit_from_tray(ctx),
            A::ToggleAutoLogin => {
                let on = !self.smp_config.auto_login;
                self.tray_toggle(
                    "状态守护",
                    on,
                    |c, v| c.auto_login = v,
                    "状态守护开启成功",
                    "状态守护关闭成功",
                    "状态守护开启失败",
                    "状态守护关闭失败",
                );
            }
        }
    }

    /// 托盘菜单里改一个布尔开关：写配置 + 落盘 + 失败回滚 + toast，
    /// 再把设置页那份本地副本对齐，免得两边显示不一样
    fn tray_toggle(
        &mut self,
        name: &str,
        on: bool,
        set: impl Fn(&mut SmpConfig, bool),
        on_msg: &str,
        off_msg: &str,
        fail_on_msg: &str,
        fail_off_msg: &str,
    ) {
        set(&mut self.smp_config, on);
        match save_config(&self.smp_config) {
            Ok(_) => {
                tracing::info!("托盘菜单：{}已{}", name, if on { "开启" } else { "关闭" });
                self.toast_manager
                    .push(ToastLevel::Success, if on { on_msg } else { off_msg });
            }
            Err(e) => {
                set(&mut self.smp_config, !on);
                tracing::error!("{name}保存失败: {e}");
                self.toast_manager
                    .push(ToastLevel::Error, if on { fail_on_msg } else { fail_off_msg });
            }
        }
        self.settings.sync_from_config(&self.smp_config);
    }
}

impl eframe::App for MyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Linux 上托盘菜单是 GTK 信号，得在每帧把 GTK 的事件循环推一下，
        // 否则点了「显示主界面 / 退出」一点反应都没有
        crate::tray::pump_gtk_events();

        // 窗口探针：12ms 采样本进程可见窗口 + 前台窗口，一变就写日志。
        // 「右键托盘时闪一下的大空窗」这类问题只能靠它抓现行
        crate::winwatch::start_trace();

        // 单实例：另一个进程请求把本窗口激活（用户又双击了一次图标）
        if self.single_instance.take_activation_request() {
            self.show_main_window(ctx);
        }

        // 叫回主窗口的第二步：屏幕外已经画过一帧了，现在把它挪到用户眼前
        self.step_restore_move(ctx);

        if self.smp_config.auto_login != self.last_auto_login {
            let status = if self.smp_config.auto_login { "开启" } else { "关闭" };
            if let Some(tray) = &self.tray_app {
                tray.set_guard_status(&format!("守护状态: {}", status));
            }
            self.last_auto_login = self.smp_config.auto_login;
        }

        // eframe 画完第一帧会无条件把窗口显示出来（native/epi_integration.rs 的
        // post_rendering 里有 window.set_visible(true)），所以开机自启要缩托盘时
        // 光"不主动显示"没用：头几帧得明确发 Visible(false) 把它按回去。
        if self.start_minimized && !self.is_window_visible && ctx.cumulative_pass_nr() <= 4 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            // 首帧那次显示发生在屏幕外的停放点上，趁窗口已隐藏把它挪回中央，
            // 免得 eframe 把 -16000 当成窗口位置写进持久化文件。
            if self.parked_offscreen {
                self.parked_offscreen = false;
                if let Some(pos) = centered_window_pos(ctx) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                }
            }
        } else if ctx.cumulative_pass_nr() == 1 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            // 上次是缩在托盘里退出的，存下来的位置在屏幕外，拉回屏幕中间
            if let Some(rect) = ctx.input(|i| i.viewport().outer_rect)
                && rect.min.x < -8000.0
                && let Some(pos) = centered_window_pos(ctx)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            // 老版本默认窗口是 545x355，这个尺寸会写进 app.ron，之后每次启动都按它恢复，
            // 改了默认值也盖不掉。首帧发现窗口比可用下限还小，就拉到默认大小。
            if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
                if rect.width() < MIN_WINDOW[0] - 0.5 || rect.height() < MIN_WINDOW[1] - 0.5 {
                    tracing::info!(
                        "恢复出来的窗口过小({}x{})，调整为 {}x{}",
                        rect.width().round(),
                        rect.height().round(),
                        DEFAULT_WINDOW[0],
                        DEFAULT_WINDOW[1]
                    );
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        DEFAULT_WINDOW[0],
                        DEFAULT_WINDOW[1],
                    )));
                }
            }
        }
        let resolved = self.app_theme.get_theme(ctx);
        if ctx.global_style().visuals.dark_mode != matches!(resolved, egui::Theme::Dark) {
            let system_theme = match resolved {
                egui::Theme::Light => egui::viewport::SystemTheme::Light,
                egui::Theme::Dark => egui::viewport::SystemTheme::Dark,
            };
            ctx.set_theme(resolved);
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(system_theme));
        }

        // 设置页换了主题色：重刷视觉，其他什么都不用动
        if self.accent != self.applied_accent {
            crate::theme::apply(ctx, self.accent);
            self.applied_accent = self.accent;
        }

        self.refresh_memory_if_needed();
        self.refresh_network_status_async(ctx);
        self.refresh_env_check(ctx);

        // 管理员账户：有人动鼠标键盘就算“在用”，闲置到点自动锁回去
        if self.admin.authenticated() {
            let active = ctx.input(|i| {
                i.pointer.any_down()
                    || i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Key { .. }
                                | egui::Event::Text(_)
                                | egui::Event::PointerButton { .. }
                                | egui::Event::MouseWheel { .. }
                        )
                    })
            });
            if active {
                self.admin.touch();
            }
        }
        self.admin.tick();
        // 登录态一没就立刻把遮罩摆上，别留一帧能点设置的空档
        self.admin.ensure_locked();
        if self.admin.overlay.is_some() || self.admin.awaiting_timeout() {
            // 计时登录期间也要定时醒来，到点才能马上锁屏
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        let is_offline = matches!(self.home.status, Some(AuthStatus::Offline { .. }));
        let is_online = matches!(self.home.status, Some(AuthStatus::Online));
        if is_online && self.auto_login_manager.state == AutoLoginState::Suspended {
            self.auto_login_manager.resume();
        }

        // 没有账号密码时不做自动登录：首次启动还没填账号，拿空账号去撞门户只会刷一串报错
        let has_account = !self.account.username.trim().is_empty() && !self.account.password.trim().is_empty();
        if has_account && !self.home.is_processing && self.smp_config.auto_login{
            let events = self.auto_login_manager.tick(
                &self.client,
                &self.smp_config,
                is_offline,
                &self.account.username,
                &self.account.password,
            );

            for event in events {
                match event {
                    AutoLoginEvent::ReconnectSuccess { online_fields, portal_origin, auth_cache } => {
                        self.smp_config.online_fields = Some(online_fields);
                        self.smp_config.portal_origin = Some(portal_origin);
                        self.smp_config.auth_cache = Some(auth_cache);
                        let _ = save_config(&self.smp_config);
                        self.toast_manager.push(ToastLevel::Success, "重连成功！");
                        self.home.status = Some(AuthStatus::Online);
                    }
                    AutoLoginEvent::ReconnectFailed(reason) => {
                        tracing::warn!("后台自动重连失败: {}", reason);
                    }
                    AutoLoginEvent::RetriesExhausted => {
                        self.toast_manager.push(ToastLevel::Error, "多次重连失败，已停止自动重连，请手动检查");
                        tracing::error!("多次重连失败，已停止自动重连，请手动检查");
                    }
                }
            }
        }

        self.poll_ban_sync(ctx);
        // 公告：收启动时那次拉取的结果，有新公告就在这一帧提醒
        self.notice.tick(ctx, &mut self.smp_config, &mut self.toast_manager);

        // 更新检查：按设置里的间隔（默认 10 分钟），只有“检查成功”才刷新时间戳。
        // 离线或请求失败时不动时间戳，等下次在线、过了退避时间再补。
        if is_online
            && self.update_manager.state == UpdateState::Idle
            && self
                .update_retry_at
                .map_or(true, |t| t.elapsed() >= Duration::from_secs(600))
        {
            let now = unix_now();
            // 间隔来自设置页（1~1440 分钟），越界值当默认值处理，别让配置手改成 0 就把端点刷爆
            let interval_minutes = self
                .smp_config
                .update_interval_minutes
                .clamp(
                    simple_login::smp::MIN_UPDATE_INTERVAL_MINUTES,
                    simple_login::smp::MAX_UPDATE_INTERVAL_MINUTES,
                );
            let interval_secs = interval_minutes * 60;
            let due = match self.smp_config.last_update_check {
                Some(last) => now.saturating_sub(last) >= interval_secs,
                None => true,
            };
            if due {
                tracing::info!(
                    "距上次成功检查更新 {} 分钟（间隔 {} 分钟），开始检查",
                    self.smp_config
                        .last_update_check
                        .map(|t| now.saturating_sub(t) / 60)
                        .unwrap_or(0),
                    interval_minutes
                );
                self.update_manager.start_check(self.smp_config.auto_update, true);
            }
        }
        self.update_manager.tick(ctx);

        // 取消请求发出后如果迟迟等不到下载线程收尾，直接把界面放开，别让人卡在「正在取消」
        if self.update_manager.settle_cancel(Duration::from_secs(8)) {
            self.toast_manager.push(ToastLevel::Info, "已取消更新");
            self.last_update_state = UpdateState::Idle;
        }

        let current_state = self.update_manager.state.clone();
        if current_state != self.last_update_state {
            match &current_state {
                // 刚开始下载（进度还是 0）才算「发现新版本」，避免下载中被后续进度事件重复触发
                UpdateState::Downloading { progress, .. }
                    if *progress == 0.0
                        && !matches!(self.last_update_state, UpdateState::Downloading { .. }) =>
                {
                    if self.update_manager.is_auto_restart {
                        self.toast_manager.push(ToastLevel::Info, "发现新版本，正在后台静默下载并安装...");
                    }
                    self.mark_update_checked();
                }
                UpdateState::UpToDate => {
                    // 检查成功且没有新版本，同样算一次有效检查
                    tracing::info!("更新检查完成：已是最新版本");
                    self.mark_update_checked();
                }
                UpdateState::Available { version } => {
                    // Windows：自动更新被关掉了，只提示。
                    // macOS / Linux：压根没有发布包，只能提示去官网下
                    let msg = if cfg!(windows) {
                        format!("发现新版本 {version}，自动更新已关闭，可在「关于」页手动更新")
                    } else {
                        format!("发现新版本 {version}，当前平台请到官网下载更新")
                    };
                    tracing::info!("{msg}");
                    self.toast_manager.push(ToastLevel::Info, msg);
                    self.mark_update_checked();
                }
                UpdateState::Cancelled => {
                    self.toast_manager.push(ToastLevel::Info, "已取消更新");
                    self.update_manager.state = UpdateState::Idle;
                }
                UpdateState::ReadyToRestart => {
                    if self.update_manager.is_auto_restart {
                        self.toast_manager.push(ToastLevel::Success, "更新已就绪，程序将在 3 秒后自动重启...");
                        self.auto_restart_countdown = Some(Instant::now()); // 开始倒计时
                    } else {
                        self.toast_manager.push(ToastLevel::Success, "更新已下载，请在关于页面手动重启。");
                    }
                    self.mark_update_checked();
                }
                UpdateState::Error(e) => {
                    // 失败不算一次有效检查，时间戳不动；10 分钟后再试，避免每帧重试
                    self.update_retry_at = Some(Instant::now());
                    // 网络本来就不通时更新检查必然失败，只记日志，别在右下角弹报错
                    let network_down = matches!(
                        self.home.status,
                        Some(AuthStatus::Offline { .. }) | Some(AuthStatus::Failed(_))
                    );
                    if network_down {
                        tracing::warn!("更新检查失败（当前离线）: {}", e);
                    } else {
                        self.toast_manager.push(ToastLevel::Error, format!("更新失败: {}", e));
                    }
                }
                _ => {}
            }
            self.last_update_state = current_state;
        }

        // 处理自动重启倒计时
        if let Some(start_time) = self.auto_restart_countdown {
            if start_time.elapsed() > Duration::from_secs(3) {
                self.auto_restart_countdown = None;
                if let Some(_update) = self.update_manager.pending_update.take() {
                    // 执行重启。不用 shipup 的 restart_with，避免闪一个 cmd/ping 黑框
                    match crate::restart::schedule_restart_after_install() {
                        Ok(()) => {
                            tracing::info!("更新安装完成，正在重启以应用新版本");
                            std::process::exit(0);
                        }
                        Err(e) => {
                            tracing::error!("自动重启失败：{e}");
                            self.toast_manager.push(ToastLevel::Error, "自动重启失败，请稍后重试。");
                            // 失败后回退状态，否则程序会一直卡在“正在重启”的假象中
                            self.update_manager.state = UpdateState::Error(e);
                            self.update_manager.is_auto_restart = false;
                            self.last_update_state = UpdateState::Idle;
                        }
                    }
                }
            } else {
                // 倒计时期间保持刷新，保证 Toast 能动
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }

        // 勾了「最小化到托盘」时，点最小化就把窗口藏进托盘（#28）。
        // 只在最小化那一刻处理一次，恢复显示后 last_minimized 会跟着复位。
        // 窗口被平台接管、拿不到状态时是 None，按「没最小化」处理
        let minimized_now = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        if minimized_now && !self.last_minimized && self.smp_config.minimize_to_tray {
            if self.tray_app.is_some() {
                #[cfg(not(target_os = "linux"))]
                {
                    self.is_window_visible = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.park_root_offscreen(ctx);
                    // 系统层面也按下去：挪到屏幕外 + SW_HIDE + 掐掉激活，
                    // 之后再被系统"顺带"摆出来也只会摆在屏幕外
                    crate::winwatch::hide_main();
                }
                #[cfg(target_os = "linux")]
                {
                    // Linux 上窗口隐藏后 eframe 不再跑 logic，托盘事件没人消费，
                    // 窗口就再也叫不回来了，所以这里只留普通最小化
                }
            }
        }
        self.last_minimized = minimized_now;

        // 检查是否有“关闭窗口”的请求
        if ctx.input(|i| i.viewport().close_requested()) && !self.is_quitting {
            // 关窗口一律收进托盘，跟「最小化到托盘」勾不勾无关（#29）；
            // 只有托盘根本没建起来（Linux 缺 appindicator）才真的退出，
            // 否则窗口藏起来就再也叫不回来了。退出软件走托盘菜单的「退出」
            if !self.tray_active() {
                self.is_quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            } else {
                // 发送 CancelClose，阻止程序退出
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);

                #[cfg(target_os = "linux")]
                {
                    // Linux 上窗口一旦 Visible(false)，eframe 就不跑 logic 了：
                    // 托盘菜单的 GTK 信号、MenuEvent 通道都没人消费，从托盘再也唤不回来。
                    // 所以这里只最小化，任务栏留个条目换托盘能用。
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                #[cfg(not(target_os = "linux"))]
                {
                    // 隐藏主窗口（实现“最小化到托盘”）
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    self.park_root_offscreen(ctx);
                    crate::winwatch::hide_main();
                }

                // 记录窗口状态为隐藏（供托盘逻辑使用）
                self.is_window_visible = false;
            }
        }

        // 托盘图标常驻，正常情况下一开始就是显示的；这里只在托盘刚建好、
        // 或者平台把图标吞掉之后对齐一次
        let want_tray_icon = self.tray_active();
        if want_tray_icon != self.tray_icon_shown {
            if let Some(tray) = &self.tray_app {
                if let Err(e) = tray.tray_icon.set_visible(want_tray_icon) {
                    tracing::warn!("切换托盘图标显示失败: {e}");
                }
            }
            self.tray_icon_shown = want_tray_icon;
        }

        // 托盘事件由 tray::spawn_event_pump 的后台线程阻塞收（窗口藏起来时 eframe
        // 只跑 logic 不画帧，原来的每帧 try_recv 等不到下一帧），收到后丢进通道并
        // request_repaint 叫醒这里。托盘对象本身非 Send，只能在这一帧里碰。
        let mut tray_cmds: Vec<crate::tray::TrayCmd> = match &self.tray_rx {
            Some(rx) => {
                let mut cmds = Vec::new();
                while let Ok(cmd) = rx.try_recv() {
                    cmds.push(cmd);
                }
                cmds
            }
            None => Vec::new(),
        };
        // 右键有时候会顺带送来一条左键事件：这一批里有「弹菜单」就把左键那条丢掉，
        // 不然主窗口会在菜单旁边闪一下
        if tray_cmds
            .iter()
            .any(|c| matches!(c, crate::tray::TrayCmd::Menu { .. }))
        {
            tray_cmds.retain(|c| {
                !matches!(
                    c,
                    crate::tray::TrayCmd::Show | crate::tray::TrayCmd::IconClick
                )
            });
        }

        for cmd in tray_cmds {
            match cmd {
                crate::tray::TrayCmd::Quit => {
                    self.tray_menu.close(ctx);
                    self.quit_from_tray(ctx);
                }
                crate::tray::TrayCmd::Show | crate::tray::TrayCmd::IconClick => {
                    // 菜单还开着的时候点了图标就直接收起来，别两个浮层叠着
                    self.tray_menu.close(ctx);
                    self.show_main_window(ctx);
                }
                // 右键：在鼠标位置弹自绘菜单。锚点要换算成 points
                crate::tray::TrayCmd::Menu { x, y } => {
                    let ppp = ctx.pixels_per_point();
                    let anchor = egui::pos2(x / ppp, y / ppp);
                    self.tray_menu.open_at(anchor);
                    // 菜单弹出时先把主窗口收起来。
                    //
                    // 菜单窗是同一个进程里的第二个 GL 窗口，它第一次呈现的那一帧，
                    // 主窗口偶尔会出现"有边框、没内容"的空窗闪一下（系统层看一直是
                    // 可见的、位置也没变，所以窗口探针抓不到）。让主窗口在菜单开着
                    // 期间离场，这一下就彻底看不见了；菜单收起后再原样叫回来
                    if self.is_window_visible {
                        self.is_window_visible = false;
                        self.menu_hid_root = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        self.park_root_offscreen(ctx);
                        crate::winwatch::hide_main();
                    }
                    ctx.request_repaint();
                }
            }
        }

        // 只要我们自己认为窗口是藏着的，就每帧让系统也保持一致。
        //
        // Windows 上建子窗口 / 抢前台有时会把已经隐藏的主窗口又摆回前台闪一下，
        // 而 egui 侧完全看不到这个变化（`viewport().visible()` 一直是 false，
        // 那条 warn 从来没打出来过）。所以这里不靠 egui 判断，直接在系统层面
        // 每帧按下去一次：挪到屏幕外 + SW_HIDE + WS_EX_NOACTIVATE（掐掉激活，
        // 断掉「被激活顺带摆出来」这条路）。任何时机冒头都压得住，
        // 也顺手留条日志，下次还能看出是什么时刻被顶出来的
        if !self.is_window_visible {
            #[cfg(windows)]
            {
                let pushed = crate::winwatch::hide_main();
                if self.tray_menu.is_open() {
                    if ctx.input(|i| i.viewport().visible()).unwrap_or(false) {
                        tracing::warn!("托盘菜单打开时主窗口被顶了出来，重新隐藏");
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                    if pushed {
                        tracing::warn!("托盘菜单打开时主窗口被系统顶了出来，已收起并挪到屏幕外");
                    }
                } else if pushed {
                    tracing::warn!("主窗口在藏着的时候被系统顶了出来，已收起并挪到屏幕外");
                }
            }
        }

        // 托盘右键菜单：自己画的浮层（#36）。它是 deferred viewport，
        // 开着的时候必须每帧注册一次，不注册 egui 就把那个窗口回收掉
        if self.tray_menu.is_open() {
            let model = crate::traymenu::TrayMenuModel {
                auto_login: self.smp_config.auto_login,
            };
            if let Some(action) = self.tray_menu.show(ctx, &model) {
                self.handle_tray_menu_action(ctx, action);
            }
            // 鼠标悬停要跟手，别等那 100ms 的常规重绘
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.menu_hid_root {
            // 菜单收起来了：把刚才为了避开空窗闪而收走的主窗口原样叫回来
            self.menu_hid_root = false;
            if !self.is_window_visible && !self.is_quitting {
                self.show_main_window(ctx);
            }
        }

        // 保证 100ms 左右有一帧重绘，让界面保持流畅
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // 兜底：任何一帧没铺满也别让底下的清屏色露出来
        ui.painter()
            .rect_filled(ui.max_rect(), 0, ui.visuals().panel_fill);

        self.toast_manager.render(ui.ctx());

        // 公告窗口是独立的系统窗口，关在哪个页面上都该弹出来
        self.about.tick(&self.update_manager);

        // 启动动画没放完就先只画它，主界面等它退场
        if self.splash.is_some() {
            let mut finished = false;
            egui::CentralPanel::default().show(ui, |ui| {
                if let Some(splash) = self.splash.as_mut() {
                    finished = !splash.show(ui);
                }
            });
            if finished {
                self.splash = None;
            } else {
                return;
            }
        }

        // 管理员登录/注册/管理：整窗覆盖，左侧导航也不给点
        if self.admin.overlay.is_some_and(Overlay::is_full) {
            egui::CentralPanel::default().show(ui, |ui| {
                admin_overlay::show_full(ui, &mut self.admin, &mut self.toast_manager);
            });
            return;
        }

        // 离开了设置页就把「更改管理员账户」收起来，别让它跟着跑到别的页面上
        if self.admin.overlay == Some(Overlay::Change) && self.current_page != Page::Settings {
            self.admin.close_overlay();
        }

        // 环境异常时功能降级；但填了静态认证链接就等于留了正规入口，
        // 这时候认证相关的东西照常能用（issue 要求：能正常用静态链接认证）。
        let env_restricted = self.env_restricted() && self.smp_config.auth_url.is_none();

        egui::Panel::left("nav_panel")
            .resizable(false)
            .default_size(140.0)
            .show(ui, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                ui.add_space(6.0);
                ui.heading("简单登录");
                ui.separator();

                // 环境异常时「账号」板块灰掉：点了不切页，只说明原因
                let restricted_pages = [Page::Account];
                let disabled: &[Page] = if env_restricted {
                    &restricted_pages
                } else {
                    &[]
                };

                // 有未读公告就在导航上加个圆点，不用一个个页面去翻
                let unread = self.notice.unread(&self.smp_config);
                let mut options: Vec<(Page, &'static str)> = Vec::with_capacity(Page::ALL.len());
                for &(page, label) in Page::ALL {
                    let label: &'static str = if page == Page::Notice && unread > 0 {
                        "公告 ●"
                    } else {
                        label
                    };
                    options.push((page, label));
                }

                if sliding_nav(
                    ui,
                    "main_nav",
                    &mut self.current_page,
                    &options,
                    disabled,
                    120.0,
                    28.0,
                    4.0,
                )
                .is_some()
                {
                    self.toast_manager
                        .push(ToastLevel::Warning, "当前环境异常，账号板块不可用");
                }
            });

        egui::CentralPanel::default().show(ui, |ui| {
            // 更改/删除管理员账户只盖内容区，左边导航还能看到
            if matches!(
                self.admin.overlay,
                Some(Overlay::Change) | Some(Overlay::Delete)
            ) {
                admin_overlay::show_change(ui, &mut self.admin, &mut self.toast_manager);
                return;
            }
            match self.current_page {
                Page::Home => self.home.ui(
                    ui,
                    &self.client,
                    &mut self.toast_manager,
                    &mut self.smp_config,
                    &self.account.username,
                    &self.account.password,
                    self.auto_login_manager.state,
                    env_restricted,
                ),
                Page::Account => self.account.ui(
                    ui,
                    &mut self.toast_manager,
                    &mut self.smp_config,
                    &self.home.status,
                    self.admin.has_accounts(),
                ),
                Page::Settings => self.settings
                    .ui(ui,
                        &mut self.app_theme,
                        &mut self.accent,
                        &self.memory,
                        &mut self.toast_manager,
                        &mut self.smp_config,
                        &mut self.admin,
                        env_restricted,
                    ),
                Page::Logs => self.log.ui(ui, &self.log_buffer),
                Page::Notice => self.notice.ui(ui, &mut self.smp_config, &mut self.toast_manager),
                Page::About => self.about.ui(ui, &mut self.toast_manager, &mut self.update_manager),
            }
        });

        // 公告窗口单独一个系统窗口，每帧都得注册一次
        self.about.render_notes_window(ui.ctx());
        // 启动提醒弹窗（有新公告时才有）
        self.notice
            .render_popup(ui.ctx(), &mut self.smp_config, &mut self.toast_manager);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "app_theme", &self.app_theme);
        eframe::set_value(storage, "accent_theme", &self.accent);

        // 避免配置文件被占用或磁盘满时导致程序直接崩溃
        if let Err(e) = save_config(&self.smp_config) {
            tracing::error!("保存 smp_config 失败: {}", e);
        }
    }

    // 退出软件不再顺手登出：校园网还连着，用户下次打开还得重新认证一遍才怪。
    // 这里只把登录状态（online_fields / portal_origin）写进配置，
    // 下次启动主页的「退出登录」照样能按，想断网自己点那一下。
    fn on_exit(&mut self, _gl: Option<&Context>) {
        if let Err(e) = save_config(&self.smp_config) {
            tracing::error!("退出时保存配置失败: {e}");
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        // 还是清成不透明的底色：GLow 的交换链没有 alpha，清成透明会被当成黑色，
        // 窗口边上留半像素缝就是一条黑线。托盘菜单的圆角改由窗口外形
        // （SetWindowRgn）裁，不靠透明通道，所以这里不需要透明。
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}