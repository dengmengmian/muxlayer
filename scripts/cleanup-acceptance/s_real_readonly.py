#!/usr/bin/env python3
"""Environment A — real macOS HOME read-only acceptance with isolated compile-time app data dir id."""
import hashlib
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

REAL_HOME = Path("/Users/mengmian")
REAL_DATA = REAL_HOME / "Library/Application Support/com.mengmian.agentgate.cleanup-r3-final"
PROD_DATA = REAL_HOME / "Library/Application Support/com.mengmian.agentgate"


def sha_or_stat(p):
    p = Path(p)
    try:
        st = p.stat()
        if p.is_file():
            return {"size": st.st_size, "mtime": st.st_mtime, "sha": hashlib.sha256(p.read_bytes()).hexdigest()[:16]}
        return {"mtime": st.st_mtime, "dir": True}
    except FileNotFoundError:
        return None


def snapshot_sentinels():
    sent = {}
    la = REAL_HOME / "Library/LaunchAgents"
    if la.is_dir():
        sent["launch_agents"] = {p.name: sha_or_stat(p) for p in sorted(la.glob("*.plist"))}
    sent["prod_db_stat"] = sha_or_stat(PROD_DATA / "agentgate.db")
    sent["prod_db_wal_stat"] = sha_or_stat(PROD_DATA / "agentgate.db-wal")
    sent["prod_data_dir_mtime"] = sha_or_stat(PROD_DATA)
    return sent


def relaunch_real():
    try:
        os.kill(e.current_pid(), signal.SIGTERM)
        time.sleep(1.2)
    except Exception:  # noqa: BLE001
        pass
    env = dict(os.environ)
    env["HOME"] = str(REAL_HOME)
    env["TMPDIR"] = "/tmp"
    logf = open(e.EVID / "real-readonly-app.log", "w")
    proc = subprocess.Popen([str(e.BIN)], env=env, stdout=logf, stderr=subprocess.STDOUT, cwd=str(e.ROOT), start_new_session=True)
    e.PID_FILE.write_text(str(proc.pid))
    return proc.pid


def wait_ready(timeout=40):
    import r3ui_lib as u
    end = time.time() + timeout
    while time.time() < end:
        try:
            els = u.parse_dump(e.pid(), 8, timeout=15)
            if any((x.get("title") or "") in ("清理中心", "Cleanup Center") and x["role"] == "AXLink" for x in els):
                return True
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.4)
    return False


def real_db_path():
    return REAL_DATA / "agentgate.db"


def real_db_query(sql, args=()):
    import sqlite3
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
    pre = snapshot_sentinels()
    existed_before = REAL_DATA.exists()
    pid = relaunch_real()
    ready = wait_ready()
    sc.check("isolated real-HOME app launches with unique data dir id", ready and not existed_before and REAL_DATA.exists(), f"ready={ready} data_dir={REAL_DATA.exists()} existed_before={existed_before}")
    post_sentinels = snapshot_sentinels()
    sc.check(
        "production app data directory untouched (prod db/wal/dir stats unchanged)",
        pre["prod_db_stat"] == post_sentinels["prod_db_stat"]
        and pre["prod_db_wal_stat"] == post_sentinels["prod_db_wal_stat"]
        and pre["prod_data_dir_mtime"] == post_sentinels["prod_data_dir_mtime"]
        and REAL_DATA.resolve() != PROD_DATA.resolve(),
        f"real_data={REAL_DATA} prod_data={PROD_DATA}",
    )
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
    rtxt = " ".join(e.texts_main())
    app_buttons = [x.get("title", "") for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and " · /" in (x.get("title") or "")]
    sc.check("real applications discovered read-only with metadata", len(app_buttons) > 50, f"rows={len(app_buttons)}")
    sc.check("self app protected and official uninstaller apps flagged where applicable", any("当前应用" in t for t in app_buttons) and any("需官方卸载" in t for t in app_buttons), "")
    e.shot("REAL-01", "apps", note="Real installed applications discovery (read-only; isolated DB)", expected="Real apps list with protection tags", actual=f"rows={len(app_buttons)}")
    # Smart scan (read-only, no plan creation)
    e.press_nav("清理"); e.press_nav("智能清理"); time.sleep(0.8)
    sb = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])), None), timeout=12, desc="smart scan button")
    h.click_el(sb, 0.3)
    e.wait(lambda: "推荐清理" in " ".join(e.texts_main()) or "未发现可清理的智能清理项" in " ".join(e.texts_main()), timeout=240, interval=0.4, desc="real smart scan complete")
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=240, interval=0.4, desc="real smart scan idle")
    sm = e.texts_main()
    def_n = next((int(re.search(r"(\d+) 项默认勾选", v).group(1)) for v in sm if re.search(r"(\d+) 项默认勾选", v)), 0)
    sc.check("real smart scan completes without modifying anything", "推荐清理" in " ".join(sm) and def_n >= 0, f"default_count={def_n} texts={(' | '.join(sm[:18]))[:220]}")
    # Derive the default-recommendation section from the actual UI text and
    # verify it does not contain installer/document types; this is a real
    # read-only observation, not a trust statement.
    rec_i = next((i for i, v in enumerate(sm) if "推荐清理" in v), -1)
    manual_i = next((i for i, v in enumerate(sm) if "可手动确认" in v and i > rec_i), len(sm))
    rec_txt = " ".join(sm[rec_i:manual_i]) if rec_i >= 0 else ""
    sc.check(
        "real smart scan default recommendation excludes installers/documents",
        rec_i >= 0 and not any(k in rec_txt.lower() for k in [".dmg", ".pkg", ".mpkg", ".iso", "downloads", "documents"]),
        f"default_count={def_n} rec={rec_txt[:160]}",
    )
    real_history_count = real_db_query("select count(*) from cleanup_history")[0][0]
    sc.check("read-only smart scan records zero cleanup history entries", real_history_count == 0, f"history={real_history_count}")
    e.shot("REAL-01", "smart-scan", note="Real HOME smart scan (read-only, no cleanup performed)", expected="Read-only scan results", actual=f"default={def_n}")
    h.close_dialog_done() if e.find_text("完成", role="AXButton") else None
    # Disk analysis bounded real directory
    e.press_nav("磁盘与文件"); e.press_nav("磁盘分析"); time.sleep(0.8)
    fld = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.")), None), timeout=12, desc="disk path input")
    h.click_el(fld, 0.2)
    real_dir = str(e.ROOT / "src")
    e.fill_focused(real_dir)
    time.sleep(0.3)
    h.click_el(h.wait_button("扫描此路径", exact=True), 0.1)
    time.sleep(0.25)
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and "扫描完成" in " ".join(e.texts_main()), timeout=120, interval=0.3, desc="real disk scan complete")
    dblob = h.ax_blob()
    sc.check("real disk analysis scans bounded real directory read-only", real_dir in dblob and "扫描完成" in dblob and "分配大小" in dblob, " | ".join(e.texts_main()[10:30])[:220])
    sc.check("real disk analysis exposes no deletion actions", "删除" not in " ".join(e.texts_main()) and h.wait_button("刷新当前目录", exact=True, timeout=5) is not None, "")
    e.shot("REAL-01", "disk-analysis", note="Real repository src directory disk analysis (read-only)", expected="Completed read-only scan", actual="")
    # Large files bounded real directory
    e.press_nav("大文件"); time.sleep(0.8)
    lf = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.") and "输入要扫描的目录路径" in ((x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or "") + x["raw"])), None), timeout=12, desc="large path input")
    rdir = str(REAL_HOME / "Downloads")
    h.click_el(lf, 0.2)
    e.fill_focused(rdir)
    time.sleep(0.3)
    h.click_el(h.wait_button("添加路径", exact=True), 0.5)
    th = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and "自定义阈值" in ((x.get("desc") or "") + (x.get("title") or "") + x["raw"])), None), timeout=10, desc="threshold input")
    h.click_el(th, 0.2)
    e.fill_focused("10")
    time.sleep(0.4)
    btns = [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])]
    h.click_el(btns[0], 0.3)
    e.wait(lambda: "正在扫描" in " ".join(e.texts_main()) or "发现大文件" in " ".join(e.texts_main()), timeout=10, interval=0.1, desc="real large scan started")
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()) and ("发现大文件" in " ".join(e.texts_main()) or "没有发现符合条件" in " ".join(e.texts_main())), timeout=120, interval=0.3, desc="real large scan complete")
    ltxt = " ".join(e.texts_main())
    sc.check("real large-file scan on ~/Downloads completes read-only with honest empty/nonempty state", ("发现大文件" in ltxt or "没有发现符合条件" in ltxt) and "已选 0 项" in ltxt, " | ".join(e.texts_main()[14:28])[:220])
    sc.check("real large-file scan default selects nothing", "已选 0 项 · 0 B" in ltxt, "")
    e.shot("REAL-01", "large-files", note="Real ~/Downloads large-file scan (threshold 10MB, read-only, nothing selected)", expected="Read-only result, zero selected", actual="")
    # Duplicates bounded real directory (read-only)
    e.press_nav("重复文件"); time.sleep(0.8)
    df = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and x["path"].startswith("w0.0.0.0.0.1.") and "输入" in ((x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or "") + x["raw"])), None), timeout=12, desc="dupes path input")
    h.click_el(df, 0.2)
    e.fill_focused(str(e.ROOT / "docs"))
    time.sleep(0.3)
    h.click_el(h.wait_button("添加路径", exact=True), 0.5)
    mf = e.wait(lambda: next((x for x in e.dump() if x["role"] == "AXTextField" and "最小文件大小" in ((x.get("desc") or "") + (x.get("title") or "") + x["raw"])), None), timeout=10, desc="dupes min size")
    h.click_el(mf, 0.2)
    e.fill_focused("0")
    time.sleep(0.4)
    btns = [x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and any(k in (x.get("title") or "") for k in ["开始扫描", "重新扫描"])]
    h.click_el(btns[0], 0.3)
    e.wait(lambda: any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在哈希", "正在比对", "重复组"]), timeout=10, interval=0.1, desc="real dupes scan started")
    e.wait(lambda: "重复组" in " ".join(e.texts_main()) and not any(k in " ".join(e.texts_main()) for k in ["正在枚举", "正在计算", "正在哈希", "正在比对"]), timeout=180, interval=0.4, desc="real dupes scan complete")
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
    post = snapshot_sentinels()
    sc.check("real LaunchAgents and production app data stat unchanged during read-only acceptance", pre["launch_agents"] == post.get("launch_agents") and pre["prod_db_stat"] == post.get("prod_db_stat") and pre["prod_db_wal_stat"] == post.get("prod_db_wal_stat"), f"pre_launch_agents={list((pre.get('launch_agents') or {}).keys())[:5]}")
    sc.check("isolated real-HOME quarantine directory remains empty", not (REAL_DATA / "cleanup/quarantine").exists() or not any((REAL_DATA / "cleanup/quarantine").rglob("*")), "")
    # Quit isolated app and clean our real-home isolated app data dir after recording evidence
    try:
        os.kill(e.pid(), signal.SIGTERM)
        time.sleep(1.2)
    except Exception:  # noqa: BLE001
        pass
    import shutil
    shutil.rmtree(REAL_DATA, ignore_errors=True)
    sc.check("isolated real-HOME app data dir removed after acceptance", not REAL_DATA.exists(), str(REAL_DATA))
    sc.note("real_apps", len(app_buttons))
    sc.note("smart_default", def_n)
    sc.note("sentinels", {"launch_agents": len((pre.get("launch_agents") or {})), "prod_db_before": pre["prod_db_stat"]})
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
