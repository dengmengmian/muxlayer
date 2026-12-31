#!/usr/bin/env python3
"""R2.3 Desktop scenarios: E2E-01/02/03/04/30/31/32/34/36 (state, roots, scan,
snapshot persistence, refresh, protection invalidation, selection, list, theme/lang restart)."""
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r23_lib as L  # noqa: E402
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import s_ui as UI  # noqa: E402


def run_01(sc):
    pid = L.launch_fresh()
    L.goto_dev()
    sc.check("E2E-01: fresh app launches and first dev entry is empty", pid > 0 and "还没有扫描范围" in L.texts() and L.dev_roots() == [], " | ".join(e.texts_main()[:20])[:200])
    sc.check("E2E-01: no fabricated projects or scan history on first entry", L.snapshot_json() is None and e.db_query("select count(*) from cleanup_history")[0][0] == 0 and "发现的项目" not in L.texts(), "")
    sc.check("E2E-01: no HOME directory added and no scan started automatically", L.dev_roots() == [] and "正在扫描" not in L.texts(), str(L.dev_roots()))
    e.shot("R23-STATE", "E2E-01-empty", note="Fresh dev cleanup empty state", expected="Empty state, no roots, no history", actual="")


def run_02(sc):
    # Continues on the fresh app from run_01.
    L.goto_dev()
    sig_before = L.tree_sig(L.RA)
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    pc, _ac = L.snapshot_counts()
    sc.check("E2E-02: manual path adds dev root and completes real scan", str(L.RA) in L.dev_roots() and pc >= 15, f"roots={L.dev_roots()} projects={pc}")
    sc.check("E2E-02: root files untouched by read-only discovery", L.tree_sig(L.RA) == sig_before, "")
    e.shot("R23-STATE", "E2E-02-root-scan", note="Dev root added via manual path; real projects discovered", expected="Roots saved, projects listed", actual=f"projects={pc}")
    # duplicate root: actually drive the manual input UI with the same path.
    if not L._manual_input():
        btn = e.wait(
            lambda: next(
                (x for x in L.main_buttons() if (x.get("title") or "") == "手动输入路径" and x.get("enabled", True)),
                None,
            ),
            timeout=8,
            desc="manual path button for duplicate test",
        )
        h.click_el(btn, 0.4)
    dfld = e.wait(L._manual_input, timeout=8, interval=0.2, desc="duplicate path field")
    h.click_el(dfld, 0.15)
    e.clear_focused_text()
    e.fill_focused(str(L.RA))
    time.sleep(0.3)
    add_btn = next((x for x in L.main_buttons() if (x.get("title") or "") == "添加"), None)
    dup_btn_disabled = add_btn is not None and not add_btn.get("enabled", True)
    dup_attempted = add_btn is not None
    if add_btn is not None and not dup_btn_disabled:
        h.click_el(add_btn, 0.5)
        time.sleep(1.0)
    # close the inline input if still open (do not leave stale form state)
    if L._manual_input():
        try:
            cancel_inline = next((x for x in L.main_buttons() if "取消" in (x.get("title") or "")), None)
            if cancel_inline:
                h.click_el(cancel_inline, 0.3)
        except Exception:  # noqa: BLE001
            pass
    L.wait_scan_done(240)
    dup_msg = L.texts()
    sc.check(
        "E2E-02: duplicate root entered via UI is rejected/deduplicated (single root, unchanged projects)",
        dup_attempted and len(L.dev_roots()) == 1 and L.snapshot_counts()[0] == pc,
        f"attempted={dup_attempted} roots={L.dev_roots()} projects={L.snapshot_counts()[0]}/{pc} disabled={dup_btn_disabled}",
    )
    # nested child root does not duplicate projects
    L.add_root_manual(L.RA / "pinned190")
    L.wait_scan_done(240)
    sc.check("E2E-02: nested child root is covered by parent, project totals unchanged", L.snapshot_counts()[0] == pc, f"projects={L.snapshot_counts()[0]}/{pc} roots={L.dev_roots()}")
    # remove roots via UI; files unchanged
    L.remove_root_ui(L.RA / "pinned190")
    L.remove_root_ui(L.RA)
    time.sleep(0.6)
    sc.check("E2E-02: removing root config leaves files byte-identical", L.dev_roots() == [] and L.tree_sig(L.RA) == sig_before, str(L.dev_roots()))
    # native NSOpenPanel opens as a real sheet and can be cancelled
    r_button = e.wait(lambda: next((x for x in L.main_buttons() if (x.get("title") or "") == "添加开发目录"), None), timeout=10, desc="add dev folder")
    h.click_el(r_button, 1.2)
    wins = u.windows(e.pid())
    sheet_open = any("Open" in (w.get("name") or "") or "打开" in (w.get("name") or "") for w in wins)
    if sheet_open:
        cancel_btn = next(
            (
                x
                for x in u.parse_dump(e.pid(), 14)
                if x["role"] == "AXButton"
                and ((x.get("ident") or "") == "CancelButton" or (x.get("title") or "") in ("Cancel", "取消"))
            ),
            None,
        )
        if cancel_btn is not None:
            u.press(e.pid(), cancel_btn)
        else:
            u.keyto(e.pid(), 53)
        e.wait(lambda: not any("Open" in (w.get("name") or "") for w in u.windows(e.pid())), timeout=8, interval=0.2, desc="open panel closed")
        time.sleep(0.5)
    sc.check("E2E-02: native folder picker opens as a real sheet and cancels without adding roots", sheet_open and L.dev_roots() == [], f"windows={[(w.get('name'), w.get('layer')) for w in wins][:5]}")
    # add root2 -> 2 roots; restart preserves roots
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    L.add_root_manual(L.R2)
    L.wait_scan_done(240)
    sc.check("E2E-02: second root root2 adds refresh-node project", str(L.R2) in L.dev_roots() and L.project_by_name("refresh-node") is not None, str(L.dev_roots()))
    L.stop()
    L.apply_env()
    L.r.launch(home=L.HOME)
    L.goto_dev()
    e.wait(lambda: "正在扫描" not in L.texts() and L.dev_roots() != [], timeout=30)
    sc.check("E2E-02: roots persist across restart", str(L.RA) in L.dev_roots() and str(L.R2) in L.dev_roots(), str(L.dev_roots()))


def run_03(sc):
    L.goto_dev()
    # Full rescan is slow enough (node-slow 50k files) to observe streaming + cancel.
    L.click_button_exact("重新扫描", wait=0.02)
    pid = e.pid()
    started = u.wait_until(lambda: u.has_text(pid, "正在扫描"), timeout=8, interval=0.02)
    sc.check("E2E-03: rescan streams scanning state with cancel control", bool(started) and u.has_text(pid, "取消扫描"), f"started={started}")
    pressed = u.wait_until(lambda: u.press_text(pid, "取消扫描"), timeout=5, interval=0.02)
    e.wait(lambda: "正在扫描" not in L.texts(), timeout=30, interval=0.15, desc="cancelled dev scan settled")
    sc.check("E2E-03: scan can be cancelled and reports cancelled state", bool(pressed) and ("扫描已取消" in L.texts() or "已取消" in L.texts()), " | ".join(e.texts_main()[:15])[:160])
    b = e.wait(lambda: next((x for x in L.main_buttons() if "重新扫描" in (x.get("title") or "") and x.get("enabled", True)), None), timeout=8, desc="rescan after cancel")
    h.click_el(b, 0.3)
    L.wait_scan_done(240)
    pc, _ = L.snapshot_counts()
    snaps = e.db_query("select count(*) from cleanup_scan_snapshots")[0][0]
    sc.check("E2E-03: rescan recovers full project list and saves snapshot", pc >= 15 and snaps >= 1, f"projects={pc} snapshots={snaps}")


def run_04_30(sc):
    # Restart restores snapshot read-only; rescan restores usability; local refresh.
    L.stop()
    L.apply_env()
    L.r.launch(home=L.HOME)
    L.goto_dev()
    e.wait(lambda: "发现的项目" in L.texts() or "显示的是上次扫描" in L.texts(), timeout=30, interval=0.3)
    time.sleep(0.6)
    hist_t = L.texts()
    sc.check("E2E-04/30: snapshot restored across restart in display-only mode", "显示的是上次扫描保存的结果" in hist_t and "仅用于查看" in hist_t, " | ".join(e.texts_main()[:25])[:200])
    L.click_button_exact("重新扫描", wait=0.2)
    L.wait_scan_done(240)
    sc.check("E2E-04: rescan after restart restores cleanable state", "仅用于查看" not in L.texts() and L.snapshot_counts()[0] >= 15, "")
    # sort/search/only cleanable filters + inspector
    L.search_dev("rust-full")
    sc.check(
        "E2E-04: search filters project list",
        "rust-full" in L.texts() and "node-web" not in L.blob() and "pinned190" not in L.blob(),
        " | ".join(e.texts_main()[15:25])[:180],
    )
    L.clear_search()
    names_before = sorted(
        (x.get("title") or "")
        for x in L.main_buttons()
        if (x.get("title") or "") in L.project_names_snapshot()
    )
    cb = L.find_checkbox("仅显示可清理")
    if cb:
        h.click_el(cb, 0.6)
        time.sleep(0.4)
    names_after = sorted(
        (x.get("title") or "")
        for x in L.main_buttons()
        if (x.get("title") or "") in L.project_names_snapshot()
    )
    sc.check(
        "E2E-04: only-cleanable filter is present and actually narrows the list",
        cb is not None and len(names_after) > 0 and set(names_after) <= set(names_before) and len(names_after) < len(names_before),
        f"rows {len(names_before)} -> {len(names_after)}",
    )
    clear_btn = e.wait(lambda: next((x for x in L.main_buttons() if (x.get("title") or "") == "清除筛选"), None), timeout=8)
    h.click_el(clear_btn, 0.5)
    # sort control changes order (name sort starts with alphabetical first project)
    try:
        L.q.S.select_popup("排序", "按名称")
        time.sleep(0.8)
        first_name = next(
            (
                (x.get("title") or "")
                for x in L.main_buttons()
                if (x.get("title") or "") in L.project_names_snapshot()
            ),
            "",
        )
        all_names = sorted(n for n in L.project_names_snapshot() if n)
        sc.check("E2E-04: sort by name changes project ordering", bool(first_name) and first_name == all_names[0], f"first={first_name} expected={all_names[:1]}")
        L.q.S.select_popup("排序", "按总占用")
        time.sleep(0.5)
    except Exception as exc:  # noqa: BLE001
        sc.check("E2E-04: sort by name changes project ordering", False, str(exc)[:160])
    # open inspector for rust-full
    L.search_dev("rust-full")
    row = e.wait(lambda: next((x for x in L.main_buttons() if (x.get("title") or "") == "rust-full"), None), timeout=8, desc="rust-full row")
    h.click_el(row, 0.7)
    sc.check("E2E-04: inspector shows project details and Rust entry", "项目详情" in L.texts() and "构建产物" in L.texts() and "查看 Rust 构建产物" in L.blob(), "")
    L.clear_search()
    # E2E-30 local project refresh (refresh-node)
    L.search_dev("refresh-node")
    rb = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and "刷新项目 refresh-node" in ((x.get("title") or "") + (x.get("desc") or ""))), None), timeout=10, desc="refresh project")
    h.click_el(rb, 0.3)
    e.wait(lambda: "最近局部刷新" in L.texts(), timeout=30, interval=0.4, desc="refresh meta shown")
    snap = L.snapshot_json() or {}
    sc.check("E2E-30: project-level local refresh updates snapshot without full rescan", "最近局部刷新" in L.texts() and snap.get("refreshDurationMs") is not None, f"refreshDurationMs={snap.get('refreshDurationMs')}")
    sc.check("E2E-30: snapshot remains usable after local refresh", "仅用于查看" not in L.texts() and L.find_checkbox("选择项目 refresh-node") is not None, "")
    L.clear_search()


def run_31(sc):
    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    L.goto_dev()
    L.clear_search()
    L.scroll_dev_top()
    L.search_dev("rust-full")
    e.wait(lambda: "rust-full" in L.texts(), timeout=20, interval=0.3, desc="rust-full row rendered")
    # create a plan, close it, then change protection rules -> stale & plan invalid
    cb = e.wait(
        lambda: next(
            (x for x in [L.find_checkbox("rust-full")] if x is not None and x.get("enabled", True)),
            None,
        ),
        timeout=30,
        desc="selectable rust-full checkbox",
    )
    h.click_el(cb, 0.5)
    e.wait(lambda: "已选 1 个项目" in L.texts(), timeout=8, interval=0.25, desc="rust-full selected")
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.close_dialog()
    L.clear_search()
    L.goto_settings()
    rule_path = str(L.RA / "rust-full" / "target" / "debug" / "deps")
    fld = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith(L.PREFIX) and "添加保护" in ((x.get("title") or "") + (x.get("desc") or ""))), None), timeout=10, desc="protection input")
    L.fill_field(fld, rule_path)
    b = e.wait(lambda: next((x for x in L.main_buttons() if (x.get("title") or "") == "添加保护" and x.get("enabled", True)), None), timeout=8)
    h.click_el(b, 0.8)
    e.wait(lambda: e.db_query("select count(*) from cleanup_protections where value = ?", (rule_path,))[0][0] == 1, timeout=15, interval=0.3)
    L.goto_dev()
    e.wait(lambda: "扫描结果已过期" in L.texts(), timeout=15, interval=0.4, desc="stale banner after rule change")
    gen = next((x for x in L.main_buttons() if "生成清理计划" in (x.get("title") or "")), None)
    sc.check("E2E-31: protection rule change invalidates prior plan and marks results stale", "扫描结果已过期" in L.texts() and "仅用于查看" in L.texts() and gen is not None and not gen.get("enabled", True), "")
    L.click_button_exact("重新扫描", wait=0.2)
    L.wait_scan_done(240)
    L.search_dev("rust-full")
    time.sleep(0.5)
    sc.check("E2E-31: rescan with protection keeps rust-full protected", "受保护" in L.texts() or "protected" in L.blob(), " | ".join(e.texts_main()[12:28])[:200])
    L.clear_search()
    # remove rule via settings
    L.goto_settings()
    try:
        rm = e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and x["path"].startswith(L.PREFIX)
                    and "移除规则" in ((x.get("title") or "") + (x.get("desc") or ""))
                    and x.get("enabled", True)
                ),
                None,
            ),
            timeout=12,
            interval=0.3,
            desc="remove protection rule button",
        )
    except TimeoutError:
        rm = None
    if rm:
        h.click_el(rm, 0.8)
        try:
            e.wait(
                lambda: e.db_query("select count(*) from cleanup_protections where value = ?", (rule_path,))[0][0] == 0,
                timeout=10,
                interval=0.3,
                desc="protection rule removed",
            )
        except TimeoutError:
            pass
    sc.check(
        "E2E-31: protection rule removable via settings UI",
        rm is not None and e.db_query("select count(*) from cleanup_protections where value = ?", (rule_path,))[0][0] == 0,
        f"rm={'found' if rm else 'missing'}",
    )
    L.goto_dev()
    e.wait(lambda: "扫描结果已过期" in L.texts(), timeout=12, interval=0.4)
    L.click_button_exact("重新扫描", wait=0.2)
    L.wait_scan_done(240)
    sc.check("E2E-31: rescan after rule removal restores cleanable state", "扫描结果已过期" not in L.texts(), "")


def run_32(sc):
    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    L.goto_dev()
    L.clear_search()
    # clear any lingering selection first
    try:
        L.click_button_exact("取消选择", wait=0.4, timeout=3)
    except Exception:  # noqa: BLE001
        pass
    for name in ("node-web", "python-app"):
        cb = L.select_project(name)
    L.clear_search()
    e.wait(lambda: "已选 2 个项目" in L.texts(), timeout=8, interval=0.25, desc="two projects selected")
    sc.check("E2E-32: multi-project selection shows summary of 2 projects", "已选 2 个项目" in L.texts() and "已选 1 项 · 0 B" not in L.texts(), " | ".join(v for v in e.texts_main() if "已选" in v)[:160])
    # switch worktree/global tabs: selection must not leak into worktree summary
    L.dev_tab("Worktree", expect="Worktree 操作")
    time.sleep(0.5)
    wt_txt = L.texts()
    sc.check("E2E-32: switching to Worktree tab does not reuse project selection", "Worktree 操作" in wt_txt and "已选 2 个项目" not in wt_txt, " | ".join(e.texts_main()[:20])[:160])
    L.dev_tab("全局缓存", expect="缓存总占用")
    time.sleep(0.5)
    gc_txt = L.texts()
    sc.check("E2E-32: switching to Global Caches tab keeps project context separate", "缓存总占用" in gc_txt and "已选 2 个项目" not in gc_txt, "")
    L.dev_tab("项目", expect="仅显示可清理")
    time.sleep(0.6)
    # Current product contract: switching tabs clears the shared selection so
    # selections never leak across scopes; verify that and then reselect.
    plan_btn = next((x for x in L.all_buttons() if (x.get("title") or "") == "生成清理计划"), None)
    sc.check("E2E-32: returning to Projects after tab switch has no stale cross-tab selection", "已选 2 个项目" not in L.texts() and plan_btn is not None and not plan_btn.get("enabled", True), " | ".join(v for v in e.texts_main() if "已选" in v or "选择" in v)[:160])
    for name in ("node-web", "python-app"):
        L.select_project(name)
    L.clear_search()
    e.wait(lambda: "已选 2 个项目" in L.texts(), timeout=8, interval=0.25, desc="reselect two projects")
    L.click_button_exact("取消选择", wait=0.5)
    time.sleep(0.3)
    plan_btn = next((x for x in L.all_buttons() if (x.get("title") or "") == "生成清理计划"), None)
    sc.check("E2E-32: clear selection removes all checks and disables plan action", "已选 2 个项目" not in L.texts() and plan_btn is not None and not plan_btn.get("enabled", True), " | ".join(v for v in e.texts_main() if "已选" in v or "选择" in v)[:160])


def run_34(sc):
    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    L.add_root_manual(L.RB)
    L.goto_dev()
    L.clear_search()
    # Add root-b (mega source projects) to enlarge list
    if str(L.RB) not in L.dev_roots():
        L.add_root_manual(L.RB)
        L.wait_scan_done(240)
    L.scroll_dev_top()
    n_projects = L.snapshot_counts()[0]
    sc.check("E2E-34: larger project list loaded for scrolling/filter checks", n_projects >= 15, f"projects={n_projects}")
    L.search_dev("mega")
    sc.check("E2E-34: search narrows list to mega projects", "mega-ws" in L.blob() and "mega-node" in L.blob() and "pinned190" not in L.blob(), " | ".join(e.texts_main()[12:22])[:160])
    L.clear_search()
    # language/kind filter popup (Rust)
    L.q.S.select_popup("全部语言", "Rust")
    time.sleep(1.0)
    sel_val = next((x.get("value") for x in e.dump() if x["role"] == "AXPopUpButton" and "全部语言" in ((x.get("title") or "") + (x.get("value") or ""))), "")
    sc.check("E2E-34: language filter narrows to Rust projects", "Rust" in (sel_val or "") and "rust-full" in L.blob() and "node-web" not in L.blob(), f"value={sel_val} | " + " | ".join(e.texts_main()[12:22])[:140])
    L.click_button_exact("清除筛选", wait=0.7)
    sc.check("E2E-34: clear filters restores full project list", "node-web" in L.blob() and "rust-full" in L.blob(), "")
    # scroll the project list and check content moved
    els = e.dump()
    before = {x["path"]: x.get("y") for x in els if x["role"] == "AXButton" and x.get("title") in ("rust-full", "node-web", "pinned190") and x.get("y") is not None}
    w = u.main_window(e.pid())
    L.r.ensure_focus()
    u.clickto(e.pid(), (w or {}).get("x", 640) + 900, (w or {}).get("y", 169) + 500)
    time.sleep(0.2)
    u.keyto(e.pid(), 121)  # PageDown
    time.sleep(0.7)
    els2 = e.dump()
    after = {x["path"]: x.get("y") for x in els2 if x["role"] == "AXButton" and x.get("title") in ("rust-full", "node-web", "pinned190") and x.get("y") is not None}
    moved = bool(before) and bool(after) and before != after
    sc.check("E2E-34: project list scrolls when content exceeds viewport", moved, f"before={list(before.values())[:3]} after={list(after.values())[:3]}")
    UI.resize(1024, 700)
    time.sleep(0.4)
    bad = UI.main_overflow(UI.win_rect())
    sc.check("E2E-34: no horizontal control overflow at 1024x700", len(bad) == 0, str(bad[:3]))
    UI.resize(1280, 800)
    e.shot("R23-STATE", "E2E-34-filtered", note="Project list filtered and restored", expected="Filter/search/clear and scroll work", actual="")


def run_36(sc):
    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    L.goto_dev()
    # choose stable settings value to verify persistence across restart
    L.goto_settings()
    # toggle theme/language via sidebar global settings
    UI.set_theme_lang("en", "dark")
    time.sleep(0.6)
    en_txt = L.texts()
    sc.check("E2E-36: dark + English theme/locale applied in real UI", ("Cleanup Center" in en_txt or "Cleanup" in en_txt) and "清理中心" not in en_txt, " | ".join(e.texts_main()[:12])[:160])
    e.shot("R23-STATE", "E2E-36-dark-en", note="Dark English theme before restart", expected="English labels and dark theme", actual="")
    hist_before = e.db_query("select count(*) from cleanup_history")[0][0]
    L.stop()
    L.apply_env()
    L.r.launch(home=L.HOME)
    e.wait(
        lambda: any(
            x["role"] == "AXLink"
            and (x.get("title") or "") == "Cleanup Center"
            for x in e.dump()
        ),
        timeout=25,
        interval=0.3,
        desc="English locale persisted in sidebar",
    )
    e.nav_cleanup()
    time.sleep(0.4)
    e.press_nav("Cleanup")
    time.sleep(0.2)
    e.press_nav("Developer Cleanup")
    e.wait(lambda: "Developer Cleanup" in L.texts(), timeout=15, interval=0.3)
    roots_ok = len(L.dev_roots()) >= 1
    hist_after = e.db_query("select count(*) from cleanup_history")[0][0]
    sc.check("E2E-36: restart preserves English locale, dev roots, history and snapshot", "Developer Cleanup" in L.texts() and roots_ok and hist_after == hist_before and L.snapshot_json() is not None, f"roots={len(L.dev_roots())} history={hist_after}/{hist_before} snapshot={L.snapshot_json() is not None}")
    e.shot("R23-STATE", "E2E-36-restarted-en", note="After restart UI remains English with roots/history/snapshot", expected="Persisted locale and data", actual="")
    # restore zh/light for subsequent scenarios
    UI.set_theme_lang("zh", "light")
    time.sleep(0.6)


def main():
    sc = e.Scenario("R23-STATE", "R2.3 Desktop scenarios E2E-01/02/03/04/30/31/32/34/36")
    try:
        run_01(sc)
        run_02(sc)
        run_03(sc)
        run_04_30(sc)
        run_31(sc)
        run_32(sc)
        run_34(sc)
        run_36(sc)
    finally:
        try:
            L.stop()
        except Exception:  # noqa: BLE001
            pass
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if main() else 0)
