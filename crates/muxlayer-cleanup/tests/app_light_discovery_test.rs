//! F1-02: lightweight app discovery must not run per-app external probes;
//! signature/entitlement probing is opt-in via `probe_tools`.

use std::fs;

use muxlayer_cleanup::app::{discover_apps, ApplicationEvidenceState, DiscoverInput};
use muxlayer_cleanup::protection::ProtectionPolicy;

fn write_app(dir: &std::path::Path, name: &str, bid: &str) {
    let bundle = dir.join(format!("{name}.app"));
    fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    fs::write(
        bundle.join("Contents/Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
             <key>CFBundleName</key><string>{name}</string>\n\
             <key>CFBundleIdentifier</key><string>{bid}</string>\n\
             <key>CFBundleShortVersionString</key><string>1.0</string>\n\
             <key>CFBundleVersion</key><string>1</string>\n\
             <key>CFBundleExecutable</key><string>{name}</string>\n\
             <key>CFBundlePackageType</key><string>APPL</string>\n</dict></plist>"
        ),
    )
    .unwrap();
    fs::write(bundle.join(format!("Contents/MacOS/{name}")), b"#!/bin/sh\n").unwrap();
}

#[test]
fn lightweight_discovery_spawns_no_external_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let home = root.join("home");
    let apps = root.join("apps");
    let sysapps = root.join("sysapps");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&sysapps).unwrap();
    write_app(&apps, "Alpha", "com.test.alpha");
    write_app(&apps, "Beta", "com.test.beta");
    let policy = ProtectionPolicy::default();
    muxlayer_cleanup::proc::reset_process_records();
    let before = muxlayer_cleanup::proc::commands_executed();
    let discovery = discover_apps(&DiscoverInput {
        home: &home,
        extra_dirs: &[],
        running: &[],
        running_known: true,
        self_path: None,
        policy: &policy,
        probe_tools: false,
        pkg_receipts: &[],
        caskroom_dirs: &[],
        include_system: false,
        apps_dir: Some(&apps),
        system_dir: Some(&sysapps),
    });
    let after = muxlayer_cleanup::proc::commands_executed();
    assert_eq!(after, before, "lightweight discovery must not spawn probes");
    assert!(muxlayer_cleanup::proc::process_records_snapshot().is_empty());
    assert_eq!(discovery.apps.len(), 2);
    for app in &discovery.apps {
        assert_eq!(app.evidence_state, ApplicationEvidenceState::Discovered);
        assert_eq!(app.signed, None);
        assert_eq!(app.team_id, None);
    }
}
