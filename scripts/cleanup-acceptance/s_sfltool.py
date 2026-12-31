#!/usr/bin/env python3
"""Process-level audit: no sfltool / privileged authorization prompt from cold start, pages, refreshes, background, concurrency."""
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402

HOME = e.LAB / "lab/home"


def proc_rows():
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,etime=,command="], capture_output=True, text=True).stdout
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 3)
        if len(parts) == 4:
            rows.append((int(parts[0]), int(parts[1]), parts[2], parts[3]))
    return rows


SFL_RE = re.compile(r"(^|/)sfltool(\s|$)")


def sfltool_rows():
    return [(p, c) for p, pp, et, c in proc_rows() if SFL_RE.search(c.lower()) and "s_sfltool" not in c]


def app_children(pid):
    return [(p, c) for p, pp, et, c in proc_rows() if pp == pid]


def sample(pid, seconds, interval=0.08, collect_children=True):
    end = time.time() + seconds
    sfl = []
    kids = set()
    while time.time() < end:
        sfl.extend(sfltool_rows())
        if collect_children:
            for p, c in app_children(pid):
                kids.add(c[:240])
        time.sleep(interval)
    return sfl, sorted(kids)


def kill_current():
    try:
        p = e.current_pid()
        os.kill(p, signal.SIGTERM)
    except (ProcessLookupError, FileNotFoundError, ValueError):
        pass
    time.sleep(1.0)


def launch_app(log_name="app-cold-audit.log"):
    env = dict(os.environ)
    env["HOME"] = str(HOME)
    env["TMPDIR"] = str(e.LAB / "lab/tmp")
    logf = open(e.EVID / log_name, "w")
    proc = subprocess.Popen([str(e.BIN)], env=env, stdout=logf, stderr=subprocess.STDOUT, cwd=str(e.ROOT), start_new_session=True)
    e.PID_FILE.write_text(str(proc.pid))
    return proc.pid


def wait_ready(pid, timeout=40):
    import r3ui_lib as u
    end = time.time() + timeout
    while time.time() < end:
        try:
            els = u.parse_dump(pid, 8, timeout=15)
            if any((x.get("title") or "") in ("清理中心", "Cleanup Center") and x["role"] == "AXLink" for x in els):
                return True
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.4)
    return False


def static_source_check():
    root = e.ROOT
    hits = []
    for p in list((root / "src-tauri/src").rglob("*.rs")) + list((root / "crates/muxlayer-cleanup/src").rglob("*.rs")):
        txt = p.read_text(errors="ignore")
        # Look for executable invocation patterns with sfltool literal (comments excluded by requiring quotes near Command/run_command)
        for i, line in enumerate(txt.splitlines(), 1):
            if "sfltool" not in line:
                continue
            stripped = line.strip()
            if stripped.startswith("//") or stripped.startswith("//!") or stripped.startswith("*"):
                continue
            if re.search(r'Command::new|run_command|std::process|sh -c|/usr/bin/sfltool', line):
                hits.append(f"{p}:{i}: {stripped[:160]}")
    return hits


def run_01():
    sc = e.Scenario("SFTOOL-01", "No sfltool/administrator authorization prompts: cold start, page switching, repeated refresh, background, concurrent requests")
    hits = static_source_check()
    sc.check("product Rust source has no executable invocation of sfltool (comments only)", not hits, str(hits[:5]))
    pre = sfltool_rows()
    sc.check("no sfltool process running before launch", len(pre) == 0, str(pre[:2]))
    kill_current()
    pid = launch_app("app-cold-audit.log")
    t0 = time.time()
    ready = wait_ready(pid)
    ready_ms = (time.time() - t0) * 1000
    sc.check("cold start reaches usable window without authorization prompt", ready, f"ready_ms={ready_ms:.0f}")
    sfl_cold, kids_cold = sample(pid, 4.0)
    sc.check("cold start: no sfltool process anywhere", len(sfl_cold) == 0, str(sfl_cold[:2]))
    sc.check("cold start: no privileged children (sfltool/sudo/osascript)", not [c for c in kids_cold if any(k in c for k in ("sfltool", "sudo", "osascript"))], str(kids_cold)[:300])
    e.record_json(sc.sid, "cold-start-processes", {"ready_ms": ready_ms, "children": kids_cold, "sfltool": sfl_cold})
    # Navigate overview & pages; background sample
    e.nav_cleanup(); time.sleep(0.8)
    e.press_nav("清理"); e.press_nav("概览"); time.sleep(0.8)
    sfl_bg, kids_bg = sample(pid, 6.0)
    sc.check("background idle on overview: no sfltool process", len(sfl_bg) == 0, str(sfl_bg[:2]))
    sc.check("background idle spawns no periodic privileged tools", not [c for c in kids_bg if "sfltool" in c or "launchctl" in c], str(kids_bg)[:300])
    # Visit startup: sample during initial scan and repeated refresh/page switches
    e.press_nav("应用"); e.press_nav("启动项")
    e.wait(lambda: "发现项" in " ".join(e.texts_main()), timeout=90, interval=0.4, desc="startup scan")
    sfl_startup, kids_startup = sample(pid, 4.0)
    sc.check("startup page initial scan: no sfltool process", len(sfl_startup) == 0, str(sfl_startup[:2]))
    allowed_children = [c for c in kids_startup if ("launchctl" in c or "/usr/bin/mdls" in c or "codesign" in c)]
    bad_children = [c for c in kids_startup if any(k in c for k in ("sfltool", "sudo", "osascript", "/usr/bin/open"))]
    sc.check("startup scan only uses non-privileged tools (no sudo/sfltool/osascript)", not bad_children, str(bad_children[:3])[:300])
    # repeated refresh + page switching + rapid concurrent clicks
    total_sfl = []
    all_kids = []
    for i in range(3):
        b = h.wait_button("重新检查", exact=True, timeout=10)
        e.press_el(b)
        e.press_el(b) if next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "重新检查"), None) else None
        s1, k1 = sample(pid, 1.2)
        total_sfl.extend(s1); all_kids.extend(k1)
        wait_startup = e.wait(lambda: "发现项" in " ".join(e.texts_main()) and "正在" not in " ".join(e.texts_main()), timeout=90, interval=0.4, desc="startup refresh")
        e.press_nav("清理"); e.press_nav("概览"); time.sleep(0.5)
        e.press_nav("应用"); e.press_nav("启动项")
        e.wait(lambda: "发现项" in " ".join(e.texts_main()) and "正在" not in " ".join(e.texts_main()), timeout=90, interval=0.4, desc="startup revisit")
        s2, k2 = sample(pid, 0.8)
        total_sfl.extend(s2); all_kids.extend(k2)
    sc.check("repeated refresh/page switching/rapid clicks: zero sfltool processes", len(total_sfl) == 0, str(total_sfl[:2]))
    sc.check("no privileged child processes during repeated startup visits", not [c for c in all_kids if any(k in c for k in ("sfltool", "sudo", "osascript"))], str([c for c in all_kids if any(k in c for k in ("sfltool", "sudo", "osascript"))][:3])[:300])
    sc.check("startup page remains functional after concurrent refresh attempts", "发现项" in " ".join(e.texts_main()) and "com.ghost.leftover" in h.ax_blob(), "")
    # navigation across every cleanup page (no auth prompts)
    for grp, tab in [("应用", "软件卸载"), ("应用", "应用残留"), ("磁盘与文件", "磁盘分析"), ("磁盘与文件", "大文件"), ("磁盘与文件", "重复文件"), ("管理", "隔离区"), ("管理", "历史"), ("管理", "设置")]:
        e.press_nav(grp); e.press_nav(tab); time.sleep(0.6)
        s3 = sfltool_rows()
        if s3:
            total_sfl.extend(s3)
    sc.check("all cleanup pages visited cold: no sfltool process", len(total_sfl) == 0, str(total_sfl[:2]))
    # Authorization refusal/success scenario is structurally N/A because the
    # product never invokes sfltool. Prove it with a real static scan of all
    # product source for process invocation patterns (not just comments).
    product_roots = [e.ROOT / "src", e.ROOT / "src-tauri" / "src", e.ROOT / "crates"]
    admin_hits = []
    for root_dir in product_roots:
        if not root_dir.exists():
            continue
        for fp in sorted(root_dir.rglob("*")):
            if fp.suffix not in {".rs", ".ts", ".tsx", ".swift", ".m", ".mm", ".py", ".sh"}:
                continue
            try:
                for ln, line in enumerate(fp.read_text(errors="ignore").splitlines(), 1):
                    st = line.strip()
                    if st.startswith("//") or st.startswith("*"):
                        continue
                    low = st.lower()
                    if ("command::new" in low and "sfltool" in low) or ("/usr/bin/sfltool" in low):
                        admin_hits.append(f"{fp.relative_to(e.ROOT)}:{ln}: {st[:120]}")
                    if "command::new" in low and "sudo" in low:
                        admin_hits.append(f"{fp.relative_to(e.ROOT)}:{ln}: {st[:120]}")
            except Exception:  # noqa: BLE001
                continue
    sc.check(
        "product has no admin-request/sfltool code path (static invocation scan)",
        len(admin_hits) == 0,
        str(admin_hits[:3])[:300],
    )
    e.record_json(sc.sid, "process-audit", {
        "cold_children": kids_cold,
        "background_children": kids_bg,
        "startup_children": kids_startup,
        "all_observed_children": sorted(set(all_kids))[:60],
        "sfltool_global_samples": len(sfl_cold) + len(sfl_bg) + len(sfl_startup) + len(total_sfl),
        "static_source_hits": hits,
    })
    sc.note("ready_ms", ready_ms)
    sc.note("observed_children", sorted(set(kids_cold + kids_bg + kids_startup + all_kids))[:20])
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
