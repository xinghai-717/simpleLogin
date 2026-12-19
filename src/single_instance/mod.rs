//! 单实例控制
//!
//! 第二个进程启动时先判断「是不是已经有实例在跑」：是的话通知它把窗口激活，
//! 然后自己安静退出，用户看到的始终只有一个程序和一个窗口。
//!
//! Windows 用命名互斥体加命名事件（内核对象，进程崩溃也自动释放）；
//! Linux / macOS 用 Unix domain socket，连得上就说明老实例还活着。

#[cfg(windows)]
mod windows;
#[cfg(unix)]
mod unix;

#[cfg(windows)]
pub use windows::{acquire, Acquire, Instance};
#[cfg(unix)]
pub use unix::{acquire, Acquire, Instance};
