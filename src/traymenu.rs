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
    /// 圆角外形设过没有（SetWindowRgn 只要设一次）
    corner_done: bool,
    /// 这一次打开之后窗口挪到鼠标旁边了没有
    moved: bool,
    /// 打开后已经记了几条几何日志（临时诊断用）
    diag: u8,
    /// 卡片该出现在哪（points）。窗口一直建在屏幕外，打开时照这个值挪过来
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
}

impl Default for TrayMenu {
    fn default() -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared {
                model: TrayMenuModel::default(),
                open: false,
                focused_once: false,
                corner_done: false,
                moved: false,
                diag: 0,
                pos: egui::Pos2::ZERO,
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
            shared.moved = false;
            shared.diag = 0;
            shared.action = None;
        }
    }

    /// 收尾：把菜单窗口挪回屏幕外（窗口本身留着，viewport 照旧每帧注册）
    pub fn close(&mut self, ctx: &egui::Context) {
        self.open = false;
        if let Some(flag) = self.ticker.take() {
            flag.store(false, Ordering::Relaxed);
        }
        if let Ok(mut shared) = self.shared.lock() {
            shared.open = false;
            shared.moved = false;
        }
        // 窗口不销毁、也不隐藏，只挪回屏幕外：下次右键直接挪过来就是画好的菜单，
        // 不用再等一个新窗口从零开始建 GL 交换链（那一步正是偶尔闪一下的来源）
        #[cfg(windows)]
        {
            let ppp = ctx.pixels_per_point();
            win32::move_window(
                (OFFSCREEN * ppp).round() as i32,
                (OFFSCREEN * ppp).round() as i32,
            );
        }
        #[cfg(not(windows))]
        ctx.send_viewport_cmd_to(
            viewport_id(),
            egui::ViewportCommand::OuterPosition(egui::pos2(OFFSCREEN, OFFSCREEN)),
        );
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

    /// 每帧调一次（在主循环 logic 里，菜单没开也要调）。
    ///
    /// 窗口是这个进程里常驻的一扇：平时摆在屏幕外、里面始终预画着完整的菜单卡片，
    /// 右键时只把它挪到鼠标旁边。这样右键那一下不需要新建窗口、不需要等 GL 交换链
    /// 从零开始（新建窗口的首帧正是"偶尔闪一下"的来源），菜单也是立刻出现的。
    pub fn show(&mut self, ctx: &egui::Context, model: &TrayMenuModel) -> Option<TrayMenuAction> {
        // 模型每帧都同步：窗口里预画的卡片要跟着状态走，右键时才是最新内容
        let (open, action) = match self.shared.lock() {
            Ok(mut shared) => {
                shared.model = *model;
                (shared.open, shared.action.take())
            }
            Err(_) => (false, None),
        };

        if let Some(action) = action {
            self.close(ctx);
            return Some(action);
        }
        if !open && self.open {
            // 子窗口判定该关了（点外面 / Esc / 焦点丢了 / 点中某项）
            self.close(ctx);
        }

        if self.open {
            self.start_ticker(ctx);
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
            if self.open {
                // 菜单不抢焦点，键盘事件在 egui 那边收不到，Esc 只能问 Win32
                if win32::escape_down() {
                    self.close(ctx);
                    return None;
                }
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
        }

        if self.open {
            if let Ok(mut shared) = self.shared.lock() {
                shared.pos = card;
            }
        }

        // 建成什么样，以后都不变：位置固定建在屏幕外（要挪由 ViewportCommand 挪），
        // 圆角由 SetWindowRgn 裁外形，不透明（GL 交换链在 Windows 上没有 alpha）
        let builder = egui::ViewportBuilder::default()
            .with_title("SimpleLogin 菜单")
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            // 托盘菜单不该在任务栏留条目
            .with_taskbar(false)
            // 全程不抢焦点：一激活系统就会把整窗重画一遍（那就是"菜单闪一下"），
            // 菜单要的是「点得到、按 Esc 能关」，这两样都不需要焦点（Esc 问 Win32）
            .with_active(false)
            // 必须建出来就 visible：deferred 子窗口自己那个 pass 只在「可见」时才跑，
            // 建的时候藏着就永远等不到绘制
            .with_visible(true)
            .with_inner_size([win_size.x, win_size.y])
            .with_position(egui::pos2(OFFSCREEN, OFFSCREEN));

        let shared = self.shared.clone();
        ctx.show_viewport_deferred(viewport_id(), builder, move |ui, class| {
            draw(ui, class, &shared);
        });
        if self.open {
            ctx.request_repaint_of(viewport_id());
        }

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
    let open = s.open;

    if open {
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
    }

    let model = s.model;
    let palette = gh::colors(ui.ctx());
    // 窗口内尺寸跟当前行高对不上时对齐一次（版本号/状态文字变长都可能撑高）
    let want = egui::vec2(CARD_W, rows_height(&model));
    if (ui.max_rect().size() - want).abs().max_elem() > 1.0 {
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(want));
        // 尺寸变了圆角外形要重设
        s.corner_done = false;
    }

    // 往外扩 1px：窗口内尺寸取整后可能比画出来的卡片多半个像素，
    // 留一条缝就会露出清屏色（没 alpha 时那条缝就是黑的）
    let card = ui.max_rect().expand(1.0);
    let painter = ui.painter().clone();

    // 圆角外形设一次就够；窗口刚建出来那帧可能还没标题/尺寸，没设上就接着试
    if !s.corner_done {
        #[cfg(windows)]
        {
            let ok =
                win32::round_region((CORNER as f32 * ui.ctx().pixels_per_point()).round() as i32);
            if ok {
                s.corner_done = true;
                tracing::debug!("菜单窗圆角外形已设");
            }
        }
        #[cfg(not(windows))]
        {
            s.corner_done = true;
        }
    }

    if open && s.diag < 2 {
        s.diag += 1;
        tracing::debug!(
            "[诊断] 菜单打开第 {} 帧: 窗口内 {:.0}x{:.0}pt ppp={:.2} 焦点={:?}",
            s.diag,
            ui.max_rect().width(),
            ui.max_rect().height(),
            ui.ctx().pixels_per_point(),
            ui.input(|i| i.viewport().focused)
        );
    }

    // 打开的这一帧：窗口里本来就画着完整的菜单（平时在屏幕外也是这么画的），
    // 所以只需要把它挪到鼠标旁边，中间没有任何"先亮一个空框"的窗口期
    if open && !s.moved {
        s.moved = true;
        let ppp = ui.ctx().pixels_per_point();
        tracing::debug!("菜单窗挪到 ({:.0},{:.0})", s.pos.x, s.pos.y);
        // 位置用 SetWindowPos 自己挪（SWP_NOREDRAW）：窗口里画好的内容原样搬过去，
        // 不让系统先擦一格空白再等下一帧，也不激活窗口（激活会让系统整窗重画一次）
        #[cfg(windows)]
        {
            // 窗口万一被重建过（新窗口没有外形），打开时补一次
            win32::round_region((CORNER as f32 * ppp).round() as i32);
        }
        #[cfg(windows)]
        win32::move_window(
            (s.pos.x * ppp).round() as i32,
            (s.pos.y * ppp).round() as i32,
        );
        #[cfg(not(windows))]
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::OuterPosition(s.pos));
        // 挪完立刻按新位置再交一帧
        ui.ctx().request_repaint_of(viewport_id());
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
                // 关着的时候窗口在屏幕外预画，不挂交互
                let resp = open.then(|| ui.interact(row_rect, id, egui::Sense::click()));
                if resp.as_ref().is_some_and(|r| r.hovered()) {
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

                if resp.as_ref().is_some_and(|r| r.clicked()) {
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
        fn SetWindowPos(
            hwnd: *mut c_void,
            after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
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

    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    /// 挪窗口时别让系统把客户区标脏重画：一标脏，就会先擦成一格空白、
    /// 等下一帧 GL 再交上来，"菜单闪一下"就是这么来的
    const SWP_NOREDRAW: u32 = 0x0008;

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;
    const VK_ESCAPE: i32 = 0x1b;

    /// Esc 按着没有（菜单不抢焦点，键盘只能这么问）
    pub fn escape_down() -> bool {
        // SAFETY: 无参数查询按键状态
        unsafe { (GetAsyncKeyState(VK_ESCAPE) as u16) & 0x8000 != 0 }
    }

    /// 把菜单窗口挪到指定物理像素位置（不重绘、不激活、不动 z 序）
    pub fn move_window(x_px: i32, y_px: i32) {
        let title: Vec<u16> = "SimpleLogin 菜单\0".encode_utf16().collect();
        // SAFETY: 标题是 NUL 结尾宽字符串，只找本进程自己的窗口
        let hwnd = unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return;
        }
        // SAFETY: hwnd 是本进程菜单窗口，参数是普通窗口位置设置
        unsafe {
            SetWindowPos(
                hwnd,
                core::ptr::null_mut(),
                x_px,
                y_px,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOREDRAW,
            );
        }
    }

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
    /// 返回 true 表示确实设上了；窗口还没建好/还没标题时会失败，调用方接着重试
    pub fn round_region(radius_px: i32) -> bool {
        let title: Vec<u16> = "SimpleLogin 菜单\0".encode_utf16().collect();
        // SAFETY: 标题是本进程自己设的 NUL 结尾宽字符串，只查自己的窗口
        let hwnd = unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return false;
        }

        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: rect 指向本栈上的 4 个 i32，符合 GetClientRect 的约定
        if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
            return false;
        }
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        if w <= 0 || h <= 0 {
            return false;
        }
        // CreateRoundRectRgn 的椭圆宽高是 2 倍半径，右下角要 +1 才是闭区间
        let d = (radius_px * 2).max(1);
        // SAFETY: 参数都是本栈整数，返回的是系统新区域句柄
        let rgn = unsafe { CreateRoundRectRgn(0, 0, w + 1, h + 1, d, d) };
        if rgn.is_null() {
            return false;
        }
        // SAFETY: SetWindowRgn 成功后区域归系统所有，只有失败才由我们释放
        if unsafe { SetWindowRgn(hwnd, rgn, 0) } == 0 {
            unsafe {
                let _ = DeleteObject(rgn);
            }
            return false;
        }
        true
    }

    /// 光标屏幕坐标（物理像素）
    pub fn cursor_pos() -> Option<(f32, f32)> {
        let mut point = Point { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut point) };
        (ok != 0).then_some((point.x as f32, point.y as f32))
    }
}

