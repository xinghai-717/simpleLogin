use auto_launch::{AutoLaunch, AutoLaunchBuilder, Result};
use std::env;
use std::path::PathBuf;

/// 自启动时附加的命令行标记：用来区分"开机拉起来的"和"用户双击的"，
/// 只有前者才会缩到托盘
pub const AUTOSTART_ARG: &str = "--autostart";

/// 获取 AutoLaunch 实例
fn get_auto_launch() -> Result<AutoLaunch> {
    // 获取当前可执行文件的绝对路径
    let exe_path: PathBuf = env::current_exe()?;
    let app_name = "SimpleLogin";

    // 构建 AutoLaunch 实例
    let auto = AutoLaunchBuilder::new()
        .set_app_name(app_name)
        .set_app_path(exe_path.to_str().unwrap())
        .set_args(&[AUTOSTART_ARG])
        .set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent)
        .build()?;

    Ok(auto)
}

/// 启用开机自启
pub fn enable_autostart() -> Result<()> {
    let auto = get_auto_launch()?;
    auto.enable()
}

/// 禁用开机自启
pub fn disable_autostart() -> Result<()> {
    let auto = get_auto_launch()?;
    auto.disable()
}

/// 检查当前是否已开启自启
pub fn is_autostart_enabled() -> Result<bool> {
    let auto = get_auto_launch()?;
    auto.is_enabled()
}

/// 本进程是不是开机自启拉起来的
pub fn launched_by_autostart() -> bool {
    env::args().any(|arg| arg == AUTOSTART_ARG)
}