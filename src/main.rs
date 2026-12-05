#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod theme;
mod pages;
mod widgets;
mod logger;
mod updater;
mod tray;
mod autostart;
mod auto_login_manager;
mod update_manager;
mod single_instance;

use std::sync::{Arc, Mutex};
use std::collections::VecDeque;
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
fn native_options(renderer: eframe::Renderer) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(Arc::new(load_icon()))
            .with_inner_size([545.0, 355.0])
            .with_maximize_button(false)
            .with_visible(false),
        renderer,
        ..Default::default()
    }
}

/// 把应用创建闭包打成一个工厂，便于两种启动路径共用
fn make_app(
    fonts: egui::FontDefinitions,
    log_buffer: Arc<Mutex<VecDeque<String>>>,
    tray_app: Arc<tray::TrayApp>,
    single_instance: single_instance::Instance,
) -> eframe::AppCreator<'static> {
    Box::new(move |cc| {
        Ok(Box::new(MyApp::new(cc, fonts, log_buffer, tray_app, single_instance)))
    })
}

fn main() {
    // 单实例：已经有进程在跑，就通知它把窗口提到前面，本进程直接退出
    let single_instance = match single_instance::acquire() {
        single_instance::Acquire::First(instance) => instance,
        single_instance::Acquire::AlreadyRunning => return,
    };

    let mut fonts = egui::FontDefinitions::default();
    let log_buffer = Arc::new(Mutex::new(VecDeque::new()));
    let _guard = logger::init_logging(log_buffer.clone());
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

    let tray_app = Arc::new(
        tray::TrayApp::new().expect("无法创建系统托盘")
    );

    // 虚拟机 / 没有 OpenGL 的环境里，glow 会在 wglCreateContext 阶段硬崩
    // （0xC0000096，catch_unwind 抓不到）：设 SIMPLELOGIN_RENDERER=wgpu 绕开，
    // 改走 D3D12，驱动不支持时会自动退回 WARP 软件渲染。
    let forced_wgpu = std::env::var("SIMPLELOGIN_RENDERER")
        .map(|v| v.eq_ignore_ascii_case("wgpu"))
        .unwrap_or(false);

    let result = if forced_wgpu {
        tracing::info!("按 SIMPLELOGIN_RENDERER 强制使用 wgpu 渲染器");
        eframe::run_native(
            "SimpleLogin",
            native_options(eframe::Renderer::Wgpu),
            make_app(fonts, log_buffer, tray_app, single_instance),
        )
    } else {
        let fonts = fonts.clone();
        let log_buffer = log_buffer.clone();
        let tray_app = Arc::clone(&tray_app);
        let single_instance = single_instance.clone();
        fastframe_graphics::Graphics::new("SimpleLogin")
            .run_native(
                || native_options(eframe::Renderer::Glow),
                move || {
                    make_app(
                        fonts.clone(),
                        log_buffer.clone(),
                        Arc::clone(&tray_app),
                        single_instance.clone(),
                    )
                },
            )
    };

    result.expect("无法启动 GUI");
}