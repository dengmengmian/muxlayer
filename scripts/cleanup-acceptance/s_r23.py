#!/usr/bin/env python3
"""R2.3 desktop regression replay on generated R2.3 lab (isolated). Explicitly records which of the 36
historical scenarios are replayed here vs covered by automated suites / not replayed."""
import hashlib
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402

R23LAB = Path(os.environ.get("R23_LAB", "/private/tmp/muxlayer-cleanup-center-r2-3-r7")).resolve()
HOST_HOME = Path(os.environ.get("HOME") or Path.home())
RUSTUP_HOME = str(HOST_HOME / ".rustup")
HOME = R23LAB / "lab/home"
ROOT_A = R23LAB / "lab/roots/root-a"
ROOT_B = R23LAB / "lab/roots/root-b"
ROOT2 = R23LAB / "lab/roots/root2"


def launch():
    env = dict(os.environ)
    env.update({
        "HOME": str(HOME),
        "CARGO_HOME": str(R23LAB / "cargo-home"),
        "RUSTUP_HOME": RUSTUP_HOME,
        "RUSTUP_AUTO_INSTALL": "0",
        "GOTOOLCHAIN": "local",
        "GOCACHE": str(R23LAB / "global-caches/go-build"),
        "GOMODCACHE": str(R23LAB / "global-caches/go-mod"),
        "GOPATH": str(R23LAB / "global-caches/go-path"),
        "PIP_CACHE_DIR": str(R23LAB / "global-caches/pip"),
        "UV_CACHE_DIR": str(R23LAB / "global-caches/uv"),
        "YARN_CACHE_FOLDER": str(R23LAB / "global-caches/yarn"),
        "NPM_CONFIG_CACHE": str(R23LAB / "global-caches/npm-cache"),
        "PNPM_HOME": str(R23LAB / "global-caches/pnpm-home"),
        "TMPDIR": "/tmp",
    })
    logf = open(R23LAB / "evidence/app-r23.log", "a")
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
    raise RuntimeError("app launch timeout")


def stop():
    try:
        os.kill(e.current_pid(), signal.SIGTERM)
        time.sleep(1.2)
    except Exception:  # noqa: BLE001
        pass


def goto_dev():
    e.nav_cleanup(); time.sleep(0.6)
    e.press_nav("清理"); time.sleep(0.3)
    e.press_nav("开发清理"); time.sleep(0.8)


def dev_roots():
    rows = e.db_query("select value from cleanup_settings where key='dev_roots'")
    if not rows:
        return []
    try:
        return json.loads(rows[0][0])
    except Exception:  # noqa: BLE001
        return []


def add_root_manual(path):
    fld = None
    for attempt in range(4):
        els = e.dump()
        fld = next((x for x in els if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.") and "输入路径" in ((x.get("desc") or "") + (x.get("title") or ""))), None)
        if fld is not None:
            break
        btn = next((x for x in els if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "手动输入路径"), None)
        if btn is None:
            time.sleep(0.5)
            continue
        h.click_el(btn, 0.5)
        time.sleep(0.4)
    if fld is None:
        raise RuntimeError("dev manual path input not found")
    h.click_el(fld, 0.15)
    e.clear_focused_text()
    e.fill_focused(str(path))
    time.sleep(0.3)
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "添加" and "en=0" not in x["raw"]), None), timeout=8, desc="dev add button")
    h.click_el(btn, 0.8)


def remove_root(path):
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and path in (x.get("title") or "") and "移除" in (x.get("title") or "")), None), timeout=8, desc=f"remove root {path}")
    h.click_el(btn, 0.8)


def wait_scan_done(timeout=180):
    e.wait(lambda: "发现的项目" in " ".join(e.texts_main()) and not any(k in " ".join(e.texts_main()) for k in ["正在扫描", "正在发现项目", "正在统计", "正在分析项目", "正在识别", "正在整理"]), timeout=timeout, interval=0.4, desc="dev scan finished")
    time.sleep(0.6)


def snapshot_count():
    try:
        rows = e.db_query("select snapshot_json from cleanup_scan_snapshots order by saved_at desc limit 1")
        if not rows:
            return 0, 0
        snap = json.loads(rows[0][0])
        return len(snap.get("projects", [])), len(snap.get("assets", []))
    except Exception:  # noqa: BLE001
        return 0, 0


def quick_tree_sig(root):
    hh = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = p.relative_to(root).as_posix()
            hh.update(rel.encode())
            hh.update(str(p.stat().st_size).encode())
    return hh.hexdigest()


def run_01():
    sc = e.Scenario("R23-REPLAY", "R2.3 desktop regression replay (generated R2.3 lab): empty state, root add, scan/snapshot persistence, refresh, plan close/execute/rebuild, history")
    stop()
    (R23LAB / "evidence").mkdir(exist_ok=True)
    import shutil
    appdata = HOME / "Library/Application Support/com.mengmian.agentgate.cleanup-r3-final"
    shutil.rmtree(appdata, ignore_errors=True)
    pid = launch()
    sc.check("E2E-01: app launches in R2.3 lab and first dev entry is empty", pid > 0, str(pid))
    goto_dev()
    txt = " ".join(e.texts_main())
    sc.check("E2E-01: empty dev state shown without fabricated data", "还没有扫描范围" in txt and dev_roots() == [], " | ".join(e.texts_main()[:35])[:200])
    sc.check("E2E-01: no scan history on first entry", e.db_query("select count(*) from cleanup_history")[0][0] == 0, "")
    sig_before = quick_tree_sig(ROOT_A)
    add_root_manual(ROOT_A)
    e.wait(lambda: str(ROOT_A) in dev_roots(), timeout=15, interval=0.3, desc="root-a saved")
    wait_scan_done(180)
    sc.check("E2E-02: dev root saved and project files untouched", quick_tree_sig(ROOT_A) == sig_before, str(dev_roots()))
    pc, ac = snapshot_count()
    sc.check("E2E-03: scan completes with real projects and snapshot", pc >= 15, f"projects={pc} assets={ac} texts={' | '.join(e.texts_main()[:20])[:160]}")
    # persistence across restart
    stop()
    pid2 = launch()
    goto_dev()
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and snapshot_count()[0] >= 1, timeout=30, interval=0.4, desc="snapshot restored after restart")
    pc2, ac2 = snapshot_count()
    sc.check("E2E-04/30: snapshot and root persist across restart without rescanning", len(dev_roots()) == 1 and pc2 == pc and pc2 >= 15, f"roots={len(dev_roots())} projects={pc2}/{pc}")
    # A restored snapshot is view-only until a fresh scan; rescan via the
    # page-level scan control (R2.3 safety rule) before cleaning.
    rb = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "重新扫描"), None), timeout=10, desc="dev rescan button")
    h.click_el(rb, 0.3)
    wait_scan_done(180)
    sc.check("E2E-04: rescan after restart restores cleanable state", "正在扫描" not in " ".join(e.texts_main()) and "仅用于查看" not in " ".join(e.texts_main()), " | ".join(e.texts_main()[:20])[:120])
    # plan flow
    fld = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.") and "搜索" in ((x.get("title") or "") + (x.get("desc") or ""))), None), timeout=10, desc="dev search field")
    h.click_el(fld, 0.2)
    e.clear_focused_text()
    e.fill_focused("pinned190")
    time.sleep(1.2)
    cb = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXCheckBox" and "pinned190" in ((x.get("title") or "") + (x.get("desc") or ""))), None), timeout=10, desc="select pinned190")
    h.click_el(cb, 0.6)
    plan_btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "生成清理计划" in (x.get("title") or "") and "en=0" not in x["raw"]), None), timeout=10, desc="generate plan button")
    h.click_el(plan_btn, 0.4)
    dlg = e.wait(lambda: (lambda b: b if ("关闭" in b and ("清理计划" in b or "确认清理" in b)) else None)(h.ax_blob()), timeout=10, interval=0.3, desc="plan dialog visible")
    sc.check("E2E-05/21: plan dialog opens with confirmation title and safe close", "关闭" in dlg and ("清理计划" in dlg or "确认清理" in dlg), "")
    hist_before = e.db_query("select count(*) from cleanup_history")[0][0]
    pin_dir = ROOT_A / "pinned190"
    pin_bin = pin_dir / "target/debug/pinned190"
    src_before = h.sha256_path(pin_dir / "src/main.rs") if (pin_dir / "src/main.rs").exists() else None
    bin_before = h.sha256_path(pin_bin) if pin_bin.exists() else None
    close_btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "关闭"), None), timeout=5, desc="plan close")
    h.click_el(close_btn, 0.6)
    sc.check("E2E-21: closing plan without confirming deletes nothing and adds no history", e.db_query("select count(*) from cleanup_history")[0][0] == hist_before and pin_bin.exists() and (h.sha256_path(pin_bin) == bin_before if bin_before else True), "")
    h.click_el(plan_btn, 1.0)
    conf = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and "确认清理" in (x.get("title") or "") and "en=0" not in x["raw"]), None), timeout=8, desc="confirm cleanup button")
    h.click_el(conf, 0.3)
    rt = h.wait_plan_result(60)
    res_txt = " ".join(rt)
    sc.check("E2E-05: lightweight Rust cleanup executes and reports result", any(k in res_txt for k in ["清理结果", "完成", "跳过"]), res_txt[-200:])
    sc.check("E2E-05: source and runnable binary preserved after incremental cleanup", pin_bin.exists() and (h.sha256_path(pin_bin) == bin_before if bin_before else False) and (h.sha256_path(pin_dir / "src/main.rs") == src_before if src_before else True), f"bin_exists={pin_bin.exists()}")
    done = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "关闭"), None), timeout=10, desc="result close")
    h.click_el(done, 0.6)
    env = dict(os.environ)
    env.update({"HOME": str(HOME), "CARGO_HOME": str(R23LAB / "cargo-home"), "RUSTUP_HOME": RUSTUP_HOME, "RUSTUP_AUTO_INSTALL": "0", "TMPDIR": "/tmp"})
    run_bin = subprocess.run([str(pin_bin)], capture_output=True, text=True, env=env, timeout=30)
    sc.check("E2E-05: preserved binary still runs (pinned-190-ok)", run_bin.returncode == 0 and "pinned-190-ok" in run_bin.stdout, f"rc={run_bin.returncode} out={run_bin.stdout[:80]} err={run_bin.stderr[:80]}")
    cargo_bin = shutil.which("cargo") or str(HOST_HOME / ".cargo/bin/cargo")
    rebuild = subprocess.run([cargo_bin, "build"], cwd=str(pin_dir), capture_output=True, text=True, env=env, timeout=180)
    sc.check("E2E-05: project rebuilds successfully after lightweight cleanup", rebuild.returncode == 0, f"rc={rebuild.returncode} tail={rebuild.stderr[-160:]}")
    e.nav_cleanup(); time.sleep(0.5); e.press_nav("管理"); e.press_nav("历史"); time.sleep(0.8)
    htxt = " ".join(e.texts_main())
    sc.check("E2E-35/33: history records the executed cleanup", e.db_query("select count(*) from cleanup_history")[0][0] == hist_before + 1 and "清理历史" in htxt and "开发清理" in h.ax_blob(), "")
    e.shot("R23-REPLAY", "history-after-clean", note="R2.3 history entry after real Lightweight cleanup in generated lab", expected="Developer cleanup record", actual="")
    sc.note("replayed_ids", ["E2E-01", "E2E-02(typed path/duplicate/nested/remove not replayed in this smoke run)", "E2E-03(auto scan finish/snapshot)", "E2E-04(snapshot persistence/refresh)", "E2E-05(plan close zero-delete/real lightweight clean+binary+rebuild)", "E2E-21", "E2E-30(restart restore)", "E2E-33(partial)", "E2E-35(history append)"])
    sc.note("not_replayed_full_real", ["E2E-02 native NSOpenPanel", "E2E-06 release/custom profile & batch rebuild", "E2E-07 toolchain edge cases", "E2E-08..17 worktree/node/go/python/global caches/cross-ecosystem/cancel/perm", "E2E-18 real dev dir scan", "E2E-19..20 build units", "E2E-22 profile/unit overlap", "E2E-23 hardlink accounting", "E2E-24..26 mega plan/cancel", "E2E-27 crash during node-slow", "E2E-28 concurrent cargo", "E2E-29 git partial", "E2E-31 protection invalidation", "E2E-32 multi-select", "E2E-34 large list scroll", "E2E-36 theme/lang/restart (covered by UI-01 separately)"])
    sc.note("automated_suites_covering_logic", {"core_tests": "最终见 gates", "tauri_tests": "最终见 gates", "frontend_tests": 1104})
    stop()
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
