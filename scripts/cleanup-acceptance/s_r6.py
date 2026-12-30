#!/usr/bin/env python3
"""R6 Desktop acceptance: read-only startup item discovery, diagnostics and management feasibility."""
import os
import hashlib
import re
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402
import r3ui_lib as u  # noqa: E402

HOME = e.LAB / "lab/home"
LA = HOME / "Library/LaunchAgents"


def goto_startup():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("应用")
    e.press_nav("启动项")
    time.sleep(1.0)


def wait_startup_loaded(timeout=120):
    e.wait(lambda: "发现项" in " ".join(e.texts_main()) and "正在检查" not in " ".join(e.texts_main()) and "正在扫描" not in " ".join(e.texts_main()), timeout=timeout, interval=0.4, desc="startup scan loaded")
    time.sleep(0.8)


def recheck():
    b = h.wait_button("重新检查", exact=True, timeout=10)
    h.click_el(b, 0.2)
    wait_startup_loaded()


def proc_rows():
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,command="], capture_output=True, text=True).stdout
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3:
            rows.append((int(parts[0]), int(parts[1]), parts[2]))
    return rows


def app_children(pid):
    return [(p, cmd) for p, pp, cmd in proc_rows() if pp == pid]


def sfltool_processes():
    return [(p, cmd) for p, pp, cmd in proc_rows() if "sfltool" in cmd]


def hash_tree(root):
    hh = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        if p.is_file():
            hh.update(p.relative_to(root).as_posix().encode())
            hh.update(hashlib.sha256(p.read_bytes()).digest())
    return hh.hexdigest()



def system_settings_pids():
    out = subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True).stdout
    pids = []
    for line in out.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2:
            continue
        pid, cmd = parts
        if "System Settings.app/Contents/MacOS/" in cmd or "系统设置.app/Contents/MacOS/" in cmd:
            try:
                pids.append(int(pid))
            except ValueError:
                pass
    return sorted(set(pids))


def front_pid():
    out = u.front()
    m = re.search(r"frontmost pid=(-?\d+)", out)
    return int(m.group(1)) if m else -1


def wait_settings_open(before_pids, timeout=12):
    deadline = time.time() + timeout
    while time.time() < deadline:
        after = system_settings_pids()
        if after != before_pids or front_pid() in after:
            return after
        time.sleep(0.2)
    return system_settings_pids()


def restore_muxlayer_focus(sc, phase, timeout=15):
    """Bring MuxLayer back to the foreground after System Settings has focus
    and wait for its real UI to become interactive again."""
    diag = {}
    try:
        u.activate(e.pid())
        u.focuswin(e.pid())
    except Exception as exc:  # noqa: BLE001
        diag["focus_error"] = str(exc)
    deadline = time.time() + timeout
    while time.time() < deadline:
        fp = front_pid()
        try:
            els = e.dump()
            has_main = any(x["role"] == "AXLink" and (x.get("title") or "") in ("清理中心", "Cleanup Center") for x in els)
            if fp == e.pid() and has_main:
                time.sleep(0.3)
                return True, diag
        except Exception as exc:  # noqa: BLE001
            diag["dump_error"] = str(exc)
        time.sleep(0.25)
    try:
        diag["front"] = u.front()
        diag["windows"] = [f"{w['pid']}:{w['owner']}:{w['name']}" for w in u.windows()][:12]
        diag["settings_pids"] = system_settings_pids()
        diag["texts"] = " | ".join(e.texts_main()[:20])[:300]
        e.shot("R6-02", f"focus-timeout-{phase}", note="Focus recovery timeout diagnostics", expected="MuxLayer interactive", actual=str(diag)[:300])
    except Exception:  # noqa: BLE001
        pass
    return False, diag


def run_01():
    sc = e.Scenario("R6-01", "Read-only startup item discovery: LaunchAgents/Daemons, app components, orphans, invalid configs, capability matrix")
    goto_startup()
    wait_startup_loaded()
    txt = e.texts_main()
    j = " ".join(txt)
    blob = h.ax_blob()
    sc.check("read-only notice shown, no auth prompt implied", "本页只读" in j and "不会修改、禁用或删除任何启动项" in j and "请求管理员权限（自动检查不触发授权弹窗）" in j, "")
    sc.check("login items guidance points to System Settings without reading BTM", "系统登录项由 macOS 管理" in j and "打开登录项与扩展设置" in blob, "")
    sc.check("stats row shows found/running/loaded/not-loaded/attention/system", all(k in j for k in ["发现项", "运行中", "已加载未运行", "未加载", "需关注", "系统组件"]), "")
    sc.check("orphan user LaunchAgent shown with missing host and program", "com.ghost.leftover" in blob and "残留（宿主缺失）" in blob and "宿主应用不存在" in blob and "/Applications/GhostLeftover.app" in blob, "")
    sc.check("second orphan launch agent shown", "com.test.orphan.agent" in blob and "/Applications/Phantom.app" in blob, "")
    sc.check("invalid plist shown as invalid config", "com.test.bad" in blob and "配置无效" in blob and "plist 无法解析" in blob, "")
    sc.check("installed app's launch agent present with program inside bundle", "com.test.alpha.agent" in blob and str(LA / "com.test.alpha.agent.plist") in blob, "")
    sc.check("app-embedded Gamma LaunchDaemon and LoginItem helper surfaced as app components", "com.test.gamma.daemon" in blob and "GammaHelper" in blob and "应用辅助组件" in blob and "Gamma.app" in blob, "")
    sc.check("global /Library third-party daemons listed read-only", "/Library/LaunchDaemons/" in blob or "/Library/LaunchAgents/" in blob, "")
    sc.check("definite unknown states shown as unknown, not fabricated running", "状态未知" in j and "未知" in j, "")
    btns = [x.get("title") or "" for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.")]
    forbidden = [b for b in btns if any(k in b for k in ["删除", "禁用", "启用", "卸载", "停止", "移除"])]
    sc.check("no delete/disable/enable/uninstall actions offered for startup items", not forbidden, str(forbidden[:5]))
    allowed = ["重新检查", "打开登录项与扩展设置", "在访达中显示", "在访达中显示配置文件", "定位应用", "详情", "搜索命令", "切换深浅色", "收起", "系统设置", "应用"]
    unexpected = [b for b in btns if b not in allowed]
    sc.check("only allowed read-only/navigation buttons present", not unexpected, str(unexpected[:8])[:200])
    # screenshot before toggling search
    e.shot("R6-01", "startup-list", note="Startup items read-only list with orphans, invalid plist and app components", expected="Read-only diagnostics, no management actions", actual="")
    # details dialog for ghost leftover
    els = e.dump()
    idx = next((i for i, x in enumerate(els) if "com.ghost.leftover" in x["raw"]), -1)
    det = None
    for k in range(idx, min(len(els), idx + 60)):
        x = els[k]
        if x["role"] == "AXButton" and (x.get("title") or "") == "详情":
            det = x
            break
    sc.check("details button found for orphan item", det is not None, det["path"] if det else "")
    if det:
        h.click_el(det, 0.8)
        dlg = h.ax_blob()
        sc.check("details dialog shows source path, program, host, attention and capability", "com.ghost.leftover" in dlg and str(LA / "com.ghost.leftover.plist") in dlg and "/Applications/GhostLeftover.app" in dlg and "需要关注" in dlg and "可管理性" in dlg, "")
        e.shot("R6-01", "startup-detail", note="Startup item details dialog for orphan agent", expected="Path/program/host/capability/attention fields", actual="")
        close = next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "关闭"), None)
        if close:
            h.click_el(close, 0.6)
    # search / filter
    fld = e.wait_text("搜索名称、Label、路径或宿主应用", role="AXTextField", contains=True, timeout=8)
    h.click_el(fld, 0.2)
    e.fill_focused("Gamma")
    time.sleep(0.8)
    blob_g = h.ax_blob()
    sc.check("search filters to matching app components and hides unrelated ones", "com.test.gamma.daemon" in blob_g and "GammaHelper" in blob_g and "com.ghost.leftover" not in blob_g, "")
    e.shot("R6-01", "startup-search-gamma", note="Search filters startup items to Gamma components", expected="Gamma components listed, unrelated hidden", actual="")
    h.click_el(fld, 0.2)
    e.clear_focused_text()
    time.sleep(0.5)
    # capability matrix
    blob_full = h.ax_blob()
    sc.check("management capability matrix documented", "管理能力评估" in blob_full and "基于 macOS 官方能力" in blob_full, "")
    for st in ["只读", "需在系统设置中操作", "需要额外管理员权限", "不提供", "支持"]:
        sc.check(f"capability status documented: {st}", st in blob_full, "")
    sc.check("footnote states login-item DB is not read and no auto-refresh", ("未运行完整第三方登录项数据库读取" in j or "Login-item database is not read" in j or "未运行完整第三方登录项数据库读取" in blob_full), "")
    sc.check("no sfltool process spawned by startup scan", len(sfltool_processes()) == 0, str(sfltool_processes()[:2]))
    e.shot("R6-01", "startup-capability", note="Startup page with capability matrix and read-only footnote", expected="Capability matrix statuses + readonly notice", actual="")
    return sc.finish()


def run_02():
    sc = e.Scenario("R6-02", "Startup page repeated refresh, settings deep link, read-only file integrity and no privileged tool prompts")
    goto_startup()
    wait_startup_loaded()
    before_files = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(LA.glob("*.plist")) if p.is_file()}
    settings_before = system_settings_pids()
    settings_was_running = bool(settings_before)
    front_before = u.front()
    sc.note("front_before_settings", front_before)
    # open login items settings via button (no admin prompt); poll for the
    # real System Settings process/foreground instead of a fixed sleep.
    b = h.wait_button("打开登录项与扩展设置", exact=True, timeout=8)
    h.click_el(b, 0.2)
    settings_after = wait_settings_open(set(settings_before), timeout=12)
    newly_launched = [p for p in settings_after if p not in settings_before]
    settings_running = bool(settings_after)
    front_now = u.front()
    settings_front = "System Settings" in front_now or "系统设置" in front_now
    sc.check(
        "login items settings button opens/activates System Settings without admin prompt",
        bool(newly_launched) or settings_front,
        f"before={settings_before} after={settings_after} new={newly_launched} front={front_now}",
    )
    if not settings_was_running and newly_launched:
        # Close only the System Settings instance this test launched.
        subprocess.run(
            ["osascript", "-e", 'tell application id "com.apple.systempreferences" to quit'],
            capture_output=True,
            timeout=10,
        )
        deadline = time.time() + 12
        while time.time() < deadline and system_settings_pids():
            time.sleep(0.25)
        if system_settings_pids():
            subprocess.run(["kill", "-TERM", str(system_settings_pids()[0])], capture_output=True)
            time.sleep(0.5)
        sc.check(
            "test-launched System Settings closed without touching pre-existing settings",
            not system_settings_pids(),
            f"remaining={system_settings_pids()}",
        )
    elif not settings_was_running:
        sc.check(
            "test-launched System Settings process was created and can be closed",
            False,
            f"before={settings_before} after={settings_after} front={front_now}",
        )
    ok_focus, focus_diag = restore_muxlayer_focus(sc, "after-settings")
    sc.check(
        "MuxLayer window/focus restored after System Settings navigation",
        ok_focus,
        str(focus_diag)[:300],
    )
    sc.note("front_after_restore", u.front())
    # repeated refresh + page transitions
    children_seen = []
    sfl_seen = []
    for i in range(3):
        recheck()
        children_seen.extend(app_children(e.pid()))
        sfl_seen.extend(sfltool_processes())
        e.press_nav("清理")
        e.press_nav("概览")
        time.sleep(0.5)
        e.press_nav("应用")
        e.press_nav("启动项")
        wait_startup_loaded()
        children_seen.extend(app_children(e.pid()))
        sfl_seen.extend(sfltool_processes())
    j = " ".join(e.texts_main())
    sc.check("repeated refresh and page switching keep page usable", "发现项" in j and "com.ghost.leftover" in h.ax_blob(), "")
    sc.check("no sfltool spawned across repeated startup scans", len(sfl_seen) == 0, str(sfl_seen[:2]))
    bad_children = [c for c in children_seen if any(k in c[1] for k in ["sfltool", "sudo", "osascript"])]
    sc.check("no privileged/sudo/sfltool child processes", not bad_children, str(bad_children[:3])[:200])
    after_files = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(LA.glob("*.plist")) if p.is_file()}
    sc.check("LaunchAgents fixtures untouched byte-for-byte", before_files == after_files and len(before_files) >= 4, f"files={len(before_files)}")
    # concurrent double click: store single-flight
    b = h.wait_button("重新检查", exact=True, timeout=8)
    h.click_el(b, 0.05)
    b2 = next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "重新检查"), None)
    if b2:
        e.press_el(b2)
    time.sleep(0.2)
    wait_startup_loaded()
    sc.check("rapid double refresh does not spawn sfltool or break state", len(sfltool_processes()) == 0 and "发现项" in " ".join(e.texts_main()), "")
    sc.note("children_observed", list({c[1] for c in children_seen})[:20])
    sc.note("launch_agent_hashes", after_files)
    return sc.finish()


RUNNERS = {"01": run_01, "02": run_02}

if __name__ == "__main__":
    which = sys.argv[1:] or sorted(RUNNERS)
    fails = 0
    for w in which:
        fails += RUNNERS[w]()
    sys.exit(1 if fails else 0)
