#!/usr/bin/env python3
"""Desktop performance measurements (3 samples each) with peak RSS sampling."""
import json
import os
import re
import signal
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import s_r4 as R4  # noqa: E402
import s_r5_disk as D  # noqa: E402
import s_r5_large as L  # noqa: E402
import s_r5_dupes as DUP  # noqa: E402

HOME = e.LAB / "lab/home"
TREE = e.LAB / "lab/scan/tree"
CANCEL_TREE = e.LAB / "lab/scan/cancel-tree"
LARGE = e.LAB / "lab/scan/large"
DUPES = e.LAB / "lab/scan/dupes"
DOCS = e.LAB / "lab/home/Documents"


def rss_mb(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    try:
        return int(out) / 1024.0
    except ValueError:
        return 0.0


class Measure:
    def __init__(self, label):
        self.label = label
        self.samples = []
        self.stop = False
        self.thread = None
        self.rss_before = rss_mb(e.pid())

    def _sample(self, pid):
        while not self.stop:
            self.samples.append(rss_mb(pid))
            time.sleep(0.04)

    def __enter__(self):
        self.t0 = time.time()
        self.thread = threading.Thread(target=self._sample, args=(e.pid(),), daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *a):
        self.wall_ms = (time.time() - self.t0) * 1000.0
        self.stop = True
        if self.thread:
            self.thread.join(timeout=1)
        self.rss_peak = max(self.samples + [self.rss_before])
        self.rss_after = rss_mb(e.pid())
        return False

    def result(self):
        return {"wall_ms": round(self.wall_ms, 1), "rss_before_mb": round(self.rss_before, 1), "rss_peak_mb": round(self.rss_peak, 1), "rss_after_mb": round(self.rss_after, 1)}


def stats(rows):
    vals = sorted(r["wall_ms"] for r in rows)
    peaks = [r["rss_peak_mb"] for r in rows]
    return {
        "n": len(vals),
        "min_ms": round(min(vals), 1),
        "median_ms": round(statistics.median(vals), 1),
        "mean_ms": round(statistics.mean(vals), 1),
        "max_ms": round(max(vals), 1),
        "peak_rss_mb": round(max(peaks), 1),
        "rss_before_mb": rows[0]["rss_before_mb"],
        "rss_after_mb": rows[-1]["rss_after_mb"],
        "samples": rows,
    }


def launch_ready(timeout=40):
    env = dict(os.environ)
    env["HOME"] = str(HOME)
    env["TMPDIR"] = str(e.LAB / "lab/tmp")
    logf = open(e.EVID / "perf-app.log", "a")
    proc = subprocess.Popen([str(e.BIN)], env=env, stdout=logf, stderr=subprocess.STDOUT, cwd=str(e.ROOT), start_new_session=True)
    e.PID_FILE.write_text(str(proc.pid))
    end = time.time() + timeout
    while time.time() < end:
        try:
            els = u.parse_dump(proc.pid, 8, timeout=15)
            if any((x.get("title") or "") in ("清理中心", "Cleanup Center") and x["role"] == "AXLink" for x in els):
                return proc.pid
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.15)
    raise RuntimeError("app did not become ready")


def cold_start_measure():
    rows = []
    for i in range(3):
        try:
            os.kill(e.current_pid(), signal.SIGTERM)
            time.sleep(1.0)
        except Exception:  # noqa: BLE001
            pass
        t0 = time.time()
        pid = launch_ready()
        ms = (time.time() - t0) * 1000.0
        rows.append({"wall_ms": round(ms, 1), "rss_before_mb": 0, "rss_peak_mb": round(rss_mb(pid), 1), "rss_after_mb": round(rss_mb(pid), 1)})
        time.sleep(0.5)
    return rows


def run_01():
    mode = os.environ.get("R3_PERF_MODE", "debug")
    sc = e.Scenario(f"PERF-{mode.upper()}", f"Desktop performance measurements ({mode}) with 3 samples and peak RSS")
    results = {"mode": mode, "binary_sha256": e.sha256_file(e.BIN), "scale": {}}
    # cold start (app currently running; restart 3x)
    cold = cold_start_measure()
    results["cold_start"] = {"n": len(cold), "min_ms": min(r["wall_ms"] for r in cold), "median_ms": statistics.median(r["wall_ms"] for r in cold), "mean_ms": round(statistics.mean(r["wall_ms"] for r in cold), 1), "max_ms": max(r["wall_ms"] for r in cold), "peak_rss_mb": max(r["rss_peak_mb"] for r in cold), "samples": cold}
    sc.check("cold start measured 3 times", len(cold) == 3, f"median={results['cold_start']['median_ms']}ms")
    # Apps: initial discovery + 3 refreshes
    e.nav_cleanup(); time.sleep(0.5)
    e.press_nav("应用"); e.press_nav("软件卸载")
    rows = []
    with Measure("apps initial") as m:
        h.wait_apps_loaded(120)
    rows.append(m.result())
    for _ in range(3):
        with Measure("apps refresh") as m:
            btn = h.wait_button("刷新应用列表", timeout=10)
            h.click_el(btn, 0.2)
            e.wait(lambda: any(x["role"] == "AXButton" and "刷新应用列表" in (x.get("title") or "") and "en=1" in x["raw"] for x in e.dump()), timeout=120, interval=0.3, desc="apps refresh idle")
        rows.append(m.result())
    results["apps_initial_and_refresh"] = stats(rows)
    results["scale"]["apps_rows"] = len([x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and " · /" in (x.get("title") or "")])
    sc.check("apps discovery/refresh measured 4 samples", len(rows) == 4, f"median={results['apps_initial_and_refresh']['median_ms']}ms")
    # Smart scan x3
    R4.goto_smart()
    rows = []
    for i in range(3):
        with Measure("smart scan") as m:
            R4.smart_scan()
        rows.append(m.result())
    results["smart_scan"] = stats(rows)
    results["scale"]["smart_default_count"] = R4.smart_default_count()
    sc.check("smart scan measured 3 times", len(rows) == 3, f"median={results['smart_scan']['median_ms']}ms")
    # Disk: scan cancel-tree full x3 (30k files) + cancel response x3
    D.goto_disk()
    rows = []
    for i in range(3):
        with Measure("disk scan 30k") as m:
            D.scan_path(CANCEL_TREE, timeout=120)
        rows.append(m.result())
    results["disk_scan_30k_files"] = stats(rows)
    # cancel response: add extra dense entries so the debug scan stays
    # cancellable long enough for an AX click, measure until cancelled state appears
    cancel_extra = CANCEL_TREE / "perf-cancel-extra"
    if cancel_extra.exists():
        import shutil as _sh
        _sh.rmtree(cancel_extra, ignore_errors=True)
    for i in range(240):
        d = cancel_extra / f"d{i:03d}"
        d.mkdir(parents=True, exist_ok=True)
        for j in range(300):
            (d / f"f{j}.bin").write_bytes(b"p" * 32)
    cancel_rows = []
    for i in range(3):
        fld = D.open_picker_if_needed()
        h.click_el(fld, 0.1)
        e.fill_focused(str(CANCEL_TREE))
        time.sleep(0.2)
        btn = h.wait_button("扫描此路径", exact=True, timeout=8)
        with Measure("disk cancel") as m:
            h.click_el(btn, 0.05)
            e.wait(lambda: "正在扫描" in " ".join(e.texts_main()), timeout=8, interval=0.05, desc="scan started")
            t_click = time.time()
            cancel = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "取消扫描"), None), timeout=5, interval=0.04, desc="cancel btn")
            h.click_el(cancel, 0.02)
            e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=30, interval=0.05, desc="cancelled")
            cancel_latency = (time.time() - t_click) * 1000.0
        r = m.result(); r["cancel_click_to_done_ms"] = round(cancel_latency, 1); cancel_rows.append(r)
        time.sleep(0.4)
    import shutil as _sh
    _sh.rmtree(cancel_extra, ignore_errors=True)
    results["disk_cancel_30k_files"] = stats(cancel_rows)
    sc.check("disk scan and cancellation measured", len(rows) == 3 and len(cancel_rows) == 3, f"full_median={results['disk_scan_30k_files']['median_ms']}ms cancel_median={statistics.median(r['cancel_click_to_done_ms'] for r in cancel_rows)}ms")
    # Large scan x3
    L.goto_large()
    if str(LARGE) not in h.ax_blob():
        fld = L.find_field("输入要扫描的目录路径")
        h.click_el(fld, 0.2)
        e.fill_focused(str(LARGE))
        time.sleep(0.3)
        h.click_el(h.wait_button("添加路径", exact=True), 0.5)
    L.set_threshold(1)
    rows = []
    for i in range(3):
        with Measure("large scan") as m:
            L.start_large_scan()
        rows.append(m.result())
    results["large_scan"] = stats(rows)
    results["scale"]["large_items"] = len(L.rows())
    sc.check("large scan measured 3 times", len(rows) == 3, f"median={results['large_scan']['median_ms']}ms items={len(L.rows())}")
    # Dupes scan x3
    DUP.goto_dupes()
    DUP.add_root(DUPES)
    DUP.add_root(DOCS)
    DUP.set_min_mb(0)
    rows = []
    for i in range(3):
        with Measure("dupes scan") as m:
            DUP.start_scan()
        rows.append(m.result())
    results["duplicate_scan"] = stats(rows)
    results["scale"]["dupes_groups"] = DUP.summary()[1]
    sc.check("duplicate scan measured 3 times", len(rows) == 3, f"median={results['duplicate_scan']['median_ms']}ms groups={DUP.summary()[1]}")
    # save
    out = e.EVID / f"desktop-perf-{mode}.json"
    out.write_text(json.dumps(results, ensure_ascii=False, indent=2))
    e.record_json(sc.sid, "perf-result", results)
    sc.note("summary", {k: {kk: vv for kk, vv in v.items() if kk != "samples"} for k, v in results.items() if isinstance(v, dict) and "median_ms" in v})
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
