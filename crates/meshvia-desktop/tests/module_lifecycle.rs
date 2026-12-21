//! Service-level module lifecycle: import must be visible immediately,
//! enabling must activate, disabling must restore, and removal must clear the
//! runtime registry without needing a restart.

use meshvia_desktop::DesktopService;

const MODULE: &str = r#"
#!name=生命周期测试
[MITM]
hostname = app.lvh.me
[Script]
http-request = $done({ headers: Object.assign({}, $request.headers, { "X-Probe": "1" }) }); , req.js
"#;

#[tokio::test]
async fn imported_module_is_visible_and_can_be_enabled_disabled_and_removed() {
    let dir = std::env::temp_dir().join(format!("meshvia-module-lifecycle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let service = DesktopService::open_with_options(&dir, true)
        .await
        .expect("open desktop service");

    let after_import = service.import_module(MODULE).await.expect("import module");
    assert_eq!(
        after_import.modules.len(),
        1,
        "import must be visible immediately"
    );
    assert!(!after_import.modules[0].enabled, "import must not enable");
    assert!(!after_import.modules[0].active);
    assert!(
        after_import.modules[0]
            .effective
            .iter()
            .any(|line| line.contains("请求脚本")),
        "{:?}",
        after_import.modules[0].effective
    );
    assert!(after_import.modules[0]
        .rule_status
        .contains("仅预览，未生效"));
    assert!(after_import.modules[0].header_status.contains("不支持"));

    let id = after_import.modules[0].id.clone();
    let enabled = service
        .set_module_enabled(&id, true)
        .await
        .expect("enable module");
    assert!(enabled.modules[0].active);
    assert_eq!(enabled.active, 1);

    let disabled = service
        .set_module_enabled(&id, false)
        .await
        .expect("disable module");
    assert!(!disabled.modules[0].active);
    assert_eq!(disabled.active, 0);

    let removed = service.remove_module(&id).await.expect("remove module");
    assert!(
        removed.modules.is_empty(),
        "removal must clear the runtime view"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
