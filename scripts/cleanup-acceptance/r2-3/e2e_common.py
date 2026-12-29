#!/usr/bin/env python3
"""Desktop E2E helpers on top of r23ui_lib: real app AX / CGEvent / screenshots / isolated SQLite reads."""
import hashlib
import json
import os
import sqlite3
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r23ui_lib as u  # noqa: E402

ROOT = Path(__file__).resolve().parents[4]
EVID = ROOT / "docs/dev/cleanup-center-r2-3/evidence/final/desktop"
SHOTS = EVID / "screenshots"
SCEN = EVID / "scenarios"
MANIFEST = SHOTS / "manifest.jsonl"
APP = ROOT / "src-tauri/target/debug/bundle/macos/MuxLayer.app"
BIN = APP / "Contents/MacOS/MuxLayer"
PID = int((EVID / "app.pid").read_text().strip())
SHOTS.mkdir(parents=True, exist_ok=True)
SCEN.mkdir(parents=True, exist_ok=True)


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def now_iso():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


BIN_SHA = sha256_file(BIN)


def lab_root():
    return Path(open("/tmp/r23-lab-root.txt").read().strip())


def app_data_dir():
    return lab_root() / "lab/home/Library/Application Support/com.mengmian.agentgate.cleanup-r23-final"


def db_path():
    return app_data_dir() / "agentgate.db"


def db_query(sql):
    # Read-only open so verification never mutates the app database.
    uri = f"file:{db_path()}?mode=ro"
    con = sqlite3.connect(uri, uri=True, timeout=5)
    try:
        cur = con.execute(sql)
        return cur.fetchall()
    finally:
        con.close()


def db_one(sql):
    rows = db_query(sql)
    return rows[0][0] if rows else None


def wake():
    """Bring the isolated app window back on-screen after other apps/Spaces took focus."""
    for _ in range(4):
        u.activate(PID)
        time.sleep(0.9)
        if u.main_window(PID):
            return True
    return False


def window():
    w = u.main_window(PID)
    if not w:
        raise RuntimeError("main window not found")
    return w


def dump(depth=32, timeout=90):
    els = u.parse_dump(PID, depth, timeout=timeout)
    if len(els) < 3:
        # The isolated window is occasionally hidden/off-Space by the shared desktop;
        # bring it back and re-read the accessibility tree.
        wake()
        els = u.parse_dump(PID, depth, timeout=timeout)
    return els


def wait(pred, timeout=30, interval=0.25, desc=""):
    deadline = time.time() + timeout
    last_exc = None
    while time.time() < deadline:
        try:
            v = pred()
        except Exception as e:  # noqa: BLE001
            last_exc = e
            v = None
        if v:
            return v
        time.sleep(interval)
    raise TimeoutError(f"wait timeout desc={desc} last_exc={last_exc}")


def wait_text(text, timeout=30, role=None, contains=True, nth=0):
    def check():
        els = dump()
        # prefer the last matching? Caller usually wants visible main area. find default nth.
        return u.find(els, text=text, role=role, contains=contains, nth=nth)
    el = wait(check, timeout, desc=f"text {text!r}")
    return el


def find_text(text, role=None, contains=True, nth=0):
    return u.find(dump(), text=text, role=role, contains=contains, nth=nth)


def find_all_text(text, role=None, contains=True):
    out = []
    for el in dump():
        if role and el["role"] != role:
            continue
        vals = [el.get("title", ""), el.get("desc", ""), el.get("value", ""), el.get("ident", ""), el.get("help", "")]
        if contains and any(text in v for v in vals):
            out.append(el)
        if not contains and any(text == v for v in vals):
            out.append(el)
    return out


def press_el(el, verify=True):
    ok, out = u.press(PID, el)
    if not ok and verify:
        # fall back to CG click at element center
        u.click(el["cx"], el["cy"])
    return ok, out


def press_text(text, role=None, contains=False, nth=0, timeout=30, wait_after=0.4):
    if contains:
        el = wait_text(text, timeout=timeout, role=role, contains=True)
    else:
        el = wait(lambda: u.find(dump(), text=text, role=role, contains=False, nth=nth), timeout, desc=f"exact {text!r}")
    ok, out = press_el(el)
    time.sleep(wait_after)
    return el, ok, out


def click_el(el, wait_after=0.3):
    # Targeted to the isolated app PID so background apps stealing frontmost focus are never clicked.
    rc, out, err = u.clickto(PID, el["cx"], el["cy"])
    time.sleep(wait_after)
    return rc, out + err


def fill_focused(text, clear=True):
    """Clear (Cmd+A) and type into the currently focused element of the isolated app via postToPid."""
    if clear:
        u.keyto(PID, 0, "cmd")
        time.sleep(0.1)
    rc, out, err = u.typeto(PID, text)
    time.sleep(0.25)
    return rc == 0, out + err


def front_pid():
    out = u.front()
    # frontmost pid=NNNN name="..." bundle="..."
    m = __import__("re").search(r"pid=(\d+)", out)
    return int(m.group(1)) if m else -1


def ensure_front():
    for _ in range(5):
        u.activate(PID)
        time.sleep(0.25)
        if front_pid() == PID:
            return True
    return False


def main_body_elements(els=None):
    """Elements under the main landmark (excludes sidebar and window chrome)."""
    if els is None:
        els = dump()
    main_prefix = None
    for el in els:
        if el["role"] == "AXGroup" and "AXLandmarkMain" in el["raw"]:
            main_prefix = el["path"] + "."
            break
    if not main_prefix:
        return els
    return [el for el in els if el["path"].startswith(main_prefix) or el["path"] == main_prefix[:-1]]


def texts_main():
    out = []
    for el in main_body_elements():
        if el["role"] in ("AXStaticText", "AXHeading"):
            v = el.get("value") or el.get("title") or ""
            if v:
                out.append(v)
    return out


def shot(scenario, name, note="", expected="", actual="", full_window=False):
    w = window()
    ts = now_iso()
    fn = f"{scenario}-{name}.png"
    path = SHOTS / fn
    if full_window:
        rc = subprocess.run(["screencapture", "-x", "-o", "-l", str(w["id"]), str(path)], capture_output=True, text=True)
    else:
        rc = subprocess.run(["screencapture", "-x", "-o", "-l", str(w["id"]), str(path)], capture_output=True, text=True)
    rec = {
        "scenario": scenario, "name": name, "file": fn, "ts": ts,
        "candidate_commit": subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip(),
        "binary_sha256": BIN_SHA, "window_id": w["id"], "window_bounds": f"{w['w']}x{w['h']}",
        "note": note, "expected": expected, "actual": actual,
    }
    MANIFEST.parent.mkdir(parents=True, exist_ok=True)
    with open(MANIFEST, "a") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")
    return path


def record_text(scenario, name, content):
    d = SCEN / scenario
    d.mkdir(parents=True, exist_ok=True)
    (d / f"{name}.txt").write_text(content if isinstance(content, str) else str(content))
    return d / f"{name}.txt"


def record_json(scenario, name, obj):
    d = SCEN / scenario
    d.mkdir(parents=True, exist_ok=True)
    p = d / f"{name}.json"
    p.write_text(json.dumps(obj, ensure_ascii=False, indent=2))
    return p


def snapshot_dump(scenario, name):
    els = dump()
    lines = [el["raw"] for el in els]
    record_text(scenario, name, "\n".join(lines) + "\n")
    return els


def record_state(scenario, name, extra=None):
    """Persist AX main text + isolated DB summary for a scenario checkpoint."""
    els = dump()
    record_text(scenario, name + "-ax", "\n".join(el["raw"] for el in els) + "\n")
    info = {"ts": now_iso(), "main_texts": texts_main()}
    try:
        info["cleanup_settings"] = db_query("select key,value from cleanup_settings order by key")
        info["cleanup_protections"] = db_query("select id,kind,value,note from cleanup_protections order by kind,value")
        info["history"] = db_query("select id,kind,status,items_total,items_completed,items_skipped,items_failed,freed_bytes,skipped_bytes,failed_bytes,observed_volume_delta_bytes,hardlink_shared_bytes,started_at,finished_at,summary from cleanup_history order by started_at")
        info["history_items"] = db_query("select history_id,seq,candidate_id,project_name,profile_label,path,status,freed_bytes,planned_bytes,files_deleted,reason_code,reason from cleanup_history_items order by history_id,seq")
        info["snapshot_meta"] = db_query("select saved_at,scanner_version,rules_fp,roots_json,scan_id,length(snapshot_json) from cleanup_scan_snapshots")
    except Exception as e:  # noqa: BLE001
        info["db_error"] = str(e)
    if extra:
        info.update(extra)
    record_json(scenario, name + "-state", info)
    return info


if __name__ == "__main__":
    print(json.dumps({"pid": PID, "bin_sha": BIN_SHA, "window": window(), "db": str(db_path())}, indent=2))