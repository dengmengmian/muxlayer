//! R6 read-only startup discovery tests with isolated LaunchAgents/Daemons fixtures.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::app::{discover_apps, AppInfo, DiscoverInput};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::startup::{
    capability_matrix, login_items_settings_url, parse_btm_dump, scan_startup, BtmRecord,
    StartupInput,
};

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn plist_xml(label: &str, program: &str) -> String {
    format!(
        "<plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array><string>{program}</string></array><key>RunAtLoad</key><true/></dict></plist>"
    )
}

fn host_plist(bid: &str, name: &str) -> String {
    format!(
        "<plist version=\"1.0\"><dict><key>CFBundleName</key><string>{name}</string><key>CFBundleIdentifier</key><string>{bid}</string><key>CFBundleExecutable</key><string>{name}</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"
    )
}

struct Lab {
    #[allow(dead_code)]
    root: PathBuf,
    home: PathBuf,
    global_lib: PathBuf,
    system_lib: PathBuf,
    helper_dir: PathBuf,
    apps: Vec<AppInfo>,
    host_bundle: PathBuf,
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn build() -> Lab {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    std::mem::forget(tmp);
    let home = root.join("home");
    let global_lib = root.join("global-lib");
    let system_lib = root.join("system-lib");
    let helper_dir = global_lib.join("PrivilegedHelperTools");
    let apps_dir = root.join("apps");
    for d in [
        home.join("Library/LaunchAgents"),
        global_lib.join("LaunchAgents"),
        global_lib.join("LaunchDaemons"),
        system_lib.join("LaunchAgents"),
        system_lib.join("LaunchDaemons"),
        helper_dir.clone(),
        apps_dir.clone(),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    // Host app with embedded helper components.
    let host = apps_dir.join("Host.app");
    let host_canon = {
        fs::create_dir_all(host.join("Contents/MacOS")).unwrap();
        write(
            &host.join("Contents/Info.plist"),
            host_plist("com.test.host", "Host").as_bytes(),
        );
        write(&host.join("Contents/MacOS/Host"), b"#!/bin/sh\n");
        write(
            &host.join("Contents/Library/LaunchDaemons/com.test.host.daemon.plist"),
            plist_xml("com.test.host.daemon", "/bin/echo").as_bytes(),
        );
        fs::create_dir_all(host.join("Contents/Library/LoginItems/Helper.app/Contents")).unwrap();
        write(
            &host.join("Contents/Library/LoginItems/Helper.app/Contents/Info.plist"),
            host_plist("com.test.host.helper", "Helper").as_bytes(),
        );
        canon(&host)
    };
    let policy = ProtectionPolicy::default();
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
        apps_dir: Some(&apps_dir),
        system_dir: Some(&root.join("sysapps")),
    });

    let la = home.join("Library/LaunchAgents");
    write(
        &la.join("com.test.agent.plist"),
        plist_xml(
            "com.test.agent",
            &format!("{}/Contents/MacOS/Host", host_canon.display()),
        )
        .as_bytes(),
    );
    write(
        &la.join("com.test.idle.plist"),
        plist_xml("com.test.idle", "/bin/ls").as_bytes(),
    );
    write(
        &la.join("com.test.unloaded.plist"),
        plist_xml("com.test.unloaded", "/bin/echo").as_bytes(),
    );
    write(
        &la.join("com.ghost.agent.plist"),
        plist_xml(
            "com.ghost.agent",
            &format!("{}/missing/Ghost.app/Contents/MacOS/Ghost", root.display()),
        )
        .as_bytes(),
    );
    write(
        &la.join("com.test.missingprog.plist"),
        plist_xml(
            "com.test.missingprog",
            &format!("{}/bin/does-not-exist", root.display()),
        )
        .as_bytes(),
    );
    write(&la.join("com.test.bad.plist"), b"this is not a plist");

    let gla = global_lib.join("LaunchAgents");
    write(
        &gla.join("com.third.agent.plist"),
        plist_xml("com.third.agent", "/bin/echo").as_bytes(),
    );
    let gld = global_lib.join("LaunchDaemons");
    write(
        &gld.join("com.third.daemon.plist"),
        plist_xml("com.third.daemon", "/bin/sleep").as_bytes(),
    );
    write(
        &gld.join("com.third.idle.plist"),
        plist_xml("com.third.idle", "/bin/echo").as_bytes(),
    );
    write(
        &gld.join("com.third.unprobed.plist"),
        plist_xml("com.third.unprobed", "/bin/echo").as_bytes(),
    );
    write(
        &gld.join("com.third.broken.plist"),
        plist_xml(
            "com.third.broken",
            &format!("{}/bin/missing-daemon", root.display()),
        )
        .as_bytes(),
    );
    write(
        &gld.join("com.btm.disabled.plist"),
        plist_xml("com.btm.disabled", "/bin/echo").as_bytes(),
    );

    let sla = system_lib.join("LaunchAgents");
    write(
        &sla.join("com.apple.foo.plist"),
        plist_xml("com.apple.foo", "/bin/echo").as_bytes(),
    );
    write(
        &helper_dir.join("com.third.helper"),
        b"#helper binary placeholder",
    );

    Lab {
        root,
        home,
        global_lib,
        system_lib,
        helper_dir,
        apps: discovery.apps,
        host_bundle: host_canon,
    }
}

fn xdg_records(lab: &Lab) -> Vec<BtmRecord> {
    let host_url = lab.host_bundle.to_string_lossy().into_owned();
    let enabled_disp = vec!["enabled".to_string(), "allowed".to_string()];
    let disabled_disp = vec![
        "disabled".to_string(),
        "disallowed".to_string(),
        "notified".to_string(),
    ];
    let disabled_daemon_url = lab
        .global_lib
        .join("LaunchDaemons/com.btm.disabled.plist")
        .to_string_lossy()
        .into_owned();
    vec![
        BtmRecord {
            name: Some("Host".into()),
            item_type: "app".into(),
            identifier: Some("2.com.test.host".into()),
            url: Some(host_url.clone()),
            bundle_id: Some("com.test.host".into()),
            disposition: vec!["disabled".into(), "allowed".into()],
            ..Default::default()
        },
        BtmRecord {
            name: Some("Host Login Helper".into()),
            developer_name: Some("Test Dev".into()),
            team_id: Some("TEAM0001".into()),
            item_type: "login item".into(),
            flags: vec!["sandboxed".into()],
            disposition: enabled_disp,
            identifier: Some("4.com.test.host.helper".into()),
            url: Some("Contents/Library/LoginItems/Helper.app".into()),
            bundle_id: Some("com.test.host.helper".into()),
            parent_identifier: Some("2.com.test.host".into()),
            ..Default::default()
        },
        BtmRecord {
            name: Some("Disabled Login Item".into()),
            item_type: "login item".into(),
            disposition: disabled_disp,
            identifier: Some("4.com.test.disabled".into()),
            url: Some("Contents/Library/LoginItems/Missing.app".into()),
            bundle_id: Some("com.test.disabled".into()),
            parent_identifier: Some("2.com.test.host".into()),
            ..Default::default()
        },
        BtmRecord {
            name: Some("BTM Disabled Daemon".into()),
            item_type: "legacy daemon".into(),
            disposition: vec!["disabled".into(), "allowed".into()],
            identifier: Some("16.com.btm.disabled".into()),
            url: Some(disabled_daemon_url),
            ..Default::default()
        },
    ]
}

struct ScanOpts {
    gui_known: bool,
    include_system: bool,
    btm_readable: bool,
}

fn run_scan(lab: &Lab, opts: &ScanOpts) -> muxlayer_cleanup::startup::StartupScan {
    let mut gui: HashMap<String, Option<i64>> = HashMap::new();
    gui.insert("com.test.agent".into(), Some(1234));
    gui.insert("com.test.idle".into(), None);
    gui.insert("com.apple.foo".into(), Some(55));
    let mut sys: HashMap<String, Option<i64>> = HashMap::new();
    sys.insert("com.third.daemon".into(), Some(999));
    sys.insert("com.third.idle".into(), None);
    let records = xdg_records(lab);
    scan_startup(&StartupInput {
        home: &lab.home,
        gui_labels: &gui,
        gui_status_known: opts.gui_known,
        system_labels: &sys,
        btm_records: &records,
        btm_readable: opts.btm_readable,
        installed_apps: &lab.apps,
        include_system_builtins: opts.include_system,
        global_library_dir: Some(&lab.global_lib),
        system_library_dir: Some(&lab.system_lib),
        privileged_helper_dir: Some(&lab.helper_dir),
        probe_tools: false,
        uid: 501,
    })
}

fn find<'a>(
    scan: &'a muxlayer_cleanup::startup::StartupScan,
    suffix: &str,
) -> &'a muxlayer_cleanup::startup::StartupItem {
    scan.items
        .iter()
        .find(|i| i.path.ends_with(suffix))
        .unwrap_or_else(|| {
            panic!(
                "startup item {suffix} not found: {:?}",
                scan.items
                    .iter()
                    .map(|i| i.path.clone())
                    .collect::<Vec<_>>()
            )
        })
}

#[test]
fn user_agents_status_association_and_attention() {
    let lab = build();
    let scan = run_scan(
        &lab,
        &ScanOpts {
            gui_known: true,
            include_system: true,
            btm_readable: true,
        },
    );
    let running = find(&scan, "com.test.agent.plist");
    assert_eq!(running.kind, "user_launch_agent");
    assert_eq!(running.domain, "user");
    assert_eq!(running.state, "running");
    assert_eq!(running.running_pid, Some(1234));
    assert!(running.status_known);
    assert!(!running.attention);
    assert_eq!(
        running.associated_app.as_deref(),
        Some(lab.host_bundle.to_string_lossy().as_ref())
    );
    assert_eq!(running.bundle_id.as_deref(), Some("com.test.host"));
    assert_eq!(running.app_installed, Some(true));
    assert_eq!(running.run_at_load, Some(true));
    assert_eq!(running.capability, "read_only");

    let idle = find(&scan, "com.test.idle.plist");
    assert_eq!(idle.state, "loaded_not_running");
    assert_eq!(idle.running_pid, None);

    // Plist exists but is not loaded — never reported as running/enabled.
    let unloaded = find(&scan, "com.test.unloaded.plist");
    assert_eq!(unloaded.state, "not_loaded");
    assert!(unloaded.status_known);

    let orphan = find(&scan, "com.ghost.agent.plist");
    assert_eq!(orphan.state, "orphan");
    assert!(orphan.attention);
    assert!(orphan
        .attention_reasons
        .iter()
        .any(|r| r == "host_app_missing"));
    assert_eq!(orphan.app_installed, Some(false));
    assert!(orphan.notes.iter().any(|n| n.contains("plist")));

    let missing = find(&scan, "com.test.missingprog.plist");
    assert_eq!(missing.state, "target_missing");
    assert!(missing.attention);

    let bad = find(&scan, "com.test.bad.plist");
    assert_eq!(bad.state, "invalid");
    assert!(bad.attention);
    assert!(bad.attention_reasons.iter().any(|r| r == "plist_invalid"));

    // Never fabricates signatures when probing disabled.
    assert_eq!(running.signed, None);
    assert_eq!(running.signer, None);

    // Apple system component.
    let apple = find(&scan, "com.apple.foo.plist");
    assert!(apple.is_system);
    assert_eq!(apple.kind, "system_launch_agent");
    assert_eq!(apple.signer.as_deref(), Some("Apple"));
    assert_eq!(apple.capability, "read_only");
    assert_eq!(apple.running_pid, Some(55));

    // Without include_system_builtins the Apple plist is not listed.
    let scan2 = run_scan(
        &lab,
        &ScanOpts {
            gui_known: true,
            include_system: false,
            btm_readable: true,
        },
    );
    assert!(scan2
        .items
        .iter()
        .all(|i| !i.path.ends_with("com.apple.foo.plist")));
    // Unknown GUI status never claims loaded/not-loaded.
    let scan3 = run_scan(
        &lab,
        &ScanOpts {
            gui_known: false,
            include_system: true,
            btm_readable: true,
        },
    );
    let unknown_state = find(&scan3, "com.test.unloaded.plist");
    assert_eq!(unknown_state.state, "unknown");
    assert!(!unknown_state.status_known);
}

#[test]
fn global_agents_daemons_helpers_and_btm_enrichment() {
    let lab = build();
    let scan = run_scan(
        &lab,
        &ScanOpts {
            gui_known: true,
            include_system: true,
            btm_readable: true,
        },
    );
    let ga = find(&scan, "com.third.agent.plist");
    assert_eq!(ga.kind, "global_launch_agent");
    assert_eq!(ga.domain, "all_users");
    assert_eq!(ga.capability, "requires_additional_privilege");
    assert_eq!(ga.state, "not_loaded");

    let daemon = find(&scan, "com.third.daemon.plist");
    assert_eq!(daemon.kind, "system_launch_daemon");
    assert_eq!(daemon.state, "running");
    assert_eq!(daemon.running_pid, Some(999));
    assert_eq!(daemon.capability, "requires_additional_privilege");
    assert!(!daemon.is_system);

    let idle_daemon = find(&scan, "com.third.idle.plist");
    assert_eq!(idle_daemon.state, "loaded_not_running");

    let unprobed = find(&scan, "com.third.unprobed.plist");
    assert_eq!(unprobed.state, "unknown");
    assert!(!unprobed.status_known);

    let broken = find(&scan, "com.third.broken.plist");
    assert_eq!(broken.state, "target_missing");
    assert!(broken.attention);
    assert!(broken.notes.iter().any(|n| n.contains("管理员")));

    // BTM enrichment: disposition disabled marks the plist disabled.
    let btm_disabled = find(&scan, "com.btm.disabled.plist");
    assert_eq!(btm_disabled.state, "disabled");
    assert!(btm_disabled
        .btm_status
        .as_deref()
        .unwrap_or("")
        .contains("disabled"));

    // Privileged helper orphan.
    let helper = find(&scan, "com.third.helper");
    assert_eq!(helper.kind, "privileged_helper");
    assert_eq!(helper.capability, "requires_additional_privilege");
    assert!(helper.notes.iter().any(|n| n.contains("官方卸载")));

    // App-embedded components.
    let app_daemon = scan
        .items
        .iter()
        .find(|i| i.kind == "app_launch_daemon")
        .expect("app launch daemon component");
    assert_eq!(
        app_daemon.associated_app.as_deref(),
        Some(lab.host_bundle.to_string_lossy().as_ref())
    );
    assert_eq!(app_daemon.bundle_id.as_deref(), Some("com.test.host"));
    assert_eq!(app_daemon.capability, "requires_additional_privilege");
    assert!(app_daemon.path.contains("Host.app"));
    let login_helper = scan
        .items
        .iter()
        .find(|i| i.kind == "app_component" && i.path.contains("LoginItems"))
        .expect("login item component");
    assert_eq!(login_helper.launch_type, "login_item");
    assert_eq!(login_helper.capability, "read_only");

    // Login items from BTM.
    let login_items: Vec<_> = scan
        .items
        .iter()
        .filter(|i| i.kind == "login_item" && i.domain == "login_items")
        .collect();
    assert_eq!(login_items.len(), 2);
    let enabled = login_items
        .iter()
        .find(|i| i.name == "Host Login Helper")
        .unwrap();
    assert_eq!(enabled.state, "enabled");
    assert!(!enabled.attention);
    assert_eq!(enabled.team_id.as_deref(), Some("TEAM0001"));
    assert_eq!(enabled.capability, "requires_system_settings");
    assert_eq!(enabled.action_hint, "open_login_items_settings");
    assert!(enabled
        .path
        .ends_with("Contents/Library/LoginItems/Helper.app"));
    assert!(enabled.path.starts_with('/'));
    let disabled = login_items
        .iter()
        .find(|i| i.name == "Disabled Login Item")
        .unwrap();
    assert_eq!(disabled.state, "disabled");
    assert!(disabled.attention);
    assert!(disabled
        .attention_reasons
        .iter()
        .any(|r| r == "login_item_missing"));
    assert!(disabled.capability == "requires_system_settings");

    // Counts consistent.
    assert_eq!(scan.counts.total as usize, scan.items.len());
    assert!(scan.counts.running >= 2);
    assert!(scan.counts.attention >= 4);
    assert!(scan.counts.system_items >= 1);
    assert!(scan.btm_readable);
    assert!(scan
        .capabilities
        .iter()
        .any(|c| c.status == "requires_system_settings"));

    // BTM unreadable -> warning, no login items, fails closed.
    let scan_no_btm = run_scan(
        &lab,
        &ScanOpts {
            gui_known: true,
            include_system: false,
            btm_readable: false,
        },
    );
    assert!(scan_no_btm.warnings.iter().any(|w| w.contains("系统设置")));
    assert!(scan_no_btm.items.iter().all(|i| i.domain != "login_items"));
}

#[test]
fn settings_deep_link_and_matrix_shape() {
    let url = login_items_settings_url(501);
    assert!(url.starts_with("x-apple.systempreferences:"));
    assert!(url.contains("LoginItems"));
    let rows = capability_matrix();
    assert!(!rows.is_empty());
    for r in &rows {
        assert!(!r.capability.is_empty());
        assert!(!r.description_key.is_empty());
        assert!(!r.status.is_empty());
    }
}

#[test]
fn btm_real_parser_smoke_when_available() {
    // Parsing a synthetic dump is deterministic; also verify the record list
    // is type-filtered (records without a Type line are ignored).
    let recs = parse_btm_dump("Items:\n #1:\n Name: x\n Type: app (0x2)\n");
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].item_type, "app");
    assert!(parse_btm_dump("nothing here").is_empty());
}
