#!/usr/bin/env python3
"""F02 cold-start matrix for MeshVia (real dual-Mac).

Restarts the MeshVia app on the company Mac, the home Mac, or both, then reads
each end's content-free `session-diag.log` until a session is established.

The home Mac is reached over Tailscale with the MeshVia-managed SSH key, so the
harness keeps working while the MeshVia app itself is down. No terminal
content, commands or file data are recorded; only session state fields.

Usage:
  python3 scripts/f02-cold-start.py --mode company --trials 10 --deadline 180 \
      --out docs/roadmap/network-final-closure-evidence/f02-cold-start/pilot

Outputs (all under --out):
  trials.jsonl          one summary object per trial (append-only)
  trial-<n>-<side>.jsonl  raw session_state rows observed for that trial
"""

import argparse
import json
import os
import subprocess
import time
from datetime import datetime, timezone

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
COMPANY_APP = os.path.join(
    REPO,
    "apps/client/src-tauri/target/release/bundle/macos/MeshVia.app",
)
HOME_APP = (
    "/Users/mengmian/Develop/app/dengmengmian/MeshVia/apps/client/"
    "src-tauri/target/release/bundle/macos/MeshVia.app"
)
COMPANY_DIAG = os.path.expanduser(
    "~/Library/Application Support/MeshVia/desktop/session-diag.log"
)
HOME_DIAG = '"$HOME/Library/Application Support/MeshVia/desktop/session-diag.log"'
HOME_TARGET = "mengmian@100.122.109.61"
HOME_KEY = os.path.expanduser(
    "~/Library/Application Support/MeshVia/desktop/ssh/id_ed25519_b6ef8685c1c05ae6"
)
HOME_KNOWN_HOSTS = "/tmp/mv_ts_known_hosts"

SSH_OPTS = [
    "-i",
    HOME_KEY,
    "-o",
    "BatchMode=yes",
    "-o",
    "IdentitiesOnly=yes",
    "-o",
    f"UserKnownHostsFile={HOME_KNOWN_HOSTS}",
    "-o",
    "StrictHostKeyChecking=accept-new",
    "-o",
    "ServerAliveInterval=10",
    "-o",
    "ControlMaster=auto",
    "-o",
    "ControlPath=/tmp/mv-f02-ssh-control",
    "-o",
    "ControlPersist=300",
    "-o",
    "ConnectTimeout=10",
]
def run(cmd, timeout=30):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        return subprocess.CompletedProcess(cmd, 124, "", f"timeout: {error}")


def ssh(command, timeout=30):
    return run(["ssh", *SSH_OPTS, HOME_TARGET, command], timeout=timeout)


def ping_overlay(dest, remote=False):
    """ICMP through the MeshVia overlay; proves the data path, not just status."""
    if remote:
        result = ssh(
            f"ping -c 3 -t 5 {dest} >/dev/null 2>&1 && echo PING_OK || echo PING_FAIL",
            timeout=30,
        )
        return "PING_OK" in result.stdout
    result = run(["ping", "-c", "3", "-t", "5", dest], timeout=30)
    return result.returncode == 0


def pids(pattern="meshvia[-]client"):
    result = run(["pgrep", "-f", pattern])
    if result.returncode != 0:
        return set()
    return {line.strip() for line in result.stdout.splitlines() if line.strip()}


def wait_pids_gone(old, timeout=15):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if not (pids() & old):
            return True
        time.sleep(0.2)
    return False


def wait_for_new_pids(old, timeout=8):
    deadline = time.time() + timeout
    while time.time() < deadline:
        new = pids() - old
        if new:
            return new
        time.sleep(0.25)
    return set()


def restart_company():
    """Kill and relaunch the company app; return the new PID set.

    macOS can drop an immediate reopen while the old instance is still
    unregistering, so launch is retried and validated by PID identity rather
    than a bare pgrep hit.
    """
    old = pids()
    run(["pkill", "-f", "meshvia[-]client"])
    if not wait_pids_gone(old):
        return set()
    # A dying process can still write one last diagnostic row after the new
    # process truncates the file, leaving a stale row at a large file offset.
    # Unlink the old inode so the new run starts from a clean file.
    try:
        os.remove(COMPANY_DIAG)
    except FileNotFoundError:
        pass
    for _ in range(3):
        subprocess.Popen(
            ["open", COMPANY_APP],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        new = wait_for_new_pids(old, timeout=8)
        if new:
            return new
    return set()


def home_pids():
    result = ssh("pgrep -f 'meshvia[-]client' || true", timeout=20)
    return {line.strip() for line in result.stdout.splitlines() if line.strip()}


def restart_home():
    """Kill and relaunch the home app; return the new PID set."""
    old = home_pids()
    script = f"""pkill -f 'meshvia[-]client' || true
i=0
while pgrep -f 'meshvia[-]client' >/dev/null && [ "$i" -lt 75 ]; do i=$((i+1)); sleep 0.2; done
rm -f "$HOME/Library/Application Support/MeshVia/desktop/session-diag.log"
for attempt in 1 2 3; do
  open "{HOME_APP}"
  j=0
  while [ "$j" -lt 28 ]; do
    if pgrep -f 'meshvia[-]client' >/dev/null; then break 2; fi
    j=$((j+1)); sleep 0.25
  done
done
pgrep -f 'meshvia[-]client' || true"""
    result = ssh(script, timeout=70)
    new = {line.strip() for line in result.stdout.splitlines() if line.strip()}
    return new - old


def wait_new_diag(read_fn, timeout=25):
    """Wait until the diag is clearly a restarted run.

    The old file also starts with t_ms≈0, so only a last row within 30s proves
    the file was truncated by the new process. The matrix restarts apps that
    have been up for minutes, so an old file's last row is well above 30s.
    """
    deadline = time.time() + timeout
    while time.time() < deadline:
        rows = parse_rows(read_fn())
        if rows:
            first = int(rows[0].get("t_ms", 10**9))
            last = int(rows[-1].get("t_ms", 10**9))
            if first <= 5_000 and last <= 30_000:
                return True
        time.sleep(0.25)
    return False


def read_company_diag():
    try:
        with open(COMPANY_DIAG, "r", encoding="utf-8", errors="replace") as handle:
            return handle.read()
    except FileNotFoundError:
        return ""


def read_home_diag():
    result = ssh(f"cat {HOME_DIAG} 2>/dev/null", timeout=20)
    return result.stdout


def parse_rows(raw):
    rows = []
    for line in raw.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue
        if row.get("event") == "session_state":
            rows.append(row)
    return rows


def new_rows(rows, seen):
    """Rows not present in the previous sample (diag files are append-only)."""
    fresh = []
    for row in rows:
        key = json.dumps(row, sort_keys=True)
        if key not in seen:
            seen.add(key)
            fresh.append(row)
    return fresh


def summarize(rows, connected_wall=None, direct_wall=None, connected_row=None, direct_row=None):
    """First connected / first direct record, plus counters and errors."""
    if connected_row is None:
        connected_row = next((r for r in rows if r.get("state") == "connected"), None)
    if direct_row is None:
        direct_row = next((r for r in rows if r.get("path") == "direct"), None)
    connected = connected_row
    direct = direct_row
    errors = []
    for row in rows:
        error = row.get("error")
        if error and error not in errors:
            errors.append(error)
    last = rows[-1] if rows else {}
    return {
        "connected": connected is not None,
        "connected_t_ms": connected.get("t_ms") if connected else None,
        "connected_wall_s": (
            round(connected_wall, 2) if connected_wall is not None else None
        ),
        "first_path": connected.get("path") if connected else None,
        "direct": direct is not None,
        "direct_t_ms": direct.get("t_ms") if direct else None,
        "direct_wall_s": round(direct_wall, 2) if direct_wall is not None else None,
        "errors": errors,
        "last_state": last.get("state"),
        "last_health": last.get("health"),
        "last_path": last.get("path"),
        "path_switches": last.get("path_switches"),
        "direct_probes": last.get("direct_probes"),
        "rekeys_completed": last.get("rekeys_completed"),
        "rekey_failures": last.get("rekey_failures"),
        "keepalive_timeouts": last.get("keepalive_timeouts"),
        "session_id": last.get("session_id"),
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--mode", choices=["company", "home", "both"], required=True)
    parser.add_argument("--trials", type=int, default=1)
    parser.add_argument("--deadline", type=int, default=180)
    parser.add_argument("--out", required=True)
    parser.add_argument("--cooldown", type=int, default=15)
    parser.add_argument("--observe", type=int, default=0, help="seconds to keep observing after both sides connect")
    parser.add_argument("--peer-v4", default="10.213.77.193")
    parser.add_argument("--local-v4", default="10.213.77.237")
    parser.add_argument(
        "--home-alias",
        default="",
        help=(
            "reach the home side through this ~/.ssh/config alias instead of the "
            "Tailscale address/key (for example dengmengmian.meshvia)"
        ),
    )
    parser.add_argument(
        "--allow-overlay-restart",
        action="store_true",
        help=(
            "allow restarting the home app while the home is only reachable over "
            "the MeshVia overlay; this tears down the management path"
        ),
    )
    args = parser.parse_args()

    if args.home_alias:
        if args.mode in ("home", "both") and not args.allow_overlay_restart:
            parser.error(
                "--home-alias cannot restart the home app safely: the overlay "
                "management path disappears with it. Use mode company, or pass "
                "--allow-overlay-restart only when another recovery path exists."
            )
        global SSH_OPTS, HOME_TARGET
        SSH_OPTS = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=20"]
        HOME_TARGET = args.home_alias

    os.makedirs(args.out, exist_ok=True)
    summary_path = os.path.join(args.out, "trials.jsonl")

    for index in range(1, args.trials + 1):
        trial = {
            "trial": index,
            "mode": args.mode,
            "started_at": datetime.now(timezone.utc).isoformat(),
        }
        t0_wall = time.time()
        needs_company = args.mode in ("company", "both")
        needs_home = args.mode in ("home", "both")
        # Baseline rows let a surviving side's pre-restart "connected" row be
        # ignored; only a connected state reached after a non-connected state
        # that appears after the restart counts as recovery.
        company_baseline_raw = read_company_diag()
        home_baseline_raw = read_home_diag()
        # A survivor's rows are sliced from its baseline line count. A failed
        # SSH read returns an empty string, which would silently make the whole
        # pre-trial history part of this trial (and could credit an old session
        # as the recovery). Retry before doing anything destructive; if the
        # survivor is genuinely unreadable, record it and do not restart.
        baseline_missing = False
        for side, needed, read_fn in (
            ("company", needs_company, read_company_diag),
            ("home", needs_home, read_home_diag),
        ):
            if needed:
                continue
            raw = company_baseline_raw if side == "company" else home_baseline_raw
            for _ in range(3):
                if raw.strip():
                    break
                time.sleep(1)
                raw = read_fn()
            if side == "company":
                company_baseline_raw = raw
            else:
                home_baseline_raw = raw
            if not raw.strip():
                trial["outcome"] = "baseline_unavailable"
                trial["baseline_side"] = side
                trial["elapsed_s"] = round(time.time() - t0_wall, 2)
                with open(summary_path, "a", encoding="utf-8") as handle:
                    handle.write(json.dumps(trial, sort_keys=True) + "\n")
                print(json.dumps(trial, sort_keys=True))
                time.sleep(args.cooldown)
                baseline_missing = True
                break
        else:
            company_baseline_rows = parse_rows(company_baseline_raw)
            home_baseline_rows = parse_rows(home_baseline_raw)
            company_baseline_lines = len(company_baseline_raw.splitlines())
            home_baseline_lines = len(home_baseline_raw.splitlines())
            trial["baseline_lines"] = {
                "company": company_baseline_lines,
                "home": home_baseline_lines,
            }
            company_baseline = {
                json.dumps(row, sort_keys=True) for row in company_baseline_rows
            }
            home_baseline = {
                json.dumps(row, sort_keys=True) for row in home_baseline_rows
            }
            company_new = set()
            home_new = set()
            if needs_company:
                company_new = restart_company()
            if needs_home:
                home_new = restart_home()
            trial["restart_confirmed"] = {
                "company": bool(company_new) if needs_company else None,
                "home": bool(home_new) if needs_home else None,
            }
            if (needs_company and not company_new) or (needs_home and not home_new):
                trial["outcome"] = "restart_failed"
                trial["elapsed_s"] = round(time.time() - t0_wall, 2)
                with open(summary_path, "a", encoding="utf-8") as handle:
                    handle.write(json.dumps(trial, sort_keys=True) + "\n")
                print(json.dumps(trial, sort_keys=True))
                time.sleep(args.cooldown)
                continue
        if baseline_missing:
            continue
        # A restarted app truncates its diag at service open. Wait until the
        # visible file is clearly the new run, or the trial would read the old
        # process's final rows (the pilot caught exactly that race).
        stale = False
        if needs_company and not wait_new_diag(read_company_diag):
            stale = True
        if needs_home and not wait_new_diag(read_home_diag):
            stale = True
        if stale:
            trial["outcome"] = "stale_diag"
            trial["elapsed_s"] = round(time.time() - t0_wall, 2)
            with open(summary_path, "a", encoding="utf-8") as handle:
                handle.write(json.dumps(trial, sort_keys=True) + "\n")
            print(json.dumps(trial, sort_keys=True))
            time.sleep(args.cooldown)
            continue

        company_seen = set(company_baseline)
        home_seen = set(home_baseline)
        company_rows = []
        home_rows = []
        company_prev_state = (
            None
            if needs_company
            else (
                company_baseline_rows[-1].get("state")
                if company_baseline_rows
                else None
            )
        )
        home_prev_state = (
            None
            if needs_home
            else (
                home_baseline_rows[-1].get("state") if home_baseline_rows else None
            )
        )
        company_prev_health = (
            None
            if needs_company
            else (
                company_baseline_rows[-1].get("health")
                if company_baseline_rows
                else None
            )
        )
        home_prev_health = (
            None
            if needs_home
            else (
                home_baseline_rows[-1].get("health") if home_baseline_rows else None
            )
        )
        company_prev_session = (
            None
            if needs_company
            else (
                company_baseline_rows[-1].get("session_id")
                if company_baseline_rows
                else None
            )
        )
        home_prev_session = (
            None
            if needs_home
            else (
                home_baseline_rows[-1].get("session_id")
                if home_baseline_rows
                else None
            )
        )
        company_connected_wall = None
        home_connected_wall = None
        company_direct_wall = None
        home_direct_wall = None
        company_connected_row = None
        home_connected_row = None
        company_direct_row = None
        home_direct_row = None
        established = False
        observe_deadline = None
        deadline = time.time() + args.deadline
        while time.time() < deadline:
            now = time.time()
            fresh_company = new_rows(parse_rows(read_company_diag()), company_seen)
            fresh_home = new_rows(parse_rows(read_home_diag()), home_seen)
            company_rows.extend(fresh_company)
            home_rows.extend(fresh_home)
            for row in fresh_company:
                state = row.get("state")
                health = row.get("health")
                session = row.get("session_id")
                recovered = state == "connected" and company_prev_state != "connected"
                if not recovered and state == "connected" and health == "connected_healthy":
                    recovered = company_prev_health in (
                        "reconnecting",
                        "keepalive_recovering",
                        "degraded",
                    )
                if not recovered and state == "connected" and session is not None:
                    # A surviving responder can accept a replacement while it
                    # still reports connected_healthy. The bridge status carries
                    # a new Noise session id, so the replacement is visible even
                    # when state/health never leave the healthy values.
                    recovered = (
                        company_prev_session is not None
                        and session != company_prev_session
                    )
                if recovered and company_connected_wall is None:
                    company_connected_wall = now - t0_wall
                    company_connected_row = row
                company_prev_state = state
                company_prev_health = health
                company_prev_session = session
                if (
                    company_connected_wall is not None
                    and row.get("path") == "direct"
                    and company_direct_wall is None
                ):
                    company_direct_wall = now - t0_wall
                    company_direct_row = row
            for row in fresh_home:
                state = row.get("state")
                health = row.get("health")
                session = row.get("session_id")
                recovered = state == "connected" and home_prev_state != "connected"
                if not recovered and state == "connected" and health == "connected_healthy":
                    recovered = home_prev_health in (
                        "reconnecting",
                        "keepalive_recovering",
                        "degraded",
                    )
                if not recovered and state == "connected" and session is not None:
                    recovered = (
                        home_prev_session is not None
                        and session != home_prev_session
                    )
                if recovered and home_connected_wall is None:
                    home_connected_wall = now - t0_wall
                    home_connected_row = row
                home_prev_state = state
                home_prev_health = health
                home_prev_session = session
                if (
                    home_connected_wall is not None
                    and row.get("path") == "direct"
                    and home_direct_wall is None
                ):
                    home_direct_wall = now - t0_wall
                    home_direct_row = row
            if company_connected_wall is not None and home_connected_wall is not None:
                if not established:
                    established = True
                    observe_deadline = time.time() + args.observe
                if args.observe <= 0 or time.time() >= observe_deadline:
                    break
            time.sleep(1.0)

        # A cooldown lets the previous session's grace/cleanup finish before
        # the next trial, so trials do not contaminate each other.
        time.sleep(args.cooldown)
        company_rows.extend(new_rows(parse_rows(read_company_diag()), company_seen))
        home_rows.extend(new_rows(parse_rows(read_home_diag()), home_seen))

        trial["outcome"] = "connected_both" if established else "timeout"
        trial["elapsed_s"] = round(time.time() - t0_wall, 2)
        trial["company"] = summarize(
            company_rows,
            company_connected_wall,
            company_direct_wall,
            company_connected_row,
            company_direct_row,
        )
        trial["home"] = summarize(
            home_rows,
            home_connected_wall,
            home_direct_wall,
            home_connected_row,
            home_direct_row,
        )
        trial["observe_s"] = args.observe
        trial["both_direct_after_connect"] = bool(
            trial["company"].get("direct") and trial["home"].get("direct")
        )
        if established:
            trial["overlay_ping_company_to_home"] = ping_overlay(args.peer_v4)
            trial["overlay_ping_home_to_company"] = ping_overlay(
                args.local_v4, remote=True
            )
        else:
            trial["overlay_ping_company_to_home"] = False
            trial["overlay_ping_home_to_company"] = False

        with open(summary_path, "a", encoding="utf-8") as handle:
            handle.write(json.dumps(trial, sort_keys=True) + "\n")
        for side, rows in (("company", company_rows), ("home", home_rows)):
            path = os.path.join(args.out, f"trial-{index}-{side}.jsonl")
            with open(path, "w", encoding="utf-8") as handle:
                for row in rows:
                    handle.write(json.dumps(row, sort_keys=True) + "\n")
        # Keep every typed diagnostic event, not only session_state rows:
        # establishment stages and replacement gates explain where a slow
        # recovery spent its time. A restarted side truncated its file, so the
        # whole file is this trial; a survivor only appends, so slice from the
        # baseline line count.
        for side, read_fn, restarted, baseline_lines in (
            ("company", read_company_diag, needs_company, company_baseline_lines),
            ("home", read_home_diag, needs_home, home_baseline_lines),
        ):
            raw_lines = read_fn().splitlines()
            if not restarted:
                raw_lines = raw_lines[baseline_lines:]
            path = os.path.join(args.out, f"trial-{index}-{side}-diag.jsonl")
            with open(path, "w", encoding="utf-8") as handle:
                for row in raw_lines:
                    handle.write(row + "\n")
        print(json.dumps(trial, sort_keys=True))


if __name__ == "__main__":
    main()
