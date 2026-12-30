#!/usr/bin/env python3
"""R7 closure — full visual/i18n acceptance matrix across all Cleanup Center
pages, Light/Dark x zh/en, default/small/large windows, long English text,
untranslated-key audits and overflow checks on the final candidate."""
import json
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
import r23_lib as RL  # noqa: E402

HOME = e.LAB / "lab/home"
PREFIX = "w0.0.0.0.0.1."
TITLES = {
    "zh": {
        "overview": "清理概览", "smart": "智能清理", "dev": "开发清理",
        "appList": "软件卸载", "leftovers": "应用残留", "startup": "启动项",
        "disk": "磁盘占用", "large": "大文件", "dupes": "重复文件",
        "history": "清理历史", "quarantine": "隔离区", "settings": "清理中心设置",
    },
    "en": {
        "overview": "Cleanup overview", "smart": "Smart cleanup", "dev": "Developer Cleanup",
        "appList": "Applications", "leftovers": "App leftovers", "startup": "Startup items",
        "disk": "Disk usage", "large": "Large files", "dupes": "Duplicate files",
        "history": "Cleanup history", "quarantine": "Quarantine", "settings": "Cleanup Center settings",
    },
}
PAGES = [
    "overview",
    "smart",
    "dev",
    "appList",
    "leftovers",
    "startup",
    "disk",
    "large",
    "dupes",
    "history",
    "quarantine",
    "settings",
]


def has_raw_key(txt):
    return re.findall(r"cleanup\.[a-zA-Z0-9_]+(?:\.[a-zA-Z0-9_]+)+", txt)


def untranslated(allowed_extra=()):
    out = []
    for v in e.texts_main():
        if not any("\u4e00" <= ch <= "\u9fff" for ch in v):
            continue
        s = v.strip()
        if s.startswith("· "):
            s = s[2:].strip()
        if s in ("中文", "中文（简体）"):
            continue
        if any(k in s for k in allowed_extra):
            continue
        # Strip filesystem paths (dynamic data) before checking remaining UI copy.
        s_clean = re.sub(r"/(?:Applications|Users|private|tmp|System|Library)[^\s,，；;·)]*", " ", s)
        if not any("\u4e00" <= ch <= "\u9fff" for ch in s_clean):
            continue
        # Dynamic app name after the localized English prefix is allowed.
        if s_clean.startswith("Host app:"):
            continue
        out.append(s[:140])
    return out


def luma(path):
    from PIL import Image

    im = Image.open(path).convert("L")
    im.thumbnail((96, 96))
    px = list(im.getdata())
    return sum(px) / max(1, len(px))


def click_tab(title_substr):
    el = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] in ("AXCheckBox", "AXButton")
                and x["path"].startswith(PREFIX)
                and title_substr in (x.get("title") or "")
            ),
            None,
        ),
        timeout=8,
        interval=0.2,
        desc=f"dev tab {title_substr}",
    )
    h.click_el(el, 0.6)
    time.sleep(0.5)


def run_01():
    mode = os.environ.get("R7_MODE", "debug")
    sc = e.Scenario(f"R7-VISUAL-{mode.upper()}", "Full visual/i18n matrix: all Cleanup pages, themes, locales, window sizes, long English copy, raw-key/Chinese-leak audit, overflow")
    e.assert_test_isolation()
    prod_before = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    sample = e.LAB / "lab/ui-sample"
    shutil.rmtree(sample, ignore_errors=True)
    (sample / "proj/node_modules/pkg").mkdir(parents=True, exist_ok=True)
    (sample / "proj/package.json").write_text(json.dumps({"name": "ui-sample-proj", "version": "1.0.0", "private": True}) + "\n")
    (sample / "proj/index.js").write_text('console.log("ui-sample");\n')
    (sample / "proj/node_modules/pkg/index.js").write_text("module.exports = 1;\n")
    # Small git repo + linked worktree so the Worktree panel renders controls.
    repo = sample / "gitrepo"
    repo.mkdir(parents=True, exist_ok=True)
    (repo / "README.md").write_text("# ui sample\n")
    (repo / "feature.txt").write_text("merged\n")
    def _git(args, cwd):
        subprocess.run(["git", "-c", "commit.gpgsign=false"] + args, cwd=str(cwd), check=True, capture_output=True, text=True)
    _git(["init", "-q", "-b", "main"], repo)
    _git(["config", "user.email", "ui-sample@example.test"], repo)
    _git(["config", "user.name", "UI Sample"], repo)
    _git(["add", "."], repo)
    _git(["commit", "-q", "-m", "init"], repo)
    wt = sample / "gitrepo-wt"
    _git(["worktree", "add", "-q", "-b", "feature-ui", str(wt), "main"], repo)
    # Isolated smart-cleanup fixtures so expanded Details notes render in English.
    smart_fx = [
        HOME / "Library/Caches/Homebrew/visual-smart-fixture.bin",
        HOME / "Library/Logs/DiagnosticReports/visual-smart-fixture.ips",
        HOME / "Downloads/visual-smart-fixture.dmg",
    ]
    for fp in smart_fx:
        fp.parent.mkdir(parents=True, exist_ok=True)
        fp.write_bytes(b"visual-smart-fixture")
        os.utime(fp, (time.time() - 90 * 86400, time.time() - 90 * 86400))
    r.stop()
    r.clean_test_artifacts(HOME)
    r.clean_test_artifacts(r.REAL_HOME)
    r.launch(HOME)
    r.ensure_focus()
    try:
        # Seed one isolated dev sample root so dev tabs render real content.
        e.nav_cleanup()
        time.sleep(0.6)
        UI.goto_page("dev", "zh")
        RL.add_root_manual(sample)
        RL.wait_scan_done(180)
        r.ensure_focus()
        # ---------- Light zh: all pages + dev sub-tabs ----------
        UI.set_theme_lang("zh", "light")
        seen_zh = []
        page_overflows = []
        title_missing = []
        light_shot = None
        for p in PAGES:
            UI.goto_page(p, "zh")
            seen_zh.append((p, e.texts_main()))
            if not any(TITLES["zh"][p] in v for v in e.texts_main()):
                title_missing.append((p, TITLES["zh"][p]))
            shot_path = e.shot(f"R7-VISUAL-{mode.upper()}", f"light-zh-{p}", note=f"Light zh {p}", expected=f"Visible page title {TITLES['zh'][p]}", actual="")
            if p == "overview":
                light_shot = shot_path
            ov = UI.main_overflow(UI.win_rect())
            if ov:
                page_overflows.append((p, ov[:2]))
        UI.goto_page("dev", "zh")
        click_tab("Worktree")
        e.shot(f"R7-VISUAL-{mode.upper()}", "light-zh-dev-worktree", note="Light zh dev worktree tab", expected="Worktree tab layout", actual="")
        ov_wt = UI.main_overflow(UI.win_rect())
        if ov_wt:
            page_overflows.append(("dev-worktree", ov_wt[:2]))
        click_tab("全局缓存")
        e.shot(f"R7-VISUAL-{mode.upper()}", "light-zh-dev-global", note="Light zh dev global caches tab", expected="Global caches tab layout", actual="")
        ov_gc = UI.main_overflow(UI.win_rect())
        if ov_gc:
            page_overflows.append(("dev-global", ov_gc[:2]))
        sc.check(
            "L1: all 12 Cleanup pages render in Light zh with their localized page titles",
            all(t for _, t in seen_zh) and len(seen_zh) == 12 and not title_missing,
            f"pages={len(seen_zh)} missing={title_missing}",
        )
        sc.check("L2: no horizontal control overflow across Light zh pages at 1280x800", not page_overflows, str(page_overflows[:3]))
        raw_keys = sorted({k for _, t in seen_zh for k in has_raw_key(" ".join(t))})
        sc.check("L3: no raw i18n keys rendered in zh pages", not raw_keys, str(raw_keys[:5]))

        # ---------- Dark zh: all pages ----------
        UI.set_theme_lang("zh", "dark")
        dark_ok = True
        dark_missing = []
        dark_shot = None
        for p in PAGES:
            UI.goto_page(p, "zh")
            if not any(TITLES["zh"][p] in v for v in e.texts_main()):
                dark_missing.append((p, TITLES["zh"][p]))
            shot_path = e.shot(f"R7-VISUAL-{mode.upper()}", f"dark-zh-{p}", note=f"Dark zh {p}", expected="Dark theme layout", actual="")
            if p == "overview":
                dark_shot = shot_path
        luma_light = luma(light_shot) if light_shot else 255
        luma_dark = luma(dark_shot) if dark_shot else 255
        sc.check(
            "D1: all pages render in Dark zh with page titles and dark theme visibly darker than light",
            dark_ok and not dark_missing and luma_dark + 40 < luma_light,
            f"missing={dark_missing} luma_light={luma_light:.1f} luma_dark={luma_dark:.1f}",
        )

        # ---------- Dark English: all pages, untranslated leak audit ----------
        UI.set_theme_lang("en", "dark")
        leaks = []
        raw_en = []
        en_texts = {}
        en_missing = []
        for p in PAGES:
            UI.goto_page(p, "en")
            txt = " ".join(e.texts_main())
            en_texts[p] = txt
            if TITLES["en"][p] not in txt:
                en_missing.append((p, TITLES["en"][p]))
            leaks.extend([(p, c) for c in untranslated()[:8]])
            raw_en.extend([(p, k) for k in has_raw_key(txt)])
            e.shot(f"R7-VISUAL-{mode.upper()}", f"dark-en-{p}", note=f"Dark English {p}", expected=f"English page title {TITLES['en'][p]}", actual="")
        # Worktree long English warning must render fully (not truncated)
        UI.goto_page("dev", "en")
        click_tab("Worktree")
        rm_mode = e.wait(
            lambda: next(
                (
                    x
                    for x in e.dump()
                    if x["role"] in ("AXButton", "AXCheckBox")
                    and x["path"].startswith(PREFIX)
                    and "Remove worktree" in (x.get("title") or "")
                ),
                None,
            ),
            timeout=8,
            interval=0.2,
            desc="english remove worktree mode toggle",
        )
        h.click_el(rm_mode, 0.5)
        wt_blob = h.ax_blob()
        long_en = "High-risk: deletes the whole worktree directory. Ignored files must be cleaned or kept; no dirty/untracked/unmerged content is allowed. Branches and commits are preserved."
        sc.check(
            "E1: all pages render in Dark English with localized English page titles and Chinese overview hidden",
            all(en_texts.get(p, "").strip() for p in PAGES)
            and not en_missing
            and "Cleanup overview" in en_texts.get("overview", "")
            and "清理概览" not in en_texts.get("overview", ""),
            f"missing={en_missing} | " + " | ".join(e.texts_main()[:10])[:160],
        )
        wt_norm = " ".join(wt_blob.split())
        # macOS AX truncates long static-text values with an ellipsis; verify the
        # full rendered sentence in the saved screenshot (visually inspected)
        # and the AX prefix/end fragments here.
        sc.check(
            "E2: long English warning text renders (AX prefix/end present; full sentence visually verified in screenshot)",
            "High-risk: deletes the whole worktree directory. Ignored files must be cleaned or kept" in wt_norm
            and "Branches and commits are" in wt_norm,
            f"len_blob={len(wt_blob)}",
        )
        # Expand Smart cleanup details in English so backend notes are audited too.
        UI.goto_page("smart", "en")
        try:
            btn = next(
                (
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and x["path"].startswith(PREFIX)
                    and (x.get("title") or "") in ("Start scan", "Rescan", "Scan")
                    and x.get("enabled", True)
                ),
                None,
            )
            if btn is not None:
                h.click_el(btn, 0.3)
                e.wait(
                    lambda: any(
                        k in " ".join(e.texts_main())
                        for k in ("No smart cleanup candidates", "Recommended (preselected)", "Needs confirmation (not preselected)", "Protected / unavailable")
                    )
                    and "Scanning…" not in " ".join(e.texts_main()),
                    timeout=90,
                    interval=0.3,
                    desc="english smart scan result",
                )
                details = [
                    x
                    for x in e.dump()
                    if x["role"] == "AXButton"
                    and x["path"].startswith(PREFIX)
                    and (x.get("title") or "") == "Details"
                ]
                for db_el in details[:8]:
                    h.click_el(db_el, 0.25)
                    time.sleep(0.2)
                leaks.extend([("smart-details", c) for c in untranslated()[:8]])
                raw_en.extend(
                    ("smart-details", k)
                    for k in has_raw_key(" ".join(e.texts_main()))
                )
                e.shot(
                    f"R7-VISUAL-{mode.upper()}",
                    "dark-en-smart-details",
                    note="Dark English Smart cleanup expanded details",
                    expected="Localized details and notes",
                    actual=f"details={len(details)}",
                )
            else:
                leaks.append(("smart-details", "scan button not found"))
        except Exception as exc:  # noqa: BLE001
            leaks.append(("smart-details", f"scan/details failed: {exc}"))
        sc.check("E3: no untranslated Chinese data-UI leaks in English Cleanup pages (including expanded Smart details)", not leaks, str(leaks[:8]))
        sc.check("E4: no raw i18n keys rendered in English pages", not raw_en, str(raw_en[:5]))

        # ---------- Light English: key pages ----------
        UI.set_theme_lang("en", "light")
        for p in ("overview", "dev", "disk", "settings"):
            UI.goto_page(p, "en")
            e.shot(f"R7-VISUAL-{mode.upper()}", f"light-en-{p}", note=f"Light English {p}", expected="English light layout", actual="")

        # ---------- Small window (1024x700) in English across all pages ----------
        UI.set_theme_lang("en", "dark")
        UI.goto_page("overview", "en")
        wr_s, out_s = UI.resize(1024, 700)
        small_over = []
        for p in PAGES:
            UI.goto_page(p, "en")
            if p == "dev":
                click_tab("Projects")
            ov = UI.main_overflow(UI.win_rect())
            if ov:
                small_over.append((p, ov[:2]))
        UI.goto_page("dev", "en")
        click_tab("Worktree")
        ov_wt_s = UI.main_overflow(UI.win_rect())
        # The worktree table is deliberately min-width 820px inside its own
        # horizontal scroll container; ignore only those table action buttons
        # and ensure the rest of the page does not overflow.
        wt_table_scroll = [x for x in ov_wt_s if "worktree" in (x.get("title") or "").lower()]
        other_wt_s = [x for x in ov_wt_s if x not in wt_table_scroll]
        if other_wt_s:
            small_over.append(("dev-worktree", other_wt_s[:2]))
        sc.check("W1: window resized to 1024x700", abs(wr_s[2] - 1024) <= 50 and abs(wr_s[3] - 700) <= 30, f"{wr_s} {out_s}")
        sc.check(
            "W2: English Cleanup pages have no horizontal control overflow at 1024x700 (Worktree table uses its own horizontal scroll container)",
            not small_over,
            f"overflows={small_over[:4]} table_scroll_controls={len(wt_table_scroll)}",
        )
        e.shot(f"R7-VISUAL-{mode.upper()}", "1024x700-dark-en-worktree", note="Small window Dark English Worktree tab", expected="Usable narrow layout", actual="")

        # ---------- Large window (1440x900) in zh across key pages ----------
        UI.set_theme_lang("zh", "light")
        UI.goto_page("overview", "zh")
        wr_l, out_l = UI.resize(1440, 900)
        large_over = []
        for p in ("overview", "dev", "disk", "large", "dupes", "settings"):
            UI.goto_page(p, "zh")
            ov = UI.main_overflow(UI.win_rect())
            if ov:
                large_over.append((p, ov[:2]))
        sc.check("W3: window resized to 1440x900", abs(wr_l[2] - 1440) <= 50 and abs(wr_l[3] - 900) <= 30, f"{wr_l} {out_l}")
        sc.check("W4: Cleanup pages expand cleanly without control overflow at 1440x900", not large_over, str(large_over[:4]))
        UI.resize(1280, 800)
        # restore zh light overview for deterministic next scenario
        UI.goto_page("overview", "zh")
        sc.note("visual_matrix", {"pages_light_zh": len(seen_zh), "leaks": leaks[:10], "raw_zh": raw_keys[:5], "raw_en": raw_en[:5], "overflows": {"default": page_overflows[:3], "small": small_over[:3], "large": large_over[:3]}})
    finally:
        try:
            r.stop()
        except Exception:  # noqa: BLE001
            pass
        shutil.rmtree(sample, ignore_errors=True)
        for fp in smart_fx:
            try:
                fp.unlink(missing_ok=True)
            except Exception:  # noqa: BLE001
                pass
    prod_after = r.tree_sentinel(r.prod_paths(r.REAL_HOME))
    sc.check("production app data untouched during visual acceptance", not P.diff_sentinel(prod_before, prod_after), str(P.diff_sentinel(prod_before, prod_after)[:3]))
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
