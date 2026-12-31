#!/usr/bin/env python3
"""R7 acceptance helpers: isolated launch, production sentinels, fixture lab."""
import hashlib
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import r3e2e as e  # noqa: E402
import r3ui_lib as u  # noqa: E402

PROD_ID = "com.mengmian.agentgate"
TEST_ID = os.environ.get("MUXLAYER_DATA_DIR_ID", "com.mengmian.agentgate.cleanup-r7-acceptance")
REAL_HOME = Path(os.environ.get("R7_REAL_HOME_DIR", str(Path.home())))


def prod_paths(home: Path):
    return [
        home / "Library/WebKit" / PROD_ID,
        home / "Library/Caches" / PROD_ID,
        home / "Library/Preferences" / f"{PROD_ID}.plist",
        home / "Library/HTTPStorages" / PROD_ID,
        home / "Library/Saved Application State" / f"{PROD_ID}.savedState",
        home / "Library/Application Support" / PROD_ID,
    ]


def test_artifact_paths(home: Path):
    return [
        home / "Library/WebKit" / TEST_ID,
        home / "Library/Caches" / TEST_ID,
        home / "Library/Preferences" / f"{TEST_ID}.plist",
        home / "Library/HTTPStorages" / TEST_ID,
        home / "Library/Saved Application State" / f"{TEST_ID}.savedState",
        home / "Library/Application Support" / TEST_ID,
    ]


def external_prod_pids():
    """PIDs of production MuxLayer app instances running outside this isolated
    acceptance build (main worktree debug/release or /Applications). Their own
    runtime WebKit/Cache writes are external to the test build."""
    out = subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True).stdout
    ours = str(e.BIN)
    repo_root = Path(__file__).resolve().parents[2]
    sibling_main = repo_root.parent / "MuxLayer"
    markers = [
        str(sibling_main / "src-tauri/target/debug/bundle/macos/MuxLayer.app/Contents/MacOS/MuxLayer"),
        str(sibling_main / "src-tauri/target/release/bundle/macos/MuxLayer.app/Contents/MacOS/MuxLayer"),
        "/Applications/MuxLayer.app/Contents/MacOS/MuxLayer",
    ]
    pids = []
    for line in out.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2:
            continue
        try:
            pid = int(parts[0])
        except ValueError:
            continue
        cmd = parts[1]
        if ours in cmd:
            continue
        if any(m in cmd for m in markers):
            pids.append(pid)
    return pids


def tree_sentinel(paths):
    """Metadata-only snapshot (relative path, type, size, mtime_ns); reads no
    content of production files. Missing roots are recorded explicitly."""
    snap = {"__external_prod_pids__": external_prod_pids()}
    for root in paths:
        if not root.exists():
            snap[str(root)] = {"exists": False}
            continue
        entries = []
        if root.is_file() or root.is_symlink():
            st = root.lstat()
            entries.append(("", "f" if root.is_file() else "l", st.st_size, st.st_mtime_ns))
        else:
            st = root.lstat()
            entries.append(("", "d", 0, st.st_mtime_ns))
            for p in sorted(root.rglob("*")):
                try:
                    st = p.lstat()
                except OSError:
                    continue
                kind = "l" if p.is_symlink() else ("d" if p.is_dir() else "f")
                entries.append((p.relative_to(root).as_posix(), kind, st.st_size, st.st_mtime_ns))
        snap[str(root)] = {"exists": True, "entries": entries}
    return snap


def diff_sentinel(before, after):
    changes = []
    roots = [r for r in sorted(set(before) | set(after)) if not r.startswith("__")]
    before_pids = set(before.get("__external_prod_pids__", []))
    after_pids = set(after.get("__external_prod_pids__", []))
    shared_external = before_pids | after_pids
    for root in roots:
        b = before.get(root)
        a = after.get(root)
        if b == a:
            continue
        if b is None or a is None:
            changes.append(f"{root}: added/removed")
            continue
        if b.get("exists") != a.get("exists"):
            changes.append(f"{root}: exists {b.get('exists')}->{a.get('exists')}")
            continue
        if not b.get("exists"):
            continue
        be = {x[0]: x[1:] for x in b.get("entries", [])}
        ae = {x[0]: x[1:] for x in a.get("entries", [])}
        added = sorted(set(ae) - set(be))
        removed = sorted(set(be) - set(ae))
        modified = sorted(k for k in set(be) & set(ae) if be[k] != ae[k])
        if added or removed or modified:
            changes.append(f"{root}: +{len(added)} -{len(removed)} ~{len(modified)}")
    if shared_external and changes:
        runtime_markers = (
            f"/Library/WebKit/{PROD_ID}",
            f"/Library/Caches/{PROD_ID}",
            f"/Library/Preferences/{PROD_ID}.plist",
            f"/Library/HTTPStorages/{PROD_ID}",
            f"/Library/Saved Application State/{PROD_ID}.savedState",
        )
        # These runtime locations are written by the externally running
        # production app itself; keep DB/AppSupport and all test-ID paths strict.
        changes = [c for c in changes if not any(m in c for m in runtime_markers)]
    return changes


def clean_test_artifacts(home: Path):
    """Delete ONLY this acceptance build's isolated bundle-id artifacts."""
    if (
        TEST_ID == PROD_ID
        or not TEST_ID.startswith("com.mengmian.agentgate.cleanup-r")
        or not TEST_ID.endswith("-acceptance")
    ):
        raise RuntimeError(f"refusing to clean non-test artifacts for {TEST_ID}")
    removed = []
    for p in test_artifact_paths(home):
        if p.exists() or p.is_symlink():
            if p.is_symlink() or p.is_file():
                p.unlink()
            else:
                import shutil
                shutil.rmtree(p, ignore_errors=True)
            removed.append(str(p))
    return removed


def app_data_dir(home: Path) -> Path:
    return home / "Library/Application Support" / TEST_ID


def launch(home=None, wait_ready=True, timeout=45):
    e.assert_test_isolation()
    env = dict(os.environ)
    if home is not None:
        env["HOME"] = str(home)
    env["TMPDIR"] = str(e.LAB / "lab/tmp")
    (e.LAB / "lab/tmp").mkdir(parents=True, exist_ok=True)
    logf = open(e.EVID / "app.log", "a")
    proc = subprocess.Popen(
        [str(e.BIN)],
        env=env,
        stdout=logf,
        stderr=subprocess.STDOUT,
        cwd=str(e.ROOT),
        start_new_session=True,
    )
    e.PID_FILE.write_text(str(proc.pid))
    if wait_ready:
        wait_app_ready(proc.pid, timeout)
    return proc.pid


def wait_app_ready(pid, timeout=45):
    end = time.time() + timeout
    while time.time() < end:
        try:
            els = u.parse_dump(pid, 8, timeout=15)
            if any(
                (x.get("title") or "") in ("清理中心", "Cleanup Center") and x["role"] == "AXLink"
                for x in els
            ):
                return True
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.2)
    raise RuntimeError("app did not become ready")


def stop(timeout=6):
    try:
        pid = e.current_pid()
        os.kill(pid, signal.SIGTERM)
        end = time.time() + timeout
        while time.time() < end:
            try:
                os.kill(pid, 0)
            except OSError:
                return True
            time.sleep(0.2)
        os.kill(pid, signal.SIGKILL)
        return True
    except Exception:  # noqa: BLE001
        return False


def ensure_focus(pid=None, timeout=8):
    pid = pid or e.pid()
    deadline = time.time() + timeout
    for _ in range(3):
        try:
            u.activate(pid)
            u.focuswin(pid)
        except Exception:  # noqa: BLE001
            pass
        while time.time() < deadline:
            if u.front().startswith(f"frontmost pid={pid} "):
                return True
            time.sleep(0.2)
    return False


def write_scope(db_path: Path, scope: dict):
    """Seed scan_scope setting directly in the isolated test DB (pre-launch)."""
    import sqlite3

    con = sqlite3.connect(str(db_path), timeout=5)
    try:
        raw = json.dumps(scope, ensure_ascii=False)
        con.execute(
            "INSERT INTO cleanup_settings(key, value, updated_at) VALUES('scan_scope', ?, '2026-01-01T00:00:00Z') "
            "ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            (raw,),
        )
        con.commit()
    finally:
        con.close()


def make_scope_fixture(root: Path):
    """Deterministic lab fixture: large files, duplicates, excluded dir,
    unreadable dir, symlink escape target outside root."""
    root.mkdir(parents=True, exist_ok=True)
    outside = root.parent / "outside-sentinel.bin"
    outside.write_bytes(b"OUTSIDE_SENTINEL_" * 4096)
    out_hash = hashlib.sha256(outside.read_bytes()).hexdigest()

    def write(p: Path, data: bytes):
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)

    def pat(n: int, seed: int) -> bytes:
        return bytes(((i * 31 + seed) & 0xFF) for i in range(n))

    write(root / "media/alpha-movie.mp4", pat(2_200_000, 1))
    write(root / "media/beta-video.mp4", pat(1_300_000, 2))
    write(root / "media/small.bin", pat(400_000, 3))
    write(root / "docs/report.pdf", pat(1_100_000, 4))
    # duplicate group: three identical 1.5 MiB copies
    dup = pat(1_500_000, 9)
    write(root / "dup1/original.dat", dup)
    write(root / "dup2/renamed.dat", dup)
    write(root / "dup3/copy.dat", dup)
    # Same size >=1 MiB and identical head/tail/mid-sampling regions, differing
    # only inside the middle: quick fingerprint matches, full SHA-256 must not.
    same_a = bytearray(pat(1_100_000, 11))
    same_b = bytearray(same_a)
    for i in range(10_000, 10_128):
        same_b[i] ^= 0xFF
    write(root / "diff1/same-size.bin", bytes(same_a))
    write(root / "diff2/same-size.bin", bytes(same_b))
    # nested / hidden / package internals
    write(root / "node_modules/pkg/large.js", pat(1_200_000, 21))
    write(root / "App.app/Contents/data.bin", pat(1_200_000, 22))
    write(root / "excluded-dir/huge.bin", pat(1_400_000, 23))
    write(root / "excluded-file.bin", pat(700_000, 24))
    write(root / "unreadable/secret.bin", pat(600_000, 25))
    write(root / "normal/ok.bin", pat(500_000, 26))
    # symlink escaping root
    os.symlink(outside, root / "escape-link.bin")
    # unreadable dir (ignore errors if permissions cannot be removed)
    os.chmod(root / "unreadable", 0)
    return {"outside_hash": out_hash, "outside": outside, "root": root}


def restore_fixture_perms(root: Path):
    for p in [root / "unreadable"]:
        if p.exists():
            try:
                os.chmod(p, 0o755)
            except OSError:
                pass
