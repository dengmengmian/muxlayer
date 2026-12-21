fn main() {
    println!("cargo:rerun-if-changed=native/process_owner.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/process_owner.c")
            .warnings(true)
            .compile("agentgate_process_owner");
        if std::env::var_os("CARGO_FEATURE_CLIPBOARD_HISTORY").is_some() {
            println!("cargo:rerun-if-changed=src/clipboard/window/launch.m");
            println!("cargo:rustc-link-lib=framework=QuartzCore");
            cc::Build::new()
                .file("src/clipboard/window/launch.m")
                .flag("-fobjc-arc")
                .compile("clipboard_launch");
        }
    }
    // 仅 desktop feature 下生成 Tauri context;headless(cli)构建跳过,
    // 不依赖 tauri.conf.json,也不拉 GUI 上下文。
    if std::env::var("CARGO_FEATURE_DESKTOP").is_ok() {
        tauri_build::build();
    }
}
