#!/usr/bin/env python3
"""R2.3 Desktop scenario E2E-18: real development directory read-only analysis
(no cleanup, no toolchain/config changes, root removed cleanly)."""
import hashlib
import os
import signal
import sqlite3
import sys
import time
from pathlib import Path

R23 = Path(os.environ.get("R23_LAB", "/private/tmp/muxlayer-cleanup-center-r2-3-r7")).resolve()
os.environ["R7_LAB"] = str(R23)
os.environ["R3_LAB"] = str(R23)
sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import r7lib as r  # noqa: E402

REAL_HOME = r.REAL_HOME
REAL_DATA = r.app_data_dir(REAL_HOME)
PROD_DATA = REAL_HOME / "Library/Application Support/com.mengmian.agentgate"
PREFIX = "w0.0.0.0.0.1."
# The user's real development root is derived from this repository's location,
# never hardcoded or committed into evidence.
DEV_ROOT = e.ROOT.parent


def real_db_query(sql, args=()):
    db = REAL_DATA / "agentgate.db"
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=5)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


def dev_roots():
    rows = real_db_query("select value from cleanup_settings where key='dev_roots'")
    if not rows:
        return []
    import json
    try:
        return json.loads(rows[0][0])
    except Exception:  # noqa: BLE001
        return []


def sha256_file(p):
    hh = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            hh.update(chunk)
    return hh.hexdigest()


def dir_top_sentinel(root: Path):
    out = []
    for p in sorted(root.iterdir()):
        try:
            st = p.lstat()
        except OSError:
            continue
        out.append((p.name, "l" if p.is_symlink() else ("d" if p.is_dir() else "f"), st.st_size, st.st_mtime_ns))
    return out


def toolchain_sentinel():
    rp = REAL_HOME / ".rustup"
    items = []
    for rel in ["settings.toml"]:
        p = rp / rel
        if p.exists():
            items.append((rel, sha256_file(p)))
    tdir = rp / "toolchains"
    if tdir.is_dir():
        for t in sorted(tdir.iterdir()):
            rc = t / "bin/rustc"
            items.append((t.name, sha256_file(rc) if rc.exists() else None))
    return items


def goto_dev():
    e.nav_cleanup()
    time.sleep(0.4)
    e.press_nav("清理")
    time.sleep(0.2)
    e.press_nav("开发清理")
    e.wait(lambda: "开发清理" in " ".join(e.texts_main()), timeout=15, interval=0.25, desc="dev page")


def manual_input():
    return next(
        (
            x
            for x in e.dump()
            if x["role"] == "AXTextField"
            and x["path"].startswith(PREFIX)
            and "输入路径" in ((x.get("desc") or "") + (x.get("title") or ""))
        ),
        None,
    )


def add_root_manual(path: Path):
    r.ensure_focus()
    if str(path) in dev_roots():
        return
    for _attempt in range(3):
        if not manual_input():
            btn = e.wait(
                lambda: next(
                    (
                        x
                        for x in e.dump()
                        if x["role"] == "AXButton"
                        and x["path"].startswith(PREFIX)
                        and (x.get("title") or "") == "手动输入路径"
                        and x.get("enabled", True)
                    ),
                    None,
                ),
                timeout=10,
                desc="manual path button",
            )
            h.click_el(btn, 0.5)
        fld = e.wait(manual_input, timeout=8, interval=0.2, desc="manual path input")
        typed = False
        for _t in range(4):
            h.click_el(fld, 0.2)
            time.sleep(0.15)
            e.clear_focused_text()
            e.fill_focused(str(path), clear=False)
            time.sleep(0.35)
            vals = [
                (x.get("value") or "")
                for x in e.dump()
                if x["role"] == "AXTextField" and "输入路径" in ((x.get("title") or "") + (x.get("desc") or ""))
            ]
            if any(str(path) == v for v in vals):
                typed = True
                break
        if not typed:
            continue
        add_btn = e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton" and (x.get("title") or "") == "添加" and x.get("enabled", True)
                ),
                None,
            ),
            timeout=8,
            interval=0.2,
            desc="manual add button",
        )
        h.click_el(add_btn, 0.6)
        deadline = time.time() + 8
        while time.time() < deadline:
            if str(path) in dev_roots():
                break
            time.sleep(0.3)
        if str(path) in dev_roots():
            break
    if str(path) not in dev_roots():
        raise RuntimeError("dev root not saved")


def remove_root_ui(path: Path):
    btn = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXButton"
                and x["path"].startswith(PREFIX)
                and (x.get("title") or "") == f"移除开发目录 {path}"
                and x.get("enabled", True)
            ),
            None,
        ),
        timeout=12,
        interval=0.25,
        desc="remove dev root",
    )
    h.click_el(btn, 0.6)
    e.wait(lambda: str(path) not in dev_roots(), timeout=15, interval=0.3, desc="dev root removed")


def run_01():
    sc = e.Scenario("R23-REAL", "R2.3 E2E-18: real development directory read-only analysis")
    sc.check("acceptance build uses isolated test data dir id (never production)", e.DATA_DIR_ID != "com.mengmian.agentgate" and "cleanup-r7-acceptance" in e.DATA_DIR_ID and REAL_DATA.resolve() != PROD_DATA.resolve(), str(REAL_DATA))
    prod_before = r.tree_sentinel(r.prod_paths(REAL_HOME))
    dev_before = dir_top_sentinel(DEV_ROOT)
    sentinel_files = [
        e.ROOT / "Cargo.toml",
        e.ROOT / "src-tauri/Cargo.toml",
        e.ROOT / "package.json",
    ]
    sentinel_hashes = {str(p): sha256_file(p) for p in sentinel_files if p.exists()}
    tool_before = toolchain_sentinel()
    r.clean_test_artifacts(REAL_HOME)
    existed_before = REAL_DATA.exists()
    r.launch(home=REAL_HOME)
    try:
        sc.check("isolated real-HOME acceptance app launches", not existed_before and REAL_DATA.exists(), f"existed_before={existed_before}")
        goto_dev()
        t0 = time.time()
        add_root_manual(DEV_ROOT)
        # Observe scanning state / streaming feedback while the real tree is walked.
        streaming_seen = False
        samples = []
        deadline = time.time() + 420
        while time.time() < deadline:
            txt = " ".join(e.texts_main())
            if any(k in txt for k in ["正在扫描", "正在发现项目", "扫描中", "正在统计"]):
                streaming_seen = True
                if len(samples) < 3:
                    samples.append(txt[:160])
                time.sleep(0.8)
                continue
            if "发现的项目" in txt:
                break
            time.sleep(0.4)
        scan_s = time.time() - t0
        final_txt = " ".join(e.texts_main())
        snap_rows = real_db_query("select snapshot_json from cleanup_scan_snapshots order by saved_at desc limit 1")
        import json
        snap = json.loads(snap_rows[0][0]) if snap_rows else {}
        projects = snap.get("projects", [])
        assets = snap.get("assets", [])
        cleanable = sum(int(p.get("cleanableBytes", 0) or 0) for p in projects)
        errors = snap.get("errors") or {}
        sc.check(
            "E2E-18: real dev scan completes read-only with streaming/scanning feedback observed",
            "发现的项目" in final_txt and len(projects) >= 300 and scan_s > 0.5 and streaming_seen,
            f"projects={len(projects)} assets={len(assets)} scan={scan_s:.1f}s streaming_seen={streaming_seen}",
        )
        sc.check(
            "E2E-18: real projects and cleanable candidates discovered with honest metadata/error reporting",
            len(projects) >= 300
            and len(assets) >= 1
            and cleanable > 0
            and all(isinstance(errors.get(k), int) and errors.get(k) >= 0 for k in ("permissionDenied", "metadataFailed", "notFound", "other"))
            and errors.get("metadataFailed", 0) < len(projects),
            f"projects={len(projects)} assets={len(assets)} cleanable={cleanable} errors={ {k: errors.get(k) for k in ('permissionDenied','metadataFailed','notFound','other')} }",
        )
        # Ensure read-only: nothing selected, no cleanup history, no quarantine entries.
        txt = " ".join(e.texts_main())
        hist = real_db_query("select count(*) from cleanup_history")[0][0]
        qcount = real_db_query("select count(*) from cleanup_quarantine")[0][0]
        sc.check("E2E-18: no cleanup was executed during real dev analysis (history/quarantine empty)", hist == 0 and qcount == 0, f"history={hist} quarantine={qcount}")
        plan_btn = next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith(PREFIX) and "生成清理计划" in (x.get("title") or "")), None)
        sc.check(
            "E2E-18: real dev analysis default selects nothing (plan action disabled)",
            plan_btn is not None and plan_btn.get("enabled", True) is False,
            f"plan_button={plan_btn.get('enabled') if plan_btn else 'missing'}",
        )
        sc.note("real_dev", {"projects": len(projects), "assets": len(assets), "cleanable_bytes": cleanable, "scan_s": round(scan_s, 1), "streaming_seen": streaming_seen, "errors": {k: errors.get(k) for k in ("permissionDenied", "metadataFailed", "notFound", "other")}})
        # Remove config root; real directory must remain untouched.
        remove_root_ui(DEV_ROOT)
        sc.check("E2E-18: real dev root removed from config after read-only analysis", str(DEV_ROOT) not in dev_roots(), str(dev_roots()))
        dev_after = dir_top_sentinel(DEV_ROOT)
        sc.check("E2E-18: real development directory listing/metadata unchanged after analysis", dev_after == dev_before, f"entries={len(dev_before)}->{len(dev_after)}")
        sc.check("E2E-18: representative real repository files byte-identical after analysis", all(sha256_file(Path(p)) == hv for p, hv in sentinel_hashes.items()), f"files={len(sentinel_hashes)}")
        sc.check("E2E-18: real toolchain/settings unchanged after analysis", toolchain_sentinel() == tool_before, f"items={len(tool_before)}")
        post = r.tree_sentinel(r.prod_paths(REAL_HOME))
        sc.check("E2E-18: production app data/webkit/caches unchanged during real dev read-only analysis", not r.diff_sentinel(prod_before, post), str(r.diff_sentinel(prod_before, post)[:3]))
    finally:
        try:
            r.stop()
        except Exception:  # noqa: BLE001
            pass
    r.clean_test_artifacts(REAL_HOME)
    sc.check("E2E-18: isolated real-HOME acceptance data removed after scenario", not REAL_DATA.exists(), str(REAL_DATA))
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
