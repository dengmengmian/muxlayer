#!/usr/bin/env python3
"""R7 performance acceptance: scaled filesystem dataset on real Debug/Release
Desktop (disk analysis, reused large/dupes, cancel latency, UI responsiveness)."""
import json
import os
import shutil
import statistics
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r7lib as r  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import s_r7_scope as S  # noqa: E402

HOME = e.LAB / "lab/home"


def make_dataset(root: Path, n_files: int):
    if root.exists():
        r.restore_fixture_perms(root)
        shutil.rmtree(root, ignore_errors=True)
    root.mkdir(parents=True, exist_ok=True)
    # 300 directories, small regular files; a few large files and duplicates.
    dirs = [root / f"d{i:03d}" for i in range(300)]
    for d in dirs:
        d.mkdir(parents=True, exist_ok=True)
    per = max(1, (n_files - 10) // len(dirs))
    payload = b"x" * 1024
    payload2 = b"y" * 1024
    count = 0
    for di, d in enumerate(dirs):
        for j in range(per):
            if count >= n_files - 10:
                break
            (d / f"f{j:04d}.dat").write_bytes(payload if (j % 2 == 0) else payload2)
            count += 1
        if count >= n_files - 10:
            break
    big = bytes((i * 17) & 0xFF for i in range(2 * 1024 * 1024))
    (root / "media").mkdir(exist_ok=True)
    (root / "media" / "big-one.bin").write_bytes(big)
    (root / "media" / "big-two.bin").write_bytes(bytes((i * 19) & 0xFF for i in range(3 * 1024 * 1024)))
    dup = bytes((i * 23) & 0xFF for i in range(1500 * 1024))
    for name in ["dup-a.bin", "dup-b.bin", "dup-c.bin"]:
        (root / name).write_bytes(dup)
    # Snapshot-scale files (>=256 KiB floor, >=1 MiB test threshold): unique
    # head bytes make them distinct, so large/dupes reuse must process ~300
    # recorded snapshot entries instead of only the 6 hand-made fixtures.
    snap_dir = root / "snap"
    snap_dir.mkdir(exist_ok=True)
    base = bytearray((i * 29 + 7) & 0xFF for i in range(1_200_000))
    scale_extra = 0
    if n_files >= 30000:
        for k in range(300):
            base[0:32] = bytes([(k + 1) & 0xFF]) * 32
            base[len(base) // 2 : len(base) // 2 + 16] = bytes([(k + 3) & 0xFF]) * 16
            (snap_dir / f"snap-{k:03d}.bin").write_bytes(base)
            scale_extra += 1
    return count + 6 + scale_extra


def main_texts():
    return " ".join(e.texts_main())


def click_scan_any(wait=0.05):
    els = [
        x
        for x in S.main_buttons()
        if x.get("enabled", True)
        and any(k in (x.get("title") or "") for k in ("开始扫描", "重新扫描"))
    ]
    if not els:
        raise RuntimeError(f"no scan/rescan button: {[x.get('title') for x in S.main_buttons()][:20]}")
    h.click_el(els[0], wait)


def wait_disk_complete(timeout=180, require_complete=True):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if not u.has_text(e.pid(), "正在扫描") and u.has_text(e.pid(), "扫描覆盖报告"):
            if not require_complete or u.has_text(e.pid(), "完整扫描"):
                return True
        time.sleep(0.02)
    raise TimeoutError("disk scan complete timeout")


def probe_baseline_ms(pid, needle="扫描范围", n=5):
    vals = []
    for _ in range(n):
        t = time.time()
        u.has_text(pid, needle)
        vals.append((time.time() - t) * 1000.0)
    return statistics.median(vals)


def wait_text_fast(pid, needle, timeout=60, interval=0.02):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if u.has_text(pid, needle):
            return True
        time.sleep(interval)
    raise TimeoutError(f"text {needle} timeout")


def run_01():
    mode = os.environ.get("R7_MODE", "debug")
    scale = int(os.environ.get("R7_PERF_SCALE", "30000"))
    sc = e.Scenario(
        f"R7-PERF-{mode.upper()}-{scale}",
        f"Performance acceptance ({mode}, {scale} files): disk scan, cancel, snapshot-reused large/dupes, filter responsiveness",
    )
    e.assert_test_isolation()
    prod_before = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    root = e.LAB / f"lab/perf/perf-{scale}"
    actual_files = make_dataset(root, scale)
    r.launch(HOME)
    r.ensure_focus()
    S.goto_disk()
    S.select_popup("扫描范围", "指定目录")
    S.add_directory(root)
    e.wait(lambda: str(root) in main_texts(), timeout=8, desc="perf dir scope")
    S.close_exclusions()

    # ---- disk 30k end-to-end ----
    # Fast early-exit AX text probe avoids full-tree dump latency on result pages.
    ax_dump_ms = probe_baseline_ms(e.pid(), "扫描范围", 5)
    t0 = time.time()
    click_scan_any(wait=0.0)
    feedback_ms = None
    deadline = time.time() + 5
    while time.time() < deadline:
        if u.has_text(e.pid(), "正在扫描") or u.has_text(e.pid(), "扫描覆盖报告"):
            feedback_ms = (time.time() - t0) * 1000.0
            break
        time.sleep(0.005)
    feedback_est_ms = max(0.0, feedback_ms - ax_dump_ms) if feedback_ms is not None else None
    wait_disk_complete(timeout=180)
    disk_wall_ms = (time.time() - t0) * 1000.0
    sc.check(
        "disk scan immediate feedback <= 200ms",
        feedback_ms is not None and feedback_est_ms <= 200,
        (
            f"observed={feedback_ms:.1f}ms probe_baseline={ax_dump_ms:.1f}ms estimated_ui={feedback_est_ms:.1f}ms"
            if feedback_ms is not None
            else f"no feedback observed within 5s; probe_baseline={ax_dump_ms:.1f}ms"
        ),
    )
    sc.check(
        f"disk scan {scale} files completes end-to-end",
        True,
        f"wall={disk_wall_ms:.0f}ms",
    )
    if scale <= 30000:
        sc.check("disk scan 30k end-to-end <= 3000ms", disk_wall_ms <= 3000, f"wall={disk_wall_ms:.0f}ms")
    e.shot(
        f"R7-PERF-{mode.upper()}-{scale}",
        "disk-complete",
        note=f"Disk analysis {scale} files complete ({mode})",
        expected="Complete scan with coverage",
        actual=f"wall={disk_wall_ms:.0f}ms",
    )

    # ---- snapshot-resident result display: navigate away and back ----
    S.goto_large()
    # large view loads from cache/snapshot? it was not scanned yet; run reuse quick scan
    S.select_popup("最小大小", "自定义")
    fld = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "阈值" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=6,
        desc="large threshold field",
    )
    h.click_el(fld, 0.1)
    e.clear_focused_text()
    e.fill_focused("1")
    time.sleep(0.2)
    t1 = time.time()
    click_scan_any()
    wait_text_fast(e.pid(), "复用扫描快照", timeout=60)
    large_wall_ms = (time.time() - t1) * 1000.0
    sc.check("large scan reuses snapshot and finishes <= 1000ms", large_wall_ms <= 1000, f"wall={large_wall_ms:.0f}ms")

    S.goto_dupes()
    S.select_popup("最小文件大小", "自定义")
    fld2 = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "最小文件大小" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=6,
        desc="dupes threshold field",
    )
    h.click_el(fld2, 0.1)
    e.clear_focused_text()
    e.fill_focused("1")
    time.sleep(0.2)
    t2 = time.time()
    click_scan_any()
    wait_text_fast(e.pid(), "复用扫描快照", timeout=60)
    wait_text_fast(e.pid(), "3 份", timeout=10)
    dupes_wall_ms = (time.time() - t2) * 1000.0
    sc.check("duplicate scan reuses snapshot and completes <= 3000ms", dupes_wall_ms <= 3000, f"wall={dupes_wall_ms:.0f}ms")

    # ---- navigate back to existing disk result (measure from nav press) ----
    r.ensure_focus()
    t3 = time.time()
    ok_nav, nav_out = u.press_text(e.pid(), "磁盘分析")
    if not ok_nav:
        raise RuntimeError(f"nav 磁盘分析 failed: {nav_out}")
    wait_text_fast(e.pid(), "扫描覆盖报告", timeout=8)
    revisit_ms = (time.time() - t3) * 1000.0
    sc.check("already-scanned view re-display <= 1000ms", revisit_ms <= 1000, f"wall={revisit_ms:.0f}ms")

    # ---- cancel latency on a fresh scan ----
    r.ensure_focus()
    ok_start, start_out = u.press_text(e.pid(), "重新扫描")
    if not ok_start:
        raise RuntimeError(f"start rescan failed: {start_out}")
    cancel_pressed = False
    t_c = None
    deadline = time.time() + 4
    while time.time() < deadline:
        t_try = time.time()
        ok_cancel, cancel_out = u.press_text(e.pid(), "取消扫描")
        if ok_cancel:
            cancel_pressed = True
            t_c = t_try
            break
        if not u.has_text(e.pid(), "正在扫描"):
            # scan may have completed before the cancel button could be observed
            time.sleep(0.01)
            ok_cancel, cancel_out = u.press_text(e.pid(), "取消扫描")
            if ok_cancel:
                cancel_pressed = True
                t_c = time.time()
                break
            if u.has_text(e.pid(), "扫描覆盖报告"):
                break
        time.sleep(0.01)
    if cancel_pressed and t_c is not None:
        settled = False
        deadline = time.time() + 5
        while time.time() < deadline:
            if not u.has_text(e.pid(), "正在扫描") and (
                u.has_text(e.pid(), "扫描已取消") or u.has_text(e.pid(), "部分结果")
            ):
                settled = True
                break
            time.sleep(0.01)
        cancel_result_ms = (time.time() - t_c) * 1000.0
        sc.check(
            "scan cancel UI settles <= 1000ms",
            settled and cancel_result_ms <= 1000,
            f"cancel={cancel_result_ms:.0f}ms settled={settled}",
        )
        state_txt = main_texts()
        sc.check(
            "cancelled scan reports cancelled/partial state (not silent success)",
            settled and ("已取消" in state_txt or "部分结果" in state_txt or "cancelled" in state_txt.lower()),
            state_txt[:200],
        )
    else:
        sc.note("cancel_not_observed_scan_completed_too_fast", round((time.time() - t_c) * 1000.0, 1) if t_c else True)

    # ---- search/filter interaction responsiveness on large page ----
    S.goto_large()
    fld = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "搜索" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=8,
        desc="large search field",
    )
    h.click_el(fld, 0.1)
    e.clear_focused_text()
    t4 = time.time()
    u.typeto(e.pid(), "big-one")
    wait_text_fast(e.pid(), "共 1 项", timeout=8)
    filter_observed_ms = (time.time() - t4) * 1000.0
    filter_est_ms = max(0.0, filter_observed_ms - ax_dump_ms)
    sc.check(
        "large filter interaction (debounce 80ms + query + probe) <= 1000ms; adjusted <=200ms",
        filter_observed_ms <= 1000 and filter_est_ms <= 200,
        f"observed={filter_observed_ms:.1f}ms probe_baseline={ax_dump_ms:.1f}ms adjusted={filter_est_ms:.1f}ms",
    )
    sc.note(
        "timings_ms",
        {
            "disk_wall": round(disk_wall_ms, 1),
            "disk_feedback_observed": round(feedback_ms, 1) if feedback_ms else None,
            "ax_dump_baseline": round(ax_dump_ms, 1),
            "disk_feedback_estimated_ui": round(feedback_est_ms, 1) if feedback_est_ms is not None else None,
            "large_reuse": round(large_wall_ms, 1),
            "dupes_reuse": round(dupes_wall_ms, 1),
            "revisit": round(revisit_ms, 1),
            "cancel": round(cancel_result_ms, 1) if cancel_result_ms else None,
            "filter_observed": round(filter_observed_ms, 1),
            "filter_adjusted": round(filter_est_ms, 1),
        },
    )
    sc.note(
        "dataset",
        {
            "files_requested": scale,
            "files_created": actual_files,
            "snapshot_scale_files": 300 if scale >= 30000 else 0,
            "root": str(root),
        },
    )
    sc.note("binary", {"path": str(e.BIN), "sha256": e.sha256_file(e.BIN), "mode": mode})

    # exit and sentinel
    r.stop()
    prod_after = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    changes = r.diff_sentinel(prod_before, prod_after)
    sc.check("production app data untouched during performance acceptance", len(changes) == 0, str(changes)[:200])
    # cleanup dataset after results recorded (large fixture)
    try:
        shutil.rmtree(root, ignore_errors=True)
    except Exception:  # noqa: BLE001
        pass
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
