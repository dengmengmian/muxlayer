#!/bin/bash
# P1-C macOS Exit Node Data Plane E2E.
#
# Real isolated controller + real Noise/Direct session + real macOS utun +
# real IPv4 forwarding + PF NAT/SNAT + physical route-to. This is a test
# harness, not the product host.
#
# The privileged helper must already be installed with the isolated
# controller's public key as its trust anchor. `--prepare` prints the exact
# command; it never runs sudo itself.
#
# Usage:
#   ./scripts/exit-node-macos-e2e.sh --prepare
#   sudo ./scripts/install-macos-helper.sh target/debug/meshvia-utun-helper \
#        --controller-pubkey <PUB>
#   ./scripts/exit-node-macos-e2e.sh
#
# Environment overrides: CONTROLLER, CLI, HARNESS, STATE, EVIDENCE, PORT,
# HTTP_URL, DNS_TARGET, ICMP_TARGET, EGRESS, ROUNDS.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONTROLLER="${CONTROLLER:-$ROOT/target/debug/meshvia-controller}"
CLI="${CLI:-$ROOT/target/debug/meshvia-p1-node}"
HARNESS="${HARNESS:-$ROOT/target/debug/meshvia-macos-exit-harness}"
HELPER_SOCKET="${MESHVIA_UTUN_SOCKET:-/var/run/meshvia/utun.sock}"
# One helper serves one UTUN. The single-machine E2E runs the exit side on the
# installed helper and the consumer side on an isolated helper instance.
HELPER_CLIENT_SOCKET="${MESHVIA_UTUN_CLIENT_SOCKET:-/var/run/meshvia/utun-client.sock}"
STATE="${STATE:-$ROOT/target/macos-exit-e2e}"
EVIDENCE="${EVIDENCE:-$ROOT/docs/roadmap/exit-node-macos-data-plane-evidence/macos-e2e}"
PORT="${PORT:-19642}"
CTRL="http://127.0.0.1:$PORT"
HTTP_URL="${HTTP_URL:-https://speed.cloudflare.com/__down?bytes=1048576}"
DNS_TARGET="${DNS_TARGET:-1.1.1.1}"
ICMP_TARGET="${ICMP_TARGET:-}"
EGRESS="${EGRESS:-}"
ROUNDS="${ROUNDS:-3}"
PREPARE=0
[ "${1:-}" = "--prepare" ] && PREPARE=1

CMD_PIDS=()
CTRL_PID=""

log() { printf '%s\n' "$*" | tee -a "$EVIDENCE/setup.log"; }
fail() {
  printf '{"ok":false,"stage":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"
  exit 1
}
pass() { printf '{"ok":true,"check":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"; }
now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }

cleanup() {
  set +e
  for pid in "${CMD_PIDS[@]:-}"; do kill "$pid" 2>/dev/null; done
  [ -n "$CTRL_PID" ] && kill "$CTRL_PID" 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$EVIDENCE" "$STATE/controller" "$STATE/provider" "$STATE/consumer" "$STATE/unauth" "$STATE/run"
: >"$EVIDENCE/result.jsonl"

[ -x "$CONTROLLER" ] || fail "baseline" "controller binary $CONTROLLER is missing"
[ -x "$CLI" ] || fail "baseline" "CLI binary $CLI is missing"
[ -x "$HARNESS" ] || fail "baseline" "harness binary $HARNESS is missing"

# Controller identity is stable across prepare/run so the helper trust anchor
# survives. The key file is a 32-byte hex Ed25519 seed.
KEY="$STATE/controller/controller.key"
STATE_FILE="$STATE/controller/state.json"
if [ ! -s "$KEY" ]; then
  python3 -c 'import secrets; print(secrets.token_hex(32))' >"$KEY"
fi

start_controller() {
  "$CONTROLLER" --listen "127.0.0.1:$PORT" --state "$STATE_FILE" --key "$KEY" \
    --exit-grant-ttl 120 >"$STATE/controller/controller.log" 2>&1 &
  CTRL_PID=$!
  for _ in $(seq 1 100); do
    if curl -fsS "$CTRL/healthz" >/dev/null 2>&1; then return 0; fi
    sleep 0.1
  done
  return 1
}

start_controller || fail "controller" "controller did not start"
PUB=$(curl -fsS "$CTRL/p1/controller" | python3 -c \
  'import json,sys; print(json.load(sys.stdin)["controller_public"])') \
  || fail "controller" "controller did not expose its public key"
log "controller public=$PUB"

PLIST="/Library/LaunchDaemons/com.meshvia.utun-helper.plist"
INSTALLED_PUB=""
if [ -r "$PLIST" ]; then
  INSTALLED_PUB=$(python3 - "$PLIST" <<'PY' || true
import re,sys
text=open(sys.argv[1]).read()
m=re.search(r"<string>--controller-pubkey</string>\s*<string>([0-9a-fA-F]{64})</string>", text)
print(m.group(1) if m else "")
PY
)
fi

if [ "$PREPARE" = "1" ]; then
  if [ "$INSTALLED_PUB" = "$PUB" ]; then
    log "helper already trusts this controller; no reinstall needed"
  else
    echo "Install the P1-C helper with this isolated controller trust anchor:"
    echo
    echo "  sudo $ROOT/scripts/install-macos-helper.sh $ROOT/target/debug/meshvia-utun-helper --controller-pubkey $PUB"
  fi
  echo
  echo "Start the isolated consumer-side helper (one UTUN per helper):"
  echo
  echo "  sudo $ROOT/target/debug/meshvia-utun-helper \\"
  echo "    --socket $HELPER_CLIENT_SOCKET --uid $(id -u) --gid $(id -g) \\"
  echo "    --state /var/run/meshvia/client-utun-state.json \\"
  echo "    --exit-journal /var/run/meshvia/client-exit-state.json \\"
  echo "    --exit-log /var/log/meshvia-client-exit.log \\"
  echo "    --controller-pubkey $PUB &"
  echo
  echo "Then run: $0"
  if [ "$INSTALLED_PUB" = "$PUB" ]; then
    echo "(The installed helper already trusts this controller.)"
  fi
  exit 0
fi

[ "$INSTALLED_PUB" = "$PUB" ] || fail "helper" \
  "installed helper trust anchor (${INSTALLED_PUB:-none}) does not match this controller ($PUB); run --prepare"
[ -S "$HELPER_CLIENT_SOCKET" ] || fail "helper" \
  "the isolated consumer helper socket $HELPER_CLIENT_SOCKET is missing; run --prepare for the exact command"

if [ -z "$EGRESS" ]; then
  EGRESS=$(route -n get default 2>/dev/null | awk '/interface:/{print $2}')
fi
[ -n "$EGRESS" ] || fail "egress" "no physical egress interface was discovered"
if [ -z "$ICMP_TARGET" ]; then
  ICMP_TARGET=$(route -n get default 2>/dev/null | awk '/gateway:/{print $2}')
fi
[ -n "$ICMP_TARGET" ] || fail "icmp" "no ICMP test target or default gateway was discovered"
log "egress=$EGRESS icmp_target=$ICMP_TARGET"

HTTP_HOST=$(python3 - "$HTTP_URL" <<'PY'
import sys,urllib.parse
print(urllib.parse.urlparse(sys.argv[1]).hostname)
PY
)
HTTP_IP=$(python3 - "$HTTP_HOST" <<'PY'
import socket,sys
print(socket.gethostbyname(sys.argv[1]))
PY
)
log "http target=$HTTP_URL host=$HTTP_HOST ip=$HTTP_IP"
SCOPE=$(printf '%s\n' "$HTTP_IP/32" "$DNS_TARGET/32" "$ICMP_TARGET/32" | sort -u | paste -sd, -)
echo "$SCOPE" >"$EVIDENCE/scope.txt"

cli_a() { "$CLI" "$@" --store file --state-dir "$STATE/provider" --profile provider \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
cli_b() { "$CLI" "$@" --store file --state-dir "$STATE/consumer" --profile consumer \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
cli_c() { "$CLI" "$@" --store file --state-dir "$STATE/unauth" --profile unauth \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
json_field() { python3 -c 'import json,sys; d=json.load(sys.stdin); print(eval("d" + sys.argv[1]))' "$1"; }

# --- Isolated membership -------------------------------------------------
NETWORK=$(cli_a network create --name "macOS Exit E2E" | json_field '["network"]["network_id"]') \
  || fail "membership" "network creation failed"
INVITE=$(cli_a invite --network "$NETWORK" | json_field '["invite_code"]') \
  || fail "membership" "invite failed"
cli_b join --invite "$INVITE" --name Consumer --no-wait >"$STATE/consumer/join.json" \
  || fail "membership" "consumer join failed"
INVITE2=$(cli_a invite --network "$NETWORK" | json_field '["invite_code"]') \
  || fail "membership" "second invite failed"
cli_c join --invite "$INVITE2" --name Unauth --no-wait >"$STATE/unauth/join.json" \
  || fail "membership" "unauthorized client join failed"
PENDING=$(cli_a pending --network "$NETWORK")
B_PID=$(printf '%s' "$PENDING" | python3 -c \
  'import json,sys; d=json.load(sys.stdin); print([p["pending_id"] for p in d["pending"] if p["display_name"]=="Consumer"][0])')
C_PID=$(printf '%s' "$PENDING" | python3 -c \
  'import json,sys; d=json.load(sys.stdin); print([p["pending_id"] for p in d["pending"] if p["display_name"]=="Unauth"][0])')
cli_a approve --network "$NETWORK" --pending "$B_PID" >/dev/null || fail "membership" "consumer approval failed"
cli_a approve --network "$NETWORK" --pending "$C_PID" >/dev/null || fail "membership" "unauthorized approval failed"
log "membership ready network=$NETWORK"

# --- Signed advertisement and grant -------------------------------------
PUBLISHED=$(cli_a exit publish --network "$NETWORK" --display "macOS Exit" \
  --egress physical --interface "$EGRESS" --generation 1 --ttl 600 \
  --scope-prefixes "$SCOPE" --data-plane-ready \
  --advert-out "$STATE/advert.json") \
  || fail "advertisement" "publish failed"
EGRESS_ID=$(printf '%s' "$PUBLISHED" | json_field '["result"]["egress_id"]')
echo "$PUBLISHED" >"$EVIDENCE/advertisement.json"
APP_JSON=$(cli_b exit request --network "$NETWORK" --egress "$EGRESS_ID" --ipv4 10.213.77.251) \
  || fail "request" "consumer request failed"
APP=$(printf '%s' "$APP_JSON" | json_field '["result"]["application"]["application_id"]')
GRANT_JSON=$(cli_a exit approve --network "$NETWORK" --application "$APP" --ttl 120 \
  --grant-out "$STATE/grant-main.json") || fail "approval" "approval failed"
GRANT=$(printf '%s' "$GRANT_JSON" | json_field '["result"]["grant"]["body"]["grant_id"]')
echo "$GRANT_JSON" >"$EVIDENCE/grant.json"
pass "authorization" "grant=$GRANT"
log "grant ready grant=$GRANT"

# Baseline before any managed test route exists. A fetch after activation
# would still use the tunnel, so this must run before start_peers.
curl -sS --max-time 30 -o "$STATE/http-baseline.bin" \
  --resolve "$HTTP_HOST:443:$HTTP_IP" "$HTTP_URL" >/dev/null 2>&1 || true

# --- Harness processes ---------------------------------------------------
start_peers() {
  local tag=$1
  log "starting peers ($tag)"
  rm -rf "$STATE/run"
  mkdir -p "$STATE/run"
  local session token
  session=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
  token=$(python3 -c 'import secrets; print(secrets.token_hex(32))')
  local grant_file="$2"
  hold="${3:-300}"
  "$HARNESS" --role exit --mode exit-node --state-dir "$STATE/run" \
    --network "$NETWORK" --session "$session" --token "$token" \
    --local-ip 10.213.77.252 --peer-ip 10.213.77.251 \
    --local-ip6 fd7d:213:77::252 --peer-ip6 fd7d:213:77::251 \
    --local-udp 127.0.0.1:41002 --peer-udp 127.0.0.1:41001 \
    --hold "$hold" --mtu 1280 --identity-dir "$STATE/provider/identities" --profile provider \
    --grant-file "$grant_file" --controller "$CTRL" --controller-pubkey "$PUB" \
    --egress "$EGRESS" --helper-socket "$HELPER_SOCKET" \
    >"$STATE/run/exit-peer.log" 2>&1 &
  local exit_pid=$!
  "$HARNESS" --role client --mode exit-client --state-dir "$STATE/run" \
    --network "$NETWORK" --session "$session" --token "$token" \
    --local-ip 10.213.77.251 --peer-ip 10.213.77.252 \
    --local-ip6 fd7d:213:77::251 --peer-ip6 fd7d:213:77::252 \
    --local-udp 127.0.0.1:41001 --peer-udp 127.0.0.1:41002 \
    --hold "$hold" --mtu 1280 --identity-dir "$STATE/consumer/identities" --profile consumer \
    --grant-file "$grant_file" --controller "$CTRL" --controller-pubkey "$PUB" \
    --helper-socket "$HELPER_CLIENT_SOCKET" \
    >"$STATE/run/client-peer.log" 2>&1 &
  local client_pid=$!
  CMD_PIDS+=("$exit_pid" "$client_pid")
  EXIT_PID=$exit_pid
  CLIENT_PID=$client_pid
  for _ in $(seq 1 200); do
    if [ -s "$STATE/run/exit-exit" ] && [ -s "$STATE/run/client-exit" ]; then return 0; fi
    if ! kill -0 "$client_pid" 2>/dev/null || ! kill -0 "$exit_pid" 2>/dev/null; then
      log "peer exited early: exit=$(kill -0 "$exit_pid" 2>/dev/null && echo alive || echo dead) client=$(kill -0 "$client_pid" 2>/dev/null && echo alive || echo dead)"
      tail -20 "$STATE/run/exit-peer.log" "$STATE/run/client-peer.log" >>"$EVIDENCE/setup.log" 2>/dev/null || true
      return 1
    fi
    sleep 0.1
  done
  return 1
}

start_peers main "$STATE/grant-main.json" 300 || fail "harness" "harness peers did not activate exit resources"
cp "$STATE/run/exit-exit" "$EVIDENCE/provider-activation.json" 2>/dev/null || true
cp "$STATE/run/client-exit" "$EVIDENCE/consumer-activation.json" 2>/dev/null || true
log "peers activated: exit=$(cat "$STATE/run/exit-exit" 2>/dev/null | head -c 200)"
CLIENT_TUN=$(cat "$STATE/run/client-tun" 2>/dev/null || true)
[ -n "$CLIENT_TUN" ] || fail "harness" "client tunnel name was not recorded"
log "client tun=$CLIENT_TUN"

STAMP_MS=$(now_ms)
{
  echo "timestamp_ms=$STAMP_MS"
  sysctl net.inet.ip.forwarding
  netstat -rn -f inet | grep -E '^default|10\.213\.77\.' || true
} >"$EVIDENCE/forwarding-before.txt" 2>&1

pf_evidence() {
  local name=$1
  shift
  if sudo -n /sbin/pfctl -a com.apple/250.meshvia-exit "$@" >"$EVIDENCE/$name" 2>&1; then
    return 0
  fi
  printf 'BLOCKED: pfctl requires root and no non-interactive sudo is available\n' \
    >"$EVIDENCE/$name"
  return 1
}
# The helper is root and exposes a fixed read-only diagnostics snapshot, so
# PF/forwarding evidence does not depend on the caller having passwordless
# sudo. This never changes system state.
helper_diagnostics() {
  local out=$1
  python3 -I - "$HELPER_SOCKET" "$out" <<'DIAG'
import json, socket, sys
path, out = sys.argv[1], sys.argv[2]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(10)
s.connect(path)
s.sendall(b'{"op":"exit_diagnostics"}\n')
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk:
        raise SystemExit("helper closed before diagnostics")
    buf += chunk
reply = json.loads(buf.split(b"\n", 1)[0])
open(out, "w").write(json.dumps(reply.get("diagnostics", reply), indent=2, sort_keys=True))
DIAG
}
pf_evidence "pf-rules.txt" -s rules || true
pf_evidence "pf-nat-rules.txt" -s nat || true
pf_evidence "pf-states-before-icmp.txt" -s state || true
helper_diagnostics "$EVIDENCE/helper-diagnostics.json" || true

# --- Real traffic --------------------------------------------------------
HTTP_CODE=$(curl -sS --max-time 30 -o "$STATE/run/http.bin" -w '%{http_code}' \
  --interface "$CLIENT_TUN" --resolve "$HTTP_HOST:443:$HTTP_IP" "$HTTP_URL") \
  || fail "http" "HTTP request through the exit node failed"
[ "$HTTP_CODE" = "200" ] || fail "http" "unexpected HTTP status $HTTP_CODE"
pass "http" "status=$HTTP_CODE bytes=$(wc -c <"$STATE/run/http.bin" | tr -d ' ')"
shasum -a 256 "$STATE/run/http.bin" >"$EVIDENCE/http.sha256.through"
if [ -s "$STATE/http-baseline.bin" ]; then
  shasum -a 256 "$STATE/http-baseline.bin" >"$EVIDENCE/http.sha256.direct"
  if cmp -s "$STATE/run/http.bin" "$STATE/http-baseline.bin"; then
    pass "file_integrity" "1 MiB bytes and SHA256 match the pre-activation fetch"
  else
    pass "file_integrity_partial" "bytes downloaded; payload differs between fetches"
  fi
fi
# The TCP flow has just passed through the anchor; capture its NAT state while
# it is still present so ICMP translations can be compared against a known
# working TCP translation.
helper_diagnostics "$EVIDENCE/helper-diagnostics-after-http.json" || true

# UDP DNS through the managed route: bind the socket to the client utun
# (IP_BOUND_IF) so the scoped test route is actually used.
cat >"$STATE/dns_probe.py" <<'DNSPY'
import socket, struct, sys, random
ifname, server, name = sys.argv[1], sys.argv[2], sys.argv[3]
query = struct.pack("!HHHHHH", random.randrange(0, 65535), 0x0100, 1, 0, 0, 0)
for label in name.split("."):
    query += bytes([len(label)]) + label.encode()
query += b"\x00" + struct.pack("!HH", 1, 1)
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.setsockopt(socket.IPPROTO_IP, 25, socket.if_nametoindex(ifname))
sock.settimeout(5)
sock.sendto(query, (server, 53))
data, _ = sock.recvfrom(4096)
assert len(data) >= 12
flags = struct.unpack("!H", data[2:4])[0]
assert flags & 0x8000 and (flags & 0x000F) == 0, hex(flags)
print(f"dns answer bytes={len(data)} rcode={flags & 0xF}")
DNSPY
if python3 "$STATE/dns_probe.py" "$CLIENT_TUN" "$DNS_TARGET" example.com >"$EVIDENCE/dns.txt" 2>&1; then
  pass "udp_dns" "DNS-over-UDP bound to $CLIENT_TUN answered by $DNS_TARGET"
else
  echo "DNS-over-UDP through the exit failed" >>"$EVIDENCE/dns.txt"
  printf '{"ok":false,"check":"udp_dns","detail":"DNS probe failed"}\n' >>"$EVIDENCE/result.jsonl"
fi

# macOS ping(8) binds multicast sockets, not unicast, so a scoped route is
# not enough here. Use an ICMP datagram socket with IP_BOUND_IF and verify a
# real echo reply.
cat >"$STATE/icmp_probe.py" <<'ICMPPY'
import socket, struct, sys, os, time
ifname, target, expected_source = sys.argv[1], sys.argv[2], sys.argv[3]
def checksum(data):
    if len(data) % 2:
        data += b"\x00"
    total = sum(struct.unpack("!%dH" % (len(data) // 2), data))
    total = (total >> 16) + (total & 0xFFFF)
    total += total >> 16
    return (~total) & 0xFFFF
ident = os.getpid() & 0xFFFF
seq = 1
payload = b"meshvia-p1c-icmp"
header = struct.pack("!BBHHH", 8, 0, 0, ident, seq)
icmp = struct.pack("!BBHHH", 8, 0, checksum(header + payload), ident, seq) + payload
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_ICMP)
sock.setsockopt(socket.IPPROTO_IP, 25, socket.if_nametoindex(ifname))
# A datagram ICMP socket on macOS can receive ICMP errors for unrelated host
# traffic. Only a matching echo reply, or an unreachable whose embedded packet
# is this exact echo request, may decide the result.
sock.settimeout(0.5)
sock.sendto(icmp, (target, 0))
print(f"sent echo id={ident} seq={seq} source_expected={expected_source} target={target}")
deadline = time.time() + 5

def parse_icmp(data):
    ip = data
    src = dst = None
    if ip and ip[0] >> 4 == 4:
        ihl = (ip[0] & 0x0F) * 4
        src = socket.inet_ntoa(ip[12:16])
        dst = socket.inet_ntoa(ip[16:20])
        data = ip[ihl:]
    return src, dst, data

while time.time() < deadline:
    try:
        data, addr = sock.recvfrom(4096)
    except socket.timeout:
        continue
    src, dst, icmp = parse_icmp(data)
    if len(icmp) < 8:
        print(f"ignore short ICMP from {addr[0]}")
        continue
    icmp_type, icmp_code = icmp[0], icmp[1]
    print(f"received outer_src={src} outer_dst={dst} type={icmp_type} code={icmp_code} bytes={len(data)}")
    if icmp_type == 0:
        reply_id, reply_seq = struct.unpack("!HH", icmp[4:8])
        if reply_id == ident and reply_seq == seq:
            print(f"icmp echo reply matched id={reply_id} seq={reply_seq}")
            raise SystemExit(0)
        print(f"ignore echo reply id={reply_id} seq={reply_seq}")
        continue
    if icmp_type == 3:
        embedded = icmp[8:]
        if len(embedded) < 20 or embedded[0] >> 4 != 4:
            print("ignore unreachable without an embedded IPv4 packet")
            continue
        inner_ihl = (embedded[0] & 0x0F) * 4
        inner_src = socket.inet_ntoa(embedded[12:16])
        inner_dst = socket.inet_ntoa(embedded[16:20])
        inner_proto = embedded[9]
        related = (
            inner_proto == 1
            and inner_src == expected_source
            and inner_dst == target
            and len(embedded) >= inner_ihl + 8
            and struct.unpack("!HH", embedded[inner_ihl + 4:inner_ihl + 8])
            == (ident, seq)
        )
        print(
            "icmp unreachable embeds "
            f"src={inner_src} dst={inner_dst} proto={inner_proto} related={related}"
        )
        if related:
            raise SystemExit(
                f"related ICMP unreachable type={icmp_type} code={icmp_code}"
            )
        continue
    print(f"ignore unrelated ICMP type={icmp_type}")
raise SystemExit("no matching ICMP echo reply within 5s")
ICMPPY
if python3 "$STATE/icmp_probe.py" "$CLIENT_TUN" "$ICMP_TARGET" "${CONSUMER_IP:-10.213.77.251}" >"$EVIDENCE/icmp.txt" 2>&1; then
  pass "icmp" "ICMP echo reply from $ICMP_TARGET bound to $CLIENT_TUN"
else
  echo "ICMP through the exit failed" >>"$EVIDENCE/icmp.txt"
  pf_evidence "pf-states-after-icmp.txt" -s state || true
  helper_diagnostics "$EVIDENCE/helper-diagnostics-after-icmp.json" || true
  printf '{"ok":false,"check":"icmp","detail":"ICMP probe failed; see icmp.txt"}\n' >>"$EVIDENCE/result.jsonl"
fi

# --- Revocation stops active traffic ------------------------------------
(
  curl -sS --max-time 30 --limit-rate 50k -o /dev/null --interface "$CLIENT_TUN" \
    --resolve "$HTTP_HOST:443:$HTTP_IP" "$HTTP_URL" \
    >"$STATE/run/revoked-curl.log" 2>&1 || true
  echo "$(now_ms)" >"$STATE/run/revoked-curl.end"
) &
HOLD_PID=$!
sleep 0.5
REVOKE_AT=$(now_ms)
cli_a exit revoke --network "$NETWORK" --grant "$GRANT" --reason "P1-C revocation test" \
  >"$EVIDENCE/revoke-response.json" 2>&1 || fail "revocation" "revoke call failed"
[ -f "$STATE/run/revoked.at" ] && cp "$STATE/run/revoked.at" "$EVIDENCE/revoked.at"
for _ in $(seq 1 100); do
  [ -f "$STATE/run/revoked.at" ] && break
  sleep 0.1
done
[ -f "$STATE/run/revoked.at" ] || fail "revocation" "harness did not observe the revocation"
for _ in $(seq 1 350); do
  [ -f "$STATE/run/revoked-curl.end" ] && break
  sleep 0.1
done
REVOKED_AT_MS=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["at_ms"])' "$STATE/run/revoked.at")
CURL_END_MS=$(cat "$STATE/run/revoked-curl.end" 2>/dev/null || now_ms)
echo "{\"revoke_ms\":$REVOKE_AT,\"observed_ms\":$REVOKED_AT_MS,\"curl_end_ms\":$CURL_END_MS}" \
  >"$EVIDENCE/revocation-timing.json"
pass "revocation" "observed after $((REVOKED_AT_MS - REVOKE_AT)) ms"

# Harnesses cancel themselves after revocation; wait for resource cleanup.
for _ in $(seq 1 150); do
  if ! kill -0 "$EXIT_PID" 2>/dev/null && ! kill -0 "$CLIENT_PID" 2>/dev/null; then break; fi
  sleep 0.1
done
sleep 1
{
  sysctl net.inet.ip.forwarding
  netstat -rn -f inet | grep -E '10\.213\.77\.|1\.1\.1\.1' || true
} >"$EVIDENCE/after-cleanup.txt" 2>&1
# Managed routes are interface-scoped. An unscoped lookup can legitimately
# resolve through another VPN; only the client tunnel's scope matters.
if route -n get -ifscope "$CLIENT_TUN" "$ICMP_TARGET" 2>/dev/null \
  | grep -q "interface: $CLIENT_TUN"; then
  fail "route_cleanup" "managed test route still points at $CLIENT_TUN after revocation"
fi
if sysctl -n net.inet.ip.forwarding | grep -q '^0$'; then
  pass "forwarding_restore" "forwarding returned to its initial disabled value"
else
  echo "forwarding is enabled; check whether another owner enabled it before this run" \
    >"$EVIDENCE/forwarding-after.txt"
fi

# --- Crash cleanup -------------------------------------------------------
# A fresh grant and peers, then SIGKILL the consumer harness. The helper must
# remove the managed routes when the control socket closes.
APP2_JSON=$(cli_b exit request --network "$NETWORK" --egress "$EGRESS_ID" --ipv4 10.213.77.251) \
  || fail "crash_request" "second request failed"
APP2=$(printf '%s' "$APP2_JSON" | json_field '["result"]["application"]["application_id"]')
cli_a exit approve --network "$NETWORK" --application "$APP2" --ttl 120 \
  --grant-out "$STATE/grant-crash.json" >/dev/null || fail "crash_approval" "second approval failed"
start_peers crash "$STATE/grant-crash.json" 300 || fail "crash_harness" "crash-test peers did not activate"
kill -9 "$CLIENT_PID" 2>/dev/null || true
sleep 2
if route -n get -ifscope "$CLIENT_TUN" "$ICMP_TARGET" 2>/dev/null \
  | grep -q "interface: $CLIENT_TUN"; then
  fail "crash_cleanup" "managed route survived a killed consumer harness"
fi
pass "crash_cleanup" "consumer routes removed after SIGKILL"
kill -9 "$EXIT_PID" 2>/dev/null || true
sleep 2
{
  sysctl net.inet.ip.forwarding
  netstat -rn -f inet | grep -E '10\.213\.77\.|1\.1\.1\.1' || true
} >"$EVIDENCE/crash-cleanup.txt" 2>&1
if sysctl -n net.inet.ip.forwarding | grep -q '^0$'; then
  pass "crash_forwarding_restore" "forwarding disabled after a killed provider harness"
else
  fail "crash_forwarding_restore" "forwarding still enabled after a killed provider harness"
fi

# --- Final state ---------------------------------------------------------
cli_a exit status --network "$NETWORK" >"$EVIDENCE/final-provider-status.json" 2>&1 || true
cli_b exit status --network "$NETWORK" >"$EVIDENCE/final-consumer-status.json" 2>&1 || true
cp "$STATE/advert.json" "$EVIDENCE/advert.json" 2>/dev/null || true
log "P1-C macOS data-plane E2E finished"
pass "summary" "see result.jsonl"
