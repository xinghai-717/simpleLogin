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
//! - 窗口跟卡片一样大，不留投影（用户不要）；
//! - 圆角靠 SetWindowRgn 给窗口设圆角外形，不依赖透明通道，也不依赖系统版本；
//! - 窗口从建出来到画完第一帧之间是空的（有时还露一下边框 / 标题栏），
//!   所以每次打开都先把窗口摆到屏幕外，画完下一帧再挪到鼠标旁边；
//! - 焦点丢失不一定触发（点桌面时系统未必把焦点给你），所以另用 Win32 轮询鼠标键兜底。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use crate::theme::gh;

/// 卡片宽度（points）
const CARD_W: f32 = 226.0;
/// 每次打开时先把窗口摆到屏幕外，等它画完再挪到鼠标旁边。
/// 这样「窗口已创建但还没画过」的那一瞬间永远不会被看到
/// （右键时偶然一闪的大空窗就是它）。
const OFFSCREEN: f32 = -16000.0;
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
    /// 内容画出来过没有：没画之前窗口在屏幕外，画完才把它挪到位
    painted: bool,
    /// 卡片该出现在哪（points）。窗口建在屏幕外，画完第一帧照这个值挪过来
    pos: egui::Pos2,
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
    /// 这次打开之后跑了几帧（用来只在前几帧打窗口快照）
    frames_open: u8,
}

impl Default for TrayMenu {
    fn default() -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared {
                model: TrayMenuModel::default(),
                open: false,
                focused_once: false,
                painted: false,
                pos: egui::Pos2::ZERO,
                action: None,
            })),
            open: false,
            anchor: egui::Pos2::ZERO,
            ticker: None,
            button_down: false,
            frames_open: 0,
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
        self.frames_open = 0;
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

        // 刚打开的头几帧把本进程所有顶层窗口摊一遍：万一还有东西闪出来，
        // 日志里能直接看到是哪个窗口（类名 / 标题 / 可见性 / 位置尺寸）
        #[cfg(windows)]
        if self.frames_open <= 4 {
            self.frames_open = self.frames_open.saturating_add(1);
            for line in win32::window_snapshot() {
                tracing::info!("托盘菜单第 {} 帧 窗口快照: {line}", self.frames_open);
            }
        }

        let card_h = rows_height(model);
        let win_size = egui::vec2(CARD_W, card_h);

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
            // 没画过就先摆屏幕外，画完下一帧再挪到位（挪的时候窗口里已经有内容了）
            .with_position(if painted {
                egui::pos2(card.x, card.y)
            } else {
                egui::pos2(OFFSCREEN, OFFSCREEN)
            });

        if let Ok(mut shared) = self.shared.lock() {
            shared.pos = card;
        }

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

    // 第一帧：内容已经在屏幕外画完了。把窗口外形按圆角裁一下，
    // 再叫父窗口重跑一帧——那一帧会把窗口从屏幕外挪到鼠标旁边
    if !s.painted {
        s.painted = true;
        #[cfg(windows)]
        win32::round_region((CORNER as f32 * ui.ctx().pixels_per_point()).round() as i32);
        // 窗口是在屏幕外建出来的，内容画好了才挪到鼠标旁边：
        // 挪过去的那一帧窗口里已经有完整内容，所以看不到空白一闪
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::OuterPosition(s.pos));
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }

    // 圆角由窗口外形（SetWindowRgn）负责裁，所以底可以涂满：
    // 涂满就不会在边上留半像素的缝，也不会出现圆角处发白/发黑
    painter.rect_filled(card, egui::CornerRadius::ZERO, palette.canvas);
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

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn SetWindowRgn(hwnd: *mut c_void, rgn: *mut c_void, redraw: i32) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
    }

    const SW_HIDE: i32 = 0;

    /// 直接从系统层面把主窗口按下去（绕开 egui 那套 Visible 命令和它的状态）。
    ///
    /// 托盘菜单弹出时主窗口偶尔会被 Windows 顶出来一下，egui 侧看不到这个变化
    /// （`viewport().visible()` 一直是 false），所以直接问系统、直接在系统层面收起来。
    /// 返回 true 表示这一帧确实被迫收起了一次。
    pub fn hide_main_window() -> bool {
        let title: Vec<u16> = format!("{}\0", simple_login::build_info::window_title())
            .encode_utf16()
            .collect();
        // SAFETY: 标题是本进程自己的窗口标题，NUL 结尾，只读
        let hwnd = unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return false;
        }
        // SAFETY: hwnd 是刚查到的本进程窗口句柄
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return false;
        }
        // SAFETY: SW_HIDE 是最普通的隐藏命令
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        true
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            cb: Option<unsafe extern "system" fn(*mut c_void, isize) -> i32>,
            lparam: isize,
        ) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
        fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
    }

    static SNAPSHOT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// 本进程所有顶层窗口一句话描述，排查「弹出来一个不知道是什么的窗」用
    pub fn window_snapshot() -> Vec<String> {
        if let Ok(mut buf) = SNAPSHOT.lock() {
            buf.clear();
        }
        // SAFETY: 回调只往 static 里塞字符串，lparam 没用
        unsafe {
            let _ = EnumWindows(Some(snapshot_one), 0);
        }
        SNAPSHOT
            .lock()
            .map(|buf| buf.clone())
            .unwrap_or_default()
    }

    unsafe extern "system" fn snapshot_one(hwnd: *mut c_void, _lparam: isize) -> i32 {
        let mut pid: u32 = 0;
        // SAFETY: hwnd 由系统给，pid 是本栈变量
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        // SAFETY: 只取本进程号
        if pid != unsafe { GetCurrentProcessId() } {
            return 1;
        }

        let mut title = [0u16; 256];
        // SAFETY: 缓冲区 256 个 u16，长度对得上
        let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
        let title = String::from_utf16_lossy(&title[..n.clamp(0, title.len() as i32) as usize]);

        let mut class = [0u16; 256];
        // SAFETY: 同上
        let m = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        let class = String::from_utf16_lossy(&class[..m.clamp(0, class.len() as i32) as usize]);

        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: rect 是本栈上的 4 个 i32
        let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
        // SAFETY: hwnd 有效
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;

        let line = format!(
            "class={class:?} title={title:?} visible={visible} {}x{}@({},{})",
            rect.right - rect.left,
            rect.bottom - rect.top,
            rect.left,
            rect.top
        );
        if let Ok(mut buf) = SNAPSHOT.lock() {
            buf.push(line);
        }
        1
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateRoundRectRgn(
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            ellipse_w: i32,
            ellipse_h: i32,
        ) -> *mut c_void;
        fn DeleteObject(obj: *mut c_void) -> i32;
    }

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;

    /// 左键 / 右键 / 中键有没有按着
    pub fn button_down() -> bool {
        let pressed = |vk: i32| unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 };
        pressed(VK_LBUTTON) || pressed(VK_RBUTTON) || pressed(VK_MBUTTON)
    }

    /// 直接给窗口设一个圆角外形（SetWindowRgn）。
    ///
    /// 比透明通道靠谱：不依赖 GL 交换链有没有 alpha，也不依赖系统版本。
    /// 圆角外面的像素会被窗口区域整个裁掉，桌面透出来；系统的窗口投影
    /// 也跟着这个外形走，所以不会再有一圈方形阴影。
    pub fn round_region(radius_px: i32) {
        let title: Vec<u16> = "SimpleLogin 菜单\0".encode_utf16().collect();
        // SAFETY: 标题是本进程自己设的 NUL 结尾宽字符串，只查自己的窗口
        let hwnd = unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return;
        }

        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: rect 指向本栈上的 4 个 i32，符合 GetClientRect 的约定
        if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
            return;
        }
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        if w <= 0 || h <= 0 {
            return;
        }
        // CreateRoundRectRgn 的椭圆宽高是 2 倍半径，右下角要 +1 才是闭区间
        let d = (radius_px * 2).max(1);
        // SAFETY: 参数都是本栈整数，返回的是系统新区域句柄
        let rgn = unsafe { CreateRoundRectRgn(0, 0, w + 1, h + 1, d, d) };
        if rgn.is_null() {
            return;
        }
        // SAFETY: SetWindowRgn 成功后区域归系统所有，只有失败才由我们释放
        if unsafe { SetWindowRgn(hwnd, rgn, 0) } == 0 {
            unsafe {
                let _ = DeleteObject(rgn);
            }
        }
    }

    /// 光标屏幕坐标（物理像素）
    pub fn cursor_pos() -> Option<(f32, f32)> {
        let mut point = Point { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut point) };
        (ok != 0).then_some((point.x as f32, point.y as f32))
    }
}

/// 给 app 用的薄封装：系统层面把主窗口收起来
#[cfg(windows)]
pub use win32::hide_main_window as win32_hide_main_window;
