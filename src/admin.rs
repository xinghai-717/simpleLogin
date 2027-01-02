//! 管理员账户
//!
//! 防止别人随手改这台机器上的软件：注册一个管理员账户后，启动就要先登录，
//! 闲置超过「管理员账户登录超时时间」会重新锁上。
//!
//! 账户列表和超时时间存 `%APPDATA%\SimpleLogin\admin.toml`；
//! 密码不进配置文件，交给系统凭据管理器（keyring），和门户密码一个待遇。

use keyring::Entry;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use simple_login::license::{self, Level, LicenseState};

/// 密码在凭据管理器里的服务名，和门户账号的 "SimpleLogin" 分开存
const KEYRING_SERVICE: &str = "SimpleLogin Admin";

pub const DEFAULT_TIMEOUT: u64 = 60;
pub const MIN_TIMEOUT: u64 = 15;
pub const MAX_TIMEOUT: u64 = 180;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminAccount {
    pub username: String,
    /// 注册时间（Unix 秒）
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminFile {
    #[serde(default = "default_timeout")]
    timeout_secs: u64,
    #[serde(default)]
    accounts: Vec<AdminAccount>,
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT
}

impl Default for AdminFile {
    fn default() -> Self {
        Self {
            timeout_secs: DEFAULT_TIMEOUT,
            accounts: Vec::new(),
        }
    }
}

pub fn store_path() -> PathBuf {
    license::data_dir().join("admin.toml")
}

fn load_file() -> AdminFile {
    let path = store_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return AdminFile::default();
    };
    match toml::from_str::<AdminFile>(&text) {
        Ok(mut file) => {
            file.timeout_secs = file.timeout_secs.clamp(MIN_TIMEOUT, MAX_TIMEOUT);
            file
        }
        Err(e) => {
            tracing::error!("管理员配置解析失败，按默认处理: {}", e);
            AdminFile::default()
        }
    }
}

fn save_file(file: &AdminFile) -> Result<(), String> {
    let path = store_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let text = toml::to_string_pretty(file).map_err(|e| format!("序列化失败: {e}"))?;
    std::fs::write(&path, text).map_err(|e| format!("写入失败: {e}"))
}

fn password_entry(username: &str) -> Result<Entry, String> {
    Entry::new(KEYRING_SERVICE, username).map_err(|e| format!("创建凭据条目失败: {e}"))
}

fn save_password(username: &str, password: &str) -> Result<(), String> {
    password_entry(username)?
        .set_password(password)
        .map_err(|e| format!("保存密码失败: {e}"))
}

pub fn load_password(username: &str) -> Result<Option<String>, String> {
    match password_entry(username)?.get_password() {
        Ok(pwd) => Ok(Some(pwd)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("读取密码失败: {e}")),
    }
}

fn delete_password(username: &str) {
    if let Ok(entry) = password_entry(username) {
        match entry.delete_credential() {
            Ok(_) | Err(keyring::Error::NoEntry) => {}
            Err(e) => tracing::warn!("删除管理员密码失败: {}", e),
        }
    }
}

/// 用户名只允许英文大小写、数字、下划线
pub fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strength {
    Weak,
    Medium,
    Strong,
}

impl Strength {
    pub fn label(self) -> &'static str {
        match self {
            Strength::Weak => "弱",
            Strength::Medium => "中",
            Strength::Strong => "强",
        }
    }

    /// 亮几格
    pub fn level(self) -> usize {
        match self {
            Strength::Weak => 1,
            Strength::Medium => 2,
            Strength::Strong => 3,
        }
    }
}

/// 粗略的强度评估：长度 + 字符种类，够界面提示用
pub fn strength_of(password: &str) -> Strength {
    let len = password.chars().count();
    if len == 0 {
        return Strength::Weak;
    }
    let classes = [
        password.chars().any(|c| c.is_ascii_lowercase()),
        password.chars().any(|c| c.is_ascii_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .iter()
    .filter(|x| **x)
    .count();

    if len >= 12 && classes >= 3 {
        Strength::Strong
    } else if len >= 8 && classes >= 2 {
        Strength::Medium
    } else if len >= 6 && classes >= 2 {
        Strength::Medium
    } else {
        Strength::Weak
    }
}

/// 表单状态，注册和更改共用
#[derive(Debug, Default)]
pub struct FormState {
    pub username: String,
    pub old_password: String,
    pub password: String,
    pub confirm: String,
    pub show_password: bool,
    pub error: Option<String>,
}

impl FormState {
    pub fn clear(&mut self) {
        *self = FormState::default();
    }
}

/// 「管理管理员账户」里点「更改」后的编辑态：
/// 用户名直接改，密码框预填当前密码，保存即覆盖
#[derive(Debug, Default)]
pub struct ManageEdit {
    pub editing: bool,
    /// 改之前那个用户名，用来判断是改名还是只改密码
    pub source: Option<String>,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub error: Option<String>,
}

/// 「删除管理员账户」界面的输入与状态（#25）
#[derive(Debug, Clone, Default)]
pub struct DeleteState {
    /// 要删的是哪个账户
    pub target: String,
    pub password: String,
    /// 用户照着抄的那句确认文本
    pub confirm: String,
    pub show_password: bool,
    pub error: Option<String>,
}

impl DeleteState {
    pub fn clear(&mut self) {
        self.password.clear();
        self.confirm.clear();
        self.show_password = false;
        self.error = None;
    }
}

impl ManageEdit {
    pub fn clear(&mut self) {
        *self = ManageEdit::default();
    }
}

/// 当前盖在最上层的界面
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    /// 登录管理员账户（整窗覆盖）
    Login,
    /// 注册管理员账户（整窗覆盖）
    Register,
    /// 更改管理员账户（只盖内容区，左侧导航还在）
    Change,
    /// 管理管理员账户（整窗覆盖）
    Manage,
    /// 删除管理员账户（只盖内容区，左侧导航还在）
    Delete,
}

impl Overlay {
    /// 是不是要把整个窗口都盖住
    pub fn is_full(self) -> bool {
        !matches!(self, Overlay::Change | Overlay::Delete)
    }
}

pub struct AdminState {
    pub accounts: Vec<AdminAccount>,
    pub timeout_secs: u64,
    pub overlay: Option<Overlay>,
    pub register: FormState,
    pub change: FormState,
    pub login: FormState,
    pub manage_selected: usize,
    pub manage_reveal: bool,
    /// 管理界面里「显示」时缓存的明文密码，避免每帧都去读凭据管理器
    pub manage_password: Option<String>,
    /// 管理界面里的编辑态（点「更改」之后）
    pub manage_edit: ManageEdit,
    /// 删除账户时填的密码与确认文字
    pub delete: DeleteState,
    /// 已解锁的截止时间；None 表示没解锁
    unlocked_until: Option<Instant>,
    /// L3 授权登录：这次会话永不过期
    permanent: bool,
    /// 本次登录是不是用授权文件进来的（只影响本次会话，退出即失效）
    session_from_license: bool,
    /// 授权登录用的等级，只用来在界面上说明这次会话的性质
    license_session_level: Option<Level>,
    /// 解锁后最近一次操作时间
    last_activity: Instant,
    /// 登录页点标题的次数
    title_clicks: u32,
    title_click_at: Option<Instant>,
    /// 隐藏的「使用授权文件登录」按钮是否出现
    pub license_login_visible: bool,
    /// 当前登录的管理员名字（界面显示用）
    pub active_user: Option<String>,
    /// 最近一次通过授权文件登录的等级说明
    pub license_login_note: Option<String>,
}

impl AdminState {
    pub fn new() -> Self {
        let file = load_file();
        let has_accounts = !file.accounts.is_empty();
        let mut state = Self {
            accounts: file.accounts,
            timeout_secs: file.timeout_secs,
            overlay: None,
            register: FormState::default(),
            change: FormState::default(),
            login: FormState::default(),
            manage_selected: 0,
            manage_reveal: false,
            manage_password: None,
            manage_edit: ManageEdit::default(),
            delete: DeleteState::default(),
            unlocked_until: None,
            permanent: false,
            session_from_license: false,
            license_session_level: None,
            last_activity: Instant::now(),
            title_clicks: 0,
            title_click_at: None,
            license_login_visible: false,
            active_user: None,
            license_login_note: None,
        };
        // 有账户就先锁着，等启动动画放完再弹登录（overlay 在 splash 之后才画）
        if has_accounts {
            state.overlay = Some(Overlay::Login);
            tracing::info!("检测到管理员账户，启动后需要登录");
        }
        state
    }

    pub fn has_accounts(&self) -> bool {
        !self.accounts.is_empty()
    }

    pub fn authenticated(&self) -> bool {
        self.permanent
            || self
                .unlocked_until
                .is_some_and(|until| Instant::now() < until)
    }

    /// 记录一次操作，闲置计时从这一刻重新算
    pub fn touch(&mut self) {
        if self.authenticated() && !self.permanent {
            self.last_activity = Instant::now();
        }
    }

    /// 闲置超过超时时间就重新锁上
    ///
    /// 注意这里不能用 `authenticated()` 做早退判断：时间一到它就是 false 了，
    /// 早退就永远走不到 `lock()`，表现成「已经退出登录，但界面还开着能改设置」。
    /// 只要还有计时登录（`unlocked_until` 非空）就一直盯着。
    pub fn tick(&mut self) {
        if self.permanent || self.unlocked_until.is_none() {
            return;
        }
        let timeout = Duration::from_secs(self.timeout_secs.clamp(MIN_TIMEOUT, MAX_TIMEOUT));
        if self.last_activity.elapsed() >= timeout {
            tracing::info!("管理员账户闲置超过 {} 秒，重新锁定", self.timeout_secs);
            self.lock();
        }
    }

    /// 计时登录还在跑：界面得按点醒过来，到时间才能立刻锁上
    pub fn awaiting_timeout(&self) -> bool {
        !self.permanent && self.unlocked_until.is_some()
    }

    /// 兜底锁定：登录态已经没了却还没摆遮罩（超时、异常状态），补上登录遮罩
    pub fn ensure_locked(&mut self) {
        if self.has_accounts() && !self.authenticated() && self.overlay != Some(Overlay::Login) {
            tracing::info!("检测到未登录状态，立即锁定界面");
            self.lock();
        }
    }

    fn lock(&mut self) {
        self.unlocked_until = None;
        self.permanent = false;
        self.active_user = None;
        self.login.clear();
        // 锁回去之后，授权登录的后门按钮也不该继续摆着
        self.session_from_license = false;
        self.license_session_level = None;
        self.license_login_visible = false;
        self.title_clicks = 0;
        self.title_click_at = None;
        self.manage_edit.clear();
        self.manage_password = None;
        self.overlay = Some(Overlay::Login);
    }

    fn unlock_for_timeout(&mut self, username: &str) {
        self.unlocked_until =
            Some(Instant::now() + Duration::from_secs(self.timeout_secs.clamp(MIN_TIMEOUT, MAX_TIMEOUT)));
        self.permanent = false;
        self.session_from_license = false;
        self.license_session_level = None;
        self.last_activity = Instant::now();
        self.active_user = Some(username.to_string());
    }

    pub fn set_timeout(&mut self, secs: u64) -> Result<(), String> {
        let secs = secs.clamp(MIN_TIMEOUT, MAX_TIMEOUT);
        let mut file = load_file();
        file.timeout_secs = secs;
        save_file(&file)?;
        self.timeout_secs = secs;
        // 已经登录的话按新时长续上；授权会话要原样保留身份，别被当成密码登录
        if let Some(user) = self.active_user.clone() {
            if !self.permanent && self.authenticated() {
                let from_license = self.session_from_license;
                let level = self.license_session_level;
                self.unlock_for_timeout(&user);
                if from_license {
                    self.session_from_license = true;
                    self.license_session_level = level;
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ 打开界面
    pub fn open_register(&mut self, toast: &mut crate::widgets::ToastManager) {
        if self.has_accounts() && !self.authenticated() {
            toast.push(crate::widgets::ToastLevel::Warning, "请先登录管理员账户");
            return;
        }
        self.register.clear();
        self.overlay = Some(Overlay::Register);
    }

    /// 手动打开登录界面（已经有账户、当前没登录时用）
    pub fn open_login(&mut self) {
        self.login.clear();
        self.overlay = Some(Overlay::Login);
    }

    /// 退出登录：账号还在，所以直接锁回登录界面
    pub fn logout(&mut self) {
        if self.session_from_license {
            tracing::info!("授权登录的会话已结束：退出后需重新选择授权文件");
        }
        tracing::info!("管理员退出登录");
        self.permanent = false;
        self.unlocked_until = None;
        self.last_activity = Instant::now();
        self.active_user = None;
        self.license_login_note = None;
        self.manage_password = None;
        self.session_from_license = false;
        // 后门入口一并收起来：想再用授权登录，得重新点标题 10 次
        self.license_login_visible = false;
        self.title_clicks = 0;
        self.title_click_at = None;
        self.login.clear();
        if self.has_accounts() {
            self.overlay = Some(Overlay::Login);
        }
    }

    /// 本次登录是不是靠授权文件进来的（只对本次会话有效，不落盘）
    pub fn license_session(&self) -> bool {
        self.session_from_license
    }

    /// 授权登录用的等级（L3 永不过期、L2 照常超时），密码登录时为 None
    pub fn license_session_level(&self) -> Option<Level> {
        self.license_session_level
    }

    /// 打开「删除管理员账户」：不指定就删当前登录的那个（#25）
    pub fn open_delete(&mut self, username: Option<&str>) {
        // 不指定删谁就是「删我自己」，授权会话没有自己，直接不认
        if username.is_none() && self.license_session() {
            return;
        }
        let target = username
            .map(|name| name.to_string())
            .or_else(|| {
                self.active_user
                    .clone()
                    .filter(|user| !user.starts_with("授权:"))
            })
            .or_else(|| self.accounts.first().map(|acc| acc.username.clone()));
        let Some(target) = target else {
            return;
        };
        self.delete = DeleteState {
            target,
            ..DeleteState::default()
        };
        self.overlay = Some(Overlay::Delete);
    }

    pub fn delete_cancel(&mut self) {
        self.delete.clear();
        self.overlay = None;
    }

    /// 密码对上、确认文字也对上，才真的把账户删掉
    pub fn delete_submit(&mut self, toast: &mut crate::widgets::ToastManager) {
        let target = self.delete.target.clone();
        if target.is_empty() {
            return;
        }

        // 授权文件登录不需要这两关：会话里没有目标账户的密码，
        // 维护者也不该被一句要照抄的中文拦在这里
        if self.license_session() {
            return self.delete_commit(target, toast);
        }

        // 密码存在凭据管理器里；万一那条丢了（换机器、被清理），
        // 就不再拦着，让确认文字这一关兜住
        match load_password(&target) {
            Ok(Some(saved)) if saved != self.delete.password => {
                self.delete.error = Some("密码错误".into());
                toast.push(crate::widgets::ToastLevel::Error, "删除失败,原因:密码错误");
                return;
            }
            Ok(_) => {}
            Err(e) => {
                self.delete.error = Some(e.clone());
                toast.push(
                    crate::widgets::ToastLevel::Error,
                    format!("删除失败,原因:{e}"),
                );
                return;
            }
        }

        let expect = format!("我确定要删除{target}这个管理员账户");
        if self.delete.confirm.trim() != expect {
            self.delete.error = Some(format!("请输入：{expect}"));
            return;
        }

        self.delete_commit(target, toast);
    }

    /// 真正落盘那一步：删记录、清凭据、收掉可能残留的会话
    fn delete_commit(&mut self, target: String, toast: &mut crate::widgets::ToastManager) {
        let mut file = load_file();
        let before = file.accounts.len();
        file.accounts.retain(|acc| acc.username != target);
        if file.accounts.len() == before {
            self.delete.error = Some("找不到这个管理员账户".into());
            toast.push(
                crate::widgets::ToastLevel::Error,
                "删除失败,原因:找不到这个管理员账户",
            );
            return;
        }
        if let Err(e) = save_file(&file) {
            self.delete.error = Some(e.clone());
            toast.push(
                crate::widgets::ToastLevel::Error,
                format!("删除失败,原因:{e}"),
            );
            return;
        }

        delete_password(&target);
        self.accounts = file.accounts;
        // 删的是自己：会话一并收掉，免得还留着一个已不存在的账户在登录态
        if self.active_user.as_deref() == Some(target.as_str()) {
            self.permanent = false;
            self.unlocked_until = None;
            self.active_user = None;
            self.session_from_license = false;
            self.license_session_level = None;
            self.license_login_note = None;
        }
        self.delete.clear();
        self.overlay = if self.accounts.is_empty() {
            None
        } else {
            Some(Overlay::Login)
        };
        toast.push(crate::widgets::ToastLevel::Success, "删除成功");
    }

    pub fn open_change(&mut self, username: Option<&str>) {
        // 授权会话里没有「本人账户」这个概念，界面上也不给入口；
        // 真被调到就当没这回事，免得把授权者的名字灌进表单
        if username.is_none() && self.license_session() {
            return;
        }
        self.change.clear();
        // 授权文件登录时 active_user 是「授权:张三」这种虚身份，
        // 这里回落到真正的管理员账号，免得用户还得自己敲名字
        let fallback = self
            .active_user
            .clone()
            .filter(|u| !u.starts_with("授权:"))
            .or_else(|| self.accounts.first().map(|a| a.username.clone()));
        if let Some(name) = username {
            self.change.username = name.to_string();
        } else if let Some(name) = fallback {
            self.change.username = name;
        }
        self.change.error = None;
        self.overlay = Some(Overlay::Change);
    }

    pub fn open_manage(&mut self, toast: &mut crate::widgets::ToastManager) {
        if self.has_accounts() && !self.authenticated() {
            toast.push(crate::widgets::ToastLevel::Warning, "请先登录管理员账户");
            return;
        }
        self.manage_selected = 0;
        self.manage_reveal = false;
        self.manage_password = None;
        self.manage_edit.clear();
        self.overlay = Some(Overlay::Manage);
    }

    /// 管理界面点「更改」：把当前账户的用户名和密码填进编辑框（密码直接预填）
    pub fn open_manage_edit(&mut self, toast: &mut crate::widgets::ToastManager) {
        let idx = self
            .manage_selected
            .min(self.accounts.len().saturating_sub(1));
        let Some(account) = self.accounts.get(idx).cloned() else {
            toast.push(crate::widgets::ToastLevel::Warning, "还没有管理员账户");
            return;
        };
        let password = match load_password(&account.username) {
            Ok(Some(pwd)) => pwd,
            Ok(None) => {
                toast.push(
                    crate::widgets::ToastLevel::Error,
                    "这个账户的密码丢了，请重新注册",
                );
                return;
            }
            Err(e) => {
                toast.push(crate::widgets::ToastLevel::Error, e);
                return;
            }
        };
        self.manage_edit = ManageEdit {
            editing: true,
            source: Some(account.username.clone()),
            username: account.username,
            password,
            show_password: false,
            error: None,
        };
        self.manage_reveal = false;
        self.manage_password = None;
    }

    /// 「取消更改」：退回点「更改」之前的账号信息界面
    pub fn manage_edit_cancel(&mut self) {
        self.manage_edit.clear();
        self.manage_password = None;
        self.manage_reveal = false;
    }

    /// 「保存更改」：用户名可以一起改，密码按输入框里的覆盖
    pub fn manage_edit_submit(&mut self, toast: &mut crate::widgets::ToastManager) {
        if !self.manage_edit.editing {
            return;
        }
        let Some(source) = self.manage_edit.source.clone() else {
            self.manage_edit.clear();
            return;
        };
        let new_name = self.manage_edit.username.trim().to_string();
        let new_pw = self.manage_edit.password.clone();

        if !valid_username(&new_name) {
            self.manage_edit.error = Some("用户名只能包含英文大小写、数字和下划线".into());
            return;
        }
        if new_name != source && self.accounts.iter().any(|a| a.username == new_name) {
            self.manage_edit.error = Some("这个用户名已经注册过了".into());
            return;
        }
        if new_pw.chars().count() < 6 {
            self.manage_edit.error = Some("密码至少 6 位".into());
            return;
        }

        // 新名字先写进凭据管理器；改名成功后再动配置文件，失败能回滚
        if let Err(e) = save_password(&new_name, &new_pw) {
            self.manage_edit.error = Some(e);
            return;
        }
        if new_name != source {
            let mut file = load_file();
            let mut hit = false;
            for acc in file.accounts.iter_mut() {
                if acc.username == source {
                    acc.username = new_name.clone();
                    hit = true;
                }
            }
            if !hit || save_file(&file).is_err() {
                // 回滚：把旧账户的密码写回去，去掉新建的那个
                if let Err(e) = save_password(&source, &new_pw) {
                    tracing::error!("回滚管理员密码失败: {}", e);
                }
                delete_password(&new_name);
                self.manage_edit.error = Some("保存管理员账户失败".into());
                return;
            }
            delete_password(&source);
            self.accounts = file.accounts;
            if self.active_user.as_deref() == Some(source.as_str()) {
                self.active_user = Some(new_name.clone());
            }
            tracing::info!("管理员账户改名: {} -> {}", source, new_name);
            toast.push(
                crate::widgets::ToastLevel::Success,
                format!("已把 {source} 改名为 {new_name}"),
            );
        } else {
            tracing::info!("重置管理员账户密码: {}", new_name);
            toast.push(
                crate::widgets::ToastLevel::Success,
                format!("{new_name} 的密码已更新"),
            );
        }
        self.manage_edit.clear();
        self.manage_reveal = false;
        self.manage_password = None;
    }

    pub fn close_overlay(&mut self) {
        self.overlay = None;
        self.manage_password = None;
        self.manage_edit.clear();
        self.delete.clear();
        self.register.clear();
        self.change.clear();
        self.login.clear();
    }

    // ------------------------------------------------------------------ 注册 / 更改 / 登录
    pub fn register_submit(&mut self, toast: &mut crate::widgets::ToastManager) {
        let name = self.register.username.trim().to_string();
        let pw = self.register.password.clone();
        let confirm = self.register.confirm.clone();

        if !valid_username(&name) {
            self.register.error = Some("用户名只能包含英文大小写、数字和下划线".into());
            return;
        }
        if self.accounts.iter().any(|a| a.username == name) {
            self.register.error = Some("这个用户名已经注册过了".into());
            return;
        }
        if pw.chars().count() < 6 {
            self.register.error = Some("密码至少 6 位".into());
            return;
        }
        if pw != confirm {
            self.register.error = Some("两次输入的密码不一致".into());
            return;
        }
        if let Err(e) = save_password(&name, &pw) {
            self.register.error = Some(e);
            return;
        }

        let account = AdminAccount {
            username: name.clone(),
            created_at: license::now_unix(),
        };
        let mut file = load_file();
        file.accounts.push(account.clone());
        file.timeout_secs = self.timeout_secs;
        if let Err(e) = save_file(&file) {
            delete_password(&name);
            self.register.error = Some(e);
            return;
        }

        self.accounts = file.accounts;
        self.register.clear();
        self.overlay = None;
        self.unlock_for_timeout(&name);
        tracing::info!("注册管理员账户: {}", name);
        toast.push(
            crate::widgets::ToastLevel::Success,
            format!("管理员账户 {name} 注册成功"),
        );
    }

    pub fn change_submit(&mut self, toast: &mut crate::widgets::ToastManager) {
        let name = self.change.username.trim().to_string();
        let old = self.change.old_password.clone();
        let new = self.change.password.clone();
        let confirm = self.change.confirm.clone();

        if !self.accounts.iter().any(|a| a.username == name) {
            self.change.error = Some("没有这个管理员账户".into());
            return;
        }
        // 已经登录的管理员改自己、或者本来就是用授权文件（L3/L2）进来的，不再要求旧密码
        let license_session = self.permanent
            || self
                .active_user
                .as_deref()
                .is_some_and(|u| u.starts_with("授权:"));
        let trusted = self.authenticated()
            && (self.active_user.as_deref() == Some(name.as_str()) || license_session);
        if !trusted {
            match load_password(&name) {
                Ok(Some(saved)) if saved == old => {}
                Ok(_) => {
                    self.change.error = Some("旧密码不对".into());
                    return;
                }
                Err(e) => {
                    self.change.error = Some(e);
                    return;
                }
            }
        }
        if new.chars().count() < 6 {
            self.change.error = Some("新密码至少 6 位".into());
            return;
        }
        if !confirm.is_empty() && new != confirm {
            self.change.error = Some("两次输入的新密码不一致".into());
            return;
        }
        if let Err(e) = save_password(&name, &new) {
            self.change.error = Some(e);
            return;
        }

        self.change.clear();
        self.overlay = None;
        tracing::info!("更改管理员账户密码: {}", name);
        toast.push(
            crate::widgets::ToastLevel::Success,
            format!("{name} 的密码已更新"),
        );
    }

    pub fn login_submit(&mut self, toast: &mut crate::widgets::ToastManager) {
        let name = self.login.username.trim().to_string();
        if name.is_empty() {
            self.login.error = Some("请输入用户名".into());
            return;
        }
        if !self.accounts.iter().any(|a| a.username == name) {
            self.login.error = Some("用户名或密码错误".into());
            return;
        }
        match load_password(&name) {
            Ok(Some(saved)) if saved == self.login.password => {
                self.unlock_for_timeout(&name);
                self.login.clear();
                self.license_login_note = None;
                self.overlay = None;
                tracing::info!("管理员 {} 登录成功", name);
                toast.push(
                    crate::widgets::ToastLevel::Success,
                    format!("管理员 {name} 登录成功"),
                );
            }
            Ok(Some(_)) => {
                self.login.error = Some("用户名或密码错误".into());
            }
            Ok(None) => {
                self.login.error = Some("这个账户的密码丢了，请重新注册".into());
            }
            Err(e) => {
                self.login.error = Some(e);
            }
        }
    }

    /// 隐藏的授权文件登录：L3 直接进且不过期，L2 进但照常超时，L1 不给进。
    /// 这条通道只对「本次会话」有效：不写盘，退出登录或关掉软件后得重新选文件。
    pub fn license_login(&mut self, toast: &mut crate::widgets::ToastManager) {
        // 已经用密码登录过了，没必要再走一次授权登录，也别覆盖当前身份
        if self.authenticated() {
            toast.push(
                crate::widgets::ToastLevel::Info,
                "当前已是管理员会话，无需再用授权文件登录",
            );
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("证书链", &["lc"])
            .pick_file()
        else {
            return;
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                toast.push(
                    crate::widgets::ToastLevel::Error,
                    format!("读取授权文件失败: {e}"),
                );
                return;
            }
        };

        // 先看这份证书是不是被拉黑了：本地缓存就够，不联网也能拦，
        // 不然被作废的证书还能拿着授权文件登录管理员
        if let LicenseState::Valid(license) = license::state_from_text(&text)
            && let Some((subject, reason, by_parent)) =
                simple_login::banlist::cached_hit(&license.chain)
        {
            let msg = simple_login::banlist::banned_message(&subject, &reason, by_parent);
            tracing::warn!("授权登录被拒：{msg}");
            toast.push(crate::widgets::ToastLevel::Error, msg);
            return;
        }

        match license::state_from_text(&text) {
            LicenseState::Valid(claims) => match claims.level() {
                Level::L3Owner => {
                    self.permanent = true;
                    self.unlocked_until = None;
                    self.session_from_license = true;
                    self.license_session_level = Some(Level::L3Owner);
                    self.last_activity = Instant::now();
                    self.active_user = Some(format!("授权:{}", claims.licensee));
                    self.license_login_note =
                        Some(format!("本次登录由 L3-Owner 授权（{}）解锁，不会超时", claims.licensee));
                    self.login.clear();
                    self.overlay = None;
                    tracing::info!(
                        "使用 L3-Owner 授权登录管理员（仅本次会话有效），被授权人 {}",
                        claims.licensee
                    );
                    toast.push(
                        crate::widgets::ToastLevel::Success,
                        format!("已用 L3-Owner 授权登录（{}）", claims.licensee),
                    );
                }
                Level::L2Admin => {
                    let user = format!("授权:{}", claims.licensee);
                    self.unlock_for_timeout(&user);
                    self.session_from_license = true;
                    self.license_session_level = Some(Level::L2Admin);
                    self.license_login_note = Some(format!(
                        "本次登录由 L2-Admin 授权（{}）解锁，闲置 {} 秒后会重新锁定",
                        claims.licensee, self.timeout_secs
                    ));
                    self.login.clear();
                    self.overlay = None;
                    tracing::info!(
                        "使用 L2-Admin 授权登录管理员（仅本次会话有效），被授权人 {}",
                        claims.licensee
                    );
                    toast.push(
                        crate::widgets::ToastLevel::Success,
                        format!("已用 L2-Admin 授权登录（{}）", claims.licensee),
                    );
                }
                // L2.5 只是多了一条「能签发 L2」的权利，登录权限跟 L2 一模一样（issue #39）
                Level::L2_5IssueAdmin => {
                    let user = format!("授权:{}", claims.licensee);
                    self.unlock_for_timeout(&user);
                    self.session_from_license = true;
                    self.license_session_level = Some(Level::L2_5IssueAdmin);
                    self.license_login_note = Some(format!(
                        "本次登录由 L2.5-IssueAdmin 授权（{}）解锁，闲置 {} 秒后会重新锁定",
                        claims.licensee, self.timeout_secs
                    ));
                    self.login.clear();
                    self.overlay = None;
                    tracing::info!(
                        "使用 L2.5-IssueAdmin 授权登录管理员（仅本次会话有效），被授权人 {}",
                        claims.licensee
                    );
                    toast.push(
                        crate::widgets::ToastLevel::Success,
                        format!("已用 L2.5-IssueAdmin 授权登录（{}）", claims.licensee),
                    );
                }
                Level::L1User => {
                    tracing::warn!("L1-User 授权不足以登录管理员");
                    toast.push(crate::widgets::ToastLevel::Error, "授权等级低,登录失败");
                }
            },
            LicenseState::Expired(claims) => {
                let when = claims.exp.map(license::format_time).unwrap_or_default();
                toast.push(
                    crate::widgets::ToastLevel::Error,
                    format!("授权已于 {when} 到期,登录失败"),
                );
            }
            LicenseState::Invalid(reason) => {
                toast.push(
                    crate::widgets::ToastLevel::Error,
                    format!("授权无效: {reason}"),
                );
            }
            LicenseState::Missing => {
                toast.push(crate::widgets::ToastLevel::Error, "授权等级低,登录失败");
            }
        }
    }

    /// 登录页标题点 10 次（间隔不超过 1 秒）露出「使用授权文件登录」
    pub fn click_title(&mut self) {
        let now = Instant::now();
        if self
            .title_click_at
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(1))
        {
            self.title_clicks = 0;
        }
        self.title_click_at = Some(now);
        self.title_clicks += 1;
        if self.title_clicks >= 10 {
            self.title_clicks = 0;
            self.license_login_visible = true;
        }
    }

    pub fn format_created(ts: i64) -> String {
        let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(ts) else {
            return "未知时间".to_string();
        };
        let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
        let dt = dt.to_offset(offset);
        format!(
            "日期:{:04}-{:02}-{:02} 时间:{:02}:{:02}:{:02}",
            dt.year(),
            u8::from(dt.month()),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        )
    }
}

impl Default for AdminState {
    fn default() -> Self {
        Self::new()
    }
}