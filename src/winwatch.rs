//! 主窗口的 Windows 系统层守卫 + 窗口变化探针。
//!
//! 托盘菜单弹出时，Windows 偶尔会把已经隐藏的主窗口又摆回前台闪一下，
//! egui 那一层完全看不到这个变化（`viewport().visible()` 一直是 false），
//! 所以这里绕开 egui，直接在系统层面动手：
//!   * 把主窗口挪到屏幕外并 `SW_HIDE`；
//!   * 打上 `WS_EX_NOACTIVATE`，让系统根本不会激活它（激活时被"顺带"摆出来
//!     是这类闪窗最常见的来源）；
//! 另外有个 4ms 采样一次的探针，窗口集合一变就写一行日志，闪一下就没了的
//! 窗口也能抓住。

#[cfg(windows)]
mod imp {
    use core::ffi::c_void;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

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
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
        fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn EnumWindows(
            cb: Option<unsafe extern "system" fn(*mut c_void, isize) -> i32>,
            lparam: isize,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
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

    static TRACE_STARTED: AtomicBool = AtomicBool::new(false);
    static TRACE_LAST: Mutex<String> = Mutex::new(String::new());
    static TRACE_ONSCREEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static TRACE_OFFSCREEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// 起窗口探针（只起一次）。4ms 采样，只在"可见窗口集合 / 前台窗口"变了时写日志。
    /// 4ms 是为了抓住一闪就没的异常窗口（12ms 会漏掉半帧的闪现）。
    pub fn start_trace() {
        if TRACE_STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(|| {
            tracing::info!("窗口探针已启动：4ms 采样一次，窗口集合一变就记一行");
            loop {
                std::thread::sleep(Duration::from_millis(4));
                let sig = signature();
                let changed = match TRACE_LAST.lock() {
                    Ok(mut last) => {
                        if *last == sig {
                            false
                        } else {
                            *last = sig.clone();
                            true
                        }
                    }
                    Err(_) => false,
                };
                if changed {
                    tracing::info!("窗口变化: {sig}");
                }
            }
        });
    }

    /// 本进程所有顶层窗口（可见的 / 藏着的最小化的）+ 前台窗口，拼成一句好比对的话。
    ///
    /// 带句柄号是关键：同名同尺寸的窗口被销毁重建时，纯文本比对看不出来。
    fn signature() -> String {
        if let Ok(mut buf) = TRACE_ONSCREEN.lock() {
            buf.clear();
        }
        if let Ok(mut buf) = TRACE_OFFSCREEN.lock() {
            buf.clear();
        }
        // SAFETY: 回调只往 static 里塞字符串，lparam 没用
        unsafe {
            let _ = EnumWindows(Some(collect), 0);
        }
        let mut on = TRACE_ONSCREEN
            .lock()
            .map(|buf| buf.clone())
            .unwrap_or_default();
        on.sort();
        let mut off = TRACE_OFFSCREEN
            .lock()
            .map(|buf| buf.clone())
            .unwrap_or_default();
        off.sort();
        let fg = foreground_desc().unwrap_or_else(|| "无".to_owned());
        format!(
            "前台={fg} | 在屏: {} | 不在屏: {}",
            on.join("；"),
            off.join("；")
        )
    }

    /// 枚举回调：收本进程所有顶层窗口，可见的进 on，藏着/最小化的进 off
    unsafe extern "system" fn collect(hwnd: *mut c_void, _lparam: isize) -> i32 {
        let mut pid: u32 = 0;
        // SAFETY: hwnd 由系统给，pid 是本栈变量
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        // SAFETY: 只取本进程号
        if pid != unsafe { GetCurrentProcessId() } {
            return 1;
        }
        // SAFETY: hwnd 有效
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;
        // SAFETY: 同上
        let iconic = unsafe { IsIconic(hwnd) } != 0;
        let mut line = describe(hwnd, iconic);
        if visible && is_oversized(hwnd) {
            // 可见、但尺寸大得离谱：多半就是用户看到的那一闪
            line.push_str(" [大]");
        }
        if visible {
            if let Ok(mut buf) = TRACE_ONSCREEN.lock() {
                buf.push(line);
            }
        } else if let Ok(mut buf) = TRACE_OFFSCREEN.lock() {
            buf.push(line);
        }
        1
    }

    /// 可见窗口比 1200 还宽（托盘菜单 271、主窗口 856，都不该这么大）
    fn is_oversized(hwnd: *mut c_void) -> bool {
        let mut rect: Rect = unsafe { std::mem::zeroed() };
        // SAFETY: hwnd 有效，rect 是本栈变量
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
            return false;
        }
        rect.right - rect.left >= 1200
    }

    fn describe(hwnd: *mut c_void, iconic: bool) -> String {
        let mut title = [0u16; 256];
        // SAFETY: 缓冲区 256 个 u16，长度对得上
        let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), 256) };
        let title = String::from_utf16_lossy(&title[..n.max(0) as usize]);

        let mut class = [0u16; 256];
        // SAFETY: 同上
        let m = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), 256) };
        let class = String::from_utf16_lossy(&class[..m.max(0) as usize]);

        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: rect 是本栈上的 4 个 i32
        let ok = unsafe { GetWindowRect(hwnd, &mut rect) };
        let (w, h, x, y) = if ok == 0 {
            (0, 0, 0, 0)
        } else {
            (
                rect.right - rect.left,
                rect.bottom - rect.top,
                rect.left,
                rect.top,
            )
        };
        let flag = if iconic { "[最小化]" } else { "" };
        format!(
            "{:x}#{class}\"{title}\"{flag} {w}x{h}@({x},{y})",
            hwnd as usize
        )
    }

    fn foreground_desc() -> Option<String> {
        // SAFETY: 无参数，返回当前前台窗口句柄
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        // SAFETY: pid 是本栈变量
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        let owner = if pid == unsafe { GetCurrentProcessId() } {
            "本进程"
        } else {
            "别的进程"
        };
        // SAFETY: hwnd 是前台窗口句柄
        let iconic = unsafe { IsIconic(hwnd) } != 0;
        Some(format!("{owner} {}", describe(hwnd, iconic)))
    }
}

#[cfg(windows)]
pub use imp::{hide_main, hide_own_console, show_main, start_trace};

#[cfg(not(windows))]
mod stub {
    /// 非 Windows 上没有这套窗口守卫，直接是什么都不做
    pub fn hide_main() -> bool {
        false
    }

    pub fn show_main() {}

    pub fn start_trace() {}

    pub fn hide_own_console() {}
}

#[cfg(not(windows))]
pub use stub::{hide_main, hide_own_console, show_main, start_trace};
