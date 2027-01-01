fn main() {
    // 只在这两个文件变化时重跑本脚本。
    // 不加 rerun-if-changed 的话，cargo 默认"包内任何文件变了都重跑"，
    // 于是每改一行 Rust 都要重编图标资源 + 重新链接一次 exe，白白多花几十秒。
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=build.rs");

    // 仅在 Windows 系统下编译资源，避免在其他平台上报错
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.compile().expect("Windows 资源编译失败");
    }
}
