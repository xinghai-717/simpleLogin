use eframe::egui;
use crate::widgets::{ToastLevel, ToastManager};
use tracing::error;
use simple_login::smp::AuthStatus;
use crate::smp::{SmpConfig, load_password, save_password, delete_password, save_config};
use crate::pages::admin_overlay::{eye_button, EYE_W};

#[derive(Default)]
pub struct AccountPage {
    pub username: String,
    pub password: String,
    pub singleline_username: String,
    pub singleline_password: String,
    /// 保存名称（备注名），只用于帮助记忆，不参与登录
    pub singleline_display: String,
    /// 保存名称是否还在跟随账号名（用户手动改过就置 false）
    auto_display: bool,
    /// 密码框是否显示明文（只有存在管理员账户时才会出现小眼睛）
    show_password: bool,
}

impl AccountPage {
    pub fn new(smp_config: &SmpConfig) -> Self {
        let mut page = Self::default();
        page.username = smp_config.username.clone();
        page.singleline_username = smp_config.username.clone();
        page.singleline_display = display_of(smp_config, &page.singleline_username);
        page.auto_display = !has_custom_display(smp_config, &page.singleline_username);

        if !page.username.is_empty() {
            if let Ok(Some(pwd)) = load_password(&page.username) {
                page.password = pwd.clone();
                page.singleline_password = pwd;
            }
        }
        page
    }

    /// `has_admin`：软件里是否已经建过管理员账户。
    ///
    /// 密码明文显示属于「本地管理员已经解锁、看着自己机器」的场景；没设过管理员密码
    /// 就等于谁都能看到，所以这时候干脆不给小眼睛，一律保持打码。
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        toasts: &mut ToastManager,
        smp_config: &mut SmpConfig,
        auth_status: &Option<AuthStatus>,
        has_admin: bool,
    ) {
        ui.heading("账号");
        ui.separator();

        // 垂直居中容器
        ui.vertical_centered(|ui| {
            let form_height = 305.0;

            let available_height = ui.available_height();
            let top_space = ((available_height - form_height) / 2.0).max(20.0);

            ui.add_space(top_space);

            // 表单最大宽度
            let form_width = (ui.available_width() * 0.8).clamp(260.0, 400.0);
            let input_width = form_width - 55.0;

            // 在线时锁定账号修改；debug 构建（cargo build / cargo run 不加 --release）放开
            let online = matches!(auth_status, Some(AuthStatus::Online));

            // 固定这块区域宽度，并左对齐
            ui.allocate_ui_with_layout(
                egui::vec2(form_width, ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let mut changed = false;
                    // 下拉框里只显示保存名称（没改过就是账号本身）
                    let selected_text = if self.singleline_username.is_empty() {
                        "选择或新建账号".to_string()
                    } else {
                        display_of(smp_config, &self.singleline_username)
                    };
                    egui::ComboBox::from_id_salt("account_combo")
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            for name in &smp_config.userlist {
                                let label = display_of(smp_config, name);
                                if ui.selectable_value(&mut self.singleline_username, name.clone(), label).changed() {
                                    changed = true;
                                }
                            }
                            if ui.selectable_value(&mut self.singleline_username, "".to_string(), "新建账户").changed() {
                                changed = true;
                            }
                        });

                    if changed {
                        if self.singleline_username.is_empty() {
                            self.singleline_password.clear();
                            self.singleline_display.clear();
                            self.auto_display = true;
                        } else {
                            self.singleline_display = display_of(smp_config, &self.singleline_username);
                            self.auto_display = !has_custom_display(smp_config, &self.singleline_username);
                            match load_password(&self.singleline_username) {
                                Ok(Some(pwd)) => self.singleline_password = pwd,
                                Ok(None) => self.singleline_password.clear(),
                                Err(e) => {
                                    toasts.push(ToastLevel::Error, "读取密码失败");
                                    error!("读取密码失败: {}", e);
                                }
                            }
                        }
                    }

                    ui.add_space(12.0);

                    egui::Grid::new("login_grid")
                        .num_columns(2)
                        .spacing([4.0, 12.0])
                        .show(ui, |ui| {
                            ui.label("账号:");
                            ui.add_sized(
                                [input_width, 26.0],
                                egui::TextEdit::singleline(&mut self.singleline_username).margin(egui::vec2(8.0, 4.0))
                            );
                            ui.end_row();

                            ui.label("密码:");
                            if has_admin {
                                // 有管理员密码兜底，才允许临时看明文
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [input_width - EYE_W - 8.0, 26.0],
                                        egui::TextEdit::singleline(&mut self.singleline_password)
                                            .password(!self.show_password)
                                            .font(egui::TextStyle::Monospace)
                                            .margin(egui::vec2(8.0, 4.0)),
                                    );
                                    if eye_button(ui, self.show_password).clicked() {
                                        self.show_password = !self.show_password;
                                    }
                                });
                            } else {
                                ui.add_sized(
                                    [input_width, 26.0],
                                    egui::TextEdit::singleline(&mut self.singleline_password)
                                        .password(true)
                                        .font(egui::TextStyle::Monospace)
                                        .margin(egui::vec2(8.0, 4.0))
                                );
                            }
                            ui.end_row();

                            ui.label("保存名称:");
                            let display_resp = ui.add_sized(
                                [input_width, 26.0],
                                egui::TextEdit::singleline(&mut self.singleline_display).margin(egui::vec2(8.0, 4.0))
                            );
                            // 用户动过这里，就不再自动跟随账号名
                            if display_resp.changed() {
                                self.auto_display = false;
                            }
                            ui.end_row();
                        });

                    // 保存名称默认就是账号名；没手动改过就一直跟随
                    if self.auto_display {
                        self.singleline_display = self.singleline_username.clone();
                    }

                    ui.add_space(16.0);

                    // 两个按钮横向布局
                    ui.horizontal(|ui| {
                        let btn_width = (form_width - 8.0) / 2.0;

                        // 在线时锁定账号修改；调试模式（含授权解锁的 release 包）放开
                        let save_enable = !online || simple_login::mode::is_debug();

                        ui.add_enabled_ui(save_enable, |ui| {
                            let btn_save = ui.add_sized([btn_width, 32.0], egui::Button::new("保存账号"));
                            btn_save.clone().on_disabled_hover_text("请先下线再进行操作");
                            if btn_save.clicked() {
                                if self.singleline_username.is_empty() || self.singleline_password.is_empty() {
                                    toasts.push(ToastLevel::Warning, "账号或密码不能为空");
                                    return;
                                }

                                match save_password(&self.singleline_username, &self.singleline_password) {
                                    Ok(_) => {
                                        if !smp_config.userlist.contains(&self.singleline_username) {
                                            smp_config.userlist.push(self.singleline_username.clone());
                                        }

                                        // 保存名称默认就是账号本身；只有和账号不同才记进配置
                                        let mut display = self.singleline_display.trim().to_string();
                                        if display.is_empty() {
                                            display = self.singleline_username.clone();
                                        }
                                        if display == self.singleline_username {
                                            smp_config.display_names.remove(&self.singleline_username);
                                            self.auto_display = true;
                                        } else {
                                            smp_config.display_names.insert(self.singleline_username.clone(), display.clone());
                                            self.auto_display = false;
                                        }
                                        self.singleline_display = display;

                                        smp_config.username = self.singleline_username.clone();
                                        self.username = self.singleline_username.clone();
                                        self.password = self.singleline_password.clone();
                                        if let Err(e) = save_config(smp_config) {
                                            error!("保存配置失败: {}", e);
                                        }
                                        toasts.push(ToastLevel::Success, "账号保存成功");
                                    }
                                    Err(e) => {
                                        toasts.push(ToastLevel::Error, "保存失败");
                                        error!("保存失败: {}", e);
                                    }
                                }
                            }
                            let btn_delete = ui.add_sized([btn_width, 32.0], egui::Button::new("删除账号"));
                            btn_delete.clone().on_disabled_hover_text("请先下线再进行操作");
                            if btn_delete.clicked() {
                                if self.username.is_empty() {
                                    toasts.push(ToastLevel::Warning, "当前没有保存的账号");
                                    return;
                                }

                                match delete_password(&self.username) {
                                    Ok(_) => {
                                        smp_config.userlist.retain(|x| x != &self.username);
                                        smp_config.display_names.remove(&self.username);
                                        self.singleline_username.clear();
                                        self.singleline_password.clear();
                                        self.singleline_display.clear();
                                        self.auto_display = true;
                                        self.username.clear();
                                        self.password.clear();
                                        smp_config.username.clear();
                                        if let Err(e) = save_config(smp_config) {
                                            error!("保存配置失败: {}", e);
                                        }
                                        toasts.push(ToastLevel::Success, "账号记录清空成功");
                                    }
                                    Err(e) => {
                                        toasts.push(ToastLevel::Error, "清空账号时发生错误");
                                        error!("清空账号时发生错误: {}", e);
                                    }
                                }
                            }
                        });
                    });

                    if online && simple_login::mode::is_debug() {
                        ui.label(
                            egui::RichText::new("调试模式：在线状态下允许修改账号")
                                .small()
                                .color(ui.visuals().warn_fg_color),
                        );
                    }

                    ui.add_space(6.0);

                    // 取消按钮自动撑满动态宽度
                    if ui.add_sized([form_width, 32.0], egui::Button::new("取消")).clicked() {
                        self.singleline_username = self.username.clone();
                        self.singleline_password = self.password.clone();
                        self.singleline_display = display_of(smp_config, &self.username);
                        self.auto_display = !has_custom_display(smp_config, &self.username);
                    }
                },
            );
        });

    }
}

/// 保存名称：有自定义的就用自定义的，否则默认就是账号名本身
fn display_of(config: &SmpConfig, username: &str) -> String {
    let custom = config
        .display_names
        .get(username)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    match custom {
        Some(name) => name.to_string(),
        None => username.to_string(),
    }
}

/// 该账号是否设置过自定义保存名称
fn has_custom_display(config: &SmpConfig, username: &str) -> bool {
    config
        .display_names
        .get(username)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}