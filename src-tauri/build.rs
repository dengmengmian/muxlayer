fn main() {
    println!("cargo:rerun-if-changed=native/process_owner.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/process_owner.c")
            .warnings(true)
            .compile("agentgate_process_owner");
        println!("cargo:rerun-if-changed=native/transparent_host.m");
        cc::Build::new()
            .file("native/transparent_host.m")
            .flag("-fobjc-arc")
            .flag("-Wno-deprecated-declarations")
            .warnings(true)
            .compile("muxlayer_transparent_host");
        println!("cargo:rustc-link-lib=framework=NetworkExtension");
        println!("cargo:rustc-link-lib=framework=SystemExtensions");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-lib=framework=Foundation");
        if std::env::var_os("CARGO_FEATURE_SCREENSHOT").is_some()
            || std::env::var_os("CARGO_FEATURE_CLIPBOARD_HISTORY").is_some()
        {
            println!("cargo:rustc-link-lib=framework=QuartzCore");
            println!("cargo:rerun-if-changed=src/shortcuts/shortcut.m");
            println!("cargo:rustc-link-lib=framework=Carbon");
            cc::Build::new()
                .file("src/shortcuts/shortcut.m")
                .flag("-fobjc-arc")
                .compile("shortcuts");
        }
        if std::env::var_os("CARGO_FEATURE_SCREENSHOT").is_some() {
            println!("cargo:rerun-if-changed=src/screenshot/macos.m");
            println!("cargo:rerun-if-changed=src/screenshot/ocr.m");
            println!("cargo:rustc-link-lib=framework=Vision");
            println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
            println!("cargo:rustc-link-lib=framework=CoreGraphics");
            // Rust links with -nodefaultlibs. Objective-C @available checks
            // targeting older macOS versions need Clang's availability helper.
            let runtime = std::process::Command::new("xcrun")
                .args(["clang", "-print-file-name=libclang_rt.osx.a"])
                .output()
                .expect("macOS Clang runtime");
            assert!(
                runtime.status.success(),
                "cannot locate the macOS Clang runtime"
            );
            println!(
                "cargo:rustc-link-arg={}",
                String::from_utf8_lossy(&runtime.stdout).trim()
            );
            cc::Build::new()
                .file("src/screenshot/macos.m")
                .file("src/screenshot/ocr.m")
                .flag("-fobjc-arc")
                .compile("screenshot");
        }
        if std::env::var_os("CARGO_FEATURE_CLIPBOARD_HISTORY").is_some() {
            println!("cargo:rerun-if-changed=src/clipboard/window/launch.m");
            cc::Build::new()
                .file("src/clipboard/window/launch.m")
                .flag("-fobjc-arc")
                .compile("clipboard_launch");
        }
    }
    if std::env::var_os("CARGO_FEATURE_SCREENSHOT").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
    {
        println!("cargo:rerun-if-changed=src/screenshot/portal.c");
        let flags = std::process::Command::new("pkg-config")
            .args(["--cflags", "gtk+-3.0"])
            .output()
            .expect("pkg-config is required for GTK");
        assert!(flags.status.success(), "GTK 3 headers are required");
        let mut build = cc::Build::new();
        for flag in String::from_utf8_lossy(&flags.stdout).split_whitespace() {
            build.flag(flag);
        }
        build
            .file("src/screenshot/portal.c")
            .flag("-Wno-unused-parameter")
            .compile("screenshot_portal");
    }
    // 仅 desktop feature 下生成 Tauri context;headless(cli)构建跳过,
    // 不依赖 tauri.conf.json,也不拉 GUI 上下文。
    if std::env::var("CARGO_FEATURE_DESKTOP").is_ok() {
        tauri_build::build();
    }
}
