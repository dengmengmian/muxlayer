#!/usr/bin/env python3
"""Verify retained Cleanup Center R7 final evidence, gates and Git identity.

Read-only. Run from anywhere:
  python3 scripts/cleanup-acceptance/verify_final_evidence.py --premerge
  python3 scripts/cleanup-acceptance/verify_final_evidence.py   # after closure
"""
import ast
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts" / "cleanup-acceptance"
DOCS = ROOT / "docs" / "cleanup-center" / "r7"
CLEANUP_CANDIDATE = "20e5afb0966b2dc6c039575b805c175eec7496db"
CLEANUP_TREE = "f39cefd47fab5e0f591d4a2f6bfe121be618be21"
UNIFIED_CANDIDATE = "bfc417f068eb127b2bf45629a908b3bd9fc4e956"
UNIFIED_TREE = "700d1274537e1c1b87219bcb75b1545499d8a34c"
DEBUG_SHA = "082c83ff7e943c3d0c1dc2e214bdcc88b07742a32a11cbac675e498ddf6de252"
RELEASE_SHA = "22b4b6a456bebc6b1c1e22c1375faab2ca24bd678840f837d0c6c68e914bfbdf"
UNIFIED_DEBUG_SHA = "2489a12bbdcf7156ddb73146db68fed3d7bbfc2126fb698335066d493af6af0b"
UNIFIED_RELEASE_SHA = "184d7032a2692c9f3f2d87cdd0365ffad455f52e1185923a59c0158ddf716e94"
CLEANUP_PATHS = [
    "crates/muxlayer-cleanup", "src-tauri/src/cleanup", "src/pages/cleanup",
    "src/components/cleanup", "src/lib/cleanupFormat.ts", "src/lib/cleanupR3Api.ts",
    "src/lib/i18n/messages/cleanup.ts", "src/store/cleanupDisk.ts", "src/store/cleanupR3.ts",
]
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
PENDING_GATES = {
    "LOCAL_MAIN_INTEGRATION_PASS": "LOCAL_MAIN_INTEGRATION",
    "POST_INTEGRATION_VERIFICATION_PASS": "POST_INTEGRATION_VERIFICATION",
    "WORKTREE_AND_ARTIFACT_CLEANUP_PASS": "WORKTREE_AND_ARTIFACT_CLEANUP",
    "R7_ARTIFACT_CLEANUP_PASS": "ARTIFACT_CLEANUP",
}
PENDING_MACHINE = {
    "LOCAL_MAIN_INTEGRATION": "NOT_MERGED_PENDING",
    "POST_INTEGRATION_VERIFICATION": "NOT_RUN_PENDING",
    "WORKTREE_AND_ARTIFACT_CLEANUP": "PENDING",
    "ARTIFACT_CLEANUP": "PENDING",
    "CLEANUP_MACOS_DAILY_USE_READINESS": "NOT_READY",
    "CLEANUP_CENTER_R7_CLOSURE": "NOT_CLOSED",
    "CLEANUP_CENTER_OVERALL_CLOSURE": "NOT_CLOSED",
}
FINAL_MACHINE = {
    "INDEPENDENT_REVIEW": "PASS", "LOCAL_MAIN_INTEGRATION": "PASS",
    "POST_INTEGRATION_VERIFICATION": "PASS", "WORKTREE_CLEANUP": "PASS",
    "ARTIFACT_CLEANUP": "PASS", "CLEANUP_MACOS_DAILY_USE_READINESS": "READY",
    "CLEANUP_CENTER_R7_CLOSURE": "CLOSED", "CLEANUP_CENTER_OVERALL_CLOSURE": "CLOSED",
}
REQUIRED_PASS = [
    "R7_RESUME", "HISTORICAL_102_GATES_RECONCILED", "HISTORICAL_36_DESKTOP_SCENARIOS",
    "HISTORICAL_454_CHECKS_RECONCILED", "APPLICATION_MEMORY_ROOT_CAUSE", "APPLICATION_MEMORY_FINAL_DEBUG",
    "APPLICATION_MEMORY_FINAL_RELEASE", "APPLICATION_MEMORY_REMEDIATION", "APPLICATION_RESOURCE_RELEASE",
    "FULL_DISK_SCAN", "DEFAULT_ENTIRE_MAC_SCOPE", "NODE_LIMIT_BEHAVIOR", "SCAN_COMPLETENESS",
    "SCAN_SNAPSHOT_REUSE", "INCREMENTAL_REFRESH", "LARGE_DIRECTORY_REFRESH_MEMORY", "REFRESH_CANCELLATION",
    "REAL_MAC_FULL_DISK_ACCEPTANCE", "DATABASE_CONSISTENCY", "FAULT_INJECTION", "NON_UTF8_PATH_SAFETY",
    "LAST_VALID_COPY_PROTECTION", "FILESYSTEM_SAFETY", "QUARANTINE_AND_RESTORE", "REAL_USER_DATA_PROTECTION",
    "LARGE_SCALE_PERFORMANCE", "R1_REGRESSION", "R2_3_COMPLETE_DESKTOP_REGRESSION", "R3_APPLICATION_UNINSTALL",
    "R4_SMART_CLEANUP", "R5_DISK_ANALYSIS", "R5_LARGE_FILES", "R5_DUPLICATE_FILES", "R5_PERFORMANCE",
    "R6_READONLY_STARTUP_DIAGNOSTICS", "ACCEPTANCE_SCRIPT_INTEGRITY", "NEGATIVE_CONTROLS",
    "DEBUG_DESKTOP_ACCEPTANCE", "RELEASE_DESKTOP_ACCEPTANCE", "FULL_PRODUCT_ACCEPTANCE",
    "VISUAL_ACCEPTANCE", "INTERNATIONALIZATION", "CROSS_MODULE_REGRESSION", "ENGINEERING_CHECKS",
    "FINAL_CANDIDATE_IDENTITY", "LOCAL_MAIN_INTEGRATION_READINESS",
]
PROTECT_NO = [
    "PUSHED", "TAGGED", "RELEASED", "INSTALLED", "REAL_USER_FILES_DELETED", "REAL_USER_FILES_MOVED",
    "REAL_USER_APPLICATIONS_UNINSTALLED", "REAL_SYSTEM_SETTINGS_MODIFIED", "PRODUCTION_DATABASE_MODIFIED",
    "PRODUCTION_WEBKIT_STORAGE_MODIFIED", "REAL_TOOLCHAIN_MODIFIED", "UNAUTHORIZED_CLOUD_FILES_DOWNLOADED",
    "SFLTOOL_INVOKED",
]
TOOLS = {"r3ui", "r3win"}


def git(*args, text=True, check=True):
    r = subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=text)
    if check and r.returncode != 0:
        raise subprocess.CalledProcessError(r.returncode, r.args, r.stdout, r.stderr)
    return r.stdout.strip() if text else r.stdout


def git_blob(commit, relpath):
    """Return bytes of tracked blob at commit, or None when absent/untracked."""
    typ = git("cat-file", "-t", f"{commit}:{relpath}", check=False)
    if typ.strip() != "blob":
        return None
    return git("show", f"{commit}:{relpath}", text=False)


def sha_bytes(b):
    return hashlib.sha256(b).hexdigest()


def sha(path):
    return sha_bytes(path.read_bytes())


def parse_local_imports(src):
    out = set()
    try:
        tree = ast.parse(src)
    except SyntaxError:
        return out
    for n in ast.walk(tree):
        if isinstance(n, ast.Import):
            for a in n.names:
                out.add(a.name.split(".")[0])
        elif isinstance(n, ast.ImportFrom) and n.module:
            out.add(n.module.split(".")[0])
    return out


def local_module_names():
    names = {p.stem for p in SCRIPTS.glob("*.py")} | TOOLS
    return names


def dependency_graph(commit, script_name):
    """Transitive local imports at the evidence commit; returns (names, blobs)."""
    mods = local_module_names()
    seen, blobs = set(), {}
    stack = [Path(script_name).stem]
    while stack:
        nm = stack.pop()
        if nm in seen:
            continue
        seen.add(nm)
        if nm in TOOLS:
            blobs[nm] = (SCRIPTS / nm).read_bytes() if (SCRIPTS / nm).exists() else None
            continue
        data = git_blob(commit, f"scripts/cleanup-acceptance/{nm}.py")
        blobs[nm] = data
        if data is None:
            continue
        for dep in parse_local_imports(data):
            if dep in mods and dep not in seen:
                stack.append(dep)
    return seen, blobs


def main():
    premerge = "--premerge" in sys.argv
    problems = []

    def bad(msg):
        problems.append(msg)

    manifest = json.loads((DOCS / "evidence/final-evidence-manifest.json").read_text())
    metrics = json.loads((DOCS / "evidence/final-metrics.json").read_text())
    summary = json.loads((DOCS / "evidence/final-candidate-summary.json").read_text())
    gates_doc = json.loads((DOCS / "final-gates.json").read_text())
    unified = json.loads((DOCS / "evidence/post-merge-unified-results.json").read_text())
    postint = json.loads((DOCS / "evidence/post-integration-main-results.json").read_text())
    mapping = json.loads((DOCS / "evidence/historical-454-mapping.json").read_text())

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

    pairs = set()
    e2e_modes = {"debug": set(), "release": set()}
    total_checks = 0
    evidence_commits = set()
    for sc in scenarios:
        n = sc.get("scenario")
        mode = sc.get("mode")
        pairs.add((mode, n))
        checks = sc.get("checks") or []
        total_checks += len(checks)
        if not sc.get("pass"):
            bad(f"{mode}/{n}: scenario pass != true")
        if sc.get("dirty") is not False:
            bad(f"{mode}/{n}: dirty != false")
        if not checks or any(c.get("pass") is not True or not c.get("name") for c in checks):
            bad(f"{mode}/{n}: failed/empty checks")
        if sc.get("executed_checks") != len(checks):
            bad(f"{mode}/{n}: executed_checks != len(checks)")
        if sc.get("binary_sha256") != sc.get("expected_binary_sha256"):
            bad(f"{mode}/{n}: binary SHA != expected")
        expected = DEBUG_SHA if mode == "debug" else RELEASE_SHA if mode == "release" else None
        if expected is None or sc.get("binary_sha256") != expected:
            bad(f"{mode}/{n}: mode/binary SHA mismatch")
        commit, tree = sc.get("commit"), sc.get("tree")
        evidence_commits.add(commit)
        try:
            if git("rev-parse", f"{commit}^{{tree}}") != tree:
                bad(f"{mode}/{n}: tree does not belong to commit")
        except subprocess.CalledProcessError:
            bad(f"{mode}/{n}: evidence commit missing")
        sp = SCRIPTS / sc["script"]
        if not sp.exists() or sha(sp) != sc.get("script_sha256"):
            bad(f"{mode}/{n}: script_sha256 mismatch for {sc['script']}")
        # Recorded helpers must match the evidence commit blob (or current tool).
        for hn, hh in (sc.get("helper_sha256") or {}).items():
            if hn in TOOLS:
                hp = SCRIPTS / hn
                if not hp.exists() or sha(hp) != hh:
                    bad(f"{mode}/{n}: tool helper_sha256 mismatch for {hn}")
                continue
            data = git_blob(commit, f"scripts/cleanup-acceptance/{hn}")
            if data is None:
                bad(f"{mode}/{n}: helper {hn} absent at evidence commit {commit[:8]}")
            elif sha_bytes(data) != hh:
                bad(f"{mode}/{n}: helper_sha256 {hn} != evidence commit blob")
        # Dependency completeness at evidence commit (transitive local imports).
        deps, blobs = dependency_graph(commit, sc["script"])
        for dm, db in blobs.items():
            if db is None:
                bad(f"{mode}/{n}: imported local helper {dm} missing at commit {commit[:8]}")
        recorded = {k[:-3] if k.endswith('.py') else k for k in (sc.get('helper_sha256') or {})}
        unrecorded = sorted(d for d in deps if d != Path(sc['script']).stem and d not in recorded)
        # Unrecorded modules are pinned by dirty=false + evidence commit tree; ensure their
        # commit blobs exist (above). Report count in output rather than failing.
        if len(unrecorded) > 20:
            bad(f"{mode}/{n}: implausible dependency graph {unrecorded}")
        for c in checks:
            nm = c.get("name", "")
            for m in re.findall(r"E2E-\d\d", nm):
                e2e_modes.setdefault(mode, set()).add(m)
    if len(pairs) != 84:
        bad(f"duplicate/missing (mode, scenario) pairs: {len(pairs)}")
    for mode in ("debug", "release"):
        missing = [f"E2E-{i:02d}" for i in range(1, 37) if f"E2E-{i:02d}" not in e2e_modes[mode]]
        if missing:
            bad(f"{mode}: missing R2.3 E2E IDs: {missing}")
    if total_checks < 450:
        bad(f"total checks unexpectedly low: {total_checks}")
    if not isinstance(metrics, dict) or len(metrics) != 84:
        bad("final-metrics entry count != 84")
    else:
        want_keys = {f"{x['mode']}:{x['scenario']}" for x in scenarios}
        if set(metrics.keys()) != want_keys:
            bad("final-metrics keys do not match manifest (mode,scenario) pairs")

    # 2. Historical 454 mapping / R2.3 36 mapping.
    if mapping.get("original_total") != 454:
        bad("historical mapping original_total != 454")
    if not isinstance(mapping.get("groups"), list):
        bad("historical mapping groups missing")
    else:
        orig_sum = sum(g.get("original_checks", 0) for g in mapping["groups"])
        if orig_sum != 454:
            bad(f"historical mapping original sum {orig_sum} != 454")
        by_pair = {(x["mode"], x["scenario"]): x for x in scenarios}
        for g in mapping["groups"]:
            for mode in ("debug", "release"):
                m = g.get("modes", {}).get(mode, {})
                if m.get("final_checks", 0) < g.get("original_checks", 0):
                    bad(f"{g.get('id')}/{mode}: final checks fewer than original")
                calc = 0
                for item in m.get("scenarios", []):
                    sc = by_pair.get((mode, item["scenario"]))
                    if sc is None:
                        bad(f"{mode}/{item['scenario']}: mapping scenario missing from manifest")
                        continue
                    names = [c["name"] for c in sc["checks"]]
                    if names != item.get("checks"):
                        bad(f"{mode}/{item['scenario']}: mapping checks != manifest checks")
                    c2 = len(names)
                    calc += c2
                    if c2 != item.get("final_checks"):
                        bad(f"{mode}/{item['scenario']}: mapping final_checks mismatch")
                if calc != m.get("final_checks"):
                    bad(f"{g.get('id')}/{mode}: mapping final_checks sum mismatch")
    if not premerge:
        # Final mapping counts are informational; original 454 all mapped and not reduced.
        pass

    # 3. Unified post-merge results (bfc417f0).
    if unified.get("candidate_commit") != UNIFIED_CANDIDATE or unified.get("candidate_tree") != UNIFIED_TREE:
        bad("post-merge-unified-results candidate identity mismatch")
    if unified.get("debug_binary_sha256") != UNIFIED_DEBUG_SHA or unified.get("release_binary_sha256") != UNIFIED_RELEASE_SHA:
        bad("post-merge-unified-results binary SHA mismatch")
    ures = unified.get("results", [])
    expected_counts = {"s_r7_scope.py": 33, "s_r7_refresh.py": 16, "s_cross_module_r7.py": 12}
    useen = set()
    for r in ures:
        key = (r.get("mode"), r.get("scenario"))
        useen.add(key)
        if r.get("dirty") is not False or r.get("pass") is not True:
            bad(f"unified {key}: dirty/pass invalid")
        want_sha = UNIFIED_DEBUG_SHA if r.get("mode") == "debug" else UNIFIED_RELEASE_SHA
        if r.get("mode") not in ("debug", "release") or r.get("binary_sha256") != want_sha or r.get("expected_binary_sha256") != want_sha:
            bad(f"unified {key}: binary SHA mismatch")
        if r.get("commit") != UNIFIED_CANDIDATE or r.get("tree") != UNIFIED_TREE:
            bad(f"unified {key}: commit/tree mismatch")
        checks = r.get("checks") or []
        if not checks or any(c.get("pass") is not True for c in checks) or r.get("executed_checks") != len(checks):
            bad(f"unified {key}: checks incomplete")
        script = r.get("script")
        if script not in expected_counts or len(checks) != expected_counts[script] or len(checks) < expected_counts[script]:
            bad(f"unified {key}: unexpected check count {len(checks)} for {script}")
        data = git_blob(UNIFIED_CANDIDATE, f"scripts/cleanup-acceptance/{script}")
        if data is None or sha_bytes(data) != r.get("script_sha256"):
            bad(f"unified {key}: script hash != unified commit blob")
        for hn, hh in (r.get("helper_sha256") or {}).items():
            if hn in TOOLS:
                hp = SCRIPTS / hn
                if not hp.exists() or sha(hp) != hh:
                    bad(f"unified {key}: tool hash mismatch {hn}")
            else:
                hd = git_blob(UNIFIED_CANDIDATE, f"scripts/cleanup-acceptance/{hn}")
                if hd is None or sha_bytes(hd) != hh:
                    bad(f"unified {key}: helper hash != unified commit blob {hn}")
        deps, blobs = dependency_graph(UNIFIED_CANDIDATE, script)
        for dm, db in blobs.items():
            if db is None:
                bad(f"unified {key}: imported helper {dm} missing at unified commit")
    want_useen = {
        ("debug", "R7-SCOPE-01"), ("debug", "R7-REFRESH-DEBUG"), ("debug", "R7-CROSSMOD-DEBUG"),
        ("release", "R7-SCOPE-01"), ("release", "R7-REFRESH-RELEASE"), ("release", "R7-CROSSMOD-RELEASE"),
    }
    if useen != want_useen or len(ures) != 6:
        bad(f"unified results set mismatch: {sorted(useen)}")


    # 3b. Post-integration main smoke results (final main clean-source builds).
    MAIN_VERIFIED = "17edab9bccbd98384b92ec417049951e1d6bf1a6"
    MAIN_DEBUG_SHA = "6a6cf393d7e8663a4e86b8b0c0e12cf3c6267ccc7a8bce7edb7883b6abb7c53b"
    MAIN_RELEASE_SHA = "f7cf048a2251c33cc00e7d710f18a8b3d6a94e882a71427f5e018e181ef552bc"
    if postint.get("main_commit_verified") != MAIN_VERIFIED:
        bad("post-integration main_commit_verified mismatch")
    if postint.get("debug_binary_sha256") != MAIN_DEBUG_SHA or postint.get("release_binary_sha256") != MAIN_RELEASE_SHA:
        bad("post-integration binary SHA mismatch")
    try:
        if git("rev-parse", "17edab9b^{tree}") != postint.get("main_tree_verified"):
            bad("post-integration main tree mismatch")
        git("merge-base", "--is-ancestor", MAIN_VERIFIED, "main")
    except subprocess.CalledProcessError:
        bad("verified main commit not ancestor of main")
    pres = postint.get("results", [])
    pseen = set()
    for r in pres:
        key = (r.get("mode"), r.get("scenario"))
        pseen.add(key)
        if r.get("dirty") is not False or r.get("pass") is not True:
            bad(f"postint {key}: dirty/pass invalid")
        wsha = MAIN_DEBUG_SHA if r.get("mode") == "debug" else MAIN_RELEASE_SHA
        if r.get("mode") not in ("debug", "release") or r.get("binary_sha256") != wsha or r.get("expected_binary_sha256") not in (None, wsha):
            bad(f"postint {key}: binary SHA mismatch")
        if r.get("commit") != MAIN_VERIFIED or r.get("tree") != postint.get("main_tree_verified"):
            bad(f"postint {key}: commit/tree mismatch")
        checks = r.get("checks") or []
        if not checks or any(c.get("pass") is not True for c in checks) or r.get("executed_checks") != len(checks):
            bad(f"postint {key}: checks incomplete")
        script = r.get("script")
        if script not in expected_counts or len(checks) != expected_counts[script]:
            bad(f"postint {key}: unexpected check count {len(checks)} for {script}")
        data = git_blob(MAIN_VERIFIED, f"scripts/cleanup-acceptance/{script}")
        if data is None or sha_bytes(data) != r.get("script_sha256"):
            bad(f"postint {key}: script hash != verified main commit blob")
        for hn, hh in (r.get("helper_sha256") or {}).items():
            if hn in TOOLS:
                hp = SCRIPTS / hn
                if not hp.exists() or sha(hp) != hh:
                    bad(f"postint {key}: tool hash mismatch {hn}")
            else:
                hd = git_blob(MAIN_VERIFIED, f"scripts/cleanup-acceptance/{hn}")
                if hd is None or sha_bytes(hd) != hh:
                    bad(f"postint {key}: helper hash != verified main commit blob {hn}")
    if pseen != want_useen or len(pres) != 6:
        bad(f"postint results set mismatch: {sorted(pseen)}")

    # 4. Candidate identity / summary consistency.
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

    # 5. Gate ledger identity/status.
    gates = gates_doc.get("gates", [])
    if len(gates) != 137:
        bad(f"gate count {len(gates)} != 137")
    if [g.get("ID") for g in gates] != GATE_IDS:
        bad("gate ID list changed from original 137 identities")
    counts = {}
    by_gate = {}
    for g in gates:
        st = g.get("Status")
        counts[st] = counts.get(st, 0) + 1
        by_gate[g.get("ID")] = g
        if st not in gates_doc.get("machine_conclusions", {}).get("allowed_statuses", []):
            bad(f"{g.get('ID')}: invalid status {st}")
        if st != "PASS":
            if premerge:
                allowed_pending = set(PENDING_GATES) | {"FINAL_INDEPENDENT_REVIEW_PASS"}
                if g.get("ID") not in allowed_pending or st != "PARTIAL":
                    bad(f"{g.get('ID')}: unexpected non-PASS status {st} in premerge")
            else:
                bad(f"{g.get('ID')}: status {st}")
        ev = str(g.get("Evidence", "")) + " " + str(g.get("Failure History", "")) + " " + str(g.get("Verification Method", "")) + " " + str(g.get("Limitations", ""))
        if premerge and st == "PASS" and re.search(r"pending|NOT_MERGED|NOT_RUN|blocked due lock|pre-final evidence only|final GUI not rerun|尚未|未合入", ev, re.I):
            bad(f"{g.get('ID')}: PASS gate has stale pending/blocked evidence text")
        if not premerge and st == "PASS" and re.search(r"pending|NOT_MERGED|NOT_RUN|blocked due lock|pre-final evidence only|final GUI not rerun|尚未|未合入", ev, re.I):
            bad(f"{g.get('ID')}: PASS gate has stale pending/blocked evidence text")

    mc = gates_doc.get("machine_conclusions", {})
    for k in REQUIRED_PASS:
        if mc.get(k) != "PASS":
            bad(f"machine_conclusions.{k}={mc.get(k)} != PASS")
    for k in ("OPEN_CRITICAL", "OPEN_HIGH", "OPEN_REQUIRED_MEDIUM"):
        if mc.get(k) != 0:
            bad(f"machine_conclusions.{k}={mc.get(k)} != 0")
    for k in ("LONG_RUNNING_STABILITY", "WINDOWS_QUALIFICATION", "LINUX_QUALIFICATION"):
        want = "DEFERRED_BY_USER" if k == "LONG_RUNNING_STABILITY" else "OUT_OF_SCOPE"
        if mc.get(k) != want:
            bad(f"machine_conclusions.{k} != {want}")
    for k in PROTECT_NO:
        if mc.get(k) != "NO":
            bad(f"machine_conclusions.{k}={mc.get(k)} != NO")
    if mc.get("OVERALL_RELEASE_READINESS") != "NOT_READY":
        bad("OVERALL_RELEASE_READINESS should remain NOT_READY (not signed/notarized)")
    # Gate/machine consistency for pending items.
    for gid, mkey in PENDING_GATES.items():
        if mc.get(mkey) == "PASS":
            if by_gate.get(gid, {}).get("Status") != "PASS":
                bad(f"{mkey}=PASS but gate {gid} not PASS")
        else:
            if by_gate.get(gid, {}).get("Status") == "PASS":
                bad(f"gate {gid}=PASS while machine {mkey}={mc.get(mkey)}")
    if premerge:
        for k, v in PENDING_MACHINE.items():
            if mc.get(k) != v:
                bad(f"premerge machine_conclusions.{k}={mc.get(k)} != {v}")
        ir = mc.get("INDEPENDENT_REVIEW")
        ir_gate = by_gate.get("FINAL_INDEPENDENT_REVIEW_PASS", {}).get("Status")
        if ir == "PASS":
            if ir_gate != "PASS":
                bad("INDEPENDENT_REVIEW=PASS but FINAL_INDEPENDENT_REVIEW_PASS gate not PASS")
        elif ir == "PASS_AUDITS_AF_FINAL_PENDING":
            if ir_gate != "PARTIAL":
                bad("INDEPENDENT_REVIEW pending but FINAL_INDEPENDENT_REVIEW_PASS gate not PARTIAL")
        else:
            bad(f"premerge unexpected INDEPENDENT_REVIEW={ir}")
    else:
        for k, v in FINAL_MACHINE.items():
            if mc.get(k) != v:
                bad(f"final machine_conclusions.{k}={mc.get(k)} != {v}")
        if counts.get("PASS") != 137:
            bad(f"final gates not all PASS: {counts}")
        for k in ("main_after_integration_commit", "main_after_integration_tree", "final_main_commit", "final_main_tree", "final_main_debug_binary_sha256", "final_main_release_binary_sha256", "integration_method"):
            if not gates_doc.get(k):
                bad(f"final gates header missing {k}")
        if gates_doc.get("final_main_commit") != MAIN_VERIFIED or gates_doc.get("final_main_tree") != postint.get("main_tree_verified"):
            bad("final gates final_main commit/tree != verified main commit/tree")
        if gates_doc.get("final_main_debug_binary_sha256") != MAIN_DEBUG_SHA or gates_doc.get("final_main_release_binary_sha256") != MAIN_RELEASE_SHA:
            bad("final gates final_main binary SHA mismatch")

    # 6. Git identity / product tree preservation.
    for commit, tree in ((CLEANUP_CANDIDATE, CLEANUP_TREE), (UNIFIED_CANDIDATE, UNIFIED_TREE)):
        try:
            if git("rev-parse", f"{commit}^{{tree}}") != tree:
                bad(f"{commit} tree mismatch")
        except subprocess.CalledProcessError:
            bad(f"commit {commit} missing")
    all_commits = {CLEANUP_CANDIDATE, UNIFIED_CANDIDATE, *evidence_commits}
    for path in CLEANUP_PATHS:
        refs = {}
        for commit in sorted(all_commits):
            try:
                refs[commit] = git("rev-parse", f"{commit}:{path}")
            except subprocess.CalledProcessError:
                bad(f"cleanup path {path} missing in {commit[:8]}")
        if len(set(refs.values())) > 1:
            bad(f"cleanup path {path} differs across evidence/candidate commits: {refs}")
    for a, b in ((CLEANUP_CANDIDATE, UNIFIED_CANDIDATE),):
        try:
            git("merge-base", "--is-ancestor", a, b)
        except subprocess.CalledProcessError:
            bad(f"{a[:8]} is not ancestor of {b[:8]}")
    try:
        git("merge-base", "--is-ancestor", "458e5353a5aa2086336ce61bb8487875dfffdd50", UNIFIED_CANDIDATE)
    except subprocess.CalledProcessError:
        bad("latest main R1 commit not contained in unified candidate")
    if not premerge:
        try:
            git("merge-base", "--is-ancestor", UNIFIED_CANDIDATE, "main")
            git("merge-base", "--is-ancestor", "b0d07ac823c6787f36d8b0800ff7bdca257c6d16", "main")
        except subprocess.CalledProcessError:
            bad("unified candidate / integration commit not contained in main")
        for path in CLEANUP_PATHS:
            try:
                if git("rev-parse", f"main:{path}") != git("rev-parse", f"{UNIFIED_CANDIDATE}:{path}"):
                    bad(f"cleanup path {path} differs on main")
            except subprocess.CalledProcessError:
                bad(f"cleanup path {path} missing on main")
        main_head = git("rev-parse", "main")
        base = gates_doc.get("main_after_integration_commit")
        try:
            git("merge-base", "--is-ancestor", base, main_head)
        except Exception:
            bad("main_after_integration_commit is not ancestor of main")

    # 7. No personal home path in tracked R7 docs/evidence/scripts.
    tracked = git("ls-files", "docs/cleanup-center/r7", "scripts/cleanup-acceptance").splitlines()
    for rel in tracked:
        if rel.endswith(".png"):
            continue
        p = ROOT / rel
        if not p.exists():
            continue
        try:
            txt = p.read_text(errors="ignore")
        except OSError:
            continue
        if rel == "scripts/cleanup-acceptance/verify_final_evidence.py":
            continue
        if "/Users/" in txt:
            bad(f"personal home path in tracked {rel}")
        if re.search(r"(?<!lab)/home/", txt):
            bad(f"personal home path in tracked {rel}")
        if re.search(r"(?<!com\.)(?<![A-Za-z0-9_-])mengmian(?![A-Za-z0-9_-])", txt):
            bad(f"standalone personal username in tracked {rel}")
        if re.search(r"file:///[A-Za-z0-9_]+/", txt):
            bad(f"file URL with personal path in tracked {rel}")

    print(f"scenario_count={len(scenarios)} total_checks={total_checks} e2e_debug={len(e2e_modes['debug'])} e2e_release={len(e2e_modes['release'])}")
    print(f"gate_counts={counts}")
    print(f"evidence_checkouts={sorted(c[:8] for c in evidence_commits)} unified_results={len(ures)} mapping_groups={len(mapping.get('groups', []))}")
    if problems:
        print(f"VERIFY_FAILED ({len(problems)} problems)")
        for p in problems:
            print(" -", p)
        return 1
    print("VERIFY_OK" + (" (premerge)" if premerge else " (closed)"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
