#!/usr/bin/env python3
"""R7 closure — incremental refresh, refresh cancellation, large-directory
refresh resource governance and retry recovery on the real Desktop app."""
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import r7lib as r  # noqa: E402
import r7prod as P  # noqa: E402
import r7scope as q  # noqa: E402

HOME = e.LAB / "lab/home"
PREFIX = "w0.0.0.0.0.1."


def rss_mb(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    try:
        return round(int(out) / 1024.0, 1)
    except ValueError:
        return 0.0


def texts():
    return " ".join(e.texts_main())


def metric_value(label):
    ts = e.texts_main()
    for i, v in enumerate(ts):
        if v.strip() == label and i + 1 < len(ts):
            return ts[i + 1].strip().replace(",", "")
    return None


def write_file(path: Path, size: int, byte: int = 0x41):
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "wb") as f:
        chunk = bytes([byte]) * (64 * 1024)
        left = size
        while left > 0:
            n = min(left, len(chunk))
            f.write(chunk[:n])
            left -= n


def build_small(root: Path):
    shutil.rmtree(root, ignore_errors=True)
    root.mkdir(parents=True)
    (root / "d1").mkdir()
    (root / "d2").mkdir()
    write_file(root / "d1/old-big.bin", 2 * 1024 * 1024, 0x11)
    write_file(root / "d1/a.bin", 512 * 1024, 0x12)
    write_file(root / "d1/b.bin", 512 * 1024, 0x13)
    write_file(root / "d1/c.bin", 512 * 1024, 0x14)
    write_file(root / "d2/d.bin", 512 * 1024, 0x15)
    return root


def build_big(root: Path):
    if root.exists():
        shutil.rmtree(root, ignore_errors=True)
    root.mkdir(parents=True)
    dirs = 300
    per = 800
    for di in range(dirs):
        d = root / f"d{di:03d}"
        d.mkdir()
        for j in range(per):
            (d / f"f{j:04d}.dat").write_bytes(b"s" * 16)
    write_file(root / "big-recorded.bin", 512 * 1024, 0x21)
    return dirs, per


def wait_notice(substr, timeout=60):
    e.wait(lambda: substr in texts(), timeout=timeout, interval=0.1, desc=f"notice {substr}")


def start_button(substr):
    b = e.wait(
        lambda: next(
            (
                x
                for x in q.main_buttons()
                if substr in (x.get("title") or "") and x.get("enabled", True)
            ),
            None,
        ),
        timeout=10,
        interval=0.2,
        desc=f"button {substr}",
    )
    h.click_el(b, 0.05)
    return b


def sample_rss_thread(pid, stop_flag, out):
    while not stop_flag.is_set():
        out.append(rss_mb(pid))
        time.sleep(0.05)


def run_01():
    mode = os.environ.get("R7_MODE", "debug")
    sc = e.Scenario(f"R7-REFRESH-{mode.upper()}", "Incremental scope refresh, cancel/no-partial-commit/retry, disk node refresh cancel, large-directory refresh memory")
    e.assert_test_isolation()
    prod_before = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    small = e.LAB / "lab/perf/refresh-small"
    big = e.LAB / "lab/perf/refresh-big"
    for p in (small, big):
        shutil.rmtree(p, ignore_errors=True)
    build_small(small)
    r.stop()
    r.clean_test_artifacts(HOME)
    r.clean_test_artifacts(r.REAL_HOME)
    pid = r.launch(HOME)
    r.ensure_focus()
    try:
        # ---------- A. Functional incremental refresh (small dataset) ----------
        q.goto("disk")
        q.set_scope_directories([small], kind="disk")
        q.scan_disk_path(small, timeout=120)
        rec0 = metric_value("快照记录文件")
        sc.check("A1: initial disk scan records large files in snapshot", rec0 is not None and int(rec0) == 5, f"recorded={rec0}")
        # Mutate: add new-big + new-small, resize a, delete c and old-big, move d into new d3.
        write_file(small / "d1/new-big.bin", 2 * 1024 * 1024, 0x31)
        write_file(small / "d1/new-small.bin", 512 * 1024, 0x32)
        write_file(small / "d1/new-extra.bin", 512 * 1024, 0x34)
        write_file(small / "d1/a.bin", 600 * 1024, 0x33)
        (small / "d1/c.bin").unlink()
        (small / "d1/old-big.bin").unlink()
        (small / "d3").mkdir(exist_ok=True)
        shutil.move(str(small / "d2/d.bin"), str(small / "d3/moved.bin"))
        time.sleep(0.3)
        start_button("增量刷新快照")
        wait_notice("快照已增量刷新", timeout=30)
        nt = texts()
        sc.check(
            "A2: incremental refresh reports exact added/updated/removed counts and version bump",
            "新增 4" in nt and "更新 1" in nt and "移除 3" in nt and "版本 2" in nt,
            " | ".join(v for v in e.texts_main() if "快照已增量刷新" in v)[:220],
        )
        sc.check("A3: incremental refresh discloses baseline totals semantics", "基准扫描总量保持不变" in nt, "")
        rec1 = metric_value("快照记录文件")
        sc.check("A4: recorded-file metric updated from 5 to 6", rec1 is not None and int(rec1) == 6, f"{rec0}->{rec1}")
        sc.check("A5: coverage card shows baseline-totals notice after incremental refresh", "总量统计保留基准扫描口径" in h.ax_blob(), "")
        sc.check("A6: scan totals remain on baseline basis (file count unchanged in coverage)", metric_value("已检查文件") is not None and metric_value("已检查文件") == "5", f"files_checked={metric_value('已检查文件')}")
        # Derived page large reuses updated snapshot: old-big gone, new-big listed.
        q.goto("large")
        q.set_scope_directories([small], kind="large")
        q.set_large_threshold(1)
        start_button("开始扫描")
        wait_notice("复用扫描快照", timeout=30)
        time.sleep(0.8)
        has_new = u.has_text(e.pid(), "new-big.bin")
        has_old = u.has_text(e.pid(), "old-big.bin")
        sc.check("A7: large view reuses refreshed snapshot and reflects added/removed files", has_new and not has_old, f"new_big={has_new} old_big={has_old}")

        # ---------- B. Large-directory incremental refresh cancel + memory ----------
        dirs, per = build_big(big)
        q.goto("disk")
        q.set_scope_directories([big], kind="disk")
        t_scan = time.time()
        q.scan_disk_path(big, timeout=240)
        big_scan_s = time.time() - t_scan
        base_checked = metric_value("已检查文件")
        base_recorded = metric_value("快照记录文件")
        sc.check(
            "B0: big dataset baseline shows 240001 checked and 1 recorded file",
            base_checked == "240001" and base_recorded == "1",
            f"checked={base_checked} recorded={base_recorded}",
        )
        # Touch every directory so the refresh must enumerate all 240k entries.
        for di in range(dirs):
            (big / f"d{di:03d}" / "marker.tmp").write_bytes(b"m")
        time.sleep(0.4)
        pid_now = e.pid()
        base_rss = rss_mb(pid_now)
        samples = []
        stop_flag = threading.Event()
        th = threading.Thread(target=sample_rss_thread, args=(pid_now, stop_flag, samples), daemon=True)
        th.start()
        start_button("增量刷新快照")
        pressed = False
        t_cancel = None
        deadline = time.time() + 30
        while time.time() < deadline:
            if u.press_text(pid_now, "取消增量刷新"):
                pressed = True
                t_cancel = time.time()
                break
            if u.has_text(pid_now, "快照已增量刷新"):
                break
            time.sleep(0.01)
        settled = False
        cancel_ms = None
        if pressed:
            deadline = time.time() + 10
            while time.time() < deadline:
                if u.has_text(pid_now, "刷新已取消") and not u.has_text(pid_now, "取消增量刷新"):
                    settled = True
                    cancel_ms = (time.time() - t_cancel) * 1000.0
                    break
                time.sleep(0.02)
        stop_flag.set()
        th.join(timeout=1)
        peak_rss = max(samples + [base_rss])
        delta_rss = peak_rss - base_rss
        sc.check("B1: large-directory incremental refresh cancel control observed and pressed", pressed, f"pressed={pressed} scan={big_scan_s:.1f}s")
        sc.check("B2: refresh cancellation settles promptly with explicit cancelled notice", settled and cancel_ms is not None and cancel_ms <= 3000, f"cancel={cancel_ms if cancel_ms is None else round(cancel_ms, 1)}ms settled={settled}")
        bt = texts()
        sc.check(
            "B3: cancelled refresh keeps previous snapshot readable (baseline counts unchanged, no commit notice)",
            metric_value("已检查文件") == base_checked
            and metric_value("快照记录文件") == base_recorded
            and "刷新已取消，已保留原有快照" in bt
            and not any("快照已增量刷新" in v for v in e.texts_main()),
            f"checked={metric_value('已检查文件')}/{base_checked} recorded={metric_value('快照记录文件')}/{base_recorded} notice={[v for v in e.texts_main() if '刷新' in v][:3]}",
        )
        sc.check("B4: large-directory refresh main-process RSS growth bounded (<= 300 MiB)", delta_rss <= 300, f"base={base_rss} peak={peak_rss} delta={delta_rss} samples={len(samples)}")
        # Retry after cancel succeeds and commits.
        start_button("增量刷新快照")
        wait_notice("快照已增量刷新", timeout=60)
        rt = texts()
        sc.check("B5: refresh can be re-initiated after cancel and commits successfully", "快照已增量刷新" in rt and "版本 2" in rt, " | ".join(v for v in e.texts_main() if "快照已增量刷新" in v)[:200])
        # ---------- C. Disk node refresh cancel + recovery ----------
        start_button("刷新当前目录")
        pressed2 = False
        t_cancel2 = None
        deadline = time.time() + 30
        while time.time() < deadline:
            if u.press_text(pid_now, "取消刷新"):
                pressed2 = True
                t_cancel2 = time.time()
                break
            if u.has_text(pid_now, "刷新当前目录") and not u.has_text(pid_now, "取消刷新"):
                # refresh may already have finished (very fast); brief settle wait
                time.sleep(0.2)
                if u.has_text(pid_now, "刷新当前目录") and not u.has_text(pid_now, "取消刷新"):
                    break
            time.sleep(0.01)
        settled2 = False
        cancel2_ms = None
        if pressed2:
            deadline = time.time() + 10
            while time.time() < deadline:
                if u.has_text(pid_now, "刷新已取消") and not u.has_text(pid_now, "取消刷新"):
                    settled2 = True
                    cancel2_ms = (time.time() - t_cancel2) * 1000.0
                    break
                time.sleep(0.02)
        sc.check("C1: disk node refresh cancellation observed and reported", pressed2 and settled2 and cancel2_ms is not None and cancel2_ms <= 3000, f"pressed={pressed2} settled={settled2} ms={cancel2_ms if cancel2_ms is None else round(cancel2_ms, 1)}")
        # Retry node refresh and ensure it finishes with contents intact.
        start_button("刷新当前目录")
        time.sleep(0.4)
        e.wait(lambda: not u.has_text(pid_now, "取消刷新") and u.has_text(pid_now, "刷新当前目录"), timeout=60, interval=0.2, desc="node refresh finished")
        time.sleep(0.5)
        c2txt = texts()
        sc.check(
            "C2: disk node refresh succeeds after cancel and node remains browsable",
            "磁盘占用" in c2txt
            and u.has_text(pid_now, "刷新当前目录")
            and not u.has_text(pid_now, "刷新已取消")
            and not u.has_text(pid_now, "刷新失败"),
            " | ".join(v for v in e.texts_main() if "刷新" in v or "磁盘" in v)[:200],
        )
        sc.note("refresh_metrics", {"big_scan_s": round(big_scan_s, 2), "base_rss_mb": base_rss, "peak_rss_mb": peak_rss, "delta_rss_mb": round(delta_rss, 1), "cancel_ms": None if cancel_ms is None else round(cancel_ms, 1), "node_cancel_ms": None if cancel2_ms is None else round(cancel2_ms, 1)})
    finally:
        try:
            r.stop()
        except Exception:  # noqa: BLE001
            pass
        for p in (small, big):
            shutil.rmtree(p, ignore_errors=True)
    prod_after = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    sc.check("production app data untouched during refresh acceptance", not P.diff_sentinel(prod_before, prod_after), str(P.diff_sentinel(prod_before, prod_after)[:3]))
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
