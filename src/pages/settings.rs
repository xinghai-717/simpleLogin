use std::path::PathBuf;
use eframe::egui;
use tracing::error;
use simple_login::license::{self, LicenseState};
use simple_login::mode;
use simple_login::smp::{save_config, SmpConfig};
use crate::autostart;
use crate::theme::AppTheme;
use crate::widgets::{ToastLevel, ToastManager};

/// 高级栏里这一帧发生的操作，等界面画完再统一执行，
/// 免得在闭包里同时借用 self 和配置
enum AdvancedAction {
    ToggleDebug(bool),
    ImportFile(PathBuf),
    ImportText(String),
    RemoveLicense,
}

pub struct SettingsPage {
    autostart_enabled: bool,
    minimize_on_autostart: bool,
    auto_login_enabled: bool,
    /// 授权文件状态，导入/移除后就地刷新
    license: LicenseState,
    /// 粘贴导入用
    paste_text: String,
    /// 最近一次导入失败的原因
    import_error: Option<String>,
    /// 「高级」里的内容是否展开，默认收起来
    advanced_open: bool,
}

impl SettingsPage {
    pub fn new(auto_login_enabled: bool, minimize_on_autostart: bool) -> Self {
        Self {
            autostart_enabled: autostart::is_autostart_enabled().unwrap_or(false),
            minimize_on_autostart,
            auto_login_enabled,
            license: license::load(),
            paste_text: String::new(),
            import_error: None,
            advanced_open: false,
        }
    }
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        app_theme: &mut AppTheme,
        memory: &Option<u64>,
        toast_manager: &mut ToastManager,
        smp_config: &mut SmpConfig,
    ) {
        let mb = memory
            .map(|b| format!("{:.1} MB", b as f64 / 1024.0 /1024.0))
            .unwrap_or_else(|| "N/A".to_string());

        ui.add(
            egui::Label::new(egui::RichText::new("设置").heading()).selectable(false),
        );
        // 主题选择
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("主题:");
            egui::ComboBox::from_id_salt("theme_combo")
                .selected_text(theme_label(*app_theme))
                .show_ui(ui, |ui| {
                    ui.selectable_value(app_theme, AppTheme::System, "跟随系统");
                    ui.selectable_value(app_theme, AppTheme::Light, "亮色");
                    ui.selectable_value(app_theme, AppTheme::Dark, "暗色");
                });
        });

        if ui.checkbox(&mut self.autostart_enabled, "开机时自动打开").changed() {
            let result = if self.autostart_enabled {
                autostart::enable_autostart()
            } else {
                autostart::disable_autostart()
            };

            match result {
                Ok(_) => {
                    let msg = if self.autostart_enabled { "已开启开机自启" } else { "已关闭开机自启" };
                    toast_manager.push(ToastLevel::Success, msg);
                }
                Err(e) => {
                    let error_msg = format!("设置开机自启失败: {}", e);
                    toast_manager.push(ToastLevel::Error, error_msg);

                    // 如果操作失败，将 UI 状态恢复，防止界面与实际状态不符
                    self.autostart_enabled = !self.autostart_enabled;
                }
            }
        }

        // 开机自启的子选项：只有开了自启才有意义
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.add_enabled_ui(self.autostart_enabled, |ui| {
                if ui
                    .checkbox(&mut self.minimize_on_autostart, "开机自启动时最小化到托盘")
                    .changed()
                {
                    smp_config.minimize_on_autostart = self.minimize_on_autostart;
                    match save_config(smp_config) {
                        Ok(_) => {
                            let msg = if self.minimize_on_autostart {
                                "开机自启将最小化到托盘"
                            } else {
                                "开机自启将正常显示窗口"
                            };
                            toast_manager.push(ToastLevel::Success, msg);
                        }
                        Err(e) => {
                            toast_manager.push(ToastLevel::Error, "保存设置失败");
                            self.minimize_on_autostart = !self.minimize_on_autostart;
                            error!("自启动托盘选项保存失败: {}", e);
                        }
                    }
                }
            });
        });

        if ui.checkbox(&mut self.auto_login_enabled, "状态守护").changed() {
            smp_config.auto_login = self.auto_login_enabled;
            match save_config(smp_config) {
                Ok(_) => {
                    toast_manager.push(ToastLevel::Success, if self.auto_login_enabled { "状态守护开启成功" } else { "状态守护关闭成功" })
                }
                Err(e) => {
                    toast_manager.push(ToastLevel::Error,if self.auto_login_enabled { "状态守护开启失败" } else { "状态守护关闭失败" });
                    self.auto_login_enabled = !self.auto_login_enabled;
                    error!("守护状态保存失败: {}", e)
                }
            }
        }

        ui.horizontal(|ui| {
            ui.label("内存监控间隔:");

            // 把毫秒转换为秒
            let mut mem_secs = smp_config.memory_refresh_interval_ms as f32 / 1000.0;

            let slider = egui::Slider::new(&mut mem_secs, 0.5..=10.0)
                .step_by(0.5)
                .suffix(" 秒")
                .logarithmic(true);

            if ui.add(slider).changed() {
                smp_config.memory_refresh_interval_ms = (mem_secs * 1000.0) as u64;
                let _ = save_config(smp_config);
            }
        });

        ui.horizontal(|ui| {
            ui.label("网络检测间隔:");

            let mut net_secs = smp_config.network_refresh_interval_ms as f32 / 1000.0;

            let slider = egui::Slider::new(&mut net_secs, 1.0..=60.0)
                .step_by(1.0)
                .suffix(" 秒");

            if ui.add(slider).changed() {
                smp_config.network_refresh_interval_ms = (net_secs * 1000.0) as u64;
                let _ = save_config(smp_config);
            }
        });

        ui.separator();
        self.advanced_section(ui, smp_config, toast_manager);

        ui.separator();
        ui.label(format!("内存占用: {mb}"));
    }

    /// 高级：运行模式切换 + 调试授权
    fn advanced_section(
        &mut self,
        ui: &mut egui::Ui,
        smp_config: &mut SmpConfig,
        toast_manager: &mut ToastManager,
    ) {
        let mut action: Option<AdvancedAction> = None;

        ui.add(egui::Label::new(egui::RichText::new("高级").strong()));
        ui.checkbox(&mut self.advanced_open, "启用高级选项");
        if !self.advanced_open {
            return;
        }
        ui.add_space(2.0);

        // --- 运行模式 ---
        let debug = mode::is_debug();
        let can_switch = mode::can_switch();
        ui.horizontal(|ui| {
            ui.label("运行模式:");
            let color = if debug {
                egui::Color32::from_rgb(243, 156, 18)
            } else {
                ui.visuals().weak_text_color()
            };
            ui.label(egui::RichText::new(mode::label(debug)).color(color).strong());
            if !can_switch {
                ui.label(
                    egui::RichText::new("（当前版本需要授权才能切到调试）")
                        .small()
                        .weak(),
                );
            }
        });

        let mut want_debug = debug;
        let toggle = ui
            .add_enabled(can_switch, egui::Checkbox::new(&mut want_debug, "启用调试模式"))
            .on_hover_text("调试模式会记录 DEBUG 级日志，并在联网状态下允许修改账号设置");
        if toggle.changed() {
            action = Some(AdvancedAction::ToggleDebug(want_debug));
        }

        if debug {
            ui.label(
                egui::RichText::new("调试模式已开启：日志页会显示 DEBUG 记录")
                    .small()
                    .color(egui::Color32::from_rgb(243, 156, 18)),
            );
        }

        ui.add_space(6.0);

        // --- 授权信息 ---
        match &self.license {
            LicenseState::Missing => {
                ui.label(egui::RichText::new("尚未导入调试授权").weak());
            }
            LicenseState::Valid(claims) => {
                egui::Grid::new("license_info_grid")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("授权等级:");
                        ui.label(
                            egui::RichText::new(claims.level_label())
                                .strong()
                                .color(egui::Color32::from_rgb(52, 152, 219)),
                        );
                        ui.end_row();

                        ui.label("授权人:");
                        ui.label(claims.issuer.as_str());
                        ui.end_row();

                        ui.label("被授权人:");
                        ui.label(claims.licensee.as_str());
                        ui.end_row();

                        if !claims.note.is_empty() {
                            ui.label("授权信息:");
                            ui.label(claims.note.as_str());
                            ui.end_row();
                        }

                        ui.label("有效期:");
                        let text = match claims.exp {
                            None => "永久".to_string(),
                            Some(exp) => match claims.remaining_days() {
                                Some(days) => {
                                    format!("{} 到期（还剩 {} 天）", license::format_time(exp), days)
                                }
                                None => license::format_time(exp),
                            },
                        };
                        ui.label(text);
                        ui.end_row();
                    });
            }
            LicenseState::Expired(claims) => {
                let exp = claims.exp.map(license::format_time).unwrap_or_default();
                ui.colored_label(
                    egui::Color32::from_rgb(231, 76, 60),
                    format!("授权已于 {exp} 到期，调试模式已失效"),
                );
            }
            LicenseState::Invalid(reason) => {
                ui.colored_label(
                    egui::Color32::from_rgb(231, 76, 60),
                    format!("授权文件无效: {reason}"),
                );
            }
        }

        if let Some(err) = &self.import_error {
            ui.colored_label(egui::Color32::from_rgb(231, 76, 60), err);
        }

        // --- 导入 / 移除 ---
        ui.horizontal(|ui| {
            if ui
                .button("导入授权文件…")
                .on_hover_text("选择 license.key，或直接把文件拖到窗口里")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("授权文件", &["key", "lic", "txt"])
                    .pick_file()
                {
                    action = Some(AdvancedAction::ImportFile(path));
                }
            }

            if !matches!(self.license, LicenseState::Missing) && ui.button("移除授权").clicked() {
                action = Some(AdvancedAction::RemoveLicense);
            }

            if ui
                .button("打开授权目录")
                .on_hover_text(license::data_dir().display().to_string())
                .clicked()
            {
                let _ = std::fs::create_dir_all(license::data_dir());
                let _ = open::that(license::data_dir());
            }
        });

        // 粘贴导入：授权就是一行文本，从聊天窗口里复制过来最省事
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 60.0).max(120.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.paste_text)
                    .hint_text("或把授权内容粘贴到这里")
                    .desired_width(width),
            );
            let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (submitted || ui.button("导入").clicked()) && !self.paste_text.trim().is_empty() {
                action = Some(AdvancedAction::ImportText(self.paste_text.clone()));
            }
        });

        // 直接把文件拖进窗口也能导入
        if let Some(path) = ui
            .ctx()
            .input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
        {
            action = Some(AdvancedAction::ImportFile(path));
        }

        match action {
            None => {}
            Some(AdvancedAction::ToggleDebug(on)) => {
                if mode::set_debug(on) {
                    smp_config.debug_mode = Some(on);
                    if let Err(e) = save_config(smp_config) {
                        error!("保存运行模式失败: {}", e);
                        toast_manager.push(ToastLevel::Error, "保存设置失败");
                    } else {
                        tracing::info!("运行模式切换为{}", mode::label(on));
                        toast_manager.push(
                            ToastLevel::Success,
                            if on { "已切换到调试模式" } else { "已切换到发布模式" },
                        );
                    }
                } else {
                    toast_manager.push(
                        ToastLevel::Error,
                        "没有有效的调试授权，无法开启调试模式",
                    );
                }
            }
            Some(AdvancedAction::ImportFile(path)) => match std::fs::read_to_string(&path) {
                Ok(text) => self.apply_import(&text, smp_config, toast_manager),
                Err(e) => {
                    let msg = format!("读取授权文件失败: {e}");
                    self.import_error = Some(msg.clone());
                    toast_manager.push(ToastLevel::Error, msg);
                }
            },
            Some(AdvancedAction::ImportText(text)) => {
                self.apply_import(&text, smp_config, toast_manager)
            }
            Some(AdvancedAction::RemoveLicense) => match license::remove() {
                Ok(_) => {
                    self.license = LicenseState::Missing;
                    mode::set_licensed(false);
                    // release 包移除授权后就该回到发布模式；debug 包留着当前选择
                    if !mode::build_is_debug() {
                        mode::set_debug(false);
                        smp_config.debug_mode = Some(false);
                        let _ = save_config(smp_config);
                    }
                    tracing::info!("已移除调试授权");
                    toast_manager.push(ToastLevel::Success, "已移除授权");
                }
                Err(e) => {
                    let msg = format!("移除授权失败: {e}");
                    self.import_error = Some(msg.clone());
                    toast_manager.push(ToastLevel::Error, msg);
                }
            },
        }
    }

    fn apply_import(
        &mut self,
        text: &str,
        smp_config: &mut SmpConfig,
        toast_manager: &mut ToastManager,
    ) {
        match license::import_text(text) {
            Ok(claims) => {
                self.license = license::state_from_text(text);
                self.paste_text.clear();
                self.import_error = None;
                mode::set_licensed(true);
                tracing::info!(
                    "导入调试授权成功：等级 {}，授权人 {}，被授权人 {}，到期 {}",
                    claims.level_label(),
                    claims.issuer,
                    claims.licensee,
                    claims.exp.map(license::format_time).unwrap_or_else(|| "永久".to_string())
                );
                toast_manager.push(
                    ToastLevel::Success,
                    format!(
                        "授权导入成功，等级 {}，授权人: {}",
                        claims.level_label(),
                        claims.issuer
                    ),
                );

                // 之前选了调试模式的话，授权到位后直接生效
                if smp_config.debug_mode == Some(true) && mode::set_debug(true) {
                    toast_manager.push(ToastLevel::Info, "已按之前的设置切到调试模式");
                }
            }
            Err(e) => {
                self.import_error = Some(e.clone());
                tracing::warn!("导入调试授权失败: {}", e);
                toast_manager.push(ToastLevel::Error, format!("授权导入失败: {e}"));
            }
        }
    }
}

fn theme_label(t: AppTheme) -> &'static str {
    match t {
        AppTheme::System => "跟随系统",
        AppTheme::Light => "亮色",
        AppTheme::Dark => "暗色",
    }
}