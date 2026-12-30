#!/usr/bin/env python3
"""R2.3 Desktop scenarios: E2E-16 (cancel mid-cleanup), E2E-17 (inaccessible
directory + post-plan target removal), E2E-27 (crash/restart recovery),
E2E-28 (concurrent cargo build lock blocks cleanup)."""
import fcntl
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


def norm(s):
    return s.replace(" ", "")


def any_button(substr, timeout=15, enabled_only=True):
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and substr in (x.get("title") or "")
                and (not enabled_only or x.get("enabled", True))
            ),
            None,
        ),
        timeout=timeout,
        interval=0.15,
        desc=f"button {substr}",
    )


def rescan():
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    L.clear_search()
    L.click_button_exact("重新扫描", wait=0.2)
    L.wait_scan_done(240)


def plan_for(project_name):
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    L.clear_search()
    L.select_project(project_name)
    L.clear_search()
    e.wait(lambda: "已选" in L.texts(), timeout=8, interval=0.25, desc="project selection")
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()


def count_files(root):
    total = 0
    for _base, _dirs, files in os.walk(str(root)):
        total += len(files)
    return total


def lock_is_held(lock_path):
    try:
        fd = os.open(str(lock_path), os.O_RDWR)
    except OSError:
        return False
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return True
    finally:
        try:
            fcntl.flock(fd, fcntl.LOCK_UN)
        except OSError:
            pass
        os.close(fd)
    return False


def latest_history():
    rows = e.db_query(
        "select id,kind,status,items_total,items_completed,items_skipped,items_failed from cleanup_history order by started_at desc limit 1"
    )
    return rows[0] if rows else None


def latest_items(history_id):
    return e.db_query(
        "select status,reason_code,files_deleted from cleanup_history_items where history_id=? order by seq",
        (history_id,),
    )


def run_01(sc):
    denied = L.RA / "node-web/denied-dir"
    denied.mkdir(parents=True, exist_ok=True)
    (denied / "inside.txt").write_text("unreadable\n")
    os.chmod(denied, 0)
    L.launch_fresh()
    try:
        L.goto_dev()
        L.add_root_manual(L.RA)
        L.wait_scan_done(240)

        # ---------- E2E-17: unreadable directory disclosed, scan incomplete ----------
        txt = L.texts()
        snap = L.snapshot_json() or {}
        errs = snap.get("errors") or {}
        sc.check(
            "E2E-17: inaccessible directory yields explicit partial-scan disclosure",
            "部分目录无法访问" in txt and snap.get("incomplete") is True and int(errs.get("permissionDenied", 0) or 0) >= 1,
            f"incomplete={snap.get('incomplete')} errors={errs} txt={'部分目录无法访问' in txt}",
        )
    finally:
        os.chmod(denied, 0o755)
    rescan()
    snap2 = L.snapshot_json() or {}
    sc.check(
        "E2E-17: rescan after permission restored completes without incomplete flag",
        snap2.get("incomplete") is False,
        f"incomplete={snap2.get('incomplete')} errors={snap2.get('errors')}",
    )

    # ---------- E2E-17: target removed after plan -> skipped, nothing deleted ----------
    stale = L.RA / "plan-stale"
    plan_for("plan-stale")
    sc.check("E2E-17: plan dialog created for plan-stale", "确认清理计划" in h.ax_blob() or "清理计划" in L.texts(), "")
    shutil.rmtree(stale / "node_modules")
    time.sleep(0.3)
    L.confirm_plan()
    rt = L.wait_result(120)
    rj = norm(" ".join(rt))
    sc.check(
        "E2E-17: plan whose target vanished after creation is skipped without deletion",
        ("已跳过" in rj or ("跳过" in rj and "全部完成" not in rj)) and "全部完成" not in rj,
        rj[:200],
    )
    L.close_dialog()
    hid = latest_history()
    items = latest_items(hid[0]) if hid else []
    sc.check(
        "E2E-17: history records skipped item with DIR_CHANGED/DIRTY and 0 files deleted",
        hid is not None
        and hid[2] != "Completed"
        and any((r[0] or "").lower() == "skipped" and r[1] in ("DIR_CHANGED", "DIRTY") and int(r[2] or 0) == 0 for r in items),
        f"hist={hid} items={items}",
    )
    sc.check("E2E-17: vanished target directory was not recreated or partially deleted", not (stale / "node_modules").exists() and (stale / "package.json").exists(), "")

    # ---------- E2E-28: real cargo build holding target lock blocks cleanup ----------
    slow = L.RA / "slow-build"
    plan_for("slow-build")
    pblob = h.ax_blob()
    sc.check("E2E-28: cleanup plan for slow-build includes multiple objects", "确认清理计划" in pblob and ("将清理" in pblob or "个对象" in pblob), pblob[:160])
    build_rs = slow / "build.rs"
    build_rs.write_text(build_rs.read_text() + "\n// rebuild-trigger-concurrent\n")
    proc = subprocess.Popen(
        [L.CARGO_BIN, "build"],
        cwd=str(slow),
        env=L.sub_env(),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    lock = slow / "target/debug/.cargo-lock"
    held = False
    deadline = time.time() + 15
    while time.time() < deadline:
        if lock.exists() and lock_is_held(lock):
            held = True
            break
        if proc.poll() is not None:
            break
        time.sleep(0.1)
    sc.check("E2E-28: background real cargo build is holding the target lock", held and proc.poll() is None, f"held={held} rc={proc.poll()}")
    L.confirm_plan()
    rt = L.wait_result(120)
    rj = norm(" ".join(rt))
    sc.check(
        "E2E-28: cleanup during active cargo build skips all items and deletes nothing",
        ("已跳过" in rj or "跳过" in rj) and "全部完成" not in rj,
        rj[:200],
    )
    L.close_dialog()
    out, err = proc.communicate(timeout=60)
    sc.check("E2E-28: background cargo build finishes successfully (rc 0)", proc.returncode == 0, f"rc={proc.returncode} err={err[-160:]}")
    hid = latest_history()
    items = latest_items(hid[0]) if hid else []
    sc.check(
        "E2E-28: all planned items skipped with BUILD_IN_PROGRESS and zero deletion",
        hid is not None
        and hid[4] == 0
        and len(items) >= 1
        and all((r[0] or "").lower() == "skipped" and r[1] == "BUILD_IN_PROGRESS" and int(r[2] or 0) == 0 for r in items),
        f"hist={hid} items={items}",
    )
    run_after = L.run_cmd([str(slow / "target/debug/slowbuild")], cwd=slow, timeout=30)
    sc.check("E2E-28: target artifacts preserved after skipped cleanup and binary still runs", (slow / "target/debug/deps").exists() and run_after.returncode == 0 and "slowbuild-ok" in run_after.stdout, f"rc={run_after.returncode} out={run_after.stdout[:60]}")

    # ---------- E2E-16: cancel mid-cleanup of 50k-file node-slow ----------
    slow_root = L.RA / "node-slow/node_modules/slow"
    before_total = count_files(slow_root)
    sc.check("E2E-16: node-slow fixture has 50k files ready for cancellation test", before_total == 50000, f"count={before_total}")
    plan_for("node-slow")
    L.confirm_plan()
    cancel = any_button("取消清理", timeout=10)
    deadline = time.time() + 60
    while time.time() < deadline:
        if count_files(slow_root) <= before_total - 3000:
            break
        time.sleep(0.05)
    h.click_el(cancel, 0.1)
    rt = L.wait_result(180)
    rj = norm(" ".join(rt))
    sc.check(
        "E2E-16: cancellation result reports cancelled/partial status (not full completion)",
        "全部完成" not in rj and any(k in rj for k in ["已取消", "部分完成", "取消"]),
        rj[:220],
    )
    L.close_dialog()
    after_cancel = count_files(slow_root)
    sc.check("E2E-16: cleanup stopped partway with files deleted and files remaining", 0 < before_total - after_cancel < before_total, f"{before_total} -> {after_cancel}")
    hid = latest_history()
    fields = e.db_query("select status,items_completed,items_total from cleanup_history where id=?", (hid[0],))[0]
    item_rows = latest_items(hid[0])
    sc.check(
        "E2E-16: history records cancelled/partial run, not Completed, with partial files_deleted",
        hid is not None
        and hidden_status_not_completed(fields)
        and any(int(r[2] or 0) > 0 for r in item_rows),
        f"hist={fields} items={item_rows}",
    )
    time.sleep(2.2)
    later = count_files(slow_root)
    sc.check("E2E-16: no background deletion continues after cancellation settles", later == after_cancel, f"{after_cancel} -> {later}")

    # ---------- E2E-27: SIGKILL mid-cleanup, restart recovers as Interrupted ----------
    rescan()
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    L.clear_search()
    L.select_project("node-slow")
    L.clear_search()
    e.wait(lambda: "已选" in L.texts(), timeout=8, interval=0.25, desc="node-slow selected again")
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    start_remaining = count_files(slow_root)
    L.confirm_plan()
    killed = False
    deadline = time.time() + 30
    last = start_remaining
    while time.time() < deadline:
        last = count_files(slow_root)
        if last <= start_remaining - 800:
            os.kill(e.pid(), signal.SIGKILL)
            killed = True
            break
        time.sleep(0.05)
    time.sleep(1.0)
    sc.check("E2E-27: app SIGKILLed while cleanup actively deleting files", killed and last < start_remaining, f"start={start_remaining} last={last} killed={killed}")
    hid = latest_history()
    pre_restart = e.db_query("select status from cleanup_history where id=?", (hid[0],))[0][0] if hid else None
    sc.check("E2E-27: crashed run was persisted as Running before restart", pre_restart == "Running" or pre_restart == "RecoveryRequired", f"status={pre_restart}")
    L.relaunch()
    time.sleep(1.2)
    hid2 = latest_history()
    rows2 = e.db_query("select status from cleanup_history where id=?", (hid2[0],)) if hid2 else []
    items2 = latest_items(hid2[0]) if hid2 else []
    sc.check(
        "E2E-27: restart marks interrupted history RecoveryRequired with Interrupted item and never resumes",
        bool(rows2) and rows2[0][0] == "RecoveryRequired" and any((r[0] or "") == "Interrupted" and r[1] == "INTERRUPTED" for r in items2),
        f"hist={rows2} items={items2}",
    )
    L.goto_history()
    htxt = L.texts()
    hblob = norm(h.ax_blob())
    sc.check("E2E-27: history page shows interrupted/recovery status in UI", "上次执行被中断" in htxt or "上次执行被中断" in hblob or "已中断" in hblob, " | ".join(v for v in e.texts_main() if "中断" in v)[:180])
    post_restart = count_files(slow_root)
    time.sleep(2.5)
    steady = count_files(slow_root)
    sc.check("E2E-27: no automatic continuation after restart (remaining files stable)", post_restart == steady and steady <= last, f"{last} -> {post_restart} -> {steady}")
    sc.check("E2E-27: no active cleanup dialog/task after restart", "正在执行" not in L.texts() and "取消清理" not in h.ax_blob(), "")


def hidden_status_not_completed(fields):
    status = (fields[0] or "").lower()
    return status not in ("completed",)


def main():
    sc = e.Scenario("R23-CANCEL", "R2.3 Desktop scenarios E2E-16/17/27/28")
    try:
        run_01(sc)
    finally:
        try:
            L.stop()
        except Exception:  # noqa: BLE001
            pass
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if main() else 0)
