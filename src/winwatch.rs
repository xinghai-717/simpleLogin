//! 主窗口的 Windows 系统层守卫。
//!
//! 托盘菜单弹出时，Windows 偶尔会把已经隐藏的主窗口又摆回前台闪一下，
//! egui 那一层完全看不到这个变化（`viewport().visible()` 一直是 false），
//! 所以这里绕开 egui，直接在系统层面动手：
//!   * 把主窗口挪到屏幕外并 `SW_HIDE`；
//!   * 打上 `WS_EX_NOACTIVATE`，让系统根本不会激活它（激活时被"顺带"摆出来
//!     是这类闪窗最常见的来源）；
//! 另外负责把调试版带出来的控制台窗口藏掉。

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
        fn GetWindowLongW(hwnd: *mut c_void, index: i32) -> i32;
        fn SetWindowLongW(hwnd: *mut c_void, index: i32, value: i32) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleWindow() -> *mut c_void;
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }

    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const GWL_EXSTYLE: i32 = -20;
    /// 不会因为点击 / SetForegroundWindow / 前台切换被激活
    const WS_EX_NOACTIVATE: i32 = 0x0800_0000;
    /// 藏起来时停放的位置（跟 app.rs 里的 PARK_X / PARK_Y 一致）
    const PARK: i32 = -16000;

    /// 主窗口句柄（按标题找，标题是本进程自己设的）
    fn root_hwnd() -> *mut c_void {
        let title: Vec<u16> = format!("{}\0", simple_login::build_info::window_title())
            .encode_utf16()
            .collect();
        // SAFETY: 标题是本进程窗口标题，NUL 结尾，只读
        unsafe { FindWindowW(core::ptr::null(), title.as_ptr()) }
    }

    /// 系统层面把主窗口按下：挪到屏幕外 + SW_HIDE + 打上 WS_EX_NOACTIVATE。
    ///
    /// 返回 true 表示这一下确实抓到一个"本来还显示着"的窗口（说明它刚被顶出来过）。
    pub fn hide_main() -> bool {
        let hwnd = root_hwnd();
        if hwnd.is_null() {
            return false;
        }
        // SAFETY: hwnd 是本进程主窗口句柄，下面全是普通窗口操作
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            if style & WS_EX_NOACTIVATE == 0 {
                SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE);
            }
            let was_visible = IsWindowVisible(hwnd) != 0;
            // SetWindowPos 立刻生效，不依赖 egui 那一帧，也不依赖 Visible 命令
            SetWindowPos(
                hwnd,
                core::ptr::null_mut(),
                PARK,
                PARK,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            ShowWindow(hwnd, SW_HIDE);
            was_visible
        }
    }

    /// 把主窗口放开：先摘掉 WS_EX_NOACTIVATE（否则拿不到焦点、点不动），
    /// 再显式 ShowWindow 一次（绕过 winit 那套可能已经过期的可见性状态）
    pub fn show_main() {
        let hwnd = root_hwnd();
        if hwnd.is_null() {
            return;
        }
        // SAFETY: hwnd 是本进程主窗口句柄
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            if style & WS_EX_NOACTIVATE != 0 {
                SetWindowLongW(hwnd, GWL_EXSTYLE, style & !WS_EX_NOACTIVATE);
            }
            ShowWindow(hwnd, SW_SHOW);
        }
    }

    /// 藏掉这个进程自己独占的控制台窗口。
    ///
    /// 调试版是 console 子系统，双击启动会带出一个控制台窗（Win11 上还是半透明的），
    /// 它就在主窗口后面同一片区域：主窗口一藏起来/被顶掉，露出来的就是它
    /// —— 一个"只有边框和标题栏的大空窗"。
    /// 从 cmd / PowerShell 里启动时控制台是共用的，那种情况不去动它。
    pub fn hide_own_console() {
        // SAFETY: 无参数，返回本进程的控制台窗口句柄（没有就是空）
        let hwnd = unsafe { GetConsoleWindow() };
        if hwnd.is_null() {
            return;
        }
        let mut pids = [0u32; 8];
        // SAFETY: 缓冲区是本栈上的 8 个 u32
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 8) };
        if count > 1 {
            return;
        }
        // SAFETY: hwnd 是本进程独占的控制台窗口
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(windows)]
pub use imp::{hide_main, hide_own_console, show_main};

#[cfg(not(windows))]
mod stub {
    /// 非 Windows 上没有这套窗口守卫，直接是什么都不做
    pub fn hide_main() -> bool {
        false
    }

    pub fn show_main() {}

    pub fn hide_own_console() {}
}

#[cfg(not(windows))]
pub use stub::{hide_main, hide_own_console, show_main};
