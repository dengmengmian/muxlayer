#!/usr/bin/env python3
"""R7 unified ScanScope UI helpers shared by historical acceptance scripts.

The R7 product replaced the module-private root pickers with one shared
ScanScopeSelector (扫描范围: 整个 Mac / 个人目录 / 指定磁盘 / 指定目录 +
exclusions).  Historical R3–R6 scripts use these helpers so they exercise the
real current UI instead of deleted controls.
"""
import json
import time
from pathlib import Path

import r3e2e as e
import r3ui_lib as u
import s_r3 as h
import r7lib as r
import s_r7_scope as S

PREFIX = "w0.0.0.0.0.1."
PAGES = {
    "disk": ("磁盘分析", "磁盘占用"),
    "large": ("大文件", "大文件"),
    "dupes": ("重复文件", "重复文件"),
}


def main_buttons():
    return [
        x
        for x in e.dump()
        if x["role"] == "AXButton" and x["path"].startswith(PREFIX)
    ]


def button_contains(substr):
    for x in main_buttons():
        text = (x.get("title") or "") + " " + (x.get("desc") or "")
        if substr in text:
            return x
    return None


def goto(kind):
    nav_label, heading_label = PAGES[kind]
    last = None
    for _ in range(4):
        try:
            e.nav_cleanup()
            time.sleep(0.4)
            e.press_nav("磁盘与文件")
            time.sleep(0.2)
            e.press_nav(nav_label)
            deadline = time.time() + 8
            while time.time() < deadline:
                els = e.dump()
                if any(
                    x["role"] == "AXHeading"
                    and (x.get("title") or "") == heading_label
                    and x["path"].startswith(PREFIX)
                    for x in els
                ):
                    scroll_main_top()
                    time.sleep(0.3)
                    return
                time.sleep(0.25)
            raise RuntimeError(f"heading {heading_label} not visible")
        except Exception as exc:  # noqa: BLE001
            last = exc
            try:
                r.ensure_focus()
            except Exception:  # noqa: BLE001
                pass
            time.sleep(0.4)
    raise last


def scroll_main_top():
    try:
        els = e.dump()
        main = next(
            (
                x
                for x in els
                if x["role"] == "AXGroup"
                and x["path"].startswith(PREFIX)
                and len(x["path"].split(".")) == 6
            ),
            None,
        )
        if main is None:
            return
        u.scrollto(e.pid(), main.get("cx", 1200), main.get("cy", 500), -20000)
        time.sleep(0.25)
    except Exception:  # noqa: BLE001
        pass


def scope_popup():
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXPopUpButton"
                and "扫描范围" in ((x.get("title") or "") + (x.get("desc") or ""))
                and x["path"].startswith(PREFIX)
            ),
            None,
        ),
        timeout=10,
        desc="scope popup",
    )


def scope_kind_value():
    return scope_popup().get("value") or ""


def select_scope(option):
    scroll_main_top()
    labels = {
        "directories": ("指定目录", "Custom folders"),
        "home": ("个人目录", "Home folder"),
        "entire": ("整个 Mac", "Entire Mac"),
        "volumes": ("指定磁盘", "Selected volumes"),
    }
    want = labels[option]
    if scope_kind_value() in want:
        return
    last = None
    for label in want:
        try:
            S.select_popup("扫描范围", label)
            time.sleep(0.5)
            if scope_kind_value() in want:
                return
        except Exception as exc:  # noqa: BLE001
            last = exc
    raise RuntimeError(f"failed to select scope {want}: {last}")


def _dir_chip_buttons(path=None):
    out = []
    for x in main_buttons():
        text = (x.get("title") or "") + " " + (x.get("desc") or "")
        if "移除目录" in text and (path is None or str(path) in text):
            out.append(x)
    return out


def remove_dir(path=None, timeout=4):
    targets = _dir_chip_buttons(path)
    if not targets:
        return False
    raw = (targets[0].get("title") or "") + " " + (targets[0].get("desc") or "")
    h.click_el(targets[0], 0.3)
    # scopeSet is async and serialized by React state: wait until the chip is
    # actually gone before issuing the next scope mutation.
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            if not any(
                ((x.get("title") or "") + " " + (x.get("desc") or "")) == raw
                for x in main_buttons()
            ):
                return True
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.15)
    return bool(_dir_chip_buttons(path))


def remove_all_dirs():
    stalls = 0
    for _ in range(12):
        targets = _dir_chip_buttons()
        if not targets:
            break
        before = len(targets)
        remove_dir(None)
        try:
            after = len(_dir_chip_buttons())
        except Exception:  # noqa: BLE001
            after = 0
        if after >= before:
            stalls += 1
            if stalls >= 2:
                # The backend rejects an empty directory scope; leaving the
                # last chip is expected and must not stall scripts.
                break
            time.sleep(0.3)
        else:
            stalls = 0
    time.sleep(0.25)


def clear_exclusions():
    texts = " ".join(e.texts_main())
    opened = "管理排除项" in texts
    if "扫描排除项" not in texts:
        b = button_contains("管理排除项")
        if b is not None:
            h.click_el(b, 0.45)
            opened = True
    for _ in range(120):
        btn = button_contains("移除排除项")
        if btn is None:
            break
        h.click_el(btn, 0.35)
    if opened or "扫描排除项" in " ".join(e.texts_main()):
        b = button_contains("管理排除项")
        if b is not None:
            h.click_el(b, 0.3)
    time.sleep(0.2)


def _scope_path_field():
    for x in e.dump():
        if x["role"] == "AXTextField" and x["path"].startswith(PREFIX):
            text = (x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or "")
            if "绝对路径" in text:
                return x
    return None


def add_dir(path):
    if _dir_chip_buttons(path):
        return
    if _scope_path_field() is None:
        btn = e.wait(
            lambda: next(
                (x for x in main_buttons() if (x.get("title") or "") == "输入路径"),
                None,
            ),
            timeout=8,
            desc="scope 输入路径 button",
        )
        h.click_el(btn, 0.3)
    fld = e.wait(_scope_path_field, timeout=8, desc="scope path field")
    h.click_el(fld, 0.15)
    e.clear_focused_text()
    e.fill_focused(str(path))
    time.sleep(0.25)
    btn = e.wait(
        lambda: next(
            (
                x
                for x in main_buttons()
                if (x.get("title") or "") == "添加" and x.get("enabled", True)
            ),
            None,
        ),
        timeout=8,
        desc="scope add dir button",
    )
    h.click_el(btn, 0.3)
    deadline = time.time() + 10
    while time.time() < deadline:
        try:
            if _dir_chip_buttons(path):
                return
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.15)
    raise RuntimeError(f"scope dir not added: {path}")


def set_scope_directories(paths, kind="disk", reset_exclusions=True, reset_dirs=True):
    goto(kind)
    select_scope("directories")
    if reset_exclusions:
        clear_exclusions()
    targets = [Path(p) for p in paths]
    # Add the new directories first: the backend rejects an empty directory
    # list, so removing the last existing chip before adding would fail.
    for p in targets:
        add_dir(p)
    if reset_dirs:
        for x in list(_dir_chip_buttons()):
            text = (x.get("title") or "") + " " + (x.get("desc") or "")
            keep = any(
                str(p) in text or str(p.resolve()) in text
                for p in targets
            )
            if not keep:
                title = (x.get("title") or "").strip()
                chip_path = title[len("移除目录 "):].strip() if title.startswith("移除目录 ") else title
                remove_dir(chip_path)
    time.sleep(0.3)


def popup(title_substr):
    return e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == "AXPopUpButton"
                and title_substr in ((x.get("title") or "") + (x.get("desc") or ""))
                and x["path"].startswith(PREFIX)
            ),
            None,
        ),
        timeout=10,
        desc=f"popup {title_substr}",
    )


def _pick_custom_option(title_substr):
    last = None
    for _attempt in range(4):
        for opt in ("自定义", "Custom"):
            try:
                S.select_popup(title_substr, opt)
            except Exception as exc:  # noqa: BLE001
                last = exc
                continue
            time.sleep(0.4)
            val = popup(title_substr).get("value") or ""
            if "自定义" in val or "Custom" in val:
                return
            last = RuntimeError(f"popup value after custom select: {val!r}")
        time.sleep(0.3)
    raise RuntimeError(f"custom option missing on popup {title_substr}: {last}")


def _fill_field(role_filter, label_substr, value):
    scroll_main_top()
    fld = e.wait(
        lambda: next(
            (
                x
                for x in e.dump()
                if x["role"] == role_filter
                and x["path"].startswith(PREFIX)
                and label_substr
                in ((x.get("desc") or "") + (x.get("title") or "") + (x.get("value") or ""))
            ),
            None,
        ),
        timeout=8,
        desc=f"field {label_substr}",
    )
    h.click_el(fld, 0.2)
    e.clear_focused_text()
    e.fill_focused(str(value))
    time.sleep(0.45)


def set_large_threshold(mb):
    scroll_main_top()
    p = popup("最小大小")
    val = (p.get("value") or "")
    if val == f"{mb} MB" or val == f"{mb}MB":
        return
    # Preset direct selection when a preset matches.
    try:
        S.select_popup("最小大小", f"{mb} MB")
        time.sleep(0.3)
        if (popup("最小大小").get("value") or "") == f"{mb} MB":
            return
    except Exception:  # noqa: BLE001
        pass
    _pick_custom_option("最小大小")
    _fill_field("AXTextField", "自定义阈值", mb)


def set_dupes_min_mb(v):
    scroll_main_top()
    p = popup("最小文件大小")
    if (p.get("value") or "") == f"{v} MB":
        return
    _pick_custom_option("最小文件大小")
    _fill_field("AXTextField", "最小文件大小", v)


def scan_button(kind):
    labels = ("开始扫描", "重新扫描", "重新扫描当前目录")
    return e.wait(
        lambda: next(
            (
                x
                for x in main_buttons()
                if any(k in (x.get("title") or "") for k in labels)
                and x.get("enabled", True)
            ),
            None,
        ),
        timeout=10,
        desc=f"{kind} scan button",
    )


def wait_disk_done(timeout=120):
    e.wait(
        lambda: "正在扫描" in " ".join(e.texts_main()) or "扫描完成" in " ".join(e.texts_main()) or "已取消" in " ".join(e.texts_main()),
        timeout=8,
        interval=0.1,
        desc="disk scan started",
    )
    e.wait(lambda: "正在扫描" not in " ".join(e.texts_main()), timeout=timeout, interval=0.25, desc="disk scan finished")
    time.sleep(0.5)


def scan_disk_path(path, timeout=180):
    set_scope_directories([path], kind="disk")
    btn = scan_button("disk")
    h.click_el(btn, 0.1)
    time.sleep(0.2)
    wait_disk_done(timeout=timeout)


def disk_meta_scan_on_current_scope(timeout=180):
    """Click start/rescan on the disk page (scope already prepared via UI)."""
    btn = scan_button("disk")
    h.click_el(btn, 0.1)
    time.sleep(0.2)
    wait_disk_done(timeout=timeout)


def ensure_large_scope(paths, threshold_mb=None):
    set_scope_directories(paths, kind="large")
    if threshold_mb is not None:
        set_large_threshold(threshold_mb)


def ensure_dupes_scope(paths, min_mb=None):
    set_scope_directories(paths, kind="dupes")
    if min_mb is not None:
        set_dupes_min_mb(min_mb)
