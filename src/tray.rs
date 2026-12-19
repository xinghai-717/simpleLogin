use image::GenericImageView;
use tray_icon::{
    menu::{Menu, MenuItem},
    TrayIcon, TrayIconBuilder,
};

#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

/// Linux 上 tray-icon 的菜单是 GTK 对象（libappindicator 后端），
/// 没有 gtk::init 就直接 `Menu::new()` 会 panic：GTK has not been initialized。
/// 已经初始化过会返回 Err，忽略即可。
#[cfg(target_os = "linux")]
static GTK_READY: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "linux")]
fn ensure_gtk_ready() {
    // gtk_init 重复调用是安全的，第一次之后直接返回成功
    if gtk::init().is_ok() {
        GTK_READY.store(true, Ordering::Relaxed);
    }
}

#[cfg(not(target_os = "linux"))]
fn ensure_gtk_ready() {}

/// Linux 上点菜单发的是 GTK 信号，得靠 GTK 自己的事件循环泵出来。
/// eframe 跑的是 winit 的循环，不泵 GTK 的话菜单点了完全没反应。
#[cfg(target_os = "linux")]
pub fn pump_gtk_events() {
    if !GTK_READY.load(Ordering::Relaxed) {
        return;
    }
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn pump_gtk_events() {}

/// 托盘源图：Linux 的 appindicator 吃 png 更稳，ico 里的多尺寸帧在部分实现上画不出来
#[cfg(target_os = "linux")]
const ICON_BYTES: &[u8] = include_bytes!("../assets/app.png");
#[cfg(not(target_os = "linux"))]
const ICON_BYTES: &[u8] = include_bytes!("../assets/app.ico");

/// 托盘图标是面板上的小图，太大反而会被裁掉或者干脆不显示
const TRAY_ICON_SIZE: u32 = 32;

fn load_icon() -> Result<tray_icon::Icon, Box<dyn std::error::Error>> {
    let img = image::load_from_memory(ICON_BYTES)?;
    let (w, h) = img.dimensions();
    let img = if w > TRAY_ICON_SIZE || h > TRAY_ICON_SIZE {
        img.resize(
            TRAY_ICON_SIZE,
            TRAY_ICON_SIZE,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        img
    };
    let (width, height) = img.dimensions();
    Ok(tray_icon::Icon::from_rgba(
        img.to_rgba8().into_raw(),
        width,
        height,
    )?)
}

pub struct TrayApp {
    pub tray_icon: TrayIcon,
    pub quit_item: MenuItem,
    pub auto_login_status_item: MenuItem,
    pub show_item: MenuItem,
}

impl TrayApp {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        ensure_gtk_ready();
        let icon = load_icon()?;

        let menu = Menu::new();
        let show_item = MenuItem::new("显示主界面", true, None);
        let auto_login_status_item = MenuItem::new("守护状态:关闭", false, None);
        let quit_item = MenuItem::new("退出", true, None);
        menu.append(&show_item)?;
        menu.append(&auto_login_status_item)?;
        menu.append(&quit_item)?;

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("SimpleLogin")
            .with_icon(icon)
            .build()?;

        Ok(Self {
            tray_icon,
            quit_item,
            auto_login_status_item,
            show_item,
        })
    }
}
