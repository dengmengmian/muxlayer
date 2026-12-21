#!/usr/bin/env python3
"""MeshVia P1 cross-host WSS relay dogfood.

Topology:
  - Controller and WSS relay run on qd_dev, bound to 127.0.0.1.
  - The Mac reaches the controller and WSS relay through one SSH local-forward
    session (`-L` only). This makes the test genuinely cross-host, but the WSS
    TLS connection is carried inside SSH, not through a public HTTPS vhost.
  - Node A is the Mac; Node B is qd_dev. Both use real device identities, the
    real controller, the real WSS relay, real TLS verification against a test
    CA, and real Noise XX. No TUN is used in this test.

This is explicitly NOT public WSS ingress evidence and NOT public UDP/NAT
evidence. The public-HTTPS prerequisite is recorded in the report.
"""

import json
import os
import shlex
import traceback
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
NODE = REPO / "target/release/meshvia-p1-node"
REMOTE = os.environ.get("REMOTE", "qd_dev")
REMOTE_ROOT = Path("/tmp/meshvia-wss-cross")
LOCAL_ROOT = Path("/tmp/meshvia-wss-cross-local")
CTRL_PORT = int(os.environ.get("CTRL_PORT", "29651"))
RELAY_PORT = int(os.environ.get("RELAY_PORT", "29653"))
HEALTH_PORT = int(os.environ.get("HEALTH_PORT", "29654"))
WSS_PORT = int(os.environ.get("WSS_PORT", "29655"))
LEASE_TTL = os.environ.get("LEASE_TTL", "10")
HOLD = int(os.environ.get("HOLD", "60"))
RECONNECT_WAIT = int(os.environ.get("RECONNECT_WAIT", "20"))
CONNECT_DEBUG = os.environ.get("CONNECT_DEBUG", "") == "1"
PUBLIC_WSS_URL = os.environ.get("PUBLIC_WSS_URL", "").strip()

JUMP = os.environ.get("JUMP", "")
TUNNEL_PROCESS = None
INITIATOR_PROCESS = None

SSH = [
    "ssh",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ControlMaster=auto",
    "-o",
    "ControlPath=/tmp/meshvia-wss-ssh-%r@%h:%p",
    "-o",
    "ControlPersist=120",
]
SCP = [
    "scp",
    "-q",
    "-o",
    "BatchMode=yes",
    "-o",
    "ControlMaster=auto",
    "-o",
    "ControlPath=/tmp/meshvia-wss-ssh-%r@%h:%p",
    "-o",
    "ControlPersist=120",
]
if JUMP:
    SSH += ["-J", JUMP]
    SCP += ["-J", JUMP]


def log(message):
    print(message, flush=True)


def run(args, check=True, input_text=None):
    result = subprocess.run(
        args,
        input=input_text,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            "command failed (%s): %s\nstdout:\n%s\nstderr:\n%s"
            % (result.returncode, " ".join(args), result.stdout, result.stderr)
        )
    return result


def ssh(script, check=True):
    return run(SSH + [REMOTE, script], check=check)


def ssh_json(script):
    out = ssh(script).stdout
    try:
        return json.loads(out)
    except Exception:
        pass
    for line in reversed(out.strip().splitlines()):
        line = line.strip()
        if line.startswith("{"):
            try:
                return json.loads(line)
            except Exception:
                continue
    raise RuntimeError("no JSON in remote output: %r" % out)


def local_json(args, check=True):
    out = run([str(NODE)] + args, check=check).stdout
    for line in reversed(out.strip().splitlines()):
        line = line.strip()
        if line.startswith("{"):
            return json.loads(line)
    raise RuntimeError("no JSON in local output: %r" % out)


def make_identity():
    ssh(
        "rm -rf %s %s && mkdir -p %s/tls"
        % (REMOTE_ROOT, LOCAL_ROOT, REMOTE_ROOT)
    )
    shutil.rmtree(LOCAL_ROOT, ignore_errors=True)
    (LOCAL_ROOT / "logs").mkdir(parents=True, exist_ok=True)
    (LOCAL_ROOT / "status").mkdir(parents=True, exist_ok=True)
    ext = REMOTE_ROOT / "tls" / "server.ext"
    ssh(
        shlex.join(
            [
                "sh",
                "-c",
                "printf '%s\\n' 'subjectAltName=DNS:localhost,IP:127.0.0.1' "
                "'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=serverAuth' > "
                + shlex.quote(str(ext)),
            ]
        )
    )
    run(
        SSH
        + [
            REMOTE,
            (
                "openssl req -x509 -newkey rsa:2048 -nodes "
                + "-keyout %s/tls/ca.key -out %s/tls/ca.pem -days 2 "
                + "-subj '/CN=MeshVia WSS Cross Test CA'"
            )
            % (REMOTE_ROOT, REMOTE_ROOT),
        ]
    )
    run(
        SSH
        + [
            REMOTE,
            (
                "openssl req -newkey rsa:2048 -nodes "
                + "-keyout %s/tls/server.key -out %s/tls/server.csr "
                + "-subj '/CN=localhost'"
            )
            % (REMOTE_ROOT, REMOTE_ROOT),
        ]
    )
    run(
        SSH
        + [
            REMOTE,
            (
                "openssl x509 -req -in %s/tls/server.csr -CA %s/tls/ca.pem "
                + "-CAkey %s/tls/ca.key -CAcreateserial -out %s/tls/server.pem "
                + "-days 2 -extfile %s/tls/server.ext"
            )
            % (REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT),
        ]
    )
    run(SCP + ["%s:%s/tls/ca.pem" % (REMOTE, REMOTE_ROOT), str(LOCAL_ROOT / "ca.pem")])


def start_services():
    ssh(
        "nohup setsid /tmp/meshvia-wss-bin/meshvia-controller "
        "--listen 127.0.0.1:%d --state %s/controller.json --key %s/controller.key "
        "--relay 127.0.0.1:%d --relay-admin http://127.0.0.1:%d "
        "--relay-wss-url %s "
        "--lease-ttl %s --event-wait-ms 1000 "
        ">%s/controller.log 2>&1 </dev/null & echo $! >%s/controller.pid"
        % (
            CTRL_PORT,
            REMOTE_ROOT,
            REMOTE_ROOT,
            RELAY_PORT,
            HEALTH_PORT,
            PUBLIC_WSS_URL or ("wss://localhost:%d/meshvia/relay" % WSS_PORT),
            LEASE_TTL,
            REMOTE_ROOT,
            REMOTE_ROOT,
        )
    )
    for _ in range(80):
        text = ssh("cat %s/controller.log 2>/dev/null || true" % REMOTE_ROOT).stdout
        if "controller_ready=true" in text:
            break
        time.sleep(0.1)
    else:
        raise RuntimeError("controller did not become ready")
    public = None
    for line in text.splitlines():
        if line.startswith("controller_public="):
            public = line.split("=", 1)[1].strip()
    if not public:
        raise RuntimeError("controller public key missing")
    (LOCAL_ROOT / "controller.pub").write_text(public + "\n")
    start_relay(public)


def start_relay(public):
    if PUBLIC_WSS_URL:
        relay = (
            "nohup setsid /tmp/meshvia-wss-bin/meshvia-relay --listen 127.0.0.1:%d "
            "--health 127.0.0.1:%d --ws-listen 127.0.0.1:%d "
            "--controller-pubkey %s >%s/relay.log 2>&1 </dev/null & echo $! >%s/relay.pid"
            % (
                RELAY_PORT,
                HEALTH_PORT,
                WSS_PORT,
                public,
                REMOTE_ROOT,
                REMOTE_ROOT,
            )
        )
    else:
        relay = (
            "nohup setsid /tmp/meshvia-wss-bin/meshvia-relay --listen 127.0.0.1:%d "
            "--health 127.0.0.1:%d --wss-listen 127.0.0.1:%d "
            "--tls-cert %s/tls/server.pem --tls-key %s/tls/server.key "
            "--controller-pubkey %s >%s/relay.log 2>&1 </dev/null & echo $! >%s/relay.pid"
            % (
                RELAY_PORT,
                HEALTH_PORT,
                WSS_PORT,
                REMOTE_ROOT,
                REMOTE_ROOT,
                public,
                REMOTE_ROOT,
                REMOTE_ROOT,
            )
        )
    ssh(relay)
    time.sleep(0.5)


def stop_relay():
    ssh("kill $(cat %s/relay.pid 2>/dev/null) 2>/dev/null || true" % REMOTE_ROOT, check=False)
    time.sleep(0.5)


def start_tunnel():
    global TUNNEL_PROCESS
    forwards = [
        "-N",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ServerAliveInterval=15",
        "-L",
        "%d:127.0.0.1:%d" % (CTRL_PORT, CTRL_PORT),
    ]
    if not PUBLIC_WSS_URL:
        forwards += ["-L", "%d:127.0.0.1:%d" % (WSS_PORT, WSS_PORT)]
    forwards.append(REMOTE)
    process = subprocess.Popen(
        SSH + forwards,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    for _ in range(100):
        result = run(
            ["curl", "--noproxy", "*", "-sS", "--max-time", "1",
             "http://127.0.0.1:%d/healthz" % CTRL_PORT],
            check=False,
        )
        if result.returncode == 0:
            TUNNEL_PROCESS = process
            return process
        time.sleep(0.1)
    process.kill()
    raise RuntimeError("SSH controller tunnel did not become ready")


def node_args(state_dir, profile, controller_url, public):
    return [
        "--store",
        "file",
        "--state-dir",
        str(state_dir),
        "--profile",
        profile,
        "--controller",
        controller_url,
        "--controller-pubkey",
        public,
    ]


def parse_identity(result):
    for line in reversed(result.stdout.strip().splitlines()):
        if line.strip().startswith("{"):
            return json.loads(line)["identity"]
    raise RuntimeError("identity JSON missing")


def remote_node(args):
    return ssh_json(
        "/tmp/meshvia-wss-bin/meshvia-p1-node " + " ".join(shlex.quote(a) for a in args)
    )


def wait_status_local(path, seconds=20, underlay=None):
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            value = json.loads(Path(path).read_text())
        except Exception:
            value = {}
        if value.get("state") == "connected" and (underlay is None or value.get("underlay") == underlay):
            return value
        time.sleep(0.1)
    raise RuntimeError("local status did not become connected: %s" % path)


def wait_status_remote(path, seconds=20, underlay=None):
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            value = ssh_json("cat %s" % path)
        except Exception:
            value = {}
        if value.get("state") == "connected" and (underlay is None or value.get("underlay") == underlay):
            return value
        time.sleep(0.5)
    raise RuntimeError("remote status did not become connected: %s" % path)


def main():
    if not NODE.is_file():
        raise SystemExit("missing %s; run cargo build -p meshvia-p1-node --release" % NODE)
    for tool in ("ssh", "scp", "curl", "openssl"):
        if shutil.which(tool) is None:
            raise SystemExit("missing tool: %s" % tool)

    make_identity()
    start_services()
    public = (LOCAL_ROOT / "controller.pub").read_text().strip()
    tunnel = start_tunnel()
    log("=== tunnel ready; controller/relay on %s ===" % REMOTE)

    a_dir = LOCAL_ROOT / "a"
    b_dir = REMOTE_ROOT / "b"
    a_args = node_args(a_dir, "cross-a", "http://127.0.0.1:%d" % CTRL_PORT, public)
    b_args = node_args(b_dir, "cross-b", "http://127.0.0.1:%d" % CTRL_PORT, public)
    ssh("mkdir -p %s" % b_dir)

    a_id = parse_identity(run([str(NODE), "identity", "init"] + a_args))
    b_identity = remote_node(["identity", "init"] + b_args)
    b_id = b_identity["identity"]
    log("A=%s B=%s" % (a_id, b_id))

    network = local_json(
        ["network", "create", "--name", "WSS Cross Network", "--device-name", "Mac A"] + a_args
    )["network"]["network_id"]
    invite = local_json(["invite", "--network", network] + a_args)["invite_code"]
    remote_node(
        ["join", "--invite", invite, "--name", "qd_dev_B", "--no-wait"] + b_args
    )
    pending = local_json(["pending", "--network", network] + a_args)["pending"][0]["pending_id"]
    local_json(["approve", "--network", network, "--pending", pending] + a_args)
    members = remote_node(["members", "--network", network] + b_args)
    if len(members["members"]["members"]) != 2:
        raise RuntimeError("B does not see exactly two members")

    ca_remote = "%s/tls/ca.pem" % REMOTE_ROOT
    ca_local = str(LOCAL_ROOT / "ca.pem")
    ca_args_remote = "" if PUBLIC_WSS_URL else "--relay-ca %s" % ca_remote
    ca_args_local = [] if PUBLIC_WSS_URL else ["--relay-ca", ca_local]
    responder_log = REMOTE_ROOT / "b.log"
    debug_prefix = "env MESHVIA_CONNECT_DEBUG=1 " if CONNECT_DEBUG else ""
    ssh(
        "nohup setsid " + debug_prefix + "/tmp/meshvia-wss-bin/meshvia-p1-node connect "
        "--network %s --peer %s --wait --no-direct --relay-transport wss "
        "%s --revocation-poll 1 --hold 45 --rekey-after 5 "
        "--state-dir %s --profile cross-b --store file --controller http://127.0.0.1:%d "
        "--controller-pubkey %s >%s 2>&1 </dev/null & echo $! >%s/b.pid"
        % (
            network,
            a_id,
            ca_args_remote,
            b_dir,
            CTRL_PORT,
            public,
            responder_log,
            REMOTE_ROOT,
        )
    )
    time.sleep(0.5)
    global INITIATOR_PROCESS
    a_log = LOCAL_ROOT / "logs" / "a.log"
    initiator = subprocess.Popen(
        [
            str(NODE),
            "connect",
            "--network",
            network,
            "--peer",
            b_id,
            "--no-direct",
            "--relay-transport",
            "wss",
            *ca_args_local,
            "--revocation-poll",
            "1",
            "--hold",
            str(HOLD),
            "--rekey-after",
            "5",
            "--data",
            "cross-host-wss-payload",
        ]
        + a_args,
        stdout=open(a_log, "w"),
        stderr=subprocess.STDOUT,
        env={
            **os.environ,
            **({"MESHVIA_CONNECT_DEBUG": "1"} if CONNECT_DEBUG else {}),
        },
    )
    INITIATOR_PROCESS = initiator
    a_status_path = a_dir / "cross-a.status.json"
    b_status_path = b_dir / "cross-b.status.json"
    a_status = wait_status_local(a_status_path, 25, "wss")
    b_status = wait_status_remote(str(b_status_path), 25, "wss")
    log(
        "connected: A=%s B=%s endpoint=%s"
        % (a_status.get("path"), b_status.get("path"), a_status.get("endpoint"))
    )
    if a_status.get("path") != "relayed" or b_status.get("path") != "relayed":
        raise RuntimeError("expected relayed paths")
    if a_status.get("session_id") != b_status.get("session_id"):
        raise RuntimeError("session ids differ")

    time.sleep(6)
    health = ssh_json(
        "curl -sS http://127.0.0.1:%d/healthz" % HEALTH_PORT
    )
    (LOCAL_ROOT / "logs" / "relay-health-before-restart.json").write_text(
        json.dumps(health, indent=2) + "\n"
    )
    if health.get("wss_messages", 0) <= 0 or health.get("wss_connections", 0) < 2:
        raise RuntimeError("WSS relay did not carry two peers: %s" % health)
    before = json.loads(Path(a_status_path).read_text())
    if before.get("tx_bytes", 0) <= 0 or before.get("rx_bytes", 0) <= 0:
        raise RuntimeError("session byte counters did not advance: %s" % before)

    log("=== relay restart / WSS reconnect ===")
    stop_relay()
    start_relay(public)
    deadline = time.time() + RECONNECT_WAIT
    recovered = None
    while time.time() < deadline:
        current = json.loads(Path(a_status_path).read_text())
        if current.get("state") == "connected" and current.get("wss_reconnects", 0) > 0:
            recovered = current
            break
        time.sleep(0.2)
    if recovered is None:
        raise RuntimeError(
            "WSS did not reconnect after relay restart: %s"
            % json.loads(Path(a_status_path).read_text())
        )
    time.sleep(2)
    rtt = recovered.get("rtt_ms")
    log("reconnected: wss_reconnects=%s rtt_ms=%s" % (recovered.get("wss_reconnects"), rtt))

    log("=== revocation ===")
    revoked = local_json(
        ["revoke", "--network", network, "--device", b_id] + a_args
    )
    (LOCAL_ROOT / "logs" / "revoke.json").write_text(json.dumps(revoked, indent=2) + "\n")
    deadline = time.time() + 20
    failed_a = None
    while time.time() < deadline:
        value = json.loads(Path(a_status_path).read_text())
        if value.get("state") == "failed":
            failed_a = value
            break
        time.sleep(0.2)
    if failed_a is None:
        raise RuntimeError("A did not fail closed after revocation")
    # The responder writes a failed status asynchronously; poll the file directly.
    failed_b = None
    deadline = time.time() + 20
    while time.time() < deadline:
        value = ssh_json("cat %s" % b_status_path)
        if value.get("state") == "failed":
            failed_b = value
            break
        time.sleep(0.2)
    if failed_b is None:
        raise RuntimeError("B did not fail closed after revocation")
    if failed_a.get("error", {}).get("code") != 4103 or failed_b.get("error", {}).get("code") != 4103:
        raise RuntimeError("revocation codes: A=%s B=%s" % (failed_a.get("error"), failed_b.get("error")))

    initiator.wait(timeout=10)
    summary = {
        "ok": True,
        "evidence_level": "L2-cross-host-public-wss" if PUBLIC_WSS_URL else "L2-cross-host-wss-over-ssh-tunnel",
        "topology": (
            "Mac node A <-> qd_dev node B; controller and plaintext WS relay on qd_dev loopback; "
            "public TLS/WebSocket ingress through the existing test-api.qingduwenku.net nginx vhost"
            if PUBLIC_WSS_URL
            else "Mac node A <-> qd_dev node B; controller and WSS relay on qd_dev; controller/WSS reach the Mac through SSH local forwards"
        ),
        "public_wss_ingress": bool(PUBLIC_WSS_URL),
        "network": network,
        "device_a": a_id,
        "device_b": b_id,
        "path": a_status.get("path"),
        "underlay": a_status.get("underlay"),
        "endpoint": a_status.get("endpoint"),
        "session_id": a_status.get("session_id"),
        "rtt_ms": recovered.get("rtt_ms"),
        "tx_bytes": recovered.get("tx_bytes"),
        "rx_bytes": recovered.get("rx_bytes"),
        "wss_reconnects_after_relay_restart": recovered.get("wss_reconnects"),
        "relay_health_before_restart": health,
        "revocation": "pass",
        "revocation_codes": {"a": failed_a.get("error"), "b": failed_b.get("error")},
        "note": (
            "Real cross-host identities, controller, WSS relay, TLS verification, Noise XX, "
            "rekey, relay restart and revocation. Public TLS/WebSocket ingress is the existing "
            "test-api.qingduwenku.net nginx vhost; UDP/NAT traversal is still not tested."
            if PUBLIC_WSS_URL
            else "Real cross-host identities, controller, WSS relay, TLS verification, Noise XX, "
            "rekey, relay restart and revocation. The TLS/TCP connection is carried inside an "
            "SSH local forward; this is not public HTTPS ingress or NAT traversal evidence."
        ),
    }
    (LOCAL_ROOT / "logs" / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    log(json.dumps(summary, indent=2))

    # Copy non-secret status/log files for evidence.
    for name in ("cross-a.status.json",):
        path = a_dir / name
        if path.is_file():
            shutil.copy2(path, LOCAL_ROOT / "status" / name)
    for name in ("cross-b.status.json",):
        run(SCP + ["%s:%s/%s" % (REMOTE, b_dir, name), str(LOCAL_ROOT / "status" / name)], check=False)
    run(
        SCP
        + [
            "%s:%s/controller.log" % (REMOTE, REMOTE_ROOT),
            str(LOCAL_ROOT / "logs" / "controller.log"),
        ],
        check=False,
    )
    run(
        SCP
        + ["%s:%s/relay.log" % (REMOTE, REMOTE_ROOT), str(LOCAL_ROOT / "logs" / "relay.log")],
        check=False,
    )
    run(SCP + ["%s:%s" % (REMOTE, responder_log), str(LOCAL_ROOT / "logs" / "b.log")], check=False)
    tunnel.terminate()
    TUNNEL_PROCESS = None
    ssh("kill $(cat %s/b.pid 2>/dev/null) 2>/dev/null || true" % REMOTE_ROOT, check=False)
    return summary


if __name__ == "__main__":
    tunnel_process = None
    initiator_process = None
    try:
        summary = main()
    except Exception as error:  # noqa: BLE001 - dogfood reports the precise failure
        traceback.print_exc()
        log("DOGFOOD FAILED: %s" % error)
        sys.exit(1)
    finally:
        for process in (INITIATOR_PROCESS, TUNNEL_PROCESS):
            if process is not None:
                try:
                    process.terminate()
                except Exception:
                    pass
        run(SSH + [REMOTE, "kill $(cat %s/relay.pid 2>/dev/null) 2>/dev/null || true; kill $(cat %s/controller.pid 2>/dev/null) 2>/dev/null || true; kill $(cat %s/b.pid 2>/dev/null) 2>/dev/null || true" % (REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT)], check=False)
