use eframe::egui;
use reqwest::blocking::Client;
use simple_login::smp::{AuthStatus, do_status, do_logout, LoginResult, LogoutResult, LoginParams, SmpConfig, get_intercept_url, DEFAULT_PORTAL,
    prepare_login, submit_login_with_fallbacks, fetch_captcha, LoginPrepared};
use tracing::{info, error, warn};
use crate::widgets::{ToastLevel, ToastManager};
use crate::smp::save_config;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use crate::auto_login_manager::AutoLoginState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkOperation { Online, Offline }

impl Default for NetworkOperation {
    fn default() -> Self { NetworkOperation::Offline }
}

// 👈 用一个枚举统一接收后台线程发回来的结果
enum NetOpResult {
    Login(LoginResult),
    Logout(LogoutResult),
    /// 第一阶段跑完，门户要验证码：把会话和图片交回主线程
    NeedCaptcha(Box<LoginPrepared>),
    /// 重新拉验证码的结果
    CaptchaRefreshed(Result<Vec<u8>, String>),
}

pub struct HomePage {
    pub status: Option<AuthStatus>,
    pub report_error: bool,
    selected_op: NetworkOperation,
    pub is_processing: bool,
    result_rx: Option<Receiver<NetOpResult>>,
    get_intercept_url_result_rx: Option<Receiver<Result<Option<String>, String>>>,
    pub intercept_url: String,
    /// 等用户填验证码的登录会话（持有它就等于持有那次 cookie 会话）
    login_session: Option<Box<LoginPrepared>>,
    /// 验证码纹理
    captcha_tex: Option<egui::TextureHandle>,
    captcha_input: String,
    captcha_hint: Option<String>,
    captcha_refreshing: bool,
}


impl HomePage {
    pub fn new(portal_origin: Option<String>) -> Self {
        let status = do_status(portal_origin.as_deref());
        Self {
            status: Some(status),
            report_error: false,
            selected_op: NetworkOperation::default(),
            is_processing: false,
            result_rx: None,
            get_intercept_url_result_rx: None,
            intercept_url: String::new(),
            login_session: None,
            captcha_tex: None,
            captcha_input: String::new(),
            captcha_hint: None,
            captcha_refreshing: false,
        }
    }

    /// 把验证码图片字节解码成 egui 纹理
    fn load_captcha_texture(&mut self, ctx: &egui::Context, bytes: Option<&[u8]>) {
        self.captcha_tex = None;
        let Some(bytes) = bytes else { return };

        match image::load_from_memory(bytes) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                self.captcha_tex = Some(ctx.load_texture(
                    "captcha",
                    color,
                    egui::TextureOptions::NEAREST,
                ));
            }
            Err(e) => {
                warn!("验证码图片解码失败: {}", e);
                self.captcha_hint = Some("验证码图片无法解码，点“换一张”重试".to_string());
            }
        }
    }

    /// 关掉验证码会话
    fn clear_captcha(&mut self) {
        self.login_session = None;
        self.captcha_tex = None;
        self.captcha_input.clear();
        self.captcha_hint = None;
        self.captcha_refreshing = false;
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        client: &Client,
        toast_manager: &mut ToastManager,
        smp_config: &mut SmpConfig,
        username: &str,
        password: &str,
        auto_login_state: AutoLoginState,
        env_restricted: bool,
    ) {
        // 环境异常：主页只留一句说明，别让用户在一个根本用不了的环境里瞎点
        if env_restricted {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.3).max(20.0));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("当前环境异常，主要功能无法使用")
                            .size(18.0)
                            .color(ui.visuals().warn_fg_color),
                    )
                    .selectable(false),
                );
                ui.add_space(10.0);
                ui.add(
                    egui::Label::new("本软件专为本校打造，如果您需要使用本软件，则需要特殊定制。")
                        .selectable(false),
                );
            });
            return;
        }

        ui.add_space(6.0);
        let status_str = match &self.status {
            Some(AuthStatus::Online) => "在线",
            Some(AuthStatus::Offline { .. }) => "离线",
            Some(AuthStatus::Failed(e)) => {
                ui.label(format!("状态获取失败: {}", e));
                if !self.report_error {
                    self.report_error = true;
                    error!("状态获取失败: {:?}", e)
                }
                return;
            },
            None => "检测中/未知",
        };

        self.report_error = false;
        ui.label(format!("当前状态: {}", status_str));

        ui.separator();
        ui.label("网络操作:");

        ui.radio_value(&mut self.selected_op, NetworkOperation::Online, "上线");
        ui.radio_value(&mut self.selected_op, NetworkOperation::Offline, "下线");

        ui.add_space(10.0);

        if self.is_processing || auto_login_state == AutoLoginState::Reconnecting {
            ui.horizontal(|ui| {
                ui.spinner();
                match auto_login_state {
                    AutoLoginState::Reconnecting => {
                        ui.colored_label(crate::theme::gh::colors(ui.ctx()).warn, "网络已断开，正在后台重连...");
                    }
                    _ => {
                        ui.label("正在请求中...");
                    }
                }
            });
        } else {
            if ui.button("执行操作").clicked() {
                // 0. 已经弹着验证码窗口时，先让用户把那张图填完
                if self.login_session.is_some() {
                    toast_manager.push(ToastLevel::Warning, "请先完成验证码输入");
                    return;
                }
                // 1. 前置拦截：根据当前状态防止无效操作
                match (&self.selected_op, &self.status) {
                    (NetworkOperation::Online, Some(AuthStatus::Online)) => {
                        toast_manager.push(ToastLevel::Warning, "您当前已经在线了");
                        return;
                    }
                    (NetworkOperation::Offline, Some(AuthStatus::Offline { .. })) => {
                        toast_manager.push(ToastLevel::Warning, "您当前已经离线");
                        return;
                    }
                    (_, Some(AuthStatus::Failed(_))) => {
                        toast_manager.push(ToastLevel::Warning, "网络状态异常");
                        return;
                    }
                    (_, None) => {
                        toast_manager.push(ToastLevel::Warning, "正在检测状态");
                        return;
                    }
                    _ => {} // 状态合法，允许操作
                }

                // 2. 校验必填项
                if self.selected_op == NetworkOperation::Online && (username.is_empty() || password.is_empty()) {
                    toast_manager.push(ToastLevel::Warning, "请先在账号页填写账号和密码");
                    return;
                }

                // 2.1 和历史登录成功的账号对一下：门户对错账号只会回一张“访问出错!”，
                // 看不出是账号写错了，这里先提醒一句
                if self.selected_op == NetworkOperation::Online {
                    if let Some(fields) = &smp_config.online_fields {
                        if let Some(ok_user) = fields.get("userId").filter(|u| !u.is_empty()) {
                            if ok_user != username {
                                toast_manager.push(
                                    ToastLevel::Warning,
                                    format!(
                                        "当前账号 {username} 与上次登录成功的 {ok_user} 不一致，确认没填错？"
                                    ),
                                );
                            }
                        }
                    }
                }

                info!("开始尝试网络操作...");
                self.is_processing = true;
                let (tx, rx) = channel();
                self.result_rx = Some(rx);

                // 3. 准备传给后台线程的数据（需要克隆为拥有所有权的数据）
                let client_clone = client.clone();
                let op = self.selected_op;

                // 构造 LoginParams (do_login 需要)
                let params = LoginParams {
                    username: username.to_string(),
                    password: password.to_string(),
                    secret_format: smp_config.secret_format.clone(),
                    portal_origin: smp_config.portal_origin.clone(),
                    auth_cache: smp_config.auth_cache.clone(),
                    default_auth_url: smp_config.auth_url.clone(),
                    bypass_captcha: smp_config.bypass_captcha.unwrap_or(false),
                };
                // 勾了绕过验证码就不弹输入框，直接提交（issue #40）
                let bypass_captcha = params.bypass_captcha;

                // 克隆配置 (do_logout 需要)
                let config_clone = smp_config.clone();
                // 把界面当前状态一起带过去：登出判据就用界面这一份，避免两次探测结果打架
                let status_snapshot = self.status.clone();
                info!("准备执行网络操作: {:?}，当前状态: {:?}", op, status_snapshot);

                // 4. 启动后台线程
                std::thread::spawn(move || {
                    let result = match op {
                        NetworkOperation::Online => {
                            // 登录拆两步：先备好表单（顺带把验证码图片拿回来），
                            // 门户要验证码就交给主线程弹窗，否则直接提交
                            match prepare_login(&client_clone, &params) {
                                Ok(prepared) if prepared.needs_captcha && !bypass_captcha => {
                                    NetOpResult::NeedCaptcha(Box::new(prepared))
                                }
                                // 走带 IP 回退的提交：本机 IP 明文 → 页面密串 → 页面 userIp（#37/#41）
                                Ok(prepared) => NetOpResult::Login(submit_login_with_fallbacks(
                                    &client_clone,
                                    &prepared,
                                    &params.password,
                                    params.secret_format,
                                    None,
                                )),
                                Err(e) => NetOpResult::Login(e),
                            }
                        }
                        NetworkOperation::Offline => {
                            NetOpResult::Logout(do_logout(
                                &client_clone,
                                &config_clone,
                                status_snapshot.as_ref(),
                            ))
                        }
                    };
                    let _ = tx.send(result);
                });
            }

            if ui.button("打开网页认证").clicked() {
                info!("获取认证入口…");
                let (tx, rx) = channel();
                self.get_intercept_url_result_rx = Some(rx);
                std::thread::spawn(move || {
                    let result = get_intercept_url();
                    tracing::debug!("打开网页认证：探测结果 {result:?}");
                    let _ = tx.send(result);
                });
            };
        }

        // 5. 轮询后台线程是否发回了结果
        if let Some(rx) = &self.result_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.is_processing = false;
                    self.result_rx = None; // 清理通道

                    match result {
                        NetOpResult::NeedCaptcha(prepared) => {
                            // 先把图片转成纹理，再留住会话；会话一换 cookie 就变，验证码立刻作废
                            self.load_captcha_texture(ui.ctx(), prepared.captcha_image.as_deref());
                            self.login_session = Some(prepared);
                            self.captcha_input.clear();
                            self.captcha_hint = None;
                            info!("门户要求验证码，已弹出输入窗口");
                        }
                        NetOpResult::CaptchaRefreshed(refreshed) => {
                            self.captcha_refreshing = false;
                            match refreshed {
                                Ok(bytes) => {
                                    if let Some(session) = self.login_session.as_mut() {
                                        session.captcha_image = Some(bytes.clone());
                                    }
                                    self.load_captcha_texture(ui.ctx(), Some(bytes.as_slice()));
                                    self.captcha_hint = None;
                                }
                                Err(e) => {
                                    warn!("刷新验证码失败: {}", e);
                                    self.captcha_hint = Some(e);
                                }
                            }
                        }
                        NetOpResult::Login(login_res) => {
                            // 提交结束，验证码会话的使命完成
                            self.clear_captcha();
                            match login_res {
                                LoginResult::AlreadyOnline => {
                                    toast_manager.push(ToastLevel::Warning, "您已上线");
                                    self.status = Some(AuthStatus::Online);
                                }
                                LoginResult::Success { online_fields, portal_origin, auth_cache, online_count, .. } => {
                                    smp_config.online_fields = Some(online_fields);
                                    smp_config.portal_origin = Some(portal_origin);
                                    smp_config.auth_cache = Some(auth_cache);
                                    if save_config(smp_config).is_err() {
                                        toast_manager.push(ToastLevel::Error, "保存登录信息失败");
                                    } else {
                                        toast_manager.push(ToastLevel::Success, "登录成功");
                                    }
                                    self.status = Some(AuthStatus::Online); // 👈 实时更新界面状态
                                    // #37：成功页上「当前账号在线数」是门户在本次登录完成后给出的
                                    // 账号在线设备数；>1 就意味着除了这台还有别的设备在用同一个账号，
                                    // 两边会互相顶下线。门户到底含不含本机这一次不好断言，所以文案只说
                                    // 「门户显示的值」，不写死成「还有 N-1 台」。
                                    if let Some(count) = online_count.filter(|c| *c >= 2) {
                                        toast_manager.push(
                                            ToastLevel::Warning,
                                            format!(
                                                "门户显示该账号在线设备数：{count}；若除本机外还有别的设备用同一账号，会互相顶下线，\
                                                 可去门户「自助平台」把其余设备下线"
                                            ),
                                        );
                                    }
                                }
                                LoginResult::Failed { visible, title } => {
                                    let reason = if !visible.is_empty() { visible } else { title };
                                    toast_manager.push(ToastLevel::Error, format!("登录失败: {}", reason));
                                }
                                LoginResult::NetworkError(e) => {
                                    toast_manager.push(ToastLevel::Error, "无法完成登录：网络错误");
                                    error!("网络错误: {}", e);
                                }
                                LoginResult::MissingModule => {
                                    toast_manager.push(ToastLevel::Error, "无法完成登录：模数丢失");
                                }
                                LoginResult::CaptchaRequired { message } => {
                                    toast_manager.push(ToastLevel::Warning, message);
                                }
                            }
                        }
                        NetOpResult::Logout(logout_res) => {
                            match logout_res {
                                LogoutResult::AlreadyOffline => {
                                    toast_manager.push(ToastLevel::Warning, "已经退出登录了");
                                    // 门户那边都不认了，本地缓存的在线字段就是废数据，一并清掉，
                                    // 免得下次启动还拿它去发登出请求
                                    smp_config.online_fields = None;
                                    let _ = save_config(smp_config);
                                    self.status = Some(AuthStatus::Offline { intercept_url: String::new() });
                                }
                                LogoutResult::Success => {
                                    toast_manager.push(ToastLevel::Success, "退出登录成功");
                                    smp_config.online_fields = None;
                                    let _ = save_config(smp_config);
                                    self.status = Some(AuthStatus::Offline { intercept_url: String::new() });
                                }
                                LogoutResult::Failed { title, visible } => {
                                    let reason = if !visible.is_empty() { visible } else { title };
                                    toast_manager.push(ToastLevel::Error, format!("退出登录失败: {}", reason));
                                }
                                LogoutResult::NoOnlineInfo => {
                                    toast_manager.push(ToastLevel::Warning, "没有缓存在线信息，无法登出");
                                    warn!("没有缓存在线信息，无法登出");
                                }
                                LogoutResult::NetworkError(e) => {
                                    toast_manager.push(ToastLevel::Error, "无法退出登录：网络错误");
                                    error!("网络错误: {}", e);
                                }
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                }
                Err(TryRecvError::Disconnected) => {
                    self.is_processing = false;
                    self.result_rx = None;
                    toast_manager.push(ToastLevel::Error, "线程意外终止");
                    error!("NetOpResult 线程 Disconnected");
                }
            }
        }

        if let Some(rx) = &self.get_intercept_url_result_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.get_intercept_url_result_rx = None;
                    match result {
                        Ok(Some(url)) => {
                            self.intercept_url = url.clone();
                            toast_manager.push(ToastLevel::Success, "获取认证链接成功，正在打开浏览器...");
                            if let Err(e) = open::that(&url) {
                                error!("无法打开浏览器: {}", e);
                                toast_manager.push(ToastLevel::Error, "无法打开默认浏览器");
                            }
                        }
                        Ok(None) => {
                            toast_manager.push(ToastLevel::Warning, "您当前已在线");
                            self.status = Some(AuthStatus::Online);
                        }
                        Err(e) => {
                            error!("获取认证链接失败: {}", e);
                            // 探测不可用时退回门户地址：缓存过的优先，否则用默认门户
                            let origin = smp_config
                                .portal_origin
                                .clone()
                                .unwrap_or_else(|| DEFAULT_PORTAL.to_string());
                            toast_manager.push(
                                ToastLevel::Info,
                                format!("探测不可用，已打开门户认证页: {origin}"),
                            );
                            if let Err(e2) = open::that(&origin) {
                                error!("无法打开浏览器: {}", e2);
                                toast_manager.push(ToastLevel::Error, "无法打开默认浏览器");
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                }
                Err(TryRecvError::Disconnected) => {
                    self.get_intercept_url_result_rx = None;
                    toast_manager.push(ToastLevel::Error, "线程意外终止");
                    error!("get_intercept_url 线程 Disconnected");
                }
            }
        }

        // 6) 验证码窗口（有会话时才显示）
        self.captcha_window(ui, client, toast_manager, smp_config, password);
    }

    /// 验证码输入窗口
    fn captcha_window(
        &mut self,
        ui: &mut egui::Ui,
        client: &Client,
        toast_manager: &mut ToastManager,
        smp_config: &mut SmpConfig,
        password: &str,
    ) {
        if self.login_session.is_none() {
            return;
        }

        let ctx = ui.ctx().clone();
        let mut do_submit = false;
        let mut do_refresh = false;
        let mut do_cancel = false;

        egui::Window::new("输入验证码")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(&ctx, |ui| {
                ui.label("校园网门户要求输入验证码，请照图填写：");
                ui.add_space(6.0);

                match &self.captcha_tex {
                    Some(tex) => {
                        // 验证码图很小，放大 2.5 倍才看得清
                        ui.add(egui::Image::new((tex.id(), tex.size_vec2() * 2.5)));
                    }
                    None => {
                        ui.colored_label(
                            crate::theme::gh::colors(ui.ctx()).warn,
                            "验证码图片加载失败，点“换一张”重试",
                        );
                    }
                }

                ui.add_space(6.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.captcha_input)
                        .hint_text("验证码")
                        .desired_width(120.0),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    do_submit = true;
                }

                if let Some(hint) = &self.captcha_hint {
                    ui.colored_label(crate::theme::gh::colors(ui.ctx()).danger, hint.as_str());
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if self.captcha_refreshing {
                        ui.spinner();
                    }
                    let can_submit = !self.captcha_input.trim().is_empty();
                    if ui.add_enabled(can_submit, egui::Button::new("确定")).clicked() {
                        do_submit = true;
                    }
                    if ui
                        .add_enabled(!self.captcha_refreshing, egui::Button::new("换一张"))
                        .clicked()
                    {
                        do_refresh = true;
                    }
                    if ui.button("取消").clicked() {
                        do_cancel = true;
                    }
                });
            });

        if do_cancel {
            self.clear_captcha();
            toast_manager.push(ToastLevel::Info, "已取消本次登录");
            return;
        }

        if do_refresh {
            if let Some(session) = self.login_session.clone() {
                self.captcha_refreshing = true;
                self.captcha_hint = None;
                let client_clone = client.clone();
                let (tx, rx) = channel();
                self.result_rx = Some(rx);
                std::thread::spawn(move || {
                    let r = fetch_captcha(&client_clone, &session);
                    let _ = tx.send(NetOpResult::CaptchaRefreshed(r));
                });
            }
        }

        if do_submit {
            if let Some(session) = self.login_session.take() {
                let code = self.captcha_input.trim().to_string();
                let client_clone = client.clone();
                let pwd = password.to_string();
                let fmt = smp_config.secret_format;

                self.is_processing = true;
                self.captcha_tex = None;
                self.captcha_input.clear();
                self.captcha_hint = None;

                let (tx, rx) = channel();
                self.result_rx = Some(rx);
                std::thread::spawn(move || {
                    let r = submit_login_with_fallbacks(
                        &client_clone,
                        &session,
                        &pwd,
                        fmt,
                        Some(code.as_str()),
                    );
                    let _ = tx.send(NetOpResult::Login(r));
                });
            }
        }
    }
}