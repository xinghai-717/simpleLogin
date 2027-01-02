#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod splash;
mod theme;
mod pages;
mod widgets;
mod logger;
mod admin;
mod updater;
mod download;
mod tray;
mod traymenu;
mod winwatch;
mod autostart;
mod auto_login_manager;
mod update_manager;
mod update_provider;
mod single_instance;
mod restart;
mod env_check;
mod cert_report;

use std::sync::{Arc, Mutex};
use eframe::egui;
use crate::app::MyApp;
use simple_login::smp;

fn load_icon() -> egui::IconData {
    let icon_bytes = include_bytes!("../assets/app.png");
    let img = image::load_from_memory(icon_bytes).expect("无法加载png文件");
    let img = img.to_rgba8();
    let (width, height) = img.dimensions();
    egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }
}

/// 构造原生窗口选项。渲染器由调用方决定（fastframe 会再覆盖一次）
fn native_options(renderer: eframe::Renderer, park_offscreen: bool) -> eframe::NativeOptions {
    // with_inner_size 只在第一次启动时生效，之后窗口尺寸由 app.ron 里的记录恢复
    let mut viewport = egui::ViewportBuilder::default()
        .with_icon(Arc::new(load_icon()))
        .with_title(simple_login::build_info::window_title())
        .with_inner_size(crate::app::DEFAULT_WINDOW)
        .with_min_inner_size(crate::app::MIN_WINDOW)
        .with_maximize_button(false)
        .with_visible(false);

    if park_offscreen {
        // eframe 画完首帧会无条件 set_visible(true)（它靠这招消除白闪），
        // 开机自启要缩托盘时拦不住，只能先把窗口摆在屏幕外，闪不到人。
        // 应用里隐藏窗口后会把它挪回屏幕中央。
        viewport = viewport.with_position([-16000.0, -16000.0]);
    }

    eframe::NativeOptions {
        viewport,
        renderer,
        ..Default::default()
    }
}

/// 把应用创建闭包打成一个工厂，便于两种启动路径共用
fn make_app(
    fonts: egui::FontDefinitions,
    log_buffer: logger::LogBuffer,
    tray_app: Option<Arc<tray::TrayApp>>,
    single_instance: single_instance::Instance,
) -> eframe::AppCreator<'static> {
    Box::new(move |cc| {
        // macOS 的 NSStatusItem 要 NSApplication 先就位，而 NSApplication 是
        // eframe 在 run_native 里建的，之前那次提前创建注定失败。这里在 GUI
        // 已经起来之后再补一次，成了就有菜单栏图标，不成也不影响主界面。
        #[cfg(target_os = "macos")]
        let tray_app = tray_app.or_else(|| match tray::TrayApp::new() {
            Ok(tray) => {
                if let Err(e) = tray.tray_icon.set_visible(true) {
                    tracing::warn!("托盘图标显示失败：{e}");
                }
                tracing::info!("托盘已在 GUI 初始化后创建");
                Some(Arc::new(tray))
            }
            Err(e) => {
                tracing::warn!("托盘在 GUI 初始化后仍然创建失败：{e}（没有菜单栏图标，不影响使用）");
                None
            }
        });

        Ok(Box::new(MyApp::new(cc, fonts, log_buffer, tray_app, single_instance)))
    })
}

fn main() {
    // CI 冒烟用：只打印版本信息就退出，不碰 GUI / 单实例 / Keychain。
    // macOS 产物是在 .app 里跑的，出问题时能不能起得来先看这一条
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!(
            "SimpleLogin v{} ({}) · {}-{}",
            simple_login::build_info::VERSION,
            simple_login::build_info::build_label(),
            std::env::consts::ARCH,
            std::env::consts::OS
        );
        return;
    }

    // 系统主题自检（#31）：真机上一跑就知道主题识别到哪一步、判成什么
    if std::env::args().any(|a| a == "--theme-probe") {
        print!("{}", theme::theme_probe_report());
        return;
    }

    // debug 构建的更新系统自检：不出界面跑一遍「检查 → 下载 → 校验」并打印速度。
    // 放在单实例判断之前，否则开发机上已经开着程序时自检会直接退出什么也不做
    #[cfg(debug_assertions)]
    if std::env::args().any(|a| a == "--update-selftest" || a == "--update-selftest-install") {
        let install = std::env::args().any(|a| a == "--update-selftest-install");
        std::process::exit(updater::run_update_selftest(install));
    }

    // 调试版的 console 子系统会带出一个控制台窗口，Win11 上它还是半透明的，
    // 位置正好压在主窗口后面：主窗口一藏起来 / 被顶掉，露出来的就是它
    // —— 那个"只有边框和标题栏的大空窗"。自己独占的控制台直接藏掉
    winwatch::hide_own_console();
    // 「窗口被显示」事件钩子：事件驱动、零轮询开销，专门抓偶发闪出来的窗口
    winwatch::install_show_hook();

    // 单实例：已经有进程在跑，就通知它把窗口提到前面，本进程直接退出
    let single_instance = match single_instance::acquire() {
        single_instance::Acquire::First(instance) => instance,
        single_instance::Acquire::AlreadyRunning => return,
    };

    let mut fonts = egui::FontDefinitions::default();
    let log_buffer: logger::LogBuffer = Arc::new(Mutex::new(logger::LogStore::new()));

    // 模式要在日志初始化之前定下来：日志级别跟着它走
    let boot_config = simple_login::smp::load_config();
    let license_state = simple_login::license::load();
    // 被拉黑的证书不算授权：本地缓存里命中就不解锁调试模式（离线也拦得住）。
    // 这里日志还没初始化，只能 eprintln 提示一句
    let banned_license = license_state
        .chain()
        .and_then(simple_login::banlist::cached_hit);
    if let Some((subject, reason, _)) = &banned_license {
        eprintln!("授权证书已被拉黑（{subject}：{reason}），本次按未授权运行");
    }
    simple_login::mode::init(
        boot_config.debug_mode,
        license_state.debug_unlocked() && banned_license.is_none(),
    );
    // 调试模式的开关只给 L3-Owner：L2/L1 即使有调试授权也改不了
    simple_login::mode::set_owner(
        banned_license.is_none()
            && matches!(
                &license_state,
                simple_login::license::LicenseState::Valid(c)
                    if c.level() == simple_login::license::Level::L3Owner
            ),
    );

    let _guard = logger::init_logging(log_buffer.clone());
    // 上次要是更新到一半被杀掉，程序目录里会留着 .shipup.tmp，开机顺手清掉
    updater::cleanup_partial_downloads();
    fonts.font_data.insert(
        "Noto Sans SC".to_string(),
        Arc::new(egui::FontData::from_static(include_bytes!(".././assets/NotoSansSC-Regular.ttf"))),
    );
    fonts.families
        .get_mut(&egui::FontFamily::Proportional).unwrap()
        .insert(0, "Noto Sans SC".to_string());
    // 等宽字体家族里没有中文字形，日志页用 monospace 会把中文画成空白。
    // 把中文字体追加到末尾兜底：ASCII 仍走等宽字体，中文回落到 Noto Sans SC。
    fonts.families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .push("Noto Sans SC".to_string());

    // Linux 上托盘依赖 libayatana-appindicator / GTK，缺了就不该整个程序起不来：
    // 没托盘顶多少个图标，直接 panic 等于软件打不开
    let cfg_at_start = simple_login::smp::load_config();

    // macOS 上 NSStatusItem 必须在 NSApplication 起来之后建，而 NSApplication 是
    // eframe 在 run_native 里建的。这个时间点建它会直接 panic，所以跳过，
    // 交给 make_app 里「GUI 已经起来」那次机会
    #[cfg(target_os = "macos")]
    let tray_app: Option<Arc<tray::TrayApp>> = {
        tracing::info!("macOS：托盘推迟到 GUI 初始化之后创建");
        None
    };

    #[cfg(not(target_os = "macos"))]
    let tray_app = match tray::TrayApp::new() {
        Ok(tray) => {
            // 托盘图标常驻：建起来就显示，跟「最小化到托盘」开关无关
            if let Err(e) = tray.tray_icon.set_visible(true) {
                tracing::warn!("初始化托盘图标可见性失败: {e}");
            }
            Some(Arc::new(tray))
        }
        Err(e) => {
            // 托盘只是锦上添花，缺了不该让整个程序起不来：
            // Linux 多半是缺 libayatana-appindicator3，macOS 是没在 .app 里跑 / 菜单栏被占满
            tracing::error!("系统托盘创建失败：{e}");
            eprintln!("系统托盘创建失败：{e}，本次不带托盘继续运行");
            None
        }
    };

    // 虚拟机 / 没有 OpenGL 的环境里，glow 会在 wglCreateContext 阶段硬崩
    // （0xC0000096，catch_unwind 抓不到）：设 SIMPLELOGIN_RENDERER=wgpu 绕开，
    // 改走 D3D12，驱动不支持时会自动退回 WARP 软件渲染。
    let forced_wgpu = std::env::var("SIMPLELOGIN_RENDERER")
        .map(|v| v.eq_ignore_ascii_case("wgpu"))
        .unwrap_or(false);

    // 开机自启且勾了"最小化到托盘"：窗口先停到屏幕外，别让首帧闪出来。
    // 没有托盘的时候不能这么干，否则窗口再也没法找回来
    let park_offscreen = tray_app.is_some()
        && cfg_at_start.minimize_to_tray
        && autostart::launched_by_autostart()
        && cfg_at_start.minimize_on_autostart;

    let result = if forced_wgpu {
        tracing::info!("按 SIMPLELOGIN_RENDERER 强制使用 wgpu 渲染器");
        eframe::run_native(
            "SimpleLogin",
            native_options(eframe::Renderer::Wgpu, park_offscreen),
            make_app(fonts, log_buffer, tray_app, single_instance),
        )
    } else {
        let fonts = fonts.clone();
        let log_buffer = log_buffer.clone();
        let tray_app = tray_app.clone();
        let single_instance = single_instance.clone();
        fastframe_graphics::Graphics::new("SimpleLogin")
            .run_native(
                move || native_options(eframe::Renderer::Glow, park_offscreen),
                move || {
                    make_app(
                        fonts.clone(),
                        log_buffer.clone(),
                        tray_app.clone(),
                        single_instance.clone(),
                    )
                },
            )
    };

    if let Err(e) = result {
        panic!("无法启动 GUI: {e}");
    }
    // 从托盘点「退出」也会走到这：把没下完的更新包收拾干净再走
    updater::cleanup_partial_downloads();
}