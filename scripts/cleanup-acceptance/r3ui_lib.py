#!/usr/bin/env python3
"""Thin Python helpers around the Swift AX/CGEvent tool r23ui."""
import re
import subprocess
import time
from pathlib import Path

TOOL = Path(__file__).with_name("r3ui")


def run(*args, timeout=30):
    p = subprocess.run([str(TOOL), *map(str, args)], capture_output=True, text=True, timeout=timeout)
    return p.returncode, p.stdout, p.stderr


def trusted():
    return "trusted=true" in run("trusted")[1]


ELEM_RE = re.compile(r'^(\s*)\[([^\]]+)\]\s+(\S+)(.*)$')


def parse_dump(pid, max_depth=14, timeout=60):
    rc, out, err = run("dump", pid, max_depth, timeout=timeout)
    elements = []
    for line in out.splitlines():
        m = ELEM_RE.match(line)
        if not m:
            continue
        indent, path, role, rest = m.groups()
        el = {"path": path, "role": role, "depth": len(indent) // 2, "raw": line.strip()}
        for key, pat in [
            ("title", r'title="((?:[^"\\]|\\.)*)"'),
            ("desc", r'desc="((?:[^"\\]|\\.)*)"'),
            ("value", r'value="((?:[^"\\]|\\.)*)"'),
            ("ident", r'id="((?:[^"\\]|\\.)*)"'),
            ("help", r'help="((?:[^"\\]|\\.)*)"'),
        ]:
            mm = re.search(pat, rest)
            if mm:
                el[key] = mm.group(1)
        pm = re.search(r'pos=(-?\d+),(-?\d+) size=(\d+)x(\d+)', rest)
        if pm:
            x, y, w, h = map(int, pm.groups())
            el["x"], el["y"], el["w"], el["h"] = x, y, w, h
            el["cx"], el["cy"] = x + w // 2, y + h // 2
        el["enabled"] = "en=0" not in rest
        el["focused"] = "foc=1" in rest
        el["selected"] = "sel=1" in rest
        elements.append(el)
    return elements


def find(elements, *, text=None, role=None, contains=True, enabled=None, nth=0):
    hits = []
    for el in elements:
        if role and el["role"] != role:
            continue
        if enabled is not None and el["enabled"] != enabled:
            continue
        if text is not None:
            vals = [el.get("title", ""), el.get("desc", ""), el.get("value", ""), el.get("ident", ""), el.get("help", "")]
            if contains:
                if not any(text in v for v in vals):
                    continue
            else:
                if not any(text == v for v in vals):
                    continue
        hits.append(el)
    if nth >= len(hits):
        return None
    return hits[nth]


def press(pid, el):
    rc, out, err = run("press", pid, el["path"])
    return rc == 0, out + err


def clickpath(pid, el):
    rc, out, err = run("clickpath", pid, el["path"])
    return rc == 0, out + err


def click(x, y):
    return run("click", int(x), int(y))


def key(code, mods=None):
    if mods:
        return run("key", code, mods)
    return run("key", code)


def type_text(text):
    return run("type", text)


def scroll(x, y, dy):
    return run("scroll", int(x), int(y), int(dy))


def front():
    return run("front")[1].strip()


def keyto(pid, code, mods=None):
    if mods:
        return run("keyto", pid, code, mods)
    return run("keyto", pid, code)


def typeto(pid, text):
    return run("typeto", pid, text)


def clickto(pid, x, y):
    return run("clickto", pid, int(x), int(y))


def scrollto(pid, x, y, dy):
    return run("scrollto", pid, int(x), int(y), int(dy))


def setvalue(pid, path, attr, value):
    return run("setvalue", pid, path, attr, value)


def activate(pid):
    return run("activate", pid)


def focuswin(pid):
    return run("focuswin", pid)


def windows(pid=None):
    rc, out, _ = run("windows")
    wins = []
    for line in out.splitlines():
        m = re.match(r'window id=(\d+) pid=(\d+) layer=(-?\d+) owner="([^"]*)" name="([^"]*)" bounds=(-?\d+),(-?\d+),(\d+),(\d+)', line)
        if not m:
            continue
        w = {"id": int(m.group(1)), "pid": int(m.group(2)), "layer": int(m.group(3)),
             "owner": m.group(4), "name": m.group(5),
             "x": int(m.group(6)), "y": int(m.group(7)), "w": int(m.group(8)), "h": int(m.group(9))}
        if pid is None or w["pid"] == pid:
            wins.append(w)
    return wins


def main_window(pid):
    for w in windows(pid):
        if w["layer"] == 0 and w["w"] > 300 and w["h"] > 200:
            return w
    return None


def screenshot(window_id, out_path):
    p = subprocess.run(["screencapture", "-x", "-o", "-l", str(window_id), str(out_path)], capture_output=True, text=True)
    return p.returncode == 0, p.stderr


def wait_until(fn, timeout=20, interval=0.35):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            last = fn()
        except Exception as e:
            last = None
        if last:
            return last
        time.sleep(interval)
    return None


def wait_text(pid, text, timeout=20, role=None, contains=True):
    def check():
        els = parse_dump(pid)
        return find(els, text=text, role=role, contains=contains)
    return wait_until(check, timeout=timeout)


def has_text(pid, needle, max_depth=16):
    """Fast early-exit AX text probe (avoid full dump latency on heavy pages)."""
    rc, out, _ = run("hastext", pid, needle, max_depth, timeout=15)
    return rc == 0 and "found" in out


def press_text(pid, needle, max_depth=16):
    """Find a button by title/desc substring and AXPress it without full dump."""
    rc, out, err = run("press_text", pid, needle, max_depth, timeout=15)
    return rc == 0 and "result=" in out, out + err


def press_main(pid, role, exact, max_depth=22):
    """Find an exact role+label inside AXLandmarkMain and AXPress atomically."""
    rc, out, err = run("press_main", pid, role, exact, max_depth, timeout=15)
    return rc == 0 and "result=" in out, out + err


def press_main_contains(pid, role, needle, max_depth=22):
    """Find a role inside AXLandmarkMain whose label contains needle and AXPress it."""
    rc, out, err = run("press_main_contains", pid, role, needle, max_depth, timeout=15)
    return rc == 0 and "result=" in out, out + err
