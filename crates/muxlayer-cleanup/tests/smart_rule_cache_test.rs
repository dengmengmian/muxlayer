//! A3.2 smart rule-level incremental: a single cache-directory change
//! re-executes only the dependent rule while every unrelated rule is reused.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use muxlayer_cleanup::inventory_source::FsInventorySource;
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rules::{
    scan_smart_with_source_reuse, smart_rules_for_path, SmartInput, SmartScope, SMART_RULE_IDS,
};
use tempfile::TempDir;

fn setup() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap().join("home");
    fs::create_dir_all(home.join("Library/Caches/Homebrew")).unwrap();
    fs::write(
        home.join("Library/Caches/Homebrew/old.tar.gz"),
        vec![1u8; 2048],
    )
    .unwrap();
    fs::create_dir_all(home.join("Library/Logs/DiagnosticReports")).unwrap();
    fs::create_dir_all(home.join("Library/Application Support/Google/Chrome/Default/Cache"))
        .unwrap();
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::create_dir_all(home.join("tmp")).unwrap();
    let temp = home.join("tmp");
    (tmp, home, temp)
}

fn reusable_except(affected: &HashSet<String>) -> HashSet<String> {
    SMART_RULE_IDS
        .iter()
        .filter(|id| !affected.contains(**id))
        .map(|id| (*id).to_string())
        .collect()
}

#[test]
fn path_dependency_mapping_is_rule_specific() {
    let (_tmp, home, temp) = setup();
    let installed: HashSet<String> = ["com.example.app".to_string()].into_iter().collect();

    let homebrew = home.join("Library/Caches/Homebrew/old.tar.gz");
    assert_eq!(
        smart_rules_for_path(&homebrew, &home, &temp, "file", &installed),
        vec!["smart.cache_generic.v1"]
    );
    let installed_cache = home.join("Library/Caches/com.example.app/cache.db");
    assert_eq!(
        smart_rules_for_path(&installed_cache, &home, &temp, "file", &installed),
        vec!["smart.app_cache.v1"]
    );
    let uninstalled_cache = home.join("Library/Caches/com.gone.app/cache.db");
    assert_eq!(
        smart_rules_for_path(&uninstalled_cache, &home, &temp, "file", &installed),
        vec!["smart.leftovers.v1"]
    );
    let chrome = home.join("Library/Application Support/Google/Chrome/Default/Cache/data_0");
    assert_eq!(
        smart_rules_for_path(&chrome, &home, &temp, "file", &installed),
        vec!["smart.browser_cache.chrome.v1"]
    );
    let crash = home.join("Library/Logs/DiagnosticReports/app.ips");
    assert_eq!(
        smart_rules_for_path(&crash, &home, &temp, "file", &installed),
        vec!["smart.crash_reports.v1"]
    );
    let tmp_file = temp.join("scratch.tmp");
    assert_eq!(
        smart_rules_for_path(&tmp_file, &home, &temp, "file", &installed),
        vec!["smart.user_temp.files.v1"]
    );
    // Nested temp changes alter the subdirectory's summary consumed by the
    // dir rule, so both temp rules must invalidate.
    let nested_tmp = temp.join("subdir/nested.tmp");
    assert_eq!(
        smart_rules_for_path(&nested_tmp, &home, &temp, "file", &installed),
        vec!["smart.user_temp.files.v1", "smart.user_temp.dirs.v1"]
    );
    for leftover in [
        home.join("Library/Saved Application State/com.example.savedState/data.bin"),
        home.join("Library/Preferences/com.example.plist"),
        home.join("Library/LaunchAgents/com.example.plist"),
        std::path::PathBuf::from("/Library/LaunchAgents/com.example.plist"),
        std::path::PathBuf::from("/Library/LaunchDaemons/com.example.plist"),
    ] {
        assert_eq!(
            smart_rules_for_path(&leftover, &home, &temp, "file", &installed),
            vec!["smart.leftovers.v1"],
            "{}",
            leftover.display()
        );
    }
    let dmg = home.join("Downloads/installer.dmg");
    assert_eq!(
        smart_rules_for_path(&dmg, &home, &temp, "file", &installed),
        vec!["smart.installers.v1"]
    );
    // Unrelated paths outside every rule root invalidate nothing.
    let document = home.join("Documents/note.txt");
    assert!(smart_rules_for_path(&document, &home, &temp, "file", &installed).is_empty());
}

#[test]
fn single_cache_change_reexecutes_only_the_related_rule() {
    let (_tmp, home, temp) = setup();
    let scope = SmartScope::default();
    let policy = ProtectionPolicy::new(&[], &[]);
    let now = 1_800_000_000_000i64;
    let make_input = |now: i64| SmartInput {
        home: &home,
        temp_dir: &temp,
        installed_apps: &[],
        running: &[],
        running_known: true,
        policy: &policy,
        now_ms: now,
        temp_min_age_days: 30,
        temp_dir_min_age_days: 30,
        log_min_age_days: 7,
        crash_min_age_days: 7,
        scope: &scope,
    };
    let source = FsInventorySource;

    // Cold scan: every rule executes.
    let (first, cache) =
        scan_smart_with_source_reuse(&make_input(now), &source, &|| false, &HashSet::new(), None);
    assert_eq!(first.rules_evaluated.len(), SMART_RULE_IDS.len());
    assert!(first.rules_reused.is_empty());
    assert_eq!(cache.entries.len(), SMART_RULE_IDS.len());

    // No-change rescan: all rules reuse their cached output with zero work.
    let all_reusable: HashSet<String> = SMART_RULE_IDS.iter().map(|s| s.to_string()).collect();
    let (second, cache2) = scan_smart_with_source_reuse(
        &make_input(now),
        &source,
        &|| false,
        &all_reusable,
        Some(&cache),
    );
    assert!(second.rules_evaluated.is_empty());
    assert_eq!(second.rules_reused.len(), SMART_RULE_IDS.len());
    assert_eq!(second.items.len(), first.items.len());

    // Modify one cached directory (Homebrew cache) and map it to rules.
    let changed = home.join("Library/Caches/Homebrew/old.tar.gz");
    fs::write(&changed, vec![2u8; 16384]).unwrap();
    let affected: HashSet<String> =
        smart_rules_for_path(&changed, &home, &temp, "file", &HashSet::new())
            .into_iter()
            .map(|s| s.to_string())
            .collect();
    assert_eq!(affected.len(), 1);
    let reusable = reusable_except(&affected);
    let (third, _cache3) = scan_smart_with_source_reuse(
        &make_input(now),
        &source,
        &|| false,
        &reusable,
        Some(&cache2),
    );
    assert_eq!(
        third.rules_evaluated,
        vec!["smart.cache_generic.v1".to_string()],
        "only the dependent rule re-executes"
    );
    assert_eq!(third.rules_reused.len(), SMART_RULE_IDS.len() - 1);
    assert!(!third
        .rules_reused
        .contains(&"smart.cache_generic.v1".to_string()));
    let generic = third
        .items
        .iter()
        .find(|i| i.rule_id == "smart.cache_generic.v1")
        .expect("generic cache item present");
    assert_eq!(
        generic.path,
        home.join("Library/Caches/Homebrew").to_string_lossy()
    );
    assert!(generic.logical_bytes >= 16384);
}
