use std::time::Instant;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use reqwest::blocking::Client;
use simple_login::smp::{do_login, LoginResult, LoginParams};
use crate::smp::SmpConfig;

/// 挂起这么久之后自动放行一轮重试
///
/// 网关偶尔会整段静默丢包，公网探针拿不到任何响应，这时候重试必然失败、
/// 很快就把次数耗尽；但等网关恢复后它是会重新给跳转页的，所以不能真的
/// 永久放弃，否则用户只能手动点上线。
const SUSPEND_RETRY_COOLDOWN: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoLoginState {
    /// 空闲状态：在线，静静等待下一次掉线
    Idle,
    /// 重连中：发现掉线，正在尝试自动登录
    Reconnecting,
    /// 已挂起：连续失败次数过多，不再自动重试
    Suspended,
}

/// 自动登录管理器抛出给主线程的事件
pub enum AutoLoginEvent {
    ReconnectSuccess {
        online_fields: std::collections::HashMap<String, String>,
        portal_origin: String,
        auth_cache: std::collections::HashMap<String, String>,
    },
    ReconnectFailed(String),
    RetriesExhausted,
}

pub struct AutoLoginManager {
    pub state: AutoLoginState,
    last_auto_login_attempt: Instant,
    try_login_attempts: u32,
    result_rx: Option<Receiver<LoginResult>>,
    /// 本轮连续失败是否已经提醒过，避免同一个失败周期反复弹提示
    exhausted_reported: bool,
    /// 因为要输验证码而挂起：这种只能人来处理，不要自动放行
    suspended_for_captcha: bool,
}

impl AutoLoginManager {
    pub fn new() -> Self {
        Self {
            state: AutoLoginState::Idle,
            last_auto_login_attempt: Instant::now(),
            try_login_attempts: 0,
            result_rx: None,
            exhausted_reported: false,
            suspended_for_captcha: false,
        }
    }

    /// 用户手动登录成功时，外部需要调用此方法唤醒
    pub fn resume(&mut self) {
        self.state = AutoLoginState::Idle;
        self.try_login_attempts = 0;
        self.last_auto_login_attempt = Instant::now();
        self.result_rx = None;
        self.exhausted_reported = false;
        self.suspended_for_captcha = false;
    }

    pub fn tick(
        &mut self,
        client: &Client,
        config: &SmpConfig,
        is_offline: bool,
        username: &str,
        password: &str,
    ) -> Vec<AutoLoginEvent> {
        let mut events = Vec::new();

        // 如果网络自己恢复了（或者用户手动登录了），立刻打断重连并重置状态
        if !is_offline {
            if self.state == AutoLoginState::Reconnecting {
                // 放弃后台线程的结果
                self.result_rx = None;
            }
            if self.state != AutoLoginState::Suspended {
                self.state = AutoLoginState::Idle;
            }
            self.try_login_attempts = 0;
            self.exhausted_reported = false;
            self.suspended_for_captcha = false;
            // 刷新计时器，防止刚掉线时因为计时器太旧而立刻发起请求
            self.last_auto_login_attempt = Instant::now();
            return events;
        }

        // 没有账号密码就不可能登录成功。首次启动还没填账号时直接跳过，
        // 否则会拿空账号去撞门户，每次重试都在界面上弹一次报错。
        if username.trim().is_empty() || password.trim().is_empty() {
            self.last_auto_login_attempt = Instant::now();
            return events;
        }

        match self.state {
            AutoLoginState::Idle => {
                // 冷却 3 秒，且判断失败次数上限
                if self.last_auto_login_attempt.elapsed().as_secs() >= 3 {
                    if self.try_login_attempts >= 5 {
                        self.state = AutoLoginState::Suspended;
                        // 同一个失败周期只提醒一次
                        if !self.exhausted_reported {
                            self.exhausted_reported = true;
                            events.push(AutoLoginEvent::RetriesExhausted);
                        }
                        return events;
                    }

                    self.last_auto_login_attempt = Instant::now();
                    self.state = AutoLoginState::Reconnecting;

                    // 门户把会话扫掉时客户端拿不到任何原因：状态探测只能看出「不在线」。
                    // 最常见的两种是账号最大设备数上限和登录时长超时，日志里把话说明白，
                    // 免得用户以为是软件自己掉线
                    tracing::warn!(
                        "被网关强制下线（未知原因）：大概率是到达账号最大设备数上限，或者登录时间超时，正在重新连接"
                    );

                    let client_clone = client.clone();
                    let params = LoginParams {
                        username: username.to_string(),
                        password: password.to_string(),
                        secret_format: config.secret_format.clone(),
                        portal_origin: config.portal_origin.clone(),
                        auth_cache: config.auth_cache.clone(),
                        default_auth_url: config.auth_url.clone(),
                        bypass_captcha: config.bypass_captcha.unwrap_or(false),
                    };
                    let (tx, rx) = channel();
                    self.result_rx = Some(rx);

                    std::thread::spawn(move || {
                        let _ = tx.send(do_login(&client_clone, params));
                    });
                }
            }

            AutoLoginState::Reconnecting => {
                if let Some(rx) = &self.result_rx {
                    match rx.try_recv() {
                        Ok(result) => {
                            self.result_rx = None;
                            self.state = AutoLoginState::Idle;

                            match result {
                                LoginResult::AlreadyOnline => {
                                    self.try_login_attempts = 0;
                                    self.exhausted_reported = false;
                                }
                                LoginResult::Success { online_fields, portal_origin, auth_cache, .. } => {
                                    self.try_login_attempts = 0;
                                    self.exhausted_reported = false;
                                    events.push(AutoLoginEvent::ReconnectSuccess {
                                        online_fields,
                                        portal_origin,
                                        auth_cache,
                                    });
                                }
                                LoginResult::Failed { title, visible } => {
                                    self.try_login_attempts += 1;
                                    let reason = if !visible.is_empty() { visible } else { title };
                                    events.push(AutoLoginEvent::ReconnectFailed(reason));
                                }
                                LoginResult::NetworkError(e) => {
                                    self.try_login_attempts += 1;
                                    events.push(AutoLoginEvent::ReconnectFailed(e.to_string()));
                                }
                                LoginResult::MissingModule => {
                                    self.try_login_attempts += 1;
                                    events.push(AutoLoginEvent::ReconnectFailed("模数丢失".to_string()));
                                }
                                LoginResult::CaptchaRequired { message } => {
                                    // 验证码只能人来填，重试多少次都没用，直接挂起等手动登录
                                    self.try_login_attempts = 5;
                                    self.state = AutoLoginState::Suspended;
                                    self.suspended_for_captcha = true;
                                    self.exhausted_reported = true;
                                    events.push(AutoLoginEvent::ReconnectFailed(message));
                                }
                            }

                            // 请求结束后，如果失败次数达到 5 次，立刻挂起
                            if self.try_login_attempts >= 5 {
                                self.state = AutoLoginState::Suspended;
                                // 同一个失败周期只提醒一次
                                if !self.exhausted_reported {
                                    self.exhausted_reported = true;
                                    events.push(AutoLoginEvent::RetriesExhausted);
                                }
                            }
                        }
                        Err(TryRecvError::Empty) => {}
                        Err(TryRecvError::Disconnected) => {
                            // 线程崩溃：更新计时器，防止立刻发起下一次重试
                            self.result_rx = None;
                            self.state = AutoLoginState::Idle;
                            self.try_login_attempts += 1;
                            self.last_auto_login_attempt = Instant::now();
                        }
                    }
                }
            }

            AutoLoginState::Suspended => {
                // 因验证码挂起的只能等用户手动登录；其他原因挂起就冷却一轮再试，
                // 免得网关恢复之后还一直干等着
                if !self.suspended_for_captcha
                    && self.last_auto_login_attempt.elapsed().as_secs() >= SUSPEND_RETRY_COOLDOWN
                {
                    self.state = AutoLoginState::Idle;
                    self.try_login_attempts = 0;
                    self.last_auto_login_attempt = Instant::now();
                }
            }
        }
        events
    }
}