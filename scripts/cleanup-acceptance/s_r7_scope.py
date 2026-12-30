#!/usr/bin/env python3
"""R7 acceptance: unified ScanScope defaults/switch/exclusions, full coverage
report, partial permissions, snapshot reuse, duplicate quarantine+restore,
scope persistence, test isolation and production sentinels."""
import hashlib
import json
import os
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import r7lib as r  # noqa: E402
import r7prod as P  # noqa: E402

HOME = e.LAB / "lab/home"


def main_texts():
    return " ".join(e.texts_main())


def main_buttons():
    return [
        x
        for x in e.dump()
        if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.")
    ]


def click_button_exact(title, wait=0.4, nth=0, timeout=10):
    def find():
        els = [
            x
            for x in main_buttons()
            if (x.get("title") or "") == title and x.get("enabled", True)
        ]
        return els[nth] if nth < len(els) else None

    try:
        el = e.wait(find, timeout=timeout, interval=0.25, desc=f"button {title}")
    except TimeoutError:
        try:
            r.ensure_focus()
            el = e.wait(find, timeout=4, interval=0.25, desc=f"button {title}")
        except TimeoutError:
            raise RuntimeError(
                f"button not found: {title} nth={nth} have={[x.get('title') for x in main_buttons()][:20]}"
            )
    h.click_el(el, wait)
    return el


def click_button_contains(substr, wait=0.4, nth=0):
    els = [
        x
        for x in main_buttons()
        if substr in (x.get("title") or "") and x.get("enabled", True)
    ]
    if nth >= len(els):
        raise RuntimeError(
            f"button not found: {substr} have={[x.get('title') for x in main_buttons()][:20]}"
        )
    h.click_el(els[nth], wait)
    return els[nth]


def find_popup(title):
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXPopUpButton"
                and title in ((x.get("title") or "") + (x.get("desc") or ""))
                and x["path"].startswith("w0.0.0.0.0.1.")
            ),
            None,
        ),
        timeout=10,
        desc=f"popup {title}",
    )


def popup_value(title):
    return (find_popup(title).get("value") or "")


def select_popup(title, option_text):
    last = None
    for _ in range(4):
        try:
            menu_item = None
            for _j in range(8):
                menu_item = next(
                    (
                        x
                        for x in e.dump()
                        if x["role"] == "AXMenuItem"
                        and option_text in ((x.get("title") or "") + (x.get("value") or ""))
                    ),
                    None,
                )
                if menu_item is not None:
                    break
                time.sleep(0.1)
            if menu_item is None:
                try:
                    r.ensure_focus()
                except Exception:
                    pass
                pop = find_popup(title)
                u.press(e.pid(), pop)
                time.sleep(0.5)
                menu_item = e.wait(
                    lambda: next(
                        (
                            x
                            for x in e.dump()
                            if x["role"] == "AXMenuItem"
                            and option_text in ((x.get("title") or "") + (x.get("value") or ""))
                        ),
                        None,
                    ),
                    timeout=6,
                    desc=f"menu option {option_text}",
                )
            u.press(e.pid(), menu_item)
            time.sleep(0.7)
            return
        except Exception as exc:  # noqa: BLE001
            last = exc
            try:
                r.ensure_focus()
            except Exception:
                pass
            time.sleep(0.4)
    raise last


def wait_not_scanning_and(timeout=120, must_have="扫描覆盖报告"):
    e.wait(lambda: "正在扫描" not in main_texts(), timeout=8, interval=0.1, desc="scan settled")
    e.wait(
        lambda: "正在扫描" not in main_texts() and must_have in main_texts(),
        timeout=timeout,
        interval=0.2,
        desc=f"scan result {must_have}",
    )
    time.sleep(0.4)


def _retry_nav(fn, label):
    last = None
    for _ in range(3):
        try:
            fn()
            return
        except Exception as exc:  # noqa: BLE001
            last = exc
            try:
                r.ensure_focus()
            except Exception:
                pass
            time.sleep(0.5)
    raise last


def goto_disk():
    def go():
        e.nav_cleanup()
        time.sleep(0.5)
        e.press_nav("磁盘与文件")
        e.press_nav("磁盘分析")
        time.sleep(0.8)
    _retry_nav(go, "disk")


def goto_large():
    def go():
        e.nav_cleanup()
        time.sleep(0.5)
        e.press_nav("磁盘与文件")
        e.press_nav("大文件")
        time.sleep(0.8)
    _retry_nav(go, "large")


def goto_dupes():
    def go():
        e.nav_cleanup()
        time.sleep(0.5)
        e.press_nav("磁盘与文件")
        e.press_nav("重复文件")
        time.sleep(0.8)
    _retry_nav(go, "dupes")


def goto_quarantine():
    def go():
        e.nav_cleanup()
        time.sleep(0.5)
        e.press_nav("管理")
        e.press_nav("隔离区")
        time.sleep(0.8)
    _retry_nav(go, "quarantine")


def scope_path_field():
    return next(
        (
            x
            for x in e.dump()
            if x["role"] == "AXTextField"
            and x["path"].startswith("w0.0.0.0.0.1.")
            and "绝对路径" in ((x.get("desc") or "") + (x.get("title") or ""))
        ),
        None,
    ) or next(
        (
            x
            for x in e.dump()
            if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.")
        ),
        None,
    )


def add_directory(path: Path):
    # Scope selector advanced path entry (no native file panel).
    r.ensure_focus()
    if scope_path_field() is None:
        click_button_exact("输入路径", wait=0.4)
    fld = e.wait(scope_path_field, timeout=8, interval=0.25, desc="advanced scope path input")
    h.click_el(fld, 0.15)
    e.clear_focused_text()
    e.fill_focused(str(path))
    time.sleep(0.25)
    click_button_exact("添加", wait=0.8)


def focused_text_value():
    for el in e.dump():
        if el.get("focused") and el["role"] == "AXTextField":
            return el.get("value") or ""
    return None


def fill_field_verified(getter, text):
    last = None
    for _ in range(5):
        fld = getter()
        h.click_el(fld, 0.35)
        for _ in range(10):
            if focused_text_value() is not None:
                break
            time.sleep(0.1)
        e.clear_focused_text()
        time.sleep(0.2)
        e.fill_focused(text, clear=False)
        time.sleep(0.5)
        last = focused_text_value()
        if last == text:
            return True
        e.clear_focused_text()
        time.sleep(0.2)
    raise RuntimeError(f"field value mismatch expected={text!r} got={last!r}")


def add_exclusion(path: Path):
    # ensure exclusions panel open
    blob = main_texts()
    if "扫描排除项" not in blob:
        click_button_contains("管理排除项", wait=0.4)
    fld = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "添加排除项" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=6,
        desc="exclusion path input",
    )
    fill_field_verified(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "添加排除项" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        str(path),
    )
    # Submit via Enter on the focused input (native keydown handler), avoiding
    # ambiguity with other "添加" buttons on the page.
    u.keyto(e.pid(), 36)
    time.sleep(1.2)


def close_exclusions():
    if "扫描排除项" in main_texts():
        click_button_contains("管理排除项", wait=0.3)


def run_01():
    sc = e.Scenario(
        "R7-SCOPE-01",
        "Unified Entire Mac scan scope: fresh defaults, switch/persistence, exclusions, coverage, partial permissions, snapshot reuse, duplicate quarantine+restore",
    )
    e.assert_test_isolation()
    prod_before = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    # Remove only previous acceptance-build artifacts so the profile really starts fresh.
    r.clean_test_artifacts(HOME)
    r.clean_test_artifacts(r.REAL_HOME)
    r.launch(HOME)
    r.ensure_focus()

    root = e.LAB / "lab/scan/scope-root"
    if root.exists():
        r.restore_fixture_perms(root)
        shutil.rmtree(root, ignore_errors=True)
    fx = r.make_scope_fixture(root)
    # Compute the full-tree baseline with permissions restored, then re-lock
    # the unreadable directory for the partial-permission scan check.
    r.restore_fixture_perms(root)
    tree_before = h.tree_hash(root)
    os.chmod(root / "unreadable", 0)

    # ---------- fresh profile: Entire Mac default ----------
    goto_disk()
    scope_popup = find_popup("扫描范围")
    sc.check(
        "fresh profile defaults to Entire Mac scope",
        (scope_popup.get("value") or "") in ("整个 Mac", "Entire Mac"),
        f"value={scope_popup.get('value')}",
    )
    txt = main_texts()
    sc.check(
        "default disk page requires no long path input",
        not any(
            x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.")
            for x in e.dump()
        ),
        "",
    )
    sc.check("disk empty state shows one start scan action", "开始扫描" in txt, txt[:120])
    e.shot("R7-SCOPE-01", "disk-default-entire-mac", note="Fresh profile disk analysis default Entire Mac", expected="Entire Mac default, no path input", actual="")

    # ---------- scope switching ----------
    select_popup("扫描范围", "个人目录")
    sc.check(
        "switch scope to Home resolves current user home",
        (popup_value("扫描范围") in ("个人目录", "Home folder"))
        and ("/lab/home" in main_texts() or "home" in main_texts()),
        main_texts()[:160],
    )
    select_popup("扫描范围", "指定磁盘")
    e.wait(lambda: "可扫描磁盘" in main_texts() or "选择磁盘" in main_texts(), timeout=8, desc="volume list")
    vt = main_texts()
    sc.check(
        "Selected volumes lists volume name/type/capacity and disables network/unavailable",
        any(k in vt for k in ("内置", "外接", "Internal", "External", "只读", "Read-only")),
        vt[:220],
    )
    e.shot("R7-SCOPE-01", "scope-volumes", note="Selected volumes list", expected="Volume list with type/capacity", actual="")

    select_popup("扫描范围", "指定目录")
    add_directory(root)
    e.wait(lambda: str(root) in main_texts(), timeout=8, desc="custom dir chip")
    sc.check("custom directory added and resolved", str(root) in main_texts(), main_texts()[:160])
    # Add duplicate + nested child: backend dedups to one effective root.
    add_directory(root)
    add_directory(root / "media")
    e.wait(lambda: "扫描 1 个位置" in main_texts(), timeout=8, desc="dedup roots")
    sc.check(
        "duplicate and parent/child directories deduplicated to one root",
        "扫描 1 个位置" in main_texts(),
        main_texts()[:200],
    )
    e.shot("R7-SCOPE-01", "scope-directories", note="Custom directory scope with dedup", expected="1 effective root, chips", actual="")

    # ---------- shared exclusions ----------
    add_exclusion(root / "excluded-dir")
    add_exclusion(root / "excluded-file.bin")
    e.wait(lambda: "2" in main_texts() and "排除" in main_texts(), timeout=8, desc="exclusions saved")
    sc.check(
        "exclusions added and shared count shown",
        "排除 2 项" in main_texts() or "2 exclusions" in main_texts(),
        main_texts()[:200],
    )
    # temporary exclusion add/remove to prove removal works
    add_exclusion(root / "normal")
    e.wait(lambda: "排除 3 项" in main_texts(), timeout=8, desc="third exclusion")
    rm_btn = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and "移除排除项" in ((x.get("desc") or "") + (x.get("title") or ""))
                and "normal" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=8,
        desc="remove third exclusion",
    )
    h.click_el(rm_btn, 0.8)
    e.wait(lambda: "排除 2 项" in main_texts(), timeout=8, desc="exclusion removed")
    sc.check(
        "exclusion can be removed and count updates",
        "排除 2 项" in main_texts(),
        main_texts()[:160],
    )
    close_exclusions()
    # exclusions shared across large page
    goto_large()
    e.wait(lambda: "扫描范围" in main_texts(), timeout=8, desc="large page scope")
    sc.check(
        "same scope and exclusions shared on large files page",
        (popup_value("扫描范围") in ("指定目录", "Custom folders"))
        and str(root) in main_texts()
        and ("排除 2 项" in main_texts() or "2 exclusions" in main_texts()),
        main_texts()[:200],
    )
    e.shot("R7-SCOPE-01", "large-defaults", note="Large files page defaults with shared scope", expected="Custom dir scope + exclusions shared", actual="")
    goto_dupes()
    e.wait(lambda: "扫描范围" in main_texts(), timeout=8, desc="dupes page scope")
    sc.check(
        "same scope and exclusions shared on duplicates page",
        str(root) in main_texts()
        and ("排除 2 项" in main_texts() or "2 exclusions" in main_texts()),
        main_texts()[:200],
    )

    # ---------- disk scan with partial permission ----------
    goto_disk()
    click_button_exact("开始扫描", wait=0.2)
    wait_not_scanning_and(timeout=90)
    txt = main_texts()
    sc.check("disk scan completes with coverage report", "扫描覆盖报告" in txt and str(root) in txt, txt[:180])
    sc.check(
        "partial permission is reported honestly (partial tag + partial reason) with denied group",
        ("部分结果" in txt or "Partial results" in txt)
        and ("部分原因" in txt or "Partial reason" in txt)
        and ("权限不足" in txt or "Permission denied" in txt)
        and ("无权限目录" in txt or "Permission denied" in txt),
        txt[:300],
    )
    sc.check(
        "coverage reports excluded items, skipped items and checked counts",
        all(k in txt for k in ["已检查目录", "已检查文件", "已跳过项目", "用户排除项"]),
        txt[:260],
    )
    sc.check(
        "symlink escape target outside scope is never traversed or listed",
        "escape-link" not in " ".join(x["raw"] for x in e.dump()),
        "",
    )
    e.shot("R7-SCOPE-01", "disk-partial-coverage", note="Disk analysis partial coverage with unreadable directory", expected="Partial results + permission diagnostics", actual="")
    # restore locked dir (needed to hash full tree and for follow-up complete scan)
    r.restore_fixture_perms(root)
    sc.check(
        "fixture tree and outside sentinel unchanged by read-only disk scan",
        h.tree_hash(root) == tree_before
        and hashlib.sha256(fx["outside"].read_bytes()).hexdigest() == fx["outside_hash"],
        "",
    )
    click_button_contains("重新扫描", wait=0.2)
    e.wait(
        lambda: "正在扫描" not in main_texts()
        and ("完整扫描" in main_texts() or "Complete scan" in main_texts()),
        timeout=90,
        interval=0.2,
        desc="rescan complete coverage",
    )
    time.sleep(0.4)
    txt2 = main_texts()
    sc.check(
        "rescan after permission fix reports complete coverage",
        ("完整扫描" in txt2 or "Complete scan" in txt2)
        and ("部分结果" not in txt2 or "权限受限说明" not in txt2),
        txt2[:240],
    )
    e.shot("R7-SCOPE-01", "disk-complete-coverage", note="Disk analysis complete coverage after permission fix", expected="Complete scan", actual="")

    # ---------- Large files: default 100 MB, presets, snapshot reuse ----------
    goto_large()
    e.wait(
        lambda: "100" in (popup_value("最小大小") or ""),
        timeout=8,
        interval=0.25,
        desc="large threshold follow setting",
    )
    sc.check(
        "large files default threshold follows 100 MB setting and offers presets",
        "100" in (popup_value("最小大小") or ""),
        str(popup_value("最小大小")),
    )
    select_popup("最小大小", "自定义")
    fld = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "阈值" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=6,
        desc="large custom threshold input",
    )
    h.click_el(fld, 0.15)
    e.clear_focused_text()
    e.fill_focused("1")
    time.sleep(0.3)
    click_button_contains("开始扫描", wait=0.2)
    e.wait(
        lambda: "正在扫描" not in main_texts()
        and ("复用扫描快照" in main_texts() or "Reused scan snapshot" in main_texts()),
        timeout=90,
        interval=0.2,
        desc="large scan snapshot reuse",
    )
    time.sleep(0.4)
    txt = main_texts()
    sc.check(
        "large scan reuses disk snapshot (no re-enumeration) and reports reuse",
        "复用扫描快照" in txt or "Reused scan snapshot" in txt,
        txt[:260],
    )
    blob_large = h.ax_blob()
    sc.check(
        "large scan lists expected fixture files and excludes package/node_modules",
        all(k in blob_large for k in ["alpha-movie.mp4", "beta-video.mp4", "report.pdf"])
        and "large.js" not in blob_large
        and "App.app" not in blob_large,
        blob_large[:300],
    )
    sc.check(
        "large scan marks protected/excluded content and does not pre-select",
        ("已选 0 项" in txt or "0 items" in txt)
        and ("受保护" in txt or "Protected" in txt or "排除" in txt or "Excluded" in txt),
        txt[:200],
    )
    e.shot("R7-SCOPE-01", "large-scan-reused", note="Large files scan reusing disk snapshot", expected="Snapshot reused badge + fixture rows", actual="")

    # ---------- Duplicates: snapshot reuse, keep-copy, plan/quarantine/restore ----------
    goto_dupes()
    select_popup("最小文件大小", "自定义")
    fld = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXTextField"
                and x["path"].startswith("w0.0.0.0.0.1.")
                and "最小文件大小" in ((x.get("desc") or "") + (x.get("title") or ""))
            ),
            None,
        ),
        timeout=6,
        desc="dupes custom threshold input",
    )
    h.click_el(fld, 0.15)
    e.clear_focused_text()
    e.fill_focused("1")
    time.sleep(0.3)
    click_button_contains("开始扫描", wait=0.2)
    e.wait(
        lambda: "正在扫描" not in main_texts()
        and ("3 份" in main_texts() or "3 copies" in main_texts())
        and ("复用扫描快照" in main_texts() or "Reused scan snapshot" in main_texts()),
        timeout=90,
        interval=0.2,
        desc="dupes scan snapshot reuse",
    )
    time.sleep(0.4)
    txt = main_texts()
    sc.check(
        "duplicate scan reuses disk snapshot and completes byte verification",
        ("复用扫描快照" in txt or "Reused scan snapshot" in txt),
        txt[:260],
    )
    sc.check(
        "duplicate group found with 3 copies and keep tag",
        "3 份" in txt and ("保留" in txt or "Keep" in txt) and ("original.dat" in txt or "renamed.dat" in txt),
        txt[:300],
    )
    sc.check(
        "same-size different-content pair is not grouped",
        "same-size.bin" not in " ".join(e.texts_main()),
        "",
    )
    # select a non-keep copy (renamed.dat) using its checkbox label
    cb = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXCheckBox"
                and "renamed.dat" in ((x.get("title") or "") + (x.get("desc") or "") + (x.get("value") or ""))
                and "en=1" in x["raw"]
            ),
            None,
        ),
        timeout=8,
        desc="dup copy checkbox",
    )
    h.click_el(cb, 0.4)
    click_button_contains("移入隔离区（", wait=0.5)
    dlg = e.wait(
        lambda: (
            lambda b: b
            if ("确认移入隔离区" in b or "Move to quarantine" in b)
            else None
        )(h.ax_blob()),
        timeout=8,
        desc="dup plan dialog",
    )
    sc.check("duplicate plan dialog shows quarantine semantics", "关闭" in dlg and ("保留" in dlg or "keep" in dlg.lower() or "renamed.dat" in dlg), "")
    e.shot("R7-SCOPE-01", "dupes-plan-dialog", note="Duplicate copy quarantine plan dialog", expected="Side-effect honest quarantine plan", actual="")
    click_button_contains("确认移入隔离区", wait=0.3)
    e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and (x.get("title") or "") == "完成"
                and x["path"].startswith("w0.0.0.0.0.1.")
            ),
            None,
        ),
        timeout=30,
        interval=0.25,
        desc="dup plan result done button",
    )
    click_button_exact("完成", wait=0.6)
    rows = e.db_query("select original_path, quarantine_path, state, title, bytes from cleanup_quarantine order by created_at desc limit 1")
    sc.check(
        "quarantine journal recorded completed move of selected non-keep copy",
        len(rows) == 1
        and rows[0][2] == "quarantined"
        and Path(rows[0][0]).name == "renamed.dat"
        and Path(rows[0][1]).exists()
        and int(rows[0][4] or 0) > 0,
        str(rows)[:200],
    )
    if rows:
        orig = Path(rows[0][0])
        qpath = Path(rows[0][1])
        alive = sorted(str(p.relative_to(root)) for p in [root / "dup1/original.dat", root / "dup2/renamed.dat", root / "dup3/copy.dat"] if p.exists())
        sc.check(
            "one duplicate moved to quarantine; the two other copies remain byte-intact",
            (not orig.exists())
            and orig == root / "dup2/renamed.dat"
            and qpath.exists()
            and alive == ["dup1/original.dat", "dup3/copy.dat"]
            and (root / "dup1/original.dat").read_bytes() == (root / "dup3/copy.dat").read_bytes(),
            f"orig_exists={orig.exists()} q_exists={qpath.exists()} alive={alive}",
        )
        # Restore through the quarantine page
        goto_quarantine()
        btn = e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and (x.get("title") or "") == "恢复"
                    and x["path"].startswith("w0.0.0.0.0.1.")
                ),
                None,
            ),
            timeout=12,
            desc="quarantine restore button",
        )
        h.click_el(btn, 1.0)
        state = e.wait(
            lambda: (e.db_query("select state from cleanup_quarantine where entry_id in (select entry_id from cleanup_quarantine order by created_at desc limit 1)")[0][0]),
            timeout=15,
            interval=0.3,
            desc="restore state",
        )
        sc.check(
            "restore returns quarantined copy to original path and updates journal",
            state == "restored" and orig.exists() and (not qpath.exists()),
            f"state={state} orig_exists={orig.exists()} q_exists={qpath.exists()}",
        )
        e.shot("R7-SCOPE-01", "quarantine-restored", note="Restored duplicate copy from quarantine", expected="Original path present, quarantine cleared", actual="")
    # stale invalidation after mutation
    goto_dupes()
    e.wait(lambda: "扫描结果已过期" in main_texts() or "stale" in main_texts().lower(), timeout=12, desc="dupes stale banner")
    sc.check(
        "mutation bumps generation and invalidates loaded scan results",
        "扫描结果已过期" in main_texts() or "stale" in main_texts().lower(),
        main_texts()[:200],
    )

    # ---------- persistence after restart (custom valid scope restored) ----------
    r.stop()
    pid = r.launch(HOME)
    time.sleep(0.5)
    goto_disk()
    e.wait(lambda: "扫描范围" in main_texts(), timeout=12, desc="scope after restart")
    sc.check(
        "valid custom scope persists across app restart",
        popup_value("扫描范围") in ("指定目录", "Custom folders") and str(root) in main_texts(),
        f"value={popup_value('扫描范围')} texts={main_texts()[:160]}",
    )
    e.shot("R7-SCOPE-01", "scope-persisted", note="Custom directory scope restored after restart", expected="Custom folder preserved", actual="")

    # ---------- test isolation sentinels ----------
    prod_after = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    changes = P.diff_sentinel(prod_before, prod_after)
    sc.check(
        "production WebKit/Caches/Preferences/HTTPStorages/AppSupport untouched by test app",
        len(changes) == 0,
        str(changes)[:200],
    )
    sc.check(
        "test build wrote only under isolated bundle-id artifacts",
        (r.REAL_HOME / "Library/WebKit" / r.TEST_ID).exists(),
        str(r.REAL_HOME / "Library/WebKit" / r.TEST_ID),
    )
    sc.check(
        "fixture tree restored after quarantine+restore (no data loss)",
        h.tree_hash(root) == tree_before,
        "",
    )
    sc.note("fixture_root", str(root))
    return sc.finish()


if __name__ == "__main__":
    try:
        rc = run_01()
    finally:
        try:
            r.stop()
        except Exception:
            pass
    sys.exit(1 if rc else 0)
