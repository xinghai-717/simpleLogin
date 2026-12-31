use eframe::egui::{self, Color32, FontId, TextFormat};
use crate::logger::{self, LogBuffer, LogLevel};

#[derive(Default)]
pub struct LogPage {
    /// 只看 WARN / ERROR
    only_important: bool,
    /// 上次打开日志目录的结果（失败时提示一下，别静默）
    open_error: Option<String>,
}

impl LogPage {
    pub fn ui(&mut self, ui: &mut egui::Ui, log_buffer: &LogBuffer) {
        ui.horizontal(|ui| {
            crate::theme::gh::eyebrow(ui, "logs");
            crate::theme::gh::title(ui, "运行日志");

            if ui.button("打开日志目录").on_hover_text("在资源管理器里打开日志文件所在目录").clicked() {
                let dir = logger::log_dir();
                if let Err(e) = open::that(&dir) {
                    self.open_error = Some(format!("打开目录失败: {e}"));
                } else {
                    self.open_error = None;
                }
            }

            ui.checkbox(&mut self.only_important, "只看警告和错误");

            // 右侧操作按钮
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("清空").clicked() {
                    if let Ok(mut store) = log_buffer.lock() {
                        store.clear();
                    }
                }
                if ui.button("复制全部").clicked() {
                    if let Ok(store) = log_buffer.lock() {
                        let text = store
                            .iter()
                            .map(|l| l.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        // 复制时需要去除 ANSI 转义码，否则粘贴出来是乱码
                        let clean_text = logger::strip_ansi(&text);
                        ui.ctx().copy_text(clean_text);
                    }
                }
            });
        });

        if let Some(err) = &self.open_error {
            ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, err);
        }

        // 取出快照，避免渲染期间一直持锁
        let (lines, dropped) = {
            let Ok(store) = log_buffer.lock() else {
                ui.label("日志缓冲被占用，稍后再看");
                return;
            };
            let lines: Vec<(String, LogLevel)> = store
                .iter()
                .filter(|l| !self.only_important || l.level.important())
                .map(|l| (l.text.clone(), l.level))
                .collect();
            (lines, store.dropped())
        };

        if dropped > 0 {
            ui.label(
                egui::RichText::new(format!("已丢弃 {dropped} 条较早的普通日志（警告和错误会保留）"))
                    .small()
                    .weak(),
            );
        }
        ui.separator();

        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                let font_id = FontId::monospace(12.0);
                // 显式指定行高，把默认的行间空隙压下来（中文字体会把行撑得很高）
                let line_height = 14.0;
                // 留出 12px 给右侧滚动条，避免最后一列字被压住
                let wrap_width = (ui.available_width() - 12.0).max(120.0);

                // 连续重复的行折成一条，右侧标 ×N，避免重试循环把界面刷满
                self.render_lines(ui, &lines, &font_id, line_height, wrap_width);
            });
    }

    /// 逐行渲染，连续完全相同的日志合成一条并标注次数
    fn render_lines(
        &self,
        ui: &mut egui::Ui,
        lines: &[(String, LogLevel)],
        font_id: &FontId,
        line_height: f32,
        wrap_width: f32,
    ) {
        let mut i = 0;
        while i < lines.len() {
            let (text, _) = &lines[i];
            let key = logger::message_part(text);
            let mut count = 1;
            while i + count < lines.len() && logger::message_part(&lines[i + count].0) == key {
                count += 1;
            }
            draw_line(ui, font_id, line_height, wrap_width, text, count);
            i += count;
        }
    }
}

fn draw_line(
    ui: &mut egui::Ui,
    font_id: &FontId,
    line_height: f32,
    wrap_width: f32,
    line: &str,
    count: usize,
) {
    let line = line.trim_end_matches(['\n', '\r']);
    if line.is_empty() {
        return;
    }

    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping {
        max_width: wrap_width,
        max_rows: usize::MAX,
        // 长 URL / 长串没有空格，允许任意位置断行
        break_anywhere: true,
        overflow_character: None,
    };
    ansi_to_layout_job(line, &mut job, font_id, ui.visuals().text_color(), line_height);
    if count > 1 {
        job.append(
            &format!("  ×{count}"),
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color: crate::theme::gh::colors(ui.ctx()).ink_muted,
                line_height: Some(line_height),
                ..Default::default()
            },
        );
    }
    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
}

/// 简易 ANSI 转 LayoutJob 解析器
fn ansi_to_layout_job(
    text: &str,
    job: &mut egui::text::LayoutJob,
    font_id: &FontId,
    default_color: Color32,
    line_height: f32,
) {
    let mut current_color = default_color;
    let mut current_text = String::new();
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // 遇到转义符，先把之前的文本写进 Job
            if !current_text.is_empty() {
                job.append(
                    &current_text,
                    0.0,
                    TextFormat {
                        font_id: font_id.clone(),
                        color: current_color,
                        line_height: Some(line_height),
                        ..Default::default()
                    },
                );
                current_text.clear();
            }

            // 解析 ANSI 序列 \x1b[...m
            if chars.peek() == Some(&'[') {
                chars.next(); // 消耗 '['
                let mut code = String::new();
                for cc in chars.by_ref() {
                    if cc == 'm' {
                        break;
                    }
                    code.push(cc);
                }

                // 简单的颜色映射
                current_color = match code.as_str() {
                    "30" => Color32::DARK_GRAY,
                    "31" => Color32::from_rgb(231, 76, 60),  // 红 (Error)
                    "32" => Color32::from_rgb(46, 204, 113), // 绿 (Success)
                    "33" => Color32::from_rgb(243, 156, 18), // 黄 (Warn)
                    "34" => Color32::from_rgb(52, 152, 219), // 蓝
                    "35" => Color32::from_rgb(155, 89, 182), // 紫
                    "36" => Color32::from_rgb(26, 188, 156), // 青
                    "0" | "" => default_color,               // 重置
                    _ => current_color,                      // 其他代码忽略
                };
            }
        } else {
            // 普通字符，直接收集
            current_text.push(c);
        }
    }

    // 把最后一段文本写进去
    if !current_text.is_empty() {
        job.append(
            &current_text,
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color: current_color,
                line_height: Some(line_height),
                ..Default::default()
            },
        );
    }
}