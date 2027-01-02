//! 自绘的托盘右键菜单（#36）
//!
//! 原来托盘菜单是 Windows 原生弹窗（muda），只有三项，配色也完全不跟主题走。
//! 现在托盘图标还用 tray-icon，菜单改成每帧用 egui 画一个无边框浮层：
//! 跟随主题色板、圆角、悬停高亮、右侧开关，还把「选项」做成了一个可展开的子菜单。
//!
//! 这个浮层是一个 immediate viewport：只要某一帧不调用 [`TrayMenu::show`]，
//! egui 就把那个窗口回收掉，正好当「关闭菜单」用；所以状态全放在 [`TrayMenu`] 里，
//! 由主循环每帧驱动。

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
/// 子项行高
const SUB_ROW: f32 = 28.0;
/// 分隔线占用高度
const SEP: f32 = 9.0;
/// 菜单四周留白
const PAD: f32 = 6.0;
/// 圆角
const CORNER: u8 = 12;
/// 行内左右留白
const ROW_PAD: f32 = 12.0;
/// 子项缩进
const INDENT: f32 = 14.0;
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
    /// 切「最小化到托盘」
    ToggleMinimizeToTray,
    /// 切「开机自启动时最小化到托盘」
    ToggleMinimizeOnAutostart,
    /// 切「开机时自动打开」
    ToggleAutostart,
    /// 切「自动更新」
    ToggleAutoUpdate,
    /// 切「公告弹窗提醒」
    ToggleNoticePopup,
    /// 打开主界面并跳到设置页
    OpenSettings,
    /// 退出
    Quit,
}

/// 画菜单要读的状态，主循环每帧现读一次配置拼出来
#[derive(Clone, Copy, Debug)]
pub struct TrayMenuModel {
    pub auto_login: bool,
    pub minimize_to_tray: bool,
    pub minimize_on_autostart: bool,
    pub autostart: bool,
    pub auto_update: bool,
    /// 自动更新要 L3 授权才能改，没授权就跟设置页一样置灰
    pub auto_update_locked: bool,
    pub notice_popup: bool,
}

pub struct TrayMenu {
    open: bool,
    /// 打开时的鼠标位置（points，屏幕坐标）
    anchor: egui::Pos2,
    /// 「选项」子菜单是否展开
    options_open: bool,
    /// 浮层拿到过焦点之后，失焦就关，行为跟系统菜单一致
    got_focus: bool,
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
            options_open: false,
            got_focus: false,
            ticker: None,
        }
    }
}

impl TrayMenu {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 在鼠标位置弹出菜单。每次都从「选项」收起来的状态开始，跟系统菜单一样
    pub fn open_at(&mut self, anchor: egui::Pos2) {
        self.open = true;
        self.anchor = anchor;
        self.options_open = false;
        self.got_focus = false;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.options_open = false;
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

        let rows = build_rows(model, self.options_open);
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
            .with_inner_size([WIDTH, height])
            .with_position(pos);

        let mut action: Option<TrayMenuAction> = None;
        let mut close = false;
        // 闭包里改不了 self 的字段（外层还在借用），先拿出来，画完再放回去
        let mut got_focus = self.got_focus;
        let mut options_open = self.options_open;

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
            let rect = ui.max_rect();
            let painter = ui.painter().clone();

            // 底板 + 1px 描边，圆角之内的不透明，圆角之外留给系统透明通道
            painter.rect_filled(rect, egui::CornerRadius::same(CORNER), palette.canvas);
            painter.rect_stroke(
                rect,
                egui::CornerRadius::same(CORNER),
                egui::Stroke::new(1.0, palette.hairline_strong),
                egui::StrokeKind::Inside,
            );

            let inner = rect.shrink(PAD);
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
                    RowKind::Expander(label) => {
                        let resp = ui.interact(
                            row_rect,
                            ui.id().with("tray-options"),
                            egui::Sense::click(),
                        );
                        if resp.hovered() {
                            painter.rect_filled(
                                row_rect,
                                egui::CornerRadius::same(8),
                                palette.select_bg,
                            );
                        }
                        painter.text(
                            egui::pos2(row_rect.left() + ROW_PAD, row_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            *label,
                            egui::FontId::proportional(FONT),
                            palette.ink,
                        );
                        paint_chevron(
                            &painter,
                            egui::pos2(row_rect.right() - ROW_PAD - 4.0, row_rect.center().y),
                            options_open,
                            palette.ink_muted,
                        );
                        if resp.clicked() {
                            options_open = !options_open;
                        }
                    }
                    RowKind::Item(item) => {
                        let id = ui.id().with(("tray-item", item.label));
                        let resp = ui.interact(row_rect, id, egui::Sense::click());
                        let hovered = item.enabled && resp.hovered();
                        if hovered {
                            painter.rect_filled(
                                row_rect,
                                egui::CornerRadius::same(8),
                                palette.select_bg,
                            );
                        }

                        let text_color = if !item.enabled {
                            palette.ink_muted
                        } else if item.danger {
                            palette.danger
                        } else {
                            palette.ink
                        };
                        let text_x = row_rect.left()
                            + if item.indent { INDENT } else { 0.0 }
                            + ROW_PAD;
                        painter.text(
                            egui::pos2(text_x, row_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            item.label,
                            egui::FontId::proportional(FONT),
                            text_color,
                        );

                        if let Some(on) = item.toggle {
                            paint_switch(
                                &painter,
                                egui::pos2(row_rect.right() - ROW_PAD - 15.0, row_rect.center().y),
                                on,
                                item.enabled,
                                &palette,
                            );
                        }

                        if hovered && resp.clicked() {
                            action = Some(item.action);
                        }
                    }
                }
            }
        });

        self.got_focus = got_focus;
        self.options_open = options_open;

        if close {
            self.close();
        }
        if action.is_some() {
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
    /// 「选项」这种可展开的项
    Expander(&'static str),
    /// 普通项
    Item(MenuItemRow),
}

struct MenuItemRow {
    label: &'static str,
    action: TrayMenuAction,
    /// `Some(开)` 就在右边画一个开关
    toggle: Option<bool>,
    /// 子项要缩进
    indent: bool,
    /// 置灰（点不动）
    enabled: bool,
    /// 「退出」用警示色
    danger: bool,
}

fn item(
    label: &'static str,
    action: TrayMenuAction,
    toggle: Option<bool>,
    indent: bool,
) -> (RowKind, f32) {
    (
        RowKind::Item(MenuItemRow {
            label,
            action,
            toggle,
            indent,
            enabled: true,
            danger: false,
        }),
        if indent { SUB_ROW } else { ROW },
    )
}

fn build_rows(model: &TrayMenuModel, options_open: bool) -> Vec<(RowKind, f32)> {
    let mut rows = Vec::new();
    rows.push((RowKind::Header, HEADER));
    rows.push((RowKind::Sep, SEP));
    rows.push(item(
        "打开主界面",
        TrayMenuAction::ShowWindow,
        None,
        false,
    ));
    rows.push(item(
        "状态守护",
        TrayMenuAction::ToggleAutoLogin,
        Some(model.auto_login),
        false,
    ));
    rows.push((RowKind::Sep, SEP));
    rows.push((RowKind::Expander("选项"), ROW));

    if options_open {
        rows.push(item(
            "开机时自动打开",
            TrayMenuAction::ToggleAutostart,
            Some(model.autostart),
            true,
        ));
        // 没开自启的时候「缩到托盘」没意义，跟设置页一样置灰
        let mut row = item(
            "自启后缩到托盘",
            TrayMenuAction::ToggleMinimizeOnAutostart,
            Some(model.minimize_on_autostart),
            true,
        );
        if let (RowKind::Item(it), _) = &mut row {
            it.enabled = model.autostart;
        }
        rows.push(row);
        rows.push(item(
            "最小化到托盘",
            TrayMenuAction::ToggleMinimizeToTray,
            Some(model.minimize_to_tray),
            true,
        ));
        let mut row = item(
            "自动更新",
            TrayMenuAction::ToggleAutoUpdate,
            Some(model.auto_update),
            true,
        );
        if let (RowKind::Item(it), _) = &mut row {
            it.enabled = !model.auto_update_locked;
        }
        rows.push(row);
        rows.push(item(
            "公告弹窗提醒",
            TrayMenuAction::ToggleNoticePopup,
            Some(model.notice_popup),
            true,
        ));
        rows.push(item(
            "打开设置页",
            TrayMenuAction::OpenSettings,
            None,
            true,
        ));
    }

    rows.push((RowKind::Sep, SEP));
    let mut quit = item("退出", TrayMenuAction::Quit, None, false);
    if let (RowKind::Item(it), _) = &mut quit {
        it.danger = true;
    }
    rows.push(quit);
    rows
}

/// 右侧那个胶囊开关
fn paint_switch(
    painter: &egui::Painter,
    right_center: egui::Pos2,
    on: bool,
    enabled: bool,
    palette: &gh::Palette,
) {
    let track = egui::Rect::from_center_size(right_center, egui::vec2(30.0, 16.0));
    let track_color = if on {
        if enabled {
            palette.primary
        } else {
            palette.primary.gamma_multiply(0.5)
        }
    } else {
        palette.control_fill_soft
    };
    painter.rect_filled(track, egui::CornerRadius::same(8), track_color);

    let knob_x = if on {
        track.right() - 8.0
    } else {
        track.left() + 8.0
    };
    let knob = if enabled {
        palette.on_primary
    } else {
        palette.ink_muted
    };
    painter.circle_filled(egui::pos2(knob_x, track.center().y), 5.5, knob);
}

/// 「选项」右边的箭头：展开时朝上，收起时朝下
fn paint_chevron(
    painter: &egui::Painter,
    center: egui::Pos2,
    open: bool,
    color: egui::Color32,
) {
    let s = 3.5;
    let points = if open {
        vec![
            egui::pos2(center.x - s, center.y + s * 0.7),
            egui::pos2(center.x + s, center.y + s * 0.7),
            egui::pos2(center.x, center.y - s * 0.9),
        ]
    } else {
        vec![
            egui::pos2(center.x - s, center.y - s * 0.7),
            egui::pos2(center.x + s, center.y - s * 0.7),
            egui::pos2(center.x, center.y + s * 0.9),
        ]
    };
    painter.add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}
