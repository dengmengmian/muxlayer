//! R3 application discovery / ownership evidence / leftover tests (synthetic apps only).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::app::{
    discover_apps, scan_associations, scan_leftovers, AppInfo, AssociationInput, DiscoverInput,
    LeftoverInput, RunningApp,
};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::ProtectionRule;

struct Lab {
    root: PathBuf,
    home: PathBuf,
    apps: PathBuf,
    sysapps: PathBuf,
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn info_plist(name: &str, bid: Option<&str>, version: &str) -> String {
    let bid_line = bid
        .map(|b| format!("  <key>CFBundleIdentifier</key>\n  <string>{b}</string>\n"))
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>{name}</string>
  <key>CFBundleDisplayName</key>
  <string>{name}</string>
  <key>CFBundleShortVersionString</key>
  <string>{version}</string>
  <key>CFBundleVersion</key>
  <string>100</string>
  <key>CFBundleExecutable</key>
  <string>{name}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
{bid_line}</dict>
</plist>"#
    )
}

fn make_app(dir: &Path, file_name: &str, name: &str, bid: Option<&str>, version: &str) -> PathBuf {
    let bundle = dir.join(file_name);
    write(
        &bundle.join("Contents/Info.plist"),
        info_plist(name, bid, version).as_bytes(),
    );
    write(
        &bundle.join(format!("Contents/MacOS/{name}")),
        b"#!/bin/sh\n",
    );
    bundle
}

impl Lab {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        let apps = root.join("apps");
        let sysapps = root.join("sysapps");
        for d in [
            home.join("Library/Caches"),
            home.join("Library/Logs"),
            home.join("Library/HTTPStorages"),
            home.join("Library/WebKit"),
            home.join("Library/Preferences"),
            home.join("Library/Saved Application State"),
            home.join("Library/Application Support"),
            home.join("Library/Application Scripts"),
            home.join("Library/Containers"),
            home.join("Library/Group Containers"),
            home.join("Library/LaunchAgents"),
            apps.clone(),
            sysapps.clone(),
        ] {
            fs::create_dir_all(d).unwrap();
        }
        // Keep the temp dir alive by leaking the path (removed when /tmp cleans
        // up; tests need it across calls). Use a canonical root instead of
        // TempDir whose drop would delete files mid-test.
        std::mem::forget(tmp);
        Self {
            root,
            home,
            apps,
            sysapps,
        }
    }

    fn lib(&self) -> PathBuf {
        self.home.join("Library")
    }
}

fn discover(
    lab: &Lab,
    running: &[RunningApp],
    running_known: bool,
    policy: &ProtectionPolicy,
) -> Vec<AppInfo> {
    let input = DiscoverInput {
        home: &lab.home,
        extra_dirs: &[],
        running,
        running_known,
        self_path: None,
        policy,
        probe_tools: false,
        pkg_receipts: &[],
        caskroom_dirs: &[],
        include_system: true,
        apps_dir: Some(&lab.apps),
        system_dir: Some(&lab.sysapps),
    };
    discover_apps(&input).apps
}

fn build_fixture() -> (Lab, Vec<AppInfo>, ProtectionPolicy) {
    let lab = Lab::new();
    let lib = lab.lib();
    make_app(
        &lab.apps,
        "Alpha.app",
        "Alpha",
        Some("com.test.alpha"),
        "1.2.3",
    );
    make_app(&lab.apps, "Beta.app", "Alpha", Some("com.test.beta"), "2.0");
    let gamma = make_app(
        &lab.apps,
        "Gamma.app",
        "Gamma",
        Some("com.test.gamma"),
        "3.0",
    );
    write(
        &gamma.join("Contents/Library/LaunchDaemons/com.test.gamma.daemon.plist"),
        b"<plist><dict><key>Label</key><string>com.test.gamma.daemon</string></dict></plist>",
    );
    // Incomplete bundle (no Info.plist)
    write(&lab.apps.join("Broken.app/Contents/MacOS/Broken"), b"bin");
    make_app(
        &lab.apps,
        "Systemish.app",
        "Systemish",
        Some("com.apple.TestSystemish"),
        "1.0",
    );
    make_app(
        &lab.apps,
        "MuxLayer.app",
        "MuxLayer",
        Some("com.mengmian.agentgate"),
        "2.0.23",
    );
    make_app(
        &lab.apps,
        "Delta.app",
        "Delta",
        Some("com.test.delta"),
        "1.0",
    );
    make_app(
        &lab.apps,
        "Delta2.app",
        "Delta",
        Some("com.test.delta"),
        "1.0",
    );
    make_app(
        &lab.apps,
        "Epsilon.app",
        "Epsilon",
        Some("com.test.epsilon"),
        "1.0",
    );
    // ~/Applications user app
    make_app(
        &lab.home.join("Applications"),
        "UserApp.app",
        "UserApp",
        Some("com.test.userapp"),
        "0.1",
    );
    // System app dir
    make_app(
        &lab.sysapps,
        "SysApp.app",
        "SysApp",
        Some("com.test.in.system.dir"),
        "1.0",
    );

    // Associated data for alpha.
    write(
        &lib.join("Caches/com.test.alpha/big.cache"),
        &vec![1u8; 20000],
    );
    write(
        &lib.join("Caches/com.test.beta/other.cache"),
        &vec![2u8; 5000],
    );
    write(&lib.join("Logs/com.test.alpha/run.log"), b"log-line\n");
    write(
        &lib.join("HTTPStorages/com.test.alpha/store.bin"),
        &vec![3u8; 4096],
    );
    write(
        &lib.join("WebKit/com.test.alpha/website.bin"),
        &vec![4u8; 4096],
    );
    write(
        &lib.join("Preferences/com.test.alpha.plist"),
        b"<plist><dict/></plist>",
    );
    write(
        &lib.join("Saved Application State/com.test.alpha.savedState/data.data"),
        b"saved",
    );
    write(
        &lib.join("Application Support/com.test.alpha/data.db"),
        &vec![5u8; 9000],
    );
    write(
        &lib.join("Application Scripts/com.test.alpha/script.sh"),
        b"#!/bin/sh\n",
    );
    write(
        &lib.join("Containers/com.test.alpha/.com.apple.containermanagerd.metadata.plist"),
        b"<plist><dict><key>MCMMetadataIdentifier</key><string>com.test.alpha</string></dict></plist>",
    );
    write(
        &lib.join("Containers/com.test.alpha/Documents/note.txt"),
        b"container-note",
    );
    write(
        &lib.join("Containers/com.test.beta/.com.apple.containermanagerd.metadata.plist"),
        b"<plist><dict><key>MCMMetadataIdentifier</key><string>com.test.gamma</string></dict></plist>",
    );
    write(
        &lib.join("Group Containers/group.test.shared/shared.db"),
        b"shared",
    );
    write(
        &lib.join("Group Containers/group.test.only/only.db"),
        b"only",
    );
    // LaunchAgent for alpha with Program inside bundle.
    let alpha_canon = fs::canonicalize(lab.apps.join("Alpha.app")).unwrap();
    write(
        &lib.join("LaunchAgents/com.test.alpha.agent.plist"),
        format!(
            "<plist><dict><key>Label</key><string>com.test.alpha.agent</string><key>ProgramArguments</key><array><string>{}/Contents/MacOS/Alpha</string></array></dict></plist>",
            alpha_canon.display()
        )
        .as_bytes(),
    );
    // L3 name-similar entries
    write(
        &lib.join("Application Support/AlphaExtra/settings.json"),
        b"{}",
    );
    write(
        &lib.join("Application Support/UnrelatedTool/settings.json"),
        b"{}",
    );

    let rules = vec![ProtectionRule {
        id: "u1".to_string(),
        kind: "app".to_string(),
        value: "com.test.epsilon".to_string(),
        note: Some("keep".to_string()),
    }];
    let policy = ProtectionPolicy::new(&rules, &[]);
    let running = vec![RunningApp {
        bundle_id: Some("com.test.beta".to_string()),
        path: None,
    }];
    let apps = discover(&lab, &running, true, &policy);
    (lab, apps, policy)
}

fn find_app<'a>(apps: &'a [AppInfo], bid: &str) -> &'a AppInfo {
    apps.iter()
        .find(|a| a.bundle_id.as_deref() == Some(bid))
        .unwrap_or_else(|| panic!("app {bid} not found"))
}

#[test]
fn discovery_identifies_metadata_protection_and_blocks() {
    let (lab, apps, _policy) = build_fixture();
    assert!(apps.len() >= 10, "apps found: {}", apps.len());
    let alpha = find_app(&apps, "com.test.alpha");
    assert_eq!(alpha.name, "Alpha");
    assert_eq!(alpha.version.as_deref(), Some("1.2.3"));
    assert!(
        alpha.uninstallable,
        "plain app should be uninstallable: {:?}",
        alpha.blocked_reasons
    );
    assert!(alpha.size.size_known);
    assert!(alpha.size.allocated_bytes > 0);

    let beta = find_app(&apps, "com.test.beta");
    assert!(beta.is_running);
    assert!(beta.blocked_reasons.iter().any(|r| r == "running"));
    assert!(!beta.uninstallable);
    assert_eq!(beta.name, "Alpha", "same display name, different bundle id");

    let gamma = find_app(&apps, "com.test.gamma");
    assert!(gamma.official_uninstall);
    assert!(gamma.official_reasons.iter().any(|r| r == "launch_daemon"));
    assert!(gamma
        .blocked_reasons
        .iter()
        .any(|r| r == "official_uninstaller"));
    assert!(!gamma.batch_eligible);

    let systemish = find_app(&apps, "com.apple.TestSystemish");
    assert!(systemish.is_system);
    assert!(systemish.blocked_reasons.iter().any(|r| r == "system"));

    let mux = find_app(&apps, "com.mengmian.agentgate");
    assert!(mux.is_self);
    assert!(mux.blocked_reasons.iter().any(|r| r == "self"));

    let epsilon = find_app(&apps, "com.test.epsilon");
    assert!(epsilon.protected);
    assert!(epsilon.blocked_reasons.iter().any(|r| r == "protected"));

    let broken = apps
        .iter()
        .find(|a| a.path.ends_with("Broken.app"))
        .expect("broken app listed");
    assert!(broken.incomplete_bundle);
    assert!(broken
        .blocked_reasons
        .iter()
        .any(|r| r == "incomplete_bundle"));

    let deltas: Vec<&AppInfo> = apps
        .iter()
        .filter(|a| a.bundle_id.as_deref() == Some("com.test.delta"))
        .collect();
    assert_eq!(deltas.len(), 2, "both copies listed independently");
    for d in &deltas {
        assert_eq!(d.same_bundle_copies.len(), 1);
        assert!(!d.batch_eligible);
        assert!(d.uninstallable, "individual uninstall still allowed");
    }

    let user_app = find_app(&apps, "com.test.userapp");
    assert!(user_app.path.contains("home/Applications"));
    assert!(user_app.uninstallable);

    let sys = apps
        .iter()
        .find(|a| a.path.ends_with("SysApp.app"))
        .unwrap();
    assert!(sys.is_system, "path under system dir is protected");
    assert!(!sys.uninstallable);

    // Unknown source/signature never fabricated.
    assert_eq!(alpha.source, "unknown");
    assert_eq!(alpha.signed, None);
    assert_eq!(alpha.team_id, None);
    assert_eq!(alpha.last_used_ms, None);
    let _ = lab;
}

#[test]
fn association_evidence_levels_and_defaults() {
    let (lab, apps, policy) = build_fixture();
    let alpha = find_app(&apps, "com.test.alpha").clone();
    let groups = vec![
        "group.test.shared".to_string(),
        "group.test.only".to_string(),
    ];
    let mut claims: HashMap<String, Vec<String>> = HashMap::new();
    claims.insert(
        "group.test.shared".to_string(),
        vec!["com.test.alpha".to_string(), "com.test.beta".to_string()],
    );
    claims.insert(
        "group.test.only".to_string(),
        vec!["com.test.alpha".to_string()],
    );
    let scan = scan_associations(&AssociationInput {
        app: &alpha,
        home: &lab.home,
        installed: &apps,
        app_groups: &groups,
        group_claims: &claims,
        claims_complete: true,
        running_known: true,
        running: &[],
        policy: &policy,
        scan_system_level: false,
    });
    assert!(!scan.app_running);
    let by = |cat: &str, suffix: &str| -> &muxlayer_cleanup::app::AssociationItem {
        scan.items
            .iter()
            .find(|i| i.category == cat && i.path.ends_with(suffix))
            .unwrap_or_else(|| panic!("missing {cat} {suffix}"))
    };
    // L1 exact + deep defaults
    let cache = by("cache", "Caches/com.test.alpha");
    assert_eq!(cache.evidence, "exact_bundle_id");
    assert_eq!(cache.confidence, "certain");
    assert!(cache.default_selected_deep);
    assert!(cache.batch_allowed);
    assert!(cache.selectable);
    assert!(cache.allocated_bytes >= 16000);
    let logs = by("logs", "Logs/com.test.alpha");
    assert!(logs.default_selected_deep);
    assert!(by("http_storages", "HTTPStorages/com.test.alpha").default_selected_deep);
    // D-class default unselected
    let prefs = by("preferences", "Preferences/com.test.alpha.plist");
    assert!(!prefs.default_selected_deep);
    assert_eq!(prefs.kind, "file");
    let support = by("app_support", "Application Support/com.test.alpha");
    assert!(!support.default_selected_deep);
    assert_eq!(support.risk, "high");
    assert!(!by("webkit", "WebKit/com.test.alpha").default_selected_deep);
    assert!(!by("saved_state", "com.test.alpha.savedState").default_selected_deep);
    assert!(!by("app_scripts", "Application Scripts/com.test.alpha").default_selected_deep);

    // Container metadata verified -> L1 certain
    let container = by("container", "Containers/com.test.alpha");
    assert_eq!(container.evidence, "container_metadata");
    assert_eq!(container.confidence, "certain");
    assert!(!container.default_selected_deep);

    // Exclusive group container selectable L1 D; shared group container locked.
    let only = by("group_container", "group.test.only");
    assert_eq!(only.evidence, "app_group_entitlement");
    assert!(only.selectable);
    assert!(!only.default_selected_deep);
    let shared = by("group_container", "group.test.shared");
    assert!(shared.shared);
    assert!(!shared.selectable);
    assert_eq!(shared.evidence, "shared");
    assert!(!shared.default_selected_deep);

    // LaunchAgent Program inside bundle -> L1
    let agent = by("launch_agent", "com.test.alpha.agent.plist");
    assert_eq!(agent.evidence, "launch_agent_program");
    assert_eq!(agent.confidence, "certain");
    assert!(!agent.default_selected_deep);
    assert!(!agent.batch_allowed);

    // L3 heuristic name similarity: never default, never batch, high risk.
    let heuristic = scan
        .items
        .iter()
        .find(|i| i.evidence == "heuristic" && i.path.ends_with("AlphaExtra"))
        .expect("heuristic name-similar item");
    assert_eq!(heuristic.confidence, "heuristic");
    assert!(!heuristic.default_selected_deep);
    assert!(!heuristic.batch_allowed);
    assert_eq!(heuristic.risk, "high");
    // Name similarity alone must never authorize deletion (not even manually).
    assert!(!heuristic.selectable);
    // Unrelated directory with no name/bundle relation is never listed.
    assert!(!scan.items.iter().any(|i| i.path.ends_with("UnrelatedTool")));
    // Beta's cache never attributed to alpha.
    assert!(!scan.items.iter().any(|i| i.path.contains("com.test.beta")));

    // Container metadata mismatch degrades to L2 (strong but not certain).
    let beta = find_app(&apps, "com.test.beta").clone();
    let beta_running = vec![RunningApp {
        bundle_id: Some("com.test.beta".to_string()),
        path: None,
    }];
    let scan_b = scan_associations(&AssociationInput {
        app: &beta,
        home: &lab.home,
        installed: &apps,
        app_groups: &[],
        group_claims: &HashMap::new(),
        claims_complete: true,
        running_known: true,
        running: &beta_running,
        policy: &policy,
        scan_system_level: false,
    });
    assert!(scan_b.app_running, "beta marked running");
    let beta_container = scan_b
        .items
        .iter()
        .find(|i| i.category == "container")
        .unwrap();
    assert_eq!(beta_container.evidence, "container_name_only");
    assert_eq!(beta_container.confidence, "likely");
    assert!(!beta_container.default_selected_deep);
    assert!(beta_container.notes.iter().any(|n| n.contains("运行")));
}

#[test]
fn incomplete_claim_info_marks_group_shared_conservatively() {
    let (lab, apps, policy) = build_fixture();
    let alpha = find_app(&apps, "com.test.alpha").clone();
    let groups = vec!["group.test.only".to_string()];
    let mut claims: HashMap<String, Vec<String>> = HashMap::new();
    claims.insert(
        "group.test.only".to_string(),
        vec!["com.test.alpha".to_string()],
    );
    let scan = scan_associations(&AssociationInput {
        app: &alpha,
        home: &lab.home,
        installed: &apps,
        app_groups: &groups,
        group_claims: &claims,
        claims_complete: false,
        running_known: true,
        running: &[],
        policy: &policy,
        scan_system_level: false,
    });
    let only = scan
        .items
        .iter()
        .find(|i| i.path.ends_with("group.test.only"))
        .unwrap();
    assert!(only.shared);
    assert!(!only.selectable);
    assert_eq!(only.reason, "shared_uncertain");
}

#[test]
fn running_app_disables_defaults_and_notes_user() {
    let (lab, apps, policy) = build_fixture();
    let alpha = find_app(&apps, "com.test.alpha").clone();
    let running = vec![RunningApp {
        bundle_id: Some("com.test.alpha".to_string()),
        path: None,
    }];
    let scan = scan_associations(&AssociationInput {
        app: &alpha,
        home: &lab.home,
        installed: &apps,
        app_groups: &[],
        group_claims: &HashMap::new(),
        claims_complete: true,
        running_known: true,
        running: &running,
        policy: &policy,
        scan_system_level: false,
    });
    assert!(scan.app_running);
    for item in &scan.items {
        assert!(
            !item.default_selected_deep,
            "running app must not preselect {}",
            item.path
        );
        assert!(
            !item.batch_allowed,
            "running app must not batch {}",
            item.path
        );
    }
    assert!(scan
        .items
        .iter()
        .find(|i| i.category == "cache")
        .unwrap()
        .notes
        .iter()
        .any(|n| n.contains("运行")));
}

#[test]
fn leftovers_require_missing_app_and_never_list_shared_or_system() {
    let (lab, apps, policy) = build_fixture();
    let lib = lab.lib();
    // Remove alpha from installed set -> its exact data becomes leftover.
    let mut installed: HashSet<String> = apps
        .iter()
        .filter_map(|a| a.bundle_id.clone())
        .map(|b| b.to_ascii_lowercase())
        .collect();
    installed.remove("com.test.alpha");
    // Orphan LaunchAgent for a ghost app.
    write(
        &lib.join("LaunchAgents/com.ghost.agent.plist"),
        b"<plist><dict><key>Label</key><string>com.ghost.agent</string><key>ProgramArguments</key><array><string>/Applications/Ghost.app/Contents/MacOS/Ghost</string></array></dict></plist>",
    );
    // com.apple and group.* must never be listed.
    write(&lib.join("Caches/com.apple.protected/file"), b"x");
    write(&lib.join("Group Containers/group.unclaimed/file"), b"x");
    // Symlink candidate must not be followed.
    let target = lab.root.join("outside-target");
    write(&target.join("secret.txt"), b"secret");
    std::os::unix::fs::symlink(&target, lib.join("Caches/com.test.symlinked")).unwrap();
    // User document area is not scanned.
    write(&lab.home.join("Documents/com.orphan.doc/file"), b"doc");

    let scan = scan_leftovers(&LeftoverInput {
        home: &lab.home,
        installed_bundle_ids: &installed,
        policy: &policy,
    });
    let find = |suffix: &str| scan.items.iter().find(|i| i.path.ends_with(suffix));
    let cache = find("Caches/com.test.alpha").expect("exact leftover cache");
    assert_eq!(cache.evidence, "exact_bundle_id");
    assert_eq!(cache.confidence, "likely");
    assert!(cache.selectable);
    assert!(cache.accessible);
    assert!(cache.allocated_bytes >= 16000);
    assert!(find("Preferences/com.test.alpha.plist").is_some());
    assert!(find("Logs/com.test.alpha").is_some());
    assert_eq!(
        find("Containers/com.test.alpha").unwrap().evidence,
        "container_metadata"
    );
    // Orphan launch agent.
    let ghost = find("LaunchAgents/com.ghost.agent.plist").expect("orphan agent");
    assert_eq!(ghost.category, "launch_agent_orphan");
    assert!(ghost.selectable);
    assert!(ghost.notes.iter().any(|n| n.contains("Ghost.app")));
    // Never listed: com.apple.*, group.*, installed apps, documents.
    assert!(find("Caches/com.apple.protected").is_none());
    assert!(find("group.unclaimed").is_none());
    assert!(find("Caches/com.test.beta").is_none());
    assert!(scan.items.iter().all(|i| !i.path.contains("/Documents/")));
    // Symlink candidate listed as inaccessible and not selectable.
    let sym = find("Caches/com.test.symlinked").expect("symlink listed read-only");
    assert!(!sym.selectable);
    assert!(!sym.accessible);
    // All leftovers require explicit selection.
    for item in &scan.items {
        assert!(!item.selectable || item.size_known || !item.accessible);
    }
    // Protection applies.
    let rules = vec![ProtectionRule {
        id: "p1".into(),
        kind: "path".into(),
        value: lib
            .join("Caches/com.test.alpha")
            .to_string_lossy()
            .to_string(),
        note: None,
    }];
    let protected_policy = ProtectionPolicy::new(&rules, &[]);
    let scan2 = scan_leftovers(&LeftoverInput {
        home: &lab.home,
        installed_bundle_ids: &installed,
        policy: &protected_policy,
    });
    let protected_cache = scan2
        .items
        .iter()
        .find(|i| i.path.ends_with("Caches/com.test.alpha"))
        .unwrap();
    assert!(protected_cache.protected);
    assert!(!protected_cache.selectable);
}

#[test]
fn heuristic_word_does_not_match_generic_or_short_names() {
    // App called "Data" (generic) or "App" must not fuzzy-match directories.
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let home = root.join("home");
    let apps_dir = root.join("apps");
    fs::create_dir_all(home.join("Library/Caches")).unwrap();
    fs::create_dir_all(home.join("Library/Application Support")).unwrap();
    fs::create_dir_all(home.join("Library/Preferences")).unwrap();
    fs::create_dir_all(home.join("Library/Logs")).unwrap();
    fs::create_dir_all(&apps_dir).unwrap();
    make_app(
        &apps_dir,
        "Data.app",
        "Data",
        Some("com.vendor.data"),
        "1.0",
    );
    write(&home.join("Library/Application Support/data-cache/x"), b"x");
    write(&home.join("Library/Application Support/Database/x"), b"x");
    let policy = ProtectionPolicy::default();
    let apps = discover(
        &Lab {
            root: root.clone(),
            home: home.clone(),
            apps: apps_dir.clone(),
            sysapps: root.join("sysapps"),
        },
        &[],
        true,
        &policy,
    );
    let app = find_app(&apps, "com.vendor.data").clone();
    let scan = scan_associations(&AssociationInput {
        app: &app,
        home: &home,
        installed: &apps,
        app_groups: &[],
        group_claims: &HashMap::new(),
        claims_complete: true,
        running_known: true,
        running: &[],
        policy: &policy,
        scan_system_level: false,
    });
    assert!(
        scan.items.iter().all(|i| i.evidence != "heuristic"),
        "generic word 'data' must not produce heuristic matches: {:?}",
        scan.items
            .iter()
            .filter(|i| i.evidence == "heuristic")
            .map(|i| i.path.clone())
            .collect::<Vec<_>>()
    );
}


#[test]
fn evidence_states_lightweight_enriched_and_conflicting() {
    let (lab, apps, policy) = build_fixture();
    let light = find_app(&apps, "com.test.alpha");
    assert_eq!(
        light.evidence_state,
        muxlayer_cleanup::app::ApplicationEvidenceState::Discovered
    );
    assert_eq!(light.signed, None);
    // Re-discover with tools enabled: synthetic unsigned bundles produce a
    // definite negative signature result, never a fabricated "verified" state.
    let discovery = discover_apps(&DiscoverInput {
        home: &lab.home,
        extra_dirs: &[],
        running: &[],
        running_known: true,
        self_path: None,
        policy: &policy,
        probe_tools: true,
        pkg_receipts: &[],
        caskroom_dirs: &[],
        include_system: true,
        apps_dir: Some(&lab.apps),
        system_dir: Some(&lab.sysapps),
    });
    let alpha = discovery
        .apps
        .iter()
        .find(|a| a.bundle_id.as_deref() == Some("com.test.alpha"))
        .expect("alpha");
    assert_eq!(alpha.signed, Some(false));
    assert_eq!(
        alpha.evidence_state,
        muxlayer_cleanup::app::ApplicationEvidenceState::Unknown
    );
    // Duplicate bundle IDs are flagged conflicting and never auto-batched.
    let dup = discovery
        .apps
        .iter()
        .find(|a| a.bundle_id.as_deref() == Some("com.test.delta"))
        .expect("dup");
    assert_eq!(
        dup.evidence_state,
        muxlayer_cleanup::app::ApplicationEvidenceState::Conflicting
    );
    // A running app reports Running even before enrichment.
    let running = vec![RunningApp {
        bundle_id: Some("com.test.alpha".to_string()),
        path: None,
    }];
    let discovery_running = discover_apps(&DiscoverInput {
        home: &lab.home,
        extra_dirs: &[],
        running: &running,
        running_known: true,
        self_path: None,
        policy: &policy,
        probe_tools: false,
        pkg_receipts: &[],
        caskroom_dirs: &[],
        include_system: true,
        apps_dir: Some(&lab.apps),
        system_dir: Some(&lab.sysapps),
    });
    let running_alpha = discovery_running
        .apps
        .iter()
        .find(|a| a.bundle_id.as_deref() == Some("com.test.alpha"))
        .unwrap();
    assert_eq!(
        running_alpha.evidence_state,
        muxlayer_cleanup::app::ApplicationEvidenceState::Running
    );
}


