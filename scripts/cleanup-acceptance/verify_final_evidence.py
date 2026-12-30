#!/usr/bin/env python3
"""Verify retained Cleanup Center R7 final evidence, gates and Git identity.

Read-only. Run from anywhere: python3 scripts/cleanup-acceptance/verify_final_evidence.py
Use --premerge while the final audit/merge/cleanup are still pending.
"""
import hashlib
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts" / "cleanup-acceptance"
DOCS = ROOT / "docs" / "cleanup-center" / "r7"
CLEANUP_CANDIDATE = "20e5afb0966b2dc6c039575b805c175eec7496db"
CLEANUP_TREE = "f39cefd47fab5e0f591d4a2f6bfe121be618be21"
# Evidence envelopes record the actual checkout at run time. The Release evidence ran at
# 0a668a37 and R23 Release at d99685ee; these differ from 20e5afb0 only in formatting of
# non-Cleanup agent files (0a668/d996 also have earlier script revisions). Cleanup product
# subtree is proven identical below and the Release binary SHA is byte-identical.
EVIDENCE_COMMITS = {
    ("20e5afb0966b2dc6c039575b805c175eec7496db", "f39cefd47fab5e0f591d4a2f6bfe121be618be21"),
    ("0a668a37875c025439ffb600c7271e7565ec32c1", "d9f69f79a4063b4c14ed43c67e2b47eaaf892fa4"),
    ("d99685ee99a234adefcf1e0c9cd25988c9bed915", "c973bcbfb3a849eb93a395c558d98f520ab2b357"),
}
UNIFIED_CANDIDATE = "bfc417f068eb127b2bf45629a908b3bd9fc4e956"
UNIFIED_TREE = "700d1274537e1c1b87219bcb75b1545499d8a34c"
DEBUG_SHA = "082c83ff7e943c3d0c1dc2e214bdcc88b07742a32a11cbac675e498ddf6de252"
RELEASE_SHA = "22b4b6a456bebc6b1c1e22c1375faab2ca24bd678840f837d0c6c68e914bfbdf"
UNIFIED_DEBUG_SHA = "2489a12bbdcf7156ddb73146db68fed3d7bbfc2126fb698335066d493af6af0b"
UNIFIED_RELEASE_SHA = "184d7032a2692c9f3f2d87cdd0365ffad455f52e1185923a59c0158ddf716e94"
CLEANUP_PATHS = [
    "crates/muxlayer-cleanup",
    "src-tauri/src/cleanup",
    "src/pages/cleanup",
    "src/components/cleanup",
    "src/lib/cleanupFormat.ts",
    "src/lib/cleanupR3Api.ts",
    "src/lib/i18n/messages/cleanup.ts",
    "src/store/cleanupDisk.ts",
    "src/store/cleanupR3.ts",
]
# The original 137 gate identities must be preserved (no shrinking).
GATE_IDS = [
    "BASELINE_AUDIT_PASS", "HISTORICAL_GAP_REVIEW_PASS", "ORIGINAL_ROADMAP_COVERAGE_PASS",
    "SHARED_SCAN_ARCHITECTURE_PASS", "CLEANUP_CORE_REUSE_PASS", "IPC_CONTRACT_PASS",
    "GENERATED_BINDINGS_PASS", "APPLICATION_RSS_ROOT_CAUSE_CONFIRMED", "APPLICATION_MEMORY_REMEDIATION_PASS",
    "APPLICATION_ICON_MEMORY_PASS", "APPLICATION_REFRESH_PERFORMANCE_PASS", "APPLICATION_PAGE_RESOURCE_RELEASE_PASS",
    "WEBKIT_RESOURCE_ATTRIBUTION_PASS", "DISK_REFRESH_LOCK_REMEDIATION_PASS", "SNAPSHOT_CLONE_REMEDIATION_PASS",
    "DUPLICATE_READ_EFFICIENCY_PASS", "BOUNDED_CONCURRENCY_PASS", "LARGE_SCALE_SCAN_PASS",
    "REAL_FULL_DISK_PERFORMANCE_PASS", "SHORT_CYCLE_STABILITY_PASS", "PROCESS_RESOURCE_RELEASE_PASS",
    "PERFORMANCE_ACCEPTANCE_PASS", "DEFAULT_ENTIRE_MAC_SCOPE_PASS", "VOLUME_DISCOVERY_PASS",
    "APFS_VOLUME_DEDUPLICATION_PASS", "HOME_SCOPE_PASS", "CUSTOM_DIRECTORY_SCOPE_PASS",
    "SELECTED_VOLUME_SCOPE_PASS", "EXCLUSION_SCOPE_PASS", "PERMISSION_DIAGNOSTICS_PASS",
    "PARTIAL_SCAN_REPORTING_PASS", "CLOUD_PLACEHOLDER_PROTECTION_PASS", "FULL_DISK_ANALYSIS_PASS",
    "FULL_DISK_LARGE_FILE_SCAN_PASS", "FULL_DISK_DUPLICATE_SCAN_PASS", "SCAN_RESULT_REUSE_PASS",
    "INCREMENTAL_REFRESH_PASS", "CACHE_INVALIDATION_PASS", "CROSS_MODULE_CONSISTENCY_PASS",
    "SCAN_AND_DELETE_AUTHORITY_SEPARATION_PASS", "FILESYSTEM_BOUNDARY_PASS", "SYMLINK_PROTECTION_PASS",
    "HARDLINK_ACCOUNTING_PASS", "ACTIVE_BUILD_PROTECTION_PASS", "ACTIVE_APPLICATION_PROTECTION_PASS",
    "SHARED_DATA_PROTECTION_PASS", "LAST_VALID_COPY_PROTECTION_PASS", "STALE_PLAN_REVALIDATION_PASS",
    "DATABASE_ERROR_PROPAGATION_PASS", "JOURNAL_CONSISTENCY_PASS", "FAULT_INJECTION_PASS",
    "CRASH_RECOVERY_PASS", "QUARANTINE_PASS", "RESTORE_CONFLICT_PASS", "SPECIAL_PATH_PROTECTION_PASS",
    "REAL_USER_DATA_PROTECTION_PASS", "SCAN_SCOPE_UX_PASS", "DEFAULT_FIRST_RUN_EXPERIENCE_PASS",
    "DISK_ANALYSIS_UX_PASS", "LARGE_FILES_UX_PASS", "DUPLICATES_UX_PASS", "APPLICATION_MANAGEMENT_UX_PASS",
    "RISK_COMMUNICATION_PASS", "PERMISSION_GUIDANCE_PASS", "EMPTY_LOADING_ERROR_STATES_PASS",
    "INTERNATIONALIZATION_PASS", "DARK_LIGHT_THEME_PASS", "WINDOW_RESIZE_PASS", "KEYBOARD_BASELINE_PASS",
    "REAL_VISUAL_ACCEPTANCE_PASS", "TEST_PROFILE_ISOLATION_PASS", "WEBKIT_PRODUCTION_DATA_ISOLATION_PASS",
    "NO_TEST_PATH_CONTAMINATION_PASS", "NO_SFLTOOL_INVOCATION_PASS", "TAUTOLOGICAL_ASSERTIONS_REMOVED_PASS",
    "NEGATIVE_CONTROLS_EFFECTIVE_PASS", "RELEASE_FOCUS_RECOVERY_PASS", "HISTORICAL_ACCEPTANCE_MAPPING_PASS",
    "R2_3_COMPLETE_DESKTOP_REGRESSION_PASS", "R3_R6_COMPLETE_REGRESSION_PASS", "R7_COMPLETE_ACCEPTANCE_PASS",
    "DEBUG_DESKTOP_ACCEPTANCE_PASS", "RELEASE_DESKTOP_ACCEPTANCE_PASS", "REAL_MAC_READONLY_ACCEPTANCE_PASS",
    "ISOLATED_DESTRUCTIVE_ACCEPTANCE_PASS", "EVIDENCE_INTEGRITY_PASS", "ROOT_WORKSPACE_PASS",
    "TAURI_ENGINEERING_PASS", "FRONTEND_ENGINEERING_PASS", "CLEANUP_CORE_ENGINEERING_PASS",
    "CLEAN_SOURCE_BUILD_PASS", "NON_CLEANUP_REGRESSION_PASS", "INDEPENDENT_MEMORY_REVIEW_PASS",
    "INDEPENDENT_FILESYSTEM_REVIEW_PASS", "INDEPENDENT_SAFETY_REVIEW_PASS", "INDEPENDENT_UX_REVIEW_PASS",
    "INDEPENDENT_PERFORMANCE_REVIEW_PASS", "INDEPENDENT_ACCEPTANCE_REVIEW_PASS",
    "FINAL_CANDIDATE_IDENTITY_PASS", "LOCAL_MAIN_INTEGRATION_PASS", "POST_INTEGRATION_VERIFICATION_PASS",
    "WORKTREE_AND_ARTIFACT_CLEANUP_PASS", "R7_RESUME_AUDIT_PASS", "R7_PREVIOUS_GATES_RECONCILED_PASS",
    "R7_FINAL_CANDIDATE_FROZEN_PASS", "APPLICATION_MEMORY_FINAL_DEBUG_PASS", "APPLICATION_MEMORY_FINAL_RELEASE_PASS",
    "APPLICATION_PAGE_REPEAT_RELEASE_PASS", "WEBKIT_MEMORY_ATTRIBUTION_PASS", "NODE_LIMIT_SEMANTICS_PASS",
    "NODE_LIMIT_OVERFLOW_BEHAVIOR_PASS", "LARGE_DIRECTORY_REFRESH_MEMORY_PASS", "REFRESH_CANCELLATION_PASS",
    "SNAPSHOT_THRESHOLD_COMPLETENESS_PASS", "INCREMENTAL_TOTALS_CONSISTENCY_PASS", "DATABASE_FAILURE_INJECTION_PASS",
    "JOURNAL_RECOVERY_MATRIX_PASS", "NON_UTF8_PATH_IDENTITY_PASS", "LAST_VALID_COPY_NEGATIVE_CONTROL_PASS",
    "R2_3_ALL_36_SCENARIOS_RECONCILED_PASS", "R3_TO_R6_FULL_ACCEPTANCE_PASS", "R7_NEW_SCENARIOS_PASS",
    "TEST_NEGATIVE_CONTROLS_EFFECTIVE_PASS", "R6_02_RELEASE_FOCUS_RECOVERY_PASS", "REAL_SCAN_STAGE_ASSERTION_PASS",
    "FINAL_DEBUG_FULL_ACCEPTANCE_PASS", "FINAL_RELEASE_FULL_ACCEPTANCE_PASS", "FINAL_REAL_MAC_READONLY_PASS",
    "FINAL_ISOLATED_DESTRUCTIVE_PASS", "FINAL_VISUAL_ACCEPTANCE_PASS", "FINAL_I18N_ACCEPTANCE_PASS",
    "FINAL_PERFORMANCE_PASS", "FINAL_NON_CLEANUP_REGRESSION_PASS", "FINAL_INDEPENDENT_REVIEW_PASS",
    "FINAL_EVIDENCE_INTEGRITY_PASS", "LATEST_MAIN_INCLUDED_PASS", "R7_ARTIFACT_CLEANUP_PASS",
]
PENDING_PRE_MERGE = {
    "LOCAL_MAIN_INTEGRATION_PASS", "POST_INTEGRATION_VERIFICATION_PASS",
    "WORKTREE_AND_ARTIFACT_CLEANUP_PASS", "FINAL_INDEPENDENT_REVIEW_PASS", "R7_ARTIFACT_CLEANUP_PASS",
}


def git(*args, check=True):
    return subprocess.run(["git", "-C", str(ROOT), *args], check=check, capture_output=True, text=True).stdout.strip()


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    premerge = "--premerge" in sys.argv
    problems = []

    def bad(msg):
        problems.append(msg)

    manifest = json.loads((DOCS / "evidence/final-evidence-manifest.json").read_text())
    metrics = json.loads((DOCS / "evidence/final-metrics.json").read_text())
    summary = json.loads((DOCS / "evidence/final-candidate-summary.json").read_text())
    gates_doc = json.loads((DOCS / "final-gates.json").read_text())

    # 1. Manifest / evidence envelope integrity.
    scenarios = manifest.get("scenarios", [])
    if manifest.get("scenario_count") != 84 or len(scenarios) != 84:
        bad(f"scenario count {len(scenarios)} != 84")
    if manifest.get("problems"):
        bad(f"manifest problems: {manifest['problems']}")
    if manifest.get("debug_binary_sha256") != DEBUG_SHA or manifest.get("release_binary_sha256") != RELEASE_SHA:
        bad("manifest binary SHAs do not match cleanup acceptance candidate")
    if manifest.get("cleanup_acceptance_candidate_commit") != CLEANUP_CANDIDATE:
        bad("manifest cleanup candidate commit mismatch")
    if manifest.get("cleanup_acceptance_candidate_tree") != CLEANUP_TREE:
        bad("manifest cleanup candidate tree mismatch")

    names = set()
    e2e_ids = set()
    total_checks = 0
    for sc in scenarios:
        n = sc.get("scenario")
        names.add((sc.get("mode"), n))
        checks = sc.get("checks") or []
        total_checks += len(checks)
        if not sc.get("pass"):
            bad(f"{n}: scenario pass != true")
        if sc.get("dirty") is not False:
            bad(f"{n}: dirty != false")
        if not checks or any(c.get("pass") is not True or not c.get("name") for c in checks):
            bad(f"{n}: failed/empty checks")
        if sc.get("executed_checks") != len(checks):
            bad(f"{n}: executed_checks != len(checks)")
        if sc.get("binary_sha256") != sc.get("expected_binary_sha256"):
            bad(f"{n}: binary SHA != expected")
        expected = DEBUG_SHA if sc.get("mode") == "debug" else RELEASE_SHA if sc.get("mode") == "release" else None
        if expected is None or sc.get("binary_sha256") != expected:
            bad(f"{n}: mode/binary SHA mismatch")
        if (sc.get("commit"), sc.get("tree")) not in EVIDENCE_COMMITS:
            bad(f"{n}: commit/tree not an accepted evidence checkout")
        sp = SCRIPTS / sc["script"]
        if not sp.exists() or sha(sp) != sc.get("script_sha256"):
            bad(f"{n}: script_sha256 mismatch for {sc['script']}")
        for hn, hh in (sc.get("helper_sha256") or {}).items():
            hp = SCRIPTS / hn
            if not hp.exists() or sha(hp) != hh:
                bad(f"{n}: helper_sha256 mismatch for {hn}")
        for c in checks:
            nm = c.get("name", "")
            if "E2E-" in nm:
                import re
                for m in re.findall(r"E2E-\d\d", nm):
                    e2e_ids.add(m)
    if len(names) != 84:
        bad(f"duplicate/missing (mode, scenario) pairs: {len(names)}")
    if total_checks < 450:
        bad(f"total checks unexpectedly low: {total_checks}")
    missing_e2e = [f"E2E-{i:02d}" for i in range(1, 37) if f"E2E-{i:02d}" not in e2e_ids]
    if missing_e2e:
        bad(f"missing R2.3 E2E IDs: {missing_e2e}")
    if not isinstance(metrics, dict) or len(metrics) != 84:
        bad("final-metrics entry count != 84")

    # 2. Candidate identity / summary consistency.
    if summary.get("cleanup_acceptance_candidate", {}).get("commit") != CLEANUP_CANDIDATE:
        bad("summary cleanup candidate mismatch")
    if summary.get("unified_candidate", {}).get("commit") != UNIFIED_CANDIDATE:
        bad("summary unified candidate mismatch")
    if gates_doc.get("cleanup_acceptance_candidate_commit") != CLEANUP_CANDIDATE:
        bad("gates cleanup candidate mismatch")
    if gates_doc.get("final_candidate_commit") != UNIFIED_CANDIDATE:
        bad("gates unified candidate mismatch")
    if gates_doc.get("final_candidate_tree") != UNIFIED_TREE:
        bad("gates unified tree mismatch")
    if gates_doc.get("debug_binary_sha256") != UNIFIED_DEBUG_SHA or gates_doc.get("release_binary_sha256") != UNIFIED_RELEASE_SHA:
        bad("gates unified binary SHA mismatch")
    if gates_doc.get("cleanup_acceptance_debug_sha256") != DEBUG_SHA or gates_doc.get("cleanup_acceptance_release_sha256") != RELEASE_SHA:
        bad("gates cleanup binary SHA mismatch")

    # 3. Gate ledger identity/status.
    gates = gates_doc.get("gates", [])
    if len(gates) != 137:
        bad(f"gate count {len(gates)} != 137")
    ids = [g.get("ID") for g in gates]
    if ids != GATE_IDS:
        bad("gate ID list changed from original 137 identities")
    counts = {}
    for g in gates:
        st = g.get("Status")
        counts[st] = counts.get(st, 0) + 1
        if st not in gates_doc.get("machine_conclusions", {}).get("allowed_statuses", []):
            bad(f"{g.get('ID')}: invalid status {st}")
        if st != "PASS":
            allowed = premerge and g.get("ID") in PENDING_PRE_MERGE and st == "PARTIAL"
            if not allowed:
                bad(f"{g.get('ID')}: status {st}")

    mc = gates_doc.get("machine_conclusions", {})
    required_pass = [
        "R7_RESUME", "HISTORICAL_102_GATES_RECONCILED", "HISTORICAL_36_DESKTOP_SCENARIOS",
        "HISTORICAL_454_CHECKS_RECONCILED", "APPLICATION_MEMORY_ROOT_CAUSE", "APPLICATION_MEMORY_FINAL_DEBUG",
        "APPLICATION_MEMORY_FINAL_RELEASE", "APPLICATION_RESOURCE_RELEASE", "FULL_DISK_SCAN",
        "DEFAULT_ENTIRE_MAC_SCOPE", "NODE_LIMIT_BEHAVIOR", "SCAN_COMPLETENESS", "SCAN_SNAPSHOT_REUSE",
        "INCREMENTAL_REFRESH", "LARGE_DIRECTORY_REFRESH_MEMORY", "REFRESH_CANCELLATION",
        "REAL_MAC_FULL_DISK_ACCEPTANCE", "DATABASE_CONSISTENCY", "FAULT_INJECTION", "NON_UTF8_PATH_SAFETY",
        "LAST_VALID_COPY_PROTECTION", "FILESYSTEM_SAFETY", "QUARANTINE_AND_RESTORE", "REAL_USER_DATA_PROTECTION",
        "R1_REGRESSION", "R2_3_COMPLETE_DESKTOP_REGRESSION", "R3_APPLICATION_UNINSTALL", "R4_SMART_CLEANUP",
        "R5_DISK_ANALYSIS", "R5_LARGE_FILES", "R5_DUPLICATE_FILES", "R5_PERFORMANCE",
        "R6_READONLY_STARTUP_DIAGNOSTICS", "ACCEPTANCE_SCRIPT_INTEGRITY", "NEGATIVE_CONTROLS",
        "DEBUG_DESKTOP_ACCEPTANCE", "RELEASE_DESKTOP_ACCEPTANCE", "FULL_PRODUCT_ACCEPTANCE",
        "VISUAL_ACCEPTANCE", "INTERNATIONALIZATION", "CROSS_MODULE_REGRESSION", "ENGINEERING_CHECKS",
        "FINAL_CANDIDATE_IDENTITY", "LOCAL_MAIN_INTEGRATION_READINESS",
        "APPLICATION_MEMORY_REMEDIATION", "LARGE_SCALE_PERFORMANCE", "CROSS_MODULE_REGRESSION",
    ]
    for k in required_pass:
        if mc.get(k) != "PASS":
            bad(f"machine_conclusions.{k}={mc.get(k)} != PASS")
    for k in ("OPEN_CRITICAL", "OPEN_HIGH", "OPEN_REQUIRED_MEDIUM"):
        if mc.get(k) != 0:
            bad(f"machine_conclusions.{k}={mc.get(k)} != 0")
    if mc.get("LONG_RUNNING_STABILITY") != "DEFERRED_BY_USER":
        bad("LONG_RUNNING_STABILITY != DEFERRED_BY_USER")
    if mc.get("WINDOWS_QUALIFICATION") != "OUT_OF_SCOPE" or mc.get("LINUX_QUALIFICATION") != "OUT_OF_SCOPE":
        bad("Windows/Linux scope flags changed")
    for k in ("PUSHED", "TAGGED", "RELEASED", "INSTALLED", "REAL_USER_FILES_DELETED", "REAL_USER_FILES_MOVED",
              "REAL_USER_APPLICATIONS_UNINSTALLED", "REAL_SYSTEM_SETTINGS_MODIFIED", "PRODUCTION_DATABASE_MODIFIED",
              "PRODUCTION_WEBKIT_STORAGE_MODIFIED", "REAL_TOOLCHAIN_MODIFIED", "UNAUTHORIZED_CLOUD_FILES_DOWNLOADED",
              "SFLTOOL_INVOKED"):
        if mc.get(k) != "NO":
            bad(f"machine_conclusions.{k}={mc.get(k)} != NO")
    if mc.get("OVERALL_RELEASE_READINESS") != "NOT_READY":
        bad("OVERALL_RELEASE_READINESS should remain NOT_READY (not signed/notarized)")
    if premerge:
        if mc.get("LOCAL_MAIN_INTEGRATION") not in ("NOT_MERGED_PENDING", "PASS"):
            bad("premerge LOCAL_MAIN_INTEGRATION unexpected")
    else:
        for k, v in {
            "INDEPENDENT_REVIEW": "PASS", "LOCAL_MAIN_INTEGRATION": "PASS",
            "POST_INTEGRATION_VERIFICATION": "PASS", "WORKTREE_CLEANUP": "PASS",
            "ARTIFACT_CLEANUP": "PASS", "CLEANUP_MACOS_DAILY_USE_READINESS": "READY",
            "CLEANUP_CENTER_R7_CLOSURE": "CLOSED", "CLEANUP_CENTER_OVERALL_CLOSURE": "CLOSED",
        }.items():
            if mc.get(k) != v:
                bad(f"final machine_conclusions.{k}={mc.get(k)} != {v}")
        if any(st != "PASS" for st in counts):
            bad(f"final gates not all PASS: {counts}")

    # 4. Git identity / product tree preservation.
    for commit, tree in ((CLEANUP_CANDIDATE, CLEANUP_TREE), (UNIFIED_CANDIDATE, UNIFIED_TREE)):
        try:
            got_tree = git("rev-parse", f"{commit}^{{tree}}")
            if got_tree != tree:
                bad(f"{commit} tree {got_tree} != {tree}")
        except subprocess.CalledProcessError:
            bad(f"commit {commit} missing")
    for path in CLEANUP_PATHS:
        try:
            refs = {}
            for commit in (CLEANUP_CANDIDATE, *(c for c, _ in EVIDENCE_COMMITS), UNIFIED_CANDIDATE):
                refs[commit] = git("rev-parse", f"{commit}:{path}")
            if len(set(refs.values())) != 1:
                bad(f"cleanup path {path} differs across evidence/candidate commits: {refs}")
        except subprocess.CalledProcessError:
            bad(f"cleanup path {path} missing in candidate")
    try:
        git("merge-base", "--is-ancestor", CLEANUP_CANDIDATE, UNIFIED_CANDIDATE)
    except subprocess.CalledProcessError:
        bad("cleanup candidate is not ancestor of unified candidate")
    try:
        git("merge-base", "--is-ancestor", "458e5353a5aa2086336ce61bb8487875dfffdd50", UNIFIED_CANDIDATE)
    except subprocess.CalledProcessError:
        bad("latest main R1 commit not contained in unified candidate")
    if not premerge:
        try:
            git("merge-base", "--is-ancestor", UNIFIED_CANDIDATE, "main")
        except subprocess.CalledProcessError:
            bad("unified candidate not contained in main")
        for path in CLEANUP_PATHS:
            try:
                m = git("rev-parse", f"main:{path}")
                u = git("rev-parse", f"{UNIFIED_CANDIDATE}:{path}")
                if m != u:
                    bad(f"cleanup path {path} differs on main")
            except subprocess.CalledProcessError:
                bad(f"cleanup path {path} missing on main")

    print(f"scenario_count={len(scenarios)} total_checks={total_checks} e2e_ids={len(e2e_ids)}")
    print(f"gate_counts={counts}")
    if problems:
        print(f"VERIFY_FAILED ({len(problems)} problems)")
        for p in problems:
            print(" -", p)
        return 1
    print("VERIFY_OK" + (" (premerge)" if premerge else " (closed)"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
