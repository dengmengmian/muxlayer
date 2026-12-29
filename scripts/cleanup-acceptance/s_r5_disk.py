#!/usr/bin/env python3
"""R5-A Desktop acceptance: disk analysis, treemap/list, drill-down, refresh, cancel."""
import os
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402

TREE = e.LAB / "lab/scan/tree"
CANCEL_TREE = e.LAB / "lab/scan/cancel-tree"


def goto_disk():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("磁盘与文件")
    e.press_nav("磁盘分析")
    time.sleep(1.0)


def open_picker_if_needed():
    els = e.dump()
    fld = next((x for x in els if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.")), None)
    if fld is None:
        b = next((x for x in els if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "分析其他目录"), None)
        if b is not None:
            h.click_el(b, 0.6)
            fld = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.")), None), timeout=10, desc="disk path input")
    return fld


def scan_path(path, timeout=60):
    fld = open_picker_if_needed()
    if fld is None:
        raise RuntimeError("no disk path input")
    h.click_el(fld, 0.2)
    e.fill_focused(str(path))
    time.sleep(0.3)
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "扫描此路径"), None), timeout=10, desc="scan path button")
    h.click_el(btn, 0.1)
    time.sleep(0.25)
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and "扫描完成" in " ".join(e.texts_main()), timeout=timeout, interval=0.25, desc="disk scanning finished")
    time.sleep(0.5)


def table():
    els = e.dump()
    t = next((x for x in els if x["role"] == "AXTable" and x["path"].startswith("w0.0.0.0.0.1.")), None)
    if not t:
        return []
    prefix = t["path"] + "."
    rows = [x for x in els if x["role"] == "AXRow" and x["path"].startswith(prefix) and "." not in x["path"][len(prefix):]]
    out = []
    for r in rows:
        cells = [x.get("value") for x in els if x["path"].startswith(r["path"] + ".") and x["role"] == "AXStaticText" and x.get("value")]
        buttons = [x.get("title") for x in els if x["path"].startswith(r["path"] + ".") and x["role"] == "AXButton"]
        out.append({"path": r["path"], "cells": cells, "buttons": buttons})
    return out


def row_named(name):
    for r in table():
        if r["cells"] and r["cells"][0] == name:
            return r
    return None


def enter_row(name):
    r = row_named(name)
    if not r:
        raise RuntimeError(f"row not found: {name}")
    btn = next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith(r["path"] + ".") and x.get("title") == "进入"), None)
    if not btn:
        raise RuntimeError(f"enter button not found for {name}")
    h.click_el(btn, 1.0)


def click_breadcrumb(name):
    btn = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == name), None), timeout=10, desc=f"breadcrumb {name}")
    h.click_el(btn, 0.9)


def set_view(mode_title):
    # mode_title: 矩形图 or 仅列表
    els = e.dump()
    cb = next((x for x in els if x["role"] == "AXCheckBox" and (x.get("title") or "") == mode_title), None)
    if cb:
        h.click_el(cb, 0.5)


def run_01():
    sc = e.Scenario("R5-DISK-01", "Disk analysis: metrics, categories, treemap/list consistency, drill-down, pagination, unicode, package, hardlinks, refresh")
    goto_disk()
    scan_path(TREE)
    txt = e.texts_main()
    blob = h.ax_blob()
    j = " ".join(txt)
    sc.check("scan completed for tree path", str(TREE) in j and "扫描完成" in j, "")
    sc.check("sealed root read-only warning NOT shown for writable data volume", "当前卷为只读挂载" not in blob, "")
    sc.check("APFS clone/snapshot accounting explained", "APFS 克隆文件与本地快照共享物理块" in j, "")
    sc.check("inaccessible directory reported honestly", "有 2 处目录无法访问，未计入大小" in blob and "locked-dir" in blob, "")
    for v in ["分配大小", "逻辑大小", "文件数", "目录数", "不可访问目录"]:
        sc.check(f"summary metric label present: {v}", v in j, "")
    for v in ["2.99 MB", "10.7 MB", "242", "257"]:
        sc.check(f"summary metric value present: {v}", v in j, "")
    sc.check("hardlink shared bytes reported in root summary", "其中硬链接 100 KB" in blob, "")
    for cat in ["其他 1.09 MB", "视频 784 KB", "应用 296 KB", "图片 296 KB", "缓存 248 KB", "文档 216 KB", "日志 60.0 KB", "开发项目 44.0 KB"]:
        sc.check(f"category chip present: {cat}", cat in j, "")
    sc.check("no delete/cleanup action on disk analysis page", "删除" not in j and "清理所选" not in j, "")
    # treemap default mode
    set_view("矩形图")
    time.sleep(0.5)
    img = next((x for x in e.dump() if x["role"] == "AXImage" and "矩形图" in (x.get("desc") or "")), None)
    sc.check("treemap rendered with accessible size/label summary", img is not None and "分配 2.99 MB" in (img.get("desc") or "") and "11 个子项" in (img.get("desc") or ""), img.get("desc") if img else "missing")
    sc.check("treemap keyboard hint shown", "方向键选择 · Enter 进入 · Backspace 返回" in h.ax_blob(), "")
    e.shot("R5-DISK-01", "treemap-root", note="Disk analysis root treemap with category chips and list table linked", expected="Area proportional treemap, no cleanup action, root metrics", actual="2.99 MB allocated, 11 child dirs")
    # list mode rows
    set_view("仅列表")
    time.sleep(0.5)
    rows = table()
    data = {r["cells"][0]: r["cells"] for r in rows if r["cells"] and r["cells"][0] != "名称"}
    sc.check("list shows 11 child directories (files aggregate, symlinks skipped)", len(data) == 11, str(list(data.keys())))
    sc.check("list values consistent with treemap sizes", data.get("media", [None, None])[1:3] == ["1.05 MB", "1.05 MB"] and data.get("many", [None, None])[1] == "1000 KB" and data.get("siblings", [None, None])[1] == "100 KB", str({k: v[1:3] for k, v in data.items() if k in ("media", "many", "siblings")}))
    sc.check("symlink loop/escape targets not traversed or listed", "loop" not in data and "escape-dir" not in data, "")
    sc.check("locked dir listed as inaccessible 0 B", data.get("locked-dir", [None, None])[1:3] == ["1 处不可访问", "0 B"], str(data.get("locked-dir")))
    # drill into many (230 children)
    enter_row("many")
    e.wait(lambda: "many" in [x.get("title") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "many"], timeout=10, desc="breadcrumb many")
    rows2 = table()
    data2 = [r["cells"][0] for r in rows2 if r["cells"] and r["cells"][0] != "名称"]
    sc.check("drill down into many shows first 200 of 230 dirs with load more", len(data2) == 200 and h.wait_button("加载更多", timeout=5) is not None, f"rows={len(data2)}")
    sc.check("many header reports 230 files / 230 subdirs", "230 个文件" in " ".join(e.texts_main()) and "230 个子目录" in " ".join(e.texts_main()), "")
    h.click_el(h.wait_button("加载更多", exact=True), 0.8)
    e.wait(lambda: len([r for r in table() if r["cells"] and r["cells"][0] not in ("名称",)]) == 230, timeout=10, interval=0.3, desc="230 rows after load more")
    names2 = [r["cells"][0] for r in table() if r["cells"] and r["cells"][0] != "名称"]
    sc.check("load more reveals all 230 sibling directories", len(names2) == 230 and names2[0] != names2[-1], f"count={len(names2)}")
    e.shot("R5-DISK-01", "many-list-230", note="Drilled into many directory: 230 child dirs after load more", expected="230 rows, breadcrumbs root/tree/many", actual=f"{len(names2)} rows")
    # back to root via breadcrumb
    click_breadcrumb("tree")
    e.wait(lambda: len([r for r in table() if r["cells"] and r["cells"][0] not in ("名称",)]) == 11, timeout=10, interval=0.3, desc="root rows after back")
    root_rows_after_back = [r for r in table() if r["cells"] and r["cells"][0] not in ("名称",)]
    root_blob = h.ax_blob()
    sc.check("breadcrumb returns to root", len(root_rows_after_back) == 11 and "tree" in root_blob and "many" not in [r["cells"][0] for r in root_rows_after_back], f"rows={len(root_rows_after_back)}")
    # unicode path
    enter_row("docs")
    e.wait(lambda: row_named("中文资料") is not None, timeout=10, interval=0.3, desc="unicode child row")
    sc.check("chinese/special path displayed correctly", row_named("中文资料") is not None, str(row_named("中文资料")["cells"] if row_named("中文资料") else ""))
    click_breadcrumb("tree")
    # package leaf
    enter_row("apps")
    e.wait(lambda: row_named("Demo.app") is not None, timeout=10, interval=0.3, desc="app package row")
    pkg = row_named("Demo.app")
    sc.check("app bundle shown as package leaf without drill-in", pkg is not None and "进入" not in pkg["buttons"] and "访达" in pkg["buttons"], str(pkg))
    click_breadcrumb("tree")
    # partial refresh after external change
    before = row_named("Caches")
    newf = TREE / "Caches/newblob.bin"
    newf.write_bytes(b"x" * (1_100_000))
    try:
        h.click_el(h.wait_button("刷新当前目录", exact=True), 0.4)
        e.wait(lambda: (row_named("Caches") or {}).get("cells", [None, None])[1] != before["cells"][1], timeout=20, interval=0.4, desc="Caches row refreshed")
        after = row_named("Caches")
        sc.check("partial refresh updates changed subtree value", after["cells"][1] != before["cells"][1], f"{before['cells'][1]} -> {after['cells'][1]}")
        e.shot("R5-DISK-01", "refresh-updated", note="Partial refresh after adding file in Caches subtree", expected="Caches size increases without full rescan", actual=f"{before['cells'][1]} -> {after['cells'][1]}")
    finally:
        newf.unlink(missing_ok=True)
        h.click_el(h.wait_button("刷新当前目录", exact=True), 0.5)
        e.wait(lambda: (row_named("Caches") or {}).get("cells", [None, None])[1] == before["cells"][1], timeout=20, interval=0.4, desc="Caches restored after removing test file")
    sc.check("removing test file and refreshing restores original size", row_named("Caches")["cells"][1] == before["cells"][1], row_named("Caches")["cells"][1])
    sc.note("root_rows", data)
    return sc.finish()


def run_02():
    sc = e.Scenario("R5-DISK-02", "Disk scan cancellation returns partial result and picker switches roots")
    goto_disk()
    heavy = CANCEL_TREE / "extra-dense"
    shutil.rmtree(heavy, ignore_errors=True)
    heavy.mkdir(parents=True, exist_ok=True)
    for i in range(90):
        d = heavy / f"d{i:03d}"
        d.mkdir(exist_ok=True)
        for j in range(160):
            (d / f"f{j}.bin").write_bytes(b"z" * 64)
    try:
        fld = open_picker_if_needed()
        sc.check("picker reachable from existing result view", fld is not None, fld["path"] if fld else "")
        h.click_el(fld, 0.2)
        e.fill_focused(str(CANCEL_TREE))
        time.sleep(0.3)
        btn = h.wait_button("扫描此路径", exact=True, timeout=8)
        h.click_el(btn, 0.05)
        e.wait(lambda: "正在扫描" in " ".join(e.texts_main()), timeout=8, interval=0.05, desc="cancel-tree scanning started")
        cancel = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "取消扫描"), None), timeout=5, interval=0.05, desc="cancel scan button")
        h.click_el(cancel, 0.05)
        e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=30, interval=0.1, desc="cancelled scan finished")
        time.sleep(0.8)
        txt = e.texts_main()
        j = " ".join(txt)
        sc.check("cancelled scan reported as partial result", "已取消（部分结果）" in j and str(CANCEL_TREE) in j, " | ".join(txt[:40])[:240])
        sc.check("partial result still shows browsable node data", len(table()) >= 2, str(len(table())))
        e.shot("R5-DISK-02", "cancelled-partial", note="Disk scan cancelled mid-way: partial result labelled cancelled", expected="Cancelled (partial) state with partial data", actual="")
        fld2 = open_picker_if_needed()
        sc.check("picker can switch back after cancelled scan", fld2 is not None, "")
        if fld2:
            h.click_el(fld2, 0.2)
            e.fill_focused(str(TREE))
            time.sleep(0.3)
            h.click_el(h.wait_button("扫描此路径", exact=True, timeout=8), 0.1)
            time.sleep(0.25)
            e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and "扫描完成" in " ".join(e.texts_main()), timeout=60, interval=0.25, desc="tree scan completed again")
            time.sleep(0.5)
            sc.check("switching analyzed directory via picker works", str(TREE) in " ".join(e.texts_main()) and "扫描完成" in " ".join(e.texts_main()), "")
    finally:
        shutil.rmtree(heavy, ignore_errors=True)
    return sc.finish()


RUNNERS = {"01": run_01, "02": run_02}

if __name__ == "__main__":
    which = sys.argv[1:] or sorted(RUNNERS)
    fails = 0
    for w in which:
        fails += RUNNERS[w]()
    sys.exit(1 if fails else 0)
