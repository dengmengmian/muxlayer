#!/usr/bin/env python3
"""R3–Final Desktop E2E helpers (real app AX/CGEvent via r3ui, isolated DB reads)."""
import hashlib
import json
import os
import plistlib
import sqlite3
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3ui_lib as u  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
DATA_DIR_ID = os.environ.get(
    "MUXLAYER_DATA_DIR_ID", "com.mengmian.agentgate.cleanup-r7-acceptance"
)
EXPECTED_BUNDLE_ID = os.environ.get("R7_BUNDLE_ID", DATA_DIR_ID)
LAB = Path(os.environ.get("R3_LAB") or open("/tmp/r3-lab-root.txt").read().strip()).resolve()
EVID = LAB / "evidence"
SHOTS = EVID / "screenshots"
SCEN = EVID / "scenarios"
APP = ROOT / (
    "src-tauri/target/release/bundle/macos/MuxLayer.app"
    if os.environ.get("R7_MODE", "debug") == "release"
    else "src-tauri/target/debug/bundle/macos/MuxLayer.app"
)
if os.environ.get("R3_APP"):
    APP = Path(os.environ["R3_APP"])
BIN = APP / "Contents/MacOS/MuxLayer"
PID_FILE = EVID / "app.pid"
SHOTS.mkdir(parents=True, exist_ok=True)
SCEN.mkdir(parents=True, exist_ok=True)
MANIFEST = SHOTS / "manifest.jsonl"


def bundle_identifier():
    try:
        with open(APP / "Contents/Info.plist", "rb") as f:
            return plistlib.load(f).get("CFBundleIdentifier", "")
    except Exception:  # noqa: BLE001
        return ""


def assert_test_isolation():
    bid = bundle_identifier()
    if bid != EXPECTED_BUNDLE_ID or bid == "com.mengmian.agentgate":
        raise RuntimeError(
            f"test app bundle identifier mismatch: got {bid!r}, expected {EXPECTED_BUNDLE_ID!r}"
        )
    if not (
        DATA_DIR_ID.startswith("com.mengmian.agentgate.cleanup-r")
        and DATA_DIR_ID.endswith("-acceptance")
    ):
        raise RuntimeError(f"acceptance build must use isolated data dir id, got {DATA_DIR_ID!r}")
    prod_data = Path.home() / "Library/Application Support/com.mengmian.agentgate"
    if app_data_dir().resolve() == prod_data.resolve():
        raise RuntimeError("app data dir must not equal production data dir")


def script_sha256():
    try:
        return sha256_file(Path(sys.argv[0]).resolve())
    except Exception:  # noqa: BLE001
        return ""


def current_pid():
    return int(PID_FILE.read_text().strip())


def app_data_dir():
    return LAB / "lab/home/Library/Application Support" / DATA_DIR_ID


def db_path():
    return app_data_dir() / "agentgate.db"


def db_query(sql, args=()):
    uri = f"file:{db_path()}?mode=ro"
    con = sqlite3.connect(uri, uri=True, timeout=5)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


def now_iso():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def pid():
    return current_pid()


def dump(depth=40, timeout=90):
    out = u.parse_dump(pid(), depth, timeout=timeout)
    return out


def wait(pred, timeout=40, interval=0.3, desc=""):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            v = pred()
        except Exception as e:  # noqa: BLE001
            last = e
            v = None
        if v:
            return v
        time.sleep(interval)
    raise TimeoutError(f"wait timeout desc={desc} last={last}")


def find_text(text, role=None, contains=False, nth=0, prefix=None):
    els = dump()
    if prefix:
        els = [el for el in els if el["path"].startswith(prefix)]
    return u.find(els, text=text, role=role, contains=contains, nth=nth)


def press_nav(title, wait_after=1.2):
    """Press a cleanup main-area navigation link (not the app sidebar)."""
    el = wait(
        lambda: find_text(title, role="AXLink", prefix="w0.0.0.0.0.1.", nth=0)
        or find_text(title, role="AXLink", prefix="w0.0.0.0.0.1.9.", nth=0),
        timeout=20,
        desc=f"nav {title}",
    )
    ok, out = press_el(el)
    time.sleep(wait_after)
    return ok


def wait_text(text, role=None, contains=False, nth=0, timeout=40, prefix=None):
    return wait(
        lambda: find_text(text, role=role, contains=contains, nth=nth, prefix=prefix),
        timeout,
        desc=f"text {text!r}",
    )


def press_el(el):
    ok, out = u.press(pid(), el)
    if not ok:
        rc, out2, err = u.clickto(pid(), el["cx"], el["cy"])
        return rc == 0, out + out2 + err
    return ok, out


def press(text, role=None, contains=False, nth=0, timeout=40, wait_after=0.5):
    el = wait_text(text, role=role, contains=contains, nth=nth, timeout=timeout)
    ok, out = press_el(el)
    time.sleep(wait_after)
    return el, ok, out


def exists(text, role=None, contains=True, nth=0):
    return u.find(dump(), text=text, role=role, contains=contains, nth=nth) is not None


def texts_main():
    els = dump()
    prefix = None
    for el in els:
        if el["role"] == "AXGroup" and "AXLandmarkMain" in el["raw"]:
            prefix = el["path"] + "."
            break
    out = []
    for el in els:
        if prefix and not (el["path"].startswith(prefix) or el["path"] == prefix[:-1]):
            continue
        if el["role"] in ("AXStaticText", "AXHeading"):
            v = el.get("value") or el.get("title") or ""
            if v:
                out.append(v)
    return out


def main_has(text):
    return any(text in v for v in texts_main())


def main_dump():
    els = dump()
    prefix = None
    for el in els:
        if el["role"] == "AXGroup" and "AXLandmarkMain" in el["raw"]:
            prefix = el["path"] + "."
            break
    lines = []
    for el in els:
        if prefix and not (el["path"].startswith(prefix) or el["path"] == prefix[:-1]):
            continue
        lines.append(el["raw"])
    return "\n".join(lines)


def keyto(code, mods=None):
    return u.keyto(pid(), code, mods)


def typeto(text):
    return u.typeto(pid(), text)


def fill_focused(text, clear=True):
    if clear:
        u.keyto(pid(), 0, "cmd")
        time.sleep(0.1)
    rc, out, err = u.typeto(pid(), text)
    time.sleep(0.3)
    return rc == 0


def window():
    for _ in range(6):
        w = u.main_window(pid())
        if w:
            return w
        u.activate(pid())
        time.sleep(0.6)
    raise RuntimeError("main window not found")


def shot(scenario, name, note="", expected="", actual=""):
    w = window()
    fn = f"{scenario}-{name}.png"
    path = SHOTS / fn
    subprocess.run(["screencapture", "-x", "-o", "-l", str(w["id"]), str(path)], capture_output=True, text=True)
    rec = {
        "scenario": scenario,
        "name": name,
        "file": fn,
        "ts": now_iso(),
        "candidate_commit": subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip(),
        "binary_sha256": sha256_file(BIN),
        "window_id": w["id"],
        "window_bounds": f"{w['w']}x{w['h']}",
        "note": note,
        "expected": expected,
        "actual": actual,
    }
    with open(MANIFEST, "a") as f:
        f.write(json.dumps(rec, ensure_ascii=False) + "\n")
    return path


def sha256_file(path):
    import hashlib

    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def record_state(scenario, name, extra=None):
    info = {"ts": now_iso(), "main_texts": texts_main()}
    try:
        info["quarantine"] = db_query(
            "select entry_id,plan_id,source,kind,title,original_path,quarantine_path,bytes,state,dev,ino,error from cleanup_quarantine order by created_at"
        )
        info["history"] = db_query(
            "select id,kind,status,items_total,items_completed,items_skipped,items_failed,freed_bytes,quarantined_bytes,summary from cleanup_history order by started_at"
        )
        info["history_items"] = db_query(
            "select history_id,seq,candidate_id,project_name,path,status,freed_bytes,quarantined_bytes,planned_bytes,files_deleted,reason_code,reason,action,source from cleanup_history_items order by history_id,seq"
        )
        info["settings"] = db_query("select key,value from cleanup_settings order by key")
        info["protections"] = db_query("select id,kind,value,note from cleanup_protections order by kind,value")
    except Exception as e:  # noqa: BLE001
        info["db_error"] = str(e)
    if extra:
        info.update(extra)
    d = SCEN / scenario
    d.mkdir(parents=True, exist_ok=True)
    (d / f"{name}-state.json").write_text(json.dumps(info, ensure_ascii=False, indent=2))
    (d / f"{name}-ax.txt").write_text("\n".join(el["raw"] for el in dump()) + "\n")
    return info


def record_json(scenario, name, obj):
    d = SCEN / scenario
    d.mkdir(parents=True, exist_ok=True)
    p = d / f"{name}.json"
    p.write_text(json.dumps(obj, ensure_ascii=False, indent=2))
    return p


def record_text(scenario, name, content):
    d = SCEN / scenario
    d.mkdir(parents=True, exist_ok=True)
    p = d / f"{name}.txt"
    p.write_text(content)
    return p


def nav_cleanup():
    """Click the sidebar Cleanup Center entry (works in zh and en locales)."""
    el = wait(
        lambda: find_text("清理中心", role="AXLink") or find_text("Cleanup Center", role="AXLink"),
        timeout=30,
        desc="cleanup sidebar link",
    )
    ok, out = press_el(el)
    time.sleep(1.2)
    return ok


def scroll_top():
    # bring the main landmark to top by pressing PageUp? keep simple: not needed
    pass


class Scenario:
    def __init__(self, sid, title):
        self.sid = sid
        self.title = title
        self.checks = []
        self.extra = {}
        self.started = now_iso()
        expected = os.environ.get("R7_EXPECT_BINARY_SHA256", "").strip().lower()
        actual = sha256_file(BIN).lower()
        if expected and expected != actual:
            raise RuntimeError(
                f"test binary identity mismatch: expected {expected}, actual {actual} ({BIN})"
            )

    def check(self, name, cond, detail="", expected="", actual=""):
        ok = bool(cond)
        rec = {
            "name": name,
            "pass": ok,
            "detail": str(detail)[:1000],
            "expected": str(expected)[:500],
            "actual": str(actual)[:500],
        }
        self.checks.append(rec)
        print(("PASS " if ok else "FAIL ") + f"[{self.sid}] {name}" + (f" | {detail}"[:300] if detail else ""))
        return ok

    def note(self, key, value):
        self.extra[key] = value

    def finish(self, expected_checks=None):
        failed = [c for c in self.checks if not c["pass"]]
        executed = len(self.checks)
        count_ok = executed > 0 and (
            expected_checks is None or executed == expected_checks
        )
        git_head = subprocess.run(
            ["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True, text=True
        ).stdout.strip()
        git_tree = subprocess.run(
            ["git", "-C", str(ROOT), "rev-parse", "HEAD^{tree}"], capture_output=True, text=True
        ).stdout.strip()
        porcelain = subprocess.run(
            ["git", "-C", str(ROOT), "status", "--porcelain"], capture_output=True, text=True
        ).stdout.strip()
        ok = not failed and count_ok
        expected_bin = os.environ.get("R7_EXPECT_BINARY_SHA256", "").strip().lower()
        if expected_bin and expected_bin != sha256_file(BIN).lower():
            ok = False
        helper_names = [
            "r3e2e.py",
            "r3ui_lib.py",
            "r7lib.py",
            "r7scope.py",
            "r23_lib.py",
            "s_ui.py",
            "r3ui",
            "r3win",
        ]
        helpers = {}
        for name in helper_names:
            hp = Path(__file__).parent / name
            if hp.exists():
                helpers[name] = sha256_file(hp)
        obj = {
            "scenario": self.sid,
            "title": self.title,
            "started": self.started,
            "finished": now_iso(),
            "commit": git_head,
            "tree": git_tree,
            "dirty": bool(porcelain),
            "script": str(Path(sys.argv[0]).name),
            "script_sha256": script_sha256(),
            "argv": sys.argv,
            "binary_path": str(BIN),
            "binary_sha256": sha256_file(BIN),
            "expected_binary_sha256": expected_bin or None,
            "r7_mode": os.environ.get("R7_MODE"),
            "r7_lab": os.environ.get("R7_LAB") or str(LAB),
            "helper_sha256": helpers,
            "bundle_id": bundle_identifier(),
            "app_data_dir": str(app_data_dir()),
            "expected_checks": expected_checks,
            "executed_checks": executed,
            "pass": ok,
            "checks": self.checks,
            "extra": self.extra,
        }
        record_json(self.sid, "result", obj)
        print(
            f"== {self.sid}: {'PASS' if ok else 'FAIL'} "
            f"({executed-len(failed)}/{executed})"
        )
        return 0 if ok else 1 + len(failed)


def clear_focused_text():
    """Clear the focused text input by sending Backspace for its current length.

    Synthetic Cmd+A is unreliable inside WKWebView web inputs, so tests delete
    characters explicitly. Returns the cleared length.
    """
    val = ""
    for el in dump():
        if el.get("focused") and el["role"] == "AXTextField":
            val = el.get("value") or ""
            break
    for _ in range(len(val)):
        u.keyto(pid(), 51)
        time.sleep(0.03)
    time.sleep(0.3)
    return len(val)
