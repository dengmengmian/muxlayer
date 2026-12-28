use super::*;

#[test]
fn new_install_is_inactive_and_does_not_write_anything() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("screenshot.json");
    let s = read(&path).unwrap();
    assert!(
        !s.enabled
            && s.smart_window
            && s.magnifier
            && s.dimensions
            && s.copy_on_save
            && s.remember_style
    );
    assert!(!s.cursor && !path.exists());
    assert_eq!(s.format, "png");
    assert_eq!(
        s.shortcut,
        if cfg!(target_os = "macos") {
            "Control+Command+A"
        } else {
            "Control+Alt+A"
        }
    );
    assert!(validate(&s).is_ok());
}

#[test]
fn invalid_shortcuts_and_paths_do_not_replace_working_preferences() {
    for key in ["A", "Shift+A", "Control+NotAKey", "Command+", ""] {
        let s = ScreenshotSettings {
            shortcut: key.into(),
            ..Default::default()
        };
        assert!(validate(&s).is_err(), "{key}");
    }
    let s = ScreenshotSettings {
        directory: "../downloads".into(),
        ..Default::default()
    };
    assert!(validate(&s).is_err());
    let s = ScreenshotSettings {
        format: "html".into(),
        ..Default::default()
    };
    assert!(validate(&s).is_err());
}
#[test]
fn read_preserves_existing_fields_and_rejects_broken_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("screenshot.json");
    std::fs::write(&path, r#"{"dimensions":false,"enabled":true}"#).unwrap();
    let s = read(&path).unwrap();
    assert!(s.enabled && !s.dimensions && s.magnifier);
    std::fs::write(&path, "broken").unwrap();
    assert!(read(&path).is_err());
}

#[test]
fn missing_export_drive_cannot_block_disabling_capture() {
    let next = ScreenshotSettings {
        directory: "/removed/external-screenshot-volume".into(),
        enabled: false,
        ..Default::default()
    };
    assert!(validate(&next).is_ok());
}

#[test]
fn shortcut_validation_distinguishes_unsupported_keys_from_missing_modifiers() {
    for key in [
        "Control+Space",
        "Command+ArrowUp",
        "Alt+Comma",
        "Control+NumpadEnter",
    ] {
        assert!(parse_shortcut(key).is_ok(), "{key}");
    }
    let error = parse_shortcut("Control+IntlUnsupported").unwrap_err();
    assert!(error.contains("不支持"), "{error}");
    assert!(parse_shortcut("Shift+Space").is_err());
}

#[test]
fn only_explicit_shortcut_takeover_survives_restart() {
    let old: ScreenshotSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
    let saved: ScreenshotSettings =
        serde_json::from_str(r#"{"enabled":true,"shortcut":"Command+Shift+A","takeover":true}"#)
            .unwrap();
    assert_eq!(serde_json::to_value(saved).unwrap()["takeover"], true);
    assert_eq!(serde_json::to_value(old).unwrap()["takeover"], false);
}
