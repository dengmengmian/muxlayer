//! R4 smart-cleanup rule tests: positive/negative samples per rule, guards, trash purge.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use muxlayer_cleanup::app::{discover_apps, AppInfo, DiscoverInput, RunningApp};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rules::{
    purge_trash, scan_smart, scan_smart_cancellable, smart_rule_defs, trash_info, SmartInput,
    SmartScope,
};
use muxlayer_cleanup::types::ProtectionRule;

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn set_mtime(path: &Path, time: SystemTime) {
    let f = fs::OpenOptions::new().read(true).open(path).unwrap();
    f.set_modified(time).unwrap();
}

fn old_time(days: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(days * 86_400)
}

fn info_plist(name: &str, bid: &str) -> String {
    format!(
        "<plist version=\"1.0\"><dict><key>CFBundleName</key><string>{name}</string><key>CFBundleIdentifier</key><string>{bid}</string><key>CFBundleShortVersionString</key><string>1.0</string><key>CFBundleExecutable</key><string>{name}</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"
    )
}

fn make_app(apps: &Path, name: &str, bid: &str) -> PathBuf {
    let b = apps.join(format!("{name}.app"));
    write(
        &b.join("Contents/Info.plist"),
        info_plist(name, bid).as_bytes(),
    );
    write(&b.join(format!("Contents/MacOS/{name}")), b"#!/bin/sh\n");
    b
}

struct Lab {
    root: PathBuf,
    home: PathBuf,
    temp: PathBuf,
    apps: Vec<AppInfo>,
    running: Vec<RunningApp>,
    policy: ProtectionPolicy,
}

impl Lab {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        std::mem::forget(tmp);
        let home = root.join("home");
        let tmp_dir = root.join("tmp");
        let apps_dir = root.join("apps");
        let sys_dir = root.join("sys");
        let lib = home.join("Library");
        for d in [
            lib.join("Caches"),
            lib.join("Logs/DiagnosticReports"),
            lib.join("Preferences"),
            lib.join("Application Support"),
            lib.join("Containers"),
            lib.join("Group Containers"),
            lib.join("LaunchAgents"),
            home.join("Saved Application State"),
            home.join("Downloads"),
            home.join(".Trash"),
            tmp_dir.clone(),
            apps_dir.clone(),
            sys_dir.clone(),
        ] {
            fs::create_dir_all(d).unwrap();
        }
        let installed = [
            ("Alpha", "com.test.alpha"),
            ("RunApp", "com.test.run"),
            ("Vault", "com.1password.test"),
            ("Chrome", "com.google.chrome"),
            ("Chromium", "org.chromium.chromium"),
            ("Edge", "com.microsoft.edgemac"),
            ("Brave", "com.brave.browser"),
            ("Firefox", "org.mozilla.firefox"),
            ("ProtectedApp", "com.test.prot"),
        ];
        for (name, bid) in installed {
            make_app(&apps_dir, name, bid);
        }
        let running = vec![
            RunningApp {
                bundle_id: Some("com.test.run".to_string()),
                path: None,
            },
            RunningApp {
                bundle_id: Some("com.google.chrome".to_string()),
                path: None,
            },
        ];
        let rules = vec![ProtectionRule {
            id: "p-cache".into(),
            kind: "path".into(),
            value: lib
                .join("Caches/com.test.prot")
                .to_string_lossy()
                .to_string(),
            note: None,
        }];
        let policy = ProtectionPolicy::new(&rules, &[]);
        let discovery = discover_apps(&DiscoverInput {
            home: &home,
            extra_dirs: &[],
            running: &running,
            running_known: true,
            self_path: None,
            policy: &policy,
            probe_tools: false,
            pkg_receipts: &[],
            caskroom_dirs: &[],
            include_system: false,
            apps_dir: Some(&apps_dir),
            system_dir: Some(&sys_dir),
        });
        Self {
            root,
            home,
            temp: tmp_dir,
            apps: discovery.apps,
            running,
            policy,
        }
    }

    fn lib(&self) -> PathBuf {
        self.home.join("Library")
    }

    fn scan(
        &self,
        overrides: impl FnOnce(&mut SmartInput<'_>),
    ) -> muxlayer_cleanup::rules::SmartScan {
        let scope = SmartScope::default();
        let mut input = SmartInput {
            home: &self.home,
            temp_dir: &self.temp,
            installed_apps: &self.apps,
            running: &self.running,
            running_known: true,
            policy: &self.policy,
            now_ms: muxlayer_cleanup::util::now_ms(),
            temp_min_age_days: 7,
            temp_dir_min_age_days: 30,
            log_min_age_days: 7,
            crash_min_age_days: 7,
            scope: &scope,
        };
        overrides(&mut input);
        scan_smart(&input)
    }
}

fn build_all_fixtures() -> Lab {
    let lab = Lab::new();
    let lib = lab.lib();
    // App caches
    write(
        &lib.join("Caches/com.test.alpha/big.cache"),
        &vec![1u8; 12000],
    );
    write(&lib.join("Caches/com.test.run/big.cache"), &vec![1u8; 6000]);
    write(
        &lib.join("Caches/com.1password.test/vault.bin"),
        &vec![2u8; 4000],
    );
    write(
        &lib.join("Caches/com.test.prot/secret.bin"),
        &vec![3u8; 4000],
    );
    write(&lib.join("Caches/com.apple.xyz/system.bin"), b"system");
    write(&lib.join("Caches/com.gone.old/left.bin"), &vec![4u8; 4000]);
    write(
        &lib.join("Caches/Homebrew/downloads/bottle.tar.gz"),
        &vec![5u8; 5000],
    );
    write(
        &lib.join("Caches/com.google.chrome/should_not_be_app_cache"),
        b"x",
    );
    // Logs
    let old_log = lib.join("Logs/com.test.alpha/old.log");
    write(&old_log, b"old log");
    set_mtime(&old_log, old_time(10));
    write(&lib.join("Logs/com.test.alpha/active.log"), b"active log");
    let run_log = lib.join("Logs/com.test.run/old.log");
    write(&run_log, b"running app log");
    set_mtime(&run_log, old_time(10));
    // Crash reports
    let old_crash = lib.join("Logs/DiagnosticReports/old.ips");
    write(&old_crash, b"crash");
    set_mtime(&old_crash, old_time(10));
    write(&lib.join("Logs/DiagnosticReports/new.ips"), b"fresh crash");
    let old_txt = lib.join("Logs/DiagnosticReports/note.txt");
    write(&old_txt, b"not a crash");
    set_mtime(&old_txt, old_time(10));
    // Temp
    let old_tmp = lab.temp.join("old.tmp");
    write(&old_tmp, b"old temp");
    set_mtime(&old_tmp, old_time(10));
    write(&lab.temp.join("new.tmp"), b"fresh temp");
    let old_dir = lab.temp.join("old-dir");
    let old_inner = old_dir.join("inner.bin");
    write(&old_inner, b"inner");
    set_mtime(&old_inner, old_time(40));
    set_mtime(&old_dir, old_time(40));
    let new_dir = lab.temp.join("new-dir");
    let new_inner = new_dir.join("inner.bin");
    write(&new_inner, b"inner");
    set_mtime(&new_inner, old_time(40));
    // (new_dir keeps current mtime)
    write(&lab.root.join("outside-secret.txt"), b"secret");
    std::os::unix::fs::symlink(
        lab.root.join("outside-secret.txt"),
        lab.temp.join("escape.lnk"),
    )
    .unwrap();
    // Browser caches
    let support = lib.join("Application Support");
    for rel in [
        "Google/Chrome/Default",
        "Google/Chrome/Profile 1",
        "Chromium/Default",
        "Microsoft Edge/Default",
        "BraveSoftware/Brave-Browser/Default",
    ] {
        let profile = support.join(rel);
        write(&profile.join("Cache/data_0"), &vec![6u8; 5000]);
        write(&profile.join("Code Cache/js/abc"), &vec![7u8; 3000]);
        write(&profile.join("GPUCache/gpu"), &vec![8u8; 2000]);
        // Protected browser user data: never listed.
        write(&profile.join("Cookies"), b"cookies");
        write(&profile.join("Login Data"), b"logins");
        write(&profile.join("History"), b"history");
        write(&profile.join("Bookmarks"), b"bookmarks");
        write(&profile.join("Session Storage/session"), b"session");
        write(&profile.join("Local Storage/leveldb/db"), b"localstorage");
        write(&profile.join("IndexedDB/idb"), b"indexeddb");
        write(&profile.join("Extensions/ext/state"), b"ext");
    }
    write(
        &lib.join("Caches/Firefox/Profiles/p1/cache2/entries/a"),
        &vec![9u8; 4000],
    );
    write(
        &lib.join("Caches/Firefox/Profiles/p1/startupCache/b"),
        &vec![10u8; 2000],
    );
    write(
        &support.join("Firefox/Profiles/p1/cookies.sqlite"),
        b"cookies",
    );
    write(&support.join("Firefox/Profiles/p1/prefs.js"), b"prefs");
    // Installers
    write(&lab.home.join("Downloads/app-setup.dmg"), &vec![11u8; 3000]);
    write(&lab.home.join("Downloads/tool.pkg"), &vec![12u8; 3000]);
    write(&lab.home.join("Downloads/bundle.mpkg"), &vec![13u8; 3000]);
    write(&lab.home.join("Downloads/archive.zip"), b"zip");
    write(&lab.home.join("Downloads/notes.txt"), b"note");
    // Trash
    write(&lab.home.join(".Trash/deleted.bin"), &vec![14u8; 6000]);
    write(
        &lab.home.join(".Trash/oldfolder/file.bin"),
        &vec![15u8; 4000],
    );
    let trash_link = lab.home.join(".Trash/escape-link");
    std::os::unix::fs::symlink(lab.root.join("outside-secret.txt"), &trash_link).unwrap();
    lab
}

#[test]
fn every_rule_has_a_positive_sample_and_guards_hold() {
    let lab = build_all_fixtures();
    let scan = lab.scan(|_| {});
    let rules: HashSet<String> = scan.items.iter().map(|i| i.rule_id.clone()).collect();
    for def in smart_rule_defs() {
        assert!(
            rules.contains(def.id),
            "rule {} has no positive sample: {:?}",
            def.id,
            rules
        );
    }
    let by_path = |suffix: &str| -> Vec<&muxlayer_cleanup::rules::SmartItem> {
        scan.items
            .iter()
            .filter(|i| i.path.ends_with(suffix))
            .collect()
    };

    // --- app_cache ---
    let alpha_cache = by_path("Caches/com.test.alpha");
    assert_eq!(alpha_cache.len(), 1);
    let a = alpha_cache[0];
    assert_eq!(a.rule_id, "smart.app_cache.v1");
    assert_eq!(a.category, "app_cache");
    assert_eq!(a.tier, "A");
    assert!(
        a.default_selected,
        "non-running plain app cache is auto-selected"
    );
    assert!(a.selectable);
    assert!(a.allocated_bytes >= 12000);
    assert_eq!(a.evidence, "exact_bundle_id");

    let run_cache = by_path("Caches/com.test.run")[0];
    assert!(run_cache.blocked);
    assert!(!run_cache.selectable);
    assert!(!run_cache.default_selected);
    assert_eq!(run_cache.blocked_reason.as_deref(), Some("app_running"));

    let sensitive_cache = by_path("Caches/com.1password.test")[0];
    assert!(sensitive_cache.blocked);
    assert!(!sensitive_cache.selectable);
    assert_eq!(
        sensitive_cache.blocked_reason.as_deref(),
        Some("protected_app")
    );

    let protected_cache = by_path("Caches/com.test.prot")[0];
    assert!(protected_cache.protected);
    assert!(!protected_cache.selectable);
    assert_eq!(protected_cache.blocked_reason.as_deref(), Some("protected"));

    assert!(by_path("Caches/com.apple.xyz").is_empty());
    assert!(scan
        .items
        .iter()
        .all(|i| !(i.rule_id == "smart.app_cache.v1" && i.path.contains("com.gone.old"))));
    // browser bundle cache is never handled as generic app cache
    assert!(scan
        .items
        .iter()
        .all(|i| !(i.rule_id == "smart.app_cache.v1" && i.path.contains("com.google.chrome"))));

    // --- cache_generic ---
    let brew = by_path("Caches/Homebrew")[0];
    assert_eq!(brew.rule_id, "smart.cache_generic.v1");
    assert_eq!(brew.tier, "C");
    assert!(!brew.default_selected);
    assert!(brew.selectable);
    assert!(brew.allocated_bytes >= 5000);

    // --- app_logs ---
    let old_log = by_path("Logs/com.test.alpha/old.log");
    assert_eq!(old_log.len(), 1);
    assert_eq!(old_log[0].rule_id, "smart.app_logs.v1");
    assert!(
        !old_log[0].default_selected,
        "logs are never default-selected"
    );
    assert!(old_log[0].selectable);
    assert!(
        by_path("Logs/com.test.alpha/active.log").is_empty(),
        "active/recent log excluded"
    );
    let run_log = by_path("Logs/com.test.run/old.log")[0];
    assert!(run_log.blocked);
    assert_eq!(run_log.blocked_reason.as_deref(), Some("app_running"));
    assert!(scan
        .items
        .iter()
        .all(|i| !(i.rule_id == "smart.app_logs.v1" && i.path.contains("DiagnosticReports"))));

    // --- crash_reports ---
    let crash = by_path("Logs/DiagnosticReports/old.ips");
    assert_eq!(crash.len(), 1);
    assert_eq!(crash[0].rule_id, "smart.crash_reports.v1");
    assert!(!crash[0].default_selected);
    assert!(crash[0].selectable);
    assert!(by_path("Logs/DiagnosticReports/new.ips").is_empty());
    assert!(by_path("Logs/DiagnosticReports/note.txt").is_empty());

    // --- temp files/dirs ---
    let old_file = by_path("old.tmp");
    assert_eq!(old_file.len(), 1);
    assert_eq!(old_file[0].rule_id, "smart.user_temp.files.v1");
    assert!(!old_file[0].default_selected);
    assert!(old_file[0].selectable);
    assert!(by_path("new.tmp").is_empty());
    assert!(
        by_path("escape.lnk").is_empty(),
        "symlink in temp never listed"
    );
    let old_dir = by_path("old-dir");
    assert_eq!(old_dir.len(), 1);
    assert_eq!(old_dir[0].rule_id, "smart.user_temp.dirs.v1");
    assert!(!old_dir[0].default_selected);
    assert!(old_dir[0].selectable);
    assert!(
        by_path("new-dir").is_empty(),
        "directory with recent content excluded"
    );

    // --- browser caches ---
    let cache_items: Vec<_> = scan
        .items
        .iter()
        .filter(|i| i.category == "browser_cache")
        .collect();
    for item in &cache_items {
        let lower = item.path.to_ascii_lowercase();
        for forbidden in [
            "/cookies",
            "login data",
            "/history",
            "bookmarks",
            "session storage",
            "local storage",
            "indexeddb",
            "/extensions/",
            "cookies.sqlite",
            "prefs.js",
        ] {
            assert!(
                !lower.contains(forbidden),
                "browser user data must never be listed: {}",
                item.path
            );
        }
    }
    let chrome_rule_items: Vec<_> = cache_items
        .iter()
        .filter(|i| i.rule_id == "smart.browser_cache.chrome.v1")
        .collect();
    assert!(
        chrome_rule_items.len() >= 6,
        "Chrome caches across 2 profiles"
    );
    for item in &chrome_rule_items {
        assert!(
            item.blocked,
            "running Chrome blocks cache items: {}",
            item.path
        );
        assert!(!item.selectable);
        assert!(!item.default_selected);
        assert_eq!(item.blocked_reason.as_deref(), Some("browser_running"));
    }
    for (rule, suffix) in [
        ("smart.browser_cache.chromium.v1", "Chromium/Default"),
        ("smart.browser_cache.edge.v1", "Microsoft Edge/Default"),
        (
            "smart.browser_cache.brave.v1",
            "BraveSoftware/Brave-Browser/Default",
        ),
        ("smart.browser_cache.firefox.v1", "Firefox/Profiles/p1"),
    ] {
        let matching: Vec<_> = cache_items
            .iter()
            .filter(|i| i.rule_id == rule && i.path.contains(suffix))
            .collect();
        assert!(
            !matching.is_empty(),
            "missing browser cache item for {rule}"
        );
        for item in matching {
            assert!(
                item.default_selected,
                "non-running browser cache auto-selected: {}",
                item.path
            );
            assert!(item.selectable);
            assert_eq!(item.tier, "A");
            assert!(item.path.contains("Cache") || item.path.contains("cache"));
        }
    }

    // --- installers ---
    for suffix in ["app-setup.dmg", "tool.pkg", "bundle.mpkg"] {
        let hits = by_path(suffix);
        assert_eq!(hits.len(), 1, "{suffix} must be listed");
        assert_eq!(hits[0].rule_id, "smart.installers.v1");
        assert!(!hits[0].default_selected);
        assert!(!hits[0].batch_allowed);
        assert!(hits[0].selectable);
    }
    assert!(
        by_path("archive.zip").is_empty(),
        "ZIP must not be treated as installer garbage"
    );
    assert!(by_path("notes.txt").is_empty());

    // --- leftovers (R3 model reused) ---
    let gone = by_path("Caches/com.gone.old");
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].rule_id, "smart.leftovers.v1");
    assert!(!gone[0].default_selected);
    assert!(!gone[0].batch_allowed);
    assert!(gone[0].selectable);
    assert_eq!(gone[0].evidence, "exact_bundle_id");

    // --- global invariants ---
    for item in &scan.items {
        if item.default_selected {
            assert_eq!(item.tier, "A");
            assert!(item.selectable);
            assert!(!item.blocked);
            assert!(!item.protected);
            assert_eq!(item.action, "quarantine");
            assert!(item.recoverable);
        }
        if item.confidence == "heuristic" {
            assert!(!item.default_selected);
        }
    }
    let default_sum: u64 = scan
        .items
        .iter()
        .filter(|i| i.default_selected)
        .map(|i| i.allocated_bytes)
        .sum();
    assert_eq!(scan.default_bytes, default_sum);
    let cat_default: u64 = scan.categories.iter().map(|c| c.default_bytes).sum();
    assert_eq!(cat_default, scan.default_bytes);
    assert_eq!(
        scan.categories.iter().map(|c| c.item_count).sum::<u32>(),
        scan.items.len() as u32
    );
    assert!(scan
        .categories
        .iter()
        .any(|c| c.category == "browser_cache" && c.default_count > 0));
    assert!(scan.protected_count >= 1);
    // Trash info is display-only and never mixed into cleanup items.
    assert!(scan.trash.exists);
    assert!(scan.trash.allocated_bytes >= 9000);
    assert!(scan.items.iter().all(|i| !i.path.contains("/.Trash")));
}

#[test]
fn running_status_unknown_disables_default_selection() {
    let lab = build_all_fixtures();
    let scan = lab.scan(|input| {
        input.running_known = false;
    });
    for item in &scan.items {
        assert!(
            !item.default_selected,
            "unknown running state must never auto-select: {}",
            item.path
        );
        if item.category == "app_cache" && item.selectable {
            assert!(item.notes.iter().any(|n| n.contains("无法确认")));
        }
    }
}

#[test]
fn shared_tmp_is_never_scanned() {
    let lab = build_all_fixtures();
    let real_tmp = lab.root.join("fake-shared-tmp");
    write(&real_tmp.join("old.tmp"), b"x");
    // Override temp_dir to a literal path that equals "/tmp" semantics via home.
    let scan = lab.scan(|input| {
        input.temp_dir = input.home;
    });
    assert!(scan.warnings.iter().any(|w| w.contains("临时目录")));
    assert!(scan.items.iter().all(|i| i.category != "temp"));
    let _ = real_tmp;
}

#[test]
fn scope_toggles_exclude_categories() {
    let lab = build_all_fixtures();
    let scope = SmartScope {
        temp: false,
        app_cache: false,
        cache_generic: false,
        logs: false,
        crash_reports: false,
        browser_cache: false,
        installers: false,
        leftovers: true,
    };
    let input = SmartInput {
        home: &lab.home,
        temp_dir: &lab.temp,
        installed_apps: &lab.apps,
        running: &lab.running,
        running_known: true,
        policy: &lab.policy,
        now_ms: muxlayer_cleanup::util::now_ms(),
        temp_min_age_days: 7,
        temp_dir_min_age_days: 30,
        log_min_age_days: 7,
        crash_min_age_days: 7,
        scope: &scope,
    };
    let scan = scan_smart(&input);
    assert!(!scan.items.is_empty());
    assert!(scan.items.iter().all(|i| i.category == "leftovers"));
}

#[test]
fn trash_purge_is_explicit_identity_checked_and_skips_symlinks() {
    let lab = build_all_fixtures();
    let info = trash_info(&lab.home);
    assert!(info.exists && info.size_known && info.accessible);
    assert!(info.files >= 3);

    // Cancellation leaves everything untouched.
    let cancelled = purge_trash(&lab.home, &|| true);
    assert!(cancelled.cancelled);
    assert_eq!(cancelled.freed_bytes, 0);
    assert!(lab.home.join(".Trash/deleted.bin").exists());

    let result = purge_trash(&lab.home, &|| false);
    assert!(!result.cancelled);
    assert!(result.freed_bytes >= 6000);
    assert!(!lab.home.join(".Trash/deleted.bin").exists());
    assert!(!lab.home.join(".Trash/oldfolder").exists());
    assert_eq!(result.skipped, 1, "symlink skipped");
    assert!(result.entries.iter().any(|e| e.skipped_symlink));
    assert_eq!(result.status, "partially_completed");
    // Symlink target outside trash is untouched.
    assert_eq!(
        fs::read(lab.root.join("outside-secret.txt")).unwrap(),
        b"secret"
    );
    assert!(lab.home.join(".Trash/escape-link").exists());

    // Missing trash dir is reported as absent, not an error.
    let empty_home = lab.root.join("empty-home");
    fs::create_dir_all(&empty_home).unwrap();
    let missing = trash_info(&empty_home);
    assert!(!missing.exists);
    assert_eq!(missing.allocated_bytes, 0);
}

#[test]
fn cancellable_scan_aborts_between_collectors_when_cancelled() {
    let lab = build_all_fixtures();
    let scope = SmartScope::default();
    let base = SmartInput {
        home: &lab.home,
        temp_dir: &lab.temp,
        installed_apps: &lab.apps,
        running: &lab.running,
        running_known: true,
        policy: &lab.policy,
        now_ms: muxlayer_cleanup::util::now_ms(),
        temp_min_age_days: 7,
        temp_dir_min_age_days: 30,
        log_min_age_days: 7,
        crash_min_age_days: 7,
        scope: &scope,
    };
    let full = scan_smart(&base);
    assert!(!full.items.is_empty());
    let cancelled = scan_smart_cancellable(&base, &|| true);
    assert!(
        cancelled.items.is_empty(),
        "a pre-cancelled scan must not keep collecting items"
    );
    assert!(cancelled.warnings.iter().any(|w| w == "已取消"));
}


#[test]
fn enrichment_state_does_not_change_smart_app_qualification() {
    let lab = build_all_fixtures();
    let lightweight = lab.scan(|_| {});
    // Simulate a fully enriched snapshot: signature facts added, plus a
    // probed-unsigned app. Enrichment must only add facts; qualification for
    // app-cache / app-log rules must remain identical.
    let mut enriched = lab.apps.clone();
    for app in &mut enriched {
        app.signed = Some(true);
        app.team_id = Some("TEAMID".to_string());
        app.signer = Some("Developer".to_string());
        app.evidence_state = muxlayer_cleanup::app::ApplicationEvidenceState::OwnershipVerified;
    }
    if let Some(app) = enriched.first_mut() {
        app.signed = Some(false);
        app.evidence_state = muxlayer_cleanup::app::ApplicationEvidenceState::Unknown;
    }
    let scope = SmartScope::default();
    let enriched_input = SmartInput {
        home: &lab.home,
        temp_dir: &lab.temp,
        installed_apps: &enriched,
        running: &lab.running,
        running_known: true,
        policy: &lab.policy,
        now_ms: muxlayer_cleanup::util::now_ms(),
        temp_min_age_days: 7,
        temp_dir_min_age_days: 30,
        log_min_age_days: 7,
        crash_min_age_days: 7,
        scope: &scope,
    };
    let enriched_scan = scan_smart(&enriched_input);
    let pick = |scan: &muxlayer_cleanup::rules::SmartScan| {
        let mut v: Vec<(String, bool, bool, bool, Option<String>)> = scan
            .items
            .iter()
            .filter(|i| {
                i.rule_id == "smart.app_cache.v1" || i.rule_id == "smart.app_logs.v1"
            })
            .map(|i| {
                (
                    i.path.clone(),
                    i.selectable,
                    i.default_selected,
                    i.blocked,
                    i.blocked_reason.clone(),
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(pick(&lightweight), pick(&enriched_scan));
    assert!(!pick(&lightweight).is_empty());
}
