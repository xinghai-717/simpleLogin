//! 构建信息：版本号、提交号、构建时间
//!
//! 提交号和时间由 CI 在编译时通过环境变量注入，本地 `cargo build` 没有，
//! 界面上会显示「本地构建」，用来区分手上这个 exe 是哪一次编出来的。

/// `Cargo.toml` 里的版本
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// CI 注入的提交号，本地构建为 `None`
pub const COMMIT: Option<&str> = option_env!("SIMPLELOGIN_BUILD_SHA");

/// CI 注入的构建时间（东八区），本地构建为 `None`
pub const BUILT_AT: Option<&str> = option_env!("SIMPLELOGIN_BUILD_TIME");

/// 编译期默认为 debug 构建（`cargo build` 不带 `--release`）
pub fn is_debug_build() -> bool {
    cfg!(debug_assertions)
}

/// 提交号（超长时截前 7 位）
fn short_commit() -> Option<&'static str> {
    COMMIT.map(|sha| sha.get(..7).unwrap_or(sha))
}

/// 构建标识：`42c7952 · 2026-12-19 20:05`，本地构建显示「本地构建」
pub fn build_label() -> String {
    match (short_commit(), BUILT_AT) {
        (Some(sha), Some(at)) => format!("{sha} · {at}"),
        (Some(sha), None) => sha.to_string(),
        (None, Some(at)) => format!("本地构建 · {at}"),
        (None, None) => "本地构建".to_string(),
    }
}

/// 关于页那一行：debug 构建带上提交号，正式版只显示版本
pub fn version_line() -> String {
    if is_debug_build() {
        format!("版本号 v{VERSION}（debug 构建 {}）", build_label())
    } else {
        format!("版本号 v{VERSION}")
    }
}

/// 窗口标题：debug 构建把提交号也挂上去，截图就能对上是哪一版
pub fn window_title() -> String {
    if is_debug_build() {
        format!("SimpleLogin v{VERSION} [debug {}]", build_label())
    } else {
        format!("SimpleLogin v{VERSION}")
    }
}
