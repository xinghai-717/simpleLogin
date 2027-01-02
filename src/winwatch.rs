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
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
        fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn GetParent(hwnd: *mut c_void) -> *mut c_void;
        fn SetWinEventHook(
            event_min: u32,
            event_max: u32,
            module: *mut c_void,
            proc: Option<WinEventProc>,
            pid: u32,
            tid: u32,
            flags: u32,
        ) -> *mut c_void;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
    }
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

    type WinEventProc = unsafe extern "system" fn(
        hook: *mut c_void,
        event: u32,
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
        thread: u32,
        time: u32,
    );

    /// 0x8002 = EVENT_OBJECT_SHOW：任何窗口被显示出来都会触发
    const EVENT_OBJECT_SHOW: u32 = 0x8002;
    /// 回调在装钩子的线程的消息循环里跑，不需要 DLL 注入
    const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;

    /// 一扇窗口一句话：类名 / 标题 / 可见性 / 位置尺寸
    fn describe(hwnd: *mut c_void) -> String {
        let mut title = [0u16; 256];
        // SAFETY: 缓冲区长度和传入的 max 对得上
        let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), 256) };
        let title = String::from_utf16_lossy(&title[..n.clamp(0, 256) as usize]);
        let mut class = [0u16; 256];
        // SAFETY: 同上
        let m = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), 256) };
        let class = String::from_utf16_lossy(&class[..m.clamp(0, 256) as usize]);
        let mut rect = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: rect 是本栈上的 4 个 i32
        let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
        // SAFETY: hwnd 有效
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;
        format!(
            "{:x}#{class}\"{title}\" visible={visible} {}x{}@({},{})",
            hwnd as usize,
            rect.right - rect.left,
            rect.bottom - rect.top,
            rect.left,
            rect.top
        )
    }

    unsafe extern "system" fn on_show(
        _hook: *mut c_void,
        _event: u32,
        hwnd: *mut c_void,
        id_object: i32,
        id_child: i32,
        _thread: u32,
        _time: u32,
    ) {
        // 只要顶层窗口本身（OBJID_WINDOW / 无子对象）
        if id_object != 0 || id_child != 0 || hwnd.is_null() {
            return;
        }
        // SAFETY: 下面都是普通查询
        let (ours, wide, visible) = unsafe {
            // 子窗口不关心
            if !GetParent(hwnd).is_null() {
                return;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let mut rect = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let _ = GetWindowRect(hwnd, &mut rect);
            (
                pid == GetCurrentProcessId(),
                rect.right - rect.left >= 1200,
                IsWindowVisible(hwnd) != 0,
            )
        };
        // 本进程的窗口 + 别的进程宽得离谱的窗口（调试版的控制台归 conhost 所有，
        // 不这么放开就抓不到）都要看
        if !visible || !(ours || wide) {
            return;
        }
        // SAFETY: hwnd 是刚确认过的顶层窗口
        tracing::warn!("有窗口被显示出来: {}", unsafe { describe(hwnd) });
    }

    /// 装一个「窗口被显示」的事件钩子。
    ///
    /// 事件驱动、纯回调，没有任何轮询开销（之前的 4ms 采样线程把 cpu 吃满了）。
    /// 闪现的窗口只要是被"显示"出来的，这一行日志就会记下它的句柄、类名、
    /// 标题和尺寸；如果一条都没有，说明那一闪是已存在窗口的画面问题，不是窗口。
    pub fn install_show_hook() {
        // SAFETY: 回调签名和系统约定一致；句柄故意不回收，进程退出时一起清掉
        unsafe {
            let hook = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                core::ptr::null_mut(),
                Some(on_show),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            if hook.is_null() {
                tracing::warn!("装窗口显示事件钩子失败");
            }
        }
    }
}

#[cfg(windows)]
pub use imp::{hide_main, hide_own_console, install_show_hook, show_main};


#[cfg(not(windows))]
mod stub {
    /// 非 Windows 上没有这套窗口守卫，直接是什么都不做
    pub fn hide_main() -> bool {
        false
    }

    pub fn show_main() {}

    pub fn hide_own_console() {}

    pub fn install_show_hook() {}
}

#[cfg(not(windows))]
pub use stub::{hide_main, hide_own_console, install_show_hook, show_main};
