#!/usr/bin/env python3
"""MeshVia P1 default-TTL relay ticket soak harness.

Runs a real WSS-relayed IP bridge between two independent hosts (qd_dev and
mafan) through the public `wss://test-api.qingduwenku.net/meshvia/relay`
endpoint, with the controller at its production default 120 s relay ticket
TTL. It samples both nodes, the relay health endpoint and a continuous ping,
then writes JSONL samples and a summary.

Prerequisites (performed by the operator):
  - controller listening on 127.0.0.1:19641 on the Mac, without
    `--relay-ticket-ttl` (default 120 s);
  - qd_dev relay running with `--ws-listen 127.0.0.1:19531` and nginx proxying
    `/meshvia/relay` with WebSocket upgrade;
  - SSH reverse tunnels exposing the controller at 127.0.0.1:29641 on both
    hosts; SSH local forward 29644 -> qd_dev:19644 for relay health;
  - device identities and an approved three-member network.

This is a test harness, not production code. It never lengthens the TTL and
never disables a relay check.
"""

import argparse
import json
import os
import shlex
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
SCP = ["scp", "-q", "-o", "BatchMode=yes", "-o", "LogLevel=ERROR"]
INITIATOR = os.environ.get("INITIATOR", "qd_dev")
RESPONDER = os.environ.get("RESPONDER", "mafan")
REMOTE_ROOT = "/tmp/mv-ticket-closeout"
CONTROLLER_URL = os.environ.get("CONTROLLER_URL", "http://127.0.0.1:29641")
RELAY_HEALTH = os.environ.get("RELAY_HEALTH", "http://127.0.0.1:19644/healthz")
TUN_V4_A = "10.213.77.1"
TUN_V4_B = "10.213.77.2"
TUN_V6_A = "fd7d:213:77::1"
TUN_V6_B = "fd7d:213:77::2"
HTTP4_PORT = 18088
HTTP6_PORT = 18090


def run(args, check=True, timeout=120):
    result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            text=True, timeout=timeout)
    if check and result.returncode != 0:
        raise RuntimeError(
            "command failed (%s): %s\nstdout:\n%s\nstderr:\n%s"
            % (result.returncode, " ".join(args), result.stdout, result.stderr)
        )
    return result


def ssh(host, script, check=True, timeout=120):
    return run(SSH + [host, script], check=check, timeout=timeout)


def remote_json(host, path, check=True):
    result = ssh(host, "cat %s 2>/dev/null" % shlex.quote(path), check=False)
    text = result.stdout.strip()
    if not text:
        return None
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return None


def start_unit(host, unit, command):
    ssh(host, "systemctl reset-failed %s 2>/dev/null || true" % unit, check=False)
    quoted = shlex.quote(command)
    result = ssh(
        host,
        "systemd-run --unit=%s --collect /bin/bash -c %s" % (unit, quoted),
        check=False,
    )
    if "Running as unit" not in (result.stdout + result.stderr):
        raise RuntimeError("failed to start %s on %s: %s %s"
                           % (unit, host, result.stdout, result.stderr))


def stop_unit(host, unit):
    ssh(host, "systemctl stop %s 2>/dev/null || true" % unit, check=False)


def start_http_servers(tag):
    """Serve the responder TUN on IPv4 and IPv6 so the initiator can prove
    TCP/HTTP over both address families through the real MeshVia bridge."""
    start_unit(
        RESPONDER, "mv-%s-http4" % tag,
        "cd %s && exec python3 -m http.server %d --bind 0.0.0.0"
        % (REMOTE_ROOT, HTTP4_PORT),
    )
    start_unit(
        RESPONDER, "mv-%s-http6" % tag,
        "cd %s && exec python3 -m http.server %d --bind ::"
        % (REMOTE_ROOT, HTTP6_PORT),
    )
    time.sleep(1)


def stop_http_servers(tag):
    stop_unit(RESPONDER, "mv-%s-http4" % tag)
    stop_unit(RESPONDER, "mv-%s-http6" % tag)


def start_probe(tag, duration):
    iterations = duration // 5 + 6
    script = (
        "cd %s && : > logs/soak-http-v6.log && "
        "for i in $(seq 1 %d); do "
        "p6=0; ping -6 -c1 -W2 %s >/dev/null 2>&1 && p6=1; "
        "h4=$(curl -s -m2 -o /dev/null -w '%%{http_code}' http://%s:%d/); "
        "h6=$(curl -s -m2 -o /dev/null -w '%%{http_code}' 'http://[%s]:%d/'); "
        "echo \"ts=$(date +%%s) ping6_ok=$p6 http4=$h4 http6=$h6\" "
        ">> logs/soak-http-v6.log; sleep 5; done"
    ) % (REMOTE_ROOT, iterations, TUN_V6_B, TUN_V4_B, HTTP4_PORT, TUN_V6_B, HTTP6_PORT)
    start_unit(INITIATOR, "mv-%s-probe" % tag, script)


def parse_probe(path):
    if not path.exists():
        return {"probes": 0, "ping6_ok": 0, "http4_200": 0, "http6_200": 0}
    lines = [line for line in path.read_text(errors="replace").splitlines() if line.strip()]
    return {
        "probes": len(lines),
        "ping6_ok": sum(1 for line in lines if "ping6_ok=1" in line),
        "http4_200": sum(1 for line in lines if "http4=200" in line),
        "http6_200": sum(1 for line in lines if "http6=200" in line),
    }


def start_tunnels():
    """Keep the controller reverse tunnels and relay-admin forward alive for
    the whole run. They are children of this harness, not of a shell that may
    exit and take its process group with it."""
    specs = [
        ("mafan-controller", TUNNEL_SSH + ["-R", "29641:127.0.0.1:19641", RESPONDER]),
        ("qddev-controller", TUNNEL_SSH + ["-R", "29641:127.0.0.1:19641", INITIATOR]),
        ("qddev-relay-admin", TUNNEL_SSH + ["-L", "29644:127.0.0.1:19644", INITIATOR]),
    ]
    for name, command in specs:
        log = open("%s/logs/tunnel-%s.log" % (REMOTE_ROOT, name), "ab")
        process = subprocess.Popen(command, stdout=log, stderr=log)
        TUNNELS[name] = (process, command, log)
    time.sleep(2)


def ensure_tunnels():
    for name, (process, command, log) in list(TUNNELS.items()):
        if process.poll() is None:
            continue
        log.write(("tunnel exited with %s; restarting\n" % process.returncode).encode())
        log.flush()
        replacement = subprocess.Popen(command, stdout=log, stderr=log)
        TUNNELS[name] = (replacement, command, log)
    # Verify the controller is reachable through both reverse tunnels. A
    # freshly restarted SSH forward can take a moment to accept.
    for host in (INITIATOR, RESPONDER):
        for attempt in range(5):
            result = ssh(host, "curl -s --max-time 3 http://127.0.0.1:29641/p1/controller",
                         check=False)
            if '"protocol"' in result.stdout:
                break
            if attempt == 4:
                raise RuntimeError("controller tunnel to %s is not usable" % host)
            time.sleep(1)


def stop_tunnels():
    for process, _command, _log in TUNNELS.values():
        process.terminate()
    for process, _command, _log in TUNNELS.values():
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()


def relay_health():
    result = ssh(INITIATOR, "curl -s --max-time 3 %s" % RELAY_HEALTH, check=False)
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError:
        return {"error": result.stdout.strip() or "no health response"}


def node_process(host, needle):
    result = ssh(host, "ps -eo pid,pcpu,rss,args | grep %s | grep -v grep | head -1"
                 % shlex.quote(needle), check=False)
    line = result.stdout.strip()
    if not line:
        return None
    fields = line.split()
    try:
        return {"pid": int(fields[0]), "cpu_percent": float(fields[1]),
                "rss_kb": int(fields[2])}
    except (ValueError, IndexError):
        return {"raw": line}


def build_connect(host, peer, profile, local_ip, peer_ip, hold, underlay, wait=False):
    binary = "%s/meshvia-p1-node" % REMOTE_ROOT
    parts = [binary, "connect"]
    if wait:
        parts.append("--wait")
    parts += [
        "--network", NETWORK, "--peer", peer, "--bridge",
        "--local-ip", local_ip, "--peer-ip", peer_ip,
        "--underlay", underlay, "--relay-transport", underlay,
        "--hold", str(hold), "--rekey-after", "5", "--revocation-poll", "1",
        "--store", "file", "--profile", profile,
        "--state-dir", "%s/identities/%s" % (REMOTE_ROOT, profile),
        "--controller", CONTROLLER_URL, "--controller-pubkey", PUBKEY,
    ]
    return "cd %s && exec %s >> %s/logs/%s-soak.log 2>&1" % (
        REMOTE_ROOT, " ".join(parts), REMOTE_ROOT, profile)


def state_path(profile):
    return "%s/identities/%s/%s.status.json" % (REMOTE_ROOT, profile, profile)


def wait_connected(deadline):
    while time.time() < deadline:
        a = remote_json(INITIATOR, state_path("qddev"))
        b = remote_json(RESPONDER, state_path("mafan"))
        if a and b and a.get("state") == "connected" and b.get("state") == "connected":
            return a, b
        time.sleep(2)
    raise RuntimeError("nodes did not reach connected: %s %s" % (a, b))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--duration", type=int, default=3660)
    parser.add_argument("--interval", type=int, default=30)
    parser.add_argument("--tag", default="soak")
    parser.add_argument("--evidence", required=True)
    parser.add_argument("--skip-start", action="store_true")
    parser.add_argument("--no-manage-tunnels", action="store_true")
    args = parser.parse_args()

    evidence = Path(args.evidence)
    evidence.mkdir(parents=True, exist_ok=True)
    samples_path = evidence / "samples.jsonl"
    ping_log = evidence / "ping.txt"
    start_epoch = int(time.time())
    hold = args.duration + 180

    if not args.no_manage_tunnels:
        start_tunnels()
        ensure_tunnels()

    if not args.skip_start:
        ssh(RESPONDER, "rm -f %s/logs/mafan-soak.log %s" % (REMOTE_ROOT, state_path("mafan")), check=False)
        ssh(INITIATOR, "rm -f %s/logs/qddev-soak.log %s" % (REMOTE_ROOT, state_path("qddev")), check=False)
        start_unit(
            RESPONDER, "mv-%s-responder" % args.tag,
            build_connect(RESPONDER, QDDEV, "mafan",
                          "10.213.77.2/24,fd7d:213:77::2/64",
                          "10.213.77.1,fd7d:213:77::1",
                          hold, "wss", wait=True),
        )
        # Give the responder a full controller/tunnel setup window before the
        # initiator starts its bounded offer wait.
        time.sleep(8)
        start_unit(
            INITIATOR, "mv-%s-initiator" % args.tag,
            build_connect(INITIATOR, MAFAN, "qddev",
                          "10.213.77.1/24,fd7d:213:77::1/64",
                          "10.213.77.2,fd7d:213:77::2",
                          hold, "wss"),
        )

    connect_deadline = time.time() + 120
    final_a, final_b = wait_connected(connect_deadline)
    (evidence / "status-initiator-initial.json").write_text(json.dumps(final_a, indent=2))
    (evidence / "status-responder-initial.json").write_text(json.dumps(final_b, indent=2))

    # Continuous ICMP over the TUN. systemd-run detaches it so SSH does not wait.
    ssh(INITIATOR, "rm -f %s/logs/ping-soak.log" % REMOTE_ROOT, check=False)
    start_unit(
        INITIATOR, "mv-%s-ping" % args.tag,
        "cd %s && exec ping -i 1 -W 2 -w %d 10.213.77.2 > logs/ping-soak.log 2>&1"
        % (REMOTE_ROOT, args.duration + 30),
    )
    start_http_servers(args.tag)
    start_probe(args.tag, args.duration)

    last_renewals = {"qddev": -1, "mafan": -1}
    samples = 0
    deadline = time.time() + args.duration
    failures = []
    with samples_path.open("w") as handle:
        while time.time() < deadline:
            if not args.no_manage_tunnels:
                ensure_tunnels()
            sample_started = time.time()
            a = remote_json(INITIATOR, state_path("qddev"))
            b = remote_json(RESPONDER, state_path("mafan"))
            health = relay_health()
            record = {
                "ts": int(time.time()),
                "initiator": a,
                "responder": b,
                "relay": health,
                "initiator_process": node_process(INITIATOR, "meshvia-p1-node connect"),
                "responder_process": node_process(RESPONDER, "meshvia-p1-node connect"),
            }
            handle.write(json.dumps(record) + "\n")
            handle.flush()
            samples += 1
            for name, status in (("qddev", a), ("mafan", b)):
                if not status:
                    failures.append("%s status missing at %d" % (name, int(time.time())))
                    continue
                if status.get("state") != "connected":
                    failures.append("%s state=%s error=%s"
                                    % (name, status.get("state"), status.get("error")))
                ticket = status.get("relay_ticket") or {}
                renewals = ticket.get("renewals", 0)
                if last_renewals[name] > renewals:
                    failures.append("%s renewal counter rolled back" % name)
                last_renewals[name] = renewals
            sleep_for = max(1.0, args.interval - (time.time() - sample_started))
            time.sleep(sleep_for)

    stop_unit(INITIATOR, "mv-%s-ping" % args.tag)
    stop_unit(INITIATOR, "mv-%s-probe" % args.tag)
    stop_http_servers(args.tag)
    if not args.no_manage_tunnels:
        stop_tunnels()
    final_a = remote_json(INITIATOR, state_path("qddev"))
    final_b = remote_json(RESPONDER, state_path("mafan"))
    health = relay_health()
    (evidence / "status-initiator-final.json").write_text(json.dumps(final_a, indent=2))
    (evidence / "status-responder-final.json").write_text(json.dumps(final_b, indent=2))
    (evidence / "relay-health-final.json").write_text(json.dumps(health, indent=2))
    stop_unit(INITIATOR, "mv-%s-initiator" % args.tag)
    stop_unit(RESPONDER, "mv-%s-responder" % args.tag)
    scp_result = run(SCP + [INITIATOR + ":" + REMOTE_ROOT + "/logs/ping-soak.log",
                            str(ping_log)], check=False)
    if scp_result.returncode != 0:
        ping_log.write_text("ping log unavailable: %s\n" % scp_result.stderr)
    probe_log = evidence / "soak-http-v6.log"
    probe_result = run(SCP + [INITIATOR + ":" + REMOTE_ROOT + "/logs/soak-http-v6.log",
                              str(probe_log)], check=False)
    if probe_result.returncode != 0:
        probe_log.write_text("probe log unavailable: %s\n" % probe_result.stderr)

    summary = {
        "tag": args.tag,
        "duration_seconds": args.duration,
        "started_at": start_epoch,
        "finished_at": int(time.time()),
        "samples": samples,
        "initiator": summarize_node(final_a),
        "responder": summarize_node(final_b),
        "relay": health,
        "ping": parse_ping(ping_log),
        "probe": parse_probe(probe_log),
        "failures": failures,
    }
    (evidence / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    if failures:
        return 1
    return 0


def summarize_node(status):
    if not status:
        return None
    ticket = status.get("relay_ticket") or {}
    return {
        "state": status.get("state"),
        "health": status.get("health"),
        "path": status.get("path"),
        "underlay": status.get("underlay"),
        "session_id": status.get("session_id"),
        "epoch": status.get("epoch"),
        "rekeys_completed": status.get("rekeys_completed"),
        "rekey_failures": status.get("rekey_failures"),
        "keepalive_timeouts": status.get("keepalive_timeouts"),
        "send_failures": status.get("send_failures"),
        "wss_reconnects": status.get("wss_reconnects"),
        "decrypt_failures": status.get("decrypt_failures"),
        "invalid_frames": status.get("invalid_frames"),
        "path_switches": status.get("path_switches"),
        "direct_probes": status.get("direct_probes"),
        "ticket_state": ticket.get("state"),
        "ticket_generation": ticket.get("generation"),
        "ticket_renewals": ticket.get("renewals"),
        "ticket_renewal_failures": ticket.get("renewal_failures"),
        "ticket_registration": ticket.get("registration"),
        "ticket_last_renewal_at_ms": ticket.get("last_renewal_at_ms"),
        "ticket_expires_at_ms": ticket.get("expires_at_ms"),
    }


def parse_ping(path):
    if not path.exists():
        return {"available": False}
    text = path.read_text(errors="replace")
    packets = None
    loss = None
    rtt = None
    for line in text.splitlines():
        if "packets transmitted" in line:
            pieces = line.split(",")
            try:
                packets = int(pieces[0].split()[0])
                loss = float(pieces[2].strip().split("%")[0])
            except (ValueError, IndexError):
                pass
        if line.startswith("rtt "):
            rtt = line.strip()
    transmitted = text.count("icmp_seq=")
    return {"available": True, "packets": packets, "loss_percent": loss,
            "rtt": rtt, "received_lines": transmitted}


if __name__ == "__main__":
    NETWORK = os.environ.get("NETWORK", "")
    PUBKEY = os.environ.get("PUBKEY", "")
    QDDEV = os.environ.get("QDDEV_ID", "")
    MAFAN = os.environ.get("MAFAN_ID", "")
    if not all([NETWORK, PUBKEY, QDDEV, MAFAN]):
        print("NETWORK, PUBKEY, QDDEV_ID and MAFAN_ID are required", file=sys.stderr)
        sys.exit(2)
    try:
        sys.exit(main())
    except Exception as error:  # noqa: BLE001 - harness reports the raw failure
        print("soak failed: %s" % error, file=sys.stderr)
        sys.exit(1)
