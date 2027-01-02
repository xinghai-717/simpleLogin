//! 公告页：启动时自动拉取，拉到的公告按时间倒序排，读过的不再打扰
//!
//! 配色全走设计令牌（`theme::gh`），字号、间距、圆角沿用现有页面，
//! 免得为了一个公告页又长出一套新的视觉。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use eframe::egui;

use simple_login::notice::{self, Board, Level, Notice};
use simple_login::smp::{save_config, SmpConfig};

use crate::theme::gh;
use crate::widgets::{ToastLevel, ToastManager};

/// 弹窗拆成独立系统窗口后的共享状态。
/// 和「关于」页里更新公告窗口同一套做法：用 deferred viewport，
/// 窗口能拖出主窗口放到 screen 任意位置、能改大小，viewport 要 'static，
/// 所以里面碰不到 NoticePage，只能把要用的东西装进 Arc。
struct PopupWindow {
    /// 开窗时定下的公告快照，之后用户跑去公告页标已读也不会突然变空
    items: Arc<Mutex<Vec<Notice>>>,
    /// 快照里那些公告的 id，关窗时按这个记已读
    ids: Vec<String>,
    cache: Arc<Mutex<egui_commonmark::CommonMarkCache>>,
    /// 底栏「不再提醒」勾没勾：勾了就在关闭时把「启动时弹出新公告」一起关掉
    dont_remind: bool,
    /// 弹窗打开的时刻：强制阅读的弹窗要读满 MIN_READ_SECS 秒才能关
    opened_at: std::time::Instant,
    /// 这次弹窗是不是强制阅读（收到的必须弹窗的重要公告）
    force_read: bool,
}

pub struct NoticePage {
    /// 当前展示的公告：启动时先塞缓存，拉到新的再换
    board: Option<Board>,
    /// 正在拉取
    fetching: bool,
    /// 后台线程的结果通道
    rx: Option<std::sync::mpsc::Receiver<Result<Board, String>>>,
    /// 最近一次失败的原因
    error: Option<String>,
    /// 这一轮启动已经提醒过了（弹过窗或者发过 toast），不再重复
    notified: bool,
    /// 启动提醒的独立窗口，None 表示没开
    popup: Option<PopupWindow>,
    /// 用户手动折起来的公告 id（默认都是展开的）
    closed: HashSet<String>,
    /// Markdown 渲染缓存，页面和弹窗共用
    cache: egui_commonmark::CommonMarkCache,
    /// 每条公告正文的高度：展开/收起动画要知道该从多高缩到多高
    body_heights: HashMap<String, f32>,
}

impl Default for NoticePage {
    fn default() -> Self {
        Self::new()
    }
}

impl NoticePage {
    /// 建页时先把上次缓存的公告摆上，界面不用空着等网络
    pub fn new() -> Self {
        let board = notice::cached();
        if let Some(b) = &board {
            tracing::info!("公告缓存已加载，共 {} 条", b.notices.len());
        }
        Self {
            board,
            fetching: false,
            rx: None,
            error: None,
            notified: false,
            popup: None,
            closed: HashSet::new(),
            cache: egui_commonmark::CommonMarkCache::default(),
            body_heights: HashMap::new(),
        }
    }

    /// 起一次后台拉取。启动时调一次，页面上的「刷新」也走这里
    pub fn start_fetch(&mut self, ctx: &egui::Context) {
        if self.fetching {
            return;
        }
        self.fetching = true;
        self.error = None;
        self.rx = Some(notice::sync_in_background());
        ctx.request_repaint();
    }

    /// 未读条数，导航上的小圆点和页面标题都用它
    pub fn unread(&self, config: &SmpConfig) -> usize {
        self.board
            .as_ref()
            .map(|b| b.unread_count(&config.read_notices))
            .unwrap_or(0)
    }

    /// 每帧收一次后台结果
    pub fn tick(&mut self, ctx: &egui::Context, config: &mut SmpConfig, toast: &mut ToastManager) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(board)) => {
                tracing::info!("公告已更新，共 {} 条", board.notices.len());
                self.board = Some(board);
                self.fetching = false;
                self.error = None;
                self.notify_once(config, toast);
            }
            Ok(Err(e)) => {
                tracing::warn!("公告拉取失败: {e}");
                self.fetching = false;
                self.error = Some(e);
                // 拉不到也要提醒：缓存里的未读公告照样算数
                self.notify_once(config, toast);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                // 6 秒超时的请求，别卡住界面，先放回去
                self.rx = Some(rx);
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.fetching = false;
            }
        }
    }

    /// 本次启动的第一次提醒。
    ///
    /// 两类公告分开对待：
    /// - 标了要弹窗的（`popup = true`）是重要公告：不看「启动时弹出普通公告」开关，
    ///   一律强制弹出，并且强制读满 10 秒；
    /// - 普通公告：跟着开关走，开关开着就弹、不强制阅读（随时能关），关掉就只留
    ///   右下角提示和导航圆点。
    fn notify_once(&mut self, config: &mut SmpConfig, toast: &mut ToastManager) {
        if self.notified {
            return;
        }
        self.notified = true;

        let Some(board) = &self.board else {
            return;
        };
        let unread: Vec<Notice> = board.unread(&config.read_notices).cloned().collect();
        if unread.is_empty() {
            return;
        }
        let count = unread.len();

        let forced: Vec<Notice> = unread.iter().filter(|n| n.popup).cloned().collect();
        if !forced.is_empty() {
            tracing::info!(
                "有 {} 条必须弹窗的公告，强制弹出（不受「启动时弹出普通公告」开关影响）",
                forced.len()
            );
            self.open_popup(forced, true);
        } else if config.notice_popup {
            tracing::info!("本次启动有 {count} 条普通公告，按开关弹出提示");
            self.open_popup(unread, false);
        } else {
            tracing::info!("有 {count} 条未读普通公告（启动弹窗已在设置里关掉）");
            toast.push(
                ToastLevel::Info,
                format!("有 {count} 条新公告，点左侧「公告」查看"),
            );
        }
    }

    /// 开一个独立提醒窗口（和「更新公告」窗口同一套：能拖出去、能改大小）
    /// `force_read`：重要公告的那种强制阅读，倒计时读完才允许关
    fn open_popup(&mut self, items: Vec<Notice>, force_read: bool) {
        let ids = items.iter().map(|n| n.id.clone()).collect();
        self.popup = Some(PopupWindow {
            items: Arc::new(Mutex::new(items)),
            ids,
            cache: Arc::new(Mutex::new(egui_commonmark::CommonMarkCache::default())),
            dont_remind: false,
            opened_at: std::time::Instant::now(),
            force_read,
        });
    }

    /// 启动提醒弹窗：跟主窗口画在一起的应用内模态框（不再是独立系统窗口），
    /// 版式照约定：标题栏「公告」+ 右上角红 ✕、公告大标题 + 分隔线 + 正文、
    /// 底栏左边「不再提醒」右边「关闭」。
    pub fn render_popup(
        &mut self,
        ctx: &egui::Context,
        config: &mut SmpConfig,
        _toast: &mut ToastManager,
    ) {
        let Some(win) = self.popup.as_ref() else {
            return;
        };
        let items: Vec<Notice> = win.items.lock().map(|v| v.clone()).unwrap_or_default();
        let ids = win.ids.clone();
        let cache = win.cache.clone();
        let mut dont_remind = win.dont_remind;
        let mut close = false;
        // 只有「必须弹窗」的重要公告才强制读满 10 秒；普通公告随时能关
        let force_read = win.force_read;
        let remaining = MIN_READ_SECS - win.opened_at.elapsed().as_secs_f32();
        let can_close = !force_read || remaining <= 0.0;
        if !can_close {
            // 倒计时要一帧帧跳，不然数字卡住不动
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        let p = gh::colors(ctx);
        let frame = egui::Frame::NONE
            .fill(p.surface_soft)
            .stroke(egui::Stroke::new(1.0, p.hairline_strong))
            .corner_radius(egui::CornerRadius::same(6));

        egui::Modal::new(egui::Id::new("simplelogin-notice-popup"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(120))
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);

                // 标题栏
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("公告").size(15.0).color(p.ink));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let x = close_cross_button(
                                        ui,
                                        p.danger,
                                        p.control_fill_soft,
                                        can_close,
                                    );
                                    if x.clicked() && can_close {
                                        close = true;
                                    }
                                },
                            );
                        });
                    });
                ui.separator();

                // 正文：大标题 + 分隔线 + Markdown，正文长了自己滚
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if items.is_empty() {
                                    gh::muted(ui, "没有需要提醒的公告。");
                                    return;
                                }
                                for (idx, item) in items.iter().enumerate() {
                                    if idx > 0 {
                                        ui.add_space(14.0);
                                        ui.separator();
                                        ui.add_space(14.0);
                                    }
                                    ui.label(
                                        egui::RichText::new(&item.title).size(24.0).color(p.ink),
                                    );
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.add_space(8.0);
                                    if let Ok(mut c) = cache.lock() {
                                        notice_body(ui, item, &mut c);
                                    }
                                }
                            });
                    });
                ui.separator();

                // 底栏
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if force_read {
                                // 重要公告强制弹出，这里没有「不再提醒」可勾
                                gh::muted(ui, "这类重要公告每次都会弹出并强制阅读 10 秒");
                            } else {
                                ui.checkbox(&mut dont_remind, "不再提醒")
                                    .on_hover_text(
                                        "勾上后这次关闭会把「启动时弹出普通公告」一起关掉，普通公告以后只在公告页和导航圆点里提示；重要公告不受影响",
                                    );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if can_close {
                                        if gh::secondary_button(ui, "关闭").clicked() {
                                            close = true;
                                        }
                                    } else {
                                        // 没读满就先亮一个禁用的关闭，右边配倒计时说明还差多久
                                        let hint = format!("{} 秒后可关闭", remaining.ceil() as i64);
                                        let _ = ui.add_enabled(
                                            false,
                                            egui::Button::new("关闭")
                                                .fill(p.control_fill)
                                                .stroke(egui::Stroke::new(1.0, p.hairline))
                                                .corner_radius(egui::CornerRadius::same(6))
                                                .min_size(egui::vec2(0.0, 27.0)),
                                        );
                                        gh::muted(ui, hint);
                                    }
                                },
                            );
                        });
                        // 底栏底下多留一口气：按钮不再顶着外框下边线
                        ui.add_space(4.0);
                    });
            });

        if let Some(win) = self.popup.as_mut() {
            win.dont_remind = dont_remind;
        }
        if !close {
            return;
        }

        for id in &ids {
            notice::mark_read(&mut config.read_notices, id);
        }
        if dont_remind && config.notice_popup {
            config.notice_popup = false;
            tracing::info!("公告弹窗：勾了「不再提醒」，已关掉启动时弹新公告");
        }
        if let Err(e) = save_config(config) {
            tracing::warn!("保存公告已读记录失败: {e}");
        }
        tracing::info!("公告提醒窗口已关闭，{} 条标记为已读", ids.len());
        self.popup = None;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, config: &mut SmpConfig, _toast: &mut ToastManager) {
        let unread = self.unread(config);

        ui.horizontal(|ui| {
            gh::title(ui, "公告");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.fetching {
                    ui.add(egui::Spinner::new().size(14.0));
                    gh::muted(ui, "正在获取…");
                } else if gh::secondary_button(ui, "刷新").clicked() {
                    self.start_fetch(ui.ctx());
                }
            });
        });

        ui.add_space(4.0);

        // 状态行：拉取失败要说清楚原因，别让人对着旧公告以为是最新的
        match (&self.error, &self.board) {
            (Some(err), board) => {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(gh::colors(ui.ctx()).danger, format!("公告拉取失败：{err}"));
                    if let Some(b) = board {
                        gh::muted(ui, format!("当前显示的是 {} 拉到的缓存", time_text(Some(b.fetched_at))));
                    }
                });
            }
            (None, Some(board)) => {
                let text = if board.notices.is_empty() {
                    "暂时没有公告".to_string()
                } else {
                    format!(
                        "共 {} 条，未读 {} 条 · 更新于 {}",
                        board.notices.len(),
                        unread,
                        time_text(board.updated.or(Some(board.fetched_at)))
                    )
                };
                gh::muted(ui, text);
            }
            (None, None) => {
                gh::muted(ui, "还没拿到公告，第一次打开需要联网");
            }
        }

        // 弹窗开关放在页面上，省得为一个开关去挤设置页
        let mut popup = config.notice_popup;
        if ui
            .checkbox(&mut popup, "启动时弹出普通公告")
            .on_hover_text(
                "只管普通公告：关掉后普通公告只留导航圆点和这里的列表；标了要弹窗的重要公告照旧强制弹出",
            )
            .changed()
        {
            config.notice_popup = popup;
            if let Err(e) = save_config(config) {
                tracing::warn!("保存公告弹窗开关失败: {e}");
            }
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        let Some(board) = self.board.clone() else {
            return;
        };
        if board.notices.is_empty() {
            gh::muted(ui, "服务器那边还没放公告内容。");
            return;
        }

        let mut changed = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let cache = &mut self.cache;
                let heights = &mut self.body_heights;
                for item in &board.notices {
                    let is_unread = !notice::is_read(&config.read_notices, &item.id);
                    notice_card(ui, item, is_unread, &mut self.closed, cache, heights);
                    if is_unread {
                        // 正文就在眼前了，算读过；不然每次打开都挂在未读里
                        notice::mark_read(&mut config.read_notices, &item.id);
                        changed = true;
                    }
                    ui.add_space(8.0);
                }
            });

        if changed {
            if let Err(e) = save_config(config) {
                tracing::warn!("保存公告已读记录失败: {e}");
            }
        }
    }
}

/// 弹窗开着时公告最少要展示多久才能关（强制阅读）
const MIN_READ_SECS: f32 = 10.0;

/// 一条公告的卡片，标题可点开/收起（展开/收起带高度动画）
fn notice_card(
    ui: &mut egui::Ui,
    item: &Notice,
    unread: bool,
    closed: &mut HashSet<String>,
    cache: &mut egui_commonmark::CommonMarkCache,
    heights: &mut HashMap<String, f32>,
) {
    let open = !closed.contains(&item.id);
    let p = gh::colors(ui.ctx());

    gh::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());

        // 标题行：徽标 + 标题 + 时间，点一下折叠/展开
        let row = ui
            .horizontal(|ui| {
                let level_color = level_color(item.level, &p);
                ui.label(
                    egui::RichText::new(item.level.label())
                        .size(10.0)
                        .monospace()
                        .color(level_color),
                );
                ui.label(
                    egui::RichText::new(&item.title).size(13.0).color(if unread {
                        p.ink
                    } else {
                        p.ink_muted
                    }),
                );
                if unread {
                    ui.label(egui::RichText::new("未读").size(10.0).color(p.primary));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(time_text(item.time))
                            .size(10.0)
                            .color(p.ink_muted),
                    );
                });
            })
            .response;

        // 整行的点击热区，不需要精确到字
        let response = ui.interact(
            row.rect,
            ui.id().with(("notice_header", item.id.as_str())),
            egui::Sense::click(),
        );
        if response.clicked() {
            if open {
                closed.insert(item.id.clone());
            } else {
                closed.remove(&item.id);
            }
            // 收起/展开都要动起来：点完立刻申请重绘，动画才会一帧帧走
            ui.ctx().request_repaint();
        }
        let _ = response.on_hover_text(if open { "点击收起" } else { "点击展开" });

        // 正文和链接都由 notice_body 出，别在这再加一次，不然会顶出两条一样的链接。
        // 展开/收起不是瞬间切换：先把正文完整画一次量出高度，之后按比例给高度并裁剪，
        // 中间任何一帧都不会把卡片撑破。
        const GAP: f32 = 6.0;
        let anim_id = ui.id().with(("notice_open_anim", item.id.as_str()));
        let t = ui
            .ctx()
            .animate_bool_with_time(anim_id, open, 0.18)
            .clamp(0.0, 1.0);

        if open && heights.get(&item.id).is_none() {
            // 第一次展开：正常排版，顺手把真实高度记下来
            ui.add_space(GAP);
            let before = ui.cursor().top();
            notice_body(ui, item, cache);
            let h = ui.cursor().top() - before;
            if h > 0.0 {
                heights.insert(item.id.clone(), h);
            }
            return;
        }

        let full = heights.get(&item.id).copied().unwrap_or(0.0);
        if full <= 0.0 {
            return;
        }
        if t >= 1.0 {
            ui.add_space(GAP);
            let before = ui.cursor().top();
            notice_body(ui, item, cache);
            let h = ui.cursor().top() - before;
            if h > 0.0 && (h - full).abs() > 0.5 {
                heights.insert(item.id.clone(), h);
            }
            return;
        }
        if t <= 0.0 {
            return;
        }

        // 动画中：只占动画后的高度，内容按完整高度画进这块区域再裁掉超出的部分
        let h = (full + GAP) * t;
        let width = ui.available_width();
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::hover());
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(rect.min, egui::vec2(width, full + GAP)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.add_space(GAP);
        child.set_width(width);
        notice_body(&mut child, item, cache);
        ui.ctx().request_repaint();
    });
}

/// 右上角关闭图标：自己画两条斜线，不依赖字体里的 ✕ 字形
/// （默认字体没有 U+2715，用文字画出来就是个红方块）
fn close_cross_button(
    ui: &mut egui::Ui,
    color: egui::Color32,
    hover_bg: egui::Color32,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), sense);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if response.hovered() && enabled {
            painter.rect_filled(rect, egui::CornerRadius::same(4), hover_bg);
        }
        let r = rect.shrink(7.0);
        // 没读完之前画成淡色，表示这会儿点不动
        let color = if enabled {
            color
        } else {
            color.gamma_multiply(0.35)
        };
        let stroke = egui::Stroke::new(1.6, color);
        painter.line_segment([r.left_top(), r.right_bottom()], stroke);
        painter.line_segment([r.right_top(), r.left_bottom()], stroke);
    }
    if enabled {
        response.on_hover_text("关闭")
    } else {
        response.on_hover_text("读满 10 秒后可以关闭")
    }
}

/// 正文 + 链接，页面和弹窗共用
fn notice_body(ui: &mut egui::Ui, item: &Notice, cache: &mut egui_commonmark::CommonMarkCache) {
    if !item.body.trim().is_empty() {
        egui_commonmark::CommonMarkViewer::new().show(ui, cache, item.body.as_str());
    }
    // 正文里已经写了同一个链接就不再补一条，免得卡片里顶出两个「打开 issue #30」
    if body_already_links(item) {
        return;
    }
    if let Some(link) = &item.link {
        ui.add_space(6.0);
        if gh::link(ui, item.link_text.clone()).clicked() {
            if let Err(e) = open::that(link) {
                tracing::warn!("打开公告链接失败: {e}");
            }
        }
    }
}

/// 正文自己已经把这条链接写出来了（完整 URL 或者单独一行的同款文案）
fn body_already_links(item: &Notice) -> bool {
    let Some(link) = item.link.as_deref() else {
        return false;
    };
    let link = link.trim();
    if link.is_empty() {
        return false;
    }
    if item.body.contains(link) {
        return true;
    }
    // 大小写、末尾斜杠不一样也算同一条，别为了一个 / 又冒出第二个按钮
    let body = item.body.to_ascii_lowercase();
    let target = link.trim_end_matches('/').to_ascii_lowercase();
    if !target.is_empty() && body.contains(target.as_str()) {
        return true;
    }
    let text = item.link_text.trim();
    !text.is_empty() && item.body.lines().any(|l| l.trim() == text)
}

fn level_color(level: Level, p: &gh::Palette) -> egui::Color32 {
    match level {
        Level::Info => p.ink_muted,
        Level::Warn => p.warn,
        Level::Critical => p.danger,
    }
}

/// Unix 秒 → 本地时间；没写时间就留空
fn time_text(ts: Option<i64>) -> String {
    ts.map(simple_login::license::format_time).unwrap_or_default()
}
