//! 更新装好之后的自动重启
//!
//! shipup 自带的重启方式是 `cmd /C "ping 127.0.0.1 -n N >nul & start "" <exe>"`，
//! 命令本身带了 `DETACHED_PROCESS`，但实测部分 Windows 环境仍会闪一下黑框，
//! 看起来像程序自己崩了一次。这里自己拉起一个带 `CREATE_NO_WINDOW` 的 cmd
//! 做延迟，整个重启过程不出现任何窗口。

/// 延迟多久再拉起新进程，给旧进程留出退出时间（秒）
const RESTART_DELAY_SECS: u64 = 1;

/// 安排一次「旧进程退出后重新拉起自己」的重启。
///
/// 调用成功后应当立刻退出当前进程，把锁和端口让给新实例。
#[cfg(windows)]
pub fn schedule_restart_after_install() -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    /// 不创建控制台窗口（黑框就来自这里）
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe().map_err(|e| format!("取程序路径失败：{e}"))?;

    // /S 让 cmd 只剥掉最外层的一对引号，里面带引号的 exe 路径才能原样执行
    let script = format!(
        "ping 127.0.0.1 -n {} >nul & \"{}\"",
        RESTART_DELAY_SECS + 1,
        exe.display()
    );

    std::process::Command::new("cmd.exe")
        .raw_arg("/S")
        .raw_arg("/C")
        .raw_arg(format!("\"{}\"", script))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("拉起重启进程失败：{e}"))?;

    Ok(())
}

/// 非 Windows 下的等价实现：用 sh 睡眠一会儿再 exec 自己。
#[cfg(not(windows))]
pub fn schedule_restart_after_install() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("取程序路径失败：{e}"))?;

    std::process::Command::new("sh")
        .arg("-c")
        .arg(r#"sleep 1; exec "$0""#)
        .arg(exe)
        .spawn()
        .map_err(|e| format!("拉起重启进程失败：{e}"))?;

    Ok(())
}