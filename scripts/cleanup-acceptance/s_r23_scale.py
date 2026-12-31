#!/usr/bin/env python3
"""R2.3 Desktop scenarios: E2E-24 (large batch plan), E2E-25 (large real
cleanup + rebuild/tests), E2E-26 (cancel mid large cleanup), E2E-33 (rescan
after cleanup updates space), E2E-35 (repeated scans/cleanups append history)."""
import os
import re
import shutil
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


def count_files(root):
    total = 0
    for _b, _d, files in os.walk(str(root)):
        total += len(files)
    return total


def progress_done():
    raw = " ".join(e.texts_main()) + " " + h.ax_blob()
    compact = raw.replace(" ", "").replace("\n", "")
    m = re.search(r"已处理(\d+)/(\d+)项", compact)
    if m:
        return int(m.group(1)), int(m.group(2))
    return None, None

def rescan():
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    L.clear_search()
    L.click_button_exact("重新扫描", wait=0.2)
    L.wait_scan_done(300)


def choose_project(name):
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    L.clear_search()
    L.select_project(name)
    L.clear_search()
    e.wait(lambda: "已选" in L.texts(), timeout=10, interval=0.25, desc=f"project {name} selected")


def plan_and_time(name, timeout=60):
    choose_project(name)
    t0 = time.time()
    L.click_button_contains("生成清理计划", wait=0.1)
    L.wait_plan_dialog(timeout=timeout)
    dt = time.time() - t0
    return dt


def history_rows():
    return e.db_query(
        "select id,kind,status,items_total,items_completed,items_skipped,items_failed,freed_bytes,started_at from cleanup_history order by started_at"
    )


def history_items(hid):
    return e.db_query(
        "select status,reason_code,files_deleted,planned_bytes,freed_bytes from cleanup_history_items where history_id=? order by seq",
        (hid,),
    )


def mega_project():
    snap = L.snapshot_json() or {}
    for p in snap.get("projects", []):
        if p.get("name") == "mega-ws":
            return p, snap
    return None, snap


def run_01(sc):
    mega = L.RB / "mega-ws"
    target = mega / "target"
    node = L.RB / "mega-node"
    src_c001 = mega / "crates/c001/src/lib.rs"
    src_c001_hash = h.sha256_path(src_c001)
    cargo_toml_hash = h.sha256_path(mega / "Cargo.toml")
    bin_tool = target / "debug/tool"

    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RB)
    L.wait_scan_done(300)
    p0, snap0 = mega_project()
    sc.check("E2E-24: mega workspace discovered as cleanable Rust project", p0 is not None and p0.get("status") == "cleanable" and p0.get("cleanableBytes", 0) > 1_000_000_000 and p0.get("cleanableCount", 0) >= 1000, f"cleanable={p0.get('cleanableBytes') if p0 else None} count={p0.get('cleanableCount') if p0 else None}")
    cleanable0 = p0.get("cleanableBytes", 0)
    total0 = p0.get("totalBytes", 0)

    # ---------- E2E-24: large batch plan generation, summary, close = zero deletion ----------
    hist_before = len(history_rows())
    dt_plan = plan_and_time("mega-ws", timeout=90)
    blob = norm(h.ax_blob())
    sc.check("E2E-24: large batch plan dialog generated with summary and confirm enabled", "确认清理计划" in blob and ("预计释放" in blob or "将清理" in blob), blob[:220])
    sc.check("E2E-24: large plan generation responds without UI stall", dt_plan < 60 and dt_plan > 0, f"{dt_plan:.2f}s")
    L.close_dialog()
    time.sleep(0.8)
    p1, _ = mega_project()
    sc.check("E2E-24: closing plan dialog without confirming deletes nothing", bin_tool.exists() and p1.get("cleanableBytes") == cleanable0 and len(history_rows()) == hist_before, f"bin={bin_tool.exists()} cleanable={p1.get('cleanableBytes')} hist={len(history_rows())}/{hist_before}")
    # UI remains responsive after large plan
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    sc.check("E2E-24: UI responsive after closing large plan (project list rendered)", "发现的项目" in L.texts(), "")

    # ---------- E2E-25: large-scale real cleanup completes, residual/source preserved ----------
    dt_plan2 = plan_and_time("mega-ws", timeout=90)
    L.confirm_plan()
    t0 = time.time()
    rt = L.wait_result(300)
    dt_exec = time.time() - t0
    rj = norm(" ".join(rt))
    sc.check("E2E-25: large batch cleanup reports full completion", "全部完成" in rj, rj[:220])
    L.close_dialog()
    rows = history_rows()
    last = rows[-1] if rows else None
    items = history_items(last[0]) if last else []
    completed = [r for r in items if (r[0] or "").lower() == "completed"]
    files_del = sum(int(r[2] or 0) for r in items)
    sc.check(
        "E2E-25: history records all items completed with large freed bytes and files deleted",
        last is not None
        and last[2] == "Completed"
        and last[3] >= 1000
        and last[4] == last[3]
        and len(items) == last[3]
        and len(completed) == len(items)
        and last[7] > 1_000_000_000
        and files_del >= 20000,
        f"hist={last} items={len(items)} files_deleted={files_del} exec={dt_exec:.2f}s",
    )
    sc.check("E2E-25: sources/Cargo.toml untouched and final binary preserved after deep cleanup", h.sha256_path(src_c001) == src_c001_hash and h.sha256_path(mega / "Cargo.toml") == cargo_toml_hash and bin_tool.exists(), f"bin={bin_tool.exists()}")
    sc.check("E2E-25: execution finishes in bounded time and residual files remain in target/release", 0 < dt_exec < 180 and count_files(target / "release") > 0, f"exec={dt_exec:.2f}s release_files={count_files(target / 'release')}")
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    sc.note("e2e25", {"plan_s": round(dt_plan2, 2), "exec_s": round(dt_exec, 2), "items": last[3] if last else 0, "freed": last[7] if last else 0, "files_deleted": files_del})

    # ---------- E2E-33: rescan after cleanup updates space totals ----------
    rescan()
    p2, snap2 = mega_project()
    texts_after = L.texts()
    sc.check(
        "E2E-33: rescan after cleanup shows reduced total and cleanable space",
        p2 is not None and p2.get("totalBytes", 0) < total0 and p2.get("cleanableBytes", 0) < cleanable0 and p2.get("totalBytes", 0) < total0 * 0.5,
        f"total {total0}->{p2.get('totalBytes') if p2 else None} cleanable {cleanable0}->{p2.get('cleanableBytes') if p2 else None}",
    )
    sc.check("E2E-33: UI reflects refreshed scan totals after rescan", "发现的项目" in texts_after and "已识别项目总占用" in texts_after and "正在扫描" not in texts_after, " | ".join(v for v in e.texts_main() if "占用" in v or "可清理" in v)[:200])
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")

    # ---------- rebuild mega workspace and run real cargo test suite ----------
    t0 = time.time()
    test = L.run_cmd([L.CARGO_BIN, "test", "--workspace"], cwd=mega, timeout=600)
    dt_test = time.time() - t0
    sc.check("E2E-25: mega workspace rebuilds and cargo test --workspace passes after cleanup", test.returncode == 0 and "test result: ok" in (test.stdout or ""), f"rc={test.returncode} {dt_test:.1f}s out={(test.stdout or '')[-160:]} err={(test.stderr or '')[-200:]}")
    rescan()
    p3, _ = mega_project()
    sc.check("E2E-25: rebuild regenerates cleanable build artifacts visible after rescan", p3 is not None and p3.get("cleanableCount", 0) >= 100 and p3.get("cleanableBytes", 0) > 100_000_000, f"count={p3.get('cleanableCount') if p3 else None} bytes={p3.get('cleanableBytes') if p3 else None}")

    # ---------- E2E-26: cancel mid large cleanup ----------
    files_before = count_files(target)
    dt_plan3 = plan_and_time("mega-ws", timeout=90)
    L.confirm_plan()
    # Wait until the live progress reports roughly half of the large item set
    # processed, then cancel with a freshly fetched button element.
    target_done = None
    deadline = time.time() + 120
    cancel = None
    while time.time() < deadline:
        done, total = progress_done()
        if done is None:
            time.sleep(0.1)
            continue
        if total and total >= 100:
            if target_done is None:
                target_done = int(total * 0.45)
            if done >= target_done:
                cancel = next((x for x in e.dump() if x["role"] == "AXButton" and "取消清理" in (x.get("title") or "") and x.get("enabled", True)), None)
                if cancel is not None:
                    break
        time.sleep(0.1)
    sc.check("E2E-26: live progress observed before cancellation", target_done is not None and cancel is not None, f"done_target={target_done} cancel={cancel is not None}")
    if cancel is not None:
        h.click_el(cancel, 0.1)
    rt = L.wait_result(300)
    rj = norm(" ".join(rt))
    L.close_dialog()
    sc.check(
        "E2E-26: large cleanup cancel reports cancelled/partial status, not full completion",
        "全部完成" not in rj and any(k in rj for k in ["已取消", "部分完成", "取消"]),
        rj[:220],
    )
    rows = history_rows()
    last = rows[-1] if rows else None
    items = history_items(last[0]) if last else []
    cdone = sum(1 for r in items if (r[0] or "").lower() in ("completed", "partially_completed"))
    ccan = sum(1 for r in items if (r[0] or "").lower() in ("cancelled", "skipped"))
    cpartial = sum(1 for r in items if (r[0] or "").lower() == "partially_completed")
    files_after_cancel = count_files(target)
    sc.check(
        "E2E-26: history records mixed completed/cancelled items with partial deletion",
        last is not None
        and last[2] == "Cancelled"
        and last[4] > 0
        and last[5] > 0
        and ccan > 0
        and 0 < files_after_cancel < files_before,
        f"hist={last} statuses={dict((s, sum(1 for r in items if r[0]==s)) for s in set(r[0] for r in items))} files={files_before}->{files_after_cancel}",
    )
    time.sleep(2.5)
    steady = count_files(target)
    sc.check("E2E-26: cancellation converges with no background deletion after settle", steady == files_after_cancel and steady > 0, f"{files_after_cancel}->{steady}")
    sc.note("e2e26", {"plan_s": round(dt_plan3, 2), "files_before": files_before, "files_after": files_after_cancel, "hist_status": last[2] if last else None, "completed": last[4] if last else None, "total": last[3] if last else None})

    # ---------- E2E-35: repeated consecutive scans and cleanups append history ----------
    rescan()
    snap_a = L.snapshot_json() or {}
    rescan()
    snap_b = L.snapshot_json() or {}
    durations = [snap_a.get("durationMs"), snap_b.get("durationMs")]
    sc.check("E2E-35: consecutive full scans complete with recorded durations", all(isinstance(d, (int, float)) and d > 0 for d in durations) and snap_b.get("state") == "completed", f"durations={durations}")
    hist_before_n = len(history_rows())
    node_p = next((p for p in (snap_b.get("projects") or []) if p.get("name") == "mega-node"), None)
    sc.check("E2E-35: second project mega-node remains cleanable after repeated scans", node_p is not None and node_p.get("cleanableCount", 0) >= 1, f"node={node_p.get('cleanableCount') if node_p else None}")
    dt_plan4 = plan_and_time("mega-node", timeout=30)
    L.confirm_plan()
    rt = L.wait_result(120)
    rj = norm(" ".join(rt))
    L.close_dialog()
    sc.check("E2E-35: subsequent cleanup of another project completes", "全部完成" in rj, rj[:160])
    rows_after = history_rows()
    last = rows_after[-1] if rows_after else None
    items = history_items(last[0]) if last else []
    sc.check(
        "E2E-35: history rows append monotonically with consistent accounting",
        len(rows_after) == hist_before_n + 1
        and last is not None
        and last[2] == "Completed"
        and last[3] == len(items)
        and all((r[0] or "").lower() == "completed" for r in items),
        f"rows={len(rows_after)} hist={last} items={items}",
    )
    rescan()
    snap_c = L.snapshot_json() or {}
    node_after = next((p for p in (snap_c.get("projects") or []) if p.get("name") == "mega-node"), None)
    sc.check(
        "E2E-35: rescan after subsequent cleanup reflects reduced project total",
        node_after is not None and node_after.get("totalBytes", 0) < (node_p.get("totalBytes", 0) if node_p else 0),
        f"node total {(node_p.get('totalBytes') if node_p else None)}->{(node_after.get('totalBytes') if node_after else None)}",
    )
    sc.note("e2e35", {"scan_durations_ms": durations, "plan_s": round(dt_plan4, 2), "history_before": hist_before_n, "history_after": len(rows_after)})


def main():
    sc = e.Scenario("R23-SCALE", "R2.3 Desktop scenarios E2E-24/25/26/33/35")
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
