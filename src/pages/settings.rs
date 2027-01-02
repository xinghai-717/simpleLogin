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
use crate::theme::{AccentChoice, AccentPreset, AppTheme};
use crate::widgets::{ToastLevel, ToastManager};

/// 「证书链」展开进度：按真实时间插值，和帧率解耦。
///
/// 之前用每帧累加 dt 的写法，reactive 模式下 dt 会被夹到 0.1，
/// 两步就跳到终点（表现为只有第一次能看到过渡），所以改成记起止时间。
#[derive(Default)]
struct ExpandAnim {
    cur: f32,
    from: f32,
    target: f32,
    started: f64,
}

impl ExpandAnim {
    fn step(&mut self, ctx: &egui::Context, open: bool) -> f32 {
        const DURATION: f32 = 0.18;
        let target = if open { 1.0 } else { 0.0 };
        let now = ctx.input(|i| i.time);
        if (target - self.target).abs() > f32::EPSILON {
            self.from = self.cur;
            self.target = target;
            self.started = now;
        }
        let k = (((now - self.started) as f32) / DURATION).clamp(0.0, 1.0);
        self.cur = self.from + (self.target - self.from) * k;
        if k < 1.0 {
            ctx.request_repaint();
        }
        self.cur
    }
}

/// 高级栏里这一帧发生的操作，等界面画完再统一执行，
/// 免得在闭包里同时借用 self 和配置
enum AdvancedAction {
    ToggleDebug(bool),
    ToggleBypassCaptcha(bool),
    ImportFile(PathBuf),
    ImportText(String),
    RemoveLicense,
}

pub struct SettingsPage {
    autostart_enabled: bool,
    minimize_on_autostart: bool,
    /// 点最小化就收进托盘
    minimize_to_tray: bool,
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
    /// 检查更新间隔（分钟），跟着自动更新一起归 L3 管
    update_interval_minutes: u64,
    /// 局域网更新源输入缓冲，失焦时落盘
    lan_update_url: String,
    /// 授权信息里「证书链」是否展开，默认收起
    chain_open: bool,
    /// 证书链展开进度
    chain_anim: ExpandAnim,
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
            minimize_to_tray: config.minimize_to_tray,
            auto_login_enabled: config.auto_login,
            // 被拉黑的证书别显示成有效授权，按无效处理并写明原因
            license: match license::load() {
                state @ LicenseState::Valid(_) | state @ LicenseState::Expired(_) => {
                    match state.chain().and_then(simple_login::banlist::cached_hit) {
                        Some((subject, reason, by_parent)) => LicenseState::Invalid(
                            simple_login::banlist::banned_message(&subject, &reason, by_parent),
                        ),
                        None => state,
                    }
                }
                other => other,
            },
            paste_text: String::new(),
            import_error: None,
            advanced_open: false,
            auth_url_text: config.auth_url.clone().unwrap_or_default(),
            auto_update: config.auto_update,
            update_interval_minutes: config
                .update_interval_minutes
                .clamp(
                    simple_login::smp::MIN_UPDATE_INTERVAL_MINUTES,
                    simple_login::smp::MAX_UPDATE_INTERVAL_MINUTES,
                ),
            lan_update_url: config.lan_update_url.clone(),
            chain_open: false,
            chain_anim: ExpandAnim::default(),
            ban_note: None,
            ban: simple_login::banlist::cached_any(),
        }
    }
    /// 启动时云端黑名单同步完成后调用：重新判断当前授权有没有被拉黑。
    /// 返回被拉黑的说明（没命中就返回 None），调用方负责立刻按未授权处理。
    pub fn refresh_after_ban_sync(&mut self) -> Option<String> {
        self.ban = simple_login::banlist::cached_any();
        let state = license::load();
        let mut banned = None;
        self.license = match state {
            state @ (LicenseState::Valid(_) | LicenseState::Expired(_)) => {
                match state.chain().and_then(simple_login::banlist::cached_hit) {
                    Some((subject, reason, by_parent)) => {
                        let msg = simple_login::banlist::banned_message(&subject, &reason, by_parent);
                        banned = Some(msg.clone());
                        LicenseState::Invalid(msg)
                    }
                    None => state,
                }
            }
            other => other,
        };
        banned
    }

    /// 托盘菜单也能改这些开关，改完把本页的本地副本对齐，
    /// 免得同一个开关在托盘里是开、切回设置页还是关
    pub fn sync_from_config(&mut self, config: &SmpConfig) {
        self.autostart_enabled = autostart::is_autostart_enabled().unwrap_or(false);
        self.minimize_on_autostart = config.minimize_on_autostart;
        self.minimize_to_tray = config.minimize_to_tray;
        self.auto_login_enabled = config.auto_login;
        self.auto_update = config.auto_update;
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        app_theme: &mut AppTheme,
        accent: &mut AccentChoice,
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
                    accent,
                    memory,
                    toast_manager,
                    smp_config,
                    admin,
                    env_restricted,
                );
            });
    }

    /// 主题色：一排色块，最后一格是自定义取色
    fn accent_row(
        &self,
        ui: &mut egui::Ui,
        accent: &mut AccentChoice,
        toast_manager: &mut ToastManager,
    ) {
        let p = crate::theme::gh::colors(ui.ctx());
        ui.horizontal(|ui| {
            ui.label("主题色:");
            for preset in AccentPreset::ALL {
                let swatch = preset.base().unwrap_or_else(|| {
                    egui::Color32::from_rgb(accent.custom[0], accent.custom[1], accent.custom[2])
                });
                let selected = accent.preset == preset;
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                let painter = ui.painter();
                let radius = egui::CornerRadius::same(4);
                // 选中态用 2px 墨色外圈，未选中用 1px 细线，和规范的“层次靠细线”一致
                painter.rect_filled(rect, radius, if selected { p.ink } else { p.hairline });
                painter.rect_filled(
                    rect.shrink(if selected { 2.5 } else { 1.0 }),
                    egui::CornerRadius::same(3),
                    swatch,
                );
                let resp = resp.on_hover_text(format!(
                    "{}{}",
                    preset.label(),
                    if preset == AccentPreset::Custom { "（点右侧取色器调）" } else { "" }
                ));
                if resp.clicked() && accent.preset != preset {
                    accent.preset = preset;
                    toast_manager.push(
                        ToastLevel::Success,
                        format!("主题色已切换：{}", preset.label()),
                    );
                }
            }

            // 自定义：取色器直接嵌在色块后面，点它就算选自定义
            let mut rgb = accent.custom;
            let picked = egui::color_picker::color_edit_button_srgb(ui, &mut rgb)
                .on_hover_text("自定义主题色");
            if picked.changed() {
                accent.set_custom(rgb);
            }
            crate::theme::gh::muted(ui, accent.hex());
        });
    }

    fn content(
        &mut self,
        ui: &mut egui::Ui,
        app_theme: &mut AppTheme,
        accent: &mut AccentChoice,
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

        self.accent_row(ui, accent, toast_manager);

        // --- 最小化到托盘（#28）---
        if ui
            .checkbox(&mut self.minimize_to_tray, "最小化到托盘")
            .on_hover_text(
                "勾上之后点窗口的最小化按钮就直接收进托盘；取消勾选则最小化留在任务栏。\
                 关闭按钮（×）一律收进托盘，托盘图标常驻，退出软件请用托盘菜单里的「退出」",
            )
            .changed()
        {
            smp_config.minimize_to_tray = self.minimize_to_tray;
            match save_config(smp_config) {
                Ok(_) => {
                    let msg = if self.minimize_to_tray {
                        "已开启最小化到托盘"
                    } else {
                        "已关闭最小化到托盘"
                    };
                    toast_manager.push(ToastLevel::Success, msg);
                }
                Err(e) => {
                    toast_manager.push(ToastLevel::Error, "保存设置失败");
                    self.minimize_to_tray = !self.minimize_to_tray;
                    error!("最小化到托盘选项保存失败: {}", e);
                }
            }
        }

        // --- 便携模式（#38）：配置放软件目录还是系统 AppData ---
        let mut want_portable = simple_login::paths::portable();
        let portable_resp = ui
            .checkbox(
                &mut want_portable,
                "配置文件存储在软件目录（便携模式）",
            )
            .on_hover_text(format!(
                "勾上后授权、管理员账户、缓存、日志和 smp.toml 都会搬到软件所在目录，\
                 不再往系统数据目录写入；拷走整个文件夹即可在别的电脑上直接用。\n\
                 当前数据目录：{}\n便携目录：{}",
                simple_login::paths::data_dir().display(),
                simple_login::paths::app_dir().display()
            ));
        if portable_resp.changed() {
            match simple_login::paths::set_portable(want_portable) {
                Ok(moved) => {
                    let what = if moved.is_empty() {
                        "没有需要搬迁的文件".to_string()
                    } else {
                        format!("已搬迁 {}", moved.join("、"))
                    };
                    toast_manager.push(
                        ToastLevel::Success,
                        if want_portable {
                            format!("已开启便携模式：{what}，重启软件后生效")
                        } else {
                            format!("已关闭便携模式：{what}，重启软件后生效")
                        },
                    );
                }
                Err(e) => {
                    error!("切换便携模式失败: {}", e);
                    toast_manager.push(
                        ToastLevel::Error,
                        if want_portable {
                            "无法写入软件所在目录（可能装在 Program Files 等只读位置），便携模式未开启"
                        } else {
                            "切换失败，配置仍留在原位置"
                        },
                    );
                }
            }
        }
        ui.label(
            egui::RichText::new(format!(
                "当前数据目录：{}",
                simple_login::paths::data_dir().display()
            ))
            .small()
            .weak(),
        );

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
    /// 注册要 L2-Admin 及以上的授权文件（#27），登录和更改则要掌握当前账户密码
    /// （或者靠授权文件登录）。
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

        // 注册管理员账户的门槛是 L2-Admin，L3-Owner 自然也算（#27）
        let can_register = matches!(
            &self.license,
            LicenseState::Valid(c) if matches!(
                c.level(),
                Level::L2Admin | Level::L2_5IssueAdmin | Level::L3Owner
            )
        );

        // 注册入口一直留着，注册过账户也还在（#26）：老师之间各自开号，不用共用密码
        ui.horizontal(|ui| {
            let resp = ui.add_enabled(
                can_register,
                egui::Button::new("注册管理员账户").min_size(egui::vec2(0.0, 24.0)),
            );
            if resp.clicked() {
                admin.open_register(toast_manager);
            }
            if !can_register {
                resp.on_hover_text("需要先导入 L2-Admin 或更高等级的授权文件");
            }

            // 改自己密码不该要 L3：只要是登录状态就允许。
            // 授权文件登录时藏起来：那种会话没有真实的账户名，改什么都会错位，
            // 要改谁去「管理管理员账户」里挑
            if admin.authenticated()
                && !admin.license_session()
                && ui.button("更改管理员账户").clicked()
            {
                admin.open_change(None);
            }
        });

        // 退出登录摆到下一行，别和注册/更改挤在一起（#26）
        if admin.has_accounts() {
            ui.horizontal(|ui| {
                if admin.authenticated() {
                    if ui.button("退出登录").clicked() {
                        admin.logout();
                    }
                    // 授权登录没有「当前账户」，删除入口同样收起来
                    if !admin.license_session() {
                        let label = egui::RichText::new("删除账户")
                            .color(crate::theme::gh::colors(ui.ctx()).danger);
                        if ui
                            .add(egui::Button::new(label))
                            .on_hover_text("只删当前登录的这个管理员账户")
                            .clicked()
                        {
                            admin.open_delete(None);
                        }
                    }
                } else if ui.button("登录管理员账户").clicked() {
                    admin.open_login();
                }
            });
        }

        if !can_register {
            ui.label(
                egui::RichText::new(
                    "注册管理员账户功能需要 L2-Admin 或更高等级授权文件导入才可使用",
                )
                .small()
                .weak(),
            );
        }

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
                    Some(Level::L2_5IssueAdmin) => format!(
                        "当前管理员:授权登录（L2.5-IssueAdmin，闲置 {} 秒后重新锁定）",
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
                    .color(crate::theme::gh::colors(ui.ctx()).warn),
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
                crate::theme::gh::colors(ui.ctx()).warn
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
        // 只有 Windows 有发布包、也只有 Windows 能安全替换自身二进制；
        // macOS 的 .app 一替换就没有签名了，Linux 同理没发版，所以开关置灰
        let can_self_update = cfg!(windows);
        let auto_resp = ui
            .add_enabled(
                is_l3 && can_self_update,
                egui::Checkbox::new(&mut auto_update, "自动更新"),
            )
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
        // 自动更新的子选项：检查更新间隔（分钟）。关掉自动更新也还能检查，
        // 只是发现新版本时仅提示，所以这里只看授权，不看 auto_update 开关
        let mut interval = self.update_interval_minutes;
        ui.horizontal_centered(|ui| {
            ui.add_space(22.0);
            ui.label("检查更新间隔");
            let resp = ui
                .add_enabled(
                    is_l3,
                    egui::DragValue::new(&mut interval)
                        .range(
                            simple_login::smp::MIN_UPDATE_INTERVAL_MINUTES
                                ..=simple_login::smp::MAX_UPDATE_INTERVAL_MINUTES,
                        )
                        .speed(1.0)
                        .suffix(" 分钟"),
                )
                .on_hover_text("多久检查一次新版本：1~1440 分钟。离线时不计数，网络恢复后按这个间隔补检查");
            if resp.changed() {
                let value = interval.clamp(
                    simple_login::smp::MIN_UPDATE_INTERVAL_MINUTES,
                    simple_login::smp::MAX_UPDATE_INTERVAL_MINUTES,
                );
                self.update_interval_minutes = value;
                smp_config.update_interval_minutes = value;
                match save_config(smp_config) {
                    Ok(_) => {
                        tracing::info!("检查更新间隔已改为 {} 分钟", value);
                        toast_manager.push(
                            ToastLevel::Success,
                            format!("已改为每 {value} 分钟检查一次"),
                        );
                    }
                    Err(e) => {
                        error!("检查更新间隔保存失败: {}", e);
                        self.update_interval_minutes = smp_config.update_interval_minutes;
                        toast_manager.push(ToastLevel::Error, "保存设置失败");
                    }
                }
            }
        });
        ui.label(
            egui::RichText::new(format!(
                "范围 1-{} 分钟，默认 {} 分钟。只在能联网时检查，失败后最多等 10 分钟再试",
                simple_login::smp::MAX_UPDATE_INTERVAL_MINUTES,
                simple_login::smp::DEFAULT_UPDATE_INTERVAL_MINUTES
            ))
            .small()
            .weak(),
        );

        if !can_self_update {
            ui.label(
                egui::RichText::new("当前平台没有发布包：只检查版本并提示，更新请到官网下载")
                    .small()
                    .weak(),
            );
        } else if !is_l3 {
            ui.label(
                egui::RichText::new("自动更新与检查间隔需要 L3-Owner 授权才能修改：导入上级授权后可调")
                    .small()
                    .weak(),
            );
        }

        // --- 局域网更新源：同网段有镜像时优先走它，检查更新和下载都不出公网 ---
        // 用 horizontal_centered：标签文字和 300px 高的输入框按同一条中线摆，
        // 普通的 horizontal 会让标签压在输入框上沿，看着像没对齐
        let mut lan_url = self.lan_update_url.clone();
        ui.horizontal_centered(|ui| {
            ui.label("局域网更新源");
            let resp = ui
                .add_enabled(
                    is_l3,
                    egui::TextEdit::singleline(&mut lan_url)
                        .desired_width(300.0)
                        // 中文字体的字形在 galley 里天生靠下（上面空 8px、下面空 1px），
                        // 默认 margin 上下各 2 会让白框变成「上留 10、下留 3」。
                        // 上边收成 0、下边给 7，白框上下各留 8，字才算真居中
                        .margin(egui::Margin {
                            left: 8,
                            right: 8,
                            top: 0,
                            bottom: 7,
                        })
                        .hint_text("http://192.168.1.2:8080/simple_login"),
                )
                .on_hover_text(
                    "填了就优先问这台镜像，2 秒连不上再回落云端；留空表示只用云端",
                );
            // 失焦或回车才算改完，别边打字边落盘
            if resp.lost_focus() && lan_url.trim() != self.lan_update_url.trim() {
                let value = lan_url.trim().to_string();
                self.lan_update_url = value.clone();
                smp_config.lan_update_url = value.clone();
                crate::update_provider::set_lan_manifest_url(&value);
                match save_config(smp_config) {
                    Ok(_) => {
                        tracing::info!(
                            "局域网更新源已改为「{}」",
                            if value.is_empty() { "关闭" } else { value.as_str() }
                        );
                        toast_manager.push(
                            ToastLevel::Success,
                            if value.is_empty() {
                                "已关闭局域网优先，之后只用云端更新"
                            } else {
                                "已保存局域网更新源"
                            },
                        );
                    }
                    Err(e) => {
                        error!("局域网更新源保存失败: {}", e);
                        toast_manager.push(ToastLevel::Error, "保存设置失败");
                    }
                }
            }
        });
        ui.label(
            egui::RichText::new("顺序：局域网镜像 → 云端 → 备用清单。留空即只用云端")
                .small()
                .weak(),
        );

        // 绕过验证码（issue #40）：勾上就直接发登录请求，不再等用户看图填码。
        // 权限跟调试模式一样只给 L3-Owner；没导入 L3 授权时是灰的、点不动，默认不勾
        let mut want_bypass = smp_config.bypass_captcha.unwrap_or(false);
        let bypass = ui
            .add_enabled(
                can_switch && is_l3,
                egui::Checkbox::new(&mut want_bypass, "绕过验证码"),
            )
            .on_hover_text(if is_l3 {
                "勾上后不管门户要不要验证码都直接提交登录请求；取消勾选恢复正常的验证码流程"
            } else {
                "绕过验证码需要 L3-Owner 授权才能修改"
            });
        if bypass.changed() {
            action = Some(AdvancedAction::ToggleBypassCaptcha(want_bypass));
        }
        if !is_l3 {
            ui.label(
                egui::RichText::new("绕过验证码需要 L3-Owner 授权才能修改")
                    .small()
                    .weak(),
            );
        }

        // 调试模式的开与关都只给 L3-Owner：L2/L1 连勾选框都不给碰
        let can_toggle_debug = can_switch && is_l3;
        let toggle = ui
            .add_enabled(
                can_toggle_debug,
                egui::Checkbox::new(&mut want_debug, "启用调试模式"),
            )
            .on_hover_text(if is_l3 {
                "调试模式会记录 DEBUG 级日志，并在联网状态下允许修改账号设置"
            } else {
                "调试模式需要 L3-Owner 授权才能修改"
            });
        if toggle.changed() {
            action = Some(AdvancedAction::ToggleDebug(want_debug));
        }
        if !is_l3 {
            ui.label(
                egui::RichText::new("调试模式需要 L3-Owner 授权才能修改")
                    .small()
                    .weak(),
            );
        }

        if debug {
            ui.label(
                egui::RichText::new("调试模式已开启：日志页会显示 DEBUG 记录")
                    .small()
                    .color(crate::theme::gh::colors(ui.ctx()).warn),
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
                                .color(crate::theme::gh::colors(ui.ctx()).primary),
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

                chain_section(
                    ui,
                    &claims.chain,
                    &mut self.chain_open,
                    &mut self.chain_anim,
                    self.ban.as_ref(),
                );
            }
            LicenseState::Expired(claims) => {
                let exp = claims.exp.map(license::format_time).unwrap_or_default();
                ui.colored_label(
                    crate::theme::gh::colors(ui.ctx()).danger,
                    format!("授权已于 {exp} 到期，调试模式已失效"),
                );
            }
            LicenseState::Invalid(reason) => {
                ui.colored_label(
                    crate::theme::gh::colors(ui.ctx()).danger,
                    format!("授权文件无效: {reason}"),
                );
            }
        }

        if let Some(err) = &self.import_error {
            ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, err);
        }
        if let Some(note) = &self.ban_note {
            ui.label(egui::RichText::new(note).small().weak());
        }

        // --- 导入 / 移除 ---
        ui.horizontal(|ui| {
            if ui
                .button("导入授权文件")
                .on_hover_text("选择 .lc 证书链文件，或直接把文件拖到窗口里")
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("证书链", &["lc"])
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
                .hint_text("或把授权内容粘贴到这里")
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
                let is_l3 =
                    matches!(&self.license, LicenseState::Valid(c) if c.level() == Level::L3Owner);
                if !is_l3 {
                    toast_manager.push(
                        ToastLevel::Error,
                        "调试模式需要 L3-Owner 授权才能修改",
                    );
                } else if mode::set_debug(on) {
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
            Some(AdvancedAction::ToggleBypassCaptcha(on)) => {
                let is_l3 =
                    matches!(&self.license, LicenseState::Valid(c) if c.level() == Level::L3Owner);
                if !is_l3 {
                    toast_manager.push(
                        ToastLevel::Error,
                        "绕过验证码需要 L3-Owner 授权才能修改",
                    );
                } else {
                    smp_config.bypass_captcha = Some(on);
                    match save_config(smp_config) {
                        Ok(_) => {
                            tracing::info!(
                                "绕过验证码已{}",
                                if on { "开启" } else { "关闭" }
                            );
                            toast_manager.push(
                                ToastLevel::Success,
                                if on {
                                    "已开启：之后不再弹验证码，直接提交登录"
                                } else {
                                    "已关闭：恢复正常的验证码流程"
                                },
                            );
                        }
                        Err(e) => {
                            error!("保存绕过验证码设置失败: {}", e);
                            toast_manager.push(ToastLevel::Error, "保存设置失败");
                        }
                    }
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
                    mode::set_owner(false);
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
                // 调试模式的开关只认 L3-Owner，导入后立刻同步
                mode::set_owner(claims.level() == Level::L3Owner);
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

/// 「证书链」折叠：根在上逐级挂下来。
///
/// 三角和连接线全用 painter 画，不依赖字体里有 ▾ └─ 这些字形
/// （以前用字符拼，缺字形的字体上会显示成方块，缩进也歪）。
fn chain_section(
    ui: &mut egui::Ui,
    chain: &[simple_login::certchain::Cert],
    open: &mut bool,
    anim: &mut ExpandAnim,
    ban: Option<&simple_login::certchain::BanList>,
) {
    if chain.is_empty() {
        return;
    }

    let palette = crate::theme::gh::colors(ui.ctx());
    let accent = palette.primary;
    let danger = palette.danger;
    let weak = palette.ink_muted;

    // 标题行：小三角只在展开着、或鼠标停在标题上时出现；三角中心与
    // 下面树里的圆点用同一个 x（都是 6），上下一竖列才对得齐
    let mut arrow_rect: Option<egui::Rect> = None;
    let resp = ui
        .horizontal(|ui| {
            // 三角列 12 + 间距 2，标题文字从 14 起，和树里「星海」同一个左边界
            ui.spacing_mut().item_spacing.x = 2.0;
            let (rect, arrow) =
                ui.allocate_exact_size(egui::vec2(12.0, 18.0), egui::Sense::click());
            arrow_rect = Some(rect);
            let title = ui.add(
                egui::Label::new(egui::RichText::new("证书链").color(palette.ink))
                    .selectable(false)
                    .sense(egui::Sense::click()),
            );
            let count = ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("共 {} 张", chain.len()))
                        .small()
                        .color(weak),
                )
                .selectable(false)
                .sense(egui::Sense::click()),
            );
            arrow.union(title).union(count)
        })
        .inner
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *open = !*open;
    }
    if let Some(rect) = arrow_rect {
        let c = egui::pos2(rect.left() + 6.0, rect.center().y);
        let r = 4.5;
        let points = if *open {
            vec![
                egui::pos2(c.x - r, c.y - r * 0.55),
                egui::pos2(c.x + r, c.y - r * 0.55),
                egui::pos2(c.x, c.y + r * 0.75),
            ]
        } else {
            vec![
                egui::pos2(c.x - r * 0.55, c.y - r),
                egui::pos2(c.x - r * 0.55, c.y + r),
                egui::pos2(c.x + r * 0.75, c.y),
            ]
        };
        ui.painter()
            .add(egui::Shape::convex_polygon(points, accent, egui::Stroke::NONE));
    }
    // 收起时也必须走到下面：进度要靠 step 一帧帧退回去，
    // 以前这里直接 return，动画只停在展开那一次
    // 展开高度用动画过渡：整棵树先算好总高，再按进度裁一段出来，
    // 内容整体从下往上滑，收起时相反
    let t = anim.step(ui.ctx(), *open);
    if t <= 0.001 {
        return;
    }
    ui.add_space(6.0 * t);

    // 链是叶在前根在后，展示从根开始
    let root_first: Vec<&simple_login::certchain::Cert> = chain.iter().rev().collect();
    let row_height = 24.0;
    let total = root_first.len();
    let full_height = row_height * total as f32;
    let width = ui.available_width().max(10.0);
    let (outer, _) = ui.allocate_exact_size(
        egui::vec2(width, full_height * t),
        egui::Sense::hover(),
    );
    // 裁剪到展开出来的这块高度，内容按 (1-t) 往上偏移
    let painter = ui.painter().with_clip_rect(outer);
    let top = outer.top() - (1.0 - t) * full_height;
    let line_color = weak.gamma_multiply(0.5);
    let body_font = egui::TextStyle::Body.resolve(ui.style());
    let text_color = palette.ink_body;

    for (depth, cert) in root_first.iter().enumerate() {
        let is_last = depth + 1 == total;
        let banned = ban.and_then(|list| list.reason_for(cert));
        let node_color = if banned.is_some() { danger } else { accent };

        let row_rect = egui::Rect::from_min_size(
            egui::pos2(outer.left(), top + depth as f32 * row_height),
            egui::vec2(width, row_height),
        );
        let mid = row_rect.center().y;
        let dot = row_rect.left() + 6.0 + depth as f32 * 16.0;
        let stroke = egui::Stroke::new(1.0, line_color);

        // 子行：从上一行接下来的竖线 + 拐向自己的横线，凑成一个 └
        if depth > 0 {
            let x = row_rect.left() + 6.0 + (depth as f32 - 1.0) * 16.0;
            painter.line_segment([egui::pos2(x, row_rect.top()), egui::pos2(x, mid)], stroke);
            painter.line_segment([egui::pos2(x, mid), egui::pos2(dot - 4.0, mid)], stroke);
        }
        // 自己还有下级时，竖线从圆点往下延到行底
        if !is_last {
            painter.line_segment(
                [egui::pos2(dot, mid), egui::pos2(dot, row_rect.bottom())],
                stroke,
            );
        }
        painter.circle_filled(egui::pos2(dot, mid), 2.5, node_color);

        chain_row_content(
            &painter,
            dot + 8.0,
            mid,
            cert,
            banned,
            is_last,
            &body_font,
            text_color,
            weak,
            accent,
            danger,
        );

        // 悬停提示按行挂在可见的那一截上，动画时也不会飘到裁剪区外
        let visible = row_rect.intersect(outer);
        if visible.height() > 1.0 {
            let hover = chain_hover(cert, banned);
            ui.interact(
                visible,
                ui.id().with(("cert_chain_row", depth)),
                egui::Sense::hover(),
            )
            .on_hover_text(hover);
        }
    }
}

/// 一行证书的内容：主体 + 直角底色等级标签 + 本次登录 + 到期/拉黑原因。
///
/// 全部按同一条中线 mid 画，主体、标签底色、小字才能真的在同一水平线上；
/// 交给 egui 的横向布局去拼，小字号控件会被按中心线居中，看着就偏下。
#[allow(clippy::too_many_arguments)]
fn chain_row_content(
    painter: &egui::Painter,
    start_x: f32,
    mid: f32,
    cert: &simple_login::certchain::Cert,
    banned: Option<&str>,
    is_leaf: bool,
    body_font: &egui::FontId,
    text_color: egui::Color32,
    muted: egui::Color32,
    accent: egui::Color32,
    danger: egui::Color32,
) {
    let subject_color = if banned.is_some() { danger } else { text_color };
    let node_color = if banned.is_some() { danger } else { accent };

    let subject = painter.layout_no_wrap(cert.payload.subject.clone(), body_font.clone(), subject_color);
    let subject_width = subject.size().x;
    painter.galley(egui::pos2(start_x, mid - subject.size().y / 2.0), subject, subject_color);
    if banned.is_some() {
        painter.line_segment(
            [egui::pos2(start_x, mid), egui::pos2(start_x + subject_width, mid)],
            egui::Stroke::new(1.0, danger),
        );
    }
    let mut x = start_x + subject_width + 6.0;

    let level_name = cert
        .payload
        .level()
        .map(|l| l.code().to_string())
        .unwrap_or_else(|| cert.payload.level.clone());
    let tag = painter.layout_no_wrap(
        level_name,
        egui::FontId::proportional(9.5),
        node_color,
    );
    let tag_size = tag.size();
    // 底色是个直角矩形：顶边 mid - 6，底边再往下多 1.5px
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(x, mid - 6.0),
            egui::vec2(tag_size.x, 13.5),
        ),
        egui::CornerRadius::ZERO,
        node_color.gamma_multiply(0.16),
    );
    painter.galley(egui::pos2(x, mid - tag_size.y / 2.0), tag, node_color);
    x += tag_size.x + 8.0;

    if is_leaf {
        let leaf = painter.layout_no_wrap(
            "本次登录".to_string(),
            egui::FontId::proportional(10.5),
            muted,
        );
        let w = leaf.size().x;
        painter.galley(egui::pos2(x, mid - leaf.size().y / 2.0), leaf, muted);
        x += w + 8.0;
    }

    let (tail_text, tail_color) = match banned {
        Some(reason) => (format!("已拉黑：{reason}"), danger),
        None => match cert.payload.exp {
            Some(ts) => {
                let text = license::format_time(ts);
                (
                    format!("{} 到期", text.chars().take(10).collect::<String>()),
                    muted,
                )
            }
            None => ("永久".to_string(), muted),
        },
    };
    let tail = painter.layout_no_wrap(tail_text, egui::FontId::proportional(10.5), tail_color);
    painter.galley(egui::pos2(x, mid - tail.size().y / 2.0), tail, tail_color);
}

fn chain_hover(cert: &simple_login::certchain::Cert, banned: Option<&str>) -> String {
    let level_name = cert
        .payload
        .level()
        .map(|l| l.code().to_string())
        .unwrap_or_else(|| cert.payload.level.clone());
    let expire = match cert.payload.exp {
        Some(ts) => license::format_time(ts),
        None => "永久".to_string(),
    };
    let mut text = format!(
        "等级：{level_name}\n主体：{}\n签发者：{}\n序列号：{}\n有效期：{expire}",
        cert.payload.subject, cert.payload.issuer, cert.payload.serial
    );
    if let Some(reason) = banned {
        text.push_str(&format!("\n状态：已拉黑（{reason}）"));
    }
    text
}
