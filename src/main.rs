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

    fastframe_graphics::Graphics::new("SimpleLogin")
        .run_native(
            || eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_icon(Arc::new(load_icon()))
                    .with_inner_size([545.0, 355.0])
                    .with_maximize_button(false)
                    .with_visible(false),
                renderer: eframe::Renderer::Glow,
                ..Default::default()
            },
            move || {
                let fonts = fonts.clone();
                let log_buffer = log_buffer.clone();
                let tray_app = Arc::clone(&tray_app);
                let single_instance = single_instance.clone();
                Box::new(move |cc| {
                    Ok(Box::new(MyApp::new(cc, fonts, log_buffer, tray_app, single_instance)))
                })
            }
        )
        .expect("无法启动 GUI");
}