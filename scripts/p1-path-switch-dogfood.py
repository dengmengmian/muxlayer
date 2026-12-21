#!/usr/bin/env python3
"""MeshVia P1 path-switch dogfood on one Linux host.

Reuses the proven L1-netns harness in p1-ip-bridge-dogfood.py and forces the
following sequence with real TUN interfaces and a real veth underlay:

    Direct UDP  --block peer UDP-->  UDP Relay
                --block relay UDP--> WSS Relay
                --unblock peer UDP + stop the relay-->  Direct UDP

The session is established over Direct first, so the peer's authenticated
direct address is remembered. Every transition is driven by the existing
keepalive/path-failure policy; no status file is written by this harness.

Run as root on the Linux test host:

    BIN=/tmp/meshvia-crosshost-bin \
    python3 scripts/p1-path-switch-dogfood.py
"""

import importlib.util
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

BASE_SCRIPT = Path(os.environ.get("BASE_SCRIPT", "/tmp/p1-ip-bridge-dogfood.py"))
ROOT = Path(os.environ.get("ROOT", "/tmp/meshvia-path-switch"))
EVIDENCE = Path(os.environ.get("EVIDENCE", "/tmp/meshvia-path-switch-evidence"))
BIN = Path(os.environ.get("BIN", "/tmp/meshvia-crosshost-bin"))
HOLD = os.environ.get("HOLD", "300")
REKEY_AFTER = os.environ.get("REKEY_AFTER", "4")

os.environ["ROOT"] = str(ROOT)
os.environ["BIN"] = str(BIN)
os.environ["MODE"] = "wss"  # valid value at import; overridden below
os.environ["SCENARIO"] = "revoke"
os.environ["HOLD"] = HOLD
os.environ["EVIDENCE"] = ""
os.environ["PAUSE_BEFORE_REVOKE"] = "0"

spec = importlib.util.spec_from_file_location("bridge_dogfood", str(BASE_SCRIPT))
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)
base.MODE = "switch"


def log(message):
    print(message, flush=True)


def stage_snapshot(a_path, b_path, name):
    a = base.read_json(a_path)
    b = base.read_json(b_path)
    snapshot = {
        "stage": name,
        "at": time.time(),
        "a": {
            key: a.get(key)
            for key in (
                "state", "path", "underlay", "path_switches", "path_generation",
                "last_path_switch_reason", "epoch", "rekeys_completed",
                "wss_reconnects", "wss_error", "packets_in", "packets_out",
                "bridge_tx_packets", "bridge_rx_packets", "packet_drops",
                "decrypt_failures", "invalid_frames", "relay_ticket",
                "session_id", "error",
            )
        },
        "b": {
            key: b.get(key)
            for key in (
                "state", "path", "underlay", "path_switches", "path_generation",
                "last_path_switch_reason", "epoch", "rekeys_completed",
                "wss_reconnects", "wss_error", "packets_in", "packets_out",
                "bridge_tx_packets", "bridge_rx_packets", "packet_drops",
                "decrypt_failures", "invalid_frames", "relay_ticket",
                "session_id", "error",
            )
        },
    }
    (ROOT / "logs" / ("stage-%s.json" % name)).write_text(json.dumps(snapshot, indent=2) + "\n")
    log("stage %s: A=%s/%s switches=%s reason=%s | B=%s/%s switches=%s reason=%s"
        % (name, snapshot["a"]["path"], snapshot["a"]["underlay"],
           snapshot["a"]["path_switches"], snapshot["a"]["last_path_switch_reason"],
           snapshot["b"]["path"], snapshot["b"]["underlay"],
           snapshot["b"]["path_switches"], snapshot["b"]["last_path_switch_reason"]))
    return snapshot


def wait_path(a_path, b_path, path, underlay, timeout, description):
    return base.wait_for(
        lambda: (
            base.read_json(a_path).get("path") == path
            and base.read_json(b_path).get("path") == path
            and base.read_json(a_path).get("underlay") == underlay
            and base.read_json(b_path).get("underlay") == underlay
        ),
        timeout,
        description,
    )


def iptables(ns, args, check=True):
    return base.run_in_ns(ns, ["iptables"] + args, check=check)


def block_peer_udp():
    for ns, peer in ((base.NS_A, base.UNDERLAY_B), (base.NS_B, base.UNDERLAY_A)):
        iptables(ns, ["-I", "OUTPUT", "-p", "udp", "-d", peer, "-j", "DROP"])
        iptables(ns, ["-I", "INPUT", "-p", "udp", "-s", peer, "-j", "DROP"])
    log("blocked direct UDP between the two netns")


def unblock_peer_udp():
    for ns, peer in ((base.NS_A, base.UNDERLAY_B), (base.NS_B, base.UNDERLAY_A)):
        iptables(ns, ["-D", "OUTPUT", "-p", "udp", "-d", peer, "-j", "DROP"], check=False)
        iptables(ns, ["-D", "INPUT", "-p", "udp", "-s", peer, "-j", "DROP"], check=False)
    log("unblocked direct UDP between the two netns")


def block_relay_udp():
    for ns in (base.NS_A, base.NS_B):
        iptables(ns, ["-I", "OUTPUT", "-p", "udp", "-d", base.UNDERLAY_ROOT, "-j", "DROP"])
        iptables(ns, ["-I", "INPUT", "-p", "udp", "-s", base.UNDERLAY_ROOT, "-j", "DROP"])
    log("blocked UDP relay path to %s" % base.UNDERLAY_ROOT)


def start_services():
    log("=== controller/relay (UDP relay + WSS) ===")
    ca_cert, server_cert, server_key = base.make_wss_identity(ROOT)
    controller_log = ROOT / "logs" / "controller.log"
    controller_args = [
        str(BIN / "meshvia-controller"),
        "--listen", "%s:%d" % (base.UNDERLAY_ROOT, base.CTRL_PORT),
        "--state", str(ROOT / "controller.json"),
        "--key", str(ROOT / "controller.key"),
        "--relay", "%s:%d" % (base.UNDERLAY_ROOT, base.RELAY_PORT),
        "--relay-admin", "http://%s:%d" % (base.UNDERLAY_ROOT, base.HEALTH_PORT),
        "--relay-wss-url", "wss://%s:%d/meshvia/relay" % (base.UNDERLAY_ROOT, base.WSS_PORT),
        "--lease-ttl", "10",
        "--event-wait-ms", "1000",
    ]
    ticket_ttl = os.environ.get("RELAY_TICKET_TTL")
    if ticket_ttl:
        controller_args += ["--relay-ticket-ttl", ticket_ttl]
    controller = base.spawn(controller_args, controller_log)
    base.wait_for(
        lambda: "controller_ready=true" in controller_log.read_text(), 20, "controller readiness"
    )
    public = None
    for line in controller_log.read_text().splitlines():
        if line.startswith("controller_public="):
            public = line.split("=", 1)[1].strip()
    if not public:
        raise RuntimeError("controller public key missing")
    base.CONTROLLER_PUBLIC = public
    relay_log = ROOT / "logs" / "relay.log"
    relay = base.spawn(
        [
            str(BIN / "meshvia-relay"),
            "--listen", "%s:%d" % (base.UNDERLAY_ROOT, base.RELAY_PORT),
            "--health", "%s:%d" % (base.UNDERLAY_ROOT, base.HEALTH_PORT),
            "--wss-listen", "%s:%d" % (base.UNDERLAY_ROOT, base.WSS_PORT),
            "--tls-cert", str(server_cert),
            "--tls-key", str(server_key),
            "--controller-pubkey", public,
        ],
        relay_log,
    )
    time.sleep(0.5)
    return public, ca_cert, controller, relay


def start_bridge(namespace, profile, local_ip, peer_ip, peer_device, wait, label):
    args = [
        "ip", "netns", "exec", namespace,
        str(BIN / "meshvia-p1-node"), "connect",
        "--network", base.NETWORK,
        "--peer", peer_device,
        "--bridge",
        "--local-ip", local_ip,
        "--peer-ip", peer_ip,
        "--mtu", str(base.MTU),
        "--hold", HOLD,
        "--revocation-poll", "1",
        "--rekey-after", REKEY_AFTER,
        "--rekey-packets", "100000",
        "--underlay", "native_udp",
        "--relay-ca", str(ROOT / "tls" / "ca.pem"),
    ]
    if wait:
        args.append("--wait")
    args += base.node_args(ROOT, profile)
    return base.spawn(args, ROOT / "logs" / ("%s.log" % label))


def main():
    global ROOT
    base.require_root()
    base.require_binaries()
    if ROOT.exists():
        shutil.rmtree(str(ROOT))
    ROOT.mkdir(parents=True)
    (ROOT / "logs").mkdir()
    if EVIDENCE.exists():
        shutil.rmtree(str(EVIDENCE))
    EVIDENCE.mkdir(parents=True)

    summary = {"ok": False, "stages": [], "evidence_level": "L1-netns"}
    try:
        base.setup_netns()
        _public, _ca, _controller, relay = start_services()
        network, device_a, device_b = base.pair(ROOT)
        base.NETWORK = network
        summary.update({"network": network, "device_a": device_a, "device_b": device_b})

        log("=== start bridges (auto, Direct expected first) ===")
        responder = start_bridge(
            base.NS_B, base.PROFILE_B,
            base.TUN_V6[1] + "," + base.TUN_V4[1],
            base.TUN_V6[0] + "," + base.TUN_V4[0],
            device_a, True, "bridge-b",
        )
        time.sleep(0.5)
        initiator = start_bridge(
            base.NS_A, base.PROFILE_A,
            base.TUN_V6[0] + "," + base.TUN_V4[0],
            base.TUN_V6[1] + "," + base.TUN_V4[1],
            device_b, False, "bridge-a",
        )
        a_path = base.status_path(ROOT / base.PROFILE_A, base.PROFILE_A)
        b_path = base.status_path(ROOT / base.PROFILE_B, base.PROFILE_B)
        base.await_status(a_path, "connected", 30, tun_required=True)
        base.await_status(b_path, "connected", 30, tun_required=True)
        wait_path(a_path, b_path, "direct", "native_udp", 20, "initial direct path")
        summary["stages"].append(stage_snapshot(a_path, b_path, "direct-initial"))

        log("=== continuous TUN ping ===")
        ping_log = ROOT / "logs" / "ping-continuous.txt"
        ping = base.spawn(
            ["ip", "netns", "exec", base.NS_A, "ping", "-i", "0.5", "-W", "1", base.TUN_V4[1]],
            ping_log,
        )

        log("=== block direct UDP; expect UDP relay ===")
        block_peer_udp()
        wait_path(a_path, b_path, "relayed", "native_udp", 40, "UDP relay after direct block")
        summary["stages"].append(stage_snapshot(a_path, b_path, "udp-relay"))

        log("=== block UDP relay; expect WSS relay ===")
        block_relay_udp()
        wait_path(a_path, b_path, "relayed", "wss", 60, "WSS relay after relay block")
        summary["stages"].append(stage_snapshot(a_path, b_path, "wss-relay"))

        log("=== unblock direct and stop WSS relay; expect Direct ===")
        unblock_peer_udp()
        base.stop_process(relay, "relay")
        wait_path(a_path, b_path, "direct", "native_udp", 60, "direct recovery after WSS stop")
        summary["stages"].append(stage_snapshot(a_path, b_path, "direct-recovered"))

        log("=== rekey on the recovered direct path ===")
        before_a = base.read_json(a_path)
        before_b = base.read_json(b_path)

        def rekeyed():
            a = base.read_json(a_path)
            b = base.read_json(b_path)
            return (
                a.get("state") == "connected"
                and b.get("state") == "connected"
                and a.get("epoch", 0) > before_a.get("epoch", 0)
                and b.get("epoch", 0) > before_b.get("epoch", 0)
                and a.get("rekeys_completed", 0) > before_a.get("rekeys_completed", 0)
                and b.get("rekeys_completed", 0) > before_b.get("rekeys_completed", 0)
            )

        for _ in range(30):
            base.run_in_ns(base.NS_A, ["ping", "-c", "1", "-W", "1", base.TUN_V4[1]], check=False)
            if rekeyed():
                break
            time.sleep(0.5)
        base.wait_for(rekeyed, 10, "rekey after direct recovery")
        summary["stages"].append(stage_snapshot(a_path, b_path, "direct-after-rekey"))

        base.stop_process(ping, "continuous ping", timeout=5)
        ping_text = ping_log.read_text()
        summary["ping"] = ping_text[-4000:]

        log("=== revoke peer (4103) ===")
        a_args = base.node_args(ROOT, base.PROFILE_A)
        revoke = base.run_in_ns(
            base.NS_A,
            [str(BIN / "meshvia-p1-node"), "revoke", "--network", network,
             "--device", device_b] + a_args,
            check=False,
        )
        (ROOT / "logs" / "revoke.json").write_text(revoke.stdout + revoke.stderr)
        log("revoke response: %s" % (revoke.stdout.strip() or revoke.stderr.strip()))
        base.wait_for(lambda: base.read_json(a_path).get("state") == "failed", 20, "A revocation")
        base.wait_for(lambda: base.read_json(b_path).get("state") == "failed", 20, "B revocation")
        revoked_a = base.read_json(a_path)
        revoked_b = base.read_json(b_path)
        summary["revocation_codes"] = {
            "a": (revoked_a.get("error") or {}).get("code"),
            "b": (revoked_b.get("error") or {}).get("code"),
        }
        if summary["revocation_codes"] != {"a": 4103, "b": 4103}:
            raise RuntimeError("revocation codes: %r" % summary["revocation_codes"])
        summary["stages"].append(stage_snapshot(a_path, b_path, "revoked"))
        summary["ok"] = True
    finally:
        try:
            base.cleanup()
        except Exception as error:  # noqa: BLE001
            log("cleanup error: %r" % (error,))
        summary["finished_at"] = time.time()
        (ROOT / "logs" / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
        # Never publish test private keys or bearer tokens. The identity init
        # output contains the private seed; the invite output contains the
        # bearer invite code. Stage snapshots and public member records are
        # sufficient evidence.
        excluded = {
            "identity-a.json",
            "identity-b.json",
            "invite.json",
            "join.json",
            "pending.json",
        }
        for item in (ROOT / "logs").iterdir():
            if item.is_file() and item.name not in excluded:
                shutil.copy2(str(item), str(EVIDENCE / item.name))
    log(json.dumps({k: v for k, v in summary.items() if k != "ping"}, indent=2))
    return 0 if summary.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main())
