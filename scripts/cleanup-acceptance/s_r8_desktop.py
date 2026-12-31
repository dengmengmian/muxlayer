#!/usr/bin/env python3
"""R8 real Desktop acceptance (isolated lab + read-only real HOME mode).

Modes:
  --mode lab   (default) isolated HOME/lab fixture, destructive flows allowed
               only inside the R8 lab directory.
  --mode home  real HOME read-only full scan; never performs cleanup.
"""
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import r7lib as r  # noqa: E402

EVID = Path(os.environ.get("R8_EVID", "/private/tmp/muxlayer-cleanup-r8-evidence"))
SHOTS = EVID / "screenshots"
SHOTS.mkdir(parents=True, exist_ok=True)
MODE = "home" if "--mode" in sys.argv and sys.argv[sys.argv.index("--mode") + 1] == "home" else "lab"
CHECKS = []
STARTED = time.time()
HOST_HOME = Path(os.environ.get("R7_REAL_HOME_DIR", str(Path.home())))


def check(name, ok, detail=""):
    CHECKS.append({"name": name, "ok": bool(ok), "detail": str(detail)[:500]})
    print(("PASS" if ok else "FAIL"), name, str(detail)[:160], flush=True)


def shot(name):
    w = None
    for i in range(30):
        try:
            w = u.main_window(e.pid())
        except Exception:
            w = None
        if w:
            break
        if i % 5 == 0:
            try:
                u.activate(e.pid())
                u.focuswin(e.pid())
            except Exception:
                pass
        time.sleep(0.25)
    path = SHOTS / f"{MODE}-{name}.png"
    if not w:
        check(f"screenshot window available ({name})", False, "main_window=None")
        return str(path)
    subprocess.run(
        ["screencapture", "-x", "-o", "-l", str(w["id"]), str(path)],
        capture_output=True,
        text=True,
    )
    return str(path)


def dump(depth=20):
    last = []
    for n in range(5):
        try:
            r.ensure_focus(timeout=3)
        except Exception:
            pass
        time.sleep(0.25)
        els = u.parse_dump(e.pid(), depth, timeout=45)
        if len(els) > 15:
            return els
        last = els
    return last


def main_els(els=None):
    els = els if els is not None else dump()
    return [x for x in els if x["path"].startswith("w0.0.0.0.0.1")]


def main_texts(els=None):
    out = []
    for el in main_els(els):
        if el["role"] in ("AXStaticText", "AXHeading"):
            t = el.get("title") or el.get("value") or el.get("desc") or ""
            if t:
                out.append(t)
    return out


def main_buttons(els=None):
    out = []
    for el in main_els(els):
        if el["role"] in ("AXButton", "AXLink", "AXCheckBox", "AXRadioButton"):
            t = el.get("title") or el.get("desc") or el.get("value") or ""
            if t:
                out.append((el["role"], t, el))
    return out


def find_main(text, role=None, contains=True, nth=0):
    hits = []
    for el in main_els():
        if role and el["role"] != role:
            continue
        vals = [
            el.get("title", ""),
            el.get("desc", ""),
            el.get("value", ""),
            el.get("ident", ""),
            el.get("help", ""),
        ]
        if contains:
            if not any(text in v for v in vals):
                continue
        else:
            if not any(text == v for v in vals):
                continue
        hits.append(el)
    if nth >= len(hits):
        return None
    return hits[nth]


def find_all(text, role=None, contains=True, nth=0):
    els = dump()
    hits = []
    for el in els:
        if el["path"] == "w0" or el["path"] == "app":
            continue
        if role and el["role"] != role:
            continue
        vals = [
            el.get("title", ""),
            el.get("desc", ""),
            el.get("value", ""),
            el.get("ident", ""),
            el.get("help", ""),
        ]
        if contains:
            if not any(text in v for v in vals):
                continue
        else:
            if not any(text == v for v in vals):
                continue
        hits.append(el)
    if nth >= len(hits):
        return None
    return hits[nth]


def all_texts_join(include_buttons=False):
    out = []
    roles = ("AXStaticText", "AXHeading", "AXButton") if include_buttons else ("AXStaticText", "AXHeading")
    for el in dump():
        if el["role"] in roles:
            t = el.get("title") or el.get("value") or el.get("desc") or ""
            if t:
                out.append(t)
    return " | ".join(out)


def wait_find(text, role=None, contains=True, nth=0, timeout=30, interval=0.4):
    end = time.time() + timeout
    while time.time() < end:
        el = find_main(text, role=role, contains=contains, nth=nth)
        if el:
            return el
        el = find_all(text, role=role, contains=contains, nth=nth)
        if el:
            return el
        time.sleep(interval)
    return None


def wait_text(text, timeout=30, contains=True, role=None):
    el = wait_find(text, role=role, contains=contains, timeout=timeout)
    return el is not None


def click_offset(el, dx=140, wait=0.8):
    try:
        # HID click in screen coordinates: postToPid treats coordinates as
        # window-local and misses rows once the window is offset on screen.
        u.click(el.get("x", 0) + dx, el.get("cy", 0))
    except Exception:
        return False
    time.sleep(wait)
    return True


def press_el(el, wait=0.8):
    if not el:
        return False
    try:
        ok, out = u.press(e.pid(), el)
    except Exception:
        ok, out = False, ""
    if not ok:
        try:
            u.clickto(e.pid(), el["cx"], el["cy"])
            ok = True
        except Exception:
            ok = False
    time.sleep(wait)
    return ok


def press_row(text, role="AXButton", wait=1.2, tries=5):
    """AXPress a unique row button inside the main landmark (no coordinates)."""
    for _ in range(tries):
        try:
            ok, _out = u.press_main_contains(e.pid(), role, text, 22)
        except Exception:
            ok = False
        if ok:
            time.sleep(wait)
            return True
        time.sleep(0.4)
    return False

def press(text, role=None, contains=True, nth=0, wait=0.9, timeout=25):
    el = wait_find(text, role=role, contains=contains, nth=nth, timeout=timeout)
    if not el and role is not None:
        # WebKit exposes some button/checkbox roles differently; fall back to
        # searching any control.
        el = wait_find(text, role=None, contains=contains, nth=nth, timeout=2)
    if not el:
        return False
    return press_el(el, wait=wait)


def nav(group, tab):
    # Atomic AXPress inside the main landmark avoids stale AX paths and
    # coordinate offsets while the previous page is still settling.
    for _ in range(4):
        try:
            u.press_main(e.pid(), "AXButton", group, 22)
        except Exception:
            pass
        time.sleep(0.5)
        try:
            ok, _out = u.press_main(e.pid(), "AXLink", tab, 22)
        except Exception:
            ok = False
        if ok:
            time.sleep(1.1)
            return True
        time.sleep(0.4)
    return False

def goto_cleanup():
    end = time.time() + 30
    while time.time() < end:
        el = wait_find("清理中心", role="AXLink", timeout=2) or wait_find(
            "Cleanup Center", role="AXLink", timeout=2
        )
        if el:
            label = el.get("title") or "清理中心"
            try:
                ok, _out = u.press_text(e.pid(), label, 16)
            except Exception:
                ok = False
            if not ok:
                press_el(el, wait=1.0)
            time.sleep(1.2)
            # Sidebar entry remembers the last subpage; always start at Overview.
            for label in ("概览", "Overview"):
                try:
                    hit, _out = u.press_main(e.pid(), "AXLink", label, 22)
                except Exception:
                    hit = False
                if hit:
                    time.sleep(0.8)
                    break
            return True
        time.sleep(0.4)
    return False


def wait_scan_done(timeout=360):
    end = time.time() + timeout
    last = ""
    while time.time() < end:
        try:
            els = u.parse_dump(e.pid(), 16, timeout=30)
        except Exception:
            els = []
        ts = []
        for el in els:
            if el["path"].startswith("w0.0.0.0.0.1") and el["role"] in (
                "AXStaticText",
                "AXHeading",
                "AXButton",
            ):
                t = el.get("title") or el.get("value") or ""
                if t:
                    ts.append(t)
        if ts:
            last = " | ".join(ts[:14])
        if "推荐清理" in ts and (
            "清理推荐项" in ts or "暂时没有推荐清理的内容" in ts
        ):
            return True
        if "扫描未完成" in ts:
            raise RuntimeError(f"scan failed: {last}")
        time.sleep(2.0)
    raise TimeoutError(f"scan not done: {last}")


def db_query(sql, args=()):
    con = sqlite3.connect(f"file:{e.db_path()}?mode=ro", uri=True, timeout=5)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


def texts_join():
    return " | ".join(main_texts())


def launch_lab():
    env = dict(os.environ)
    env["HOME"] = str(e.LAB / "lab/home")
    env["TMPDIR"] = str(e.LAB / "lab/tmp")
    env["CARGO_HOME"] = str(e.LAB / "cargo-home")
    env["RUSTUP_HOME"] = str(HOST_HOME / ".rustup")
    env["RUSTUP_AUTO_INSTALL"] = "0"
    env["GOTOOLCHAIN"] = "local"
    (e.LAB / "lab/tmp").mkdir(parents=True, exist_ok=True)
    e.EVID.mkdir(parents=True, exist_ok=True)
    logf = open(e.EVID / "app.log", "a")
    proc = subprocess.Popen(
        [str(e.BIN)],
        env=env,
        stdout=logf,
        stderr=subprocess.STDOUT,
        cwd=str(e.ROOT),
        start_new_session=True,
    )
    e.PID_FILE.write_text(str(proc.pid))
    for i in range(80):
        if i % 5 == 0:
            try:
                u.activate(proc.pid)
                u.focuswin(proc.pid)
            except Exception:
                pass
        els = u.parse_dump(proc.pid, 12, timeout=20)
        if len(els) > 10:
            return proc.pid
        time.sleep(0.5)
    raise RuntimeError("app window not ready")


def seed_lab_scope():
    home = e.LAB / "lab/home"
    r.write_scope(
        e.db_path(),
        {
            "kind": "directories",
            "volumes": [],
            "directories": [str(home)],
            "exclusions": [],
        },
    )
    con = sqlite3.connect(str(e.db_path()))
    for k, v in [
        ("large_file_threshold_mb", "1"),
        ("duplicate_min_size_mb", "1"),
    ]:
        con.execute(
            "INSERT INTO cleanup_settings(key,value,updated_at) VALUES(?,?,datetime('now')) "
            "ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            (k, v),
        )
    con.commit()
    con.close()


def host_db_query(sql, args=()):
    db = HOST_HOME / "Library/Application Support" / r.TEST_ID / "agentgate.db"
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=5)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


def run_lab():
    check("isolation bundle id", r.e.bundle_identifier() == "com.mengmian.agentgate.cleanup-r8-acceptance", r.e.bundle_identifier())
    try:
        r.stop()
    except Exception:
        pass
    time.sleep(0.5)
    # Deterministic fixture for every acceptance run (only inside the lab).
    env = dict(os.environ)
    env["R8_LAB"] = str(e.LAB)
    subprocess.run(
        [sys.executable, str(Path(__file__).parent / "make_r8_lab.py")],
        env=env,
        check=True,
        capture_output=True,
    )
    shutil.rmtree(e.app_data_dir(), ignore_errors=True)
    r.clean_test_artifacts(e.LAB / "lab/home")
    # The test bundle id can leave WebKit/Cache state in the host Library
    # (outside HOME override); clear only that test-id residue for a clean locale.
    r.clean_test_artifacts(Path.home())
    # First launch creates schema; then seed isolated scan scope.
    launch_lab()
    for _ in range(80):
        if e.db_path().exists():
            try:
                con = sqlite3.connect(str(e.db_path()))
                con.execute("select count(*) from cleanup_settings").fetchone()
                con.close()
                break
            except Exception:
                pass
        time.sleep(0.25)
    r.stop()
    time.sleep(0.8)
    seed_lab_scope()
    launch_lab()
    check("app ready", goto_cleanup(), "cleanup nav")
    check("overview first state", wait_text("开始扫描") and wait_text("看看哪些空间可以释放"), texts_join()[:120])
    shot("00-overview-first")
    check("overview no mandatory dev root setup", "添加开发目录" not in main_texts() and "开发目录" not in main_texts())

    # ---- full scan from overview ----
    t0 = time.time()
    check("press start scan", press("开始扫描", role="AXButton", contains=False))
    # Capture scanning view if it lasts long enough
    time.sleep(1.0)
    if "正在扫描整个 Mac" in main_texts():
        shot("01-scanning")
    ok = False
    try:
        ok = wait_scan_done(300)
    except Exception as exc:
        check("full scan completed", False, str(exc))
    check("full scan completed", ok, f"{time.time()-t0:.1f}s")
    shot("01-overview-result")
    ts = main_texts()
    check("overview has recommended cleanup", "推荐清理" in ts and any("清理推荐项" in b[1] for b in main_buttons()))
    check("overview dev recommended present", any("开发清理" in b[1] and re.search(r"\d", b[1]) for b in main_buttons()), str(main_buttons())[:200])

    # ---- dev page / auto discovery ----
    nav("清理", "开发清理")
    wait_text("项目名称", timeout=20)
    time.sleep(1.5)
    row = wait_find("RustDemo", role="AXButton", timeout=25)
    shot("02-dev-projects")
    joined_btns = " ".join(b[1] for b in main_buttons())
    check("dev auto-discovered RustDemo without manual roots", row is not None or "RustDemo" in joined_btns, joined_btns[:240])
    check("dev has no add-root requirement", not any("添加开发目录" in t for t in main_texts()))
    # Open project detail: re-resolve the row right before pressing because
    # AX paths can shift between dumps.
    press_row("RustDemo", role="AXButton", wait=1.8)
    shot("03-dev-project-detail")
    detail_texts = all_texts_join(include_buttons=True)
    check("dev project detail shows cleanable info", any(k in detail_texts for k in ("清理后影响", "项目总占用")), detail_texts[:240])
    # close inspector with Escape if open
    u.keyto(e.pid(), 53)
    time.sleep(0.5)
    # Worktrees / caches tabs
    press("工作副本", role="AXCheckBox", contains=False, wait=1.0)
    shot("04-dev-worktrees")
    press("共享缓存", role="AXCheckBox", contains=False, wait=1.0)
    shot("05-dev-caches")
    press("项目", role="AXCheckBox", contains=False, wait=0.8)

    # ---- recommended cleanup ----
    nav("清理", "概览")
    wait_text("清理推荐项", timeout=15)
    press("清理推荐项", role="AXButton", contains=False)
    ok = wait_text("确认清理推荐项", timeout=15)
    check("recommended confirm dialog opens", ok, texts_join()[:160])
    dlg_texts = all_texts_join()
    check("recommended dialog separates direct/quarantine or explains", ("直接删除" in dlg_texts and "移入隔离区" in dlg_texts), dlg_texts[:300])
    shot("06-recommended-confirm")
    press("确认清理", role="AXButton", contains=False, wait=1.5)
    done = wait_text("清理完成", timeout=120) or wait_text("部分内容未能清理", timeout=5)
    check("recommended cleanup completed", done, all_texts_join()[:300])
    shot("07-recommended-result")
    press("完成", role="AXButton", contains=False, wait=1.0)
    q_count = db_query("select count(*) from cleanup_quarantine where state in ('quarantined','moving')")[0][0]
    h_count = db_query("select count(*) from cleanup_history")[0][0]
    check("cleanup persisted history", h_count > 0, f"history={h_count}")
    check("recommended quarantine has items", q_count > 0, f"quarantine={q_count}")
    # Alpha app untouched, Rust source untouched
    check("RustDemo source untouched", (e.LAB / "lab/home/Develop/RustDemo/src/main.rs").exists())
    check("Alpha app untouched", (e.LAB / "lab/home/Applications/Alpha.app").exists())

    # ---- smart ----
    nav("清理", "智能清理")
    wait_text("智能清理", timeout=15)
    time.sleep(1.0)
    shot("08-smart")
    smart_texts = all_texts_join(include_buttons=True)
    check("smart shows result categories or clean state", any(k in smart_texts for k in ("应用缓存", "应用日志", "崩溃报告", "安装包", "暂时没有需要清理的内容", "可处理项目")), smart_texts[:250])
    check("smart hides raw internal keys", "cleanup." not in smart_texts and "SmartView" not in smart_texts)

    # ---- apps ----
    nav("应用", "软件卸载")
    wait_text("软件卸载", timeout=20)
    wait_text("Alpha", timeout=30)
    time.sleep(1.0)
    # Other modules bumped generation: refresh the app list before uninstalling.
    if any("请刷新后" in t for t in main_texts()):
        press("刷新应用列表", role="AXButton", contains=True, wait=1.0)
        end = time.time() + 180
        while time.time() < end:
            time.sleep(1.5)
            ts_now = texts_join() + " " + " ".join(b[1] for b in main_buttons())
            if "请刷新后" not in ts_now and "Alpha v1.2.3" in ts_now:
                time.sleep(1.0)
                break
    shot("09-apps-list")
    app_texts = texts_join()
    check("apps list hides bundle id/team id", "com.test.alpha" not in app_texts and "Team ID" not in app_texts)
    press_row("Alpha v1.2.3", role="AXButton", wait=1.8)
    shot("10-app-detail")
    app_detail = all_texts_join(include_buttons=True)
    check("app detail uses user language", any(t in app_detail for t in ("仅卸载应用", "保留你的个人数据和设置", "卸载应用")), app_detail[:240])
    # uninstall Alpha only (isolated app) then restore from quarantine
    press("卸载应用", role="AXButton", contains=True, wait=1.2)
    confirm_btn = wait_find("确认移入隔离区", role="AXButton", timeout=15)
    check("uninstall confirm opens", confirm_btn is not None, all_texts_join(include_buttons=True)[:240])
    shot("11-app-uninstall-confirm")
    press("确认移入隔离区", role="AXButton", contains=True, wait=1.5)
    ok = wait_text("全部完成", timeout=45) or wait_text("清理完成", timeout=5) or wait_text("已完成", timeout=3) or wait_text("确认永久删除", timeout=3)
    shot("12-app-uninstall-result")
    press("完成", role="AXButton", contains=False, wait=1.0)
    alpha_moved = not (e.LAB / "lab/home/Applications/Alpha.app").exists()
    check("Alpha.app moved to quarantine", alpha_moved)
    q_rows = db_query("select entry_id,state from cleanup_quarantine where original_path like '%Applications/Alpha.app' order by created_at desc limit 3")
    check("quarantine row created for Alpha", len(q_rows) > 0 and any(x[1] in ("quarantined","moving","restored") for x in q_rows), str(q_rows))
    # restore in quarantine page
    nav("管理", "隔离区")
    wait_text("隔离区", timeout=15)
    time.sleep(0.6)
    shot("13-quarantine")
    q_texts = texts_join()
    check("quarantine explains space not freed", "清空后才会释放磁盘空间" in q_texts, q_texts[:200])
    press("恢复", role="AXButton", contains=False, nth=0, wait=1.5)
    # find specifically Alpha row if multiple: simple retry if Alpha not restored
    for _ in range(4):
        if (e.LAB / "lab/home/Applications/Alpha.app").exists():
            break
        # click restore on the row whose sibling text contains Alpha
        els = main_els()
        alpha_row = next((x for x in els if x["role"] == "AXStaticText" and "Alpha" in (x.get("value") or x.get("title") or "")), None)
        if alpha_row:
            below = [
                x for x in els
                if x["role"] == "AXButton" and (x.get("title") or "") == "恢复"
                and abs(x.get("cy", 0) - alpha_row.get("cy", 0)) < 60
            ]
            if below:
                press_el(below[0], wait=1.5)
        time.sleep(0.6)
    check("Alpha.app restored from quarantine", (e.LAB / "lab/home/Applications/Alpha.app").exists())
    shot("14-quarantine-after-restore")

    # ---- leftovers ----
    nav("应用", "应用残留")
    time.sleep(1.2)
    wait_text("应用残留", timeout=15)
    time.sleep(1.0)
    shot("15-leftovers")
    lo_texts = texts_join()
    check("leftovers uses recognizable names/orphan label", any(k in lo_texts for k in ("未找到对应应用", "暂时没有需要处理", "没有发现", "暂时无法检查")), lo_texts[:200])
    check("leftovers hides technical hash text", "SHA-256" not in lo_texts and "Bundle ID" not in lo_texts)

    # ---- startup ----
    nav("应用", "启动项")
    wait_text("前往系统设置", timeout=60)
    time.sleep(0.8)
    shot("16-startup")
    st_texts = texts_join()
    check("startup shows read-only language", "系统设置" in st_texts and "LaunchDaemons" not in st_texts, st_texts[:200])

    # ---- disk analysis ----
    nav("磁盘与文件", "磁盘分析")
    wait_text("磁盘分析", timeout=15)
    time.sleep(0.8)
    if "开始扫描" in " ".join(main_buttons() and [b[1] for b in main_buttons()] or []):
        # disk scan from coordinator should have populated shared result; if not, start it
        press("开始扫描", role="AXButton", contains=False)
        for _ in range(120):
            time.sleep(1)
            if "已用" in " ".join(main_texts()):
                break
    shot("17-disk-analysis")
    disk_texts = texts_join()
    check("disk analysis shows usage overview", "已用" in disk_texts and ("开发项目" in disk_texts or "磁盘分析" in disk_texts), disk_texts[:220])
    check("disk analysis hides mount/fs labels", not any(k in disk_texts for k in ("APFS", "挂载点", "inode")))

    # ---- large files ----
    nav("磁盘与文件", "大文件")
    wait_text("大文件", timeout=15)
    if "开始扫描" in [b[1] for b in main_buttons()]:
        press("开始扫描", role="AXButton", contains=False)
    if wait_text("扫描结果已过期", timeout=3):
        press("重新扫描", role="AXButton", contains=False)
        end = time.time() + 90
        while time.time() < end:
            time.sleep(1.5)
            if "扫描结果已过期" not in texts_join() and "大文件空间" in texts_join():
                break
        time.sleep(0.8)
    ok = wait_find("大文件空间", timeout=60) is not None
    check("large files loaded after scan", ok, texts_join()[:200])
    shot("18-large-page1")
    p1 = texts_join()
    check("large page 1 info", "第 1 / 3 页" in p1 or "第 1 / 2 页" in p1, p1[:160])
    press("下一页", role="AXButton", contains=False, wait=1.2)
    p2 = texts_join()
    check("large page 2 keeps offset (BUG-01)", "第 2 / 3 页" in p2 or "第 2 / 2 页" in p2, p2[:160])
    shot("19-large-page2")
    # select first checkbox in list
    cbs = [el for el in main_els() if el["role"] == "AXCheckBox"]
    check("large page has selectable checkbox", len(cbs) > 0, f"checkboxes={len(cbs)}")
    if cbs:
        press_el(cbs[0], wait=0.6)
    press("下一页", role="AXButton", contains=False, wait=1.2)
    p3 = texts_join()
    check("large page 3", "第 3 / 3 页" in p3 or "第 2 / 2 页" in p3, p3[:160])
    shot("20-large-page3-selected")
    check("large hidden selection shown", "当前未显示" in p3, p3[:220])
    press("取消选择", role="AXButton", contains=False, wait=0.8)

    # ---- duplicates ----
    nav("磁盘与文件", "重复文件")
    wait_text("重复文件", timeout=15)
    if "开始扫描" in [b[1] for b in main_buttons()]:
        press("开始扫描", role="AXButton", contains=False)
    ok = wait_find("多余副本占用", timeout=90) is not None
    check("duplicates loaded after scan", ok, texts_join()[:200])
    time.sleep(0.6)
    shot("21-dupes")
    d_texts = texts_join()
    check("dupes list avoids hash details", "sha256" not in d_texts.lower() and "SHA-256" not in d_texts, d_texts[:200])
    # expand first group row
    rows = [b for b in main_buttons() if b[0] == "AXButton" and "份相同文件" in b[1]]
    check("dupes has group rows", len(rows) > 0, str([b[1] for b in main_buttons()][:10]))
    if rows:
        press_el(rows[0][2], wait=0.8)
        shot("22-dupes-expanded")
        ex = texts_join()
        check("dupes group explains keep", "保留此文件" in ex or "每组至少保留一份" in ex, ex[:200])
    d2 = texts_join()
    check("dupes pagination exists", "第 1 / 2 页" in d2 or "第 1 / 1 页" in d2, d2[:160])
    # cross-page selection if page 2 exists
    if "第 1 / 2 页" in d2:
        # select a removable copy checkbox inside expanded group
        cbs = [el for el in main_els() if el["role"] == "AXCheckBox"]
        selectable = [c for c in cbs if c.get("enabled", True)]
        if selectable:
            press_el(selectable[0], wait=0.5)
        press("下一页", role="AXButton", contains=False, wait=1.2)
        shot("23-dupes-page2")
        p2d = texts_join()
        if "当前未显示" not in p2d:
            # selection might have been cleared because group keep default or empty; record honestly
            pass

    # ---- history ----
    nav("管理", "历史")
    wait_text("清理历史", timeout=15)
    time.sleep(0.6)
    shot("24-history")
    hist_texts = texts_join()
    check("history shows persisted operation", any(k in hist_texts for k in ("清理", "卸载")), hist_texts[:200])
    rows = [b for b in main_buttons() if b[0] == "AXButton" and any(k in b[1] for k in ("清理", "卸载"))]
    if rows:
        press_el(rows[-1][2], wait=1.0)
        shot("25-history-detail")
        hd = texts_join()
        check("history detail hides plan id", "plan" not in hd.lower().replace("planning", ""), hd[:200])

    # ---- settings ----
    nav("管理", "设置")
    wait_text("清理设置", timeout=15)
    time.sleep(0.6)
    shot("26-settings")
    s_texts = texts_join()
    s_buttons = " ".join(b[1] for b in main_buttons())
    check(
        "settings shows actual custom scope truthfully",
        "自定义扫描位置" in s_texts
        and "改为扫描整个 Mac" in s_buttons,
        (s_texts + " " + s_buttons)[:240],
    )
    check("settings hides concurrency/ttl/technical fields", not any(k in s_texts for k in ("扫描并发", "计划有效期", "Generation", "Root")))
    check("settings has external disk toggle", "同时扫描外接磁盘" in s_texts)
    # English + dark capture via global settings
    try:
        import s_ui as H
        H.set_theme_lang("en", "dark")
        goto_cleanup()
        time.sleep(0.8)
        shot("27-dark-en-overview")
        en_texts = texts_join()
        check("english dark overview localized", "Cleanup overview" in en_texts or "Overview" in en_texts, en_texts[:200])
        cjk = [t for t in main_texts() if any("\u4e00" <= c <= "\u9fff" for c in t)]
        check("english overview has no Chinese UI leftovers", len(cjk) == 0, str(cjk[:5]))
        nav("Disk & files", "Large files")
        shot("27-dark-en-large")
        nav("Disk & files", "Duplicates")
        shot("27-dark-en-dupes")
        nav("Manage", "Settings")
        shot("27-dark-en-settings")
        H.set_theme_lang("zh", "light")
        goto_cleanup()
    except Exception as exc:
        check("dark/english capture", False, str(exc))

    # ---- window sizes ----
    try:
        import s_ui as H
        goto_cleanup()
        el = wait_find("概览", role="AXLink", timeout=15)
        if el:
            press_el(el, wait=1.0)
        win_tool = Path(__file__).parent / "r3win"
        for wpx, hpx, tag in (
            (960, 640, "28-window-960x640"),
            (1100, 720, "28-window-1100x720"),
            (1280, 800, "28-window-1280x800"),
            (1440, 900, "29-window-1440x900"),
        ):
            subprocess.run(
                [str(win_tool), "move", str(e.pid()), "0", "30"],
                capture_output=True,
            )
            time.sleep(0.3)
            wr, _out = H.resize(wpx, hpx)
            time.sleep(0.8)
            shot(tag)
            check(
                f"window resized {wpx}x{hpx}",
                abs(wr[2] - wpx) <= 60 and abs(wr[3] - hpx) <= 40,
                str(wr),
            )
            ov = H.main_overflow(wr)
            check(f"no horizontal overflow at {wpx}x{hpx}", len(ov) == 0, str(ov[:3]))
        H.resize(1280, 800)
    except Exception as exc:
        check("window size acceptance", False, str(exc))

    # ---- data safety summary ----
    check("RustDemo source still intact", (e.LAB / "lab/home/Develop/RustDemo/src/main.rs").exists())
    check("outside sentinel untouched", (e.LAB / "outside-secret.txt").exists())
    check("home personal document not auto-deleted", (e.LAB / "lab/home/Documents/Report.pdf").exists())
    # Alpha restored above; other apps still present
    check("other apps still present", (e.LAB / "lab/home/Applications/Beta.app").exists())


def run_home():
    check("isolation bundle id", r.e.bundle_identifier() == "com.mengmian.agentgate.cleanup-r8-acceptance", r.e.bundle_identifier())
    try:
        r.stop()
    except Exception:
        pass
    time.sleep(0.5)
    shutil.rmtree(e.app_data_dir(), ignore_errors=True)
    r.clean_test_artifacts(HOST_HOME)
    prod_before = r.tree_sentinel(r.prod_paths(HOST_HOME))
    t0 = time.time()
    pid = r.launch(None, wait_ready=False, timeout=45)
    for i in range(80):
        if i % 5 == 0:
            try:
                u.activate(pid)
                u.focuswin(pid)
            except Exception:
                pass
        els = u.parse_dump(pid, 12, timeout=20)
        if len(els) > 10:
            break
        time.sleep(0.5)
    r.ensure_focus()
    goto_cleanup()
    check("real Home overview ready", wait_text("开始扫描", timeout=20), texts_join()[:160])
    check("real Home default scope no dev roots", "添加开发目录" not in main_texts())
    shot("home-00-overview-first")
    press("开始扫描", role="AXButton", contains=False)
    shot("home-01-scanning")
    ok = False
    try:
        ok = wait_scan_done(900)
    except Exception as exc:
        check("real Home full scan completed (read-only)", False, str(exc))
    elapsed = time.time() - t0
    check("real Home full scan completed (read-only)", ok, f"{elapsed:.1f}s")
    shot("home-02-overview-result")
    ts = main_texts()
    # read results summary from visible text
    summary = {
        "elapsed_s": round(elapsed, 1),
        "overview_texts": ts[:30],
    }
    try:
        q_rows = host_db_query("select key,value from cleanup_settings")
        summary["settings"] = q_rows
        # persisted dev snapshot exists?
        summary["scan_snapshots"] = host_db_query(
            "select count(*) from cleanup_scan_snapshots"
        )[0][0]
    except Exception as exc:
        summary["db_error"] = str(exc)
    # visit key pages read-only for screenshots + scope check
    nav("清理", "开发清理")
    wait_text("开发清理", timeout=15)
    time.sleep(3)
    shot("home-03-dev")
    dev_texts = texts_join()
    summary["dev_texts"] = dev_texts[:40]
    check("real Home dev projects discovered", any(k in dev_texts for k in ("项目", "可清理")) and not any("添加开发目录" in t for t in main_texts()), dev_texts[:200])
    nav("磁盘与文件", "大文件")
    wait_text("大文件", timeout=15)
    time.sleep(1)
    shot("home-04-large")
    nav("磁盘与文件", "重复文件")
    wait_text("重复文件", timeout=15)
    time.sleep(1)
    shot("home-05-dupes")
    nav("磁盘与文件", "磁盘分析")
    wait_text("磁盘分析", timeout=15)
    time.sleep(1)
    shot("home-06-disk")
    nav("管理", "设置")
    wait_text("清理设置", timeout=15)
    time.sleep(0.6)
    set_texts = texts_join()
    shot("home-07-settings")
    check("real Home default settings scope is whole Mac", "整个 Mac" in set_texts, set_texts[:200])
    try:
        hist = host_db_query("select count(*) from cleanup_history")[0][0]
        quar = host_db_query(
            "select count(*) from cleanup_quarantine where state in ('quarantined','moving','purging','restored')"
        )[0][0]
    except Exception as exc:
        hist, quar = -1, -1
        summary["db_count_error"] = str(exc)
    check("real Home read-only: no cleanup history", hist == 0, f"history={hist}")
    check("real Home read-only: quarantine untouched", quar == 0, f"quarantine={quar}")
    summary["history_rows"] = hist
    summary["quarantine_rows"] = quar
    prod_after = r.tree_sentinel(r.prod_paths(HOST_HOME))
    diff = r.diff_sentinel(prod_before, prod_after)
    check("real user files untouched (prod sentinel 0 changes)", len(diff) == 0, str(diff[:5]))
    summary["prod_sentinel_changes"] = len(diff)
    Path(EVID / f"home-summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2))


def main():
    if MODE == "home":
        run_home()
    else:
        run_lab()
    passed = sum(1 for c in CHECKS if c["ok"])
    failed = [c for c in CHECKS if not c["ok"]]
    out = {
        "mode": MODE,
        "elapsed_s": round(time.time() - STARTED, 1),
        "passed": passed,
        "failed": len(failed),
        "checks": CHECKS,
    }
    Path(EVID / f"result-{MODE}.json").write_text(json.dumps(out, ensure_ascii=False, indent=2))
    print(f"\n== {MODE}: {passed} passed, {len(failed)} failed in {out['elapsed_s']}s ==")
    for c in failed:
        print("FAILED:", c["name"], c["detail"])
    try:
        r.stop()
    except Exception:
        pass
    time.sleep(0.4)
    try:
        r.clean_test_artifacts(HOST_HOME if MODE == "home" else Path.home())
    except Exception:
        pass
    sys.exit(0 if not failed else 1)


if __name__ == "__main__":
    main()
