//! Linux / macOS：用 Unix domain socket 做单实例与激活通知
//!
//! 第一个实例把 socket 绑在 `$XDG_RUNTIME_DIR/simplelogin.sock`（没有这个变量就退到
//! 系统临时目录）。后来的实例连得上它，就写一个字节过去、自己退出；老实例的监听线程
//! 收到字节后置位「请激活窗口」标志，界面下一帧把窗口抬到前面。

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

/// socket 文件路径
fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("simplelogin.sock")
}

/// socket 文件的清理器：最后一个 `Instance` 掉线时把文件删掉
struct SocketGuard(PathBuf);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// 单实例的持有者，可以克隆，所有克隆共享同一个标志位
pub struct Instance {
    /// 监听线程收到的「请激活」标记
    pending: Arc<AtomicBool>,
    /// socket 文件的生命周期跟着它走
    _guard: Arc<SocketGuard>,
}

impl Clone for Instance {
    fn clone(&self) -> Self {
        Self {
            pending: Arc::clone(&self.pending),
            _guard: Arc::clone(&self._guard),
        }
    }
}

impl Instance {
    /// 取出一次「请激活窗口」的请求；没有请求时返回 false
    pub fn take_activation_request(&self) -> bool {
        self.pending.swap(false, Ordering::SeqCst)
    }
}

/// 起线程收激活请求
fn build(listener: UnixListener, path: PathBuf) -> Instance {
    let pending = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&pending);
    thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    let mut buf = [0u8; 16];
                    let _ = stream.read(&mut buf);
                    flag.store(true, Ordering::SeqCst);
                }
                // 监听 socket 出问题就收工，界面照常能用
                Err(_) => break,
            }
        }
    });

    Instance {
        pending,
        _guard: Arc::new(SocketGuard(path)),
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
    let path = socket_path();

    // 连得上说明老实例还活着，写一个字节叫它抬头
    if let Ok(mut stream) = UnixStream::connect(&path) {
        let _ = stream.write_all(b"activate");
        return Acquire::AlreadyRunning;
    }

    // 连不上：可能是上次异常退出留下的死 socket 文件，删掉重建
    let _ = std::fs::remove_file(&path);

    match UnixListener::bind(&path) {
        Ok(listener) => Acquire::First(build(listener, path)),
        Err(e) => {
            tracing::warn!("单实例 socket 建不起来，退化为随机路径: {e}");
            let fallback = std::env::temp_dir()
                .join(format!("simplelogin-{}.sock", std::process::id()));
            match UnixListener::bind(&fallback) {
                Ok(listener) => Acquire::First(build(listener, fallback)),
                Err(e) => {
                    // 再失败就放弃单实例保护，不能让用户起不来程序
                    tracing::warn!("放弃单实例保护: {e}");
                    Acquire::First(Instance {
                        pending: Arc::new(AtomicBool::new(false)),
                        _guard: Arc::new(SocketGuard(PathBuf::new())),
                    })
                }
            }
        }
    }
}
