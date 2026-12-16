#!/usr/bin/env python3
"""Launch the candidate DMG-installed app in an isolated HOME and verify restart recovery.

Never writes /Applications and never touches the user's real MuxLayer data dir
(verified by recording the real app-data DB stat before/after).
"""
import argparse
import datetime
import plistlib
import json
import os
import pathlib
import pwd
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
IDENTIFIER = "com.mengmian.agentgate"
REAL_HOME = pathlib.Path(pwd.getpwuid(os.getuid()).pw_dir)
REAL_LEFTOVERS = [REAL_HOME / "Library" / name / IDENTIFIER for name in ("WebKit", "Caches", "HTTPStorages")]


def real_db_stat():
    path = pathlib.Path.home() / "Library/Application Support" / IDENTIFIER / "agentgate.db"
    if not path.exists():
        return None
    st = path.stat()
    return {"mtime_ns": st.st_mtime_ns, "size": st.st_size}


def free_port():
    import socket
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def start_app(exe, env, log_path):
    log = open(log_path, "a")
    # WebKit 按系统账户而不是 $HOME 找缓存目录，只改 HOME 会在真实的 ~/Library 里留下目录。
    # 用系统沙箱禁止写真实 HOME，做到真正隔离。
    profile = f'(version 1)(allow default)(deny file-write* (subpath "{REAL_HOME}"))'
    command = ["/usr/bin/sandbox-exec", "-p", profile, str(exe)]
    proc = subprocess.Popen(command, env=env, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    return proc


def stop_app(proc):
    if proc and proc.poll() is None:
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dmg", required=True)
    parser.add_argument("--out", default=str(ROOT / "docs/evidence/final-closure-20261215/installed-app.json"))
    parser.add_argument("--screenshot", default="")
    args = parser.parse_args()

    dmg = pathlib.Path(args.dmg).resolve()
    if not dmg.exists():
        print(f"dmg not found: {dmg}", file=sys.stderr)
        return 2
    before_real = real_db_stat()
    leftovers_before = [path.exists() for path in REAL_LEFTOVERS]
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="muxlayer-installed-"))
    mount = tmp / "mnt"
    install = tmp / "install"
    home = tmp / "home"
    db_env = tmp / "db"
    for p in (mount, install, home, db_env):
        p.mkdir(parents=True, exist_ok=True)
    evidence = {
        "date": datetime.date.today().isoformat(),
        "dmg": str(dmg),
        "dmg_size": dmg.stat().st_size,
        "isolated_temp": str(tmp),
        "real_data_db_before": before_real,
    }
    try:
        subprocess.run(
            ["hdiutil", "attach", "-nobrowse", "-readonly", "-mountpoint", str(mount), str(dmg)],
            check=True, capture_output=True, text=True, timeout=120,
        )
        src_app = mount / "MuxLayer.app"
        if not src_app.exists():
            apps = list(mount.glob("*.app"))
            if not apps:
                raise RuntimeError("no .app in dmg")
            src_app = apps[0]
        shutil.copytree(src_app, install / "MuxLayer.app", symlinks=True)
        subprocess.run(["hdiutil", "detach", str(mount), "-force"], check=True, capture_output=True, text=True, timeout=60)

        app = install / "MuxLayer.app"
        info = app / "Contents/Info.plist"
        name = plistlib.loads(info.read_bytes())["CFBundleExecutable"]
        if not name or pathlib.Path(name).name != name:
            raise ValueError("invalid CFBundleExecutable")
        exe = app / "Contents/MacOS" / name
        evidence["installed_app"] = str(app)
        evidence["executable"] = str(exe)
        evidence["executable_exists"] = exe.exists()
        evidence["bundled_cli_exists"] = (app / "Contents/MacOS/agentgate-serve").exists()
        evidence["info_plist_exists"] = info.exists()
        if not exe.exists():
            raise RuntimeError("installed app executable missing")

        env = os.environ.copy()
        for k in ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY", "HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"]:
            env.pop(k, None)
        env.update({
            "HOME": str(home),
            "MUXLAYER_DB_PATH": str(db_env),
            "AGENTGATE_DB_PATH": str(db_env),
            "MUXLAYER_TOKEN": "ag_local_installed_test_1234567890abcdef",
            "AGENTGATE_TOKEN": "ag_local_installed_test_1234567890abcdef",
            "NO_PROXY": "127.0.0.1,localhost",
            "no_proxy": "127.0.0.1,localhost",
        })

        proc = start_app(exe, env, tmp / "app-first.log")
        app_data = home / "Library/Application Support" / IDENTIFIER
        db_file = app_data / "agentgate.db"
        deadline = time.time() + 30
        while time.time() < deadline and not db_file.exists() and proc.poll() is None:
            time.sleep(0.25)
        evidence["first_launch"] = {
            "pid": proc.pid,
            "alive": proc.poll() is None,
            "app_data_db_created": db_file.exists(),
            "app_data_path": str(db_file),
            "logout": proc.poll(),
        }
        if not db_file.exists():
            evidence["first_launch_log"] = (tmp / "app-first.log").read_text(errors="replace")[-1000:]
            raise RuntimeError("app did not create isolated database")
        time.sleep(1.5)
        # Inspect DB defaults while app is starting/stopped.
        stop_app(proc)
        conn = sqlite3.connect(db_file)
        try:
            auto_compact = conn.execute("SELECT auto_compact_enabled FROM gateway_settings LIMIT 1").fetchone()
            providers_initial = conn.execute("SELECT COUNT(*) FROM providers").fetchone()[0]
            schema_version = conn.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0] if conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='schema_migrations'"
            ).fetchone() else None
        finally:
            conn.close()
        evidence["first_launch"].update({
            "auto_compact_enabled": auto_compact[0] if auto_compact else None,
            "providers_initial": providers_initial,
            "migration_version": schema_version,
        })

        # Persist one provider using the bundled CLI with the same isolated HOME.
        cli = app / "Contents/MacOS/agentgate-serve"
        if cli.exists():
            cenv = env.copy()
            cenv["MUXLAYER_PROVIDER_API_KEY"] = "installed-candidate-local-test-key"
            add = subprocess.run(
                [str(cli), "--db-path", str(app_data), "provider-add", "--type", "deepseek",
                 "--name", "Installed DeepSeek", "--base-url", "https://api.deepseek.com", "--model", "deepseek-flash"],
                env=cenv, capture_output=True, text=True, timeout=60,
            )
            evidence["provider_add_rc"] = add.returncode

        second = start_app(exe, env, tmp / "app-second.log")
        time.sleep(3)
        second_alive = second.poll() is None
        if args.screenshot and second_alive:
            shot = pathlib.Path(args.screenshot)
            shot.parent.mkdir(parents=True, exist_ok=True)
            swift = tmp / "windows.swift"
            swift.write_text("""import CoreGraphics
import Foundation
let target = Int(CommandLine.arguments[1]) ?? -1
if let infos = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] {
  for w in infos {
    let pid = w[kCGWindowOwnerPID as String] as? Int ?? 0
    let layer = w[kCGWindowLayer as String] as? Int ?? 0
    let num = w[kCGWindowNumber as String] as? Int ?? 0
    if pid == target && layer == 0 { print(num); break }
  }
}
""")
            wid = subprocess.run(["swift", str(swift), str(second.pid)], capture_output=True, text=True, timeout=120).stdout.strip()
            if wid:
                r = subprocess.run(["screencapture", "-x", "-l", wid, str(shot)], capture_output=True, text=True, timeout=30)
                evidence["screenshot"] = {"path": str(shot.relative_to(ROOT)) if shot.is_relative_to(ROOT) else str(shot), "window_id": wid, "captured": r.returncode == 0 and shot.exists()}
            else:
                evidence["screenshot"] = {"captured": False, "reason": "no window id"}
        stop_app(second)
        conn = sqlite3.connect(db_file)
        try:
            names = [r[0] for r in conn.execute("SELECT name FROM providers").fetchall()]
            auto_compact_after = conn.execute("SELECT auto_compact_enabled FROM gateway_settings LIMIT 1").fetchone()
        finally:
            conn.close()
        evidence["restart"] = {
            "pid": second.pid,
            "alive_after_3s": second_alive,
            "providers_after_restart": names,
            "provider_persisted": "Installed DeepSeek" in names,
            "auto_compact_enabled_after_restart": auto_compact_after[0] if auto_compact_after else None,
        }
        evidence["isolated"] = {
            "home_used": str(home),
            "real_data_db_after": real_db_stat(),
            "real_data_db_unchanged": before_real == real_db_stat(),
            "app_created_under_isolated_home": db_file.exists(),
            "real_home_left_clean": leftovers_before == [path.exists() for path in REAL_LEFTOVERS],
        }
        evidence["status"] = "PASS" if (
            evidence["first_launch"]["alive"]
            and evidence["restart"]["alive_after_3s"]
            and evidence["restart"]["provider_persisted"]
            and evidence["isolated"]["real_data_db_unchanged"]
            and evidence["isolated"]["real_home_left_clean"]
        ) else "FAIL"
    except Exception as exc:
        evidence["error"] = f"{type(exc).__name__}: {str(exc)[:400]}"
        evidence["status"] = "BLOCKED"
    finally:
        out = pathlib.Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps(evidence, ensure_ascii=False, indent=2) + "\n")
        # Keep temp dir path? cleanup only after evidence; remove to avoid residual app data.
        shutil.rmtree(tmp, ignore_errors=True)
        print(json.dumps(evidence, ensure_ascii=False, indent=2))
    return 0 if evidence.get("status") == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
