#!/usr/bin/env python3
"""R5-B Desktop acceptance: large file management."""
import os
import re
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402

LARGE = e.LAB / "lab/scan/large"
CANCEL_TREE = e.LAB / "lab/scan/cancel-tree"


def goto_large():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("磁盘与文件")
    e.press_nav("大文件")
    time.sleep(1.0)


def find_field(substr):
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and substr
                in ((x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or ""))
            ),
            None,
        ),
        timeout=12,
        desc=f"field {substr}",
    )


def clear_focused():
    e.clear_focused_text()


def ensure_root_large():
    blob = h.ax_blob()
    if str(LARGE) not in blob:
        fld = find_field("输入要扫描的目录路径")
        h.click_el(fld, 0.2)
        e.fill_focused(str(LARGE))
        time.sleep(0.3)
        h.click_el(h.wait_button("添加路径", exact=True), 0.5)


def set_threshold(mb):
    fld = find_field("自定义阈值")
    h.click_el(fld, 0.2)
    e.fill_focused(str(mb))
    time.sleep(0.45)


def start_large_scan(timeout=120):
    btns = [
        x
        for x in e.dump()
        if x["role"] == "AXButton"
        and x["path"].startswith("w0.0.0.0.0.1.")
        and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])
    ]
    btn = btns[0] if btns else None
    if btn is None:
        raise RuntimeError("no large scan button")
    h.click_el(btn, 0.25)
    e.wait(
        lambda: "正在扫描" in " ".join(e.texts_main()) or "发现大文件" in " ".join(e.texts_main()),
        timeout=8,
        interval=0.1,
        desc="large scan started",
    )
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=timeout, interval=0.25, desc="large scan finished")
    time.sleep(0.6)


def rows():
    els = e.dump()
    out = []
    seen = set()
    for cb in els:
        if cb["role"] == "AXCheckBox" and cb["path"].startswith("w0.0.0.0.0.1."):
            title = cb.get("title") or ""
            if title in ("选择本页可选项", "清空选择") or title in seen:
                continue
            rowbtn = next(
                (
                    x
                    for x in els
                    if x["role"] == "AXButton"
                    and (x.get("title") or "").startswith(title + " ")
                    and x["path"].startswith(cb["path"].rsplit(".", 2)[0])
                ),
                None,
            )
            if rowbtn is None:
                rowbtn = next(
                    (
                        x
                        for x in els
                        if x["role"] == "AXButton"
                        and (x.get("title") or "").startswith(title + " ")
                        and " /" in (x.get("title") or "")
                    ),
                    None,
                )
            if rowbtn is not None or title:
                seen.add(title)
                out.append({"checkbox": cb, "title": title, "enabled": cb["enabled"], "row": rowbtn})
    return out


def item_cb(name):
    return next((r["checkbox"] for r in rows() if r["title"] == name), None)


def summary():
    for v in e.texts_main():
        m = re.search(r"已选 (\d+) 项 · ([0-9.]+ [KMG]?B)", v)
        if m:
            return m.group(0)
    return ""


def click_row_button(name_prefix):
    btn = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and (x.get("title") or "").startswith(name_prefix + " ")
            ),
            None,
        ),
        timeout=10,
        desc=f"row button {name_prefix}",
    )
    h.click_el(btn, 0.6)


def rescan_until(pred, timeout=120):
    start_large_scan(timeout=timeout)
    return e.wait(pred, timeout=20, interval=0.4, desc="large view condition")


def goto_cleanup_settings():
    e.nav_cleanup()
    time.sleep(0.6)
    e.press_nav("管理")
    e.press_nav("设置")
    time.sleep(1.2)


def run_01():
    sc = e.Scenario("R5-LARGE-01", "Large file discovery, protection, filters, batch selection, stale revalidation, quarantine and restore")
    goto_large()
    ensure_root_large()
    sf0 = next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.") and "搜索文件名或路径" in ((x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or ""))), None)
    if sf0 and (sf0.get("value") or ""):
        h.click_el(sf0, 0.2)
        clear_focused()
    set_threshold(1)
    start_large_scan()
    txt = e.texts_main()
    j = " ".join(txt)
    blob = h.ax_blob()
    sc.check("scan completed with 7 matched files of 9 checked (threshold 1 MB)", "发现大文件" in j and "已检查 9 个文件" in j and "1.00 MB" in j and "7" in txt, " | ".join(txt[:35])[:260])
    sc.check("threshold excludes below-1MiB files (just-below.bin, artifact.bin absent)", "just-below.bin" not in blob and "artifact.bin" not in blob, "")
    sc.check("dev source file over threshold listed with dev-repo warning tag", "lib.rs" in blob and "开发仓库内" in blob, "")
    sc.check("protected DB and VM image shown and blocked", "disk.qcow2" in blob and "db.sqlite" in blob and "受保护 · 不可选" in blob, "")
    sc.check("sensitive repo/build internals not listed (.git/node_modules/App.app)", ".git" not in blob and "node_modules" not in blob and "bundle-data.bin" not in blob, "")
    rs = rows()
    titles = sorted(r["title"] for r in rs)
    expected = sorted(["big-video.mp4", "disk.qcow2", "db.sqlite", "album.heic", "lib.rs", "exact-1mb.bin", "sparse.img"])
    sc.check("all 7 expected items present, default none selected", titles == expected and summary() == "已选 0 项 · 0 B", f"rows={titles} summary={summary()}")
    for prot in ["disk.qcow2", "db.sqlite"]:
        r = next((x for x in rs if x["title"] == prot), None)
        sc.check(f"protected checkbox disabled for {prot}", r is not None and not r["enabled"], r["checkbox"]["raw"][:120] if r else "")
        if r:
            h.click_el(r["checkbox"], 0.3)
    sc.check("clicking protected checkboxes does not select anything", summary() == "已选 0 项 · 0 B", summary())
    h.click_el(h.wait_button("选择本页可选项", exact=True), 0.6)
    sc.check("batch select picks 5 selectable files totalling 5.25 MB", summary() == "已选 5 项 · 5.25 MB", summary())
    e.shot("R5-LARGE-01", "large-scan-list", note="Large file list with protected DB/VM items, warning tags and batch selection", expected="7 items, 2 protected disabled, 5 selectable selected 5.25 MB", actual=summary())
    sf = find_field("搜索文件名或路径")
    h.click_el(sf, 0.2)
    e.fill_focused("album")
    time.sleep(1.2)
    j2 = " ".join(e.texts_main())
    sc.check("search narrows list to one item", "共 1 项" in j2 and "album.heic" in h.ax_blob(), "")
    sc.check("selection summary keeps hidden selected items and bytes", summary() == "已选 5 项 · 5.25 MB", summary())
    sc.check("plan button still counts all selected items", h.wait_button("移入隔离区（5 项）", timeout=5) is not None, "")
    h.click_el(sf, 0.2)
    clear_focused()
    e.wait(lambda: "共 7 项" in " ".join(e.texts_main()), timeout=10, interval=0.3, desc="search cleared")
    h.click_el(h.wait_button("清空选择", exact=True), 0.5)
    sc.check("clear selection resets to 0", summary() == "已选 0 项 · 0 B", summary())
    # stale plan revalidation: select exact-1mb, create plan, mutate before confirm
    cb = item_cb("exact-1mb.bin")
    h.click_el(cb, 0.4)
    sc.check("single file selected for stale revalidation test", summary().startswith("已选 1 项"), summary())
    h.click_el(h.wait_button("移入隔离区（1 项）", timeout=8), 1.0)
    dlg = h.ax_blob()
    sc.check("large plan dialog names source 大文件 and shows file", "大文件" in dlg and "exact-1mb.bin" in dlg and "移入隔离区" in dlg, "")
    target = LARGE / "exact-1mb.bin"
    orig_len = target.stat().st_size
    target.write_bytes(target.read_bytes() + b"CHANGED-AFTER-PLAN")
    time.sleep(0.3)
    h.click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.3)
    rt = h.wait_plan_result(60)
    rj = " ".join(rt)
    sc.check("post-plan file change blocks execution without false success", "全部完成" not in rj and any(k in rj for k in ["已跳过", "已阻止", "目标在计划后发生变化", "未完成"]), " | ".join([v for v in rt if any(k in v for k in ["跳过", "阻止", "完成", "变化"])])[:240])
    sc.check("changed large file preserved at original path", target.exists() and target.stat().st_size == orig_len + len(b"CHANGED-AFTER-PLAN"), "")
    sc.check("no active quarantine for blocked large file", e.db_query("select count(*) from cleanup_quarantine where original_path like '%exact-1mb.bin' and state='quarantined'")[0][0] == 0, "")
    e.shot("R5-LARGE-01", "large-stale-blocked", note="Large file changed after plan creation; execution refused", expected="Skipped/blocked, file kept", actual="")
    h.close_dialog_done()
    # rescan and success path on album.heic
    rescan_until(lambda: summary() == "已选 0 项 · 0 B" and item_cb("album.heic") is not None)
    album = LARGE / "photos/album.heic"
    album_hash = h.sha256_path(album)
    h.click_el(item_cb("album.heic"), 0.4)
    sc.check("album selected 1 item", summary().startswith("已选 1 项") and "1.17 MB" in summary(), summary())
    h.click_el(h.wait_button("移入隔离区（1 项）", timeout=8), 1.0)
    e.shot("R5-LARGE-01", "large-plan-dialog", note="Large file quarantine plan dialog", expected="Source 大文件, single item, recoverable quarantine semantics", actual="")
    h.click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.3)
    rt2 = h.wait_plan_result(60)
    r2 = " ".join(rt2)
    sc.check("album quarantined successfully with 0 freed", "全部完成" in r2 and "完成 1 / 1" in r2 and "已移入隔离区" in r2, " | ".join([v for v in rt2 if any(k in v for k in ["全部完成", "完成", "隔离", "释放"])])[:240])
    sc.check("album removed from original path", not album.exists(), "")
    q = e.db_query("select source,state,bytes from cleanup_quarantine where original_path like '%album.heic' and state='quarantined'")
    sc.check("quarantine row source large_files with bytes", len(q) == 1 and q[0][0] == "large_files" and q[0][2] >= 1170000, str(q))
    hist = e.db_query("select kind,status,freed_bytes from cleanup_history order by started_at desc limit 1")
    sc.check("history records large_files Completed with zero freed", hist and hist[0][0] == "large_files" and hist[0][1] == "Completed" and hist[0][2] == 0, str(hist))
    e.shot("R5-LARGE-01", "large-result", note="Large file quarantine result", expected="Completed 1/1, quarantined, 0 freed", actual="")
    h.close_dialog_done()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale banner after plan")
    sc.check("large view marks results stale after execution", "扫描结果已过期" in " ".join(e.texts_main()), "")
    rescan_until(lambda: item_cb("album.heic") is None and item_cb("big-video.mp4") is not None)
    sc.check("rescan after quarantine no longer lists album (6 items)", "共 6 项" in " ".join(e.texts_main()), "")
    # restore through quarantine page (cross-module)
    h.goto_quarantine()
    time.sleep(0.8)
    rb = h.restore_button_for(f"{LARGE}/photos/album.heic")
    sc.check("restore button available for large file entry", rb is not None, rb["path"] if rb else "")
    if rb:
        h.click_el(rb, 1.0)
    e.wait(lambda: album.exists(), timeout=20, interval=0.4, desc="album restored")
    sc.check("album restored byte-identical", h.sha256_path(album) == album_hash, "")
    g = e.db_query("select state from cleanup_quarantine where original_path like '%album.heic' order by created_at desc limit 1")
    sc.check("quarantine entry marked restored", g and g[0][0] == "restored", str(g))
    # back to large: stale banner then rescan shows album again
    goto_large()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after restore")
    sc.check("large view reflects external restore as stale", "扫描结果已过期" in " ".join(e.texts_main()), "")
    set_threshold(1)
    rescan_until(lambda: item_cb("album.heic") is not None and "共 7 项" in " ".join(e.texts_main()))
    sc.check("rescan after restore lists album again (7 items)", item_cb("album.heic") is not None and "共 7 项" in " ".join(e.texts_main()), "")
    exists = e.db_query("select count(*) from cleanup_protections where value like '%album.heic%'")[0][0]
    sc.note("album_restored_ok", True)
    return sc.finish()


def run_02():
    sc = e.Scenario("R5-LARGE-02", "Exclude file adds protection; large scan cancellation shows partial results")
    goto_large()
    ensure_root_large()
    set_threshold(1)
    if item_cb("album.heic") is None or "共 7 项" not in " ".join(e.texts_main()):
        start_large_scan()
    click_row_button("album.heic")
    time.sleep(0.4)
    ex = h.wait_button("添加排除", exact=True, timeout=8)
    h.click_el(ex, 1.0)
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after exclusion")
    sc.check("exclude adds protection rule and marks view stale", e.db_query("select count(*) from cleanup_protections where value like '%album.heic%'")[0][0] == 1 and "扫描结果已过期" in " ".join(e.texts_main()), str(e.db_query("select kind,value,note from cleanup_protections where value like '%album.heic%'")))
    e.shot("R5-LARGE-02", "excluded-stale", note="Album excluded; view stale banner prompts rescan", expected="Protection rule added, stale banner", actual="")
    h.click_el(h.wait_button("重新扫描", exact=True), 0.25)
    e.wait(
        lambda: "扫描结果已过期" not in " ".join(e.texts_main())
        and next((r for r in rows() if r["title"] == "album.heic"), {"enabled": True})["enabled"] is False,
        timeout=60,
        interval=0.3,
        desc="excluded file shown protected after rescan",
    )
    sc.check("rescan after exclusion keeps item visible as protected and reduces selectable size", item_cb("album.heic") is not None and not next(r for r in rows() if r["title"] == "album.heic")["enabled"] and "4.08 MB" in " ".join(e.texts_main()), " | ".join(e.texts_main()[15:30])[:200])
    e.shot("R5-LARGE-02", "excluded-protected", note="Album excluded from large scan via 添加排除 and rescan: shown protected, not selectable", expected="Protected row disabled, selectable size reduced", actual="4.08 MB selectable")
    # remove protection rule via cleanup settings UI (keep lab state clean)
    goto_cleanup_settings()
    els = e.dump()
    idx = next((i for i, x in enumerate(els) if "album.heic" in x["raw"]), -1)
    rm = None
    if idx >= 0:
        for j in range(idx, min(len(els), idx + 30)):
            x = els[j]
            if x["role"] == "AXButton" and "移除" in (x.get("title") or ""):
                rm = x
                break
    if rm:
        h.click_el(rm, 0.8)
    sc.check("protection/exclusion rule removed through settings UI", rm is not None and e.db_query("select count(*) from cleanup_protections where value like '%album.heic%'")[0][0] == 0, "")
    goto_large()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after removing protection")
    set_threshold(1)
    h.click_el(h.wait_button("重新扫描", exact=True), 0.25)
    e.wait(
        lambda: "扫描结果已过期" not in " ".join(e.texts_main())
        and next((r for r in rows() if r["title"] == "album.heic"), {"enabled": False})["enabled"] is True
        and "5.25 MB" in " ".join(e.texts_main()),
        timeout=60,
        interval=0.3,
        desc="album selectable again after removing protection",
    )
    sc.check("removing protection and rescanning restores album selectable (5.25 MB)", next(r for r in rows() if r["title"] == "album.heic")["enabled"] and "5.25 MB" in " ".join(e.texts_main()), "")
    # cancel scan
    goto_large()
    ensure_root_large()
    heavy = CANCEL_TREE / "extra-dense"
    shutil.rmtree(heavy, ignore_errors=True)
    heavy.mkdir(parents=True, exist_ok=True)
    for i in range(120):
        d = heavy / f"d{i:03d}"
        d.mkdir(exist_ok=True)
        for j in range(3000):
            with open(d / f"f{j}.bin", "wb") as fh:
                fh.write(b"q" * 64)
    try:
        fld = find_field("输入要扫描的目录路径")
        h.click_el(fld, 0.2)
        e.fill_focused(str(CANCEL_TREE))
        time.sleep(0.3)
        h.click_el(h.wait_button("添加路径", exact=True), 0.6)
        time.sleep(0.4)
        # remove extra 'large' root to keep only cancel-tree? not necessary; scanning both roots slows enough
        set_threshold(1)
        btns = [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])]
        btn = btns[0]
        # The cancel button renders immediately to the left of the primary
        # scan button while scanning; physical click avoids a slow AX dump
        # round-trip that would miss the short scan window.
        cancel_cx = btn["cx"] - btn["w"] - 8
        cancel_cy = btn["cy"]
        h.click_el(btn, 0.0)
        time.sleep(0.25)
        u.activate(e.pid())
        time.sleep(0.1)
        u.click(cancel_cx, cancel_cy)
        e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=30, interval=0.1, desc="large cancelled scan finished")
        time.sleep(0.8)
        j = " ".join(e.texts_main())
        sc.check("cancelled large scan reports partial result honestly", "扫描已取消，当前为部分结果" in j, " | ".join(e.texts_main()[:45])[:250])
        e.shot("R5-LARGE-02", "cancelled-partial", note="Large scan cancelled; partial results banner shown", expected="Cancelled banner", actual="")
    finally:
        shutil.rmtree(heavy, ignore_errors=True)
        # remove cancel-tree root chip(s) if present
        els = e.dump()
        rm_btns = [x for x in els if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "移除" in (x.get("title") or "") and str(CANCEL_TREE) in (x.get("title") or "")]
        for rb in rm_btns[:1]:
            h.click_el(rb, 0.6)
    return sc.finish()


RUNNERS = {"01": run_01, "02": run_02}

if __name__ == "__main__":
    which = sys.argv[1:] or sorted(RUNNERS)
    fails = 0
    for w in which:
        fails += RUNNERS[w]()
    sys.exit(1 if fails else 0)
