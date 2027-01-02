//! F1-03: every external cleanup command goes through the bounded runner and
//! records structured, privacy-safe metadata (no raw paths/args/env values).

#![cfg(unix)]

use std::ffi::{OsStr, OsString};
use std::time::Duration;

use muxlayer_cleanup::access::{ConsumerGuard, ScanConsumer};
use muxlayer_cleanup::proc::{
    anonymous_id, process_records_snapshot, process_summary, reset_process_records,
    run_command_cancellable, run_command, with_process_context, ProcessContext,
};

#[test]
fn external_commands_record_context_timing_and_status_without_arguments() {
    reset_process_records();
    let ctx = ProcessContext {
        scan_id: Some("scan-test".into()),
        job_id: Some("job-test".into()),
        phase: "developer_analysis".into(),
        reason: "unit_probe".into(),
        project_id: Some(anonymous_id("proj", "/private/tmp/secret-project")),
        repository_id: Some(anonymous_id("repo", "/private/tmp/secret-repo")),
        rule_id: Some("smart.test.v1".into()),
        cache_status: Some("miss".into()),
    };
    with_process_context(ctx.clone(), || {
        let _consumer = ConsumerGuard::enter(ScanConsumer::Application);
        let ok = run_command(
            OsStr::new("/bin/echo"),
            &[OsString::from("sensitive-argument-value")],
            None,
            &[(OsString::from("SECRET"), OsString::from("token-value"))],
            Duration::from_secs(2),
            1024,
        );
        assert!(ok.ok(), "{ok:?}");

        let timed_out = run_command(
            OsStr::new("/bin/sleep"),
            &[OsString::from("5")],
            None,
            &[],
            Duration::from_millis(20),
            1024,
        );
        assert!(timed_out.timed_out, "{timed_out:?}");

        let failed = run_command_cancellable(
            OsStr::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("exit 7")],
            None,
            &[],
            Duration::from_secs(2),
            1024,
            None,
        );
        assert_eq!(failed.status, Some(7));

        let missing = run_command(
            OsStr::new("/nonexistent/muxlayer-missing-tool"),
            &[],
            None,
            &[],
            Duration::from_secs(1),
            1024,
        );
        assert!(missing.spawn_error.is_some());
    });

    let records = process_records_snapshot();
    assert_eq!(records.len(), 4, "{records:?}");
    assert_eq!(records[0].program, "echo");
    assert_eq!(records[0].consumer, "application");
    assert_eq!(records[0].scan_id.as_deref(), Some("scan-test"));
    assert_eq!(records[0].job_id.as_deref(), Some("job-test"));
    assert_eq!(records[0].phase, "developer_analysis");
    assert_eq!(records[0].reason, "unit_probe");
    assert_eq!(records[0].project_id, ctx.project_id);
    assert_eq!(records[0].repository_id, ctx.repository_id);
    assert_eq!(records[0].rule_id.as_deref(), Some("smart.test.v1"));
    assert_eq!(records[0].cache_status.as_deref(), Some("miss"));
    assert_eq!(records[0].exit_status, Some(0));
    assert!(!records[0].cancelled && !records[0].timed_out && !records[0].spawn_error);

    assert_eq!(records[1].program, "sleep");
    assert!(records[1].timed_out);
    assert_eq!(records[2].program, "sh");
    assert_eq!(records[2].exit_status, Some(7));
    assert_eq!(records[3].program, "muxlayer-missing-tool");
    assert!(records[3].spawn_error);

    let summary = process_summary();
    assert_eq!(summary.total, 4);
    assert_eq!(summary.timed_out, 1);
    assert_eq!(summary.spawn_errors, 1);
    assert_eq!(summary.programs.get("echo").map(|p| p.count), Some(1));
    assert!(summary.programs.get("sleep").unwrap().max_elapsed_ms >= 15);

    // Serialized evidence must not leak arguments, env values or raw paths.
    let json = serde_json::to_string(&records).unwrap();
    assert!(!json.contains("sensitive-argument-value"));
    assert!(!json.contains("token-value"));
    assert!(!json.contains("secret-project"));
    assert!(!json.contains("secret-repo"));
    assert!(!json.contains("nonexistent"));
}
