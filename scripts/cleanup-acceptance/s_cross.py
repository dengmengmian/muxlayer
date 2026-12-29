#!/usr/bin/env python3
"""Cross-module consistency: same files across disk/large/duplicates/smart, stale views, protection rules."""
import os
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402
import s_r5_large as L  # noqa: E402
import s_r5_dupes as D  # noqa: E402

CROSS = e.LAB / "lab/scan/cross"


def make_fixture():
    shutil.rmtree(CROSS, ignore_errors=True)
    payload = bytes([0x77]) * 1_258_291
    (CROSS / "a").mkdir(parents=True, exist_ok=True)
    (CROSS / "b").mkdir(parents=True, exist_ok=True)
    (CROSS / "a/x.bin").write_bytes(payload)
    (CROSS / "b/y.bin").write_bytes(payload)
    for rel, size, byte in [
        ("proj/target/artifact.bin", 2_000_000, 0x66),
        ("proj/.git/objects/obj.bin", 1_500_000, 0x67),
        ("proj/node_modules/pkg/a.bin", 1_500_000, 0x68),
    ]:
        p = CROSS / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(bytes([byte]) * size)


def remove_all_roots():
    for _ in range(10):
        btns = [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and "移除扫描目录" in (x.get("title") or "")]
        if not btns:
            break
        h.click_el(btns[0], 0.4)


def click_stale_rescan():
    b = e.wait(
        lambda: next(
            (x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") in ("重新扫描", "Rescan")),
            None,
        ),
        timeout=30,
        desc="rescan button",
    )
    h.click_el(b, 0.25)
    time.sleep(0.8)
    e.wait(lambda: any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在哈希", "正在比对", "正在扫描", "共 ", "没有发现", "未发现"]), timeout=8, interval=0.1, desc="rescan started")
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and "正在枚举" not in " ".join(e.texts_main()) and "正在计算" not in " ".join(e.texts_main()) and "正在哈希" not in " ".join(e.texts_main()) and "正在比对" not in " ".join(e.texts_main()), timeout=180, interval=0.3, desc="rescan finished")
    e.wait(lambda: "扫描结果已过期" not in " ".join(e.texts_main()), timeout=60, interval=0.3, desc="stale banner cleared after rescan")
    time.sleep(0.8)


def run_01():
    sc = e.Scenario("CROSS-01", "Cross-module consistency: same file in large + duplicates, stale invalidation, restore sync, exclusion rules")
    make_fixture()
    # ---------- Large scan of cross fixture ----------
    L.goto_large()
    remove_all_roots()
    fld = L.find_field("输入要扫描的目录路径")
    h.click_el(fld, 0.2)
    e.fill_focused(str(CROSS))
    time.sleep(0.3)
    h.click_el(h.wait_button("添加路径", exact=True), 0.5)
    L.set_threshold(1)
    L.start_large_scan()
    rows = [r["title"] for r in L.rows()]
    sc.check("large scan finds only safe files (x/y), skipping target/.git/node_modules/.app internals", sorted(rows) == ["x.bin", "y.bin"], str(rows))
    sc.check("active-build-like target artifact never offered by large module", "artifact.bin" not in h.ax_blob() and "node_modules" not in h.ax_blob(), "")
    # ---------- Duplicate scan of cross fixture ----------
    D.goto_dupes()
    remove_all_roots()
    D.add_root(CROSS)
    D.set_min_mb(0)
    D.start_scan()
    blob = h.ax_blob()
    sc.check("duplicate scan groups identical x.bin and y.bin", "a/x.bin" in blob and "b/y.bin" in blob and "共 2 项" in blob or "2 份" in " ".join(e.texts_main()), "")
    sc.check("duplicate scan skips target/.git/node_modules contents", "proj/target" not in blob and "proj/.git" not in blob and "proj/node_modules" not in blob, "")
    # ---------- Large module moves x.bin; duplicate view becomes stale ----------
    L.goto_large()
    time.sleep(0.8)
    xcb = L.item_cb("x.bin")
    sc.check("large view still offers x.bin before cross-module mutation", xcb is not None, "")
    h.click_el(xcb, 0.4)
    h.click_el(h.wait_button("移入隔离区（1 项）", timeout=8), 1.0)
    h.click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.3)
    rt = h.wait_plan_result(60)
    sc.check("large module quarantines x.bin while y.bin stays", "全部完成" in " ".join(rt) and not (CROSS / "a/x.bin").exists() and (CROSS / "b/y.bin").exists(), "")
    h.close_dialog_done()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after own cleanup")
    sc.check("large view stale after cleanup", "扫描结果已过期" in " ".join(e.texts_main()), "")
    # duplicates module was not active but cached view should be stale when visited
    D.goto_dupes()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="dupes stale after large module cleanup")
    sc.check("duplicates view detects stale result from another module", "扫描结果已过期" in " ".join(e.texts_main()), "")
    pb = D.plan_button()
    sc.check("stale duplicates plan button disabled", pb is not None and "en=0" in pb["raw"], pb["raw"][:120] if pb else "")
    e.shot("CROSS-01", "dupes-stale-after-large", note="Duplicate view from another module shown stale; plan disabled", expected="Stale banner, disabled plan", actual="")
    click_stale_rescan()
    blob2 = h.ax_blob()
    sc.check("duplicates rescan after cross-module quarantine finds no identical pair", "x.bin" not in blob2 and "y.bin" not in blob2 or "未发现内容完全相同的重复文件" in " ".join(e.texts_main()), " | ".join(e.texts_main()[15:25])[:180])
    # large rescan sees y only
    L.goto_large()
    L.set_threshold(1)
    click_stale_rescan()
    rows2 = [r["title"] for r in L.rows()]
    sc.check("large rescan after moving x lists only y.bin", rows2 == ["y.bin"], str(rows2))
    # ---------- Restore x.bin and verify both modules sync ----------
    h.goto_quarantine()
    time.sleep(0.8)
    rb = h.restore_button_for(f"{CROSS}/a/x.bin")
    sc.check("x.bin quarantine entry restorable", rb is not None, rb["path"] if rb else "")
    if rb:
        h.click_el(rb, 1.0)
    e.wait(lambda: (CROSS / "a/x.bin").exists(), timeout=20, interval=0.4, desc="x.bin restored")
    sc.check("x.bin restored byte-identical", (CROSS / "a/x.bin").exists() and (CROSS / "a/x.bin").read_bytes() == (CROSS / "b/y.bin").read_bytes(), "")
    D.goto_dupes()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="dupes stale after restore")
    sc.check("duplicates view stale after cross-module restore", "扫描结果已过期" in " ".join(e.texts_main()), "")
    D.set_min_mb(0)
    click_stale_rescan()
    blob3 = h.ax_blob()
    sc.check("duplicates rescan sees restored pair again", "a/x.bin" in blob3 and "b/y.bin" in blob3 and "2 份" in " ".join(e.texts_main()), "")
    L.goto_large()
    L.set_threshold(1)
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after restore")
    click_stale_rescan()
    rows3 = sorted(r["title"] for r in L.rows())
    sc.check("large rescan sees restored x.bin and y.bin", rows3 == ["x.bin", "y.bin"], str(rows3))
    # ---------- Exclusion/protection rule shared across modules and settings ----------
    L.click_row_button("x.bin")
    time.sleep(0.4)
    h.click_el(h.wait_button("添加排除", exact=True, timeout=8), 1.0)
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after exclusion")
    sc.check("add exclusion creates shared protection rule", e.db_query("select count(*) from cleanup_protections where value like '%cross/a/x.bin%'")[0][0] == 1, "")
    click_stale_rescan()
    xr = next((r for r in L.rows() if r["title"] == "x.bin"), None)
    sc.check("excluded file shown protected after large rescan", xr is not None and not xr["enabled"] and "受保护" in h.ax_blob(), "")
    # settings shows the rule created by large module
    e.nav_cleanup(); time.sleep(0.6); e.press_nav("管理"); e.press_nav("设置"); time.sleep(1.0)
    sblob = h.ax_blob()
    sc.check("cleanup settings displays exclusion rule created by large module", "cross/a/x.bin" in sblob and "大文件排除规则" in sblob, "")
    e.shot("CROSS-01", "settings-exclusion-from-large", note="Exclusion rule created in large module visible in cleanup settings", expected="Custom protection row with path and note", actual="")
    # duplicate scan obeys the exclusion
    D.goto_dupes()
    D.set_min_mb(0)
    click_stale_rescan()
    dblob = h.ax_blob()
    sc.check("duplicate scan respects shared exclusion rule (x.bin not offered)", "cross/a/x.bin" not in dblob or "未发现内容完全相同的重复文件" in " ".join(e.texts_main()), "")
    # remove rule via settings UI
    e.nav_cleanup(); time.sleep(0.6); e.press_nav("管理"); e.press_nav("设置"); time.sleep(1.0)
    els = e.dump()
    idx = next((i for i, x in enumerate(els) if "cross/a/x.bin" in x["raw"]), -1)
    rm = None
    for j in range(idx, min(len(els), idx + 30)):
        x = els[j]
        if x["role"] == "AXButton" and "移除" in (x.get("title") or ""):
            rm = x
            break
    sc.check("remove control present for exclusion rule in settings", rm is not None, rm["path"] if rm else "")
    if rm:
        h.click_el(rm, 0.8)
    sc.check("exclusion rule removed through settings UI", e.db_query("select count(*) from cleanup_protections where value like '%cross/a/x.bin%'")[0][0] == 0, "")
    # views stale again after removing protection; rescan restores
    D.goto_dupes()
    D.set_min_mb(0)
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="dupes stale after removing protection")
    click_stale_rescan()
    sc.check("duplicates rescan groups x.bin/y.bin after rule removal", "a/x.bin" in h.ax_blob() and "b/y.bin" in h.ax_blob(), "")
    L.goto_large()
    L.set_threshold(1)
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="large stale after removing protection")
    click_stale_rescan()
    xr2 = next((r for r in L.rows() if r["title"] == "x.bin"), None)
    sc.check("large rescan makes x.bin selectable again", xr2 is not None and xr2["enabled"], "")
    # cleanup roots + fixture
    remove_all_roots()
    D.goto_dupes(); remove_all_roots()
    shutil.rmtree(CROSS, ignore_errors=True)
    sc.check("cross-module fixture cleaned after verification (no user data touched)", not CROSS.exists(), "")
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
