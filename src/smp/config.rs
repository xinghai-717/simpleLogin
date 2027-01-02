use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use crate::smp::crypto::SecretFormat;

/// SMP 认证配置。存到用户配置目录下的 smp.toml。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmpConfig {
    pub userlist: Vec<String>,
    pub username: String,
    pub secret_format: SecretFormat,
    /// 登录成功后保存的在线字段，供 logout 使用
    pub online_fields: Option<HashMap<String, String>>,
    /// 登录成功后保存的门户根地址（scheme://host:port），供 logout 使用
    #[serde(default)]
    pub portal_origin: Option<String>,
    /// 上次登录成功时门户下发的认证参数（module / exponent / nasIp / port / vid）。
    /// 公网探针被网关吞掉、或者登录页只能拿到框架页时，靠它继续完成登录，
    /// 不必再从门户 HTML 里解析。
    #[serde(default)]
    pub auth_cache: Option<HashMap<String, String>>,
    /// 手填的默认认证地址（完整 URL，带 query 参数）。填了就不靠探针，
    /// 探针失灵时直接用它登录。
    #[serde(default)]
    pub auth_url: Option<String>,
    /// 上次成功检查更新的 Unix 时间戳（秒）。失败不写，配合 update_interval_minutes 控制检查节奏。
    #[serde(default)]
    pub last_update_check: Option<u64>,
    pub auto_login: bool,
    /// 账号的保存名称（备注名）。只用于界面展示和帮助记忆，不参与登录，
    /// 也不影响凭据条目，键是真实账号名。
    #[serde(default)]
    pub display_names: HashMap<String, String>,
    /// 内存刷新时间间隔
    pub memory_refresh_interval_ms: u64,
    /// 网络状态刷新时间间隔
    pub network_refresh_interval_ms: u64,
    /// 开机自启时不弹主窗口，直接缩到托盘。手动双击启动不受影响。
    #[serde(default = "default_true")]
    pub minimize_on_autostart: bool,
    /// 点最小化按钮时直接收进托盘。没开就是普通最小化。
    #[serde(default)]
    pub minimize_to_tray: bool,
    /// 自动更新：勾着就发现新版本后直接后台下载安装，取消则只检查并提示。
    /// 只有 L3-Owner 授权能改这个开关，改不动的环境按默认 true 走。
    #[serde(default = "default_true")]
    pub auto_update: bool,
    /// 检查更新的间隔（分钟）。默认 10 分钟：既不会离线太久才发现新版本，
    /// 也不会把带宽浪费在频繁请求上。范围 1~1440，只有 L3-Owner 能改。
    #[serde(default = "default_update_interval_minutes")]
    pub update_interval_minutes: u64,
    /// 局域网更新源（PCL 风格清单地址）。填了就在检查更新时优先问它，
    /// 不通再回落到云端；留空表示只用云端。
    #[serde(default = "default_lan_update_url")]
    pub lan_update_url: String,
    /// 绕过验证码：勾上就直接提交登录，不再等用户看图填码（issue #40）。
    /// 只有导入 L3-Owner 授权后才允许改，默认关。
    #[serde(default)]
    pub bypass_captcha: Option<bool>,
    /// 用户选择的运行模式：Some(true)=调试，Some(false)=发布，None=按构建类型默认。
    /// release 包里要真正生效还需要有效的调试授权，改了配置也没用。
    #[serde(default)]
    pub debug_mode: Option<bool>,
    /// 已经读过的公告 id。公告是「读过就不再打扰」，只留在本地，不上报
    #[serde(default)]
    pub read_notices: Vec<String>,
    /// 启动后拉到新公告时是否弹窗提醒（公告页里可以关掉，关掉后只在导航和页面上标未读）
    #[serde(default = "default_true")]
    pub notice_popup: bool,
}

fn default_true() -> bool {
    true
}

/// 默认每 10 分钟检查一次更新（issue #34 的诉求：太快费带宽，太慢一直更新不上）
fn default_update_interval_minutes() -> u64 {
    DEFAULT_UPDATE_INTERVAL_MINUTES
}

/// 检查更新间隔的默认值与取值范围（分钟）
pub const DEFAULT_UPDATE_INTERVAL_MINUTES: u64 = 10;
pub const MIN_UPDATE_INTERVAL_MINUTES: u64 = 1;
pub const MAX_UPDATE_INTERVAL_MINUTES: u64 = 1440;

/// 局域网镜像的默认清单地址（`tools/lan-update-server.py` 默认监听 8080）
///
/// 放在 lib 侧，bin 的 update_provider 也引用这一份，避免两处写死不一致。
pub const DEFAULT_LAN_UPDATE_URL: &str = "http://10.21.127.206:8080/simple_login";

fn default_lan_update_url() -> String {
    DEFAULT_LAN_UPDATE_URL.to_string()
}

impl Default for SmpConfig {
    fn default() -> Self {
        Self {
            userlist: vec![],
            username: "".to_string(),
            secret_format: Default::default(),
            online_fields: None,
            portal_origin: None,
            auth_cache: None,
            auth_url: None,
            last_update_check: None,
            auto_login: true,
            display_names: HashMap::new(),
            memory_refresh_interval_ms: 500,
            network_refresh_interval_ms: 5000,
            minimize_on_autostart: true,
            minimize_to_tray: false,
            auto_update: true,
            update_interval_minutes: DEFAULT_UPDATE_INTERVAL_MINUTES,
            lan_update_url: default_lan_update_url(),
            bypass_captcha: None,
            debug_mode: None,
            read_notices: Vec::new(),
            notice_popup: true,
        }
    }
}

/// 配置文件路径
pub fn config_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "SimpleLogin", "runtime")?;
    Some(dirs.config_dir().join("smp.toml"))
}

/// 读取配置
pub fn load_config() -> SmpConfig {
    let Some(path) = config_path() else {
        tracing::warn!("无法获取配置文件路径，使用默认配置");
        return SmpConfig::default();
    };

    let Ok(text) = std::fs::read_to_string(&path) else {
        tracing::info!("配置文件不存在，使用默认配置: {:?}", path);
        return SmpConfig::default();
    };

    toml::from_str(&text).unwrap_or_else(|e| {
        tracing::error!("配置文件解析失败，请检查 TOML 格式: {}", e);
        SmpConfig::default()
    })
}

/// 保存配置
pub fn save_config(config: &SmpConfig) -> std::io::Result<()>{
    let path = config_path()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "无法确定配置目录"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(config)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&path, text)
}