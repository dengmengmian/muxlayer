#!/usr/bin/env python3
"""R7 real Mac full-disk READ-ONLY acceptance on the real filesystem.

Runs the isolated acceptance build (distinct bundle identifier) with the real
HOME so policy/home classification is real, while app data/WebKit/Caches live
only under the test bundle id. Never deletes/moves user files or changes system
settings. All destructive tests live in the isolated lab suite instead.
"""
import json
import os
import re
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r7lib as r  # noqa: E402
import r7prod as P  # noqa: E402
import s_r7_scope as S  # noqa: E402


def texts():
    return [v for v in e.texts_main() if v]


def metric(label_variants):
    """Read the CoverageCard metric value adjacent to a label in AX text."""
    ts = texts()
    for i, v in enumerate(ts):
        if any(lbl == v.strip() for lbl in label_variants):
            for j in range(i + 1, min(i + 3, len(ts))):
                if ts[j].strip():
                    return ts[j].strip()
    return None


def sample_rss(pid, extra_wk, stop_flag, samples):
    while not stop_flag.is_set():
        try:
            out = subprocess.run(["ps", "-axo", "pid=,rss=,comm="], capture_output=True, text=True).stdout
            main = 0.0
            wk = 0.0
            for line in out.splitlines():
                parts = line.strip().split(None, 2)
                if len(parts) < 3:
                    continue
                try:
                    p = int(parts[0])
                    rss = int(parts[1]) / 1024.0
                except ValueError:
                    continue
                if p == pid:
                    main = rss
                elif p in extra_wk:
                    wk += rss
            samples.append((round(time.time() - T0, 2), round(main, 1), round(wk, 1)))
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.5)


def all_webkit_pids():
    out = subprocess.run(["ps", "-axo", "pid=,comm="], capture_output=True, text=True).stdout
    pids = set()
    for line in out.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) == 2 and "com.apple.WebKit." in parts[1] and "xpc/Contents/MacOS/" in parts[1]:
            try:
                pids.add(int(parts[0]))
            except ValueError:
                pass
    return pids


def parse_num(text):
    if not text:
        return None
    m = re.search(r"([\d,.]+)", text.replace(" ", ""))
    if not m:
        return None
    try:
        return float(m.group(1).replace(",", ""))
    except ValueError:
        return None


def run_01():
    mode = os.environ.get("R7_MODE", "debug")
    sc = e.Scenario(
        f"R7-REAL-FULLDISK-{mode.upper()}",
        f"Real Mac full-disk read-only acceptance ({mode}): Entire Mac disk analysis, large files, duplicates, smart cleanup, production sentinels",
    )
    e.assert_test_isolation()
    prod_paths = r.prod_paths(r.REAL_HOME) + [
        r.REAL_HOME / "Library/LaunchAgents",
        r.REAL_HOME / "Library/LaunchDaemons",
    ]
    prod_before = r.tree_sentinel(prod_paths)
    # Clean only previous acceptance-build artifacts under the test bundle id.
    r.clean_test_artifacts(r.REAL_HOME)
    base_wk = all_webkit_pids()
    t_launch = time.time()
    pid = r.launch(None, wait_ready=False)
    r.wait_app_ready(pid, 40)
    cold_ms = (time.time() - t_launch) * 1000.0
    new_wk = all_webkit_pids() - base_wk
    global T0
    T0 = time.time()
    samples = []
    stop_flag = threading.Event()
    th = threading.Thread(target=sample_rss, args=(pid, new_wk, stop_flag, samples), daemon=True)
    th.start()
    r.ensure_focus()

    # ---------- default Entire Mac disk analysis on real disk ----------
    def goto_ready(fn, label):
        last = None
        for _ in range(3):
            try:
                fn()
                e.wait(lambda: "扫描范围" in S.main_texts(), timeout=10, desc=label)
                return
            except Exception as exc:  # noqa: BLE001
                last = exc
                r.ensure_focus()
                time.sleep(0.5)
        raise last

    goto_ready(S.goto_disk, "disk page")
    sc.check(
        "real HOME profile default scope is Entire Mac",
        S.popup_value("扫描范围") in ("整个 Mac", "Entire Mac"),
        S.popup_value("扫描范围"),
    )
    t_disk = time.time()
    S.click_button_contains("开始扫描", wait=0.05)
    progress_samples = []
    deadline = time.time() + 1100
    result_visible = False
    while time.time() < deadline:
        ts = S.main_texts()
        tl = e.texts_main()
        if ("扫描覆盖报告" in tl or "Scan coverage" in tl) and "正在扫描" not in ts:
            result_visible = True
            break
        if "正在扫描" in ts:
            m = re.search(r"已处理\s*([\d,]+)", ts)
            if m and m.group(1) not in progress_samples:
                progress_samples.append(m.group(1))
        time.sleep(0.3)
    disk_wall_ms = (time.time() - t_disk) * 1000.0
    sc.check("real full-disk scan result visible before timeout", result_visible, f"wall={disk_wall_ms:.0f}ms")
    time.sleep(0.6)
    disk_texts = S.main_texts()
    disk_list = e.texts_main()
    completed = "完整扫描" in disk_list or "Complete scan" in disk_list
    partial = "部分结果" in disk_list or "Partial results" in disk_list
    sc.check(
        "real full-disk scan finished with honest coverage status (complete or partial)",
        completed or partial,
        f"wall={disk_wall_ms:.0f}ms status={'complete' if completed else 'partial'}",
    )
    sc.check(
        "real full-disk scan streamed multiple distinct progress updates (not frozen)",
        len(set(progress_samples)) >= 2,
        f"samples={len(progress_samples)} distinct={len(set(progress_samples))}",
    )
    e.shot(
        f"R7-REAL-FULLDISK-{mode.upper()}",
        "disk-full-coverage",
        note="Real Mac full-disk read-only disk analysis",
        expected="Coverage card with volumes/files/skips/permissions",
        actual=f"wall={disk_wall_ms:.0f}ms",
    )
    cov = {
        "dirs": metric(["已检查目录", "Directories checked"]),
        "files": metric(["已检查文件", "Files checked"]),
        "allocated": metric(["已统计占用", "Accounted size"]),
        "logical": metric(["逻辑大小", "Logical size"]),
        "skipped": metric(["已跳过项目", "Skipped items"]),
        "permission_denied": metric(["无权限目录", "Permission denied"]),
        "user_excluded": metric(["用户排除项", "User excluded"]),
        "system_skipped": metric(["系统保护项", "System protected"]),
        "cloud": metric(["云端占位文件", "Cloud placeholders"]),
        "special": metric(["特殊路径跳过", "Special paths skipped"]),
        "volumes": metric(["已扫描卷 / 已发现卷", "Volumes scanned / discovered"]),
        "unknown": metric(["未归属空间", "Unattributed space"]),
        "partial_reason": None,
    }
    ts = texts()
    for v in ts:
        if "部分原因" in v or "Partial reason" in v:
            cov["partial_reason"] = v
            break
    sc.note("disk_coverage", cov)
    sc.note("disk_wall_ms", round(disk_wall_ms, 1))
    sc.check(
        "disk coverage reports real file/dir counts and allocated/logical sizes",
        parse_num(cov["files"]) is not None
        and parse_num(cov["files"]) > 1000
        and parse_num(cov["dirs"]) is not None
        and parse_num(cov["dirs"]) > 100
        and parse_num(cov["allocated"]) is not None
        and parse_num(cov["logical"]) is not None,
        str(cov)[:220],
    )
    denied_n = parse_num(cov["permission_denied"])
    sc.check(
        "permission/partial diagnostics are reported honestly when access is limited",
        denied_n is not None and denied_n >= 0 and (denied_n == 0 or (partial and bool(cov["partial_reason"]))),
        f"denied={cov['permission_denied']} partial={partial} reason={cov['partial_reason']}",
    )

    # ---------- large files default Entire Mac (snapshot reuse if compatible) ----------
    S.goto_large()
    e.wait(lambda: "扫描范围" in S.main_texts(), timeout=10, desc="large page")
    sc.check(
        "large files page retains Entire Mac default on real profile",
        S.popup_value("扫描范围") in ("整个 Mac", "Entire Mac"),
        S.popup_value("扫描范围"),
    )
    # ensure Entire Mac (clean profile persists default) - do not change if already
    if S.popup_value("扫描范围") not in ("整个 Mac", "Entire Mac"):
        S.select_popup("扫描范围", "整个 Mac")
    t_large = time.time()
    S.click_button_contains("开始扫描", wait=0.05)
    deadline = time.time() + 600
    while time.time() < deadline:
        t = S.main_texts()
        if "正在扫描" not in t and "扫描覆盖报告" in t:
            break
        time.sleep(0.4)
    large_wall_ms = (time.time() - t_large) * 1000.0
    e.wait(lambda: "扫描覆盖报告" in S.main_texts() and "正在扫描" not in S.main_texts(), timeout=60, desc="large done")
    time.sleep(0.5)
    lt = S.main_texts()
    reused = "复用扫描快照" in lt or "Reused scan snapshot" in lt
    sc.check(
        "real full-disk large-file scan completes (reusing snapshot when valid)",
        "扫描覆盖报告" in lt,
        f"wall={large_wall_ms:.0f}ms reused={reused}",
    )
    e.shot(
        f"R7-REAL-FULLDISK-{mode.upper()}",
        "large-full",
        note="Real Mac full-disk read-only large-file scan (default 100 MB)",
        expected="Coverage + large files list, no selection/cleanup",
        actual=f"wall={large_wall_ms:.0f}ms reused={reused}",
    )
    threshold_val = S.popup_value("最小大小")
    lt_text = S.main_texts()
    large_summary = {
        "wall_ms": round(large_wall_ms, 1),
        "reused_snapshot": reused,
        "threshold": threshold_val,
        "selection_zero": "已选 0 项" in lt_text or "0 selected" in lt_text,
    }
    sc.note("large_summary", large_summary)
    sc.check(
        "real large scan uses default 100 MB threshold and leaves selection empty",
        "100" in (threshold_val or "") and large_summary["selection_zero"],
        str(large_summary)[:200],
    )

    # ---------- duplicates default Entire Mac (read-only analysis) ----------
    S.goto_dupes()
    e.wait(lambda: "扫描范围" in S.main_texts(), timeout=10, desc="dupes page")
    sc.check(
        "duplicates page default scope is Entire Mac",
        S.popup_value("扫描范围") in ("整个 Mac", "Entire Mac"),
        S.popup_value("扫描范围"),
    )
    t_dup = time.time()
    S.click_button_contains("开始扫描", wait=0.05)
    deadline = time.time() + 900
    phases_seen = []
    while time.time() < deadline:
        t = S.main_texts()
        for ph in ["枚举文件", "指纹", "SHA-256", "逐字节一致性确认"]:
            if ph in t and ph not in phases_seen:
                phases_seen.append(ph)
        if "正在扫描" not in t and "扫描覆盖报告" in t:
            break
        time.sleep(0.25)
    dup_wall_ms = (time.time() - t_dup) * 1000.0
    e.wait(lambda: "扫描覆盖报告" in S.main_texts() and "正在扫描" not in S.main_texts(), timeout=60, desc="dupes done")
    time.sleep(0.5)
    dt = S.main_texts()
    dup_reused = "复用扫描快照" in dt or "Reused scan snapshot" in dt
    sc.check(
        "real full-disk duplicate analysis completes read-only",
        "扫描覆盖报告" in dt,
        f"wall={dup_wall_ms:.0f}ms reused={dup_reused}",
    )
    sc.check(
        "duplicate analysis exposes staged progress phases",
        len(phases_seen) >= 2 and len(set(phases_seen)) >= 2,
        f"phases={phases_seen}",
    )
    e.shot(
        f"R7-REAL-FULLDISK-{mode.upper()}",
        "dupes-full",
        note="Real Mac full-disk read-only duplicate scan",
        expected="Coverage + duplicate groups, nothing selected/cleaned",
        actual=f"wall={dup_wall_ms:.0f}ms reused={dup_reused}",
    )
    dup_summary = {
        "wall_ms": round(dup_wall_ms, 1),
        "reused_snapshot": dup_reused,
        "groups": metric(["重复组", "Duplicate groups"]),
        "files": metric(["重复文件", "Duplicate files"]),
        "reclaimable": metric(["预计可释放", "Estimated reclaimable"]),
        "scanned_candidates": metric(["候选文件", "Candidates scanned"]),
        "hardlinks": metric(["硬链接组", "Hardlink groups"]),
        "phases": phases_seen,
    }
    sc.note("dupes_summary", dup_summary)

    # ---------- smart cleanup real scan (read-only, no default cleanup) ----------
    e.nav_cleanup()
    time.sleep(0.4)
    e.press_nav("清理")
    e.press_nav("智能清理")
    time.sleep(0.8)
    try:
        S.click_button_contains("开始扫描", wait=0.05)
        e.wait(
            lambda: "正在扫描" in S.main_texts() or "推荐清理" in S.main_texts(),
            timeout=8,
            interval=0.2,
            desc="real smart scan started",
        )
        e.wait(
            lambda: "正在扫描" not in S.main_texts() and "推荐清理" in S.main_texts(),
            timeout=180,
            interval=0.4,
            desc="real smart scan done",
        )
        sm = S.main_texts()
        sc.check(
            "real smart cleanup scan completes read-only with risk classification",
            "推荐清理" in sm and ("可手动确认" in sm or "受保护" in sm),
            " ".join(sm[:18])[:220],
        )
        e.shot(
            f"R7-REAL-FULLDISK-{mode.upper()}",
            "smart-full",
            note="Real smart cleanup read-only scan",
            expected="Risk-classified results; no cleanup",
            actual="",
        )
    except Exception as exc:  # noqa: BLE001
        sc.check("real smart cleanup scan completes read-only with risk classification", False, str(exc)[:200])
    hist_db = r.app_data_dir(r.REAL_HOME) / "agentgate.db"
    import sqlite3

    con = sqlite3.connect(f"file:{hist_db}?mode=ro", uri=True, timeout=5)
    try:
        hist_count = con.execute("select count(*) from cleanup_history").fetchone()[0]
    finally:
        con.close()
    sc.check("read-only real scans create zero cleanup history/plan records", hist_count == 0, f"history={hist_count}")

    # ---------- memory of full-disk scans ----------
    stop_flag.set()
    th.join(timeout=1)
    main_vals = [s[1] for s in samples if s[1] > 0]
    wk_vals = [s[2] for s in samples]
    peak_main = max(main_vals + [0.0])
    peak_wk = max(wk_vals + [0.0])
    sc.check(
        "memory sampler captured real non-zero main-process samples",
        len(samples) > 0 and len(main_vals) > 0 and peak_main > 0,
        f"samples={len(samples)} main_samples={len(main_vals)} peak={peak_main:.1f}",
    )
    sc.check("real full-disk scan main-process peak RSS <= 800 MiB", peak_main <= 800, f"peak={peak_main:.1f} MiB")
    sc.check(
        "real full-disk main + newly spawned WebKit peak <= 1400 MiB",
        peak_main + peak_wk <= 1400,
        f"main={peak_main:.1f} webkit={peak_wk:.1f}",
    )
    sc.note(
        "memory",
        {
            "cold_start_ms": round(cold_ms, 1),
            "main_peak_mb": round(peak_main, 1),
            "main_end_mb": round(main_vals[-1], 1) if main_vals else None,
            "webkit_new_peak_mb": round(peak_wk, 1),
            "samples": len(samples),
        },
    )

    r.stop()
    time.sleep(1.2)
    remaining_procs = [
        line for line in subprocess.run(["ps", "-axo", "pid=,comm="], capture_output=True, text=True).stdout.splitlines()
        if str(e.BIN) in line
    ]
    leftover_sfl = [
        line for line in subprocess.run(["ps", "-axo", "command="], capture_output=True, text=True).stdout.splitlines()
        if "sfltool" in line and "ps -axo" not in line and "grep" not in line and "python3" not in line
    ]
    sc.check("no acceptance-build process left running", len(remaining_procs) == 0, str(remaining_procs[:2])[:200])
    sc.check("no sfltool process observed at end of real full-disk acceptance", len(leftover_sfl) == 0, str(leftover_sfl[:2])[:200])

    prod_after = r.tree_sentinel(prod_paths)
    changes = P.diff_sentinel(prod_before, prod_after)
    sc.check(
        "production app data, WebKit, Preferences, Caches, HTTPStorages and LaunchAgents untouched",
        len(changes) == 0,
        str(changes)[:240],
    )
    removed = r.clean_test_artifacts(r.REAL_HOME)
    sc.note("test_artifacts_cleaned", removed)
    sc.check(
        "acceptance-build WebKit/AppSupport artifacts cleaned after real run",
        all(not p.exists() for p in r.test_artifact_paths(r.REAL_HOME)),
        str(removed)[:220],
    )
    prod_after_clean = r.tree_sentinel(prod_paths)
    sc.check(
        "production data remains untouched after cleanup of test artifacts",
        len(P.diff_sentinel(prod_before, prod_after_clean)) == 0,
        str(P.diff_sentinel(prod_before, prod_after_clean))[:200],
    )
    return sc.finish()


if __name__ == "__main__":
    try:
        rc = run_01()
    finally:
        try:
            r.stop()
        except Exception:
            pass
    sys.exit(1 if rc else 0)
