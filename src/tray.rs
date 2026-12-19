use image::GenericImageView;
use tray_icon::{
    menu::{Menu, MenuItem},
    TrayIcon, TrayIconBuilder,
};

/// Linux 上 tray-icon 的菜单是 GTK 对象（libappindicator 后端），
/// 没有 gtk::init 就直接 `Menu::new()` 会 panic：GTK has not been initialized。
/// 已经初始化过会返回 Err，忽略即可。
#[cfg(target_os = "linux")]
fn ensure_gtk_ready() {
    let _ = gtk::init();
}

#[cfg(not(target_os = "linux"))]
fn ensure_gtk_ready() {}

pub struct TrayApp {
    pub tray_icon: TrayIcon,
    pub quit_item: MenuItem,
    pub auto_login_status_item: MenuItem,
    pub show_item: MenuItem,
}

impl TrayApp {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        ensure_gtk_ready();
        let icon_bytes = include_bytes!("../assets/app.ico");
        let img = image::load_from_memory(icon_bytes)?;
        let (width, height) = img.dimensions();
        let icon = tray_icon::Icon::from_rgba(img.to_rgba8().into_raw(), width, height)?;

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