//! 公告页：启动时自动拉取，拉到的公告按时间倒序排，读过的不再打扰
//!
//! 配色全走设计令牌（`theme::gh`），字号、间距、圆角沿用现有页面，
//! 免得为了一个公告页又长出一套新的视觉。

use std::collections::HashSet;
use eframe::egui;

use simple_login::notice::{self, Board, Level, Notice};
use simple_login::smp::{save_config, SmpConfig};

use crate::theme::gh;
use crate::widgets::{ToastLevel, ToastManager};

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
    /// 启动提醒要弹的那几条公告 id，开窗时定下快照，
    /// 之后就算用户跑去公告页把内容标成已读，弹窗也不会突然变空
    popup_ids: Vec<String>,
    /// 弹窗开着没有
    popup_open: bool,
    /// 用户手动折起来的公告 id（默认都是展开的）
    closed: HashSet<String>,
    /// Markdown 渲染缓存，页面和弹窗共用
    cache: egui_commonmark::CommonMarkCache,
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
            popup_ids: Vec::new(),
            popup_open: false,
            closed: HashSet::new(),
            cache: egui_commonmark::CommonMarkCache::default(),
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

    /// 本次启动的第一次提醒：有未读就弹窗，用户关了弹窗开关就退化成右下角提示
    fn notify_once(&mut self, config: &mut SmpConfig, toast: &mut ToastManager) {
        if self.notified {
            return;
        }
        self.notified = true;

        let Some(board) = &self.board else {
            return;
        };
        let unread: Vec<&Notice> = board.unread(&config.read_notices).collect();
        if unread.is_empty() {
            return;
        }
        let count = unread.len();

        if config.notice_popup && unread.iter().any(|n| n.popup) {
            self.popup_ids = unread
                .iter()
                .filter(|n| n.popup)
                .map(|n| n.id.clone())
                .collect();
            self.popup_open = true;
            tracing::info!("本次启动有新公告 {} 条，已弹出提示", self.popup_ids.len());
        } else {
            tracing::info!("有 {count} 条未读公告（弹窗已在设置里关掉）");
            toast.push(
                ToastLevel::Info,
                format!("有 {count} 条新公告，点左侧「公告」查看"),
            );
        }
    }

    /// 启动提醒弹窗。放在每帧最后画，切页面也跑不掉
    pub fn render_popup(
        &mut self,
        ctx: &egui::Context,
        config: &mut SmpConfig,
        _toast: &mut ToastManager,
    ) {
        if !self.popup_open {
            return;
        }

        // 先按开窗时定下的 id 取快照，别在渲染过程中回头碰 self.board / config
        let items: Vec<Notice> = match &self.board {
            Some(board) => self
                .popup_ids
                .iter()
                .filter_map(|id| board.notices.iter().find(|n| &n.id == id).cloned())
                .collect(),
            None => Vec::new(),
        };
        if items.is_empty() {
            self.popup_open = false;
            return;
        }

        let mut open = true;
        let mut dismiss = false;
        {
            let cache = &mut self.cache;
            egui::Window::new("公告")
                .id(egui::Id::new("simplelogin_notice_popup"))
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .collapsible(false)
                .resizable(true)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.set_width(470.0);
                    egui::ScrollArea::vertical()
                        .max_height(400.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (idx, item) in items.iter().enumerate() {
                                if idx > 0 {
                                    ui.add_space(10.0);
                                    ui.separator();
                                    ui.add_space(10.0);
                                }
                                notice_header(ui, item);
                                ui.add_space(4.0);
                                notice_body(ui, item, cache);
                            }
                        });
                    ui.add_space(8.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if gh::primary_button(ui, "我知道了").clicked() {
                            dismiss = true;
                        }
                        gh::muted(ui, "关闭后这些公告不会再弹，随时能在「公告」页里翻回去看");
                    });
                });
        }

        if dismiss || !open {
            for item in &items {
                notice::mark_read(&mut config.read_notices, &item.id);
            }
            if let Err(e) = save_config(config) {
                tracing::warn!("保存公告已读记录失败: {e}");
            }
            self.popup_open = false;
        }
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
            .checkbox(&mut popup, "启动时弹出新公告")
            .on_hover_text("关掉后只保留导航上的未读圆点和这里的红点，不再弹窗")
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
                for item in &board.notices {
                    let is_unread = !notice::is_read(&config.read_notices, &item.id);
                    notice_card(ui, item, is_unread, &mut self.closed, cache);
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

/// 一条公告的卡片，标题可点开/收起
fn notice_card(
    ui: &mut egui::Ui,
    item: &Notice,
    unread: bool,
    closed: &mut HashSet<String>,
    cache: &mut egui_commonmark::CommonMarkCache,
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
        }
        let _ = response.on_hover_text(if open { "点击收起" } else { "点击展开" });

        if open && !item.body.trim().is_empty() {
            ui.add_space(6.0);
            notice_body(ui, item, cache);
        }

        if open {
            if let Some(link) = &item.link {
                ui.add_space(6.0);
                if gh::link(ui, item.link_text.clone()).clicked() {
                    if let Err(e) = open::that(link) {
                        tracing::warn!("打开公告链接失败: {e}");
                    }
                }
            }
        }
    });
}

/// 弹窗里的标题行（没有卡片外框）
fn notice_header(ui: &mut egui::Ui, item: &Notice) {
    let p = gh::colors(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(item.level.label())
                .size(10.0)
                .monospace()
                .color(level_color(item.level, &p)),
        );
        ui.label(egui::RichText::new(&item.title).size(13.5).color(p.ink));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(time_text(item.time))
                    .size(10.0)
                    .color(p.ink_muted),
            );
        });
    });
}

/// 正文 + 链接，页面和弹窗共用
fn notice_body(ui: &mut egui::Ui, item: &Notice, cache: &mut egui_commonmark::CommonMarkCache) {
    if !item.body.trim().is_empty() {
        egui_commonmark::CommonMarkViewer::new().show(ui, cache, item.body.as_str());
    }
    if let Some(link) = &item.link {
        if gh::link(ui, item.link_text.clone()).clicked() {
            if let Err(e) = open::that(link) {
                tracing::warn!("打开公告链接失败: {e}");
            }
        }
    }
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
