#!/usr/bin/env python3
"""R2.3 Desktop scenarios: E2E-05/06/07/19/20/21/22/23 (Rust build artifacts,
toolchain pins, verified build units, profile/unit overlap, hardlink accounting)."""
import os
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


def click_toggle(title, timeout=10):
    el = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] in ("AXCheckBox", "AXButton")
                and x["path"].startswith(L.PREFIX)
                and (x.get("title") or "") == title
            ),
            None,
        ),
        timeout=timeout,
        interval=0.25,
        desc=f"toggle {title}",
    )
    h.click_el(el, 0.6)
    return el


def back_projects():
    btn = e.wait(
        lambda: next(
            (x for x in e.dump() if x["role"] == "AXButton" and "返回项目" in ((x.get("title") or "") + (x.get("desc") or ""))),
            None,
        ),
        timeout=10,
        interval=0.25,
        desc="back to projects",
    )
    h.click_el(btn, 0.8)


def rescan_from_dev():
    L.goto_dev()
    try:
        L.click_button_exact("重新扫描", wait=0.2, timeout=5)
    except Exception:  # noqa: BLE001
        pass
    L.wait_scan_done(240)


def source_and_bin_hashes(project_dir, rel_bin):
    src = {str(p.relative_to(project_dir)): h.sha256_path(p) for p in (project_dir / "src").rglob("*.rs")}
    binp = project_dir / rel_bin
    return src, (h.sha256_path(binp) if binp.exists() else None)


def run_rust_cleanup(project, mode, pre_check=None, post_checks=None, cc=None):
    L.open_rust_for(project)
    time.sleep(0.6)
    click_toggle(mode)
    time.sleep(0.5)
    if pre_check:
        pre_check()
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    if post_checks is not None:
        L.confirm_plan()
        rt = L.wait_result(180)
        post_checks(rt)
        L.close_dialog()
    return rt if post_checks is not None else None


def run_01_rust(sc):
    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    host_toolchains = sorted(os.listdir(L.HOST_RUSTUP / "toolchains")) if (L.HOST_RUSTUP / "toolchains").is_dir() else []

    # ---------- E2E-07 pinned toolchain installed/missing/conflict, no auto-install ----------
    L.open_rust_for("pinned190")
    time.sleep(0.5)
    t = L.texts()
    sc.check("E2E-07: pinned 1.90 toolchain project is verified and cleanable (no auto-install)", "已验证" in t and "未验证" not in t, " | ".join(e.texts_main()[:18])[:200])
    back_projects()
    L.open_rust_for("rust-missing-pin")
    time.sleep(0.5)
    t = L.texts()
    sc.check(
        "E2E-07: missing pinned toolchain is read-only reason, never auto-installed",
        "未验证" in t and "暂不清理" in h.ax_blob(),
        " | ".join(e.texts_main()[:22])[:200],
    )
    back_projects()
    L.open_rust_for("rust-pin-conflict")
    time.sleep(0.5)
    t = L.texts()
    sc.check(
        "E2E-07: conflicting pin files conservatively block cleanup",
        ("同一目录同时存在" in h.ax_blob() or "rust-toolchain" in h.ax_blob())
        and ("未验证" in t or "受保护" in t),
        " | ".join(v for v in e.texts_main() if "toolchain" in v or "未验证" in v or "受保护" in v)[:200],
    )
    host_after = sorted(os.listdir(L.HOST_RUSTUP / "toolchains")) if (L.HOST_RUSTUP / "toolchains").is_dir() else []
    sc.check("E2E-07: host toolchains unchanged and no 1.96.0 installed", host_after == host_toolchains and "1.96.0" not in host_after, f"{host_toolchains} -> {host_after}")

    # ---------- E2E-19/20/21/22 verified build units + overlap + unknown preservation ----------
    units = L.RA / "rust-units-mixed"
    injected = [
        units / "target/debug/deps/user-note.txt",
        units / "target/debug/deps/.env",
        units / "target/debug/deps/fake-0123456789abcdef.rlib",
        units / "target/debug/deps/unknown-dir/keep-me.txt",
        units / "target/debug/deps/handmade-tool",
        L.FIX / "outside-marker.txt",
    ]
    inj_hashes = {str(p): h.sha256_path(p) for p in injected if p.exists()}
    L.open_rust_for("rust-units-mixed")
    time.sleep(0.7)
    blob = h.ax_blob()
    txt = L.texts()
    sc.check(
        "E2E-19: verified build unit row discovered with exact unit count (16 units)",
        "已验证" in txt and "已验证 16 个 Cargo 构建单元" in blob,
        " | ".join(e.texts_main()[:25])[:200],
    )
    # expand technical details on the unit row
    det = e.wait(lambda: next((x for x in L.all_buttons() if "技术详情" in ((x.get("title") or "") + (x.get("desc") or ""))), None), timeout=8, desc="technical details")
    h.click_el(det, 0.5)
    sc.check("E2E-19: technical details expose path/files/lock verification", "文件数" in L.texts() or "构建锁" in L.texts(), "")
    sc.check(
        "E2E-20: unknown/protected files listed separately and excluded from cleanable units",
        ("受保护" in txt or "状态未知" in txt) and "未归属" in blob and "user-note" not in txt,
        " | ".join(v for v in e.texts_main() if "受保护" in v or "未知" in v or "未归属" in v)[:200],
    )
    # profile/unit overlap: full build keeps only unit row cleanable; profile row blocked by residual
    click_toggle("完整构建")
    time.sleep(0.5)
    sel = L.texts()
    sc.check("E2E-22: profile row blocked by residual; only verified unit row is cleanable", "受保护" in sel or "状态未知" in sel or "无法整组清理" in h.ax_blob(), " | ".join(v for v in e.texts_main() if "受保护" in v or "未知" in v)[:200])
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    dlg = L.texts()
    import re as _re

    dlg_norm = norm(" ".join(dlg))
    m = _re.search(r"将清理(\d+)个对象", dlg_norm)
    plan_objects = int(m.group(1)) if m else -1
    blob_norm = norm(h.ax_blob())
    sc.check(
        "E2E-22: plan contains 15 cleanable unit objects and expected reclaimable bytes (no duplicate deps accounting)",
        ("已验证" in blob_norm or "Verified" in blob_norm)
        and ("构建单元" in dlg_norm or "buildunit" in dlg_norm.lower())
        and plan_objects == 15
        and "14.4MB" in dlg_norm,
        f"objects={plan_objects} | {dlg_norm[:160]}",
    )
    L.close_dialog()
    # E2E-21 unit-level select + close without confirm -> zero delete/history; then confirm
    hist_before = e.db_query("select count(*) from cleanup_history")[0][0]
    before_close = {str(p): (p.exists(), h.sha256_path(p) if p.exists() else None) for p in units.rglob("*") if p.is_file()}
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.close_dialog()
    after_close = {str(p): (p.exists(), h.sha256_path(p) if p.exists() else None) for p in units.rglob("*") if p.is_file()}
    sc.check(
        "E2E-21: closing plan without confirming deletes nothing and records no history",
        e.db_query("select count(*) from cleanup_history")[0][0] == hist_before
        and all(p.exists() for p in injected)
        and before_close == after_close,
        f"files={len(before_close)} history={e.db_query('select count(*) from cleanup_history')[0][0]}/{hist_before}",
    )
    time.sleep(0.5)
    # reselect if needed and execute
    if "已选 1 项" not in L.texts() and "已选" not in L.texts():
        click_toggle("完整构建")
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.confirm_plan()
    rt = L.wait_result(180)
    rj = " ".join(rt)
    sc.check("E2E-21: confirmed unit cleanup completes and removes verified build units", "全部完成" in norm(rj) or "已完成" in norm(rj), rj[:200])
    sc.check("E2E-20: injected unknown/protected files and outside symlink target remain byte-identical", all(p.exists() and h.sha256_path(p) == inj_hashes[str(p)] for p in injected if str(p) in inj_hashes), f"injected={len(inj_hashes)}")
    sc.check("E2E-19: only verified unit files removed (build source/binary preserved)", (units / "src/lib.rs").exists() and (units / "target/debug/unitsapp").exists(), "")
    L.close_dialog()
    sc.note("units_result", rj[:160])

    # ---------- E2E-23 hardlink accounting ----------
    shared = L.RA / "rust-shared"
    L.open_rust_for("rust-shared")
    time.sleep(0.5)
    click_toggle("完整构建")
    time.sleep(0.4)
    sc.check("E2E-23: row discloses shared hardlink usage", "共享硬链接" in h.ax_blob() or "硬链接" in L.texts(), " | ".join(v for v in e.texts_main() if "硬链接" in v)[:200])
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    dlg = L.texts()
    sc.check("E2E-23: plan warnings disclose shared hardlink blocks excluded from reclaimable", "共享硬链接" in dlg or "硬链接" in dlg, dlg[:200])
    L.confirm_plan()
    rt = L.wait_result(180)
    rj = " ".join(rt)
    sc.check("E2E-23: hardlink build cleanup completes with completed items", "全部完成" in norm(rj) or "已完成" in norm(rj), rj[:160])
    L.close_dialog()
    hist = e.db_query("select status, items_completed, hardlink_shared_bytes from cleanup_history order by started_at desc limit 1")
    sc.check(
        "E2E-23: history records completed hardlink accounting without double counting",
        bool(hist) and hist[0][0] == "Completed" and hist[0][1] == 15 and hist[0][2] and hist[0][2] > 0,
        str(hist),
    )
    sc.note("hardlink_history", hist)

    # ---------- E2E-19 cdylib: 2 build units only, active formats accounted ----------
    L.goto_dev()
    try:
        L.click_button_exact("重新扫描", wait=0.2, timeout=5)
    except Exception:  # noqa: BLE001
        pass
    L.wait_scan_done(240)
    L.open_rust_for("rust-cdylib")
    time.sleep(0.6)
    cd_blob = h.ax_blob()
    sc.check(
        "E2E-19: cdylib project reports exactly 2 verified Cargo build units",
        "已验证 2 个 Cargo 构建单元" in cd_blob,
        " | ".join(v for v in L.texts() if "构建单元" in v)[:200],
    )
    back_projects()

    # ---------- E2E-05 pinned190 lightweight cleanup + rebuild/run/test ----------
    L.goto_dev()
    try:
        L.click_button_exact("重新扫描", wait=0.2, timeout=5)
    except Exception:  # noqa: BLE001
        pass
    L.wait_scan_done(240)
    pin = L.RA / "pinned190"
    src_h, bin_h = source_and_bin_hashes(pin, "target/debug/pinned190")
    L.open_rust_for("pinned190")
    time.sleep(0.5)
    click_toggle("轻量")
    time.sleep(0.5)
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.confirm_plan()
    rt = L.wait_result(180)
    rj = " ".join(rt)
    L.close_dialog()
    src_h2, bin_h2 = source_and_bin_hashes(pin, "target/debug/pinned190")
    sc.check("E2E-05: lightweight Rust cleanup removes selected cache and preserves source/binary", ("全部完成" in norm(rj) or "已完成" in norm(rj)) and src_h2 == src_h and bin_h2 == bin_h, f"{rj[:120]}")
    run_bin = L.run_cmd([str(pin / "target/debug/pinned190")], cwd=pin, timeout=30)
    sc.check("E2E-05: preserved binary still runs (pinned-190-ok)", run_bin.returncode == 0 and "pinned-190-ok" in run_bin.stdout, f"rc={run_bin.returncode} out={run_bin.stdout[:60]} err={run_bin.stderr[:120]}")
    cargo_build = L.run_cmd([L.CARGO_BIN, "build"], cwd=pin, timeout=180)
    sc.check("E2E-05: rebuild succeeds", cargo_build.returncode == 0, cargo_build.stderr[-160:])
    cargo_test = L.run_cmd([L.CARGO_BIN, "test"], cwd=pin, timeout=180)
    sc.check("E2E-05: cargo test passes after cleanup", cargo_test.returncode == 0, cargo_test.stderr[-160:])

    # ---------- E2E-06 deep debug/release/custom profile + rebuild ----------
    L.goto_dev()
    try:
        L.click_button_exact("重新扫描", wait=0.2, timeout=5)
    except Exception:  # noqa: BLE001
        pass
    L.wait_scan_done(240)
    custom = L.RA / "rust-custom"
    L.open_rust_for("rust-custom")
    time.sleep(0.5)
    sc.check("E2E-06: custom build-dir / target dir tags disclosed", "custom-target" in h.ax_blob() or "自定义构建目录" in L.texts(), " | ".join(v for v in e.texts_main() if "custom" in v or "构建目录" in v)[:200])
    click_toggle("完整构建")
    time.sleep(0.4)
    hist_custom_before = e.db_query("select count(*) from cleanup_history")[0][0]
    custom_sig_before = L.tree_sig(custom)
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.close_dialog()
    sc.check(
        "E2E-06: closing custom-profile plan without confirming leaves target untouched",
        L.tree_sig(custom) == custom_sig_before and e.db_query("select count(*) from cleanup_history")[0][0] == hist_custom_before,
        "",
    )
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.confirm_plan()
    rt = L.wait_result(180)
    rj = " ".join(rt)
    L.close_dialog()
    sc.check("E2E-06: customdev profile build output removed while final binaries preserved", ("全部完成" in norm(rj) or "已完成" in norm(rj)) and not (custom / "custom-build/customdev/deps").exists() and not (custom / "custom-build/customdev/.fingerprint").exists() and (custom / "custom-target/customdev/customapp").exists() and (custom / "custom-target/debug/customapp").exists() and (custom / "src/lib.rs").exists(), f"{rj[:120]}")
    rebuild = L.run_cmd([L.CARGO_BIN, "build", "--profile", "customdev"], cwd=custom, timeout=180)
    run_c = L.run_cmd([str(custom / "custom-target/customdev/customapp")], cwd=custom, timeout=30) if rebuild.returncode == 0 else None
    sc.check("E2E-06: customdev profile rebuilds and runs after deep cleanup", rebuild.returncode == 0 and run_c is not None and run_c.returncode == 0 and "customapp-ok" in run_c.stdout, f"rc={rebuild.returncode} run={(run_c.stdout if run_c else '')[:60]}")
    # release project debug+release build preserved
    L.goto_dev()
    try:
        L.click_button_exact("重新扫描", wait=0.2, timeout=5)
    except Exception:  # noqa: BLE001
        pass
    L.wait_scan_done(240)
    rel = L.RA / "rust-release"
    L.open_rust_for("rust-release")
    time.sleep(0.4)
    click_toggle("完整构建")
    time.sleep(0.4)
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.confirm_plan()
    rt = L.wait_result(180)
    L.close_dialog()
    rb = L.run_cmd([L.CARGO_BIN, "build"], cwd=rel, timeout=180)
    rbr = L.run_cmd([L.CARGO_BIN, "build", "--release"], cwd=rel, timeout=180)
    sc.check("E2E-06: rust-release debug+release profiles rebuild after deep cleanup", rb.returncode == 0 and rbr.returncode == 0, f"debug={rb.returncode} release={rbr.returncode}")


def main():
    sc = e.Scenario("R23-RUST", "R2.3 Desktop scenarios E2E-05/06/07/19/20/21/22/23")
    try:
        run_01_rust(sc)
    finally:
        try:
            L.stop()
        except Exception:  # noqa: BLE001
            pass
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if main() else 0)
