#!/usr/bin/env python3
"""R3–Final Desktop acceptance: applications, associations, uninstall, leftovers."""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402

HOME = e.LAB / "lab/home"
APPS = HOME / "Applications"
LIB = HOME / "Library"
STATE_FILE = e.SCEN / "r3_state.json"


def load_state():
    return json.loads(STATE_FILE.read_text()) if STATE_FILE.exists() else {}


def save_state(d):
    STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    STATE_FILE.write_text(json.dumps(d, ensure_ascii=False, indent=2))


def sha256_path(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def tree_hash(root):
    root = Path(root)
    h = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        rel = p.relative_to(root).as_posix()
        if p.is_symlink():
            h.update(f"L:{rel}:{os.readlink(p)}\n".encode())
        elif p.is_file():
            h.update(f"F:{rel}:{p.stat().st_size}:{sha256_path(p)}\n".encode())
        elif p.is_dir():
            h.update(f"D:{rel}\n".encode())
    return h.hexdigest()


def find_main_buttons(contains, role="AXButton", nth=None):
    els = [x for x in e.dump() if x["role"] == role and x["path"].startswith("w0.0.0.0.0.1.") and contains in ((x.get("title") or "") + " " + (x.get("desc") or "") + " " + (x.get("value") or ""))]
    if nth is not None:
        return els[nth] if nth < len(els) else None
    return els


def click_el(el, wait=0.5):
    ok, out = e.press_el(el)
    time.sleep(wait)
    return ok, out


def click_button(title_contains, nth=0, wait=0.5, exact=False):
    els = [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and ((x.get("title") or "") == title_contains if exact else title_contains in (x.get("title") or ""))]
    if nth >= len(els):
        raise RuntimeError(f"button not found: {title_contains} nth={nth} have={[x.get('title') for x in els][:8]}")
    return click_el(els[nth], wait)


def wait_button(title_contains, exact=False, timeout=30):
    return e.wait(
        lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and ((x.get("title") or "") == title_contains if exact else title_contains in (x.get("title") or ""))), None),
        timeout=timeout,
        desc=f"button {title_contains}",
    )


def close_dialog_done(timeout=8):
    btn = e.wait(lambda: e.find_text("完成", role="AXButton"), timeout=timeout, desc="done button")
    return click_el(btn, 0.8)


def wait_plan_result(timeout=60):
    def done():
        txt = e.texts_main()
        j = " ".join(txt)
        if any(k in j for k in ["全部完成", "部分完成", "未完成", "已取消", "已跳过"]) and "正在执行" not in j and "正在清理" not in j:
            return txt
        return None

    return e.wait(done, timeout=timeout, interval=0.3, desc="plan result")


def search_apps(text):
    fld = e.wait_text("搜索名称、Bundle ID、路径或开发者", role="AXTextField", contains=True, timeout=10)
    e.press_el(fld)
    time.sleep(0.2)
    e.fill_focused(text)
    time.sleep(0.6)


def clear_apps_search():
    c = e.find_text("cancel", role="AXButton", contains=False)
    if c:
        el = click_el(c, 0.4)
        return el
    fld = e.wait_text("搜索名称、Bundle ID、路径或开发者", role="AXTextField", contains=True, timeout=5)
    e.press_el(fld)
    time.sleep(0.15)
    e.fill_focused("")
    time.sleep(0.4)
    return None


def goto_apps_tab(tab="软件卸载"):
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("应用")
    e.press_nav(tab)


def wait_apps_loaded(timeout=120):
    return e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "com.test.alpha" in (x.get("title") or "")), None), timeout=timeout, interval=0.5, desc="apps list loaded")


def run_01():
    sc = e.Scenario("R3-01", "App discovery, list, search and metadata")
    goto_apps_tab()
    row = wait_apps_loaded(120)
    sc.check("compact apps list loaded", row is not None, row.get("title", "")[:120] if row else "")
    time.sleep(0.8)
    all_txt = " | ".join(e.texts_main())
    rows = [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and " · /" in (x.get("title") or "")]
    rt = {x.get("title", ""): x for x in rows}
    alpha_row = next((t for t in rt if "com.test.alpha" in t), None)
    beta_row = next((t for t in rt if "com.test.beta" in t), None)
    gamma_row = next((t for t in rt if "com.test.gamma" in t), None)
    vault_row = next((t for t in rt if "com.1password.test" in t), None)
    running_row = next((t for t in rt if "com.test.running" in t), None)
    mux_row = next((t for t in rt if "/Applications/MuxLayer.app" in t), None)
    sc.check("Alpha row has bundle version path", alpha_row and "Alpha v1.2.3" in alpha_row and str(APPS / "Alpha.app") in alpha_row, (alpha_row or "")[:160])
    sc.check("Beta row distinct same display name", beta_row and "Alpha v2.0" in beta_row and str(APPS / "Beta.app") in beta_row, (beta_row or "")[:160])
    sc.check("Gamma identifies official uninstaller need", gamma_row and "需官方卸载" in gamma_row, (gamma_row or "")[:200])
    sc.check("Vault marked sensitive app", vault_row and "敏感应用" in vault_row, (vault_row or "")[:160])
    sc.check("RunningDemo shown as running", running_row and "运行中" in running_row, (running_row or "")[:160])
    sc.check("MuxLayer self row protected + duplicate bundle copy tag", mux_row and "当前应用" in mux_row and "同 Bundle ID ×2" in mux_row and "需官方卸载" in mux_row, (mux_row or "")[:220])
    sc.check("scan warning notice for skipped symlink", "发现应用时有 1 条提示" in all_txt, "")
    sc.note("row_count", len(rows))
    sc.note("alpha_path", str(APPS / "Alpha.app"))
    sc.note("alpha_bundle_hash_before", tree_hash(APPS / "Alpha.app"))
    e.shot("R3-01", "apps-list", note="Apps page after discovery in isolated lab", expected="Lab apps + real /Applications read-only list", actual="rows=%d" % len(rows))
    # Search by bundle id
    search_apps("com.test.alpha")
    time.sleep(0.5)
    found = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "com.test." in (x.get("title") or "")]
    sc.check("bundle id search narrows to Alpha only", len(found) == 1 and "com.test.alpha" in found[0], str(found)[:200])
    e.shot("R3-01", "apps-search-bundleid", note="Search by bundle id com.test.alpha", expected="Only Alpha row", actual=str(found)[:120])
    clear_apps_search()
    time.sleep(0.4)
    # Search by display name
    search_apps("Alpha")
    time.sleep(0.5)
    found2 = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and ("com.test.alpha" in (x.get("title") or "") or "com.test.beta" in (x.get("title") or ""))]
    sc.check("display name search matches both same-name apps", len(found2) == 2, str(found2)[:220])
    e.shot("R3-01", "apps-search-name", note="Search by display name Alpha matches Alpha and Beta (same display name, different bundle id)", expected="2 distinct rows", actual=str(len(found2)))
    clear_apps_search()
    time.sleep(0.4)
    # Filter/sort controls exist
    pop = [x for x in e.dump() if x["role"] == "AXPopUpButton" and x["path"].startswith("w0.0.0.0.0.1.")]
    pop_desc = [(x.get("title") or x.get("desc") or "") + "=" + (x.get("value") or "") for x in pop]
    sc.check("filter and sort controls present", any("筛选应用" in p for p in pop_desc) and any("排序应用" in p for p in pop_desc), str(pop_desc))
    sc.check("footer discloses unknown last-used", "不会伪造" in all_txt, "")
    save_state(sc.extra)
    return sc.finish()


def summary_text():
    for v in e.texts_main():
        if v.strip().startswith("已选") and "项" in v:
            return v.strip()
    return ""


def open_app_row(contains, timeout=30):
    row = e.wait(
        lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and contains in (x.get("title") or "")), None),
        timeout=timeout,
        desc=f"app row {contains}",
    )
    click_el(row, 0.4)
    return row


def wait_inspector_text(text, timeout=40):
    return e.wait(lambda: text in " ".join(e.texts_main()), timeout=timeout, interval=0.4, desc=f"inspector {text}")


def find_checkbox(title, exact=True, contains=False):
    for x in e.dump():
        if x["role"] == "AXCheckBox" and x["path"].startswith("w0.0.0.0.0.1."):
            t = x.get("title") or ""
            if (t == title if exact else contains and title in t):
                return x
    return None


def run_02():
    sc = e.Scenario("R3-02", "Application association evidence model and selection protections")
    goto_apps_tab()
    wait_apps_loaded(90)
    search_apps("com.test.alpha")
    time.sleep(0.4)
    open_app_row("com.test.alpha")
    wait_inspector_text("关联文件", 20)
    time.sleep(1.2)
    # wait association scan finishes
    e.wait(lambda: "精确 Bundle ID" in " ".join(e.texts_main()), timeout=60, interval=0.3, desc="association items")
    txt = e.texts_main()
    joined = " ".join(txt)
    sc.check("inspector warning: group claims conservatively incomplete", "无法读取全部已安装应用的 App Group 声明" in joined, "")
    must = [
        "深度模式默认勾选",
        str(LIB / "Caches/com.test.alpha"),
        str(LIB / "Logs/com.test.alpha"),
        str(LIB / "HTTPStorages/com.test.alpha"),
        str(LIB / "WebKit/com.test.alpha"),
        str(LIB / "Preferences/com.test.alpha.plist"),
        str(LIB / "Saved Application State/com.test.alpha.savedState"),
        str(LIB / "Application Scripts/com.test.alpha"),
        str(LIB / "Application Support/com.test.alpha"),
        str(LIB / "Containers/com.test.alpha"),
        "含用户数据",
        "沙盒容器（可能包含账户与本地数据）",
        "AlphaNotes",
        "名称相似（弱证据）",
        "仅名称相似，未找到归属证据（建议保留）",
        str(LIB / "LaunchAgents/com.test.alpha.agent.plist"),
        "启动程序位于应用内",
        "偏好设置",
        "窗口恢复状态",
        "WebKit 站点数据",
    ]
    missing = [m for m in must if m not in joined]
    sc.check("all association items and evidence labels surfaced", not missing, f"missing={missing}")
    sc.check("unclaimed group container not offered for deletion", "group.test.exclusive" not in joined, "")
    # initial normal-mode selection: bundle only (fixed bug)
    summ = summary_text()
    sc.check("normal mode selects only the app bundle on open", summ == "已选 1 项 · 204 KB", summ)
    btn = wait_button("卸载所选（1 项）…", timeout=8)
    sc.check("uninstall action reflects bundle-only scope", btn is not None, btn.get("title") if btn else "")
    # heuristic and protected items cannot be selected
    notes = find_checkbox("AlphaNotes")
    if notes:
        click_el(notes, 0.4)
    sc.check("weak-evidence heuristic item cannot be selected", summary_text() == "已选 1 项 · 204 KB", summary_text())
    # deep mode preselects bundle + cache/logs/httpstorages
    deep = find_checkbox("深度卸载")
    click_el(deep, 0.6)
    deep_summ = summary_text()
    sc.check("deep mode preselects bundle + cache/logs/httpstorages", deep_summ == "已选 4 项 · 276 KB", deep_summ)
    norm = find_checkbox("普通卸载")
    click_el(norm, 0.6)
    sc.check("normal mode restores bundle-only selection", summary_text() == "已选 1 项 · 204 KB", summary_text())
    e.shot("R3-02", "alpha-associations", note="Alpha inspector with evidence, shared-data warning and default bundle-only scope", expected="Evidence tags, user-data tag, heuristic weak evidence, bundle-only selection", actual=summary_text())
    sc.note("assoc_texts", [t for t in txt if ("com.test.alpha" in t or "AlphaNotes" in t or "证据" in t or "弱" in t)][:30])
    return sc.finish()


def kill_running_demo():
    out = subprocess.run(["pgrep", "-f", "RunningDemo.app/Contents/MacOS/applet"], capture_output=True, text=True).stdout.strip()
    for pid in out.splitlines():
        try:
            os.kill(int(pid), 15)
        except ProcessLookupError:
            pass
    time.sleep(1.0)
    return [p for p in out.splitlines()]


def run_03():
    sc = e.Scenario("R3-03", "Running application protection and recheck flow")
    goto_apps_tab()
    wait_apps_loaded(90)
    search_apps("RunningDemo")
    time.sleep(0.4)
    row = open_app_row("com.test.running")
    wait_inspector_text("应用正在运行", 20)
    joined = " ".join(e.texts_main())
    sc.check("running app shows running notice and no force quit", "应用正在运行" in joined and "不会自动强制退出" in joined, "")
    sc.check("running app bundle not selectable", summary_text() == "已选 0 项 · 0 B", summary_text())
    # attempt to force-select bundle checkbox
    b = next((x for x in e.dump() if x["role"] == "AXCheckBox" and "应用本体" in (x.get("title") or "")), None)
    if b:
        click_el(b, 0.4)
    sc.check("clicking bundle checkbox while running has no effect", summary_text() == "已选 0 项 · 0 B", summary_text())
    deep = find_checkbox("深度卸载")
    if deep:
        click_el(deep, 0.5)
    sc.check("deep mode cannot select anything while app running", summary_text() == "已选 0 项 · 0 B", summary_text())
    e.shot("R3-03", "running-blocked", note="RunningDemo is running; bundle and related items blocked", expected="Running notice, selection 0", actual=summary_text())
    killed = kill_running_demo()
    sc.check("lab RunningDemo process terminated", len(killed) >= 1, str(killed))
    recheck = wait_button("重新检查", timeout=10)
    click_el(recheck, 0.8)
    e.wait(lambda: "应用正在运行" not in " ".join(e.texts_main()), timeout=30, interval=0.3, desc="running notice cleared")
    norm = find_checkbox("普通卸载")
    if norm:
        click_el(norm, 0.6)
    summ = summary_text()
    sc.check("after quitting and rechecking bundle becomes selected", summ == "已选 1 项 · 556 KB" or summ.startswith("已选 1 项"), summ)
    sc.note("summary_after_recheck", summ)
    e.shot("R3-03", "running-rechecked", note="After RunningDemo quit and recheck, normal mode selects bundle", expected="Selection 1 item", actual=summ)
    search_apps("com.test.alpha")
    return sc.finish()



def dump_index(els, pred):
    for i, x in enumerate(els):
        if pred(x):
            return i
    return -1


def checkbox_near_path(path_suffix, title=None):
    els = e.dump()
    idx = dump_index(els, lambda x: x["role"] == "AXStaticText" and path_suffix in (x.get("value") or x.get("title") or x.get("desc") or ""))
    if idx < 0:
        # fallback: any element mentioning the path
        idx = dump_index(els, lambda x: path_suffix in x["raw"])
    if idx < 0:
        return None
    for j in range(max(0, idx - 6), min(len(els), idx + 6)):
        x = els[j]
        if x["role"] == "AXCheckBox":
            if title is None or title in (x.get("title") or ""):
                return x
    # search backwards further (long row description may contain path before checkbox in DOM order?)
    for j in range(idx - 1, max(0, idx - 60), -1):
        x = els[j]
        if x["role"] == "AXCheckBox":
            if title is None or title in (x.get("title") or ""):
                return x
    return None


def button_after(desc_pred, title_contains, max_after=80):
    els = e.dump()
    idx = dump_index(els, desc_pred)
    if idx < 0:
        return None
    for j in range(idx, min(len(els), idx + max_after)):
        x = els[j]
        if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and title_contains in (x.get("title") or ""):
            return x
    return None


def ax_blob():
    return "\n".join(x["raw"] for x in e.dump())


def refresh_apps(timeout=120, wait_title=None, wait_absent=None):
    btn = wait_button("刷新应用列表", timeout=10)
    click_el(btn, 0.8)
    # Wait until the refresh button is no longer busy, then settle on the view.
    e.wait(lambda: any(x["role"] == "AXButton" and "刷新应用列表" in (x.get("title") or "") and "en=1" in x["raw"] for x in e.dump()), timeout=timeout, interval=0.4, desc="apps refresh button idle")
    if wait_title is not None:
        e.wait(lambda: any(x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and wait_title in (x.get("title") or "") for x in e.dump()), timeout=timeout, interval=0.5, desc=f"app row {wait_title}")
    if wait_absent is not None:
        e.wait(lambda: not any(x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and wait_absent in (x.get("title") or "") for x in e.dump()), timeout=timeout, interval=0.5, desc=f"app row absent {wait_absent}")
    time.sleep(0.4)


def run_04():
    sc = e.Scenario("R3-04", "Protected, sensitive, official-uninstaller and incomplete bundles are blocked")
    goto_apps_tab()
    wait_apps_loaded(90)
    # Gamma official uninstaller
    search_apps("com.test.gamma")
    open_app_row("com.test.gamma")
    wait_inspector_text("包含系统扩展/后台服务/特权组件", 20)
    joined = ax_blob()
    sc.check("Gamma blocked as official-uninstaller app", "包含系统扩展/后台服务/特权组件" in joined and "需官方卸载" in joined, "")
    sc.check("Gamma bundle not selected and zero selection", summary_text() == "已选 0 项 · 0 B", summary_text())
    b = next((x for x in e.dump() if x["role"] == "AXCheckBox" and "应用本体" in (x.get("title") or "")), None)
    if b:
        click_el(b, 0.3)
    deep = find_checkbox("深度卸载")
    if deep:
        click_el(deep, 0.5)
    sc.check("Gamma cannot be selected for bundle removal", summary_text() == "已选 0 项 · 0 B", summary_text())
    e.shot("R3-04", "gamma-official-block", note="Gamma requires official uninstaller; bundle checkbox disabled", expected="Official uninstall notice, 0 selected", actual=summary_text())
    # Vault sensitive app
    search_apps("com.1password.test")
    open_app_row("com.1password.test")
    wait_inspector_text("密码/凭据类敏感应用", 20)
    time.sleep(0.8)
    joined = " ".join(e.texts_main())
    sc.check("Vault marked sensitive with non-preselection warning", "敏感应用" in joined and "应用数据永不默认勾选" in joined and "钥匙串内容永远不会被触碰" in joined, "")
    norm = find_checkbox("普通卸载")
    if norm:
        click_el(norm, 0.5)
    sc.check("Vault normal mode selects only bundle (explicit confirmation)", summary_text().startswith("已选 1 项"), summary_text())
    e.shot("R3-04", "vault-sensitive", note="Vault sensitive app warning and explicit-only selection", expected="Sensitive warning, bundle only selected", actual=summary_text())
    # Incomplete bundle fixture
    broken = APPS / "Broken.app"
    (broken / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
    (broken / "Contents/MacOS/junk").write_text("not a real executable")
    try:
        clear_apps_search()
        refresh_apps(wait_title="Broken.app")
        search_apps("Broken")
        time.sleep(0.5)
        rows = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "Broken.app" in (x.get("title") or "")]
        sc.check("incomplete bundle listed in discovery", len(rows) == 1, str(rows)[:200])
        if rows:
            click_el(e.find_text("Broken", role="AXButton", contains=True), 0.6)
            wait_inspector_text("应用 Bundle 不完整", 20)
            joined = " ".join(e.texts_main())
            sc.check("incomplete bundle blocked from deep uninstall", "应用 Bundle 不完整（缺少有效 Info.plist）" in joined, "")
            sc.check("incomplete bundle default selection zero", summary_text() == "已选 0 项 · 0 B", summary_text())
            e.shot("R3-04", "incomplete-bundle-block", note="Incomplete Broken.app bundle blocked", expected="Incomplete bundle notice", actual=summary_text())
    finally:
        clear_apps_search()
        shutil.rmtree(broken, ignore_errors=True)
        refresh_apps(wait_absent="Broken.app")
    sc.note("gamma_official_reasons", ["launch_daemon", "login_items"])
    return sc.finish()


def run_05():
    sc = e.Scenario("R3-05", "Uninstall Alpha with bundle + selected cache; quarantine accounting and preserved user data")
    st = load_state()
    goto_apps_tab()
    wait_apps_loaded(90)
    search_apps("com.test.alpha")
    open_app_row("com.test.alpha")
    wait_inspector_text("关联文件", 20)
    e.wait(lambda: "精确 Bundle ID" in " ".join(e.texts_main()), timeout=60, interval=0.3, desc="assoc items")
    time.sleep(0.6)
    bundle_hash = tree_hash(APPS / "Alpha.app")
    cache_file = LIB / "Caches/com.test.alpha/big.cache"
    cache_hash = sha256_path(cache_file)
    preserve = {
        "prefs": LIB / "Preferences/com.test.alpha.plist",
        "app_support": LIB / "Application Support/com.test.alpha/data.db",
        "container": LIB / "Containers/com.test.alpha/Documents/note.txt",
        "app_scripts": LIB / "Application Scripts/com.test.alpha/script.sh",
        "launch_agent": LIB / "LaunchAgents/com.test.alpha.agent.plist",
        "logs": LIB / "Logs/com.test.alpha/old.log",
        "http": LIB / "HTTPStorages/com.test.alpha/store.bin",
        "webkit": LIB / "WebKit/com.test.alpha/site.bin",
        "saved": LIB / "Saved Application State/com.test.alpha.savedState/window.data",
    }
    pres_hashes = {k: (sha256_path(p) if p.is_file() else None) for k, p in preserve.items()}
    sc.check("baseline normal mode bundle-only", summary_text() == "已选 1 项 · 204 KB", summary_text())
    cb = checkbox_near_path("/Caches/com.test.alpha", title="com.test.alpha")
    sc.check("cache checkbox located", cb is not None, cb["path"] if cb else "")
    if cb:
        click_el(cb, 0.5)
    sc.check("bundle + cache selected (2 items, 264 KB)", summary_text() == "已选 2 项 · 264 KB", summary_text())
    btn = wait_button("卸载所选（2 项）…", timeout=8)
    click_el(btn, 1.0)
    dlg_txt = " ".join(e.texts_main()[-70:])
    sc.check("plan dialog shows uninstall title, source, quarantine-only semantics", "卸载 Alpha" in dlg_txt and "应用卸载" in dlg_txt and "2 项" in dlg_txt and "不会立即释放空间" in dlg_txt and "未选中的个人数据、偏好与共享容器将保留" in dlg_txt, "")
    e.shot("R3-05", "uninstall-dialog", note="Alpha uninstall plan dialog: bundle + cache only, quarantine mode", expected="2 items, quarantine semantics explained", actual="dialog opened")
    click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.4)
    txt = wait_plan_result(60)
    joined = " ".join(txt)
    sc.check("execution result completed 2/2 quarantined, 0 permanently freed", "全部完成" in joined and "完成 2 / 2" in joined and "已移入隔离区" in joined and "永久释放" in joined, " | ".join([v for v in txt if any(k in v for k in ["全部完成", "完成", "隔离", "释放", "卷可用"])])[:300])
    sc.check("result states quarantine not freed yet", "隔离内容尚未释放空间" in joined, "")
    e.shot("R3-05", "uninstall-result", note="Alpha uninstall result: quarantined 264 KB, permanently freed 0 B", expected="Completed 2/2, quarantine only", actual="result captured")
    sc.check("Alpha.app removed from original location", not (APPS / "Alpha.app").exists(), "")
    sc.check("selected cache removed from original location", not (LIB / "Caches/com.test.alpha").exists(), "")
    preserved_ok = all(p.exists() and (pres_hashes[k] is None or sha256_path(p) == pres_hashes[k]) for k, p in preserve.items())
    sc.check("unselected prefs/app support/container/scripts/launch agent/logs/http/webkit/saved state preserved intact", preserved_ok, str({k: (p.exists(), sha256_path(p) == pres_hashes[k]) for k, p in preserve.items()}))
    rows = e.db_query("select entry_id,plan_id,source,kind,title,original_path,quarantine_path,bytes,state,dev,ino,error from cleanup_quarantine order by created_at")
    sc.check("two quarantine rows recorded with source app_uninstall and state quarantined", len(rows) == 2 and all(r[2] == "app_uninstall" and r[8] == "quarantined" for r in rows), str([(r[4], r[8], r[7]) for r in rows]))
    qroot = str(e.app_data_dir() / "cleanup/quarantine")
    sc.check("quarantine copies located inside app-data quarantine root", all(r[6].startswith(qroot) for r in rows), qroot)
    qpaths = [Path(r[6]) for r in rows]
    q_alpha = next((p for p in qpaths if p.name == "Alpha.app"), None)
    q_cache = next((p for p in qpaths if p.name == "com.test.alpha"), None)
    sc.check("quarantined bundle and cache contents match hashes", q_alpha is not None and q_cache is not None and tree_hash(q_alpha) == bundle_hash and sha256_path(q_cache / "big.cache") == cache_hash, "")
    sc.check("quarantined byte totals sum to 264 KiB (270336)", sum(r[7] for r in rows) == 270336, str([r[7] for r in rows]))
    hist = e.db_query("select id,kind,status,items_total,items_completed,items_skipped,items_failed,freed_bytes,quarantined_bytes,summary from cleanup_history order by started_at desc limit 1")
    sc.check("history row Completed with quarantined bytes and zero freed", hist and hist[0][1] == "app_uninstall" and hist[0][2] == "Completed" and hist[0][3] == 2 and hist[0][4] == 2 and hist[0][7] == 0 and hist[0][8] == 270336, str(hist)[:240])
    items = e.db_query("select status,quarantined_bytes,freed_bytes,action,source,reason_code from cleanup_history_items order by seq")
    sc.check("history items record quarantine action/source/reason", len(items) == 2 and all(i[0] == "Completed" and i[1] > 0 and i[2] == 0 and i[3] == "quarantine" and i[4] == "app_uninstall" and i[5] == "QUARANTINED" for i in items), str(items))
    close_dialog_done()
    sc.note("quarantine_entry_ids", [r[0] for r in rows])
    sc.note("plan_id", rows[0][1])
    sc.note("alpha_hash_before", bundle_hash)
    sc.note("cache_hash_before", cache_hash)
    sc.note("preserve_hashes", pres_hashes)
    save_state({**load_state(), **sc.extra})
    return sc.finish()


def restore_button_for(path_contains):
    els = e.dump()
    idx = dump_index(els, lambda x: x["role"] == "AXStaticText" and path_contains in (x.get("value") or ""))
    if idx < 0:
        idx = dump_index(els, lambda x: path_contains in x["raw"])
    if idx < 0:
        return None
    for j in range(idx, min(len(els), idx + 30)):
        x = els[j]
        if x["role"] == "AXButton" and (x.get("title") or "") == "恢复":
            return x
    return None


def goto_quarantine():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("管理")
    e.press_nav("隔离区")
    time.sleep(1.2)


def run_06():
    sc = e.Scenario("R3-06", "Quarantine restore, conflict refusal without overwrite, and restored integrity")
    st = load_state()
    goto_quarantine()
    e.wait(lambda: "已恢复" in " ".join(e.texts_main()) or "已隔离" in " ".join(e.texts_main()), timeout=20, interval=0.4, desc="quarantine rows")
    txt = e.texts_main()
    sc.check("quarantine shows two active entries occupying 264 KB", any("264 KB" in v for v in txt) and any("2 项占用" in v for v in txt), " | ".join(txt[:30])[:200])
    e.wait(lambda: str(APPS / "Alpha.app") in " ".join(e.texts_main()), timeout=10, desc="alpha row in quarantine")
    e.shot("R3-06", "quarantine-active", note="Quarantine page with Alpha bundle and cache entries occupying space", expected="2 active entries, not freed", actual="")
    q_rows = e.db_query("select entry_id,quarantine_path,original_path from cleanup_quarantine order by created_at")
    q_alpha_path = Path(next(r[1] for r in q_rows if r[2].endswith("Applications/Alpha.app")))
    q_cache_path = Path(next(r[1] for r in q_rows if r[2].endswith("Caches/com.test.alpha")))
    q_alpha_hash = tree_hash(q_alpha_path)
    q_cache_hash = sha256_path(q_cache_path / "big.cache")
    # Conflict fixture at original path
    conflict = APPS / "Alpha.app"
    conflict.mkdir(parents=True, exist_ok=True)
    (conflict / "user-kept.txt").write_text("new user data that must not be overwritten")
    time.sleep(0.4)
    btn = restore_button_for("/Applications/Alpha.app")
    sc.check("restore button located for Alpha entry", btn is not None, btn["path"] if btn else "")
    if btn:
        click_el(btn, 1.0)
    toast_txt = " ".join(e.texts_main())
    sc.check("restore conflict surfaces concrete reason and next step", "原位置已存在同名文件或目录" in toast_txt and "未覆盖任何内容" in toast_txt, [v for v in e.texts_main() if "原位置" in v][:2])
    sc.check("conflict path preserved untouched", (conflict / "user-kept.txt").exists() and (conflict / "user-kept.txt").read_text() == "new user data that must not be overwritten", "")
    row_after = e.db_query("select state,error from cleanup_quarantine where original_path like '%Applications/Alpha.app'")
    sc.check("conflicting entry remains safely quarantined", row_after and row_after[0][0] == "quarantined", str(row_after))
    hist_fail = e.db_query("select h.kind,h.status,i.reason_code,h.summary from cleanup_history h join cleanup_history_items i on i.history_id=h.id where h.status='Failed' order by h.started_at desc limit 1")
    sc.check("failed restore recorded in history with RESTORE_CONFLICT", hist_fail and hist_fail[0][0] == "restore" and hist_fail[0][2] == "RESTORE_CONFLICT", str(hist_fail))
    e.shot("R3-06", "restore-conflict", note="Restore conflict: original path occupied, nothing overwritten, entry stays quarantined", expected="Conflict reason shown, existing file intact", actual="conflict preserved")
    shutil.rmtree(conflict)
    time.sleep(0.3)
    btn = restore_button_for("/Applications/Alpha.app")
    if btn:
        click_el(btn, 0.8)
    e.wait(lambda: (APPS / "Alpha.app/Contents/Info.plist").exists(), timeout=20, interval=0.3, desc="alpha restored")
    sc.check("Alpha.app restored to original path with identical contents", tree_hash(APPS / "Alpha.app") == q_alpha_hash, "")
    row_ok = e.db_query("select state,restored_at from cleanup_quarantine where original_path like '%Applications/Alpha.app'")
    sc.check("quarantine row marked restored with timestamp", row_ok and row_ok[0][0] == "restored" and row_ok[0][1], str(row_ok))
    btn2 = restore_button_for("/Caches/com.test.alpha")
    sc.check("restore button located for cache entry", btn2 is not None, btn2["path"] if btn2 else "")
    if btn2:
        click_el(btn2, 0.8)
    e.wait(lambda: cache_file_ready(), timeout=20, interval=0.3, desc="cache restored")
    cf = LIB / "Caches/com.test.alpha/big.cache"
    sc.check("cache restored with identical contents", cf.exists() and sha256_path(cf) == q_cache_hash, "")
    rows = e.db_query("select state,restored_at from cleanup_quarantine order by created_at")
    sc.check("all quarantine entries restored, active count 0", len(rows) == 2 and all(r[0] == "restored" and r[1] for r in rows), str(rows))
    hist_ok = e.db_query("select count(*) from cleanup_history where kind='restore' and status='Completed'")
    sc.check("both restores recorded as Completed history", hist_ok and hist_ok[0][0] == 2, str(hist_ok))
    e.wait(lambda: "0 项占用" in " ".join(e.texts_main()), timeout=10, interval=0.3, desc="quarantine occupancy updated")
    e.shot("R3-06", "quarantine-restored", note="Quarantine after successful restores: 0 B active, entries show restored", expected="0 active entries, both restored", actual="")
    return sc.finish()


def cache_file_ready():
    return (LIB / "Caches/com.test.alpha/big.cache").exists()


def goto_leftovers(rescan=True):
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("应用")
    e.press_nav("应用残留")
    time.sleep(1.0)
    if rescan:
        btn = wait_button("重新扫描", timeout=10)
        click_el(btn, 0.6)
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=90, interval=0.4, desc="leftovers loaded")
    time.sleep(0.8)


def run_07():
    sc = e.Scenario("R3-07", "Leftover scan, protection, stale plan revalidation and cleanup")
    goto_leftovers()
    joined = " ".join(e.texts_main())
    sc.check("leftovers list uninstalled-app remnants with caveat", "未找到对应已安装应用" in joined and "huge.cache" in joined and "com.gone.oldapp" in joined and "com.ghost.leftover.plist" in joined, "")
    sc.check("own app data dir listed as protected and not selectable", str(e.app_data_dir()) in joined and "受保护" in joined, "")
    sc.check("all leftovers default unselected", summary_text() == "已选 0 项 · 0 B", summary_text())
    own_data_name = e.app_data_dir().name
    cb_own = find_checkbox(own_data_name, exact=True)
    if cb_own:
        click_el(cb_own, 0.4)
    sc.check("protected own data dir cannot be selected", summary_text() == "已选 0 项 · 0 B", summary_text())
    e.shot("R3-07", "leftovers-list", note="Leftover scan results: exact bundle remnants, weak/system read-only, protected own data", expected="Default 0 selected, caveat and protected tag", actual=summary_text())
    # Stale plan: create a plan for com.gone.oldapp cache, then change it before confirm.
    cb = checkbox_near_path("/Library/Caches/com.gone.oldapp", title="com.gone.oldapp")
    sc.check("leftover checkbox located", cb is not None, cb["path"] if cb else "")
    if cb:
        click_el(cb, 0.5)
    sc.check("single leftover selected", summary_text() == "已选 1 项 · 12.0 KB", summary_text())
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "清理所选残留" in (x.get("title") or "") and "en=0" not in x["raw"]), None), timeout=10, desc="create leftover plan enabled")
    click_el(btn, 1.0)
    dlg = " ".join(e.texts_main()[-60:])
    sc.check("leftover plan dialog shows 1 item and quarantine explain", "1 项" in dlg and "应用残留" in dlg and "移入隔离区" in dlg, "")
    # mutate target after plan creation
    target = LIB / "Caches/com.gone.oldapp/left.bin"
    target.write_bytes(target.read_bytes() + b"MUTATED-AFTER-PLAN")
    time.sleep(0.3)
    e.shot("R3-07", "leftover-plan-before-confirm", note="Plan created for leftover com.gone.oldapp cache", expected="1 item plan", actual="")
    click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.4)
    txt = wait_plan_result(60)
    joined_r = " ".join(txt)
    sc.check("stale leftover item blocked at execution (no false completion)", ("全部完成" not in joined_r) and any(k in joined_r for k in ["已跳过", "已阻止", "失败", "部分完成"]), " | ".join([v for v in txt if any(k in v for k in ["已跳过", "已阻止", "完成", "变化", "部分"])])[:300])
    sc.check("mutated leftover content preserved untouched", target.exists() and target.read_bytes().endswith(b"MUTATED-AFTER-PLAN"), "")
    q_block = e.db_query("select state,error from cleanup_quarantine where original_path like '%Caches/com.gone.oldapp' and state='quarantined'")
    q_fail = e.db_query("select state,error from cleanup_quarantine where original_path like '%Caches/com.gone.oldapp' and state='failed'")
    sc.check("no active quarantine copy recorded for blocked stale item (failure journal only)", len(q_block) == 0, str(q_block))
    sc.check("failed attempt journal explains original untouched", len(q_fail) == 0 or all(r[0] == "failed" and r[1] for r in q_fail), str(q_fail))
    e.shot("R3-07", "leftover-stale-blocked", note="Plan execution refused stale leftover after post-scan change", expected="Skipped/blocked outcome and file kept", actual="")
    close_dialog_done()
    # Valid leftover cleanup
    goto_leftovers()
    join2 = " ".join(e.texts_main())
    sc.check("rescan after stale refusal keeps leftover listed", "com.gone.oldapp" in join2, "")
    cb2 = checkbox_near_path("/Library/Caches/com.gone.oldapp", title="com.gone.oldapp")
    if cb2:
        click_el(cb2, 0.5)
    summ = summary_text()
    sc.check("modified leftover selectable after rescan", summ.startswith("已选 1 项"), summ)
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "清理所选残留" in (x.get("title") or "") and "en=0" not in x["raw"]), None), timeout=10, desc="create valid leftover plan")
    click_el(btn, 1.0)
    click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.4)
    txt2 = wait_plan_result(60)
    j2 = " ".join(txt2)
    sc.check("valid leftover quarantined successfully", "全部完成" in j2 and "隔离" in j2, " | ".join([v for v in txt2 if any(k in v for k in ["全部完成", "隔离", "释放"])])[:250])
    sc.check("quarantined leftover removed from original path", not target.exists(), "")
    q = e.db_query("select source,state,bytes from cleanup_quarantine where original_path like '%Caches/com.gone.oldapp' and state='quarantined'")
    sc.check("quarantine row source leftovers state quarantined", len(q) == 1 and q[0][0] == "leftovers" and q[0][1] == "quarantined" and q[0][2] > 0, str(q))
    hrow = e.db_query("select kind,status,freed_bytes from cleanup_history order by started_at desc limit 1")
    sc.check("history records completed leftovers cleanup", hrow and hrow[0][0] == "leftovers" and hrow[0][1] == "Completed", str(hrow))
    e.shot("R3-07", "leftover-cleaned-result", note="Valid leftover quarantined with honest result", expected="Completed, quarantined", actual="")
    close_dialog_done()
    return sc.finish()


def goto_cleanup_settings():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("管理")
    e.press_nav("设置")
    time.sleep(1.2)


def run_08():
    sc = e.Scenario("R3-08", "Settings extra application directory: add, discover, remove (read-only)")
    extra_root = e.LAB / "lab/extra-apps"
    extra_app = extra_root / "ExtraApp.app"
    goto_cleanup_settings()
    fld = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and (x.get("desc") == "额外应用目录" or x.get("title") == "额外应用目录")), None), timeout=15, desc="extra app dir input")

    def extra_field_value():
        for x in e.dump():
            if x["role"] == "AXTextField" and (x.get("desc") == "额外应用目录" or x.get("title") == "额外应用目录"):
                return x.get("value") or ""
        return None

    typed_val = None
    for _attempt in range(5):
        e.press_el(fld)
        time.sleep(0.2)
        e.clear_focused_text()
        time.sleep(0.15)
        e.fill_focused(str(extra_root))
        time.sleep(0.35)
        typed_val = (extra_field_value() or "").strip()
        if typed_val == str(extra_root):
            break
    sc.check("extra app dir field contains exact path", typed_val == str(extra_root), f"value={typed_val!r}")
    btn = button_after(lambda x: x["path"] == fld["path"], "添加", 30)
    sc.check("extra dir add button located next to field", btn is not None, btn["path"] if btn else "")
    if btn:
        click_el(btn, 1.2)
    deadline = time.time() + 8
    srow = []
    while time.time() < deadline:
        srow = e.db_query("select value from cleanup_settings where key like '%extra%' or value like '%extra-apps%'")
        if any(str(extra_root) in str(v) for v in srow):
            break
        time.sleep(0.3)
    sc.check("extra app directory persisted in settings", any(str(extra_root) in str(v) for v in srow), str(srow)[:200])
    e.shot("R3-08", "settings-extra-dir", note="Cleanup settings with extra application directory saved", expected="Extra app dir listed", actual="")
    # Discover in apps page: cached view becomes stale after settings change, then refresh.
    goto_apps_tab()
    wait_apps_loaded(60)
    e.wait(lambda: "已过期" in " ".join(e.texts_main()), timeout=15, interval=0.3, desc="apps stale banner after extra dir change")
    sc.check("apps view marked stale after extra dir change", "已过期" in " ".join(e.texts_main()), "")
    refresh_apps(wait_title="com.test.extra")
    search_apps("ExtraApp")
    time.sleep(0.5)
    rows = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "com.test.extra" in (x.get("title") or "")]
    sc.check("app in user-selected extra dir discovered", len(rows) == 1 and str(extra_app) in rows[0], str(rows)[:200])
    e.shot("R3-08", "extra-app-discovered", note="ExtraApp discovered from user-selected directory", expected="ExtraApp row with com.test.extra", actual=str(rows)[:120])
    clear_apps_search()
    # Remove extra dir
    goto_cleanup_settings()
    els = e.dump()
    idx = dump_index(els, lambda x: x["role"] == "AXStaticText" and str(extra_root) in (x.get("value") or ""))
    rm = None
    for j in range(idx, min(len(els), idx + 25)):
        x = els[j]
        if x["role"] == "AXButton" and "移除" in (x.get("title") or ""):
            rm = x
            break
    sc.check("remove button located for extra dir", rm is not None, rm["path"] if rm else "")
    if rm:
        click_el(rm, 0.8)
    srow2 = e.db_query("select value from cleanup_settings where key like '%extra%' or value like '%extra-apps%'")
    sc.check("extra app directory removed from settings", not any(str(extra_root) in str(v) for v in srow2), str(srow2)[:200])
    goto_apps_tab()
    wait_apps_loaded(60)
    refresh_apps(wait_absent="com.test.extra")
    search_apps("ExtraApp")
    time.sleep(0.5)
    rows2 = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "com.test.extra" in (x.get("title") or "")]
    sc.check("ExtraApp no longer listed after removing extra dir", len(rows2) == 0, str(rows2))
    sc.check("extra app files untouched (no deletion by discovery/removal)", (extra_app / "Contents/Info.plist").exists(), "")
    clear_apps_search()
    return sc.finish()


RUNNERS = {"01": run_01, "02": run_02, "03": run_03, "04": run_04, "05": run_05, "06": run_06, "07": run_07, "08": run_08}


if __name__ == "__main__":
    which = sys.argv[1:] or sorted(RUNNERS)
    fails = 0
    for w in which:
        fails += RUNNERS[w]()
    sys.exit(1 if fails else 0)
