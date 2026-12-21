#!/usr/bin/env python3
"""MeshVia P1 real IP bridge dogfood on one Linux host.

Two isolated Linux network namespaces each create a real TUN interface and run
the real MeshVia P1 node with `connect --bridge`. The encrypted session runs
over native UDP on a veth pair (not loopback, not a TCP tunnel). Kernel-generated
ICMP and TCP replies prove that complete IP packets cross the bridge in both
directions.

Evidence level: L1-netns. Both network stacks are independent, but they share
one physical machine. This is NOT cross-host, NAT traversal, or public UDP
evidence, and the summary says so explicitly.

Run as root on the Linux test host:

    ROOT=/tmp/meshvia-bridge-dogfood \
    BIN=/tmp/meshvia-bridge-bin \
    python3 scripts/p1-ip-bridge-dogfood.py
"""

import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(os.environ.get("ROOT", "/tmp/meshvia-bridge-dogfood"))
BIN = Path(os.environ.get("BIN", str(Path(__file__).resolve().parent.parent / "target/release")))
EVIDENCE = os.environ.get("EVIDENCE")
HOLD = int(os.environ.get("HOLD", "180"))
PAUSE_BEFORE_REVOKE = int(os.environ.get("PAUSE_BEFORE_REVOKE", "0"))
TUN_V4 = ("10.213.77.1", "10.213.77.2")
TUN_V6 = ("fd7d:213:77::1", "fd7d:213:77::2")
MTU = int(os.environ.get("MTU", "1280"))
MODE = os.environ.get("MODE", "direct")
if MODE not in ("direct", "relay", "wss"):
    raise SystemExit("MODE must be direct, relay or wss")
SCENARIO = os.environ.get("SCENARIO", "revoke")
if SCENARIO not in ("revoke", "lease"):
    raise SystemExit("SCENARIO must be revoke or lease")
CTRL_PORT = int(os.environ.get("CTRL_PORT", "19641"))
RELAY_PORT = int(os.environ.get("RELAY_PORT", "19643"))
HEALTH_PORT = int(os.environ.get("HEALTH_PORT", "19644"))
WSS_PORT = int(os.environ.get("WSS_PORT", "19645"))
HTTP_PORT = int(os.environ.get("HTTP_PORT", "18088"))

NS_A = "mv-bridge-a"
NS_B = "mv-bridge-b"
BRIDGE = "mvbr0"
VETH_A_PEER = "mvpa0"
VETH_B_PEER = "mvpb0"
UNDERLAY_A = "192.168.213.1"
UNDERLAY_B = "192.168.213.2"
UNDERLAY_ROOT = "192.168.213.254"

PROFILE_A = "bridge-a"
PROFILE_B = "bridge-b"

processes = []
http_server = None
created_netns = []
created_links = []


def log(message):
    print(message, flush=True)


def run(args, check=True, cwd=None):
    result = subprocess.run(
        args,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        universal_newlines=True,
        cwd=cwd,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            "command failed (%s): %s\nstdout:\n%s\nstderr:\n%s"
            % (result.returncode, " ".join(args), result.stdout, result.stderr)
        )
    return result


def require_root():
    if os.geteuid() != 0:
        raise SystemExit("this dogfood creates real TUN interfaces and netns; run as root")
    for tool in ("ip", "python3", "curl"):
        if shutil.which(tool) is None:
            raise SystemExit("missing required tool: %s" % tool)


def require_binaries():
    for name in ("meshvia-p1-node", "meshvia-controller", "meshvia-relay"):
        path = BIN / name
        if not path.is_file() or not os.access(str(path), os.X_OK):
            raise SystemExit("missing executable: %s (build/cross-build first)" % path)


def assert_clean_names():
    namespaces = run(["ip", "netns", "list"]).stdout
    for namespace in (NS_A, NS_B):
        if namespace in namespaces:
            raise SystemExit("refusing to reuse existing netns %s" % namespace)
    links = run(["ip", "-o", "link", "show"]).stdout
    for link in (BRIDGE, VETH_A_PEER, VETH_B_PEER):
        if ": %s:" % link in links:
            raise SystemExit("refusing to reuse existing link %s" % link)


def add_link(args):
    run(["ip", "link", "add"] + args)
    created_links.append(args[0])


def setup_netns():
    log("=== netns setup ===")
    assert_clean_names()
    for namespace in (NS_A, NS_B):
        run(["ip", "netns", "add", namespace])
        created_netns.append(namespace)
    run(["ip", "netns", "exec", NS_A, "ip", "link", "set", "lo", "up"])
    run(["ip", "netns", "exec", NS_B, "ip", "link", "set", "lo", "up"])
    run(["ip", "link", "add", BRIDGE, "type", "bridge"])
    created_links.append(BRIDGE)
    run(["ip", "link", "set", BRIDGE, "up"])
    run(["ip", "addr", "add", "%s/24" % UNDERLAY_ROOT, "dev", BRIDGE])

    run(["ip", "link", "add", VETH_A_PEER, "type", "veth", "peer", "name", "mva0"])
    created_links.append(VETH_A_PEER)
    run(["ip", "link", "set", "mva0", "netns", NS_A])
    run(["ip", "link", "set", VETH_A_PEER, "master", BRIDGE])
    run(["ip", "link", "set", VETH_A_PEER, "up"])
    run(["ip", "netns", "exec", NS_A, "ip", "link", "set", "mva0", "name", "eth0"])
    run(["ip", "netns", "exec", NS_A, "ip", "addr", "add", "%s/24" % UNDERLAY_A, "dev", "eth0"])
    run(["ip", "netns", "exec", NS_A, "ip", "link", "set", "eth0", "up"])

    run(["ip", "link", "add", VETH_B_PEER, "type", "veth", "peer", "name", "mvb0"])
    created_links.append(VETH_B_PEER)
    run(["ip", "link", "set", "mvb0", "netns", NS_B])
    run(["ip", "link", "set", VETH_B_PEER, "master", BRIDGE])
    run(["ip", "link", "set", VETH_B_PEER, "up"])
    run(["ip", "netns", "exec", NS_B, "ip", "link", "set", "mvb0", "name", "eth0"])
    run(["ip", "netns", "exec", NS_B, "ip", "addr", "add", "%s/24" % UNDERLAY_B, "dev", "eth0"])
    run(["ip", "netns", "exec", NS_B, "ip", "link", "set", "eth0", "up"])

    run(["ip", "netns", "exec", NS_A, "ping", "-c", "1", "-W", "2", UNDERLAY_B])
    run(["ip", "netns", "exec", NS_A, "ping", "-c", "1", "-W", "2", UNDERLAY_ROOT])


def spawn(args, log_path, cwd=None):
    handle = open(str(log_path), "w")
    process = subprocess.Popen(
        args,
        stdout=handle,
        stderr=subprocess.STDOUT,
        cwd=cwd,
    )
    process._meshvia_log = handle
    processes.append(process)
    return process


def stop_process(process, label, timeout=10):
    if process is None or process.poll() is not None:
        return
    process.send_signal(signal.SIGTERM)
    deadline = time.time() + timeout
    while time.time() < deadline and process.poll() is None:
        time.sleep(0.1)
    if process.poll() is None:
        process.kill()
        process.wait(timeout=5)
    log("stopped %s (exit=%s)" % (label, process.returncode))
    handle = getattr(process, "_meshvia_log", None)
    if handle is not None:
        handle.close()


def wait_for(predicate, timeout, description):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            value = predicate()
        except Exception as error:  # noqa: BLE001 - surfaced with the description
            last = error
            value = None
        if value:
            return value
        time.sleep(0.1)
    raise RuntimeError("timed out waiting for %s (last=%s)" % (description, last))


def read_json(path):
    with open(str(path), "r") as handle:
        return json.load(handle)


def status_path(state_dir, profile):
    return state_dir / ("%s.status.json" % profile)


def await_status(path, state, timeout=30, tun_required=False):
    def predicate():
        value = read_json(path)
        if value.get("state") != state:
            return None
        if tun_required and not value.get("tun"):
            return None
        return value

    return wait_for(predicate, timeout, "%s == %s" % (path, state))


def make_wss_identity(root):
    tls = root / "tls"
    tls.mkdir(exist_ok=True)
    ca_key = tls / "ca.key"
    ca_cert = tls / "ca.pem"
    server_key = tls / "server.key"
    server_csr = tls / "server.csr"
    server_cert = tls / "server.pem"
    ext = tls / "server.ext"
    ext.write_text(
        ("subjectAltName=DNS:localhost,IP:127.0.0.1,IP:%s\n" % UNDERLAY_ROOT)
        + "basicConstraints=critical,CA:FALSE\n"
        + "extendedKeyUsage=serverAuth\n"
    )
    run(
        [
            "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
            "-keyout", str(ca_key), "-out", str(ca_cert), "-days", "2",
            "-subj", "/CN=MeshVia Test CA",
        ]
    )
    run(
        [
            "openssl", "req", "-newkey", "rsa:2048", "-nodes",
            "-keyout", str(server_key), "-out", str(server_csr),
            "-subj", "/CN=localhost",
        ]
    )
    run(
        [
            "openssl", "x509", "-req", "-in", str(server_csr),
            "-CA", str(ca_cert), "-CAkey", str(ca_key),
            "-CAcreateserial", "-out", str(server_cert), "-days", "2",
            "-extfile", str(ext),
        ]
    )
    return ca_cert, server_cert, server_key


def start_services(root):
    log("=== controller/relay ===")
    controller_log = root / "logs" / "controller.log"
    relay_args = [
        str(BIN / "meshvia-relay"),
        "--listen",
        "%s:%d" % ("127.0.0.1" if MODE == "wss" else UNDERLAY_ROOT, RELAY_PORT),
        "--health",
        "%s:%d" % (UNDERLAY_ROOT, HEALTH_PORT),
    ]
    if MODE == "wss":
        _ca_cert, server_cert, server_key = make_wss_identity(root)
        relay_args = [
            str(BIN / "meshvia-relay"),
            "--listen",
            "127.0.0.1:%d" % RELAY_PORT,
            "--health",
            "%s:%d" % (UNDERLAY_ROOT, HEALTH_PORT),
            "--wss-listen",
            "%s:%d" % (UNDERLAY_ROOT, WSS_PORT),
            "--tls-cert",
            str(server_cert),
            "--tls-key",
            str(server_key),
        ]
    controller_args = [
        str(BIN / "meshvia-controller"),
        "--listen",
        "%s:%d" % (UNDERLAY_ROOT, CTRL_PORT),
        "--state",
        str(root / "controller.json"),
        "--key",
        str(root / "controller.key"),
        "--relay",
        "%s:%d" % (UNDERLAY_ROOT, RELAY_PORT),
        "--relay-admin",
        "http://%s:%d" % (UNDERLAY_ROOT, HEALTH_PORT),
        "--lease-ttl",
        "10",
        "--event-wait-ms",
        "1000",
    ]
    ticket_ttl = os.environ.get("RELAY_TICKET_TTL")
    if ticket_ttl:
        controller_args += ["--relay-ticket-ttl", ticket_ttl]
    if MODE == "wss":
        controller_args += [
            "--relay-wss-url",
            "wss://%s:%d/meshvia/relay" % (UNDERLAY_ROOT, WSS_PORT),
        ]
    controller = spawn(controller_args, controller_log)
    wait_for(
        lambda: "controller_ready=true" in controller_log.read_text(),
        20,
        "controller readiness",
    )
    public = None
    for line in controller_log.read_text().splitlines():
        if line.startswith("controller_public="):
            public = line.split("=", 1)[1].strip()
    if not public:
        raise RuntimeError("controller public key missing")
    relay_args += ["--controller-pubkey", public]
    spawn(relay_args, root / "logs" / "relay.log")
    time.sleep(0.3)
    return public, controller


def node_args(root, profile):
    return [
        "--store",
        "file",
        "--state-dir",
        str(root / profile),
        "--profile",
        profile,
        "--controller",
        "http://%s:%d" % (UNDERLAY_ROOT, CTRL_PORT),
        "--controller-pubkey",
        CONTROLLER_PUBLIC,
    ]


def run_in_ns(namespace, args, check=True):
    return run(["ip", "netns", "exec", namespace] + args, check=check)


def pair(root):
    log("=== pairing inside netns ===")
    global CONTROLLER_PUBLIC
    a_args = node_args(root, PROFILE_A)
    b_args = node_args(root, PROFILE_B)
    identity_a = run_in_ns(NS_A, [str(BIN / "meshvia-p1-node"), "identity", "init"] + a_args)
    identity_b = run_in_ns(NS_B, [str(BIN / "meshvia-p1-node"), "identity", "init"] + b_args)
    (root / "logs" / "identity-a.json").write_text(identity_a.stdout)
    (root / "logs" / "identity-b.json").write_text(identity_b.stdout)
    device_a = json.loads(identity_a.stdout)["identity"]
    device_b = json.loads(identity_b.stdout)["identity"]

    created = run_in_ns(
        NS_A,
        [
            str(BIN / "meshvia-p1-node"),
            "network",
            "create",
            "--name",
            "Bridge Network",
            "--device-name",
            "Node A",
        ]
        + a_args,
    )
    (root / "logs" / "network-create.json").write_text(created.stdout)
    network = json.loads(created.stdout)["network"]["network_id"]
    invite = run_in_ns(NS_A, [str(BIN / "meshvia-p1-node"), "invite", "--network", network] + a_args)
    (root / "logs" / "invite.json").write_text(invite.stdout)
    invite_code = json.loads(invite.stdout)["invite_code"]
    joined = run_in_ns(
        NS_B,
        [
            str(BIN / "meshvia-p1-node"),
            "join",
            "--invite",
            invite_code,
            "--name",
            "Node B",
            "--no-wait",
        ]
        + b_args,
    )
    (root / "logs" / "join.json").write_text(joined.stdout)
    if json.loads(joined.stdout)["join"]["status"] != "pending":
        raise RuntimeError("join did not become pending")
    pending = run_in_ns(NS_A, [str(BIN / "meshvia-p1-node"), "pending", "--network", network] + a_args)
    (root / "logs" / "pending.json").write_text(pending.stdout)
    pending_id = json.loads(pending.stdout)["pending"][0]["pending_id"]
    approved = run_in_ns(
        NS_A,
        [
            str(BIN / "meshvia-p1-node"),
            "approve",
            "--network",
            network,
            "--pending",
            pending_id,
        ]
        + a_args,
    )
    (root / "logs" / "approve.json").write_text(approved.stdout)
    members = run_in_ns(NS_B, [str(BIN / "meshvia-p1-node"), "members", "--network", network] + b_args)
    (root / "logs" / "members-b.json").write_text(members.stdout)
    if len(json.loads(members.stdout)["members"]["members"]) != 2:
        raise RuntimeError("B does not see exactly two members")
    (root / "logs" / "pairing-summary.json").write_text(
        json.dumps(
            {
                "network": network,
                "device_a": device_a,
                "device_b": device_b,
                "members": 2,
            },
            indent=2,
        )
        + "\n"
    )
    return network, device_a, device_b


def start_bridge(root, namespace, profile, local_ip, peer_ip, peer_device, wait, label, rekey_after):
    args = [
        "ip",
        "netns",
        "exec",
        namespace,
        str(BIN / "meshvia-p1-node"),
        "connect",
        "--network",
        NETWORK,
        "--peer",
        peer_device,
        "--bridge",
        "--local-ip",
        local_ip,
        "--peer-ip",
        peer_ip,
        "--mtu",
        str(MTU),
        "--hold",
        str(HOLD),
        "--revocation-poll",
        "1",
        "--rekey-after",
        str(rekey_after),
        "--rekey-packets",
        "100000",
        "--underlay",
        "wss" if MODE == "wss" else "native_udp",
    ]
    if MODE in ("relay", "wss"):
        args.append("--no-direct")
    if MODE == "wss":
        args += [
            "--relay-transport",
            "wss",
            "--relay-ca",
            str(ROOT / "tls" / "ca.pem"),
        ]
    if wait:
        args.append("--wait")
    args += node_args(root, profile)
    return spawn(args, root / "logs" / ("%s.log" % label))


def tunnel_exists(namespace, tun):
    result = run(
        ["ip", "netns", "exec", namespace, "ip", "-o", "link", "show", "dev", tun],
        check=False,
    )
    return result.returncode == 0


CONTROLLER_PROCESS = None


def main():
    global NETWORK, CONTROLLER_PUBLIC, CONTROLLER_PROCESS
    require_root()
    require_binaries()
    if not str(ROOT).startswith("/tmp/"):
        raise SystemExit("ROOT must be under /tmp")
    if ROOT.exists():
        shutil.rmtree(str(ROOT))
    (ROOT / "logs").mkdir(parents=True)

    setup_netns()
    CONTROLLER_PUBLIC, CONTROLLER_PROCESS = start_services(ROOT)
    NETWORK, device_a, device_b = pair(ROOT)

    log("=== starting real TUN bridge (native UDP over veth) ===")
    responder = start_bridge(
        ROOT,
        NS_B,
        PROFILE_B,
        TUN_V6[1] + "," + TUN_V4[1],
        TUN_V6[0] + "," + TUN_V4[0],
        device_a,
        True,
        "bridge-b",
        4,
    )
    time.sleep(0.5)
    initiator = start_bridge(
        ROOT,
        NS_A,
        PROFILE_A,
        TUN_V6[0] + "," + TUN_V4[0],
        TUN_V6[1] + "," + TUN_V4[1],
        device_b,
        False,
        "bridge-a",
        4,
    )
    status_a_path = status_path(ROOT / PROFILE_A, PROFILE_A)
    status_b_path = status_path(ROOT / PROFILE_B, PROFILE_B)
    status_a = await_status(status_a_path, "connected", 25, tun_required=True)
    status_b = await_status(status_b_path, "connected", 25, tun_required=True)
    tun_a = status_a["tun"]
    tun_b = status_b["tun"]
    if not tunnel_exists(NS_A, tun_a) or not tunnel_exists(NS_B, tun_b):
        raise RuntimeError("bridge TUN interface is not present inside its netns")
    log("tun_a=%s tun_b=%s path=%s transport=%s" % (
        tun_a, tun_b, status_a.get("path"), status_a.get("transport")
    ))
    expected_path = "relayed" if MODE in ("relay", "wss") else "direct"
    if status_a.get("path") != expected_path:
        raise RuntimeError("expected a %s path, got %s" % (expected_path, status_a.get("path")))
    expected_underlay = "wss" if MODE == "wss" else "native_udp"
    if status_a.get("underlay") != expected_underlay:
        raise RuntimeError("expected %s underlay, got %s" % (expected_underlay, status_a.get("underlay")))

    log("=== IPv4 kernel round trip ===")
    ping4 = run_in_ns(NS_A, ["ping", "-c", "4", "-W", "2", TUN_V4[1]])
    (ROOT / "logs" / "ping-v4.txt").write_text(ping4.stdout + ping4.stderr)

    log("=== IPv6 kernel round trip ===")
    ping6 = run_in_ns(NS_A, ["ping6", "-c", "4", "-W", "2", TUN_V6[1]])
    (ROOT / "logs" / "ping-v6.txt").write_text(ping6.stdout + ping6.stderr)

    log("=== TCP over the bridge ===")
    global http_server
    http_server = subprocess.Popen(
        [
            "ip",
            "netns",
            "exec",
            NS_B,
            "python3",
            "-m",
            "http.server",
            str(HTTP_PORT),
            "--bind",
            TUN_V4[1],
        ],
        stdout=open(str(ROOT / "logs" / "http-server.log"), "w"),
        stderr=subprocess.STDOUT,
    )
    time.sleep(1.0)
    http = run_in_ns(
        NS_A,
        [
            "curl",
            "-sS",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
            "--max-time",
            "5",
            "http://%s:%d/" % (TUN_V4[1], HTTP_PORT),
        ],
        check=False,
    )
    (ROOT / "logs" / "http-code.txt").write_text(http.stdout + http.stderr)
    if http.stdout.strip() != "200":
        raise RuntimeError("TCP request over the bridge returned %r" % http.stdout.strip())
    http_server.terminate()
    http_server.wait(timeout=5)
    http_server = None

    log("=== rekey while traffic continues ===")
    def rekeyed():
        a = read_json(status_a_path)
        b = read_json(status_b_path)
        return a.get("epoch", 0) >= 1 and b.get("epoch", 0) >= 1 and a.get("rekeys_completed", 0) >= 1

    for _ in range(12):
        run_in_ns(NS_A, ["ping", "-c", "1", "-W", "1", TUN_V4[1]], check=False)
        time.sleep(0.5)
        if rekeyed():
            break
    wait_for(rekeyed, 10, "rekey on both bridge endpoints")
    post_rekey_ping = run_in_ns(NS_A, ["ping", "-c", "3", "-W", "2", TUN_V4[1]])
    (ROOT / "logs" / "ping-after-rekey.txt").write_text(post_rekey_ping.stdout + post_rekey_ping.stderr)

    if MODE in ("relay", "wss"):
        health = run(
            ["curl", "-sS", "http://%s:%d/healthz" % (UNDERLAY_ROOT, HEALTH_PORT)],
            check=False,
        )
        (ROOT / "logs" / "relay-health.json").write_text(health.stdout + health.stderr)
        try:
            health_json = json.loads(health.stdout)
        except ValueError:
            raise RuntimeError("relay health is not JSON: %r" % health.stdout)
        if health_json.get("forwarded_packets", 0) <= 0:
            raise RuntimeError("relay did not forward any packets: %s" % health_json)
        if MODE == "wss" and health_json.get("wss_messages", 0) <= 0:
            raise RuntimeError("WSS relay did not forward any messages: %s" % health_json)
        if MODE == "wss" and health_json.get("wss_connections", 0) < 2:
            raise RuntimeError("WSS relay did not accept two connections: %s" % health_json)

    log("=== counters ===")
    final_a = read_json(status_a_path)
    final_b = read_json(status_b_path)
    for label, value in (("a", final_a), ("b", final_b)):
        log(
            "%s: packets_in=%s packets_out=%s bridge_tx=%s bridge_rx=%s drops=%s epoch=%s rekeys=%s"
            % (
                label,
                value.get("packets_in"),
                value.get("packets_out"),
                value.get("bridge_tx_packets"),
                value.get("bridge_rx_packets"),
                value.get("packet_drops"),
                value.get("epoch"),
                value.get("rekeys_completed"),
            )
        )
        if value.get("packets_in", 0) <= 0 or value.get("packets_out", 0) <= 0:
            raise RuntimeError("TUN packet counters did not advance on %s" % label)
        if value.get("bridge_tx_packets", 0) <= 0 or value.get("bridge_rx_packets", 0) <= 0:
            raise RuntimeError("encrypted IP packet counters did not advance on %s" % label)

    if SCENARIO == "lease":
        log("=== controller outage: lease must fail closed with 4118 ===")
        stop_process(CONTROLLER_PROCESS, "controller")
        wait_for(
            lambda: read_json(status_a_path).get("state") == "failed",
            30,
            "A lease expiry",
        )
        wait_for(
            lambda: read_json(status_b_path).get("state") == "failed",
            30,
            "B lease expiry",
        )
        expired_a = read_json(status_a_path)
        expired_b = read_json(status_b_path)
        if expired_a.get("error", {}).get("code") != 4118:
            raise RuntimeError("A did not fail closed with 4118: %s" % expired_a.get("error"))
        if expired_b.get("error", {}).get("code") != 4118:
            raise RuntimeError("B did not fail closed with 4118: %s" % expired_b.get("error"))
        wait_for(lambda: not tunnel_exists(NS_A, tun_a), 10, "A TUN removal")
        wait_for(lambda: not tunnel_exists(NS_B, tun_b), 10, "B TUN removal")
        stop_process(initiator, "bridge-a")
        stop_process(responder, "bridge-b")
        summary = {
            "ok": True,
            "evidence_level": "L1-netns",
            "transport": "wss" if MODE == "wss" else "native_udp",
            "mode": MODE,
            "scenario": "lease",
            "path": final_a.get("path"),
            "underlay": final_a.get("underlay"),
            "network": NETWORK,
            "device_a": device_a,
            "device_b": device_b,
            "tun_a": tun_a,
            "tun_b": tun_b,
            "mtu": MTU,
            "ipv4_kernel_ping": "pass",
            "ipv6_kernel_ping": "pass",
            "tcp_over_bridge": "pass",
            "rekey": "pass",
            "lease_expiry": "pass",
            "lease_error_codes": {
                "a": expired_a.get("error", {}).get("code"),
                "b": expired_b.get("error", {}).get("code"),
            },
            "tun_cleanup": "pass",
            "note": (
                "Controller stopped after a working WSS bridge; both nodes reached their "
                "bounded authorization lease and failed closed with 4118."
            ),
        }
        (ROOT / "logs" / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        if EVIDENCE:
            copy_evidence(Path(EVIDENCE))
        log(json.dumps(summary, indent=2))
        return summary

    if PAUSE_BEFORE_REVOKE:
        log("=== pausing %ds before revocation (GUI capture window) ===" % PAUSE_BEFORE_REVOKE)
        time.sleep(PAUSE_BEFORE_REVOKE)

    log("=== revocation terminates the bridge and removes TUN ===")
    revoked = run(
        [str(BIN / "meshvia-p1-node"), "revoke", "--network", NETWORK, "--device", device_b]
        + node_args(ROOT, PROFILE_A),
        check=False,
    )
    (ROOT / "logs" / "revoke.json").write_text(revoked.stdout + revoked.stderr)
    if revoked.returncode != 0:
        raise RuntimeError("revoke command failed: %s" % revoked.stderr)
    await_status(status_a_path, "failed", 15)
    await_status(status_b_path, "failed", 15)
    failed_a = read_json(status_a_path)
    failed_b = read_json(status_b_path)
    if failed_a.get("error", {}).get("code") != 4103:
        raise RuntimeError("A did not fail closed with 4103: %s" % failed_a.get("error"))
    if failed_b.get("error", {}).get("code") != 4103:
        raise RuntimeError("B did not fail closed with 4103: %s" % failed_b.get("error"))
    wait_for(lambda: not tunnel_exists(NS_A, tun_a), 10, "A TUN removal")
    wait_for(lambda: not tunnel_exists(NS_B, tun_b), 10, "B TUN removal")
    stop_process(initiator, "bridge-a")
    stop_process(responder, "bridge-b")

    summary = {
        "ok": True,
        "evidence_level": "L1-netns",
        "transport": "wss" if MODE == "wss" else "native_udp",
        "mode": MODE,
        "path": final_a.get("path"),
        "network": NETWORK,
        "device_a": device_a,
        "device_b": device_b,
        "tun_a": tun_a,
        "tun_b": tun_b,
        "mtu": MTU,
        "local_addresses_a": final_a.get("local_addresses"),
        "peer_addresses_a": final_a.get("peer_addresses"),
        "ipv4_kernel_ping": "pass",
        "ipv6_kernel_ping": "pass",
        "tcp_over_bridge": "pass",
        "rekey": "pass",
        "revocation": "pass",
        "tun_cleanup": "pass",
        "counters_a": {
            "packets_in": final_a.get("packets_in"),
            "packets_out": final_a.get("packets_out"),
            "bridge_tx_packets": final_a.get("bridge_tx_packets"),
            "bridge_rx_packets": final_a.get("bridge_rx_packets"),
            "packet_drops": final_a.get("packet_drops"),
        },
        "counters_b": {
            "packets_in": final_b.get("packets_in"),
            "packets_out": final_b.get("packets_out"),
            "bridge_tx_packets": final_b.get("bridge_tx_packets"),
            "bridge_rx_packets": final_b.get("bridge_rx_packets"),
            "packet_drops": final_b.get("packet_drops"),
        },
        "note": (
            "two isolated network namespaces on one Linux host; real TUN interfaces, "
            "real kernel ICMP/TCP replies, %s%s. This is not "
            "cross-host, public UDP, or NAT traversal evidence."
            % (
                "WSS relay over a veth pair" if MODE == "wss" else "native UDP over a veth pair",
                " through the native UDP Relay" if MODE == "relay" else "",
            )
        ),
    }
    (ROOT / "logs" / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    if EVIDENCE:
        copy_evidence(Path(EVIDENCE))
    log(json.dumps(summary, indent=2))
    return summary


def copy_evidence(destination):
    destination.mkdir(parents=True, exist_ok=True)
    logs = destination / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    for path in sorted((ROOT / "logs").iterdir()):
        if not path.is_file():
            continue
        # Pairing invites and join requests are bearer material; only their
        # successful outcome is recorded in pairing-summary.json.
        if path.name in {
            "invite.json",
            "join.json",
            "pending.json",
            "approve.json",
            "identity-a.json",
            "identity-b.json",
        }:
            continue
        shutil.copy2(str(path), str(logs / path.name))
    statuses = destination / "status"
    statuses.mkdir(parents=True, exist_ok=True)
    for path in (status_path(ROOT / PROFILE_A, PROFILE_A), status_path(ROOT / PROFILE_B, PROFILE_B)):
        if path.is_file():
            shutil.copy2(str(path), str(statuses / path.name))
    (destination / "environment.txt").write_text(
        "uname:\n%s\n\nip addr:\n%s\n\nip route:\n%s\n\nip netns:\n%s\n\nip link:\n%s\n"
        % (
            run(["uname", "-a"]).stdout,
            run(["ip", "addr"]).stdout,
            run(["ip", "route"]).stdout,
            run(["ip", "netns", "list"]).stdout,
            run(["ip", "link", "show"]).stdout,
        )
    )


def cleanup():
    global http_server
    log("=== cleanup ===")
    if http_server is not None:
        try:
            http_server.terminate()
            http_server.wait(timeout=5)
        except Exception:  # noqa: BLE001
            http_server.kill()
    for process in reversed(processes):
        try:
            stop_process(process, "process")
        except Exception:  # noqa: BLE001
            pass
    for namespace in created_netns:
        run(["ip", "netns", "del", namespace], check=False)
    for link in reversed(created_links):
        run(["ip", "link", "del", link], check=False)
    leftovers = run(["ip", "-o", "link", "show"]).stdout
    for link in (BRIDGE, VETH_A_PEER, VETH_B_PEER):
        if ": %s:" % link in leftovers:
            log("WARNING: leftover link %s" % link)
    namespaces = run(["ip", "netns", "list"]).stdout
    for namespace in created_netns:
        if namespace in namespaces:
            log("WARNING: leftover netns %s" % namespace)


if __name__ == "__main__":
    exit_code = 0
    try:
        main()
    except Exception as error:  # noqa: BLE001 - the dogfood reports the precise failure
        log("DOGFOOD FAILED: %s" % error)
        exit_code = 1
    finally:
        cleanup()
    sys.exit(exit_code)
