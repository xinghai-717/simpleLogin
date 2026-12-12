//! 启动动画：窗口亮起来先放 1.8 秒过场，整屏就是一块内容——产品名、进度条、
//! 副标题、版本号，居中显示，最后淡出进主界面。

use eframe::egui;
use std::time::{Duration, Instant};

/// 过场总时长
const DURATION: f32 = 1.8;
/// 最后这段时间淡出，避免突然切走
const FADE_FROM: f32 = 0.82;

pub struct Splash {
    start: Instant,
}

impl Splash {
    pub fn new() -> Self {
        Self { start: Instant::now() }
    }

    /// 画一帧过场。返回 false 表示放完了，可以进主界面。
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.start.elapsed().as_secs_f32() / DURATION;
        if t >= 1.0 {
            return false;
        }

        // 进度条先快后慢，收尾不显得拖沓
        let progress = 1.0 - (1.0 - t).powi(3);
        let alpha = if t > FADE_FROM {
            ((1.0 - t) / (1.0 - FADE_FROM)).clamp(0.0, 1.0)
        } else {
            1.0
        };

        let visuals = ui.visuals().clone();
        let accent = visuals.selection.bg_fill;
        let bar_bg = visuals.widgets.inactive.bg_fill;
        let title_color = visuals.strong_text_color();
        let sub_color = visuals.weak_text_color();

        ui.set_opacity(alpha);

        // 整块内容在窗口正中
        let full = ui.max_rect();
        ui.add_space((full.height() - 128.0) * 0.5);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("simplelogin")
                    .size(11.0)
                    .color(sub_color),
            );
            ui.add_space(1.0);
            ui.label(
                egui::RichText::new("简单登录")
                    .size(26.0)
                    .strong()
                    .color(title_color),
            );

            ui.add_space(20.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(260.0, 6.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 3.0, bar_bg);
            if progress > 0.0 {
                let mut filled = rect;
                filled.set_width(rect.width() * progress);
                painter.rect_filled(filled, 3.0, accent);
            }

            ui.add_space(16.0);
            ui.label(
                egui::RichText::new("让网络认证更简单")
                    .size(13.0)
                    .color(sub_color),
            );

            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .size(11.0)
                    .color(bar_bg),
            );
        });

        // 过场要连着放，不能等主循环那套 100ms 节流
        ui.ctx().request_repaint();
        true
    }
}

impl Default for Splash {
    fn default() -> Self {
        Self::new()
    }
}