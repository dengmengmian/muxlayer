#!/usr/bin/env python3
"""R5-C Desktop acceptance: duplicate file detection, keep-copy protection, cleanup, restore, cancel."""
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
import r7scope as q  # noqa: E402

DUPES = e.LAB / "lab/scan/dupes"
DOCS = e.LAB / "lab/home/Documents"
CANCEL_DIR = e.LAB / "lab/scan/dupes-cancel"


def goto_dupes():
    q.goto("dupes")


def first_root_field():
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "输入" in ((x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or "") + x["raw"])
            ),
            None,
        ),
        timeout=12,
        desc="dupes root field",
    )


def add_root(path):
    q.select_scope("directories")
    texts = " ".join(e.texts_main())
    if str(path) in texts or str(Path(path).resolve()) in texts:
        return
    q.add_dir(path)


def set_min_mb(v):
    q.set_dupes_min_mb(v)


def scan_btn():
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])
            ),
            None,
        ),
        timeout=10,
        desc="dupes scan button",
    )


def start_scan(timeout=180):
    b = scan_btn()
    h.click_el(b, 0.3)
    e.wait(lambda: any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在哈希", "正在比对", "重复组"]), timeout=8, interval=0.1, desc="dupes scan started")
    e.wait(
        lambda: "重复组" in " ".join(e.texts_main())
        and not any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在哈希", "正在比对"]),
        timeout=timeout,
        interval=0.3,
        desc="dupes scan finished",
    )
    time.sleep(0.6)


def summary():
    for v in e.texts_main():
        m = re.search(r"(\d+) 组 · (\d+) 份 · 预计隔离 (.+)", v)
        if m:
            return m.group(0), int(m.group(1)), int(m.group(2))
    return "", None, None


def find_cb(title):
    return next((x for x in e.dump() if x["role"] == "AXCheckBox" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == title), None)


def find_radio(title):
    return next((x for x in e.dump() if x["role"] == "AXRadioButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == title), None)


def select_groups_buttons():
    return [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") == "选择本组可清理副本"]


def plan_button():
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "移入隔离区（" in (x.get("title") or "")
                and "组" in (x.get("title") or "")
            ),
            None,
        ),
        timeout=10,
        desc="dupes plan button",
    )


def select_group_for_path_fragment(fragment):
    els = e.dump()
    idx = next((i for i, x in enumerate(els) if fragment in (x.get("value") or "") or fragment in (x.get("title") or "")), -1)
    if idx < 0:
        return None
    for j in range(idx, min(len(els), idx + 2500)):
        x = els[j]
        if x["role"] == "AXButton" and (x.get("title") or "") == "选择本组可清理副本":
            return x
    return None


def toast_blob():
    return h.ax_blob()


def run_01():
    sc = e.Scenario("R5-DUP-01", "Duplicate detection fidelity, keep selection, last-valid-copy protection, cleanup and restore")
    goto_dupes()
    q.set_scope_directories([DUPES, DOCS], kind="dupes")
    set_min_mb(0)
    start_scan()
    txt = e.texts_main()
    j = " ".join(txt)
    blob = h.ax_blob()
    def card_after(label):
        for i, v in enumerate(txt):
            if v.strip() == label and i + 1 < len(txt):
                return txt[i + 1].strip()
        return None

    sc.check(
        "duplicate scan finds 3 groups / 7 files / 1 hardlink group with 0 selected",
        card_after("重复组") == "3"
        and "7 个文件" in j
        and card_after("硬链接组") == "1"
        and summary()[0].startswith("0 组 · 0 份"),
        f"groups={card_after('重复组')} hardlinks={card_after('硬链接组')} summary={summary()[0]} | {' '.join(txt[10:30])[:200]}",
    )
    sc.check("scope note explains skipped categories", "扫描覆盖报告" in j and ("已跳过项目" in j or "系统保护项" in j), "")
    for name in ["alpha.bin", "beta-copy.bin", "gamma.bin", "notes.txt", "notes-renamed.txt", "docA.pdf", "docB.pdf"]:
        sc.check(f"confirmed duplicate listed: {name}", name in blob, "")
    sc.check("renamed same-content files grouped together", "notes.txt" in blob and "notes-renamed.txt" in blob and "folderA" in blob and "folderB" in blob, "")
    sc.check("user document duplicate tagged with warning", "用户文档目录" in blob, "")
    for neg in ["dupes/n1/same.bin", "dupes/n2/same.bin", "dupes/s1/x.bin", "dupes/s2/y.bin", "dupes/h1/h.bin", "dupes/h2/h.bin", "dupes/q1/q.bin", "dupes/q2/q.bin", "dupes/db1/data.sqlite", "dupes/db2/data.sqlite", "secret1/.env", "secret2/.env", "dupes/node_modules/", "dupes/Package.app", "dupes/repo/.git", "dupes/e1/empty1", "dupes/e2/empty2", "link-to-group.bin"]:
        sc.check(f"negative not reported as duplicate: {neg}", neg not in blob, "")
    sc.check(
        "same-size different-content pair is not grouped",
        (DUPES / "s1/x.bin").read_bytes() != (DUPES / "s2/y.bin").read_bytes()
        and "s1/x.bin" not in blob
        and "s2/y.bin" not in blob,
        "",
    )
    sc.check("hardlink group listed separately as same inode", "硬链接组（1）" in blob and "2 个硬链接路径" in j and "hl/orig.bin" in blob and "hl/link.bin" in blob, "")
    sc.check("no default selection; footer shows 0 groups", summary()[0].startswith("0 组 · 0 份"), summary()[0])
    # default keep choices
    sc.check("keep preselects oldest/stable copy alpha.bin", find_radio("设为保留副本：alpha.bin") is not None and "mark=✓" in find_radio("设为保留副本：alpha.bin")["raw"], "")
    # Change keep to beta-copy
    beta = find_radio("设为保留副本：beta-copy.bin")
    sc.check("keep radio for beta-copy present", beta is not None, "")
    h.click_el(beta, 0.6)
    br = find_radio("设为保留副本：beta-copy.bin")
    ar = find_radio("设为保留副本：alpha.bin")
    cb_beta = find_cb("选择清理副本：beta-copy.bin")
    cb_alpha = find_cb("选择清理副本：alpha.bin")
    sc.check("changing keep swaps radio mark and disables new keep checkbox", br is not None and "mark=✓" in br["raw"] and ar is not None and "mark=✓" not in ar["raw"] and cb_beta is not None and not cb_beta["enabled"] and cb_alpha is not None and cb_alpha["enabled"], "")
    # Selecting group with beta keep selects alpha + gamma (2 copies)
    h.click_el(select_groups_buttons()[0], 0.6)
    s0, g0, c0 = summary()
    sc.check("select group cleanable excludes keep copy (2 of 3 selected)", g0 == 1 and c0 == 2, s0)
    sc.check("plan button shows 1 group", plan_button() is not None and "（1 组）" in (plan_button().get("title") or ""), plan_button().get("title") if plan_button() else "")
    e.shot("R5-DUP-01", "dupes-keep-changed", note="Duplicate group with keep switched to beta-copy; selectable clean copies exclude keep", expected="Keep radio beta, alpha/gamma selectable, 1 group 2 copies selected", actual=s0)
    h.click_el(h.wait_button("清空选择", exact=True), 0.5)
    # reset keep to alpha (baseline)
    h.click_el(find_radio("设为保留副本：alpha.bin"), 0.6)
    sc.check("keep reset to alpha.bin", "mark=✓" in find_radio("设为保留副本：alpha.bin")["raw"], "")
    # Last-valid-copy protection: plan group1 clean copies, mutate keep after plan creation
    h.click_el(select_groups_buttons()[0], 0.6)
    pb = plan_button()
    h.click_el(pb, 1.0)
    dlg = h.ax_blob()
    sc.check("dupes plan dialog shows source 重复文件 and copy names", "重复文件" in dlg and "beta-copy.bin" in dlg and "gamma.bin" in dlg and "alpha.bin" not in dlg.split("保留")[0][-200:], "dialog")
    sc.check("dupes plan dialog explains keep-copy verification", "保留" in dlg and "移入隔离区" in dlg, "")
    e.shot("R5-DUP-01", "dupes-plan-dialog", note="Duplicate group cleanup plan (beta-copy + gamma, keep alpha.bin)", expected="Source duplicates, 2 copies, keep protection", actual="")
    alpha = DUPES / "g1/alpha.bin"
    beta_f = DUPES / "g2/beta-copy.bin"
    gamma_f = DUPES / "g3/gamma.bin"
    orig_stat = alpha.stat()
    orig_alpha = alpha.read_bytes()
    alpha.write_bytes(orig_alpha + b"KEEP-CHANGED-AFTER-PLAN")
    time.sleep(0.3)
    h.click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.3)
    rt = h.wait_plan_result(60)
    rj = " ".join(rt)
    sc.check("changed keep copy blocks group execution", "全部完成" not in rj and any(k in rj for k in ["已阻止", "已跳过", "保留副本", "未完成", "部分完成"]), " | ".join(rt[-30:])[:300])
    sc.check("all copies remain (no last-copy deletion)", beta_f.exists() and gamma_f.exists() and alpha.exists() and not (DUPES / "g1").joinpath(".moved").exists(), "")
    sc.check("no active quarantine copies for blocked group", e.db_query("select count(*) from cleanup_quarantine where original_path like '%/dupes/g2/%' or original_path like '%/dupes/g3/%'")[0][0] == 0, "")
    e.shot("R5-DUP-01", "dupes-keep-changed-blocked", note="Keep copy changed after plan creation; execution blocked, all copies preserved", expected="Blocked outcome, beta/gamma untouched", actual="")
    h.close_dialog_done()
    # Restore original alpha bytes and mtime (so it stays the default keep) and rescan
    alpha.write_bytes(orig_alpha)
    os.utime(alpha, (orig_stat.st_atime, orig_stat.st_mtime))
    time.sleep(0.5)
    start_scan()
    j_after = " ".join(e.texts_main())
    sc.check("rescan after restoring fixture shows 3 groups again (7 files)", "7 个文件" in j_after, " | ".join(e.texts_main()[10:25])[:200])
    # Successful single group cleanup: notes group (group 2)
    notes = DUPES / "folderA/notes.txt"
    notes_copy = DUPES / "folderB/notes-renamed.txt"
    notes_hash = h.sha256_path(notes)
    h.click_el(select_groups_buttons()[1], 0.6)
    s1, g1, c1 = summary()
    sc.check("notes group selected: 1 group 1 copy", g1 == 1 and c1 == 1 and "1.00 MB" in s1, s1)
    h.click_el(plan_button(), 1.0)
    h.click_el(e.find_text("确认移入隔离区", role="AXButton"), 0.3)
    rt2 = h.wait_plan_result(60)
    rj2 = " ".join(rt2)
    sc.check("notes duplicate quarantined Completed 1/1 with 0 freed", "全部完成" in rj2 and "完成 1 / 1" in rj2 and "已移入隔离区" in rj2, " | ".join(rt2[-20:])[:260])
    sc.check("keep copy notes.txt preserved intact, copy notes-renamed.txt moved", notes.exists() and h.sha256_path(notes) == notes_hash and not notes_copy.exists(), "")
    qrow = e.db_query("select source,state,bytes from cleanup_quarantine where original_path like '%notes-renamed.txt' and state='quarantined'")
    sc.check("quarantine row carries duplicate source and state quarantined", len(qrow) == 1 and qrow[0][0] == "duplicates" and qrow[0][1] == "quarantined" and qrow[0][2] > 0, str(qrow))
    hist = e.db_query("select kind,status,freed_bytes from cleanup_history order by started_at desc limit 1")
    sc.check("history records duplicates Completed with zero freed", hist and hist[0][0] == "duplicates" and hist[0][1] == "Completed" and hist[0][2] == 0, str(hist))
    e.shot("R5-DUP-01", "dupes-result", note="Duplicate group cleanup result: quarantined, keep copy intact", expected="Completed, notes.txt kept", actual="")
    h.close_dialog_done()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="dupes stale banner after plan")
    sc.check("dupes view stale after execution", "扫描结果已过期" in " ".join(e.texts_main()), "")
    start_scan()
    blob3 = h.ax_blob()
    sc.check("rescan drops notes group, keeps other groups", "notes-renamed.txt" not in blob3 and "alpha.bin" in blob3 and "docB.pdf" in blob3, "")
    # Restore notes copy via quarantine and verify cross-module
    h.goto_quarantine()
    time.sleep(0.8)
    rb = h.restore_button_for(f"{DUPES}/folderB/notes-renamed.txt")
    sc.check("restore button for duplicate copy present", rb is not None, rb["path"] if rb else "")
    if rb is None:
        raise RuntimeError("restore button for duplicate copy missing")
    h.click_el(rb, 1.0)
    e.wait(lambda: notes_copy.exists(), timeout=20, interval=0.4, desc="notes copy restored")
    sc.check("restored duplicate copy byte-identical to keep", h.sha256_path(notes_copy) == notes_hash, "")
    goto_dupes()
    e.wait(lambda: "扫描结果已过期" in " ".join(e.texts_main()), timeout=15, interval=0.4, desc="dupes stale after restore")
    sc.check("dupes view stale after external restore", "扫描结果已过期" in " ".join(e.texts_main()), "")
    set_min_mb(0)
    start_scan()
    blob4 = h.ax_blob()
    sc.check("rescan after restore includes restored notes duplicate again", "notes-renamed.txt" in blob4, "")
    # Multi-group batch: group1 + docs group (buttons 1st and 3rd)
    g1_files = [alpha, beta_f, gamma_f]
    docs_files = [DOCS / "docA.pdf", DOCS / "archive/docB.pdf"]
    hashes_before = {str(p): h.sha256_path(p) for p in g1_files + docs_files}
    btns = select_groups_buttons()
    h.click_el(btns[0], 0.6)
    h.click_el(select_groups_buttons()[2], 0.6)
    sb, gb, cb = summary()
    sc.check("two groups selected for batch (3 copies total)", gb == 2 and cb == 3, sb)
    h.click_el(plan_button(), 1.0)
    confirm = e.wait(lambda: e.find_text("确认移入隔离区", role="AXButton"), timeout=30, interval=0.3, desc="dupes batch confirm button")
    h.click_el(confirm, 0.3)
    rt3 = h.wait_plan_result(90)
    rj3 = " ".join(rt3)
    sc.check("multi-group batch completed 3/3", "全部完成" in rj3 and "完成 3 / 3" in rj3, " | ".join(rt3[-24:])[:280])
    removed = [p for p in g1_files + docs_files if not p.exists()]
    alive_g1 = [p for p in g1_files if p.exists() and h.sha256_path(p) == hashes_before[str(p)]]
    alive_docs = [p for p in docs_files if p.exists() and h.sha256_path(p) == hashes_before[str(p)]]
    sc.check("three copies removed across two groups and each group keeps an intact verified copy", len(removed) == 3 and len(alive_g1) >= 1 and len(alive_docs) >= 1, f"removed={[p.name for p in removed]} g1_keep={[p.name for p in alive_g1]} docs_keep={[p.name for p in alive_docs]}")
    paths_removed = [str(p) for p in removed]
    qrows = [r for r in e.db_query("select source,state,original_path from cleanup_quarantine where state='quarantined' and source='duplicates' order by created_at") if r[2] in paths_removed]
    sc.check("three quarantined copies from two groups recorded", len(qrows) == 3 and all(r[0] == "duplicates" for r in qrows), str(qrows))
    e.shot("R5-DUP-01", "dupes-batch-result", note="Multi-group batch duplicate cleanup result", expected="Completed 3/3, keeps intact", actual="")
    h.close_dialog_done()
    sc.note("notes_hash", notes_hash)
    return sc.finish()


def run_02():
    sc = e.Scenario("R5-DUP-02", "Duplicate cleanup cancellation preserves group keeps and reports honest partial status")
    shutil.rmtree(CANCEL_DIR, ignore_errors=True)
    CANCEL_DIR.mkdir(parents=True, exist_ok=True)
    payload = bytes([0x5A]) * 65536
    total_copies = 1500
    for i in range(total_copies):
        (CANCEL_DIR / f"f{i:04d}.bin").write_bytes(payload)
    goto_dupes()
    q.set_scope_directories([CANCEL_DIR], kind="dupes")
    set_min_mb(0)
    start_scan()
    btn = select_group_for_path_fragment("dupes-cancel/f0000.bin")
    sc.check("cancel group select-all control found", btn is not None, btn["path"] if btn else "")
    s0, g0, c0 = summary()
    if btn:
        h.click_el(btn, 0.8)
    s1, g1, c1 = summary()
    sc.check("1500-copy group selects 1499 cleanable copies in 1 group", g1 == 1 and c1 == total_copies - 1, f"{s0} -> {s1}")
    pb = plan_button()
    sc.check("plan button reflects 1 group", "（1 组）" in (pb.get("title") or ""), pb.get("title"))
    h.click_el(pb, 0.3)
    confirm = e.wait(lambda: e.find_text("确认移入隔离区", role="AXButton"), timeout=30, interval=0.25, desc="dupes cancel plan confirm")
    h.click_el(confirm, 0.1)
    cancel = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and "取消执行" in (x.get("title") or "")), None), timeout=15, interval=0.1, desc="cancel execution button")
    h.click_el(cancel, 0.1)
    rt = h.wait_plan_result(90)
    rj = " ".join(rt)
    sc.check("cancelled batch does not report full completion", "全部完成" not in rj and any(k in rj for k in ["已取消", "部分完成", "未完成"]), " | ".join([v for v in rt if any(k in v for k in ["完成", "取消", "已移入", "跳过"])])[:280])
    keep_f = CANCEL_DIR / "f0000.bin"
    sc.check("keep copy f0000.bin preserved intact", keep_f.exists() and keep_f.read_bytes() == payload, "")
    remaining = [p for p in CANCEL_DIR.iterdir() if p.is_file()]
    moved = total_copies - len(remaining)
    sc.check("cancellation stops partway with both moved and remaining copies", 0 < moved < total_copies - 1 and len(remaining) > 1, f"moved={moved} remaining={len(remaining)}")
    h.close_dialog_done()
    e.shot("R5-DUP-02", "dupes-cancel-result", note="Duplicate cleanup cancelled with 1500-copy group", expected="Cancelled/partial status, keep copy intact", actual=f"moved={moved} remaining={len(remaining)}")
    hrow = e.db_query("select kind,status,items_completed,items_failed from cleanup_history order by started_at desc limit 1")
    sc.check("history records non-completed cancellable result", hrow and hrow[0][0] == "duplicates" and hrow[0][1] != "Completed", str(hrow))
    # remove test root chip and directory leftovers
    q.remove_dir(CANCEL_DIR)
    shutil.rmtree(CANCEL_DIR, ignore_errors=True)
    sc.note("moved", moved)
    sc.note("remaining", len(remaining))
    return sc.finish()


RUNNERS = {"01": run_01, "02": run_02}

if __name__ == "__main__":
    which = sys.argv[1:] or sorted(RUNNERS)
    fails = 0
    for w in which:
        fails += RUNNERS[w]()
    sys.exit(1 if fails else 0)
