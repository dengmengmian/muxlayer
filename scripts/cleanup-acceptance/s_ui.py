#!/usr/bin/env python3
"""Visual/UI acceptance: themes, locales, window sizes, overflow, keyboard dialog focus, English localization audit."""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402
import s_r3 as h  # noqa: E402

WINTOOL = Path(__file__).parent / "r3win"

NAV = {
    "zh": {
        "groups": {"clean": "清理", "apps": "应用", "disk": "磁盘与文件", "manage": "管理"},
        "tabs": {
            "overview": "概览", "smart": "智能清理", "dev": "开发清理",
            "appList": "软件卸载", "leftovers": "应用残留", "startup": "启动项",
            "disk": "磁盘分析", "large": "大文件", "dupes": "重复文件",
            "history": "历史", "quarantine": "隔离区", "settings": "设置",
        },
        "page_group": {
            "overview": "clean", "smart": "clean", "dev": "clean",
            "appList": "apps", "leftovers": "apps", "startup": "apps",
            "disk": "disk", "large": "disk", "dupes": "disk",
            "history": "manage", "quarantine": "manage", "settings": "manage",
        },
    },
    "en": {
        "groups": {"clean": "Cleanup", "apps": "Applications", "disk": "Disk & files", "manage": "Manage"},
        "tabs": {
            "overview": "Overview", "smart": "Smart cleanup", "dev": "Developer Cleanup",
            "appList": "Applications", "leftovers": "Leftovers", "startup": "Startup items",
            "disk": "Disk analysis", "large": "Large files", "dupes": "Duplicates",
            "history": "History", "quarantine": "Quarantine", "settings": "Settings",
        },
        "page_group": {
            "overview": "clean", "smart": "clean", "dev": "clean",
            "appList": "apps", "leftovers": "apps", "startup": "apps",
            "disk": "disk", "large": "disk", "dupes": "disk",
            "history": "manage", "quarantine": "manage", "settings": "manage",
        },
    },
}


def click_sidebar(title):
    els = e.dump()
    candidates = []
    for t in (title, "设置", "Settings"):
        if t not in candidates:
            candidates.append(t)
    el = None
    for t in candidates:
        el = next((x for x in els if x["role"] == "AXLink" and x["path"].startswith("w0.0.0.0.0.0.") and (x.get("title") or "") == t), None)
        if el is None:
            el = next((x for x in els if x["role"] == "AXLink" and (x.get("title") or "") == t), None)
        if el is not None:
            break
    if el is None:
        raise RuntimeError(f"sidebar link not found: {title}")
    h.click_el(el, 0.8)


def set_theme_lang(lang, theme):
    # Global Settings via sidebar (Chinese labels when zh, maybe translated when en?). Use checkbox labels in both languages.
    e.nav_cleanup()
    time.sleep(0.5)
    click_sidebar("设置" if lang == "zh" else "Settings")
    time.sleep(1.0)
    labels = {
        "light": ("浅色", "Light", "浅色", "Light"),
        "dark": ("深色", "Dark", "深色", "Dark"),
        "zh": ("中文", "中文", "中文", "中文"),
        "en": ("English", "English", "English", "English"),
    }
    for key, opts in [("theme", theme), ("lang", lang)]:
        if key == "theme":
            want = "浅色" if theme == "light" else "深色"
        else:
            want = "中文" if lang == "zh" else "English"
        els = e.dump()
        cb = next((x for x in els if x["role"] == "AXCheckBox" and (x.get("title") or "") in (want, "Light" if want == "浅色" else "Dark" if want == "深色" else want)), None)
        if cb is None:
            # fallback by exact text anywhere
            cb = next((x for x in els if x["role"] == "AXCheckBox" and want in ((x.get("title") or "") + (x.get("desc") or ""))), None)
        if cb is None:
            raise RuntimeError(f"theme/lang checkbox not found: {want}")
        h.click_el(cb, 0.7)
    e.nav_cleanup()
    time.sleep(0.8)


def goto_page(page, lang):
    import r7lib as _r

    g = NAV[lang]["page_group"][page]
    last = None
    for _attempt in range(3):
        try:
            e.press_nav(NAV[lang]["groups"][g])
            e.press_nav(NAV[lang]["tabs"][page])
            time.sleep(0.9)
            if e.texts_main():
                return
        except Exception as exc:  # noqa: BLE001
            last = exc
        try:
            _r.ensure_focus()
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.5)
    if last is not None:
        raise last


def main_overflow(win_rect):
    els = e.dump()
    x0, y0, w, h = win_rect
    bad = []
    for el in els:
        if not el["path"].startswith("w0.0.0.0.0.1."):
            continue
        if el["role"] not in ("AXButton", "AXLink", "AXCheckBox", "AXPopUpButton", "AXRadioButton", "AXTextField"):
            continue
        if "x" not in el:
            continue
        # ignore elements scrolled far below viewport (vertical overflow expected)
        if el["y"] > y0 + h + 10 or el["y"] + el["h"] < y0 - 10:
            continue
        if el["x"] < x0 - 2 or el["x"] + el["w"] > x0 + w + 2:
            bad.append({"path": el["path"], "role": el["role"], "title": (el.get("title") or el.get("desc") or "")[:40], "x": el["x"], "w": el["w"]})
    return bad


def win_rect():
    w = u.main_window(e.pid())
    return (w["x"], w["y"], w["w"], w["h"])


def resize(w, h):
    out = subprocess.run([str(WINTOOL), "resize", str(e.pid()), str(w), str(h)], capture_output=True, text=True, timeout=20)
    time.sleep(0.8)
    wr = win_rect()
    return wr, out.stdout.strip()


def untranslated_candidates():
    cands = []
    for v in e.texts_main():
        if not any("\u4e00" <= ch <= "\u9fff" for ch in v):
            continue
        if "/private/tmp" in v or "/" in v and len(v) > 30:
            continue
        # skip known real-app display names/names of user files from real system
        if any(k in v for k in ["夸克", "每日英语", "企业微信", "腾讯", "听读宝", "同花顺", "小鹅通", "中信证券", "微信", "飞书", "钉钉", "网易", "百度", "豆包", "饿饭", "中文资料", "发现应用时有"]):
            continue
        cands.append(v[:100])
    return cands[:30]


def run_01():
    sc = e.Scenario("UI-01", "Theme/locale visual capture, i18n audit, layout at 1280x800/1024x700/1440x900, overflow and keyboard dialog focus")
    # ---------- Light zh ----------
    set_theme_lang("zh", "light")
    zh_light_pages = ["overview", "smart", "appList", "disk", "large", "dupes", "quarantine", "history", "startup", "settings"]
    for p in zh_light_pages:
        goto_page(p, "zh")
        e.shot("UI-01", f"light-zh-{p}", note=f"Light zh {p}", expected="Clean layout, zh labels", actual="")
    wr = win_rect()
    sc.check("default window captured at 1280x800", wr[2] == 1280 and wr[3] == 800, str(wr))
    ov = main_overflow(wr)
    sc.check("no horizontal overflow of controls at 1280x800", len(ov) == 0, str(ov[:5]))
    # ---------- Dark zh ----------
    set_theme_lang("zh", "dark")
    for p in ["overview", "smart", "disk", "large", "dupes", "appList", "quarantine", "startup", "settings"]:
        goto_page(p, "zh")
        e.shot("UI-01", f"dark-zh-{p}", note=f"Dark zh {p}", expected="Dark theme legible contrast", actual="")
    # dark purge dialog screenshot (no execution) + keyboard focus test
    goto_page("quarantine", "zh")
    active_cb = next((x for x in e.dump() if x["role"] == "AXCheckBox" and x["path"].startswith("w0.0.0.0.0.1.") and (x.get("title") or "") not in ("", "全选可清空项")), None)
    opened = False
    if active_cb:
        h.click_el(active_cb, 0.5)
        pb = next((x for x in e.dump() if x["role"] == "AXButton" and "清空所选（" in (x.get("title") or "") and "en=0" not in x["raw"]), None)
        if pb:
            h.click_el(pb, 1.0)
            opened = True
    if opened:
        e.shot("UI-01", "dark-zh-purge-dialog", note="Dark theme purge confirmation dialog before acknowledgement", expected="Legible dialog, disabled confirm until ack", actual="")
        focus = next((x for x in e.dump() if x.get("focused") and x["role"] in ("AXButton", "AXCheckBox")), None)
        sc.check("dialog initial focus lands on safe Close button", focus is not None and (focus.get("title") or "") in ("关闭", "Close"), focus["raw"][:140] if focus else "none")
        # Tab stays inside dialog; Escape closes without execution
        before_db = e.db_query("select count(*) from cleanup_quarantine where state='quarantined'")[0][0]
        u.keyto(e.pid(), 48)  # Tab
        time.sleep(0.25)
        focus2 = next((x for x in e.dump() if x.get("focused") and x["role"] in ("AXButton", "AXCheckBox", "AXTextField", "AXGroup")), None)
        sc.check("Tab moves focus within dialog only", focus2 is not None and (focus2["path"].startswith("w0.0.0.0.0.0.") or focus2["role"] == "AXGroup"), focus2["raw"][:140] if focus2 else "none")
        u.keyto(e.pid(), 53)  # Escape
        time.sleep(0.6)
        sc.check("Escape closes confirmation dialog", e.find_text("确认永久删除", role="AXButton") is None, "")
        after_db = e.db_query("select count(*) from cleanup_quarantine where state='quarantined'")[0][0]
        sc.check("Escape close leaves quarantine untouched", before_db == after_db, f"{before_db} == {after_db}")
    else:
        sc.check("purge dialog available for keyboard focus test", False, "no active entries/checkbox found")
    # ---------- Dark English ----------
    set_theme_lang("en", "dark")
    cands = []
    for p in ["overview", "appList", "disk", "large", "dupes", "startup", "quarantine", "history", "settings"]:
        goto_page(p, "en")
        cands.extend([(p, c) for c in untranslated_candidates()[:6]])
        e.shot("UI-01", f"dark-en-{p}", note=f"Dark English {p}", expected="English localization, dark theme", actual="")
    sc.note("english_chinese_candidates", cands[:40])
    # verify English page labels actually switched
    goto_page("overview", "en")
    obtxt = " ".join(e.texts_main())
    sc.check("English locale active on overview", ("Cleanup overview" in obtxt or "Cleanup Overview" in obtxt) and "清理概览" not in obtxt, " | ".join(e.texts_main()[:12])[:160])
    # ---------- Light English ----------
    set_theme_lang("en", "light")
    for p in ["overview", "disk", "large", "history"]:
        goto_page(p, "en")
        e.shot("UI-01", f"light-en-{p}", note=f"Light English {p}", expected="English localization, light theme", actual="")
    # ---------- Window sizes in light zh ----------
    set_theme_lang("zh", "light")
    goto_page("overview", "zh")
    wr1024, out1 = resize(1024, 700)
    sc.check("window resized to 1024x700", abs(wr1024[2] - 1024) <= 50 and abs(wr1024[3] - 700) <= 30, f"{wr1024} {out1}")
    for p in ["overview", "appList", "disk", "settings"]:
        goto_page(p, "zh")
        e.shot("UI-01", f"1024x700-{p}", note=f"1024x700 {p}", expected="Usable layout at small window", actual="")
        ov2 = main_overflow(win_rect())
        sc.check(f"no horizontal control overflow at 1024x700: {p}", len(ov2) == 0, str(ov2[:4]))
    wr1440, out2 = resize(1440, 900)
    sc.check("window resized to 1440x900", abs(wr1440[2] - 1440) <= 50 and abs(wr1440[3] - 900) <= 30, f"{wr1440} {out2}")
    for p in ["overview", "large", "dupes"]:
        goto_page(p, "zh")
        e.shot("UI-01", f"1440x900-{p}", note=f"1440x900 {p}", expected="Layout expands cleanly", actual="")
        ov3 = main_overflow(win_rect())
        sc.check(f"no horizontal control overflow at 1440x900: {p}", len(ov3) == 0, str(ov3[:4]))
    wr_back, out3 = resize(1280, 800)
    sc.check("window restored to 1280x800", abs(wr_back[2] - 1280) <= 50 and abs(wr_back[3] - 800) <= 30, f"{wr_back} {out3}")
    return sc.finish()


if __name__ == "__main__":
    sys.exit(1 if run_01() else 0)
