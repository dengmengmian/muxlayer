#!/usr/bin/env python3
"""Environment A — real macOS HOME read-only acceptance with the isolated
compile-time test app data dir id (R7 unified ScanScope UI)."""
import re
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import s_r3 as h  # noqa: E402
import s_r4 as R4  # noqa: E402
import r7lib as r  # noqa: E402
import r7scope as q  # noqa: E402

REAL_HOME = r.REAL_HOME
REAL_DATA = r.app_data_dir(REAL_HOME)
PROD_DATA = REAL_HOME / "Library/Application Support/com.mengmian.agentgate"


def real_db_path():
    return REAL_DATA / "agentgate.db"


def real_db_query(sql, args=()):
    con = sqlite3.connect(f"file:{real_db_path()}?mode=ro", uri=True, timeout=5)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


def sfltool_running():
    out = subprocess.run(["ps", "-axo", "command"], capture_output=True, text=True).stdout
    return [l for l in out.splitlines() if re.search(r"(^|/)sfltool(\s|$)", l.lower()) and "s_real_readonly" not in l]


def run_01():
    sc = e.Scenario("REAL-01", "Environment A: real macOS HOME read-only scans (apps, smart, disk, large, dupes, startup) with isolated app data")
    sc.check("acceptance build uses isolated test data dir id (never production)", e.DATA_DIR_ID != "com.mengmian.agentgate" and "cleanup-r7-acceptance" in e.DATA_DIR_ID and REAL_DATA.resolve() != PROD_DATA.resolve(), str(REAL_DATA))
    prod_paths = r.prod_paths(REAL_HOME) + [
        REAL_HOME / "Library/LaunchAgents",
        REAL_HOME / "Library/LaunchDaemons",
    ]
    prod_before = r.tree_sentinel(prod_paths)
    r.clean_test_artifacts(REAL_HOME)
    existed_before = REAL_DATA.exists()
    pid = r.launch(home=REAL_HOME)
    ready = pid > 0
    sc.check("isolated real-HOME app launches with unique data dir id", ready and not existed_before and REAL_DATA.exists(), f"ready={ready} data_dir={REAL_DATA.exists()} existed_before={existed_before}")
    post_launch = r.tree_sentinel(prod_paths)
    changes = r.diff_sentinel(prod_before, post_launch)
    sc.check("production app data/webkit/caches sentinel unchanged after launch", not changes, str(changes[:3]))
    e.nav_cleanup(); time.sleep(0.8)
    # Overview
    j = " ".join(e.texts_main())
    sc.check("real overview loads volume stats and pending state", "清理概览" in j and ("可用" in j or "APFS" in j or "GB" in j), " | ".join(e.texts_main()[:25])[:200])
    e.shot("REAL-01", "overview", note="Real user environment overview read-only (isolated app data dir)", expected="Real volume stats", actual="")
    # Apps discovery (read-only)
    e.press_nav("应用"); e.press_nav("软件卸载")
    e.wait(
        lambda: any(
            x["role"] == "AXButton"
            and x["path"].startswith("w0.0.0.0.0.1.")
            and " · /" in (x.get("title") or "")
            for x in e.dump()
        ),
        timeout=120,
        interval=0.5,
        desc="real apps list loaded",
    )
    app_buttons = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and " · /" in (x.get("title") or "")]
    sc.check("real applications discovered read-only with metadata", len(app_buttons) > 50, f"rows={len(app_buttons)}")
    sc.check("self app protected and official uninstaller apps flagged where applicable", any("当前应用" in t for t in app_buttons) and any("需官方卸载" in t for t in app_buttons), "")
    e.shot("REAL-01", "apps", note="Real installed applications discovery (read-only; isolated DB)", expected="Real apps list with protection tags", actual=f"rows={len(app_buttons)}")
    # Smart scan (read-only, no plan creation)
    e.press_nav("清理"); e.press_nav("智能清理"); time.sleep(0.8)
    sb = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])), None), timeout=12, desc="smart scan button")
    h.click_el(sb, 0.3)
    e.wait(lambda: "推荐清理" in " ".join(e.texts_main()) or "未发现可清理的智能清理项" in " ".join(e.texts_main()), timeout=240, interval=0.4, desc="real smart scan complete")
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and "正在分析" not in " ".join(e.texts_main()), timeout=240, interval=0.4, desc="real smart scan idle")
    sm = e.texts_main()
    jsm = " ".join(sm)
    selected = R4.smart_selected_count()
    if "未发现可清理的智能清理项" in jsm:
        smart_ok = selected in (None, 0)
    else:
        smart_ok = "推荐清理" in jsm and selected is not None and selected >= 0
    sc.check("real smart scan completes without modifying anything", smart_ok, f"selected={selected} texts={(' | '.join(sm[:18]))[:220]}")
    rec_i = next((i for i, v in enumerate(sm) if "推荐清理" in v), -1)
    manual_i = next((i for i, v in enumerate(sm) if "可手动确认" in v and i > rec_i), len(sm))
    rec_txt = " ".join(sm[rec_i:manual_i]) if rec_i >= 0 else ""
    sc.check(
        "real smart scan default recommendation excludes installers/documents",
        rec_i >= 0 and not any(k in rec_txt.lower() for k in [".dmg", ".pkg", ".mpkg", ".iso", "downloads", "documents"]),
        f"selected={selected} rec={rec_txt[:160]}",
    )
    real_history_count = real_db_query("select count(*) from cleanup_history")[0][0]
    sc.check("read-only smart scan records zero cleanup history entries", real_history_count == 0, f"history={real_history_count}")
    e.shot("REAL-01", "smart-scan", note="Real HOME smart scan (read-only, no cleanup performed)", expected="Read-only scan results", actual=f"selected={selected}")
    # Disk analysis bounded real directory
    q.set_scope_directories([e.ROOT / "src"], kind="disk")
    h.click_el(q.scan_button("disk"), 0.1)
    time.sleep(0.25)
    q.wait_disk_done(timeout=180)
    dblob = h.ax_blob()
    real_dir = str(e.ROOT / "src")
    sc.check("real disk analysis scans bounded real directory read-only", real_dir in dblob and "扫描完成" in dblob and "分配大小" in dblob, " | ".join(e.texts_main()[10:30])[:220])
    sc.check("real disk analysis exposes no deletion actions", "删除" not in " ".join(e.texts_main()) and h.wait_button("刷新当前目录", exact=True, timeout=5) is not None, "")
    e.shot("REAL-01", "disk-analysis", note="Real repository src directory disk analysis (read-only)", expected="Completed read-only scan", actual="")
    # Large files bounded real directory
    rdir = REAL_HOME / "Downloads"
    q.set_scope_directories([rdir], kind="large")
    q.set_large_threshold(10)
    h.click_el(q.scan_button("large"), 0.3)
    e.wait(lambda: "正在扫描" in " ".join(e.texts_main()) or "发现大文件" in " ".join(e.texts_main()) or "没有发现符合条件" in " ".join(e.texts_main()), timeout=10, interval=0.1, desc="real large scan started")
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and ("发现大文件" in " ".join(e.texts_main()) or "没有发现符合条件" in " ".join(e.texts_main())), timeout=180, interval=0.3, desc="real large scan complete")
    ltxt = " ".join(e.texts_main())
    sc.check("real large-file scan on ~/Downloads completes read-only with honest empty/nonempty state", ("发现大文件" in ltxt or "没有发现符合条件" in ltxt) and "已选 0 项" in ltxt, " | ".join(e.texts_main()[14:28])[:220])
    sc.check("real large-file scan default selects nothing", "已选 0 项 · 0 B" in ltxt, "")
    e.shot("REAL-01", "large-files", note="Real ~/Downloads large-file scan (threshold 10MB, read-only, nothing selected)", expected="Read-only result, zero selected", actual="")
    # Duplicates bounded real directory (read-only)
    q.set_scope_directories([e.ROOT / "docs"], kind="dupes")
    q.set_dupes_min_mb(0)
    h.click_el(q.scan_button("dupes"), 0.3)
    e.wait(lambda: any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在抽样", "重复组"]), timeout=10, interval=0.1, desc="real dupes scan started")
    e.wait(lambda: "重复组" in " ".join(e.texts_main()) and not any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在抽样"]), timeout=240, interval=0.4, desc="real dupes scan complete")
    dtxt = " ".join(e.texts_main())
    sc.check("real duplicate scan on repo docs completes read-only", "重复组" in dtxt and "硬链接组" in dtxt, " | ".join(e.texts_main()[12:30])[:220])
    sc.check("real duplicate scan default selects nothing", "0 组 · 0 份" in dtxt, "")
    e.shot("REAL-01", "duplicates", note="Real repository docs duplicate scan (read-only, nothing selected)", expected="Read-only duplicate groups", actual="")
    # Startup read-only real
    e.press_nav("应用"); e.press_nav("启动项")
    e.wait(lambda: "发现项" in " ".join(e.texts_main()) and "正在" not in " ".join(e.texts_main()), timeout=120, interval=0.4, desc="real startup scan")
    stxt = " ".join(e.texts_main())
    sc.check("real startup scan read-only with login-item guidance", "本页只读" in stxt and "系统登录项由 macOS 管理" in stxt and "发现项" in stxt, "")
    sc.check("real startup scan spawns no sfltool process", len(sfltool_running()) == 0, str(sfltool_running()[:2]))
    e.shot("REAL-01", "startup", note="Real startup items read-only diagnostics", expected="Read-only startup list, guidance only", actual="")
    # Verify nothing destructive happened / DB history empty / quarantine empty
    hist = real_db_query("select count(*) from cleanup_history")[0][0]
    qcount = real_db_query("select count(*) from cleanup_quarantine")[0][0]
    sc.check("real environment: zero cleanup history and zero quarantine entries", hist == 0 and qcount == 0, f"history={hist} quarantine={qcount}")
    post = r.tree_sentinel(prod_paths)
    changes_all = r.diff_sentinel(prod_before, post)
    sc.check("production app data, webkit storage, caches and preferences unchanged during read-only acceptance", not changes_all, str(changes_all[:3]))
    sc.check("isolated real-HOME quarantine directory remains empty", not (REAL_DATA / "cleanup/quarantine").exists() or not any((REAL_DATA / "cleanup/quarantine").rglob("*")), "")
    # Quit isolated app and clean our isolated test-id app data dir.
    r.stop()
    r.clean_test_artifacts(REAL_HOME)
    sc.check("isolated real-HOME app data dir removed after acceptance", not REAL_DATA.exists(), str(REAL_DATA))
    sc.note("real_apps", len(app_buttons))
    sc.note("smart_selected", selected)
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
