//! 运行模式：调试 / 发布
//!
//! 编译期仍然按构建类型给默认值（`cargo build` 默认调试，`--release` 默认发布），
//! 但调试模式不再是「编译进去就摘不掉」的：
//!
//! - debug 包：随时可以在设置里切到发布模式
//! - release 包：只有导入有效的调试授权后才能切到调试模式，
//!   授权到期或没有授权时即使配置里写着 true 也按发布模式跑
//!
//! 全局只有一个开关，日志级别、在线时能否改账号这类行为都读它。

use std::sync::atomic::{AtomicBool, Ordering};

/// 当前是否处于调试模式
static DEBUG: AtomicBool = AtomicBool::new(false);
/// 是否持有有效的调试授权
static LICENSED: AtomicBool = AtomicBool::new(false);
/// 是否持有 L3-Owner 授权：只有它能在界面上改调试模式
static OWNER: AtomicBool = AtomicBool::new(false);

/// 编译期默认值：debug 构建为 true，release 构建为 false
pub fn build_is_debug() -> bool {
    cfg!(debug_assertions)
}

/// 启动时根据配置和授权确定模式，返回实际生效的调试开关
///
/// `pref` 是用户上次的选择（配置里的 `debug_mode`），
/// `licensed` 是授权是否有效。没有授权时，release 包一律按发布模式启动。
pub fn init(pref: Option<bool>, licensed: bool) -> bool {
    LICENSED.store(licensed, Ordering::Relaxed);
    let debug = match pref {
        Some(want) => want && (build_is_debug() || licensed),
        None => build_is_debug(),
    };
    DEBUG.store(debug, Ordering::Relaxed);
    debug
}

pub fn is_debug() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

pub fn licensed() -> bool {
    LICENSED.load(Ordering::Relaxed)
}

/// 当前这个包能不能切换模式：debug 包随时能切，release 包要有授权
pub fn can_switch() -> bool {
    build_is_debug() || licensed()
}

pub fn set_licensed(licensed: bool) {
    LICENSED.store(licensed, Ordering::Relaxed);
}

/// 记录当前授权是不是 L3-Owner
pub fn set_owner(owner: bool) {
    OWNER.store(owner, Ordering::Relaxed);
}

/// 当前是否持有 L3-Owner 授权（调试模式的开关只认它）
pub fn is_owner() -> bool {
    OWNER.load(Ordering::Relaxed)
}

/// 切换模式，返回是否切换成功（不是返回当前值：关掉调试也是成功的一种）
///
/// 打开调试模式要求「有调试授权」且「授权是 L3-Owner」；关闭不设门槛，
/// 免得调试包在非 L3 环境下开着的调试关不掉。
pub fn set_debug(on: bool) -> bool {
    if on && (!can_switch() || !is_owner()) {
        return false;
    }
    DEBUG.store(on, Ordering::Relaxed);
    true
}

/// 界面上显示的名字
pub fn label(debug: bool) -> &'static str {
    if debug {
        "调试"
    } else {
        "发布"
    }
}