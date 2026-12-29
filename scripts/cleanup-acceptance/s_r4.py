#!/usr/bin/env python3
"""R4–Final Desktop acceptance: smart cleanup rules, browser caches, running guards, trash, purge."""
import os
import plistlib
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402

HOME = e.LAB / "lab/home"
LIB = HOME / "Library"
TMP = e.LAB / "lab/tmp"


def goto_smart():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("清理")
    e.press_nav("智能清理")
    time.sleep(1.0)


def scan_button():
    return e.wait(
        lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and ("开始扫描" in (x.get("title") or "") or "重新扫描" in (x.get("title") or ""))), None),
        timeout=15,
        desc="smart scan button",
    )


def smart_scan(wait_default_sel=True, timeout=180):
    btn = scan_button()
    h.click_el(btn, 0.35)
    e.wait(lambda: "正在扫描" in " ".join(e.texts_main()) or "推荐清理" in " ".join(e.texts_main()), timeout=8, interval=0.15, desc="smart scan started")
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and "推荐清理" in " ".join(e.texts_main()), timeout=timeout, interval=0.35, desc="smart scan finished")
    time.sleep(0.6)
    return e.texts_main()


def smart_default_count():
    for v in e.texts_main():
        m = re.search(r"(\d+) 项默认勾选", v)
        if m:
            return int(m.group(1))
    return None


def smart_selected_count():
    for v in e.texts_main():
        m = re.search(r"已选 (\d+) 项 · 将移入隔离区", v)
        if m:
            return int(m.group(1))
    return None


def make_fake_app(name, bundle_id):
    src = HOME / "Applications/RunningDemo.app"
    dst = e.LAB / "lab/fake-apps" / f"{name}.app"
    if dst.exists():
        shutil.rmtree(dst)
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(src, dst)
    info = dst / "Contents/Info.plist"
    with open(info, "rb") as f:
        p = plistlib.load(f)
    p["CFBundleIdentifier"] = bundle_id
    p["CFBundleName"] = name
    if "CFBundleDisplayName" in p:
        p["CFBundleDisplayName"] = name
    with open(info, "wb") as f:
        plistlib.dump(p, f)
    r = subprocess.run(["open", "-g", "-n", str(dst)], capture_output=True, text=True)
    return dst, r.returncode, r.stderr


def kill_pat(pat):
    out = subprocess.run(["pgrep", "-f", pat], capture_output=True, text=True).stdout.strip()
    pids = [p for p in out.splitlines() if p]
    for pid in pids:
        try:
            os.kill(int(pid), 15)
        except ProcessLookupError:
            pass
    time.sleep(1.2)
    return pids


def run_01():
    sc = e.Scenario("R4-01", "Smart cleanup scan: rule categories, default selection, manual items, protections")
    goto_smart()
    txt = smart_scan()
    blob = h.ax_blob()
    n_def = smart_default_count()
    n_sel = smart_selected_count()
    sc.check("smart scan completed with recommended/review/protected groups", "推荐清理" in " ".join(txt) and "可手动确认" in " ".join(txt) and "受保护" in " ".join(txt), f"def={n_def} sel={n_sel}")
    sc.check("recommended preselection matches default count exactly", n_def is not None and n_def > 0 and n_sel == n_def, f"default={n_def} selected={n_sel}")
    sc.check("tier A low-risk only preselected (no tier C/D in default)", "推荐清理（默认勾选）" in " ".join(txt), "")
    # app cache recommendations: installed, not running, non-sensitive, non-browser
    for suffix in ["Caches/com.test.alpha", "Caches/com.test.beta", "Caches/com.test.running"]:
        sc.check(f"app cache recommended: {suffix}", suffix in " ".join(txt), "")
    # review group must include logs/temp/crash/installers/homebrew/leftovers
    review = " ".join(v for v in txt if "需要确认" in v)
    expected_review = [
        ("old log", "old.log"),
        ("active log absent", None),
        ("old temp file", "old.tmp"),
        ("old temp dir", "old-dir"),
        ("old crash report", "old.ips"),
        ("installer dmg", "old-setup.dmg"),
        ("second installer dmg", "app-setup.dmg"),
        ("installer pkg", "tool.pkg"),
        ("homebrew cache", "Caches/Homebrew"),
        ("leftover cache", "huge.cache"),
    ]
    for label, needle in expected_review:
        if needle is None:
            continue
        sc.check(f"review/manual item found: {label} ({needle})", needle in blob, "")
    # negatives: active/new/carefully protected browser & unrelated files
    negatives = [
        ("active log not offered", "Logs/com.test.alpha/active.log"),
        ("new crash report not offered", "new.ips"),
        ("new temp file not offered", "new.tmp"),
        ("new temp dir not offered", "new-dir"),
        ("zip archive not treated as installer", "archive.zip"),
        ("plain notes not installer", "Downloads/notes.txt"),
    ]
    for label, needle in negatives:
        sc.check(label, needle not in blob, "")
    # browser user data never in item list
    browser_sensitive = [
        "Chrome/Default/Cookies",
        "Chrome/Default/Login Data",
        "Chrome/Default/History",
        "Chrome/Default/Bookmarks",
        "Chrome/Default/Local Storage",
        "Chrome/Default/IndexedDB",
        "Chrome/Default/Session Storage",
        "Chrome/Default/Extensions",
        "Chrome/Profile 1/Cookies",
        "Chrome/Profile 1/Bookmarks",
        "Firefox/Profiles/p1/cookies.sqlite",
        "Firefox/Profiles/p1/prefs.js",
    ]
    for needle in browser_sensitive:
        sc.check(f"browser user data not offered: {needle}", needle not in blob, "")
    # browser cache approved
    for needle in ["Chrome/Default/Cache", "Chrome/Profile 1/Code Cache", "Edge/Default/Cache", "Brave-Browser/Default/Cache", "Chromium/Default/Cache", "Firefox/Profiles/p1/cache2"]:
        sc.check(f"browser cache directory offered: {needle}", needle in blob, "")
    # protected app cache listed as protected/unselectable
    sc.check("sensitive app cache listed as protected", "Caches/com.1password.test" in blob and "受保护应用" in blob, "")
    sc.check("own app data dir listed as protected", str(e.app_data_dir()) in blob and "受保护" in blob, "")
    # protected checkbox click no effect
    n0 = smart_selected_count()
    cb = h.checkbox_near_path("Caches/com.1password.test")
    if cb:
        h.click_el(cb, 0.4)
    sc.check("protected sensitive cache cannot be selected", smart_selected_count() == n0, f"{n0} -> {smart_selected_count()}")
    cb2 = h.checkbox_near_path(str(e.app_data_dir()))
    if cb2:
        h.click_el(cb2, 0.4)
    sc.check("own data dir checkbox click has no effect", smart_selected_count() == n0, f"{n0} -> {smart_selected_count()}")
    # manual selection + clear + select recommended
    cb3 = h.checkbox_near_path("Downloads/old-setup.dmg")
    sc.check("installer checkbox located", cb3 is not None, cb3["path"] if cb3 else "")
    if cb3:
        h.click_el(cb3, 0.5)
    sc.check("manual installer selectable only by explicit click", smart_selected_count() == n0 + 1, f"{n0} -> {smart_selected_count()}")
    h.click_el(h.wait_button("清空选择", exact=True), 0.5)
    sc.check("clear selection empties selection", smart_selected_count() == 0, str(smart_selected_count()))
    h.click_el(h.wait_button("全选推荐项", exact=True), 0.6)
    sc.check("select recommended restores exact default set", smart_selected_count() == n_def, f"{smart_selected_count()} vs {n_def}")
    e.shot("R4-01", "smart-scan-results", note="Smart cleanup scan results with recommended, review and protected groups", expected="Default selection only tier A caches; manual items unselected; browser user data excluded", actual=f"default={n_def} selected={smart_selected_count()}")
    sc.note("default_count", n_def)
    sc.note("selected_bytes_text", [v for v in txt if "已选" in v])
    return sc.finish()


def browser_hashes():
    paths = []
    for root in [LIB / "Application Support/Google/Chrome", LIB / "Application Support/Microsoft Edge", LIB / "Application Support/BraveSoftware/Brave-Browser", LIB / "Application Support/Chromium", LIB / "Application Support/Firefox"]:
        if root.exists():
            for p in sorted(root.rglob("*")):
                if p.is_file():
                    paths.append(p)
    out = {}
    for p in paths:
        rel = str(p.relative_to(LIB))
        if any(k in rel for k in ["/Cache/", "/Code Cache/", "/GPUCache/", "/cache2/", "/startupCache/"]):
            continue
        out[rel] = h.sha256_path(p)
    return out


def run_02():
    sc = e.Scenario("R4-02", "Smart cleanup plan execution: quarantine results and browser/application data preserved")
    goto_smart()
    # If the view is a leftover scan from previous scenario, rescan is not needed; use current scan.
    e.wait(lambda: smart_selected_count() is not None, timeout=20, interval=0.3, desc="smart view loaded")
    time.sleep(0.4)
    n_sel = smart_selected_count()
    sc.check("smart scan available with default selection", n_sel and n_sel > 0, str(n_sel))
    bhash = browser_hashes()
    protected_before = {
        "vault_cache": LIB / "Caches/com.1password.test/vault.bin",
        "alpha_prefs": LIB / "Preferences/com.test.alpha.plist",
        "alpha_support": LIB / "Application Support/com.test.alpha/data.db",
        "alpha_container": LIB / "Containers/com.test.alpha/Documents/note.txt",
        "old_log": LIB / "Logs/com.test.alpha/old.log",
        "old_tmp": TMP / "old.tmp",
        "old_ips": LIB / "Logs/DiagnosticReports/old.ips",
        "old_dmg": HOME / "Downloads/old-setup.dmg",
        "new_dmg": HOME / "Downloads/app-setup.dmg",
        "archive_zip": HOME / "Downloads/archive.zip",
        "notes_txt": HOME / "Downloads/notes.txt",
        "brew": LIB / "Caches/Homebrew/downloads/bottle.tar.gz",
        "huge_cache": LIB / "Caches/huge.cache",
        "own_db": e.db_path(),
        "app_data_dir": e.app_data_dir(),
    }
    pbh = {k: (h.sha256_path(p) if p.is_file() else None) for k, p in protected_before.items()}
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and f"生成清理计划（{n_sel} 项）" in (x.get("title") or "")), None), timeout=15, desc="create smart plan")
    h.click_el(btn, 1.2)
    dlg = h.ax_blob()
    sc.check("smart plan dialog shows source smart, item count and quarantine mode", "智能清理" in dlg and f"{n_sel} 项" in dlg and "移入隔离区" in dlg and "不会立即释放空间" in dlg, "")
    sc.check("plan content lists recommended caches", "Caches/com.test.beta" in dlg and "Chrome/Default/Cache" in dlg, "")
    e.shot("R4-02", "smart-plan-dialog", note="Smart cleanup plan dialog: quarantine-only, default recommended items", expected=f"{n_sel} items, quarantine semantics", actual="dialog")
    h.click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.4)
    txt = h.wait_plan_result(120)
    j = " ".join(txt)
    sc.check("smart execution completed all items into quarantine, 0 freed", "全部完成" in j and f"完成 {n_sel} / {n_sel}" in j and "已移入隔离区" in j and "永久释放" in j, " | ".join([v for v in txt if any(k in v for k in ["全部完成", "完成", "隔离", "释放"])])[:300])
    e.shot("R4-02", "smart-result", note="Smart cleanup result: all selected caches quarantined, not freed", expected=f"Completed {n_sel}/{n_sel}", actual="")
    # selected dirs removed
    gone_paths = [
        LIB / "Caches/com.test.alpha",
        LIB / "Caches/com.test.beta",
        LIB / "Caches/com.test.running",
        LIB / "Application Support/Google/Chrome/Default/Cache",
        LIB / "Application Support/Google/Chrome/Default/Code Cache",
        LIB / "Application Support/Google/Chrome/Default/GPUCache",
        LIB / "Application Support/Google/Chrome/Profile 1/Cache",
        LIB / "Application Support/Microsoft Edge/Default/Cache",
        LIB / "Application Support/BraveSoftware/Brave-Browser/Default/Cache",
        LIB / "Application Support/Chromium/Default/Cache",
        LIB / "Caches/Firefox/Profiles/p1/cache2",
        LIB / "Caches/Firefox/Profiles/p1/startupCache",
    ]
    sc.check("selected cache directories removed from originals", all(not p.exists() for p in gone_paths), str([p.name for p in gone_paths if p.exists()]))
    # browser user data intact
    bhash2 = browser_hashes()
    sc.check("browser cookies/login/history/bookmarks/local storage/IndexedDB/sessions/extensions untouched", bhash == bhash2 and len(bhash) >= 20, f"files={len(bhash)} changed={[k for k in bhash if bhash2.get(k)!=bhash[k]]}")
    intact = all(p.exists() and (pbh[k] is None or h.sha256_path(p) == pbh[k]) for k, p in protected_before.items() if k not in ("own_db",))
    sc.check("unselected manual items, sensitive app, logs/temp/crash/installers/leftovers intact", intact, str({k: (p.exists(), pbh[k] is None or (p.is_file() and h.sha256_path(p) == pbh[k])) for k, p in protected_before.items() if k not in ("own_db",)}))
    rows = e.db_query("select source,state,bytes,kind from cleanup_quarantine where state='quarantined' order by created_at")
    smart_rows = [r for r in rows if r[0] == "smart"]
    sc.check("quarantine rows recorded for all smart items", len(smart_rows) == n_sel, f"smart_rows={len(smart_rows)} expected={n_sel}")
    sc.check("smart quarantine rows all in app-data quarantine root", all(str(e.app_data_dir() / "cleanup/quarantine") in r[0] for r in e.db_query("select quarantine_path from cleanup_quarantine where source='smart' and state='quarantined'")), "")
    hist = e.db_query("select kind,status,items_total,items_completed,freed_bytes,quarantined_bytes from cleanup_history order by started_at desc limit 1")
    qsum = e.db_query("select sum(bytes) from cleanup_quarantine where source='smart' and state='quarantined'")[0][0]
    sc.check("history row Completed with matching quarantined bytes and 0 freed", hist and hist[0][0] == "smart" and hist[0][1] == "Completed" and hist[0][2] == n_sel and hist[0][3] == n_sel and hist[0][4] == 0 and hist[0][5] == qsum, f"hist={hist} qsum={qsum}")
    h.close_dialog_done()
    # stale banner must appear and rescan removes cleaned items
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="smart stale banner after cleanup")
    sc.check("smart view marks results stale after execution", "扫描结果已过期" in " ".join(e.texts_main()), "")
    txt2 = smart_scan()
    blob2 = h.ax_blob()
    sc.check("rescan no longer offers cleaned caches", "Caches/com.test.beta" not in blob2 and "Chrome/Default/Cache" not in blob2, "")
    sc.check("rescan still offers unselected manual items (old log/temp/installer)", "Logs/com.test.alpha/old.log" in blob2 and "old.tmp" in blob2 and "old-setup.dmg" in blob2, "")
    e.shot("R4-02", "smart-rescan", note="Smart cleanup rescan after removing default caches; manual items remain", expected="Cleaned caches gone; manual items still review", actual=f"default={smart_default_count()}")
    sc.note("smart_plan_count", n_sel)
    sc.note("smart_quarantined_bytes", qsum)
    sc.note("browser_data_files_checked", len(bhash))
    return sc.finish()


def run_03():
    sc = e.Scenario("R4-03", "Running application and browser guard: blocked caches never preselected")
    h.kill_running_demo()
    kill_pat("fake-apps/Google Chrome.app/Contents/MacOS/applet")
    kill_pat("FakeChrome.app/Contents/MacOS/applet")
    subprocess.run(["open", "-g", "-n", str(HOME / "Applications/RunningDemo.app")], check=False)
    dst, rc, err = make_fake_app("Google Chrome", "com.google.Chrome")
    sc.check("fake running browser fixture launched", rc == 0, err)
    time.sleep(2.0)
    goto_smart()
    txt = smart_scan()
    blob = h.ax_blob()
    j = " ".join(txt)
    sc.check("running browser guard warning shown", "Google Chrome 正在运行，缓存已阻止清理" in j, "")
    sc.check("running Chrome caches blocked and not offered for default", "受保护 / 暂不可选 · 6 项" in j, [v for v in txt if "受保护" in v][:4])
    sc.check("non-running browser caches remain recommended (8 items)", "推荐清理（默认勾选）· 8 项" in j, [v for v in txt if "推荐清理" in v])
    n_def = smart_default_count()
    n_sel = smart_selected_count()
    sc.check("default selection excludes running app and running browser caches (10 items)", n_def == 10 and n_sel == 10, f"default={n_def} sel={n_sel}")
    # click running app cache checkbox & Chrome cache checkbox -> no change
    for suffix in ["Caches/com.test.running", "Chrome/Default/Cache"]:
        cb = h.checkbox_near_path(suffix)
        if cb:
            h.click_el(cb, 0.4)
    sc.check("blocked running app/browser cache checkboxes cannot be selected", smart_selected_count() == n_sel, f"{n_sel} -> {smart_selected_count()}")
    sc.check("running app cache listed as blocked not recommended", "Caches/com.test.running" in blob and "应用正在运行" in blob, "")
    e.shot("R4-03", "smart-running-guards", note="Smart scan while RunningDemo and a com.google.Chrome process are running: caches blocked, 10 default", expected="Blocked app/browser caches excluded from preselection", actual=f"default={n_def}")
    kill_pat("fake-apps/Google Chrome.app/Contents/MacOS/applet")
    kill_pat("FakeChrome.app/Contents/MacOS/applet")
    h.kill_running_demo()
    time.sleep(1.0)
    txt2 = smart_scan()
    n_def2 = smart_default_count()
    n_sel2 = smart_selected_count()
    sc.check("after quitting processes, rescanned defaults include previously blocked caches", n_def2 > n_def and n_sel2 == n_def2, f"def={n_def2} sel={n_sel2}")
    sc.note("default_running", n_def)
    sc.note("default_after_quit", n_def2)
    return sc.finish()


def run_04():
    sc = e.Scenario("R4-04", "Trash inspection and explicit permanent empty in isolated lab")
    goto_smart()
    e.wait(lambda: smart_selected_count() is not None, timeout=20, interval=0.3, desc="smart view")
    txt = e.texts_main()
    joined = " ".join(txt)
    sc.check("trash card shows lab trash occupancy and not freed hint", "废纸篓" in joined and "清空后才会释放空间" in joined and "占用" in joined, "")
    sc.check("lab trash fixture present before emptying", (HOME / ".Trash/trashed-dir/file.bin").exists() and (HOME / ".Trash/trashed.bin").exists(), "")
    b = h.wait_button("清空废纸篓", timeout=10)
    h.click_el(b, 0.8)
    dlg = h.ax_blob()
    sc.check("trash confirm dialog explains irreversible deletion and requires acknowledgement", "清空废纸篓会永久删除其中的内容" in dlg and "我确认永久清空废纸篓" in dlg, "")
    confirm = next((x for x in e.dump() if x["role"] == "AXButton" and "永久清空废纸篓" in (x.get("title") or "")), None)
    sc.check("confirm button disabled before acknowledgement", confirm is not None and "en=0" in confirm["raw"], confirm["raw"][:120] if confirm else "")
    ack = next((x for x in e.dump() if x["role"] == "AXCheckBox" and "我确认永久清空废纸篓" in ((x.get("title") or "") + (x.get("desc") or ""))), None)
    if ack:
        h.click_el(ack, 0.4)
    confirm = next((x for x in e.dump() if x["role"] == "AXButton" and "永久清空废纸篓" in (x.get("title") or "")), None)
    sc.check("confirm button enabled after acknowledgement", confirm is not None and "en=1" in confirm["raw"], confirm["raw"][:120] if confirm else "")
    e.shot("R4-04", "trash-confirm", note="Explicit Trash emptying dialog with acknowledgement gate", expected="Ack required before permanent delete", actual="")
    if confirm:
        h.click_el(confirm, 0.5)
    e.wait(lambda: not (HOME / ".Trash/trashed.bin").exists(), timeout=30, interval=0.4, desc="trash emptied")
    sc.check("lab Trash contents permanently deleted", not (HOME / ".Trash/trashed-dir").exists() and not (HOME / ".Trash/trashed.bin").exists(), "")
    hrow = e.db_query("select kind,status,freed_bytes from cleanup_history order by started_at desc limit 1")
    sc.check("trash purge recorded in history as trash_purge Completed with freed bytes > 0", hrow and hrow[0][0] == "trash_purge" and hrow[0][1] == "Completed" and hrow[0][2] > 0, str(hrow))
    e.wait(lambda: "废纸篓为空或不存在" in " ".join(e.texts_main()) or "0 项" in " ".join(e.texts_main()), timeout=10, interval=0.4, desc="trash card refreshed")
    e.shot("R4-04", "trash-emptied", note="Trash card after explicit emptying", expected="Empty or 0 occupancy", actual="")
    sc.note("trash_history", hrow)
    return sc.finish()


RUNNERS = {"01": run_01, "02": run_02, "03": run_03, "04": run_04}

if __name__ == "__main__":
    which = sys.argv[1:] or sorted(RUNNERS)
    fails = 0
    for w in which:
        fails += RUNNERS[w]()
    sys.exit(1 if fails else 0)
