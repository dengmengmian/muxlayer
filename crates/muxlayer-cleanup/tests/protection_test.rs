use std::path::{Path, PathBuf};

use muxlayer_cleanup::protection::{builtin_rules, glob_matches, ProtectionPolicy};
use muxlayer_cleanup::types::ProtectionRule;

fn rule(id: &str, kind: &str, value: &str) -> ProtectionRule {
    ProtectionRule {
        id: id.into(),
        kind: kind.into(),
        value: value.into(),
        note: None,
    }
}

fn builtin() -> ProtectionPolicy {
    assert!(!builtin_rules().is_empty());
    ProtectionPolicy::new(
        &[],
        &[PathBuf::from(
            "/Users/someone/Library/Application Support/com.mengmian.agentgate",
        )],
    )
}

#[test]
fn builtin_protects_secrets_sources_and_agent_data() {
    let p = builtin();
    for path in [
        "/tmp/work/proj/.env",
        "/tmp/work/proj/.env.local",
        "/tmp/work/proj/certs/server.PEM",
        "/tmp/work/proj/keys/private.key",
        "/tmp/work/.ssh/id_ed25519",
        "/tmp/work/.gnupg/pubring.kbx",
        "/tmp/work/repo/.git/config",
        "/tmp/work/proj/CLAUDE.md",
        "/tmp/work/proj/.claude/settings.json",
        "/tmp/work/proj/MindSpace/notes.md",
        "/tmp/work/proj/credentials.json",
        "/System/Library/foo",
        "/Library/LaunchDaemons/x.plist",
        "/usr/bin/tool",
        "/Users/someone/Library/Application Support/com.mengmian.agentgate/agentgate.db",
    ] {
        assert!(
            p.is_protected(Path::new(path)).is_some(),
            "expected protected: {path}"
        );
    }
}

#[test]
fn builtin_does_not_protect_ordinary_sources_or_incremental_artifacts() {
    let p = builtin();
    for path in [
        "/tmp/work/proj/src/main.rs",
        "/tmp/work/proj/Cargo.toml",
        "/tmp/work/proj/README.md",
        "/tmp/work/proj/target/debug/incremental/lab-abc/s-xyz/foo.o",
        "/tmp/work/proj/target/debug/.cargo-lock",
        "/tmp/work/proj/package.json",
    ] {
        assert!(
            p.is_protected(Path::new(path)).is_none(),
            "expected unprotected: {path}"
        );
    }
}

#[test]
fn user_path_protection_covers_descendants() {
    let p = ProtectionPolicy::new(&[rule("u1", "path", "/tmp/work/proj")], &[]);
    assert!(p.is_protected(Path::new("/tmp/work/proj")).is_some());
    assert!(p
        .is_protected(Path::new("/tmp/work/proj/target/debug/incremental/a/s-b"))
        .is_some());
    assert!(p.is_protected(Path::new("/tmp/work/proj-other")).is_none());
    assert!(p
        .is_protected(Path::new("/tmp/work/proj/src/main.rs"))
        .is_some());
}

#[test]
fn user_path_prefix_is_component_aware_and_case_insensitive() {
    let p = ProtectionPolicy::new(&[rule("u1", "path", "/tmp/Work/Proj")], &[]);
    assert!(p
        .is_protected(Path::new("/tmp/work/proj/target/debug"))
        .is_some());
    assert!(p.is_protected(Path::new("/tmp/work/project")).is_none());
    assert!(p
        .is_protected(Path::new("/tmp/work/proj2/target"))
        .is_none());
}

#[test]
fn user_pattern_protection_matches_anywhere_and_case_insensitively() {
    let p = ProtectionPolicy::new(
        &[
            rule("u1", "pattern", "*.secret"),
            rule("u2", "pattern", "**/generated/**"),
            rule("u3", "pattern", ".envrc"),
        ],
        &[],
    );
    assert!(p.is_protected(Path::new("/tmp/a/b/data.SECRET")).is_some());
    assert!(p
        .is_protected(Path::new("/tmp/a/generated/x/y.bin"))
        .is_some());
    assert!(p.is_protected(Path::new("/tmp/a/.envrc")).is_some());
    assert!(p.is_protected(Path::new("/tmp/a/b/data.txt")).is_none());
}

#[test]
fn exclude_rules_hide_subtrees_without_protecting_project_root() {
    let p = ProtectionPolicy::new(
        &[
            rule("e1", "exclude", "/tmp/work/proj/target"),
            rule("p1", "path", "/tmp/work/proj/keep"),
        ],
        &[],
    );
    assert!(p.is_excluded(Path::new("/tmp/work/proj/target")));
    assert!(p.is_excluded(Path::new("/tmp/work/proj/target/debug")));
    assert!(!p.is_excluded(Path::new("/tmp/work/proj")));
    assert!(!p.is_excluded(Path::new("/tmp/work/proj/targeted")));
    assert!(p.is_protected(Path::new("/tmp/work/proj/keep/x")).is_some());
    assert!(p
        .is_protected(Path::new("/tmp/work/proj/src/main.rs"))
        .is_none());
}

#[test]
fn candidate_block_reason_checks_profile_dir_and_unit() {
    let p = ProtectionPolicy::new(&[rule("p1", "path", "/tmp/work/proj/target")], &[]);
    assert!(p
        .candidate_block_reason(
            Path::new("/tmp/work/proj/target/debug"),
            Path::new("/tmp/work/proj/target/debug/incremental/a/s-x"),
        )
        .is_some());
    assert!(p
        .candidate_block_reason(
            Path::new("/tmp/other/target/debug"),
            Path::new("/tmp/other/target/debug/incremental/a/s-x"),
        )
        .is_none());
    let excluded = ProtectionPolicy::new(&[rule("e1", "exclude", "/tmp/other/target")], &[]);
    assert!(excluded
        .candidate_block_reason(
            Path::new("/tmp/other/target/debug"),
            Path::new("/tmp/other/target/debug/incremental/a/s-x"),
        )
        .is_some());
}

#[test]
fn glob_matching_rules() {
    assert!(glob_matches("**/.env", Path::new("/a/b/.env")));
    assert!(glob_matches(".env", Path::new("/a/b/.env")));
    assert!(glob_matches("*.pem", Path::new("/a/b/cert.PEM")));
    assert!(glob_matches("build/**", Path::new("/x/build/out/y")));
    assert!(glob_matches(
        "**/generated/**",
        Path::new("/x/generated/a/b")
    ));
    assert!(glob_matches("src/*.rs", Path::new("/p/src/main.rs")));
    assert!(!glob_matches("src/*.rs", Path::new("/p/src/sub/main.rs")));
    assert!(!glob_matches("**/.env", Path::new("/a/b/.envfile")));
    assert!(!glob_matches("", Path::new("/a")));
    // Anchored absolute patterns cover descendants.
    assert!(glob_matches(
        "/p/target",
        Path::new("/p/target/debug/incremental")
    ));
    assert!(!glob_matches("/p/target", Path::new("/p/target2/debug")));
}

#[test]
fn invalid_user_rules_are_ignored_safely() {
    let p = ProtectionPolicy::new(
        &[
            rule("bad1", "path", "relative/path"),
            rule("bad2", "pattern", ""),
            rule("weird", "unknown-kind", "x"),
        ],
        &[],
    );
    assert!(p.is_protected(Path::new("/tmp/x")).is_none());
    assert!(!p.is_excluded(Path::new("/tmp/x")));
}

#[test]
fn non_anchored_pattern_with_multiple_segments_protects_descendants() {
    let rules = vec![
        ProtectionRule {
            id: "p1".into(),
            kind: "pattern".into(),
            value: "**/target".into(),
            note: None,
        },
        ProtectionRule {
            id: "p2".into(),
            kind: "pattern".into(),
            value: "**/proj/secret-dir".into(),
            note: None,
        },
    ];
    let policy = ProtectionPolicy::new(&rules, &[]);
    let unit = Path::new("/work/proj/target/debug/incremental/c-123/s-abc");
    assert_eq!(policy.is_protected(unit), Some("用户保护规则".to_string()));
    assert_eq!(
        policy.is_protected(Path::new("/data/x/proj/secret-dir/target/debug")),
        Some("用户保护规则".to_string())
    );
    assert!(policy
        .candidate_block_reason(
            Path::new("/work/proj/target/debug"),
            Path::new("/work/proj/target/debug/incremental/c-123/s-abc")
        )
        .is_some());
    assert!(policy
        .is_protected(Path::new("/work/other/debug/incremental/c/s"))
        .is_none());
}
