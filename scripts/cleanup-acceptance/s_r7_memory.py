#!/usr/bin/env python3
"""R7 memory acceptance: apps page RSS root-cause regression (main process +
newly spawned WebKit helpers), page switches/refreshes, resource release."""
import json
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r7lib as r  # noqa: E402
import r7prod as P  # noqa: E402
import s_r3 as h  # noqa: E402

HOME = e.LAB / "lab/home"
SAMPLES = []


def all_procs():
    out = subprocess.run(["ps", "-axo", "pid=,rss=,comm="], capture_output=True, text=True).stdout
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) < 3:
            continue
        try:
            rows.append((int(parts[0]), int(parts[1]) / 1024.0, parts[2]))
        except ValueError:
            continue
    return rows


def webkit_pids():
    return {
        p
        for p, _, cmd in all_procs()
        if "com.apple.WebKit." in cmd and "xpc/Contents/MacOS/" in cmd
    }


def sample_loop(pid, extra_webkit, stop_flag, interval=0.1):
    while not stop_flag.is_set():
        try:
            procs = all_procs()
            main = 0.0
            wk = 0.0
            for p, rss, cmd in procs:
                if p == pid:
                    main = rss
                elif p in extra_webkit:
                    wk += rss
            SAMPLES.append(
                {
                    "t": round(time.time() - T0, 3),
                    "main_mb": round(main, 1),
                    "webkit_mb": round(wk, 1),
                }
            )
        except Exception:  # noqa: BLE001
            pass
        time.sleep(interval)


def main_texts():
    return " ".join(e.texts_main())


def wait_apps_rows(timeout=120):
    e.wait(
        lambda: any(
            x["role"] == "AXButton"
            and x["path"].startswith("w0.0.0.0.0.1.")
            and " · /" in (x.get("title") or "")
            for x in e.dump()
        ),
        timeout=timeout,
        interval=0.25,
        desc="apps rows loaded",
    )


def goto_apps():
    e.nav_cleanup()
    time.sleep(0.4)
    e.press_nav("应用")
    e.press_nav("软件卸载")
    time.sleep(0.3)


def refresh_apps_wait(timeout=120):
    btn = h.wait_button("刷新应用列表", timeout=10)
    h.click_el(btn, 0.05)
    time.sleep(0.15)
    e.wait(
        lambda: any(
            x["role"] == "AXButton"
            and "刷新应用列表" in (x.get("title") or "")
            and "en=1" in x["raw"]
            for x in e.dump()
        ),
        timeout=timeout,
        interval=0.1,
        desc="apps refresh idle",
    )


def run_01():
    mode = os.environ.get("R7_MODE", "debug")
    sc = e.Scenario(
        f"R7-MEM-01-{mode.upper()}",
        f"Application management memory remediation ({mode}): cold start, apps discovery/icons, detail/page switches, refreshes, release",
    )
    e.assert_test_isolation()
    prod_before = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    # Deterministic clean isolated app state before memory sampling.
    r.stop()
    r.clean_test_artifacts(HOME)
    r.clean_test_artifacts(r.REAL_HOME)
    base_wk = webkit_pids()
    t0 = time.time()
    pid = r.launch(HOME, wait_ready=False)
    r.wait_app_ready(pid, 35)
    cold_ms = (time.time() - t0) * 1000.0
    new_wk = webkit_pids() - base_wk
    global T0, SAMPLES
    T0 = time.time()
    SAMPLES = []
    stop_flag = threading.Event()
    th = threading.Thread(target=sample_loop, args=(pid, new_wk, stop_flag, 0.1), daemon=True)
    th.start()
    r.ensure_focus()

    def phase(name):
        sc.note(
            f"phase_{name}",
            {
                "t": round(time.time() - T0, 3),
                "main_mb": next((s["main_mb"] for s in reversed(SAMPLES)), 0),
                "webkit_mb": next((s["webkit_mb"] for s in reversed(SAMPLES)), 0),
            },
        )

    # warm page state
    e.nav_cleanup()
    time.sleep(0.5)
    phase("cleanup_home")
    idle_sample = next((s["main_mb"] for s in reversed(SAMPLES) if s["main_mb"] > 0), 0)
    # Navigate to Applications without the harness's fixed post-nav sleep so
    # the measured discovery window starts at the actual page click.
    e.nav_cleanup()
    time.sleep(0.2)
    e.press_nav("应用")
    time.sleep(0.1)
    t1 = time.time()
    e.press_nav("软件卸载", wait_after=0.05)
    wait_apps_rows(120)
    apps_initial_ms = (time.time() - t1) * 1000.0
    phase("apps_loaded")
    # Wait for icon IPC burst to settle.
    time.sleep(2.5)
    phase("apps_icons_settled")
    rows = [
        x
        for x in e.dump()
        if x["role"] == "AXButton"
        and x["path"].startswith("w0.0.0.0.0.1.")
        and " · /" in (x.get("title") or "")
    ]
    sc.check("apps list loaded with real applications", len(rows) >= 10, f"rows={len(rows)} apps_ms={apps_initial_ms:.0f}")
    e.shot(
        f"R7-MEM-01-{mode.upper()}",
        "apps-loaded",
        note="Apps page after memory remediation",
        expected="Real app list with icons, bounded RSS",
        actual="",
    )

    # open app detail and close repeatedly (icon cache reuse)
    opened = 0
    closed = 0
    for i in range(5):
        cur = [
            x
            for x in e.dump()
            if x["role"] == "AXButton"
            and x["path"].startswith("w0.0.0.0.0.1.")
            and " · /" in (x.get("title") or "")
        ]
        if not cur:
            break
        h.click_el(cur[i % len(cur)], 0.3)
        e.wait(
            lambda: "卸载模式" in main_texts() or "Uninstall mode" in main_texts(),
            timeout=8,
            interval=0.2,
            desc="app detail opened",
        )
        opened += 1
        close = e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and (x.get("title") or "") in ("关闭", "Close")
                    and x["path"].startswith("w0.0.0.0.0.1.")
                ),
                None,
            ),
            timeout=5,
            interval=0.2,
            desc="app detail close",
        )
        h.click_el(close, 0.2)
        e.wait(
            lambda: "卸载模式" not in main_texts() and "Uninstall mode" not in main_texts(),
            timeout=5,
            interval=0.2,
            desc="app detail closed",
        )
        closed += 1
        time.sleep(0.2)
    phase("detail_repeated")
    sc.check(
        "repeated app detail open/close stays responsive",
        opened == 5 and closed == 5 and ("软件卸载" in main_texts() or "Applications" in main_texts()),
        f"opened={opened} closed={closed}",
    )

    # refresh apps 3 times (cache hit expected to be much faster than cold)
    refresh_ms = []
    refresh_rows = []
    for _ in range(3):
        rt = time.time()
        refresh_apps_wait(120)
        refresh_ms.append((time.time() - rt) * 1000.0)
        refresh_rows.append(len([x for x in e.dump() if x["role"] == "AXButton" and x["path"].startswith("w0.0.0.0.0.1.") and " · /" in (x.get("title") or "")]))
    phase("refresh_3x")
    sc.check(
        "manual refresh completes 3 times with real app rows each time and bounded latency",
        len(refresh_ms) == 3
        and all(0 < m <= 5000 for m in refresh_ms)
        and all(n >= 10 for n in refresh_rows),
        f"median={sorted(refresh_ms)[1]:.0f}ms samples={[round(x) for x in refresh_ms]} rows={refresh_rows}",
    )

    # 10 page round-trips (apps <-> disk) with loaded state
    for i in range(5):
        e.nav_cleanup()
        time.sleep(0.25)
        e.press_nav("磁盘与文件")
        e.press_nav("磁盘分析")
        time.sleep(0.4)
        goto_apps()
        time.sleep(0.3)
    wait_apps_rows(60)
    phase("switch_10x")
    final_rows = [
        x
        for x in e.dump()
        if x["role"] == "AXButton"
        and x["path"].startswith("w0.0.0.0.0.1.")
        and " · /" in (x.get("title") or "")
    ]
    sc.check(
        "10 page switches keep apps page usable with real rows",
        ("软件卸载" in main_texts() or "Applications" in main_texts())
        and len(final_rows) >= 10,
        f"rows={len(final_rows)}",
    )
    e.shot(
        f"R7-MEM-01-{mode.upper()}",
        "apps-after-switches",
        note="Apps page after 10 page switches",
        expected="Stable UI and bounded memory",
        actual="",
    )

    stop_flag.set()
    th.join(timeout=1)
    main_peaks = [s["main_mb"] for s in SAMPLES if s["main_mb"] > 0]
    wk_peaks = [s["webkit_mb"] for s in SAMPLES]
    main_end = main_peaks[-1] if main_peaks else 0.0
    peak_main = max(main_peaks + [0.0])
    peak_wk = max(wk_peaks + [0.0])
    # steady state: median of last 20% samples
    tail = main_peaks[max(0, int(len(main_peaks) * 0.8)) :]
    steady_main = sorted(tail)[len(tail) // 2] if tail else main_end

    sc.check("cold start reaches ready window within 5000ms", 0 < cold_ms <= 5000, f"{cold_ms:.0f} ms")
    sc.check(
        "apps page main-process peak RSS <= 800 MiB (13GB anomaly eliminated)",
        peak_main <= 800,
        f"peak={peak_main:.1f} MiB",
    )
    sc.check(
        "apps page main-process steady RSS <= 400 MiB",
        steady_main <= 400 and main_end <= 400,
        f"steady={steady_main:.1f} MiB end={main_end:.1f} MiB",
    )
    sc.check(
        "attributable new WebKit helpers bounded (<= 600 MiB sum)",
        peak_wk <= 600,
        f"webkit_new_peak={peak_wk:.1f} MiB pids={sorted(new_wk)[:6]}",
    )
    # growth across last half vs earlier
    mid_idx = len(main_peaks) // 2
    mid_rss = sorted(main_peaks[:mid_idx])[mid_idx // 2] if mid_idx else 0
    sc.check(
        "no sustained memory growth across switches/refreshes (<= 60 MiB)",
        (main_end - mid_rss) <= 60,
        f"mid={mid_rss:.1f} end={main_end:.1f} delta={main_end-mid_rss:.1f}",
    )
    sc.check(
        "idle main-process RSS (cleanup home) <= 200 MiB",
        idle_sample > 0 and idle_sample <= 200,
        f"idle={idle_sample:.1f} MiB",
    )
    sc.check(
        "normal application base discovery <= 5000ms",
        apps_initial_ms <= 5000,
        f"app_initial={apps_initial_ms:.0f}ms",
    )
    sc.check(
        "cached app refresh median <= 1000ms",
        sorted(refresh_ms)[len(refresh_ms) // 2] <= 1000,
        f"refresh={[round(x) for x in refresh_ms]}",
    )
    sc.note(
        "memory_summary",
        {
            "cold_ms": round(cold_ms, 1),
            "idle_main_mb": round(idle_sample, 1),
            "apps_initial_ms": round(apps_initial_ms, 1),
            "refresh_ms": [round(x, 1) for x in refresh_ms],
            "main_peak_mb": round(peak_main, 1),
            "main_steady_mb": round(steady_main, 1),
            "main_end_mb": round(main_end, 1),
            "webkit_new_peak_mb": round(peak_wk, 1),
            "main_plus_webkit_peak_mb": round(peak_main + peak_wk, 1),
            "samples": len(SAMPLES),
            "new_webkit_pids": sorted(new_wk),
        },
    )
    sc.note("samples", SAMPLES[:: max(1, len(SAMPLES) // 40)])

    # exit & resource release
    r.stop()
    time.sleep(1.5)
    still = [p for p in all_procs() if p[0] == pid]
    remain_wk = webkit_pids() & new_wk
    sc.check("app process exits cleanly", len(still) == 0, f"pid={pid}")
    sc.check("newly spawned WebKit helpers exit after app termination", len(remain_wk) == 0, f"remaining={sorted(remain_wk)[:6]}")

    prod_after = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    changes = P.diff_sentinel(prod_before, prod_after)
    sc.check("production app Storage/WebKit unchanged during memory acceptance", len(changes) == 0, str(changes)[:200])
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
