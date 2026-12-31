#!/usr/bin/env python3
"""R2.3 Desktop scenarios: E2E-08/09/10/29 (Git worktree safety, protection
blockers, post-plan change skip, batch removal keeping branches, partial failure)."""
import os
import shutil
import stat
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


def git(args, cwd):
    r = subprocess.run(["git"] + args, cwd=str(cwd), capture_output=True, text=True)
    return r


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
    h.click_el(el, 0.5)
    return el


def wt_checkbox(label):
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXCheckBox"
                and x["path"].startswith(L.PREFIX)
                and label in ((x.get("title") or "") + (x.get("desc") or ""))
            ),
            None,
        ),
        timeout=10,
        interval=0.25,
        desc=f"worktree checkbox {label}",
    )


def tick_worktree(label):
    cb = wt_checkbox(label)
    h.click_el(cb, 0.5)
    time.sleep(0.4)


def rescan():
    L.goto_dev()
    L.dev_tab("项目", expect="仅显示可清理")
    L.click_button_exact("重新扫描", wait=0.2)
    L.wait_scan_done(240)
    wt_page()


def wt_page():
    L.goto_dev()
    L.dev_tab("Worktree", expect="Worktree 操作")
    time.sleep(0.5)


def run_01(sc):
    L.launch_fresh()
    L.goto_dev()
    L.add_root_manual(L.RA)
    L.wait_scan_done(240)
    wt_page()

    # ---------- E2E-09 protections and post-plan change ----------
    txt = L.texts()
    blob = h.ax_blob()
    sc.check("E2E-09: worktree blockers disclosed (locked/detached/unmerged/dirty/untracked/env/unknown/prunable/main)", "已锁定" in blob and "分离 HEAD" in blob and "未合并" in blob and ("未提交" in blob or "已暂存" in blob) and "未跟踪" in blob and ("受保护" in blob or "受保护文件" in blob) and "失效" in blob, " | ".join(v for v in e.texts_main() if any(k in v for k in ["锁定", "HEAD", "未合并", "未知"]))[:200])
    # post-plan change on clean demo-feature
    click_toggle("移除工作树（保留分支）")
    time.sleep(0.5)
    tick_worktree("git-demo/demo-feature")
    L.click_button_contains("生成移除计划", wait=0.3)
    L.wait_plan_dialog()
    demo_feature = L.RA / "worktrees/demo-feature"
    readme = demo_feature / "README.md"
    orig_readme = readme.read_text() if readme.exists() else None
    readme.write_text((orig_readme or "") + "\nchanged after plan\n")
    time.sleep(0.3)
    L.confirm_plan()
    rt = L.wait_result(120)
    rj = " ".join(rt)
    sc.check("E2E-09: post-plan worktree change is skipped without deletion", ("已跳过" in rj or "跳过" in norm(rj)) and "全部完成" not in norm(rj), norm(rj)[:180])
    L.close_dialog()
    sc.check("E2E-09: worktree directory remains intact after skipped plan", demo_feature.exists() and "changed after plan" in readme.read_text(), "")
    item = e.db_query("select status,reason_code from cleanup_history_items order by rowid desc limit 1")
    sc.check("E2E-09: history item records DIR_CHANGED/DIRTY skip", item and item[0][0].lower() == "skipped" and item[0][1] in ("DIR_CHANGED", "DIRTY"), str(item))
    # restore demo-feature to clean state for E2E-10
    readme.write_text(orig_readme or "")
    g = git(["checkout", "--", "README.md"], demo_feature)
    time.sleep(0.4)
    rescan()

    # ---------- E2E-08 full removal of demo-regen after cleaning regen build output ----------
    click_toggle("仅清理缓存/依赖")
    time.sleep(0.5)
    tick_worktree("git-demo/demo-regen")
    L.click_button_contains("生成清理计划", wait=0.3)
    L.wait_plan_dialog()
    L.confirm_plan()
    rt = L.wait_result(120)
    L.close_dialog()
    time.sleep(0.8)
    rescan()
    click_toggle("移除工作树（保留分支）")
    time.sleep(0.5)
    regen = L.RA / "worktrees/demo-regen"
    cb = wt_checkbox("git-demo/demo-regen")
    sc.check("E2E-08: demo-regen removable after cleaning regenerable build output", cb.get("enabled", False), cb["raw"][:140])
    tick_worktree("git-demo/demo-regen")
    L.click_button_contains("生成移除计划", wait=0.3)
    L.wait_plan_dialog()
    sc.check("E2E-08: removal plan requires explicit acknowledgement and warns directory deletion", "我确认移除这些工作树" in h.ax_blob() and ("保留" in L.texts() and "移除" in L.texts()), "")
    L.confirm_plan()
    rt = L.wait_result(120)
    rj = " ".join(rt)
    L.close_dialog()
    branch = git(["branch", "--list", "feature-regen"], L.RA / "git-demo").stdout.strip()
    sc.check("E2E-08: demo-regen worktree directory removed and branch feature-regen kept", not regen.exists() and "feature-regen" in branch and ("全部完成" in norm(rj) or "已完成" in norm(rj)), f"exists={regen.exists()} branch={branch[:60]} res={norm(rj)[:80]}")
    sc.check("E2E-08: main worktree and other worktrees untouched", (L.RA / "git-demo/.git").exists() and (L.RA / "worktrees/demo-feature").exists(), "")
    rescan()

    # ---------- E2E-10 batch worktree removal across two repos ----------
    click_toggle("移除工作树（保留分支）")
    time.sleep(0.5)
    tick_worktree("git-demo/demo-feature")
    tick_worktree("git-r2/r2-feature")
    sc.check("E2E-10: two worktrees from different repos selected (keep branches)", "已选择 2 个工作树" in L.texts() or "已选 2 项" in L.texts(), " | ".join(v for v in e.texts_main() if "已选" in v)[:160])
    L.click_button_contains("生成移除计划", wait=0.3)
    L.wait_plan_dialog()
    L.confirm_plan()
    rt = L.wait_result(120)
    rj = " ".join(rt)
    L.close_dialog()
    br_demo = git(["branch", "--list", "feature-merged"], L.RA / "git-demo").stdout.strip()
    br_r2 = git(["branch", "--list", "feature-merged"], L.RA / "git-r2").stdout.strip()
    sc.check("E2E-10: batch removal removes both worktrees and preserves both branches", not (L.RA / "worktrees/demo-feature").exists() and not (L.RA / "worktrees/r2-feature").exists() and "feature-merged" in br_demo and "feature-merged" in br_r2 and ("全部完成" in norm(rj) or "已完成" in norm(rj)), f"branches={br_demo.strip()[:20]}/{br_r2.strip()[:20]}")
    sc.check("E2E-10: blocked worktrees remain in both repos", (L.RA / "worktrees/demo-env").exists() and (L.RA / "worktrees/r2-dirty").exists(), "")

    # ---------- E2E-29 Git batch removal partial failure (GIT_REMOVE_FAILED) ----------
    # Create two fresh clean merged worktrees in the isolated lab repos.
    extra1 = L.RA / "worktrees/demo-extra-ok"
    extra2 = L.RA / "worktrees/r2-extra-fail"
    git(["worktree", "add", "-b", "feature-extra-ok", str(extra1), "main"], L.RA / "git-demo")
    git(["worktree", "add", "-b", "feature-extra-fail", str(extra2), "main"], L.RA / "git-r2")
    time.sleep(0.5)
    rescan()
    click_toggle("移除工作树（保留分支）")
    time.sleep(0.5)
    tick_worktree("git-demo/demo-extra-ok")
    tick_worktree("git-r2/r2-extra-fail")
    L.click_button_contains("生成移除计划", wait=0.3)
    L.wait_plan_dialog()
    # Inject failure after plan creation: make target worktree dirs read-only
    # (content unchanged so plan revalidation still proceeds to git remove).
    for p in [extra2, extra2 / ".git"]:
        if p.exists():
            os.chmod(p, 0o555)
    try:
        L.confirm_plan()
        rt = L.wait_result(120)
        rj = " ".join(rt)
        L.close_dialog()
    finally:
        for p in [extra2, extra2 / ".git"]:
            if p.exists():
                os.chmod(p, 0o755)
        for root, dirs, files in os.walk(extra2):
            for n in dirs + files:
                try:
                    os.chmod(os.path.join(root, n), 0o755)
                except OSError:
                    pass
    item_rows = e.db_query("select status, reason_code from cleanup_history_items where history_id = (select id from cleanup_history order by started_at desc limit 1) order by seq")
    failed_reasons = [row[1] for row in item_rows if (row[0] or "").lower() == "failed"]
    sc.check("E2E-29: partial Git removal reports one completed and one failed", any((row[0] or "").lower() == "completed" for row in item_rows) and any((row[0] or "").lower() == "failed" for row in item_rows), str(item_rows))
    sc.check("E2E-29: failed item has GIT_REMOVE_FAILED reason and remains on disk", any("GIT_REMOVE_FAILED" in (x or "") for x in failed_reasons) and extra2.exists(), f"reasons={failed_reasons} exists={extra2.exists()}")
    br_ok = git(["branch", "--list", "feature-extra-ok"], L.RA / "git-demo").stdout.strip()
    br_fail = git(["branch", "--list", "feature-extra-fail"], L.RA / "git-r2").stdout.strip()
    sc.check("E2E-29: branches for both successful and failed removals are preserved", "feature-extra-ok" in br_ok and "feature-extra-fail" in br_fail, f"{br_ok.strip()} / {br_fail.strip()}")
    sc.check("E2E-29: partial failure is not reported as full completion", "全部完成" not in norm(rj), norm(rj)[:160])


def main():
    sc = e.Scenario("R23-WT", "R2.3 Desktop scenarios E2E-08/09/10/29")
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
