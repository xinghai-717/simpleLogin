use eframe::egui;
use image::GenericImageView;
use tray_icon::{
    menu::{Menu, MenuItem, MenuEvent},
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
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

/// 托盘源图：Linux 的 appindicator 吃 png 更稳，ico 里的多尺寸帧在部分实现上画不出来；
/// macOS 的 NSStatusItem 也只认 RGBA，直接给 png 最省事
#[cfg(any(target_os = "linux", target_os = "macos"))]
const ICON_BYTES: &[u8] = include_bytes!("../assets/app.png");
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const ICON_BYTES: &[u8] = include_bytes!("../assets/app.ico");

/// 托盘图标是面板上的小图，太大反而会被裁掉或者干脆不显示。
/// macOS 菜单栏高度只有 22pt 左右，给 32px 会被系统再缩一次，糊
#[cfg(target_os = "macos")]
const TRAY_ICON_SIZE: u32 = 22;
#[cfg(not(target_os = "macos"))]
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

/// 托盘传来的指令。托盘图标 / 菜单都是 Rc+RefCell 的非 Send 对象，
/// 只能在主线程碰，所以后台线程只负责把事件搬过来 + 叫醒主循环，真正的动作还在 app 里做。
#[derive(Clone, Copy, Debug)]
pub enum TrayCmd {
    /// 菜单「显示主界面」
    Show,
    /// 菜单「退出」
    Quit,
    /// 左键点了托盘图标
    IconClick,
}

/// 托盘事件泵。
/// 窗口藏起来之后 eframe 只调 `logic` 不画帧，`LogicOutput` 里又不带重绘请求，
/// 所以「每 200ms 醒一次」在隐藏状态等于没有：muda 塞进通道的事件一直躺着，
/// 要等用户戳一下窗口（winit 事件把循环叫醒）才被取走，表现就是「点退出不退出」。
/// 这里用后台线程阻塞等通道，事件一到就丢进 mpsc 并 request_repaint，把主循环叫醒。
pub fn spawn_event_pump(
    ctx: egui::Context,
    quit_id: tray_icon::menu::MenuId,
    show_id: tray_icon::menu::MenuId,
    tx: std::sync::mpsc::Sender<TrayCmd>,
) {
    let menu_ctx = ctx.clone();
    let menu_tx = tx.clone();
    let _ = std::thread::Builder::new()
        .name("tray-menu".into())
        .spawn(move || {
            while let Ok(event) = MenuEvent::receiver().recv() {
                let cmd = if event.id == quit_id {
                    TrayCmd::Quit
                } else if event.id == show_id {
                    TrayCmd::Show
                } else {
                    continue;
                };
                if menu_tx.send(cmd).is_err() {
                    return;
                }
                menu_ctx.request_repaint();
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
                    if tx.send(TrayCmd::IconClick).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
}
