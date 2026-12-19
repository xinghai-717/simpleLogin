//! Windows：命名互斥体 + 命名事件
//!
//! 一个命名互斥体判断「是不是已经有实例在跑」，一个命名事件负责把
//! 「请你把窗口激活」的通知送到已运行的那个进程里。第二个进程发完通知就退出，
//! 用户看到的始终只有一个程序和一个窗口。
//!
//! 只用 kernel32 / user32 的四个调用，不引入额外依赖。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

type Handle = *mut core::ffi::c_void;
type Bool = i32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attrs: *const core::ffi::c_void, initial_owner: Bool, name: *const u16) -> Handle;
    fn CreateEventW(
        attrs: *const core::ffi::c_void,
        manual_reset: Bool,
        initial_state: Bool,
        name: *const u16,
    ) -> Handle;
    fn SetEvent(handle: Handle) -> Bool;
    fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
    fn CloseHandle(handle: Handle) -> Bool;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
}

#[link(name = "user32")]
unsafe extern "system" {
    fn AllowSetForegroundWindow(process_id: u32);
}

/// 互斥体已存在的错误码
const ERROR_ALREADY_EXISTS: u32 = 183;
/// 等待成功
const WAIT_OBJECT_0: u32 = 0;
/// 无限等待
const INFINITE: u32 = 0xFFFF_FFFF;
/// `AllowSetForegroundWindow` 的“任意进程”通配值
const ASFW_ANY: u32 = 0xFFFF_FFFF;

/// 互斥体名：进程退出（包括崩溃）时由内核自动释放，不会留下脏状态
const MUTEX_NAME: &str = "Local\\SimpleLogin.Mutex";
/// 激活事件名：自动复位，一次 `SetEvent` 唤醒一次等待
const EVENT_NAME: &str = "Local\\SimpleLogin.Activate";

/// 已有实例时的重试间隔
const RETRY_INTERVAL: Duration = Duration::from_millis(200);
/// 重试次数：覆盖“更新后自重启”时新旧进程短暂重叠的窗口
const RETRY_TIMES: u32 = 8;

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(std::iter::once(0)).collect()
}

enum MutexState {
    /// 本进程拿到了互斥体，是第一个实例
    Created(Handle),
    /// 已经有实例持有它
    Exists,
    /// 创建失败（极少见）
    Failed,
}

fn try_create_mutex(name: &[u16]) -> MutexState {
    unsafe {
        // 先清掉上一次调用的错误码，否则 GetLastError 可能是陈旧值
        SetLastError(0);
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return MutexState::Failed;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // 名字已被占用：这个句柄只是引用，关掉不影响对方
            CloseHandle(handle);
            MutexState::Exists
        } else {
            MutexState::Created(handle)
        }
    }
}

/// 通知已运行的实例把窗口激活
fn signal_existing() {
    unsafe {
        // 本进程是用户刚启动的，持有前台权限。把它临时让渡出去，
        // 否则老进程的 SetForegroundWindow 会被 Windows 前台规则拒绝。
        AllowSetForegroundWindow(ASFW_ANY);

        let name = wide(EVENT_NAME);
        // 名字已存在时，CreateEventW 会直接打开同一个事件对象
        let event = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if !event.is_null() {
            SetEvent(event);
            CloseHandle(event);
        }
    }
}

/// 内核句柄：只有最后一个 `Instance` 克隆被丢弃时才关闭
struct Handles {
    /// 互斥体句柄：活着期间保持打开，进程退出内核自动释放
    mutex: Option<Handle>,
    /// 激活事件句柄，监听线程在等它
    event: Option<Handle>,
}

// 句柄是进程级资源，本身与线程无关
unsafe impl Send for Handles {}
unsafe impl Sync for Handles {}

impl Drop for Handles {
    fn drop(&mut self) {
        unsafe {
            if let Some(event) = self.event {
                CloseHandle(event);
            }
            if let Some(mutex) = self.mutex {
                CloseHandle(mutex);
            }
        }
    }
}

/// 单实例的持有者。可以克隆，所有克隆共享同一组句柄和同一个标志位。
pub struct Instance {
    handles: Arc<Handles>,
    /// 监听线程收到的“请激活”标记
    pending: Arc<AtomicBool>,
}

impl Clone for Instance {
    fn clone(&self) -> Self {
        Self {
            handles: Arc::clone(&self.handles),
            pending: Arc::clone(&self.pending),
        }
    }
}

impl Instance {
    /// 取出一次“请激活窗口”的请求；没有请求时返回 false
    pub fn take_activation_request(&self) -> bool {
        self.pending.swap(false, Ordering::SeqCst)
    }
}

fn build(mutex: Option<Handle>) -> Instance {
    let pending = Arc::new(AtomicBool::new(false));

    let event = unsafe {
        let name = wide(EVENT_NAME);
        let ev = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if ev.is_null() { None } else { Some(ev) }
    };

    if let Some(ev) = event {
        let flag = Arc::clone(&pending);
        // 句柄是指针，不能直接搬进线程；转成 usize 再在闭包里还原
        let raw = ev as usize;
        thread::spawn(move || {
            let handle = raw as Handle;
            loop {
                let waited = unsafe { WaitForSingleObject(handle, INFINITE) };
                if waited == WAIT_OBJECT_0 {
                    flag.store(true, Ordering::SeqCst);
                } else {
                    // 句柄被关闭或等待失败，监听到此为止
                    break;
                }
            }
        });
    }

    Instance {
        handles: Arc::new(Handles { mutex, event }),
        pending,
    }
}

/// `acquire()` 的结果
pub enum Acquire {
    /// 本进程是第一个实例，可以正常创建窗口
    First(Instance),
    /// 已有实例在运行，并且已经通知它激活窗口
    AlreadyRunning,
}

/// 判断并（在需要时）通知已有实例
pub fn acquire() -> Acquire {
    let name = wide(MUTEX_NAME);

    for attempt in 0..=RETRY_TIMES {
        match try_create_mutex(&name) {
            MutexState::Created(mutex) => return Acquire::First(build(Some(mutex))),
            MutexState::Exists => {
                // 每次都通知一遍，用户双击的动作立刻就得到反馈
                signal_existing();

                if attempt == RETRY_TIMES {
                    break;
                }
                // 老进程可能正在退出（例如更新后的自重启），
                // 等它释放互斥体再抢一次，抢到了就由本进程接手。
                thread::sleep(RETRY_INTERVAL);
            }
            MutexState::Failed => {
                // 拿不到互斥体也别拦着用户启动，退化成没有单实例保护
                return Acquire::First(build(None));
            }
        }
    }

    Acquire::AlreadyRunning
}
