#!/usr/bin/env python3
"""Controlled relay-ticket fault injection for MeshVia P1.

Runs one short session (Mac admin initiator, qd_dev responder, no TUN) and
applies timed faults:

  relay-restart     restart the active relay (UDP on mafan or WSS on qd_dev)
  controller-short  stop the Mac controller for 20 s (inside the 30 s lease)
  controller-long   stop it for 45 s (lease expiry must fail closed with 4118)
  revoke            revoke the qd_dev member (4103 on both sides)

The topology, identities and controller are the same as scripts/p1-ticket-soak.py.
This harness must run after the 60-minute soak, because it restarts the
controller and the relay.
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

SSH = ["ssh", "-o", "BatchMode=yes", "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=10"]
TUNNEL_SSH = [
    "ssh", "-N", "-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes",
    "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3",
]
TUNNELS = {}
REMOTE_ROOT = "/tmp/mv-ticket-closeout"
CONTROLLER_URL_REMOTE = "http://127.0.0.1:29641"
CONTROLLER_URL_LOCAL = "http://127.0.0.1:19641"
CONTROLLER_PID = REMOTE_ROOT + "/controller.pid"
MAFAN_RELAY_UNIT = "meshvia-relay-udp"
QDDEV_RELAY_UNIT = "meshvia-relay-fault-wss"
MAC_STATE = REMOTE_ROOT + "/identities/admin"
QD_STATE = REMOTE_ROOT + "/identities/qddev"
MAC_PROFILE = "admin"
QD_PROFILE = "qddev"


def run(args, check=True, timeout=120):
    result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            text=True, timeout=timeout)
    if check and result.returncode != 0:
        raise RuntimeError("command failed (%s): %s\n%s\n%s"
                           % (result.returncode, " ".join(args),
                              result.stdout, result.stderr))
    return result


def ssh(host, script, check=True, timeout=120):
    return run(SSH + [host, script], check=check, timeout=timeout)


CONTROLLER_TUNNEL_SPECS = (
    ("mafan-controller", TUNNEL_SSH + ["-R", "29641:127.0.0.1:19641", "mafan"]),
    ("qddev-controller", TUNNEL_SSH + ["-R", "29641:127.0.0.1:19641", "qd_dev"]),
)
CONTROLLER_TUNNEL_HOSTS = ("mafan", "qd_dev")
RELAY_ADMIN_TUNNEL = (
    "qddev-relay-admin",
    TUNNEL_SSH + ["-L", "29644:127.0.0.1:19644", "qd_dev"],
)


def open_tunnel(name, command):
    log = open("%s/logs/tunnel-fault-%s.log" % (REMOTE_ROOT, name), "ab")
    TUNNELS[name] = subprocess.Popen(command, stdout=log, stderr=log)


def check_controller_tunnels():
    for host in ("mafan", "qd_dev"):
        for attempt in range(5):
            result = ssh(host, "curl -s --max-time 3 http://127.0.0.1:29641/p1/controller",
                         check=False)
            if '"protocol"' in result.stdout:
                break
            if attempt == 4:
                raise RuntimeError("controller tunnel to %s is not usable" % host)
            time.sleep(1)


def start_tunnels():
    # Old multiplexing masters can keep a reverse-forward or local-forward
    # listener alive after a previous harness. Close them before opening the
    # fresh forwards used for this run.
    for host in CONTROLLER_TUNNEL_HOSTS:
        run(SSH + ["-O", "exit", host], check=False)
    for name, command in CONTROLLER_TUNNEL_SPECS + (RELAY_ADMIN_TUNNEL,):
        open_tunnel(name, command)
    time.sleep(2)
    check_controller_tunnels()


def stop_tunnels():
    for process in TUNNELS.values():
        process.terminate()
    for process in TUNNELS.values():
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()


def drop_controller_tunnels():
    """Make the Controller unreachable from the remote node. The SSH client
    processes are terminated first, then the remote sshd process that owns the
    reverse-forward listener is killed. Terminating the client alone is not
    enough when a ControlMaster keeps the forward alive: the node would still
    reach the Controller and the test would silently not exercise an outage."""
    for name, _command in CONTROLLER_TUNNEL_SPECS:
        process = TUNNELS.pop(name, None)
        if process is None:
            continue
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
    for host in CONTROLLER_TUNNEL_HOSTS:
        kill_listener = (
            "for pid in $(ss -ltnp 2>/dev/null | grep ':29641 ' "
            "| sed -n 's/.*pid=\\([0-9]*\\).*/\\1/p' | sort -u); do "
            "kill \"$pid\" 2>/dev/null || true; done"
        )
        ssh(host, kill_listener, check=False)
    time.sleep(0.5)


def controller_port_listening(host):
    result = ssh(host, "ss -ltnp 2>/dev/null | grep -q ':29641 ' && echo yes || echo no",
                 check=False)
    return result.stdout.strip() == "yes"


def restore_controller_tunnels():
    # The remote listener was killed, which may also have torn down the
    # multiplexing master. Close any stale master before opening a fresh
    # reverse forward; otherwise the new ssh client can reuse a dead channel.
    for host in CONTROLLER_TUNNEL_HOSTS:
        run(SSH + ["-O", "exit", host], check=False)
    for name, command in CONTROLLER_TUNNEL_SPECS:
        open_tunnel(name, command)
    time.sleep(0.2)
    check_controller_tunnels()


def controller_alive():
    result = run(["curl", "-s", "--max-time", "2",
                  CONTROLLER_URL_LOCAL + "/p1/controller"], check=False)
    return result.returncode == 0 and '"protocol"' in result.stdout


def pause_controller():
    """Pause the Controller process for the 45 s long-outage gate. The process
    keeps its in-memory grants across SIGSTOP; the short gate instead cuts the
    qd_dev Controller tunnel for 20 s."""
    pid = int(Path(CONTROLLER_PID).read_text().strip())
    os.kill(pid, signal.SIGSTOP)


def resume_controller():
    pid = int(Path(CONTROLLER_PID).read_text().strip())
    os.kill(pid, signal.SIGCONT)
    deadline = time.time() + 10
    while time.time() < deadline and not controller_alive():
        time.sleep(0.2)


def remote_json(host, path, check=False):
    result = ssh(host, "cat %s 2>/dev/null" % path, check=False)
    text = result.stdout.strip()
    if not text:
        return None
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return None


def status_mac():
    p = Path(MAC_STATE) / ("%s.status.json" % MAC_PROFILE)
    try:
        return json.loads(p.read_text())
    except (OSError, json.JSONDecodeError):
        return None


def status_qd():
    return remote_json("qd_dev", "%s/%s.status.json" % (QD_STATE, QD_PROFILE))


def wait_for(condition, timeout, description):
    deadline = time.time() + timeout
    while time.time() < deadline:
        value = condition()
        if value:
            return value
        time.sleep(1)
    raise RuntimeError("timeout waiting for %s" % description)


def responder_lease_remaining_ms():
    authorization = (status_qd() or {}).get("authorization") or {}
    return authorization.get("lease_remaining_ms") or 0


def wait_for_fresh_lease(minimum_ms=25500, timeout=60):
    """Start the 20 s short outage just after the remote node refreshed its
    lease, so the outage is demonstrably inside the 30 s lease instead of
    straddling its expiry boundary. The Mac initiator is co-located with the
    Controller and is not affected by the qd_dev tunnel cut, so its lease
    phase must not gate the action."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        if responder_lease_remaining_ms() >= minimum_ms:
            return
        time.sleep(0.5)
    raise RuntimeError(
        "responder lease did not refresh above %d ms before the short outage"
        % minimum_ms
    )


def node_command(mode, role, hold):
    peer = MAC_ID if role == "responder" else QD_ID
    local_state = QD_STATE if role == "responder" else MAC_STATE
    profile = QD_PROFILE if role == "responder" else MAC_PROFILE
    controller = CONTROLLER_URL_REMOTE if role == "responder" else CONTROLLER_URL_LOCAL
    binary = (REMOTE_ROOT + "/meshvia-p1-node") if role == "responder" else \
        str(Path(__file__).resolve().parent.parent / "target/release/meshvia-p1-node")
    parts = [binary, "connect"]
    if role == "responder":
        parts.append("--wait")
    if mode == "udp":
        # Force the UDP relay path; otherwise the direct attempt can race the
        # relay restart and hide the re-registration behavior under test.
        parts.append("--no-direct")
    parts += [
        "--network", NETWORK, "--peer", peer,
        "--relay-transport", mode, "--underlay", "native_udp",
        "--hold", str(hold), "--rekey-after", "5", "--revocation-poll", "1",
        "--store", "file", "--profile", profile, "--state-dir", local_state,
        "--controller", controller, "--controller-pubkey", PUBKEY,
    ]
    return parts


def start_responder(mode, hold):
    command = node_command(mode, "responder", hold)
    quoted = " ".join(command)
    ssh("qd_dev", "rm -f %s/%s.status.json" % (QD_STATE, QD_PROFILE), check=False)
    ssh("qd_dev", "systemctl reset-failed mv-fault-responder 2>/dev/null || true", check=False)
    result = ssh("qd_dev",
                 "systemd-run --unit=mv-fault-responder --collect /bin/bash -c %s"
                 % json.dumps("cd %s && exec %s >> %s/logs/fault-responder.log 2>&1"
                              % (REMOTE_ROOT, quoted, REMOTE_ROOT)), check=False)
    if "Running as unit" not in result.stdout + result.stderr:
        raise RuntimeError("responder start failed: %s %s" % (result.stdout, result.stderr))


def start_initiator(mode, hold):
    command = node_command(mode, "initiator", hold)
    log_path = REMOTE_ROOT + "/logs/fault-initiator.log"
    (Path(MAC_STATE) / ("%s.status.json" % MAC_PROFILE)).unlink(missing_ok=True)
    log = open(log_path, "ab")
    return subprocess.Popen(command, stdout=log, stderr=log)


def start_mafan_relay():
    ssh("mafan", "systemctl reset-failed %s 2>/dev/null || true" % MAFAN_RELAY_UNIT, check=False)
    command = ("cd %s && exec ./meshvia-relay --listen 0.0.0.0:19643 "
               "--health 127.0.0.1:19644 --controller-pubkey %s "
               ">> %s/logs/relay-udp.log 2>&1"
               % (REMOTE_ROOT, PUBKEY, REMOTE_ROOT))
    result = ssh("mafan", "systemd-run --unit=%s --collect /bin/bash -c %s"
                 % (MAFAN_RELAY_UNIT, json.dumps(command)), check=False)
    if "Running as unit" not in result.stdout + result.stderr:
        raise RuntimeError("mafan relay start failed: %s %s"
                           % (result.stdout, result.stderr))


def qddev_relay_active():
    result = ssh("qd_dev", "systemctl is-active meshvia-relay-final 2>/dev/null", check=False)
    if result.stdout.strip() == "active":
        return "meshvia-relay-final"
    result = ssh("qd_dev", "systemctl is-active %s 2>/dev/null" % QDDEV_RELAY_UNIT, check=False)
    if result.stdout.strip() == "active":
        return QDDEV_RELAY_UNIT
    return None


def start_qddev_relay():
    if qddev_relay_active():
        return
    ssh("qd_dev", "systemctl reset-failed %s 2>/dev/null || true" % QDDEV_RELAY_UNIT, check=False)
    command = ("cd %s && exec ./meshvia-relay --listen 127.0.0.1:19643 "
               "--health 127.0.0.1:19644 --ws-listen 127.0.0.1:19531 "
               "--controller-pubkey %s >> %s/logs/relay-wss-fault.log 2>&1"
               % (REMOTE_ROOT, PUBKEY, REMOTE_ROOT))
    result = ssh("qd_dev", "systemd-run --unit=%s --collect /bin/bash -c %s"
                 % (QDDEV_RELAY_UNIT, json.dumps(command)), check=False)
    if "Running as unit" not in result.stdout + result.stderr:
        raise RuntimeError("qddev relay start failed: %s %s"
                           % (result.stdout, result.stderr))


def restart_relay(mode):
    if mode == "udp":
        ssh("mafan", "systemctl restart %s" % MAFAN_RELAY_UNIT)
    else:
        unit = qddev_relay_active() or QDDEV_RELAY_UNIT
        ssh("qd_dev", "systemctl restart %s" % unit)
    time.sleep(2)


def revoke_qddev():
    command = [str(Path(__file__).resolve().parent.parent / "target/release/meshvia-p1-node"),
               "revoke", "--network", NETWORK, "--device", QD_ID,
               "--store", "file", "--profile", MAC_PROFILE, "--state-dir", MAC_STATE,
               "--controller", CONTROLLER_URL_LOCAL, "--controller-pubkey", PUBKEY]
    run(command)


def relay_health(mode):
    host = "mafan" if mode == "udp" else "qd_dev"
    result = ssh(host, "curl -s --max-time 3 http://127.0.0.1:19644/healthz", check=False)
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError:
        return {"error": result.stdout.strip() or "no health response"}


def sample(record, mode):
    record["initiator"] = status_mac()
    record["responder"] = status_qd()
    record["relay"] = relay_health(mode)
    return record


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--mode", choices=["udp", "wss"], required=True)
    parser.add_argument("--actions", default="")
    parser.add_argument("--duration", type=int, default=420)
    parser.add_argument("--evidence", required=True)
    args = parser.parse_args()
    evidence = Path(args.evidence)
    evidence.mkdir(parents=True, exist_ok=True)
    actions = {}
    for item in args.actions.split(","):
        if not item:
            continue
        name, at = item.split(":")
        actions[name] = int(at)
    hold = args.duration + 120

    start_tunnels()
    if args.mode == "udp":
        start_mafan_relay()
    else:
        start_qddev_relay()
    start_responder(args.mode, hold)
    time.sleep(8)
    initiator = start_initiator(args.mode, hold)
    wait_for(lambda: (status_mac() or {}).get("state") == "connected"
             and (status_qd() or {}).get("state") == "connected",
             90, "both nodes connected")
    started = time.time()
    samples_path = evidence / "samples.jsonl"
    action_log = evidence / "actions.jsonl"
    with samples_path.open("w") as samples, action_log.open("w") as actions_log:
        def act(name):
            entry = {"ts": time.time(), "action": name}
            if name == "relay-restart":
                restart_relay(args.mode)
            elif name == "controller-short":
                wait_for_fresh_lease()
                drop_controller_tunnels()
                entry["controller_port_clear"] = all(
                    not controller_port_listening(host)
                    for host in CONTROLLER_TUNNEL_HOSTS
                )
                time.sleep(20)
                restore_controller_tunnels()
                entry["controller_port_restored"] = all(
                    controller_port_listening(host)
                    for host in CONTROLLER_TUNNEL_HOSTS
                )
            elif name == "controller-long":
                pause_controller()
                time.sleep(45)
                resume_controller()
            elif name == "revoke":
                revoke_qddev()
            entry["done_at"] = time.time()
            actions_log.write(json.dumps(entry) + "\n")
            actions_log.flush()
            print(json.dumps(entry), flush=True)

        pending = sorted(actions.items(), key=lambda item: item[1])
        while time.time() - started < args.duration:
            elapsed = time.time() - started
            while pending and elapsed >= pending[0][1]:
                act(pending.pop(0)[0])
            # A blocking action (lease wait, relay restart, Controller pause)
            # can consume tens of seconds. Recompute the label so the sample
            # timestamp and its elapsed field refer to the same observation.
            elapsed = time.time() - started
            record = {"ts": int(time.time()), "elapsed": round(elapsed, 1)}
            samples.write(json.dumps(sample(record, args.mode)) + "\n")
            samples.flush()
            time.sleep(5)

    final_a = status_mac()
    final_b = status_qd()
    (evidence / "status-initiator-final.json").write_text(json.dumps(final_a, indent=2))
    (evidence / "status-responder-final.json").write_text(json.dumps(final_b, indent=2))
    initiator.terminate()
    try:
        initiator.wait(timeout=10)
    except subprocess.TimeoutExpired:
        initiator.kill()
    ssh("qd_dev", "systemctl stop mv-fault-responder 2>/dev/null || true", check=False)
    if args.mode == "udp":
        ssh("mafan", "systemctl stop %s 2>/dev/null || true" % MAFAN_RELAY_UNIT, check=False)
    else:
        unit = qddev_relay_active()
        if unit:
            ssh("qd_dev", "systemctl stop %s 2>/dev/null || true" % unit, check=False)
    print(json.dumps({
        "initiator": final_a,
        "responder": final_b,
    }, indent=2))
    stop_tunnels()
    return 0


if __name__ == "__main__":
    NETWORK = os.environ["NETWORK"]
    PUBKEY = os.environ["PUBKEY"]
    MAC_ID = os.environ["MAC_ID"]
    QD_ID = os.environ["QD_ID"]
    try:
        sys.exit(main())
    except Exception as error:  # noqa: BLE001
        print("fault harness failed: %s" % error, file=sys.stderr)
        sys.exit(1)
