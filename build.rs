#[cfg(windows)]
fn main() {
    // 只在这两个文件变化时重跑本脚本。
    // 不加 rerun-if-changed 的话，cargo 默认"包内任何文件变了都重跑"，
    // 于是每改一行 Rust 都要重编图标资源 + 重新链接一次 exe，白白多花几十秒。
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let mut res = winres::WindowsResource::new();
    res.set_icon("assets/app.ico");
    res.compile().expect("Windows 资源编译失败");
}

/// 非 Windows 平台没有 exe 图标资源可编（macOS 用 .app bundle 的 icns），
/// 连 winres 依赖都没编进来，这里留空即可
#[cfg(not(windows))]
fn main() {}
