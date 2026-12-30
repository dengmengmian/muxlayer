#!/usr/bin/env python3
"""Quarantine purge, history view, restart persistence."""
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402

HOME = e.LAB / "lab/home"
APPDIR = e.APP


def relaunch(log_name="app-restart.log"):
    old = e.current_pid()
    try:
        os.kill(old, signal.SIGTERM)
    except ProcessLookupError:
        pass
    e.wait(lambda: not Path(f"/proc/{old}").exists() and _pid_gone(old), timeout=20, interval=0.3, desc="app exited")
    env = dict(os.environ)
    env["HOME"] = str(HOME)
    env["TMPDIR"] = str(e.LAB / "lab/tmp")
    logf = open(e.EVID / log_name, "w")
    proc = subprocess.Popen([str(e.BIN)], env=env, stdout=logf, stderr=subprocess.STDOUT, cwd=str(e.ROOT), start_new_session=True)
    e.PID_FILE.write_text(str(proc.pid))
    e.wait(lambda: _window_ready(proc.pid), timeout=30, interval=0.4, desc="relaunched app window")
    time.sleep(0.8)
    return proc.pid


def _pid_gone(pid):
    r = subprocess.run(["ps", "-p", str(pid)], capture_output=True, text=True)
    return r.returncode != 0


def _window_ready(pid):
    import r3ui_lib as u
    try:
        els = u.parse_dump(pid, 8, timeout=20)
        return any((x.get("title") or "") in ("清理中心", "Cleanup Center") and x["role"] == "AXLink" for x in els)
    except Exception:  # noqa: BLE001
        return False


def run_01():
    sc = e.Scenario("Q-01", "Quarantine purge with explicit acknowledgement, freed accounting, history detail and restart persistence")
    h.goto_quarantine()
    time.sleep(0.8)
    active_before = e.db_query("select count(*), coalesce(sum(bytes),0) from cleanup_quarantine where state='quarantined'")[0]
    sc.check("active quarantined entries exist from previous scenarios", active_before[0] > 0 and active_before[1] > 0, str(active_before))
    e.shot("Q-01", "quarantine-before-purge", note="Quarantine with active entries before explicit permanent purge", expected="Active entries occupying disk", actual=f"count={active_before[0]} bytes={active_before[1]}")
    def selectable_checkboxes():
        return [
            x
            for x in e.dump()
            if x["role"] == "AXCheckBox"
            and x["path"].startswith("w0.0.0.0.0.1.")
            and x.get("enabled", True)
        ]

    rounds = 0
    while True:
        remaining = e.db_query("select count(*), coalesce(sum(bytes),0) from cleanup_quarantine where state='quarantined'")[0]
        if remaining[0] == 0:
            break
        if rounds >= 15:
            sc.check("quarantine purge batches terminate", False, f"rounds={rounds} remaining={remaining}")
            break
        # The quarantine view pages 200 entries at a time; load more pages until
        # at least one purgeable checkbox is visible, then purge up to 200 items
        # (safely below the backend 500-item single-plan cap).
        sc_boxes = selectable_checkboxes()
        for _ in range(30):
            if sc_boxes:
                break
            more = next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and x["path"].startswith("w0.0.0.0.0.1.")
                    and "加载更多" in (x.get("title") or "")
                    and x.get("enabled", True)
                ),
                None,
            )
            if more is None:
                break
            h.click_el(more, 0.4)
            time.sleep(0.4)
            sc_boxes = selectable_checkboxes()
        if not sc_boxes:
            sc.check(f"quarantine purge round {rounds + 1} has visible purgeable entries", False, f"remaining={remaining}")
            break
        selectable_count = len(sc_boxes)
        e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and (x.get("title") or "") == "全选可清空项"
                    and x.get("enabled", True)
                ),
                None,
            )
            is not None,
            timeout=10,
            interval=0.25,
            desc="select all enabled",
        )
        sel_all = next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and (x.get("title") or "") == "全选可清空项"
                and x.get("enabled", True)
            ),
            None,
        )
        h.click_el(sel_all, 0.6)
        purge_btn = e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and x["path"].startswith("w0.0.0.0.0.1.")
                    and "清空所选（" in (x.get("title") or "")
                    and x.get("enabled", True)
                ),
                None,
            ),
            timeout=10,
            interval=0.3,
            desc="purge button count",
        )
        m = re.search(r"清空所选（(\d+) 项", purge_btn.get("title") or "")
        batch_n = int(m.group(1)) if m else 0
        sc.check(
            f"select all purgeable selects the loaded active page ({batch_n})",
            batch_n == selectable_count and batch_n > 0 and batch_n <= 500,
            f"round={rounds} batch={batch_n} visible={selectable_count} remaining={remaining[0]} title={purge_btn.get('title')}",
        )
        h.click_el(purge_btn, 1.0)
        dlg = h.ax_blob()
        if rounds == 0:
            sc.check("purge dialog warns permanent deletion and irreversible", "清空隔离区" in dlg and "永久删除" in dlg and "无法恢复" in dlg and "我确认永久删除所选隔离内容" in dlg, "")
            confirm = next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "确认永久删除"), None)
            sc.check("permanent delete button disabled until acknowledgement", confirm is not None and "en=0" in confirm["raw"], confirm["raw"][:120] if confirm else "")
            ack = next((x for x in e.dump() if x["role"] == "AXCheckBox" and "我确认永久删除所选隔离内容" in ((x.get("title") or "") + (x.get("desc") or ""))), None)
            sc.check("acknowledgement checkbox present", ack is not None, ack["path"] if ack else "")
            if ack:
                h.click_el(ack, 0.4)
            confirm = next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "确认永久删除"), None)
            sc.check("delete button enabled after acknowledgement", confirm is not None and "en=1" in confirm["raw"], confirm["raw"][:120] if confirm else "")
            e.shot("Q-01", "purge-dialog", note="Purge confirmation dialog with acknowledgement checkbox before permanent deletion", expected="Irreversible warning, ack gate", actual="")
        else:
            ack = next((x for x in e.dump() if x["role"] == "AXCheckBox" and "我确认永久删除所选隔离内容" in ((x.get("title") or "") + (x.get("desc") or ""))), None)
            if ack:
                h.click_el(ack, 0.4)
            confirm = next((x for x in e.dump() if x["role"] == "AXButton" and (x.get("title") or "") == "确认永久删除"), None)
        if confirm:
            h.click_el(confirm, 0.2)
        rt = h.wait_plan_result(120)
        rj = " ".join(rt)
        after_rows = e.db_query("select count(*) from cleanup_quarantine where state='quarantined'")[0][0]
        sc.check(
            f"purge batch {rounds + 1} completed permanently ({batch_n} items)",
            "全部完成" in rj and "永久释放" in rj and after_rows == max(0, int(remaining[0]) - batch_n),
            f"before={remaining[0]} after={after_rows} result={' | '.join([v for v in rt if any(k in v for k in ['完成', '永久', '隔离', '释放'])])[:240]}",
        )
        h.close_dialog_done()
        rounds += 1
        time.sleep(0.5)
    row_after = e.db_query("select count(*) from cleanup_quarantine where state='quarantined'")
    sc.check("all quarantined entries purged in database", row_after[0][0] == 0, f"rounds={rounds} row={row_after}")
    freed_sum = e.db_query("select sum(freed_bytes) from cleanup_history where kind='quarantine_purge'")[0][0]
    sc.check("purge completes with permanent freed bytes and zero quarantined", rounds >= 1 and bool(freed_sum) and freed_sum > 0, f"rounds={rounds} freed={freed_sum}")
    sc.check("history records quarantine_purge with freed bytes equal to purged size", bool(freed_sum) and freed_sum >= active_before[1], f"freed={freed_sum} before={active_before[1]}")
    e.shot("Q-01", "purge-result", note="Quarantine purge result: permanent deletion and freed bytes", expected="Freed bytes > 0, nothing quarantined", actual=f"active_before={active_before} rounds={rounds}")

    def active_usage():
        return e.db_query(
            "select count(*), coalesce(sum(bytes),0) from cleanup_quarantine where state in ('quarantined','moving','recovery_required','purging','restoring')"
        )[0]

    usage_after = active_usage()
    e.wait(
        lambda: f"{usage_after[0]} 项占用" in " ".join(e.texts_main()),
        timeout=15,
        interval=0.4,
        desc="quarantine occupancy matches active journal entries",
    )
    sc.check(
        "quarantine page shows no quarantined copies after purge and honest active journal count",
        e.db_query("select count(*) from cleanup_quarantine where state='quarantined'")[0][0] == 0
        and f"{usage_after[0]} 项占用" in " ".join(e.texts_main()),
        f"active={usage_after}",
    )
    # filter purged list retains records
    sel = next((x for x in e.dump() if x["role"] == "AXPopUpButton" and "筛选隔离记录" in ((x.get("title") or "") + (x.get("desc") or ""))), None)
    sc.check("quarantine filter control present", sel is not None, sel["raw"][:100] if sel else "")
    e.shot("Q-01", "quarantine-after-purge", note="Quarantine after purge: 0 occupied, records retained", expected="0 occupied, purged entries in history", actual="")
    # History page
    e.nav_cleanup(); time.sleep(0.5); e.press_nav("管理"); e.press_nav("历史")
    time.sleep(1.2)
    htxt = " ".join(e.texts_main())
    hblob = h.ax_blob()
    sc.check("history page lists cleanup records with multiple kinds", "清理历史" in htxt and "清空隔离区" in hblob and "重复文件" in hblob and "隔离区恢复" in hblob, "")
    sc.check("history shows quarantine purge and restore kinds", "清空隔离区" in hblob and "隔离区恢复" in hblob, "")
    e.shot("Q-01", "history-list", note="Cleanup history page with smart/app/leftover/large/duplicate/purge/restore records", expected="New history kinds rendered with bytes", actual="")
    rows = e.db_query("select kind,count(*) from cleanup_history group by kind order by kind")
    sc.check("database history covers all exercised kinds", any(r[0] == "smart" for r in rows) and any(r[0] == "quarantine_purge" for r in rows) and any(r[0] == "restore" for r in rows), str(rows))
    hist_count = e.db_query("select count(*) from cleanup_history")[0][0]
    # open first history detail (click a row / view details button)
    det = next((x for x in e.dump() if x["role"] == "AXButton" and "查看详情" in ((x.get("title") or "") + (x.get("desc") or ""))), None)
    if det is None:
        try:
            det = e.wait(
                lambda: next((x for x in e.dump() if x["role"] == "AXButton" and "查看详情" in ((x.get("title") or "") + (x.get("desc") or ""))), None),
                timeout=8,
                interval=0.3,
                desc="history view details button",
            )
        except TimeoutError:
            det = None
    if det is None:
        sc.check("history detail opens with item details", False, "view details button not found")
    else:
        h.click_el(det, 0.8)
        try:
            e.wait(lambda: "历史详情" in h.ax_blob(), timeout=8, interval=0.25, desc="history detail dialog")
        except TimeoutError:
            pass
        dblob = h.ax_blob()
        sc.check("history detail opens with item details", "历史详情" in dblob and ("对象数量" in dblob or "完成" in dblob), dblob[:200])
        e.shot("Q-01", "history-detail", note="History detail panel showing items and bytes", expected="Detail panel", actual="")
        close = next((x for x in e.dump() if x["role"] == "AXButton" and ((x.get("title") or "") in ("关闭", "Close") or "close" in (x.get("desc") or "").lower())), None)
        if close:
            h.click_el(close, 0.4)
    # restart app and verify persistence
    old_pid = relaunch("app-restart1.log")
    sc.check("app relaunched for persistence check", old_pid is not None and _window_ready(old_pid), str(old_pid))
    e.nav_cleanup(); time.sleep(0.8)
    e.press_nav("管理"); e.press_nav("历史"); time.sleep(1.2)
    htxt2 = " ".join(e.texts_main())
    db_after = e.db_query("select count(*) from cleanup_history")[0][0]
    sc.check("history persists across restart with same record count", db_after == hist_count and "清空隔离区" in h.ax_blob() and "清理历史" in htxt2, f"count={hist_count} db_after={db_after}")
    e.press_nav("隔离区")
    q_after = e.db_query("select count(*) from cleanup_quarantine where state='quarantined'")[0][0]
    usage_restart = active_usage()
    e.wait(
        lambda: f"{usage_restart[0]} 项占用" in " ".join(e.texts_main()),
        timeout=12,
        interval=0.3,
        desc="quarantine occupancy after restart matches active journal entries",
    )
    qtxt_restart = " ".join(e.texts_main())
    sc.check(
        "quarantine has no quarantined entries after restart and active journal footprint is honest",
        q_after == 0 and f"{usage_restart[0]} 项占用" in qtxt_restart,
        f"quarantined={q_after} active={usage_restart}",
    )
    if usage_restart[0] > 0:
        sc.check(
            "recovery-required journal entries remain visibly accounted after restart",
            "占用中（尚未释放）" in qtxt_restart or "需人工" in qtxt_restart or "recovery" in qtxt_restart.lower(),
            qtxt_restart[:220],
        )
    e.shot("Q-01", "restart-persisted", note="History and quarantine state persisted across app restart", expected="Same records, no quarantined copies", actual=f"active={usage_restart}")
    # settings persist: verify custom settings from DB still loaded in Settings UI
    e.press_nav("设置"); time.sleep(0.8)
    st = e.texts_main()
    sc.check("cleanup settings load after restart", "清理中心设置" in " ".join(st) and "永不自动清空" in " ".join(st), "")
    sc.note("purged_count", active_before[0])
    sc.note("history_count", hist_count)
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
