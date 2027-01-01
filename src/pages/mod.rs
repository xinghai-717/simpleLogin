pub mod home;
pub mod account;
pub mod notice;
pub mod settings;
pub mod about;
pub mod logs;
pub mod admin_overlay;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    Home,
    #[default]
    Account,
    /// 云端公告：启动时自动拉取
    Notice,
    Settings,
    Logs,
    About,
}

impl Page {
    pub const ALL: &[(Page, &str)] = &[
        (Page::Home, "主页"),
        (Page::Account, "账号"),
        (Page::Notice, "公告"),
        (Page::Settings, "设置"),
        (Page::Logs, "日志"),
        (Page::About, "关于"),
    ];
}
