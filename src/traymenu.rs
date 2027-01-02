//! 自绘的托盘右键菜单（#36）
//!
//! 原来托盘菜单是 Windows 原生弹窗（muda），只有三项，配色也完全不跟主题走。
//! 现在托盘图标还用 tray-icon，菜单改成用 egui 画一个无边框浮层：
//! 跟随主题色板、圆角、悬停高亮，右键在托盘位置弹出。
//!
//! 这个浮层是一个 immediate viewport：只要某一帧不调用 [`TrayMenu::show`]，
//! egui 就把那个窗口回收掉，正好当「关闭菜单」用；所以状态全放在 [`TrayMenu`] 里，
//! 由主循环每帧驱动。
//!
//! 几个踩过的坑都写在对应代码旁边：
//! - 窗口先以「隐藏」建出来，画完第一帧再显形，否则会先闪一个没内容的窗口；
//! - 面板比窗口往里缩 1px，圆角才不会被窗口边界裁成直角；
//! - 焦点丢失不一定触发（点桌面时系统不给焦点），所以另用 Win32 轮询鼠标键做兜底。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eframe::egui;

use crate::theme::gh;

/// 菜单宽度（points）
const WIDTH: f32 = 226.0;
/// 顶栏行高
const HEADER: f32 = 30.0;
/// 一级项行高
const ROW: f32 = 30.0;
/// 分隔线占用高度
const SEP: f32 = 9.0;
/// 菜单四周留白
const PAD: f32 = 6.0;
/// 面板离窗口边留的距离：留一点，圆角才不会被窗口边界切平
const INSET: f32 = 1.0;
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
#[derive(Clone, Copy, Debug)]
pub struct TrayMenuModel {
    pub auto_login: bool,
}

pub struct TrayMenu {
    open: bool,
    /// 打开时的鼠标位置（points，屏幕坐标）
    anchor: egui::Pos2,
    /// 浮层拿到过焦点之后，失焦就关，行为跟系统菜单一致
    got_focus: bool,
    /// 窗口已经显形了吗（第一帧画完才显形，避免闪一个空白窗）
    shown: bool,
    /// 上一帧鼠标键是不是按下的，用来抓「刚按下」这一下（只有 Windows 用得上）
    #[cfg_attr(not(windows), allow(dead_code))]
    button_down: bool,
    /// 菜单开着时的唤醒线程开关。
    /// 主窗口藏进托盘后 eframe 只跑 logic 不画帧，光靠 logic 里的
    /// `request_repaint_after` 不保险，这里用后台线程硬叫醒，保证菜单跟手
    ticker: Option<Arc<AtomicBool>>,
}

impl Default for TrayMenu {
    fn default() -> Self {
        Self {
            open: false,
            anchor: egui::Pos2::ZERO,
            got_focus: false,
            shown: false,
            button_down: false,
            ticker: None,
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
        self.got_focus = false;
        self.shown = false;
        self.button_down = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.shown = false;
        if let Some(flag) = self.ticker.take() {
            flag.store(false, Ordering::Relaxed);
        }
    }

    /// 开一个每 16ms 叫醒主循环的线程（菜单关掉就退出）
    fn start_ticker(&mut self, ctx: &egui::Context) {
        if self.ticker.is_some() {
            return;
        }
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("tray-menu-tick".into())
            .spawn(move || {
                while flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(16));
                    if !flag.load(Ordering::Relaxed) {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        if spawned.is_ok() {
            self.ticker = Some(alive);
        }
    }

    /// 每帧调一次，菜单开着就画；返回这一帧被点中的动作
    pub fn show(&mut self, ctx: &egui::Context, model: &TrayMenuModel) -> Option<TrayMenuAction> {
        if !self.open {
            return None;
        }
        // 菜单开着期间必须有人叫醒主循环，不然窗口藏着的时候菜单是死的
        self.start_ticker(ctx);

        let rows = build_rows(model);
        let height = rows.iter().map(|(_, h)| *h).sum::<f32>() + PAD * 2.0;

        // 菜单底边贴着鼠标（托盘在屏幕底部），顶到屏幕上沿就翻到鼠标下方
        let mut pos = egui::pos2(self.anchor.x - ROW_PAD, self.anchor.y - height);
        if let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) {
            if pos.y < 0.0 {
                pos.y = self.anchor.y;
            }
            if pos.x + WIDTH > monitor.x {
                pos.x = (monitor.x - WIDTH).max(0.0);
            }
        }
        pos.x = pos.x.max(0.0);
        pos.y = pos.y.max(0.0);

        // 点菜单外面要能关掉。焦点丢失在「点桌面/点别的不抢焦点的窗口」时不一定发生，
        // 所以这里直接用 Win32 轮询鼠标键：刚按下且光标不在菜单上就关
        #[cfg(windows)]
        {
            let down = win32::button_down();
            if down && !self.button_down {
                let inside = win32::cursor_pos().is_some_and(|(cx, cy)| {
                    let ppp = ctx.pixels_per_point();
                    let panel = egui::Rect::from_min_size(pos, egui::vec2(WIDTH, height)).expand(2.0);
                    panel.contains(egui::pos2(cx / ppp, cy / ppp))
                });
                if !inside {
                    self.button_down = down;
                    self.close();
                    return None;
                }
            }
            self.button_down = down;
        }

        let viewport_id = egui::ViewportId::from_hash_of("simplelogin.tray_menu");
        let builder = egui::ViewportBuilder::default()
            .with_title("SimpleLogin 菜单")
            .with_decorations(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_always_on_top()
            // 托盘菜单不该在任务栏留条目
            .with_taskbar(false)
            .with_active(true)
            // 先建一个隐藏窗口，等这一帧画完了再显形（见下面 Visible(true)），
            // 不然新窗口会先闪一下没内容的样子
            .with_visible(false)
            .with_inner_size([WIDTH, height])
            .with_position(pos);

        let mut action: Option<TrayMenuAction> = None;
        let mut close = false;
        // 闭包里改不了 self 的字段（外层还在借用），先拿出来，画完再放回去
        let mut got_focus = self.got_focus;
        let mut shown = self.shown;

        ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
            // 后端不支持多视口时这里会退化成嵌进主窗口的 Window，
            // 那样位置和关闭都没法按预期走，干脆不画，只把菜单关掉
            if !matches!(class, egui::ViewportClass::Immediate) {
                close = true;
                return;
            }
            if action.is_some() || close {
                return;
            }

            match ui.input(|i| i.viewport().focused) {
                Some(true) => got_focus = true,
                // 拿到过焦点又丢了，就当用户点了菜单外面
                Some(false) if got_focus => close = true,
                _ => {}
            }
            if ui.input(|i| i.viewport().close_requested())
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
            if close {
                return;
            }

            let palette = gh::colors(ui.ctx());
            let window = ui.max_rect();
            let panel = window.shrink(INSET);
            let painter = ui.painter().clone();

            // 底板 + 1px 描边
            painter.rect_filled(panel, egui::CornerRadius::same(CORNER), palette.canvas);
            painter.rect_stroke(
                panel,
                egui::CornerRadius::same(CORNER),
                egui::Stroke::new(1.0, palette.hairline_strong),
                egui::StrokeKind::Inside,
            );

            let inner = panel.shrink(PAD);
            let mut y = inner.top();

            for (kind, h) in &rows {
                let row_rect = egui::Rect::from_min_size(
                    egui::pos2(inner.left(), y),
                    egui::vec2(inner.width(), *h),
                );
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
                            painter.rect_filled(
                                row_rect,
                                egui::CornerRadius::same(8),
                                palette.surface_soft,
                            );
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
                            let color = if on { palette.success } else { palette.hairline_strong };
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

            // 这一帧的内容已经画进窗口了，现在才让它显形
            if !shown {
                shown = true;
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Visible(true));
            }
        });

        self.got_focus = got_focus;
        self.shown = shown;

        if close || action.is_some() {
            self.close();
        }
        action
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
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }

    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;

    /// 左键 / 右键 / 中键有没有按着
    pub fn button_down() -> bool {
        let pressed = |vk: i32| unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 };
        pressed(VK_LBUTTON) || pressed(VK_RBUTTON) || pressed(VK_MBUTTON)
    }

    /// 光标屏幕坐标（物理像素）
    pub fn cursor_pos() -> Option<(f32, f32)> {
        let mut point = Point { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut point) };
        (ok != 0).then_some((point.x as f32, point.y as f32))
    }
}
