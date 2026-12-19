use std::path::PathBuf;
use eframe::egui;
use tracing::error;
use simple_login::banlist::{self, BanCheck};
use simple_login::license::{self, Level, LicenseState};
use simple_login::mode;
use simple_login::smp::{save_config, SmpConfig};
use crate::autostart;
use crate::admin::AdminState;
use crate::pages::admin_overlay;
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
    /// 静态认证链接的输入缓冲，失焦/回车时才落盘
    auth_url_text: String,
    /// 自动更新开关（要 L3 授权才能改）
    auto_update: bool,
    /// 授权信息里「证书链」是否展开，默认收起
    chain_open: bool,
    /// 黑名单没校验成功时的说明
    ban_note: Option<String>,
    /// 黑名单快照（启动与导入后刷新，渲染时不读盘）
    ban: Option<simple_login::certchain::BanList>,
}

impl SettingsPage {
    pub fn new(config: &SmpConfig) -> Self {
        Self {
            autostart_enabled: autostart::is_autostart_enabled().unwrap_or(false),
            minimize_on_autostart: config.minimize_on_autostart,
            auto_login_enabled: config.auto_login,
            license: license::load(),
            paste_text: String::new(),
            import_error: None,
            advanced_open: false,
            auth_url_text: config.auth_url.clone().unwrap_or_default(),
            auto_update: config.auto_update,
            chain_open: false,
            ban_note: None,
            ban: simple_login::banlist::cached_any(),
        }
    }
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        app_theme: &mut AppTheme,
        memory: &Option<u64>,
        toast_manager: &mut ToastManager,
        smp_config: &mut SmpConfig,
        admin: &mut AdminState,
        env_restricted: bool,
    ) {
        // 高级展开后一屏放不下，整页可以滚
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.content(
                    ui,
                    app_theme,
                    memory,
                    toast_manager,
                    smp_config,
                    admin,
                    env_restricted,
                );
            });
    }

    fn content(
        &mut self,
        ui: &mut egui::Ui,
        app_theme: &mut AppTheme,
        memory: &Option<u64>,
        toast_manager: &mut ToastManager,
        smp_config: &mut SmpConfig,
        admin: &mut AdminState,
        env_restricted: bool,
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

        if env_restricted {
            ui.label(
                egui::RichText::new("当前环境异常，以下设置暂时锁定")
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }

        // 状态守护依赖真实的网络状态，环境异常时一并锁住；
        // 静态认证链接是恢复正常模式的后门，必须一直可填。
        ui.add_enabled_ui(!env_restricted, |ui| {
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
        });

        self.auth_url_section(ui, smp_config, toast_manager);

        // 两个刷新间隔只影响监控节奏，在异常环境里没有意义，一起锁住
        ui.add_enabled_ui(!env_restricted, |ui| {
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
        });

        ui.separator();
        self.admin_section(ui, admin, toast_manager);

        ui.separator();
        self.advanced_section(ui, smp_config, toast_manager, admin);

        ui.separator();
        ui.label(format!("内存占用: {mb}"));
    }

    /// 安全 → 管理员：注册 / 登录 / 更改账户
    ///
    /// 注册不校验授权：本地给自己设一道锁，不该由证书发许可。
    /// 登录和更改必须掌握当前账户密码（或凭授权文件登录）。
    fn admin_section(
        &mut self,
        ui: &mut egui::Ui,
        admin: &mut AdminState,
        toast_manager: &mut ToastManager,
    ) {
        // 「安全」是板块名，比正文大一点、颜色跟页头「设置」一致，但压不过它的字号
        section_title(ui, "安全", 16.0, ui.visuals().text_color());
        ui.separator();
        section_title(ui, "管理员", 14.0, ui.visuals().weak_text_color());

        ui.horizontal(|ui| {
            if !admin.has_accounts() {
                // 还没注册过：只留注册入口，注册完这个按钮就消失。
                // 注册不再要授权——本地给自己设一道锁，不该由证书来发许可。
                if ui
                    .add(egui::Button::new("注册管理员账户").min_size(egui::vec2(0.0, 24.0)))
                    .on_hover_text("注册后启动软件需要先登录，防止别人随意改动设置")
                    .clicked()
                {
                    admin.open_register(toast_manager);
                }
            } else {
                // 已经有账户了：登录了就换成退出，没登录才显示登录
                if admin.authenticated() {
                    if ui.button("退出登录").clicked() {
                        admin.logout();
                    }
                } else if ui.button("登录管理员账户").clicked() {
                    admin.open_login();
                }
                // 改自己密码不该要 L3：只要是登录状态就允许
                if admin.authenticated() && ui.button("更改管理员账户").clicked() {
                    admin.open_change(None);
                }
            }
        });

        if admin.has_accounts() || admin.authenticated() {
            let status = if admin.license_session() {
                match admin.license_session_level() {
                    Some(Level::L3Owner) => {
                        "当前管理员:授权登录（L3-Owner，本次会话有效，退出或关闭后失效）".to_string()
                    }
                    Some(Level::L2Admin) => format!(
                        "当前管理员:授权登录（L2-Admin，闲置 {} 秒后重新锁定）",
                        admin.timeout_secs
                    ),
                    _ => "当前管理员:授权登录（仅本次会话有效）".to_string(),
                }
            } else {
                match &admin.active_user {
                    Some(user) => format!("当前管理员:{user}"),
                    None => "当前未登录管理员账户".to_string(),
                }
            };
            ui.label(egui::RichText::new(status).small().weak());
            if let Some(note) = &admin.license_login_note {
                ui.label(egui::RichText::new(note.as_str()).small().weak());
            }
        } else {
            ui.label(
                egui::RichText::new("尚未注册管理员账户")
                    .small()
                    .weak(),
            );
            ui.label(
                egui::RichText::new("注册一个管理员账户，之后启动软件需要先登录，防止别人改动设置")
                    .small()
                    .weak(),
            );
        }

        ui.label(
            egui::RichText::new("Tip:如果忘记了管理员账户密码,请联系软件管理员.")
                .small()
                .weak(),
        );
    }

    /// 当前授权是不是 L3-Owner（维护者）
    /// 当前导入的授权是不是 L3-Owner（环境检测的强制放行要用）
    pub fn is_l3(&self) -> bool {
        matches!(&self.license, LicenseState::Valid(c) if c.level() == Level::L3Owner)
    }

    /// 静态认证链接：填了就走这条地址认证，不再去撞探针（优先级最高）
    fn auth_url_section(
        &mut self,
        ui: &mut egui::Ui,
        smp_config: &mut SmpConfig,
        toast_manager: &mut ToastManager,
    ) {
        let mut persist = false;

        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.add(egui::Label::new("静态认证链接:").selectable(false));
            let width = (ui.available_width() - 4.0).max(120.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.auth_url_text)
                    .hint_text("留空则按正常优先级认证")
                    .desired_width(width),
            );
            if edit.lost_focus() {
                persist = true;
            }
        });

        // 只有内容真的变了才写盘、才弹提示：
        // 点一下输入框又点空白处（内容没动）不该刷一句「已清空」，
        // 顺便也挡住 egui 一趟多帧布局导致的重复提示。
        if persist {
            let text = self.auth_url_text.trim().to_string();
            let next = if text.is_empty() { None } else { Some(text) };
            if next != smp_config.auth_url {
                smp_config.auth_url = next;
                self.auth_url_text = smp_config.auth_url.clone().unwrap_or_default();
                match save_config(smp_config) {
                    Ok(_) => {
                        let (msg, log) = match &smp_config.auth_url {
                            Some(_) => ("已保存静态认证链接，登录时将优先使用", "已更新"),
                            None => ("已清空静态认证链接，恢复自动获取", "已清空"),
                        };
                        tracing::info!("静态认证链接{}", log);
                        toast_manager.push(ToastLevel::Success, msg);
                    }
                    Err(e) => {
                        error!("静态认证链接保存失败: {}", e);
                        toast_manager.push(ToastLevel::Error, "静态认证链接保存失败");
                    }
                }
            }
        }

        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(
                egui::RichText::new(
                    "Tip:如果软件无法进行认证操作，则您可以尝试在浏览器中手动获取认证链接，并输入到「静态认证链接」输入框中",
                )
                .small()
                .weak(),
            );
        });
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(
                egui::RichText::new("警告:此认证链接仅限于本次网络连接和本台设备，切勿用于其他设备!!!")
                    .small()
                    .color(egui::Color32::from_rgb(214, 122, 22)),
            );
        });
    }

    /// 高级：运行模式切换 + 调试授权
    fn advanced_section(
        &mut self,
        ui: &mut egui::Ui,
        smp_config: &mut SmpConfig,
        toast_manager: &mut ToastManager,
        admin: &mut AdminState,
    ) {
        let mut action: Option<AdvancedAction> = None;

        section_title(ui, "高级", 16.0, ui.visuals().text_color());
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

        // --- 自动更新（只有 L3-Owner 授权能改）---
        let is_l3 = matches!(&self.license, LicenseState::Valid(c) if c.level() == Level::L3Owner);
        let mut auto_update = self.auto_update;
        let auto_resp = ui
            .add_enabled(is_l3, egui::Checkbox::new(&mut auto_update, "自动更新"))
            .on_hover_text("勾选：发现新版本后自动后台下载并安装；取消：只提示有新版本，不下载");
        if auto_resp.changed() {
            self.auto_update = auto_update;
            smp_config.auto_update = auto_update;
            match save_config(smp_config) {
                Ok(_) => {
                    tracing::info!("自动更新已{}", if auto_update { "开启" } else { "关闭" });
                    toast_manager.push(
                        ToastLevel::Success,
                        if auto_update {
                            "已开启自动更新"
                        } else {
                            "已关闭自动更新，之后只在发现新版本时提示"
                        },
                    );
                }
                Err(e) => {
                    error!("自动更新开关保存失败: {}", e);
                    self.auto_update = !auto_update;
                    smp_config.auto_update = self.auto_update;
                    toast_manager.push(ToastLevel::Error, "保存设置失败");
                }
            }
        }
        if !is_l3 {
            ui.label(
                egui::RichText::new("自动更新需要 L3-Owner 授权才能修改：导入上级授权后可调")
                    .small()
                    .weak(),
            );
        }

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

        // --- 管理员账户（只有 L3-Owner 授权才出现，L1/L2 一律不给）---
        if is_l3 {
            ui.add_space(6.0);
            admin_overlay::advanced_admin_controls(ui, admin, toast_manager);
        }

        ui.add_space(6.0);

        // --- 授权信息 ---
        match &self.license {
            LicenseState::Missing => {
                ui.label(egui::RichText::new("尚未导入调试授权").weak());
                ui.label(
                    egui::RichText::new("登录页选过的授权文件不会被导入，这里只显示主动导入的那一份")
                        .small()
                        .weak(),
                );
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

                chain_section(ui, &claims.chain, &mut self.chain_open, self.ban.as_ref());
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
        if let Some(note) = &self.ban_note {
            ui.label(egui::RichText::new(note).small().weak());
        }

        // 说清楚这份授权是哪来的，免得和登录页选授权文件混为一谈
        if self.license.is_licensed() {
            ui.label(
                egui::RichText::new("这份授权由「导入授权文件」写入，重启后仍在；登录页使用的授权文件不落盘")
                    .small()
                    .weak(),
            );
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

        // 粘贴导入：证书链是多行，这里必须用多行框，否则换行会被吞掉
        ui.add(
            egui::TextEdit::multiline(&mut self.paste_text)
                .hint_text("或把授权内容粘贴到这里（证书链有多行，整段贴进来）")
                .desired_rows(3)
                .desired_width(ui.available_width()),
        );
        if ui.button("导入").clicked() && !self.paste_text.trim().is_empty() {
            action = Some(AdvancedAction::ImportText(self.paste_text.clone()));
        }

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
        // 先验签并查云端黑名单：被拉黑的证书直接拒绝，不留任何痕迹
        match license::verify_text(text) {
            Ok(license) => match banlist::check_chain(&license.chain) {
                BanCheck::Clean => self.ban_note = None,
                BanCheck::Banned {
                    subject,
                    reason,
                    by_parent,
                } => {
                    let head = if by_parent {
                        "此证书的上级证书已被软件管理员拉黑,如您有疑问请联系软件管理员."
                    } else {
                        "您的证书已被软件管理员拉黑,如您有疑问请联系软件管理员."
                    };
                    let msg = format!("{head}（{subject}：{reason}）");
                    self.import_error = Some(msg.clone());
                    toast_manager.push(ToastLevel::Error, msg);
                    return;
                }
                BanCheck::Stale(msg) => {
                    self.import_error = Some(msg.clone());
                    toast_manager.push(ToastLevel::Error, msg);
                    return;
                }
                BanCheck::NeverFetched(msg) => self.ban_note = Some(msg),
            },
            Err(e) => {
                self.import_error = Some(e.clone());
                toast_manager.push(ToastLevel::Error, format!("导入失败: {e}"));
                return;
            }
        }

        match license::import_text(text) {
            Ok(claims) => {
                self.license = license::state_from_text(text);
                self.ban = banlist::cached_any();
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

/// 板块标题：字号比正文稍大（但不超过页头「设置」的 heading）。
/// 主板块（安全 / 高级）跟「设置」同色，子项（管理员）用弱文本灰压一级。
fn section_title(ui: &mut egui::Ui, text: &str, size: f32, color: egui::Color32) {
    ui.add(
        egui::Label::new(egui::RichText::new(text).size(size).color(color))
            .selectable(false),
    );
}

fn theme_label(t: AppTheme) -> &'static str {
    match t {
        AppTheme::System => "跟随系统",
        AppTheme::Light => "亮色",
        AppTheme::Dark => "暗色",
    }
}
/// 「证书链」折叠：根在上、逐级缩进，被拉黑的证书暗红加删除线
fn chain_section(
    ui: &mut egui::Ui,
    chain: &[simple_login::certchain::Cert],
    open: &mut bool,
    ban: Option<&simple_login::certchain::BanList>,
) {
    if chain.is_empty() {
        return;
    }

    let accent = egui::Color32::from_rgb(52, 152, 219);
    let arrow_text = if *open { "▾" } else { "▸" };
    let clicked = ui
        .horizontal(|ui| {
            let arrow = ui.add(
                egui::Label::new(egui::RichText::new(arrow_text).color(accent))
                    .sense(egui::Sense::click()),
            );
            let title = ui.add(egui::Label::new("证书链").sense(egui::Sense::click()));
            arrow.union(title)
        })
        .inner
        .clicked();
    if clicked {
        *open = !*open;
    }
    if !*open {
        return;
    }

    let banned_color = egui::Color32::from_rgb(170, 40, 40);
    ui.indent("cert_chain_tree", |ui| {
        // 链是叶在前根在后，展示要从根开始
        for (idx, cert) in chain.iter().rev().enumerate() {
            let prefix = if idx == 0 {
                String::new()
            } else {
                format!("{}└─ ", "   ".repeat(idx - 1))
            };
            let name = format!("{}{}", prefix, cert.payload.subject);

            match ban.and_then(|list| list.reason_for(cert)) {
                Some(reason) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(name)
                                .color(banned_color)
                                .strikethrough(),
                        );
                        ui.label(
                            egui::RichText::new(format!("(已拉黑)原因:{reason}"))
                                .small()
                                .color(banned_color),
                        );
                    });
                }
                None => {
                    let expire = cert
                        .payload
                        .exp
                        .map(license::format_time)
                        .unwrap_or_else(|| "永久".to_string());
                    ui.label(name).on_hover_text(format!(
                        "{} ｜ {} 到期",
                        cert.payload.level, expire
                    ));
                }
            }
        }
    });
}
