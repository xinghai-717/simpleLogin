use eframe::egui;
use image::GenericImageView;
use tray_icon::{
    menu::{Menu, MenuItem, MenuEvent},
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

/// 让窗口重新露出来：取消最小化、显示、置前
fn show_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

/// 托盘点「退出」：正常走 eframe 的关闭，走不通就自己走
fn quit_now(ctx: &egui::Context, tray: &TrayApp) {
    crate::updater::cleanup_partial_downloads();
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    ctx.request_repaint();

    // Close 只是往视口里塞一个「请求关闭」，eframe 还得再跑一帧才算数；
    // 窗口藏起来之后那一帧不一定来（就是这次要修的毛病），所以自己兜个底。
    // 先把托盘图标摘掉再退，不然 Windows 上会留个点了没反应的残影
    std::thread::sleep(Duration::from_millis(800));
    let _ = tray.tray_icon.set_visible(false);
    std::process::exit(0);
}

/// 托盘事件泵。
/// 窗口藏起来之后 eframe 只调 `logic` 不画帧，`LogicOutput` 里又不带重绘请求，
/// 所以「每 200ms 醒一次」在隐藏状态等于没有：muda 塞进通道的事件一直躺着，
/// 要等用户戳一下窗口（winit 事件把循环叫醒）才被取走，表现就是「点退出不退出」。
/// 这里用后台线程阻塞等通道，事件一到就发视口命令 + request_repaint 叫醒主循环。
pub fn spawn_event_pump(
    ctx: egui::Context,
    tray: Arc<TrayApp>,
    shown_flag: Arc<AtomicBool>,
    quitting_flag: Arc<AtomicBool>,
) {
    let menu_ctx = ctx.clone();
    let menu_tray = Arc::clone(&tray);
    let menu_flag = Arc::clone(&shown_flag);
    let _ = std::thread::Builder::new()
        .name("tray-menu".into())
        .spawn(move || {
            while let Ok(event) = MenuEvent::receiver().recv() {
                if event.id == menu_tray.quit_item.id() {
                    // 先告诉主线程「这回是真退」，别让它再发 CancelClose 把窗口藏回去
                    quitting_flag.store(true, Ordering::Relaxed);
                    quit_now(&menu_ctx, &menu_tray);
                    return;
                }
                if event.id == menu_tray.show_item.id() {
                    menu_flag.store(true, Ordering::Relaxed);
                    show_window(&menu_ctx);
                }
            }
        });

    let _ = std::thread::Builder::new()
        .name("tray-icon".into())
        .spawn(move || {
            while let Ok(event) = TrayIconEvent::receiver().recv() {
                // 左键点击托盘图标唤出主窗口。左键同时也会弹菜单，
                // 「显示主界面」会再发一次显示请求，所以这里只能打开不能切换
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    shown_flag.store(true, Ordering::Relaxed);
                    show_window(&ctx);
                }
            }
        });
}
