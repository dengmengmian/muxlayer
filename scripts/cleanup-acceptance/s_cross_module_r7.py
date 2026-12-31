#!/usr/bin/env python3
"""R7 closure — cross-module regression smoke: app startup, all sidebar
modules, network center, global settings/theme/locale, Cleanup IPC, shared DB
integrity, background process hygiene, window management and clean exit."""
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402
import r7lib as r  # noqa: E402
import r7prod as P  # noqa: E402
import s_ui as UI  # noqa: E402

HOME = e.LAB / "lab/home"
MODULES = {
    "zh": {
        "线路": "线路",
        "供应商": "供应商",
        "请求": "请求",
        "会话": "会话",
        "Agent 互调": "Agent 互调",
        "扩展": "扩展",
        "网络": "网络",
        "客户端": "客户端",
        "设置": "设置",
        "清理中心": "清理中心",
    },
    "en": {
        "routes": "Model paths",
        "providers": "Providers",
        "requests": "Request logs",
        "sessions": "Sessions",
        "agent": "Agent calls",
        "extensions": "Extensions",
        "network": "Network",
        "clients": "Clients",
        "settings": "Settings",
        "cleanup": "Cleanup Center",
    },
}


def sidebar_click(title):
    el = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXLink"
                and (x.get("title") or "") == title
                and x["path"].startswith("w0.0.0.0.0.0.")
            ),
            None,
        )
        or next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXLink" and (x.get("title") or "") == title
            ),
            None,
        ),
        timeout=12,
        interval=0.2,
        desc=f"sidebar {title}",
    )
    h.click_el(el, 0.8)
    time.sleep(0.3)
    return el


def main_text():
    return " ".join(e.texts_main())


def page_body(txt):
    out = txt
    for lang in MODULES.values():
        for v in lang.values():
            out = out.replace(v, " ")
    return " ".join(out.split())


def db_quick_check():
    con = __import__("sqlite3").connect(
        f"file:{e.db_path()}?mode=ro", uri=True, timeout=5
    )
    try:
        return con.execute("PRAGMA quick_check").fetchall(), con.execute(
            "select count(*) from sqlite_master where type='table'"
        ).fetchone()[0]
    finally:
        con.close()


def stray_privileged_children(pid):
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,command="], capture_output=True, text=True).stdout
    bad = []
    for line in out.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3 and int(parts[1]) == pid:
            cmd = parts[2]
            if any(k in cmd for k in ("sfltool", "sudo ", "osascript")):
                bad.append(cmd[:160])
    sfl = [
        l
        for l in out.splitlines()
        if re.search(r"(^|/)sfltool(\s|$)", l.lower()) and "s_cross_module" not in l
    ]
    return bad, sfl


def run_01():
    mode = os.environ.get("R7_MODE", "debug")
    sc = e.Scenario(f"R7-CROSSMOD-{mode.upper()}", "Cross-module regression smoke: sidebar modules, network center, settings/theme/locale, Cleanup IPC, DB integrity, process hygiene, window management, clean exit")
    e.assert_test_isolation()
    prod_before = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    r.stop()
    r.clean_test_artifacts(HOME)
    r.clean_test_artifacts(r.REAL_HOME)
    t0 = time.time()
    pid = r.launch(HOME)
    ready_ms = (time.time() - t0) * 1000.0
    r.ensure_focus()
    try:
        sc.check("M1: app cold start reaches usable window within 15s", pid > 0 and 0 < ready_ms <= 15000, f"ready_ms={ready_ms:.0f}")
        visited = []
        bodies = []
        errors = []
        for label in [MODULES["zh"][k] for k in ("线路", "供应商", "请求", "会话", "Agent 互调", "扩展", "网络", "客户端", "设置")]:
            sidebar_click(label)
            txt = main_text()
            body = page_body(txt)
            visited.append((label, len(body)))
            bodies.append(body)
            if len(body) < 20 or any(k in txt for k in ("加载失败", "出错了", "Application error", "Uncaught")):
                errors.append((label, txt[:120]))
        sc.check(
            "M2: all non-Cleanup sidebar modules render distinct non-empty page content without error banners",
            len(visited) == 9 and len(set(bodies)) == 9 and all(n >= 20 for _, n in visited) and not errors,
            f"visited={visited} distinct={len(set(bodies))} errors={errors[:2]}",
        )
        # Network center explicit content smoke
        sidebar_click(MODULES["zh"]["网络"])
        net_txt = main_text()
        sc.check(
            "M3: Network center page renders module tabs and settings content after navigation",
            ("网络设置" in net_txt and "概览" in net_txt and len(page_body(net_txt)) >= 20)
            and not any(k in net_txt for k in ("Application error", "Uncaught")),
            net_txt[:160],
        )
        # Global settings: theme/locale change applies app-wide and Cleanup follows
        UI.set_theme_lang("en", "dark")
        time.sleep(0.6)
        sidebar_click(MODULES["en"]["cleanup"])
        e.wait(lambda: "Cleanup" in " ".join(e.texts_main()), timeout=15, interval=0.3, desc="cleanup English")
        cleanup_en = main_text()
        sc.check("M4: global settings theme/locale switch applies to Cleanup Center (English)", "Cleanup overview" in cleanup_en or "Cleanup Overview" in cleanup_en, " | ".join(e.texts_main()[:12])[:160])
        sidebar_click(MODULES["en"]["network"])
        net_en = main_text()
        sc.check(
            "M5: network center remains usable in English after global locale/theme switch",
            "Network settings" in net_en and "Overview" in net_en and len(page_body(net_en)) >= 20 and not any(k in net_en for k in ("Application error", "Uncaught")),
            net_en[:140],
        )
        # Cleanup IPC health (overview + disk scope selector) and DB integrity
        sidebar_click(MODULES["en"]["cleanup"])
        e.wait(lambda: "Overview" in " ".join(e.texts_main()) or "Cleanup overview" in " ".join(e.texts_main()), timeout=15, interval=0.3, desc="cleanup overview")
        e.press_nav("Disk & files")
        e.press_nav("Disk analysis")
        time.sleep(0.6)
        disk_txt = main_text()
        sc.check("M6: Cleanup Tauri IPC healthy (overview and Disk analysis scope UI load)", "Scan scope" in disk_txt and ("Start scan" in disk_txt or "Start Scan" in disk_txt or "Scan" in disk_txt), disk_txt[:180])
        qc, ntables = db_quick_check()
        sc.check("M7: shared SQLite database passes quick_check with expected tables", qc and qc[0][0] == "ok" and ntables >= 20, f"quick_check={qc} tables={ntables}")
        # Window management
        UI.resize(1024, 700)
        wr_small = UI.win_rect()
        UI.resize(1280, 800)
        wr_back = UI.win_rect()
        sc.check("M8: window resize down/up keeps app usable", abs(wr_small[2] - 1024) <= 60 and abs(wr_back[2] - 1280) <= 60, f"{wr_small} -> {wr_back}")
        # Background/privileged process hygiene
        bad, sfl = stray_privileged_children(pid)
        sc.check("M9: no privileged/stray child processes (sfltool/sudo/osascript) after navigation", not bad and not sfl, f"bad={bad[:2]} sfl={sfl[:2]}")
        # Responsiveness + restore default theme/locale
        UI.set_theme_lang("zh", "light")
        sidebar_click(MODULES["zh"]["清理中心"])
        e.wait(lambda: "清理概览" in " ".join(e.texts_main()), timeout=15, interval=0.3, desc="cleanup zh overview")
        sc.check("M10: app responsive and locale restore works after cross-module navigation", "清理概览" in main_text(), main_text()[:140])
        sc.note("cross_module", {"ready_ms": round(ready_ms, 1), "visited": visited, "nets": [len(net_txt), len(net_en)]})
    finally:
        try:
            r.stop()
        except Exception:  # noqa: BLE001
            pass
    time.sleep(0.8)
    alive = subprocess.run(["ps", "-p", str(pid)], capture_output=True).returncode == 0
    sc.check("M11: app exits cleanly after cross-module smoke", not alive, f"alive={alive}")
    prod_after = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    sc.check("M12: production app data untouched during cross-module smoke", not P.diff_sentinel(prod_before, prod_after), str(P.diff_sentinel(prod_before, prod_after)[:3]))
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
