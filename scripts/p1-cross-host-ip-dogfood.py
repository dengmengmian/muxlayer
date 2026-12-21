#!/usr/bin/env python3
"""MeshVia P1 cross-host WSS IP data-plane dogfood.

Topology:

    macOS kernel -> utun -> MeshRuntime -> Noise -> public 443/WSS
        -> nginx (test-api.qingduwenku.net) -> relay (qd_dev loopback)
        -> qd_dev peer -> MeshRuntime -> Linux TUN -> Linux kernel

The controller is reached through an SSH local forward. That is a control-plane
shortcut only: all peer data (Noise frames and IP packets) goes through the
public WSS URL. The Mac UTUN is opened by a small root wrapper because macOS
requires root for utun; the wrapper mirrors the root-only status file to a
user-readable copy so the harness and the Tauri UI can observe real counters.

This script orchestrates the test in resumable steps so a failure leaves the
environment available for diagnosis:

    prepare              preflight, nginx location, services, tunnel, pairing
    start                start qd_dev responder and Mac initiator with --bridge
    data                 IPv4/IPv6 kernel ping and TCP/HTTP in both directions
    rekey                wait for an active rekey while traffic continues
    relay-restart        restart the relay and measure WSS recovery
    controller-outage    short controller outage, then lease expiry (4118)
    revoke               revoke the peer and require 4103 on both ends
    stop                 stop processes, restore nginx, clean interfaces

Every step appends raw evidence under EVIDENCE (default
/tmp/meshvia-crosshost-evidence). The final report is written by the operator
after reviewing the raw output; this harness never invents a PASS.
"""

import hashlib
import json
import os
import shlex
import shutil
import signal
import subprocess
import sys
import time
import traceback
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
NODE = REPO / "target/release/meshvia-p1-node"
REMOTE = os.environ.get("REMOTE", "qd_dev")
ROOT = Path(os.environ.get("ROOT", "/tmp/meshvia-crosshost"))
EVIDENCE = Path(os.environ.get("EVIDENCE", "/tmp/meshvia-crosshost-evidence"))
REMOTE_ROOT = Path(os.environ.get("REMOTE_ROOT", "/tmp/meshvia-crosshost"))
REMOTE_BIN = Path(os.environ.get("REMOTE_BIN", "/tmp/meshvia-crosshost-bin"))
PUBLIC_WSS_URL = os.environ.get(
    "PUBLIC_WSS_URL", "wss://test-api.qingduwenku.net/meshvia/relay"
)
PUBLIC_HOST = os.environ.get("PUBLIC_HOST", "test-api.qingduwenku.net")
PUBLIC_IP = os.environ.get("PUBLIC_IP", "114.55.114.139")
ROUTE_GATEWAY = os.environ.get("ROUTE_GATEWAY", "172.20.54.1")
NGINX_CONF = os.environ.get(
    "NGINX_CONF", "/etc/nginx/conf.d/test-api.qingduwenku.net.conf"
)
CTRL_PORT = int(os.environ.get("CTRL_PORT", "29651"))
RELAY_PORT = int(os.environ.get("RELAY_PORT", "29653"))
HEALTH_PORT = int(os.environ.get("HEALTH_PORT", "29654"))
WS_PORT = int(os.environ.get("WS_PORT", "19531"))
HTTP4_REMOTE = int(os.environ.get("HTTP4_REMOTE", "18080"))
HTTP6_REMOTE = int(os.environ.get("HTTP6_REMOTE", "18081"))
HTTP4_LOCAL = int(os.environ.get("HTTP4_LOCAL", "18082"))
HTTP6_LOCAL = int(os.environ.get("HTTP6_LOCAL", "18083"))
LEASE_TTL = int(os.environ.get("LEASE_TTL", "10"))
HOLD = int(os.environ.get("HOLD", "1800"))
REKEY_AFTER = os.environ.get("REKEY_AFTER", "5")
TRANSPORT = os.environ.get("TRANSPORT", "wss")
if TRANSPORT not in ("wss", "auto"):
    raise SystemExit("TRANSPORT must be wss or auto")
SCENARIO = os.environ.get("SCENARIO", "full")
A_ADDR4 = "10.213.77.1"
B_ADDR4 = "10.213.77.2"
A_ADDR6 = "fd7d:213:77::1"
B_ADDR6 = "fd7d:213:77::2"

SSH = [
    "ssh",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ControlMaster=auto",
    "-o",
    "ControlPath=/tmp/meshvia-crosshost-ssh-%r@%h:%p",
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
    "ControlPath=/tmp/meshvia-crosshost-ssh-%r@%h:%p",
    "-o",
    "ControlPersist=120",
]

TUNNEL = None
HTTP_SERVERS = []


def log(message):
    print(message, flush=True)


def run(args, check=True, input_text=None, timeout=None):
    result = subprocess.run(
        args,
        input=input_text,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=timeout,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            "command failed (%s): %s\nstdout:\n%s\nstderr:\n%s"
            % (result.returncode, " ".join(args), result.stdout, result.stderr)
        )
    return result


def ssh(script, check=True, timeout=60):
    return run(SSH + [REMOTE, script], check=check, timeout=timeout)


def ssh_json(script):
    out = ssh(script).stdout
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


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def evidence_dir(name):
    path = EVIDENCE / name
    path.mkdir(parents=True, exist_ok=True)
    return path


def write_text(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    return path


def write_json(path, value):
    return write_text(path, json.dumps(value, indent=2) + "\n")


def state_path():
    return ROOT / "state.json"


def load_state():
    path = state_path()
    if not path.is_file():
        raise SystemExit("no prepared state; run `prepare` first")
    return json.loads(path.read_text())


def save_state(state):
    ROOT.mkdir(parents=True, exist_ok=True)
    write_json(state_path(), state)


def require_tools():
    for tool in ("ssh", "scp", "curl", "ping", "ping6", "openssl"):
        if shutil.which(tool) is None:
            raise SystemExit("missing local tool: %s" % tool)


def remote_pid_running(pid_file):
    result = ssh("test -f %s && kill -0 $(cat %s) 2>/dev/null" % (pid_file, pid_file), check=False)
    return result.returncode == 0


def wait_until(predicate, timeout, description, interval=0.25):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            value = predicate()
            last = value
            if value:
                return value
        except Exception as error:  # noqa: BLE001 - the caller decides
            last = error
        time.sleep(interval)
    raise RuntimeError("timed out waiting for %s (last=%r)" % (description, last))


def read_status_local(profile):
    path = ROOT / "a" / ("%s.status.json" % profile)
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text())
    except Exception:
        return None


def read_status_remote(profile):
    try:
        return ssh_json("cat %s/b/%s.status.json 2>/dev/null || true" % (REMOTE_ROOT, profile))
    except Exception:
        return None


def read_status_remote_safe(profile):
    result = ssh("cat %s/b/%s.status.json 2>/dev/null || true" % (REMOTE_ROOT, profile), check=False)
    text = result.stdout.strip()
    if not text:
        return None
    try:
        return json.loads(text)
    except Exception:
        return None


def cmd_prepare():
    require_tools()
    for path in (ROOT, EVIDENCE):
        path.mkdir(parents=True, exist_ok=True)
    evidence_dir("baseline")
    evidence_dir("environment-before")
    evidence_dir("nginx")

    if not NODE.is_file():
        raise SystemExit("missing %s; build it first" % NODE)

    stale = run(
        ["bash", "-lc", "pgrep -fl '[m]eshvia-p1-node connect.*cross-a' || true; "
         "netstat -rn -f inet | grep -E '10\\.213\\.77|114\\.55\\.114\\.139 +[0-9.]+ +UH' || true; "
         "netstat -rn -f inet6 | grep 'fd7d:213:77' || true"],
        check=False,
    ).stdout.strip()
    if stale:
        raise SystemExit("stale Mac test process/route; clean up first:\n%s" % stale)
    remote_stale = ssh(
        "ip -br link show type tun 2>/dev/null || true; "
        "ip addr | grep -E '10\\.213\\.77|fd7d:213:77' || true; "
        "pgrep -af '[m]eshvia-p1-node connect' || true"
    ).stdout.strip()
    if remote_stale:
        raise SystemExit("stale qd_dev test process/interface; clean up first:\n%s" % remote_stale)

    log("=== preflight ===")
    before = run(["bash", "-lc", "sw_vers; uname -a; ifconfig; netstat -rn -f inet; "
                  "netstat -rn -f inet6; scutil --dns; scutil --proxy"], check=True).stdout
    write_text(EVIDENCE / "environment-before" / "mac.txt", before)

    remote_before = ssh(
        "set -u; uname -a; cat /etc/os-release; ip -br addr; ip route; ip -6 route; "
        "ss -ltnup; nginx -t 2>&1; pgrep -a nginx || true; "
        "ip -br link show type tun || true; "
        "ip addr | grep -E '10.213|fd7d:213' || true"
    ).stdout
    write_text(EVIDENCE / "environment-before" / "qd-dev.txt", remote_before)

    if not ssh("test -x %s/meshvia-p1-node" % REMOTE_BIN, check=False).returncode == 0:
        raise SystemExit("remote binaries missing in %s" % REMOTE_BIN)
    for binary in ("meshvia-p1-node", "meshvia-controller", "meshvia-relay"):
        log("remote sha256 %s %s" % (binary, ssh("sha256sum %s/%s" % (REMOTE_BIN, binary)).stdout.strip()))
    log("local sha256 meshvia-p1-node %s" % sha256(NODE))

    # No stale test resources.
    for name in ("a", "b", "logs", "status", "gui", "state.json", "stop-a", "a.pid"):
        target = ROOT / name
        if target.is_dir():
            shutil.rmtree(target, ignore_errors=True)
        elif target.exists():
            target.unlink()
    ssh(
        "rm -rf %s; mkdir -p %s/logs %s/b" % (REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT)
    )
    (ROOT / "logs").mkdir(parents=True, exist_ok=True)
    (ROOT / "status").mkdir(parents=True, exist_ok=True)
    (ROOT / "gui").mkdir(parents=True, exist_ok=True)

    log("=== nginx WSS location ===")
    backup = "/root/meshvia-crosshost-nginx-%d" % int(time.time())
    ssh("mkdir -p %s && cp -a %s %s/" % (backup, NGINX_CONF, backup))
    state = {
        "nginx_backup": backup,
        "nginx_conf": NGINX_CONF,
        "public_wss_url": PUBLIC_WSS_URL,
        "created_at": int(time.time()),
    }
    save_state(state)
    original = ssh("cat %s" % NGINX_CONF).stdout
    write_text(EVIDENCE / "nginx" / "test-api.before.conf", original)
    block = """   # Temporary MeshVia WSS relay test location (authorized test-api only).
   location = /meshvia/relay {
       proxy_pass http://127.0.0.1:%d;
       proxy_http_version 1.1;
       proxy_set_header Upgrade $http_upgrade;
       proxy_set_header Connection "upgrade";
       proxy_set_header Host $host;
       proxy_buffering off;
       proxy_read_timeout 3600s;
       proxy_send_timeout 3600s;
       proxy_connect_timeout 5s;
       client_max_body_size 16k;
   }

""" % WS_PORT
    needle = "   location / {\n       proxy_pass http://localhost:9999;"
    if needle not in original:
        raise SystemExit("unexpected test-api nginx config; refusing to modify")
    modified = original.replace(needle, block + needle, 1)
    write_text(EVIDENCE / "nginx" / "test-api.with-wss.conf", modified)
    remote_tmp = "/tmp/test-api.with-wss.conf"
    local_tmp = ROOT / "test-api.with-wss.conf"
    write_text(local_tmp, modified)
    run(SCP + [str(local_tmp), "%s:%s" % (REMOTE, remote_tmp)])
    applied = ssh("cp %s %s && nginx -t" % (remote_tmp, NGINX_CONF), check=False)
    if applied.returncode != 0:
        ssh("cp -a %s/%s %s && nginx -t" % (backup, Path(NGINX_CONF).name, NGINX_CONF), check=False)
        raise RuntimeError("nginx rejected the WSS location; original restored:\n%s" % applied.stderr)
    ssh("nginx -s reload")
    time.sleep(1)
    verify_public_ingress()

    start_controller(state)
    start_relay(state)
    start_tunnel()
    pair(state)
    verify_wss_upgrade()
    log("prepared; nginx backup=%s" % backup)


def verify_public_ingress():
    log("=== public TLS and main-site checks ===")
    checks = []
    for label, url in (
        ("main", "https://qingduwenku.com/"),
        ("test-api-root", "https://%s/" % PUBLIC_HOST),
    ):
        result = run(
            ["curl", "--noproxy", "*", "--interface", "en5", "-sS", "--max-time", "15",
             "-o", "/dev/null", "-w", "%{http_code} %{ssl_verify_result} %{remote_ip}", url],
            check=False,
        )
        checks.append("%s %s" % (label, result.stdout.strip()))
    write_text(EVIDENCE / "nginx" / "public-health.txt", "\n".join(checks) + "\n")
    log("\n".join(checks))


def verify_wss_upgrade():
    log("=== public WSS 101 Upgrade ===")
    https_url = "https://" + PUBLIC_WSS_URL[len("wss://"):]
    result = run(
        [
            "curl", "--noproxy", "*", "--interface", "en5", "-sS", "--max-time", "4", "-i",
            "-H", "Connection: Upgrade",
            "-H", "Upgrade: websocket",
            "-H", "Sec-WebSocket-Version: 13",
            "-H", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
            "-H", "Sec-WebSocket-Protocol: meshvia-p1-relay.v1",
            https_url,
        ],
        check=False,
    )
    text = result.stdout + result.stderr
    path = evidence_dir("tls-wss") / "nginx-101.txt"
    write_text(path, "exit=%d\n%s\n" % (result.returncode, text))
    first = result.stdout.splitlines()[0] if result.stdout else ""
    if "101" not in first:
        raise RuntimeError("public WSS Upgrade did not return 101: %r" % first)
    log("101 Upgrade PASS: %s" % first)


def node_args(state_dir, profile, controller_url, public):
    return [
        "--store", "file",
        "--state-dir", str(state_dir),
        "--profile", profile,
        "--controller", controller_url,
        "--controller-pubkey", public,
    ]


def start_controller(state):
    log("=== controller/relay on %s ===" % REMOTE)
    ssh(
        "nohup setsid %s/meshvia-controller --listen 127.0.0.1:%d "
        "--state %s/controller.json --key %s/controller.key "
        "--relay %s:%d --relay-admin http://127.0.0.1:%d "
        "--relay-wss-url %s --lease-ttl %d --event-wait-ms 1000 "
        ">%s/logs/controller.log 2>&1 </dev/null & echo $! >%s/controller.pid"
        % (
            REMOTE_BIN, CTRL_PORT, REMOTE_ROOT, REMOTE_ROOT,
            PUBLIC_IP, RELAY_PORT, HEALTH_PORT, PUBLIC_WSS_URL,
            LEASE_TTL, REMOTE_ROOT, REMOTE_ROOT,
        )
    )
    wait_until(
        lambda: "controller_ready=true" in ssh("cat %s/logs/controller.log" % REMOTE_ROOT).stdout,
        20,
        "controller readiness",
    )
    text = ssh("cat %s/logs/controller.log" % REMOTE_ROOT).stdout
    public = None
    for line in text.splitlines():
        if line.startswith("controller_public="):
            public = line.split("=", 1)[1].strip()
    if not public:
        raise RuntimeError("controller public key missing")
    state["controller_public"] = public
    log("controller public=%s" % public)


def start_relay(state):
    ssh(
        "nohup setsid %s/meshvia-relay --listen 127.0.0.1:%d "
        "--health 127.0.0.1:%d --ws-listen 127.0.0.1:%d "
        "--controller-pubkey %s >%s/logs/relay.log 2>&1 </dev/null & echo $! >%s/relay.pid"
        % (
            REMOTE_BIN, RELAY_PORT, HEALTH_PORT, WS_PORT,
            state["controller_public"], REMOTE_ROOT, REMOTE_ROOT,
        )
    )
    time.sleep(0.6)


def stop_relay():
    ssh("kill $(cat %s/relay.pid 2>/dev/null) 2>/dev/null || true" % REMOTE_ROOT, check=False)
    time.sleep(0.5)


def tunnel_healthy():
    return run(
        ["curl", "--noproxy", "*", "-sS", "--max-time", "1",
         "http://127.0.0.1:%d/healthz" % CTRL_PORT],
        check=False,
    ).returncode == 0


def start_tunnel():
    global TUNNEL
    if tunnel_healthy():
        pid_file = ROOT / "tunnel.pid"
        if not pid_file.is_file():
            found = run(
                ["bash", "-lc", "lsof -ti tcp:%d -sTCP:LISTEN 2>/dev/null | head -1" % CTRL_PORT],
                check=False,
            ).stdout.strip()
            if found and "ssh" in run(
                ["bash", "-lc", "ps -p %s -o command=" % found], check=False
            ).stdout:
                write_text(pid_file, found + "\n")
        log("controller tunnel already healthy")
        return
    forwards = [
        "-N",
        "-o", "ExitOnForwardFailure=yes",
        "-o", "ServerAliveInterval=15",
        "-L", "127.0.0.1:%d:127.0.0.1:%d" % (CTRL_PORT, CTRL_PORT),
        REMOTE,
    ]
    (ROOT / "logs").mkdir(parents=True, exist_ok=True)
    log_file = ROOT / "logs" / "ssh-tunnel.log"
    with open(log_file, "w") as handle:
        process = subprocess.Popen(
            SSH + forwards,
            stdout=handle,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
    write_text(ROOT / "tunnel.pid", "%d\n" % process.pid)
    wait_until(tunnel_healthy, 15, "SSH controller tunnel")
    TUNNEL = process
    log("controller tunnel ready pid=%d" % process.pid)


def stop_tunnel():
    global TUNNEL
    pid_file = ROOT / "tunnel.pid"
    if pid_file.is_file():
        try:
            os.kill(int(pid_file.read_text().strip()), signal.SIGTERM)
        except Exception:
            pass
        pid_file.unlink(missing_ok=True)
    if TUNNEL is not None:
        try:
            TUNNEL.terminate()
            TUNNEL.wait(timeout=3)
        except Exception:
            try:
                TUNNEL.kill()
            except Exception:
                pass
        TUNNEL = None


def pair(state):
    log("=== pairing ===")
    a_dir = ROOT / "a"
    b_dir = REMOTE_ROOT / "b"
    a_args = node_args(a_dir, "cross-a", "http://127.0.0.1:%d" % CTRL_PORT, state["controller_public"])
    b_args = node_args(b_dir, "cross-b", "http://127.0.0.1:%d" % CTRL_PORT, state["controller_public"])
    ssh("mkdir -p %s" % b_dir)
    a_id = local_json(["identity", "init"] + a_args)["identity"]
    b_identity = ssh_json(
        "%s/meshvia-p1-node identity init %s"
        % (REMOTE_BIN, " ".join(shlex.quote(arg) for arg in b_args))
    )
    b_id = b_identity["identity"]
    state["device_a"] = a_id
    state["device_b"] = b_id
    state["profile_a"] = "cross-a"
    state["profile_b"] = "cross-b"
    network = local_json(
        ["network", "create", "--name", "Cross Host WSS IP", "--device-name", "Mac UTUN A"] + a_args
    )["network"]["network_id"]
    state["network"] = network
    invite = local_json(["invite", "--network", network] + a_args)["invite_code"]
    ssh_json(
        "%s/meshvia-p1-node join --invite %s --name qd_dev_TUN_B --no-wait %s"
        % (
            REMOTE_BIN,
            shlex.quote(invite),
            " ".join(shlex.quote(arg) for arg in b_args),
        )
    )
    pending = local_json(["pending", "--network", network] + a_args)["pending"][0]["pending_id"]
    local_json(["approve", "--network", network, "--pending", pending] + a_args)
    members = ssh_json(
        "%s/meshvia-p1-node members --network %s %s"
        % (
            REMOTE_BIN,
            network,
            " ".join(shlex.quote(arg) for arg in b_args),
        )
    )
    if len(members["members"]["members"]) != 2:
        raise RuntimeError("peer does not see exactly two members: %r" % members)
    save_state(state)
    log("A=%s B=%s network=%s" % (a_id, b_id, network))


def start_remote_responder(state):
    log("=== start qd_dev responder (Linux TUN) ===")
    b_args = node_args(
        REMOTE_ROOT / "b", state["profile_b"], "http://127.0.0.1:%d" % CTRL_PORT,
        state["controller_public"],
    )
    command = (
        "nohup setsid env MESHVIA_CONNECT_DEBUG=1 %s/meshvia-p1-node connect --network %s --peer %s --wait "
        "%s --bridge "
        "--local-ip %s/24,%s/64 --peer-ip %s,%s --mtu 1280 --underlay wss "
        "--revocation-poll 1 --rekey-after %s --hold %d %s "
        ">%s/logs/b.log 2>&1 </dev/null & echo $! >%s/b.pid"
        % (
            REMOTE_BIN, state["network"], state["device_a"],
            "--no-direct --relay-transport wss" if TRANSPORT == "wss" else "",
            B_ADDR4, B_ADDR6, A_ADDR4, A_ADDR6,
            REKEY_AFTER, HOLD,
            " ".join(shlex.quote(arg) for arg in b_args),
            REMOTE_ROOT, REMOTE_ROOT,
        )
    )
    ssh(command)
    log("responder pid=%s" % ssh("cat %s/b.pid" % REMOTE_ROOT).stdout.strip())


def root_helper(state):
    """Generate a Python root helper for the macOS UTUN process.

    A shell wrapper is fragile here: the administrator-authorized shell has no
    tty, inherits a blocked signal mask, and a naive `wait` can stall on a
    zombie. Python owns the child directly, reaps it with poll(), mirrors the
    root-only status file, and always removes the temporary route in finally.
    """
    a_dir = ROOT / "a"
    mirror = ROOT / "gui" / ("%s.status.json" % state["profile_a"])
    identity_src = a_dir / ("%s.identity.json" % state["profile_a"])
    identity_dst = ROOT / "gui" / ("%s.identity.json" % state["profile_a"])
    a_args = node_args(a_dir, state["profile_a"], "http://127.0.0.1:%d" % CTRL_PORT, state["controller_public"])
    command = [
        str(NODE), "connect", "--network", state["network"], "--peer", state["device_b"],
        "--bridge",
        "--local-ip", "%s/24,%s/64" % (A_ADDR4, A_ADDR6),
        "--peer-ip", "%s,%s" % (B_ADDR4, B_ADDR6),
        "--mtu", "1280", "--underlay", "wss",
        "--revocation-poll", "1", "--rekey-after", REKEY_AFTER,
        "--hold", str(HOLD),
    ]
    if TRANSPORT == "wss":
        command += ["--no-direct", "--relay-transport", "wss"]
    command += a_args
    script_path = ROOT / "root-a-run.py"
    log_path = ROOT / "logs" / "a.log"
    pid_path = ROOT / "a.pid"
    stop_path = ROOT / "stop-a"
    done_path = ROOT / "a.done"
    route_path = ROOT / "logs" / "route-after-add.txt"
    pcap_path = ROOT / "logs" / "mac-en5.pcap"
    pcap_log = ROOT / "logs" / "mac-en5-tcpdump.log"
    script = """#!/usr/bin/python3
import os
import shutil
import subprocess
import sys
import time

ROUTE_HOST = @ROUTE_HOST@
ROUTE_GW = @ROUTE_GW@
TARGET_UID = @TARGET_UID@
TARGET_GID = @TARGET_GID@
STATUS = @STATUS@
MIRROR = @MIRROR@
IDENTITY_SRC = @IDENTITY_SRC@
IDENTITY_DST = @IDENTITY_DST@
STOP = @STOP@
DONE = @DONE@
LOG = @LOG@
PIDFILE = @PIDFILE@
ROUTE_INFO = @ROUTE_INFO@
PCAP = @PCAP@
PCAP_LOG = @PCAP_LOG@
NODE_CMD = @COMMAND@
STATE_DIR = os.path.dirname(STATUS)


def say(message):
    print(message, flush=True)


def chown_tree():
    try:
        os.chown(STATE_DIR, TARGET_UID, TARGET_GID)
    except Exception:
        pass
    for root, dirs, files in os.walk(STATE_DIR):
        for name in dirs + files:
            try:
                os.chown(os.path.join(root, name), TARGET_UID, TARGET_GID)
            except Exception:
                pass
    for path in (MIRROR, IDENTITY_DST):
        try:
            os.chown(path, TARGET_UID, TARGET_GID)
        except Exception:
            pass


def mirror_status():
    if not os.path.exists(STATUS):
        return
    try:
        shutil.copy2(STATUS, MIRROR + ".tmp")
        os.chmod(MIRROR + ".tmp", 0o644)
        os.replace(MIRROR + ".tmp", MIRROR)
    except Exception as error:
        say("mirror failed: %r" % (error,))


def copy_identity():
    try:
        if os.path.exists(IDENTITY_SRC):
            shutil.copy2(IDENTITY_SRC, IDENTITY_DST)
            os.chmod(IDENTITY_DST, 0o644)
    except Exception as error:
        say("identity mirror failed: %r" % (error,))


def cleanup_route():
    subprocess.run(["/sbin/route", "-n", "delete", "-host", ROUTE_HOST],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


def main():
    tcpdump = None
    node = None
    try:
        subprocess.run(["/sbin/route", "-n", "add", "-host", ROUTE_HOST, ROUTE_GW],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
        with open(ROUTE_INFO, "w") as handle:
            subprocess.run(["/sbin/route", "-n", "get", ROUTE_HOST],
                           stdout=handle, stderr=subprocess.STDOUT, check=False)
        copy_identity()
        chown_tree()
        try:
            pcap_log = open(PCAP_LOG, "w")
            tcpdump = subprocess.Popen(
                ["/usr/sbin/tcpdump", "-i", "en5", "-s", "96", "-w", PCAP,
                 "host %s and tcp port 443" % ROUTE_HOST],
                stdout=pcap_log, stderr=subprocess.STDOUT,
            )
        except Exception as error:
            say("tcpdump failed to start: %r" % (error,))
            tcpdump = None
        env = dict(os.environ)
        env["MESHVIA_CONNECT_DEBUG"] = "1"
        node_log = open(LOG, "w")
        node = subprocess.Popen(NODE_CMD, stdout=node_log, stderr=subprocess.STDOUT, env=env)
        with open(PIDFILE, "w") as handle:
            handle.write("%d\\n" % node.pid)
        say("node started pid=%d" % node.pid)
        while node.poll() is None:
            if os.path.exists(STOP):
                node.kill()
            mirror_status()
            chown_tree()
            time.sleep(0.5)
        say("node exited code=%r" % (node.returncode,))
        mirror_status()
        return node.returncode or 0
    finally:
        if node is not None and node.poll() is None:
            node.kill()
            try:
                node.wait(timeout=3)
            except Exception:
                pass
        if tcpdump is not None:
            try:
                tcpdump.terminate()
                tcpdump.wait(timeout=3)
            except Exception:
                try:
                    tcpdump.kill()
                except Exception:
                    pass
        try:
            os.chmod(PCAP, 0o644)
        except Exception:
            pass
        cleanup_route()
        try:
            with open(DONE, "w") as handle:
                handle.write("done\\n")
        except Exception as error:
            say("done write failed: %r" % (error,))


sys.exit(main())
"""
    replacements = {
        "@ROUTE_HOST@": repr(PUBLIC_IP),
        "@ROUTE_GW@": repr(ROUTE_GATEWAY),
        "@TARGET_UID@": repr(os.getuid()),
        "@TARGET_GID@": repr(os.getgid()),
        "@STATUS@": repr(str(a_dir / ("%s.status.json" % state["profile_a"]))),
        "@MIRROR@": repr(str(mirror)),
        "@IDENTITY_SRC@": repr(str(identity_src)),
        "@IDENTITY_DST@": repr(str(identity_dst)),
        "@STOP@": repr(str(stop_path)),
        "@DONE@": repr(str(done_path)),
        "@LOG@": repr(str(log_path)),
        "@PIDFILE@": repr(str(pid_path)),
        "@ROUTE_INFO@": repr(str(route_path)),
        "@PCAP@": repr(str(pcap_path)),
        "@PCAP_LOG@": repr(str(pcap_log)),
        "@COMMAND@": repr(command),
    }
    for placeholder, value in replacements.items():
        script = script.replace(placeholder, value)
    write_text(script_path, script)
    script_path.chmod(0o700)
    for path in (stop_path, done_path):
        if path.exists():
            path.unlink()
    return script_path


def start_local_initiator(state):
    log("=== start Mac initiator (UTUN, needs macOS administrator authorization) ===")
    helper = root_helper(state)
    apple_script = 'do shell script "/usr/bin/python3 %s >>%s 2>&1 & echo started" with administrator privileges' % (
        str(helper).replace('"', '\\"'),
        str(ROOT / "logs" / "root-a-run.out").replace('"', '\\"'),
    )
    result = run(["osascript", "-e", apple_script], check=False, timeout=300)
    write_text(EVIDENCE / "mac-utun" / "admin-launch.txt",
               "exit=%d\nstdout=%s\nstderr=%s\n" % (result.returncode, result.stdout, result.stderr))
    if result.returncode != 0:
        raise RuntimeError("macOS administrator authorization failed: %s" % result.stderr.strip())
    log("admin launch returned: %s" % result.stdout.strip())


def wait_connected(state, timeout=60):
    a_status_path = ROOT / "gui" / ("%s.status.json" % state["profile_a"])
    def predicate():
        try:
            a = json.loads(a_status_path.read_text())
        except Exception:
            a = None
        b = read_status_remote_safe(state["profile_b"])
        if not a or not b:
            return None
        if a.get("state") != "connected" or b.get("state") != "connected":
            return None
        if a.get("underlay") != "wss" or b.get("underlay") != "wss":
            return None
        if not a.get("tun") or not b.get("tun"):
            return None
        return {"a": a, "b": b}
    return wait_until(predicate, timeout, "both bridges connected over WSS", interval=0.5)


def cmd_re_pair():
    state = load_state()
    start_tunnel()
    pair(state)
    log("re-paired a fresh network; state saved")


def cmd_start():
    state = load_state()
    start_tunnel()
    if not state.get("network"):
        raise SystemExit("state has no network; run prepare first")
    start_remote_responder(state)
    time.sleep(0.5)
    start_local_initiator(state)
    connected = wait_connected(state)
    write_json(EVIDENCE / "mac-utun" / "status-a-connected.json", connected["a"])
    write_json(EVIDENCE / "linux-tun" / "status-b-connected.json", connected["b"])
    log("connected: A tun=%s path=%s underlay=%s epoch=%s" % (
        connected["a"].get("tun"), connected["a"].get("path"),
        connected["a"].get("underlay"), connected["a"].get("epoch")))
    log("connected: B tun=%s path=%s underlay=%s epoch=%s" % (
        connected["b"].get("tun"), connected["b"].get("path"),
        connected["b"].get("underlay"), connected["b"].get("epoch")))
    session_a = connected["a"].get("session_id")
    session_b = connected["b"].get("session_id")
    if not session_a or not session_b or session_a != session_b:
        raise RuntimeError("bridge session ids are missing or differ: A=%r B=%r" % (session_a, session_b))
    # Interface/route evidence.
    mac_if = run(["bash", "-lc", "ifconfig %s; netstat -rn -f inet | grep -E '10\\.213\\.77|%s' || true; netstat -rn -f inet6 | grep -E 'fd7d:213:77' || true" % (connected["a"]["tun"], PUBLIC_IP)], check=False).stdout
    write_text(EVIDENCE / "mac-utun" / "interface-routes.txt", mac_if)
    remote_if = ssh("ip -br addr show %s; ip route; ip -6 route" % connected["b"]["tun"]).stdout
    write_text(EVIDENCE / "linux-tun" / "interface-routes.txt", remote_if)
    route_now = run(["bash", "-lc", "route -n get %s" % PUBLIC_IP], check=False).stdout
    write_text(EVIDENCE / "mac-utun" / "public-route.txt", route_now)
    log("route to %s:\n%s" % (PUBLIC_IP, route_now))


def status_pair(state):
    a = read_status_local(state["profile_a"])
    b = read_status_remote_safe(state["profile_b"])
    if a is None:
        try:
            a = json.loads((ROOT / "gui" / ("%s.status.json" % state["profile_a"])).read_text())
        except Exception:
            a = None
    return a, b


def summarize(status):
    if not status:
        return {}
    keys = (
        "state", "path", "underlay", "endpoint", "epoch", "rekeys_completed",
        "rekey_pending", "rekey_failures", "last_epoch_rejections",
        "decrypt_failures", "invalid_frames", "rtt_ms", "tx_bytes", "rx_bytes",
        "bridge_tx_packets", "bridge_rx_packets", "bridge_tx_bytes",
        "bridge_rx_bytes", "packets_in", "packets_out", "bytes_in", "bytes_out",
        "packet_drops", "outbound_backpressure", "keepalives_sent",
        "keepalive_timeouts", "wss_reconnects", "path_switches",
        "path_generation", "tun", "authorization", "error", "session_id",
    )
    return {key: status.get(key) for key in keys if key in status}


def cmd_data():
    state = load_state()
    start_tunnel()
    a, b = status_pair(state)
    if not a or not b or a.get("state") != "connected" or b.get("state") != "connected":
        raise RuntimeError("bridges are not connected: A=%r B=%r" % (
            (a or {}).get("state"), (b or {}).get("state")))
    data_dir = evidence_dir("ipv4")
    data6_dir = evidence_dir("ipv6")
    tcp_dir = evidence_dir("tcp-http")
    write_json(data_dir / "status-before.json", {"a": summarize(a), "b": summarize(b)})
    tun_b = b.get("tun")
    if tun_b:
        ssh(
            "nohup setsid tcpdump -ni %s -s 0 -c 500 -w %s/logs/tun0.pcap 'ip or ip6' "
            ">%s/logs/tcpdump-tun.log 2>&1 </dev/null & echo $! >%s/tcpdump-tun.pid"
            % (tun_b, REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT), check=False
        )
    time.sleep(1)

    mac_kernel_before = run(
        ["bash", "-lc", "netstat -s -p icmp; netstat -s -p icmp6; netstat -s -p tcp | head -40"],
        check=False,
    ).stdout
    remote_kernel_before = ssh(
        "cat /proc/net/snmp | grep -E '^Icmp'; cat /proc/net/snmp6 | grep -E 'Icmp6(InEchos|OutEchoReps|InEchoReplies|OutEchos)'"
    ).stdout
    write_text(data_dir / "kernel-before.txt",
               "=== mac ===\n%s\n=== qd_dev ===\n%s\n" % (mac_kernel_before, remote_kernel_before))

    log("=== IPv4 kernel ping ===")
    ping4 = run(["ping", "-c", "4", "-i", "0.3", "-W", "2000", B_ADDR4], check=False, timeout=30)
    write_text(data_dir / "ping-v4.txt", ping4.stdout + ping4.stderr)
    log(ping4.stdout.strip())
    if ping4.returncode != 0 or " 0.0% packet loss" not in ping4.stdout:
        raise RuntimeError("IPv4 ping failed")

    log("=== IPv6 kernel ping ===")
    ping6 = run(["ping6", "-c", "4", "-i", "0.3", B_ADDR6], check=False, timeout=30)
    write_text(data6_dir / "ping-v6.txt", ping6.stdout + ping6.stderr)
    log(ping6.stdout.strip())
    if ping6.returncode != 0 or " 0.0% packet loss" not in ping6.stdout:
        raise RuntimeError("IPv6 ping failed")

    mac_kernel_after = run(
        ["bash", "-lc", "netstat -s -p icmp; netstat -s -p icmp6; netstat -s -p tcp | head -40"],
        check=False,
    ).stdout
    remote_kernel_after = ssh(
        "cat /proc/net/snmp | grep -E '^Icmp'; cat /proc/net/snmp6 | grep -E 'Icmp6(InEchos|OutEchoReps|InEchoReplies|OutEchos)'"
    ).stdout
    write_text(data_dir / "kernel-after.txt",
               "=== mac ===\n%s\n=== qd_dev ===\n%s\n" % (mac_kernel_after, remote_kernel_after))

    log("=== TCP/HTTP both directions ===")
    server_script = ROOT / "http-server.py"
    write_text(server_script, HTTP_SERVER)
    run(SCP + [str(server_script), "%s:%s/http-server.py" % (REMOTE, REMOTE_ROOT)])
    remote_v4 = ssh(
        "nohup setsid python3 %s/http-server.py %s %d >%s/logs/http4-remote.log 2>&1 </dev/null & echo $! >%s/http4.pid"
        % (REMOTE_ROOT, B_ADDR4, HTTP4_REMOTE, REMOTE_ROOT, REMOTE_ROOT)
    )
    remote_v6 = ssh(
        "nohup setsid python3 %s/http-server.py %s %d >%s/logs/http6-remote.log 2>&1 </dev/null & echo $! >%s/http6.pid"
        % (REMOTE_ROOT, B_ADDR6, HTTP6_REMOTE, REMOTE_ROOT, REMOTE_ROOT)
    )
    local_v4 = subprocess.Popen(
        [sys.executable, str(server_script), A_ADDR4, str(HTTP4_LOCAL)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    local_v6 = subprocess.Popen(
        [sys.executable, str(server_script), A_ADDR6, str(HTTP6_LOCAL)],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    write_text(ROOT / "http4-local.pid", "%d\n" % local_v4.pid)
    write_text(ROOT / "http6-local.pid", "%d\n" % local_v6.pid)
    HTTP_SERVERS.extend([local_v4, local_v6])
    time.sleep(1)

    def curl(url):
        result = run(
            ["curl", "--noproxy", "*", "-sS", "--max-time", "15",
             "-o", "/tmp/meshvia-http-body", "-w",
             "%{http_code} %{size_download} %{time_connect} %{time_total}", url],
            check=False,
        )
        body = Path("/tmp/meshvia-http-body").read_text() if Path("/tmp/meshvia-http-body").exists() else ""
        return result.returncode, result.stdout.strip(), body

    checks = {}
    checks["mac_to_qd_dev_v4"] = curl("http://%s:%d/" % (B_ADDR4, HTTP4_REMOTE))
    checks["mac_to_qd_dev_v6"] = curl("http://[%s]:%d/" % (B_ADDR6, HTTP6_REMOTE))
    ssh("curl --noproxy '*' -sS --max-time 15 http://%s:%d/ >%s/logs/http-v4-from-b.txt" % (A_ADDR4, HTTP4_LOCAL, REMOTE_ROOT))
    ssh("curl --noproxy '*' -sS --max-time 15 'http://[%s]:%d/' >%s/logs/http-v6-from-b.txt" % (A_ADDR6, HTTP6_LOCAL, REMOTE_ROOT))
    checks["qd_dev_to_mac_v4"] = ssh("cat %s/logs/http-v4-from-b.txt" % REMOTE_ROOT).stdout
    checks["qd_dev_to_mac_v6"] = ssh("cat %s/logs/http-v6-from-b.txt" % REMOTE_ROOT).stdout
    write_json(tcp_dir / "http-results.json", checks)
    log(json.dumps(checks, indent=2))
    for key, value in checks.items():
        if key.startswith("mac_to_"):
            if value[0] != 0 or not value[1].startswith("200 "):
                raise RuntimeError("%s failed: %r" % (key, value))
            if HTTP_BODY not in value[2]:
                raise RuntimeError("%s body mismatch" % key)
        elif HTTP_BODY not in value:
            raise RuntimeError("%s body mismatch: %r" % (key, value))

    net_text = run(["bash", "-lc", "netstat -an -p tcp | grep -E '10\\.213\\.77' || true"], check=False).stdout
    write_text(tcp_dir / "mac-tcp.txt", net_text)
    remote_net = ssh("ss -tnp | grep -E '10\\.213\\.77' || true").stdout
    write_text(tcp_dir / "qd-dev-tcp.txt", remote_net)
    ssh("kill -INT $(cat %s/tcpdump-tun.pid 2>/dev/null) 2>/dev/null || true"
        % REMOTE_ROOT, check=False)
    time.sleep(1)
    if tun_b:
        decoded = ssh("tcpdump -nr %s/logs/tun0.pcap -tttt -vv 2>/dev/null | head -200" % REMOTE_ROOT).stdout
        write_text(data_dir / "tcpdump-tun.txt", decoded)
        run(SCP + ["%s:%s/logs/tun0.pcap" % (REMOTE, REMOTE_ROOT),
                   str(data_dir / "tun0.pcap")], check=False)

    a_after, b_after = status_pair(state)
    write_json(data_dir / "status-after.json", {"a": summarize(a_after), "b": summarize(b_after)})
    log("A after: %s" % json.dumps(summarize(a_after)))
    log("B after: %s" % json.dumps(summarize(b_after)))
    for status_name, status in (("A", a_after), ("B", b_after)):
        if not status or status.get("state") != "connected":
            raise RuntimeError("%s left connected state after data plane test" % status_name)
        if status.get("decrypt_failures", 0) != 0 or status.get("invalid_frames", 0) != 0:
            raise RuntimeError("%s reported cryptographic frame errors: %r" % (status_name, summarize(status)))
    save_state(state)
    log("data plane test PASS")


def cmd_rekey():
    state = load_state()
    start_tunnel()
    before_a, before_b = status_pair(state)
    if not before_a or not before_b:
        raise RuntimeError("missing bridge status")
    epoch_a = before_a.get("epoch", 0)
    epoch_b = before_b.get("epoch", 0)
    log("=== active rekey (epoch %s/%s) ===" % (epoch_a, epoch_b))
    deadline = time.time() + 30
    a_after = b_after = None
    while time.time() < deadline:
        run(["ping", "-c", "1", "-W", "1000", B_ADDR4], check=False, timeout=5)
        a_after, b_after = status_pair(state)
        if (a_after and b_after
                and a_after.get("epoch", 0) > epoch_a
                and b_after.get("epoch", 0) > epoch_b
                and a_after.get("rekeys_completed", 0) > before_a.get("rekeys_completed", 0)
                and b_after.get("rekeys_completed", 0) > before_b.get("rekeys_completed", 0)):
            break
        time.sleep(0.5)
    else:
        raise RuntimeError("no active rekey observed: A=%r B=%r" % (
            summarize(a_after), summarize(b_after)))
    evidence = evidence_dir("rekey")
    write_json(evidence / "status-before.json", {"a": summarize(before_a), "b": summarize(before_b)})
    write_json(evidence / "status-after.json", {"a": summarize(a_after), "b": summarize(b_after)})
    ping = run(["ping", "-c", "3", "-i", "0.3", "-W", "2000", B_ADDR4], check=False, timeout=20)
    write_text(evidence / "ping-after-rekey.txt", ping.stdout + ping.stderr)
    if ping.returncode != 0 or " 0.0% packet loss" not in ping.stdout:
        raise RuntimeError("traffic did not continue after rekey")
    log("rekey PASS: A epoch %s -> %s, B epoch %s -> %s" % (
        before_a.get("epoch"), a_after.get("epoch"),
        before_b.get("epoch"), b_after.get("epoch")))
    log("after rekey A: %s" % json.dumps(summarize(a_after)))
    log("after rekey B: %s" % json.dumps(summarize(b_after)))


def cmd_relay_restart():
    state = load_state()
    start_tunnel()
    evidence = evidence_dir("wss-reconnect")
    before_a, before_b = status_pair(state)
    health_before = ssh_json("curl -sS http://127.0.0.1:%d/healthz" % HEALTH_PORT)
    write_json(evidence / "relay-health-before.json", health_before)
    write_json(evidence / "status-before.json", {"a": summarize(before_a), "b": summarize(before_b)})
    log("=== relay restart / WSS reconnect ===")
    started = time.time()
    stop_relay()
    time.sleep(0.3)
    start_relay(state)
    recovered = None
    losses = 0
    attempts = 0
    while time.time() - started < 45:
        attempts += 1
        ping = run(["ping", "-c", "1", "-W", "1000", B_ADDR4], check=False, timeout=5)
        if ping.returncode != 0:
            losses += 1
        a_now, b_now = status_pair(state)
        if (a_now and b_now
                and a_now.get("state") == "connected"
                and b_now.get("state") == "connected"
                and a_now.get("wss_reconnects", 0) > before_a.get("wss_reconnects", 0)
                and b_now.get("wss_reconnects", 0) > before_b.get("wss_reconnects", 0)
                and ping.returncode == 0):
            recovered = {"a": a_now, "b": b_now, "outage_s": round(time.time() - started, 2),
                         "losses": losses, "attempts": attempts}
            break
        time.sleep(0.5)
    if recovered is None:
        raise RuntimeError("WSS did not recover after relay restart: A=%r B=%r" % (
            summarize(status_pair(state)[0]), summarize(status_pair(state)[1])))
    health_after = ssh_json("curl -sS http://127.0.0.1:%d/healthz" % HEALTH_PORT)
    write_json(evidence / "relay-health-after.json", health_after)
    write_json(evidence / "status-after.json", {"a": summarize(recovered["a"]), "b": summarize(recovered["b"])})
    write_json(evidence / "recovery.json", {
        "outage_seconds": recovered["outage_s"],
        "failed_ping_attempts": recovered["losses"],
        "poll_attempts": recovered["attempts"],
        "wss_reconnects": {
            "a": recovered["a"].get("wss_reconnects"),
            "b": recovered["b"].get("wss_reconnects"),
        },
        "peer_epoch": {"a": recovered["a"].get("epoch"), "b": recovered["b"].get("epoch")},
    })
    log("relay restart PASS: outage=%.2fs losses=%d reconnects=%s/%s" % (
        recovered["outage_s"], recovered["losses"],
        recovered["a"].get("wss_reconnects"), recovered["b"].get("wss_reconnects")))


def cmd_controller_short():
    state = load_state()
    start_tunnel()
    evidence = evidence_dir("controller-outage")
    before_a, before_b = status_pair(state)
    session_id = before_a.get("session_id")
    if not session_id:
        raise RuntimeError("bridge status has no session_id; cannot prove continuity")
    log("=== controller short outage (session %s) ===" % session_id)
    ssh("kill $(cat %s/controller.pid) 2>/dev/null || true" % REMOTE_ROOT)
    time.sleep(4)
    start_controller(state)
    wait_until(
        lambda: "controller_ready=true" in ssh("cat %s/logs/controller.log" % REMOTE_ROOT).stdout,
        20,
        "controller restart",
    )
    deadline = time.time() + 15
    recovered = None
    while time.time() < deadline:
        ping = run(["ping", "-c", "1", "-W", "1000", B_ADDR4], check=False, timeout=5)
        a_now, b_now = status_pair(state)
        if (ping.returncode == 0 and a_now and b_now
                and a_now.get("state") == "connected" and b_now.get("state") == "connected"
                and a_now.get("session_id") == session_id
                and b_now.get("session_id") == session_id):
            recovered = {"a": a_now, "b": b_now}
            break
        time.sleep(0.5)
    if recovered is None:
        raise RuntimeError("session did not survive the controller short outage")
    write_json(evidence / "status-before.json", {"a": summarize(before_a), "b": summarize(before_b)})
    write_json(evidence / "status-after.json", {"a": summarize(recovered["a"]), "b": summarize(recovered["b"])})
    write_json(evidence / "session.json", {
        "session_id": session_id,
        "controller_killed_seconds": 4,
        "session_survived": True,
    })
    log("controller short outage PASS (session %s)" % session_id)


def cmd_lease():
    state = load_state()
    before_a, before_b = status_pair(state)
    log("=== controller lease expiry (fail closed) ===")
    ssh("kill $(cat %s/controller.pid) 2>/dev/null || true" % REMOTE_ROOT)
    started = time.time()

    def expired():
        a_now, b_now = status_pair(state)
        if not a_now or not b_now:
            return None
        if a_now.get("state") == "failed" and b_now.get("state") == "failed":
            return {"a": a_now, "b": b_now}
        return None
    failed = wait_until(expired, LEASE_TTL + 30, "both peers to fail closed after lease expiry")
    lease_dir = evidence_dir("lease-expiry")
    write_json(lease_dir / "status-before.json", {"a": summarize(before_a), "b": summarize(before_b)})
    write_json(lease_dir / "status-a.json", failed["a"])
    write_json(lease_dir / "status-b.json", failed["b"])
    codes = {
        "a": (failed["a"].get("error") or {}).get("code"),
        "b": (failed["b"].get("error") or {}).get("code"),
    }
    write_json(lease_dir / "codes.json", codes)
    write_json(lease_dir / "timing.json", {
        "controller_killed_at_unix": int(started),
        "both_failed_after_seconds": round(time.time() - started, 2),
        "lease_ttl_seconds": LEASE_TTL,
    })
    if codes["a"] != 4118 or codes["b"] != 4118:
        raise RuntimeError("lease expiry did not produce 4118 on both ends: %r" % codes)
    tun_a = failed["a"].get("tun")
    tun_b = failed["b"].get("tun")
    if tun_a:
        gone = run(["bash", "-lc", "ifconfig %s" % tun_a], check=False).returncode != 0
        if not gone:
            raise RuntimeError("Mac UTUN %s still exists after lease expiry" % tun_a)
    if tun_b:
        gone = ssh("ip link show %s" % tun_b, check=False).returncode != 0
        if not gone:
            raise RuntimeError("qd_dev TUN %s still exists after lease expiry" % tun_b)
    write_text(lease_dir / "cleanup-check.txt",
               "tun_a=%s gone=true\ntun_b=%s gone=true\n" % (tun_a, tun_b))
    log("lease expiry PASS: both 4118, TUNs removed")


def cmd_revoke():
    state = load_state()
    start_tunnel()
    evidence = evidence_dir("revocation")
    a_before, b_before = status_pair(state)
    revoke = local_json(
        ["revoke", "--network", state["network"], "--device", state["device_b"]]
        + node_args(ROOT / "a", state["profile_a"],
                    "http://127.0.0.1:%d" % CTRL_PORT, state["controller_public"])
    )
    write_json(evidence / "revoke.json", revoke)

    def failed():
        a_now, b_now = status_pair(state)
        if not a_now or not b_now:
            return None
        if a_now.get("state") == "failed" and b_now.get("state") == "failed":
            return {"a": a_now, "b": b_now}
        return None
    result = wait_until(failed, 20, "both peers to fail closed after revocation")
    write_json(evidence / "status-a.json", result["a"])
    write_json(evidence / "status-b.json", result["b"])
    codes = {
        "a": (result["a"].get("error") or {}).get("code"),
        "b": (result["b"].get("error") or {}).get("code"),
    }
    write_json(evidence / "codes.json", codes)
    if codes["a"] != 4103 or codes["b"] != 4103:
        raise RuntimeError("revocation did not produce 4103 on both ends: %r" % codes)
    tun_a = result["a"].get("tun")
    tun_b = result["b"].get("tun")
    if tun_a:
        if run(["bash", "-lc", "ifconfig %s" % tun_a], check=False).returncode == 0:
            raise RuntimeError("Mac UTUN %s still exists after revocation" % tun_a)
    if tun_b:
        if ssh("ip link show %s" % tun_b, check=False).returncode == 0:
            raise RuntimeError("qd_dev TUN %s still exists after revocation" % tun_b)
    write_json(evidence / "cleanup-check.json", {"tun_a": tun_a, "tun_b": tun_b, "gone": True})
    log("revocation PASS: both 4103, TUNs removed")


def cmd_status():
    state = load_state()
    a, b = status_pair(state)
    log("A=%s" % json.dumps(summarize(a), indent=2))
    log("B=%s" % json.dumps(summarize(b), indent=2))


def cmd_stop():
    state = None
    try:
        state = load_state()
    except SystemExit:
        pass
    log("=== stop ===")
    stop_file = ROOT / "stop-a"
    done_file = ROOT / "a.done"
    if (ROOT / "a.pid").is_file() or (ROOT / "root-a-run.sh").is_file():
        stop_file.write_text("stop\n")
        wait_until(lambda: done_file.is_file(), 20, "Mac UTUN root wrapper to stop")
    for process in HTTP_SERVERS:
        process.terminate()
    HTTP_SERVERS.clear()
    for name in ("http4-local.pid", "http6-local.pid"):
        pid_file = ROOT / name
        if pid_file.is_file():
            try:
                os.kill(int(pid_file.read_text().strip()), signal.SIGTERM)
            except Exception:
                pass
    ssh("kill $(cat %s/b.pid 2>/dev/null) 2>/dev/null || true; "
        "kill $(cat %s/http4.pid 2>/dev/null) 2>/dev/null || true; "
        "kill $(cat %s/http6.pid 2>/dev/null) 2>/dev/null || true; "
        "kill $(cat %s/relay.pid 2>/dev/null) 2>/dev/null || true; "
        "kill $(cat %s/controller.pid 2>/dev/null) 2>/dev/null || true"
        % (REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT), check=False)
    time.sleep(1)
    stop_tunnel()
    if state and state.get("nginx_backup"):
        ssh("cp -a %s/%s %s && nginx -t" % (
            state["nginx_backup"],
            Path(NGINX_CONF).name,
            NGINX_CONF,
        ))
        ssh("nginx -s reload")
        time.sleep(1)
        verify_public_ingress()
        after = ssh("grep -n 'meshvia' %s || true; "
                    "curl --noproxy '*' -sS -o /dev/null -w 'wss_path=%%{http_code}\\n' "
                    "https://%s/meshvia/relay" % (NGINX_CONF, PUBLIC_HOST), check=False)
        write_text(EVIDENCE / "nginx" / "after-restore.txt", after.stdout + after.stderr)
        if "location = /meshvia/relay" in after.stdout:
            raise RuntimeError("MeshVia nginx location is still present after restore")
        write_text(EVIDENCE / "nginx" / "test-api.after.conf", ssh("cat %s" % NGINX_CONF).stdout)
    cleanup_dir = evidence_dir("cleanup")
    tls_dir = evidence_dir("tls-wss")
    route_info = ROOT / "logs" / "route-after-add.txt"
    if route_info.is_file():
        shutil.copy2(route_info, tls_dir / "mac-route-after-add.txt")
    mac_pcap = ROOT / "logs" / "mac-en5.pcap"
    if mac_pcap.is_file():
        shutil.copy2(mac_pcap, tls_dir / "mac-en5.pcap")
        decoded = run(
            ["tcpdump", "-nr", str(mac_pcap), "-tttt", "-vv"],
            check=False,
        )
        write_text(tls_dir / "tcpdump-mac-en5.txt", decoded.stdout[:200000])
    mac_after = run(["bash", "-lc", "ifconfig; netstat -rn -f inet; netstat -rn -f inet6"], check=False).stdout
    write_text(cleanup_dir / "mac-ifconfig.txt", mac_after)
    remote_after = ssh(
        "ss -ltnup; ip -br link show type tun || true; ip addr | grep -E '10.213|fd7d:213' || true; "
        "pgrep -a meshvia || true; pgrep -a nginx || true"
    ).stdout
    write_text(cleanup_dir / "qd-dev.txt", remote_after)
    leftover_mac = [
        line for line in mac_after.splitlines()
        if "10.213.77" in line or "fd7d:213:77" in line
    ]
    leftover_remote = [
        line for line in remote_after.splitlines()
        if "10.213.77" in line or "fd7d:213:77" in line or "meshvia-p1-node" in line
    ]
    if leftover_mac or leftover_remote:
        raise RuntimeError(
            "test network resources remain\nMac: %r\nqd_dev: %r"
            % (leftover_mac, leftover_remote)
        )
    # Remove ephemeral identities and controller state. The final status snapshots
    # were already copied into the evidence directory by the individual steps.
    shutil.rmtree(ROOT / "a", ignore_errors=True)
    ssh("rm -rf %s/b %s/controller.json %s/controller.key %s/logs" % (
        REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT, REMOTE_ROOT), check=False)
    for path in (stop_file, done_file, ROOT / "a.pid"):
        if path.exists():
            path.unlink()
    log("stop complete")


HTTP_BODY = "meshvia-crosshost-http-ok\n"

HTTP_SERVER = '''#!/usr/bin/env python3
import http.server
import socket
import socketserver
import sys

address = sys.argv[1]
port = int(sys.argv[2])
family = socket.AF_INET6 if ":" in address else socket.AF_INET

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"meshvia-crosshost-http-ok\\n"
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, fmt, *args):
        pass

class Server(socketserver.TCPServer):
    address_family = family
    allow_reuse_address = True

Server((address, port), Handler).serve_forever()
'''


def main():
    commands = {
        "prepare": cmd_prepare,
        "re-pair": cmd_re_pair,
        "start": cmd_start,
        "data": cmd_data,
        "rekey": cmd_rekey,
        "relay-restart": cmd_relay_restart,
        "controller-short": cmd_controller_short,
        "lease": cmd_lease,
        "revoke": cmd_revoke,
        "status": cmd_status,
        "stop": cmd_stop,
    }
    if len(sys.argv) != 2 or sys.argv[1] not in commands:
        print("usage: %s <%s>" % (sys.argv[0], "|".join(commands)))
        return 2
    try:
        commands[sys.argv[1]]()
    except Exception as error:  # noqa: BLE001 - the harness reports the exact failure
        traceback.print_exc()
        log("STEP FAILED: %s" % error)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
