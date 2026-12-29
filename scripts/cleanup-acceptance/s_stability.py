#!/usr/bin/env python3
"""Short-cycle stability and resource release checks (no fixed 30-minute run; deferred by user)."""
import os
import re
import shutil
import signal
import subprocess
import sys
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
CANCEL_TREE = e.LAB / "lab/scan/cancel-tree"
LARGE = e.LAB / "lab/scan/large"


def rss_mb(pid):
    out = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    try:
        return round(int(out) / 1024.0, 1)
    except ValueError:
        return 0.0


def fd_count(pid):
    out = subprocess.run(["lsof", "-p", str(pid)], capture_output=True, text=True).stdout
    return max(0, len(out.splitlines()) - 1)


def app_children(pid):
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,command="], capture_output=True, text=True).stdout
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3 and int(parts[1]) == pid:
            rows.append(parts[2])
    return rows


def sfltool_hits():
    out = subprocess.run(["ps", "-axo", "command"], capture_output=True, text=True).stdout
    return [l for l in out.splitlines() if re.search(r"(^|/)sfltool(\s|$)", l.lower()) and "s_stability" not in l]


def relaunch(log_name="app-stability.log"):
    try:
        os.kill(e.current_pid(), signal.SIGTERM)
        time.sleep(1.0)
    except Exception:  # noqa: BLE001
        pass
    env = dict(os.environ)
    env["HOME"] = str(HOME)
    env["TMPDIR"] = str(e.LAB / "lab/tmp")
    logf = open(e.EVID / log_name, "a")
    proc = subprocess.Popen([str(e.BIN)], env=env, stdout=logf, stderr=subprocess.STDOUT, cwd=str(e.ROOT), start_new_session=True)
    e.PID_FILE.write_text(str(proc.pid))
    end = time.time() + 40
    while time.time() < end:
        try:
            els = u.parse_dump(proc.pid, 8, timeout=15)
            if any((x.get("title") or "") in ("清理中心", "Cleanup Center") and x["role"] == "AXLink" for x in els):
                return proc.pid
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.25)
    raise RuntimeError("relaunch failed")


def make_heavy(root, dirs=60, files=10000):
    heavy = root / "stability-dense"
    shutil.rmtree(heavy, ignore_errors=True)
    heavy.mkdir(parents=True, exist_ok=True)
    for i in range(dirs):
        d = heavy / f"d{i:03d}"
        d.mkdir(exist_ok=True)
        for j in range(files):
            (d / f"f{j}.bin").write_bytes(b"s" * 32)
    return heavy


def cancel_scan_once():
    fld = D.open_picker_if_needed()
    h.click_el(fld, 0.1)
    e.fill_focused(str(CANCEL_TREE))
    time.sleep(0.2)
    btn = h.wait_button("扫描此路径", exact=True, timeout=8)
    h.click_el(btn, 0.03)
    e.wait(lambda: "正在扫描" in " ".join(e.texts_main()), timeout=8, interval=0.03, desc="scan started")
    cancel = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "取消扫描"), None), timeout=5, interval=0.03, desc="cancel btn")
    t0 = time.time()
    h.click_el(cancel, 0.0)
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=30, interval=0.04, desc="scan cancelled")
    return (time.time() - t0) * 1000.0


def run_01():
    sc = e.Scenario("STAB-01", "Short-cycle stability: repeated scans, cancellations, rapid page switches, quit during scan, resource release")
    pid = e.current_pid()
    base_rss = rss_mb(pid)
    base_fd = fd_count(pid)
    sc.note("baseline", {"rss_mb": base_rss, "fds": base_fd})
    # Repeated smart scans x5
    e.nav_cleanup(); time.sleep(0.6)
    R4.goto_smart()
    smart_times = []
    for i in range(5):
        t0 = time.time()
        R4.smart_scan()
        smart_times.append((time.time() - t0) * 1000.0)
        sc.check(f"smart scan cycle {i+1}/5 completed with stable results", R4.smart_selected_count() is not None, f"selected={R4.smart_selected_count()}")
    # Repeated disk scans (cancel-tree full) x3
    D.goto_disk()
    disk_times = []
    for i in range(3):
        t0 = time.time()
        D.scan_path(CANCEL_TREE, timeout=120)
        disk_times.append((time.time() - t0) * 1000.0)
        sc.check(f"disk 30k scan cycle {i+1}/3 completed", "扫描完成" in " ".join(e.texts_main()), "")
    # Repeated large scans x3
    L.goto_large()
    if str(LARGE) not in h.ax_blob():
        fld = L.find_field("输入要扫描的目录路径")
        h.click_el(fld, 0.2); e.fill_focused(str(LARGE)); time.sleep(0.3); h.click_el(h.wait_button("添加路径", exact=True), 0.5)
    L.set_threshold(1)
    large_times = []
    for i in range(3):
        t0 = time.time()
        L.start_large_scan()
        large_times.append((time.time() - t0) * 1000.0)
        sc.check(f"large scan cycle {i+1}/3 completed", len(L.rows()) >= 1, f"rows={len(L.rows())}")
    # Repeated dupes scans x3
    DUP.goto_dupes()
    DUP.add_root(e.LAB / "lab/scan/dupes")
    DUP.add_root(e.LAB / "lab/home/Documents")
    DUP.set_min_mb(0)
    dupes_times = []
    for i in range(3):
        t0 = time.time()
        DUP.start_scan()
        dupes_times.append((time.time() - t0) * 1000.0)
        sc.check(f"dupes scan cycle {i+1}/3 completed", DUP.summary()[1] is not None, DUP.summary()[0])
    # Repeated cancellations x5 on boosted tree
    heavy = make_heavy(CANCEL_TREE)
    cancel_lat = []
    try:
        D.goto_disk()
        for i in range(5):
            lat = cancel_scan_once()
            cancel_lat.append(round(lat, 1))
            time.sleep(0.3)
            sc.check(f"cancel cycle {i+1}/5 shows partial state", "已取消（部分结果）" in " ".join(e.texts_main()) or "已取消" in " ".join(e.texts_main()), f"latency={lat:.0f}ms")
    finally:
        shutil.rmtree(heavy, ignore_errors=True)
    # Rapid page switching
    e.nav_cleanup(); time.sleep(0.5)
    seq = [("清理", "概览"), ("清理", "智能清理"), ("应用", "软件卸载"), ("应用", "应用残留"), ("应用", "启动项"), ("磁盘与文件", "磁盘分析"), ("磁盘与文件", "大文件"), ("磁盘与文件", "重复文件"), ("管理", "隔离区"), ("管理", "历史"), ("管理", "设置")]
    for r in range(2):
        for grp, tab in seq:
            e.press_nav(grp, wait_after=0.15)
            e.press_nav(tab, wait_after=0.15)
    e.nav_cleanup(); time.sleep(0.6)
    sc.check("rapid page switching leaves UI responsive", e.wait_text("清理中心", role="AXLink", timeout=10) is not None, "")
    # RSS after idle work
    mid_rss = rss_mb(pid); mid_fd = fd_count(pid)
    sc.check("memory growth bounded after repeated scans (<= 300 MB)", mid_rss - base_rss <= 300, f"rss {base_rss} -> {mid_rss} MB")
    sc.check("file descriptors not leaking unboundedly (<= +120)", mid_fd - base_fd <= 120, f"fds {base_fd} -> {mid_fd}")
    # Quit during active scan
    heavy = make_heavy(CANCEL_TREE, dirs=120, files=200)
    try:
        D.goto_disk()
        fld = D.open_picker_if_needed()
        h.click_el(fld, 0.1)
        e.fill_focused(str(CANCEL_TREE))
        time.sleep(0.2)
        h.click_el(h.wait_button("扫描此路径", exact=True), 0.03)
        e.wait(lambda: "正在扫描" in " ".join(e.texts_main()), timeout=8, interval=0.05, desc="long scan started")
        os.kill(pid, signal.SIGTERM)
        time.sleep(1.2)
        alive = subprocess.run(["ps", "-p", str(pid)], capture_output=True).returncode == 0
        sc.check("app exits cleanly when quit during active scan", not alive, "")
        # no leftover children of our app path (applet etc)
        leftovers = subprocess.run(["pgrep", "-fl", "MuxLayer.app/Contents/MacOS/MuxLayer"], capture_output=True, text=True).stdout.strip()
        sc.check("no leftover app processes after quit", not leftovers, leftovers[:200])
    finally:
        shutil.rmtree(heavy, ignore_errors=True)
    # Relaunch and verify state consistent
    newpid = relaunch()
    sc.check("relaunched app usable after quit-during-scan", newpid > 0, str(newpid))
    e.nav_cleanup(); time.sleep(0.6)
    e.press_nav("管理"); e.press_nav("历史"); time.sleep(0.8)
    htxt = " ".join(e.texts_main())
    sc.check("history page readable after interrupted scan quit (no stuck running task)", "清理历史" in htxt and "正在" not in htxt, " | ".join(e.texts_main()[:20])[:180])
    e.press_nav("隔离区"); time.sleep(0.8)
    sc.check("quarantine page not stuck after abrupt quit", "隔离区" in " ".join(e.texts_main()), "")
    end_rss = rss_mb(newpid)
    sc.check("no sfltool processes observed during stability cycles", len(sfltool_hits()) == 0, str(sfltool_hits()[:2]))
    sc.note("timings_ms", {"smart": round(sum(smart_times) / len(smart_times), 1), "disk30k": round(sum(disk_times) / len(disk_times), 1), "large": round(sum(large_times) / len(large_times), 1), "dupes": round(sum(dupes_times) / len(dupes_times), 1), "cancel": cancel_lat})
    sc.note("resources", {"rss_base_mb": base_rss, "rss_mid_mb": mid_rss, "rss_after_relaunch_mb": end_rss, "fd_base": base_fd, "fd_mid": mid_fd, "children": app_children(pid)[:10]})
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
