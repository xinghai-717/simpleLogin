//! 自绘的托盘右键菜单（#36）
//!
//! 原来托盘菜单是 Windows 原生弹窗（muda），只有三项，配色也完全不跟主题走。
//! 现在托盘图标还用 tray-icon，菜单改成用 egui 画一个无边框浮层：
//! 跟随主题色板、圆角、悬停高亮，右键在托盘位置弹出。
//!
//! ## 为什么是 deferred viewport 而不是 immediate
//!
//! 一开始用的是 `show_viewport_immediate`，窗口没藏起来时好好的，但「最小化到托盘」
//! 之后右键就必崩：
//!
//! ```text
//! panicked at egui/src/context.rs: user callback was never called
//! ```
//!
//! 主窗口隐藏后，eframe 走的是 `new_events → check_redraw_requests → run_ui_and_paint`，
//! 这条路径**没有** `event_loop_context`（只有 window_event 那类分发才有），
//! 而 `render_immediate_viewport` 建窗口时正是靠 `with_current_event_loop` 拿 event loop 的；
//! 拿不到就直接 return，egui 那边看到回调没跑就 panic。
//!
//! `show_viewport_deferred` 不一样：它只往 `ctx.viewports` 注册，建窗口是 eframe 在
//! `handle_viewport_output` 里做的，那个函数手上有 `&ActiveEventLoop`，不依赖线程局部。
//! 而且子 viewport 一旦注册着且可见，`is_viewport_or_descendant_visible(ROOT)` 就是真，
//! 主窗口藏着 eframe 也会跑真正的 pass（`is_visible == false` 时不画主窗口，只跑逻辑），
//! 于是建窗、命令、回收全都正常。公告弹窗用的是同一套路子。
//!
//! ## 其他踩过的坑
//!
//! - 窗口先以「隐藏」建出来，画完第一帧才 `Visible(true)`，否则会先闪一个没内容的空窗；
//! - 窗口跟卡片一样大，不留投影（用户不要），圆角靠透明合成裁出来；
//! - 透明窗口在建出来、内容还没画的那一瞬间会露一下没合成好的底，
//!   所以第一帧先按 2x2 建窗，画完再撑到实际大小；
//! - 让 DWM 把窗口本身按圆角裁（Win11），系统投影就会跟着圆角走；
//! - 焦点丢失不一定触发（点桌面时系统未必把焦点给你），所以另用 Win32 轮询鼠标键兜底。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use crate::theme::gh;

/// 卡片宽度（points）
const CARD_W: f32 = 226.0;
/// 首帧先建一个这个尺寸的窗口：内容还没画出来之前，透明窗口在 Windows 上
/// 会先露一下没合成好的底（有时还带着系统投影），露一个 2x2 的点比露一整块强
const COLD_SIZE: f32 = 2.0;
/// 顶栏行高
const HEADER: f32 = 30.0;
/// 一级项行高
const ROW: f32 = 30.0;
/// 分隔线占用高度
const SEP: f32 = 9.0;
/// 卡片四周留白
const PAD: f32 = 6.0;
/// 圆角
const CORNER: u8 = 13;
/// 行内左右留白
const ROW_PAD: f32 = 12.0;
/// 正文字号
const FONT: f32 = 13.0;
/// 小字号
const FONT_SMALL: f32 = 11.5;

/// 菜单里点出来的动作，真正干活的部分在主循环里
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMenuAction {
    /// 打开主界面
    ShowWindow,
    /// 切「状态守护」（自动登录）
    ToggleAutoLogin,
    /// 打开主界面并跳到设置页
    OpenSettings,
    /// 退出
    Quit,
}

/// 画菜单要读的状态，主循环每帧现读一次配置拼出来
#[derive(Clone, Copy, Debug, Default)]
pub struct TrayMenuModel {
    pub auto_login: bool,
}

fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("simplelogin.tray_menu")
}

/// 父窗口和菜单窗口之间共享的那点状态（子 viewport 的回调要求 Send + Sync + 'static，
/// 拿不到 `&mut MyApp`，所以状态放这儿，点出来的动作也放这儿，由主循环取走）
struct Shared {
    model: TrayMenuModel,
    /// 还要不要显示：子窗口判定「点外边了 / 按了 Esc」就置 false，主循环下一帧收尾
    open: bool,
    /// 拿到过一次焦点之后，失焦就当点了外面
    focused_once: bool,
    /// 内容画出来过没有：没画之前窗口保持 COLD_SIZE，画完再撑到实际大小
    painted: bool,
    /// 点中的动作，等主循环来取
    action: Option<TrayMenuAction>,
}

pub struct TrayMenu {
    shared: Arc<Mutex<Shared>>,
    /// 菜单当前是不是开着（父侧镜像，用来管 ticker）
    open: bool,
    /// 打开时的鼠标位置（points，屏幕坐标）
    anchor: egui::Pos2,
    /// 菜单开着时的唤醒线程开关。
    /// 主窗口藏进托盘后 eframe 不一定马上有帧，光靠 logic 里的 request_repaint_after 不保险
    ticker: Option<Arc<AtomicBool>>,
    /// 上一帧鼠标键是不是按下的，用来抓「刚按下」这一下（只有 Windows 用得上）
    #[cfg_attr(not(windows), allow(dead_code))]
    button_down: bool,
}

impl Default for TrayMenu {
    fn default() -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared {
                model: TrayMenuModel::default(),
                open: false,
                focused_once: false,
                painted: false,
                action: None,
            })),
            open: false,
            anchor: egui::Pos2::ZERO,
            ticker: None,
            button_down: false,
        }
    }
}

impl TrayMenu {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 在鼠标位置弹出菜单
    pub fn open_at(&mut self, anchor: egui::Pos2) {
        self.open = true;
        self.anchor = anchor;
        self.button_down = false;
        if let Ok(mut shared) = self.shared.lock() {
            shared.open = true;
            shared.focused_once = false;
            shared.painted = false;
            shared.action = None;
        }
    }

    /// 收尾：让菜单窗口马上消失，并且这一帧起不再注册 viewport（那边会被 eframe 回收）
    pub fn close(&mut self, ctx: &egui::Context) {
        self.open = false;
        if let Ok(mut shared) = self.shared.lock() {
            shared.open = false;
        }
        if let Some(flag) = self.ticker.take() {
            flag.store(false, Ordering::Relaxed);
        }
        // 先藏起来再走回收流程，否则窗口会多活一帧、留一层残影
        ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Visible(false));
        ctx.request_repaint();
    }

    /// 开一个每 16ms 叫醒主循环的线程（菜单关掉就退出）
    fn start_ticker(&mut self, ctx: &egui::Context) {
        if self.ticker.is_some() {
            return;
        }
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let ctx = ctx.clone();
        if std::thread::Builder::new()
            .name("tray-menu-tick".into())
            .spawn(move || {
                while flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(16));
                    if !flag.load(Ordering::Relaxed) {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .is_ok()
        {
            self.ticker = Some(alive);
        }
    }

    /// 每帧调一次（在主循环 logic 里），菜单开着就注册/刷新那个窗口；返回这一帧该执行的动作
    pub fn show(&mut self, ctx: &egui::Context, model: &TrayMenuModel) -> Option<TrayMenuAction> {
        if !self.open {
            return None;
        }

        // 先把子窗口那边攒下的状态取过来
        let (open, action, painted) = match self.shared.lock() {
            Ok(mut shared) => {
                shared.model = *model;
                (shared.open, shared.action.take(), shared.painted)
            }
            Err(_) => (false, None, false),
        };

        if let Some(action) = action {
            self.close(ctx);
            return Some(action);
        }
        if !open {
            // 子窗口判定该关了（点外面 / Esc / 焦点丢了）
            self.close(ctx);
            return None;
        }

        self.start_ticker(ctx);

        let card_h = rows_height(model);
        // 冷启动那一帧先要个 2x2 的小窗，等它画完再撑开
        let win_size = if painted {
            egui::vec2(CARD_W, card_h)
        } else {
            egui::vec2(COLD_SIZE, COLD_SIZE)
        };

        // 卡片底边贴着鼠标（托盘在屏幕底部），顶到屏幕上沿就翻到鼠标下方
        let mut card = egui::pos2(self.anchor.x - ROW_PAD, self.anchor.y - card_h);
        if let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) {
            if card.y < 0.0 {
                card.y = self.anchor.y;
            }
            if card.x + CARD_W > monitor.x {
                card.x = (monitor.x - CARD_W).max(0.0);
            }
        }
        card.x = card.x.max(0.0);
        card.y = card.y.max(0.0);

        // 点菜单外面要能关掉：焦点丢失在「点桌面 / 点不抢焦点的窗口」时不一定发生，
        // 所以这里直接问 Win32 鼠标键，刚按下且光标不在窗口矩形内就关
        #[cfg(windows)]
        {
            let down = win32::button_down();
            if down && !self.button_down {
                let inside = win32::cursor_pos().is_some_and(|(cx, cy)| {
                    let ppp = ctx.pixels_per_point();
                    let window =
                        egui::Rect::from_min_size(card, egui::vec2(CARD_W, card_h)).expand(2.0);
                    window.contains(egui::pos2(cx / ppp, cy / ppp))
                });
                if !inside {
                    self.button_down = down;
                    self.close(ctx);
                    return None;
                }
            }
            self.button_down = down;
        }

        let builder = egui::ViewportBuilder::default()
            .with_title("SimpleLogin 菜单")
            .with_decorations(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_always_on_top()
            // 托盘菜单不该在任务栏留条目
            .with_taskbar(false)
            .with_active(true)
            // 必须一建出来就 visible：deferred 子窗口自己那个 pass 只在「可见」时才跑，
            // 建的时候藏着就永远等不到第一次绘制（窗口是透明的，没画之前也看不出东西）
            .with_visible(true)
            .with_inner_size([win_size.x, win_size.y])
            .with_position(egui::pos2(card.x, card.y));

        let shared = self.shared.clone();
        ctx.show_viewport_deferred(viewport_id(), builder, move |ui, class| {
            draw(ui, class, &shared);
        });
        // 子窗口刚建出来那一下不一定有 RedrawRequested，主动排一次
        ctx.request_repaint_of(viewport_id());

        None
    }
}

/// 画菜单本体（跑在菜单自己那个窗口的 pass 里）
fn draw(ui: &mut egui::Ui, class: egui::ViewportClass, shared: &Arc<Mutex<Shared>>) {
    // 后端不支持多视口时会退化成嵌进主窗口的 Window，那样位置和关闭都不可控，直接关掉
    if !matches!(class, egui::ViewportClass::Deferred) {
        if let Ok(mut s) = shared.lock() {
            s.open = false;
        }
        return;
    }

    let Ok(mut s) = shared.lock() else {
        return;
    };
    if !s.open {
        return;
    }

    match ui.input(|i| i.viewport().focused) {
        Some(true) => s.focused_once = true,
        // 拿到过焦点又丢了，就当用户点了菜单外面
        Some(false) if s.focused_once => {
            s.open = false;
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        _ => {}
    }
    if ui.input(|i| i.viewport().close_requested())
        || ui.input(|i| i.key_pressed(egui::Key::Escape))
    {
        s.open = false;
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        return;
    }

    let model = s.model;
    let palette = gh::colors(ui.ctx());
    // 往外扩 1px：窗口内尺寸取整后可能比画出来的卡片多半个像素，
    // 留一条缝就会露出清屏色（透明就没事，没 alpha 时就是一条黑线）
    let card = ui.max_rect().expand(1.0);
    let painter = ui.painter().clone();

    // 第一帧：内容已经进来了，把窗口从 2x2 撑开，并且关掉系统那圈方形投影
    if !s.painted {
        s.painted = true;
        #[cfg(windows)]
        win32::round_window_corners();
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(
            egui::vec2(CARD_W, rows_height(&model)),
        ));
        // 撑开之后要再画一遍，不然留着一帧被拉伸过的 2x2 内容
        ui.ctx().request_repaint();
    }

    // 卡片底 + 1px 描边
    painter.rect_filled(card, egui::CornerRadius::same(CORNER), palette.canvas);
    painter.rect_stroke(
        card,
        egui::CornerRadius::same(CORNER),
        egui::Stroke::new(1.0, palette.hairline_strong),
        egui::StrokeKind::Inside,
    );

    let rows = build_rows(&model);
    let inner = card.shrink(PAD);
    let mut y = inner.top();
    let mut action: Option<TrayMenuAction> = None;

    for (kind, h) in &rows {
        let row_rect =
            egui::Rect::from_min_size(egui::pos2(inner.left(), y), egui::vec2(inner.width(), *h));
        y += *h;

        match kind {
            RowKind::Header => {
                painter.text(
                    egui::pos2(row_rect.left() + ROW_PAD, row_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "SimpleLogin",
                    egui::FontId::proportional(FONT),
                    palette.ink,
                );
                painter.text(
                    egui::pos2(row_rect.right() - ROW_PAD, row_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    format!("v{}", simple_login::build_info::VERSION),
                    egui::FontId::proportional(FONT_SMALL),
                    palette.ink_muted,
                );
            }
            RowKind::Sep => {
                let mid = row_rect.center().y;
                painter.line_segment(
                    [
                        egui::pos2(row_rect.left() + ROW_PAD, mid),
                        egui::pos2(row_rect.right() - ROW_PAD, mid),
                    ],
                    egui::Stroke::new(1.0, palette.hairline),
                );
            }
            RowKind::Item(item) => {
                let id = ui.id().with(("tray-item", item.label.as_str()));
                let resp = ui.interact(row_rect, id, egui::Sense::click());
                if resp.hovered() {
                    painter.rect_filled(row_rect, egui::CornerRadius::same(8), palette.surface_soft);
                    // 悬停高亮要跟手，别等父窗口的心跳
                    ui.ctx().request_repaint();
                }

                let text_color = if item.danger {
                    palette.danger
                } else {
                    palette.ink
                };
                painter.text(
                    egui::pos2(row_rect.left() + ROW_PAD, row_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    item.label.as_str(),
                    egui::FontId::proportional(FONT),
                    text_color,
                );

                // 右边：状态点 / 进入箭头
                if let Some(on) = item.dot {
                    let color = if on {
                        palette.success
                    } else {
                        palette.hairline_strong
                    };
                    painter.circle_filled(
                        egui::pos2(row_rect.right() - ROW_PAD - 3.0, row_rect.center().y),
                        3.5,
                        color,
                    );
                }
                if item.arrow {
                    paint_chevron(
                        &painter,
                        egui::pos2(row_rect.right() - ROW_PAD - 3.0, row_rect.center().y),
                        palette.ink_muted,
                    );
                }

                if resp.clicked() {
                    action = Some(item.action);
                }
            }
        }
    }

    if let Some(action) = action {
        s.action = Some(action);
        s.open = false;
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// 一行要画的东西
enum RowKind {
    /// 顶栏：软件名 + 版本
    Header,
    /// 分隔线
    Sep,
    /// 普通项
    Item(MenuItemRow),
}

struct MenuItemRow {
    label: String,
    action: TrayMenuAction,
    /// `Some(开)` 就在右边画个状态点
    dot: Option<bool>,
    /// 右边画「›」，表示点进去是另一个界面
    arrow: bool,
    /// 「退出」用警示色
    danger: bool,
}

fn item(
    label: impl Into<String>,
    action: TrayMenuAction,
    dot: Option<bool>,
    arrow: bool,
    danger: bool,
) -> (RowKind, f32) {
    (
        RowKind::Item(MenuItemRow {
            label: label.into(),
            action,
            dot,
            arrow,
            danger,
        }),
        ROW,
    )
}

fn build_rows(model: &TrayMenuModel) -> Vec<(RowKind, f32)> {
    vec![
        (RowKind::Header, HEADER),
        (RowKind::Sep, SEP),
        item("打开主界面", TrayMenuAction::ShowWindow, None, false, false),
        // issue 里要的是「状态守护：[状态]」，所以这里不画开关，直接把状态写进文字，
        // 右边再点一个小圆点提示开/关；点这一行仍然可以就地切换
        item(
            format!(
                "状态守护：{}",
                if model.auto_login { "开启" } else { "关闭" }
            ),
            TrayMenuAction::ToggleAutoLogin,
            Some(model.auto_login),
            false,
            false,
        ),
        item("选项", TrayMenuAction::OpenSettings, None, true, false),
        (RowKind::Sep, SEP),
        item("退出", TrayMenuAction::Quit, None, false, true),
    ]
}

/// 卡片高度（行高之和 + 上下留白）
fn rows_height(model: &TrayMenuModel) -> f32 {
    build_rows(model).iter().map(|(_, h)| *h).sum::<f32>() + PAD * 2.0
}

/// 右边那个「›」
fn paint_chevron(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32) {
    let s = 3.5;
    let points = vec![
        egui::pos2(center.x - s * 0.7, center.y - s),
        egui::pos2(center.x + s * 0.7, center.y),
        egui::pos2(center.x - s * 0.7, center.y + s),
    ];
    painter.add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}

/// 点菜单外面关不掉时的兜底：直接问系统鼠标键有没有按下、光标在哪
#[cfg(windows)]
mod win32 {
    use core::ffi::c_void;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attr: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;

    /// 左键 / 右键 / 中键有没有按着
    pub fn button_down() -> bool {
        let pressed = |vk: i32| unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 };
        pressed(VK_LBUTTON) || pressed(VK_RBUTTON) || pressed(VK_MBUTTON)
    }

    /// 让窗口本身按圆角裁（Win11 起支持）。
    ///
    /// 之前用 DWMWA_NCRENDERING_POLICY 直接把非客户区渲染关掉，虽然也没影子了，
    /// 但窗口边上会留一条黑边。改成只声明「圆角」：系统那圈投影会跟着圆角走，
    /// 边也不会有残影。Win10 会忽略这个属性，退回方形（不会报错）。
    pub fn round_window_corners() {
        const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
        const DWMWCP_ROUND: i32 = 2;

        let title: Vec<u16> = "SimpleLogin 菜单\0".encode_utf16().collect();
        // SAFETY: 标题是本进程自己设的 NUL 结尾宽字符串，只查自己的窗口
        let hwnd = unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return;
        }
        let value = DWMWCP_ROUND;
        // SAFETY: 传的是 4 字节的 i32 指针，长度也对得上
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                core::ptr::addr_of!(value).cast(),
                4,
            );
        }
    }

    /// 光标屏幕坐标（物理像素）
    pub fn cursor_pos() -> Option<(f32, f32)> {
        let mut point = Point { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut point) };
        (ok != 0).then_some((point.x as f32, point.y as f32))
    }
}
