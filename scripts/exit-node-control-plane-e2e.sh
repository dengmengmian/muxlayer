#!/bin/sh
# P1-B Exit Node Control Plane E2E.
#
# Real controller HTTP API + real Noise session + real Linux TUN forwarding.
# The provider advertises a signed exit; the consumer is approved by the
# controller; one unauthorized client is rejected by the data plane; a real
# revocation stops new and active flows. MySQL is not involved.
#
# Runs inside meshvia-e2e:alpine with --privileged.
set -eu

case "$(uname -m)" in
  aarch64|arm64) DEFAULT_TARGET=aarch64-unknown-linux-musl ;;
  *) DEFAULT_TARGET=x86_64-unknown-linux-musl ;;
esac
BIN="${BIN:-/repo/target/$DEFAULT_TARGET/debug/examples/exit_node_peer}"
CONTROLLER="${CONTROLLER:-/repo/target/$DEFAULT_TARGET/debug/meshvia-controller}"
CLI="${CLI:-/repo/target/$DEFAULT_TARGET/debug/meshvia-p1-node}"
STATE="${STATE:-/state}"
EVIDENCE="$STATE/evidence"
CTRL="http://127.0.0.1:19641"
CTRL_CLIENT="http://172.31.1.1:19641"
NETWORK=""
TOKEN_A=""
TOKEN_B=""
SESSION_A=""
SESSION_B=""
CTRL_PID=""

log() { printf '%s\n' "$*" | tee -a "$EVIDENCE/setup.log"; }
fail() {
  printf '{"ok":false,"stage":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"
  exit 1
}
randhex() { python3 -c 'import secrets,sys; print(secrets.token_hex(int(sys.argv[1])))' "$1"; }
now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }

cleanup() {
  set +e
  [ -n "$CTRL_PID" ] && kill "$CTRL_PID" 2>/dev/null
  for pidfile in "$STATE"/*/peer.pid; do
    [ -s "$pidfile" ] && kill "$(cat "$pidfile")" 2>/dev/null
  done
  for ns in client exit svc; do
    ip netns pids "$ns" 2>/dev/null | while read -r pid; do kill "$pid" 2>/dev/null; done
  done
  ip netns del client 2>/dev/null
  ip netns del exit 2>/dev/null
  ip netns del svc 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$EVIDENCE" "$STATE/controller" "$STATE/auth/client" "$STATE/auth/exit" \
  "$STATE/unauth/client" "$STATE/unauth/exit" "$STATE/oldgrant/client" "$STATE/oldgrant/exit" \
  "$STATE/expiry/client" "$STATE/expiry/exit" "$STATE/reauth/client" "$STATE/reauth/exit" \
  "$STATE/spoof/client" "$STATE/spoof/exit" \
  "$STATE/provider/identities" "$STATE/consumer/identities" "$STATE/unauth/identities"
: >"$EVIDENCE/result.jsonl"

[ -x "$BIN" ] || fail "baseline" "harness binary $BIN is missing"
[ -x "$CONTROLLER" ] || fail "baseline" "controller binary $CONTROLLER is missing"
[ -x "$CLI" ] || fail "baseline" "CLI binary $CLI is missing"
[ -e /dev/net/tun ] || {
  mkdir -p /dev/net
  mknod /dev/net/tun c 10 200 || fail "baseline" "cannot create /dev/net/tun"
}
chmod 666 /dev/net/tun

# Topology: client --veth-- exit --veth-- service.
ip netns add client || fail "netns" "cannot create client namespace"
ip netns add exit || fail "netns" "cannot create exit namespace"
ip netns add svc || fail "netns" "cannot create service namespace"

ip link add veth-client type veth peer name veth-exitc
ip link set veth-client netns client
ip link set veth-exitc netns exit
ip -n client addr add 172.31.1.2/24 dev veth-client
ip -n exit addr add 172.31.1.1/24 dev veth-exitc
ip -n client link set veth-client up
ip -n exit link set veth-exitc up
ip -n client link set lo up
ip -n exit link set lo up

ip link add veth-exit-svc type veth peer name veth-svc
ip link set veth-exit-svc netns exit
ip link set veth-svc netns svc
ip -n exit addr add 172.31.2.1/24 dev veth-exit-svc
ip -n svc addr add 172.31.2.2/24 dev veth-svc
ip -n exit link set veth-exit-svc up
ip -n svc link set veth-svc up
ip -n svc link set lo up
ip -n svc route add 10.213.77.0/24 via 172.31.2.1

ip netns exec exit sh -c 'echo 1 > /proc/sys/net/ipv4/ip_forward' >>"$EVIDENCE/setup.log" 2>&1 \
  || fail "forwarding" "cannot enable IPv4 forwarding in the exit namespace"
ip netns exec exit iptables -t nat -A POSTROUTING -s 10.213.77.0/24 -o veth-exit-svc -j MASQUERADE \
  || fail "nat" "cannot install SNAT rule"
ip netns exec exit iptables -A FORWARD -i veth-exitc -o veth-exit-svc -j ACCEPT \
  || fail "nat" "cannot install forward rule"
ip netns exec exit iptables -A FORWARD -i veth-exit-svc -o veth-exitc -j ACCEPT \
  || fail "nat" "cannot install return forward rule"
log "topology ready"

# Service: 1 MiB HTTP payload, UDP echo, DNS responder, hold connection.
dd if=/dev/urandom of="$STATE/svc-payload.bin" bs=1024 count=1024 2>>"$EVIDENCE/setup.log"
sha256sum "$STATE/svc-payload.bin" >"$EVIDENCE/payload.sha256.before"
mkdir -p "$STATE/svc"
cp "$STATE/svc-payload.bin" "$STATE/svc/payload.bin"

cat >"$STATE/svc/udp_echo.py" <<'PY'
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("172.31.2.2", 19000))
while True:
    data, addr = s.recvfrom(65535)
    s.sendto(data, addr)
PY

cat >"$STATE/svc/udp_client.py" <<'PY'
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(10)
s.sendto(b"meshvia-udp-e2e", ("172.31.2.2", 19000))
data, _ = s.recvfrom(65535)
assert data == b"meshvia-udp-e2e", data
print("udp-ok")
PY

cat >"$STATE/svc/dns_server.py" <<'PY'
import socket, struct
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("172.31.2.2", 53))
while True:
    query, addr = s.recvfrom(4096)
    if len(query) < 12:
        continue
    # Copy the question, answer A 172.31.2.2 for any QNAME.
    qend = 12
    while qend < len(query) and query[qend] != 0:
        qend += 1 + query[qend]
    qend += 1 + 4
    header = query[:2] + struct.pack("!HHHHH", 0x8180, 1, 1, 0, 0)
    answer = b"\xc0\x0c" + struct.pack("!HHIH", 1, 1, 60, 4) + socket.inet_aton("172.31.2.2")
    s.sendto(header + query[12:qend] + answer, addr)
PY

cat >"$STATE/svc/dns_client.py" <<'PY'
import socket, struct
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(10)
q = struct.pack("!HHHHHH", 0x4d56, 0x0100, 1, 0, 0, 0)
for label in (b"example", b"com"):
    q += bytes([len(label)]) + label
q += b"\x00" + struct.pack("!HH", 1, 1)
s.sendto(q, ("172.31.2.2", 53))
r, _ = s.recvfrom(4096)
assert r[:2] == b"\x4d\x56", r
flags = struct.unpack("!H", r[2:4])[0]
assert flags & 0x8000 and flags & 0xF == 0, flags
assert struct.unpack("!H", r[6:8])[0] >= 1, r
print("dns-ok")
PY

cat >"$STATE/svc/hold_server.py" <<'PY'
import socket, time
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("172.31.2.2", 8081))
s.listen(4)
while True:
    conn, _ = s.accept()
    conn.sendall(b"HELLO\n")
    try:
        for _ in range(150):
            time.sleep(0.2)
            conn.sendall(b"TICK\n")
    except Exception:
        pass
    conn.close()
PY

cat >"$STATE/svc/hold_client.py" <<'PY'
import socket, time
s = socket.create_connection(("172.31.2.2", 8081), timeout=10)
hello = s.recv(64)
print("hold-connected", hello.decode().strip(), int(time.time() * 1000), flush=True)
s.settimeout(1.0)
deadline = time.time() + 30
while time.time() < deadline:
    try:
        data = s.recv(64)
    except socket.timeout:
        continue
    except Exception as error:
        print("hold-error", type(error).__name__, int(time.time() * 1000), flush=True)
        break
    if not data:
        print("hold-eof", int(time.time() * 1000), flush=True)
        break
    for _line in data.splitlines():
        print("hold-tick", int(time.time() * 1000), flush=True)
PY

(cd "$STATE/svc" && ip netns exec svc python3 -u -m http.server 8080 --bind 172.31.2.2 \
  >"$EVIDENCE/http.log" 2>&1) &
ip netns exec svc python3 "$STATE/svc/udp_echo.py" >"$EVIDENCE/udp.log" 2>&1 &
ip netns exec svc python3 "$STATE/svc/dns_server.py" >"$EVIDENCE/dns.log" 2>&1 &
ip netns exec svc python3 "$STATE/svc/hold_server.py" >"$EVIDENCE/hold.log" 2>&1 &
for _ in $(seq 1 100); do
  if ip netns exec svc python3 -c \
    'import socket; socket.create_connection(("172.31.2.2", 8080), 1).close()' >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
ip netns exec svc python3 -c \
  'import socket; socket.create_connection(("172.31.2.2", 8080), 1).close()' \
  >>"$EVIDENCE/service-check.log" 2>&1 \
  || fail "service" "HTTP test service did not start"
log "service ready"

# Controller in the exit namespace. It has no relay and no production state.
ip netns exec exit "$CONTROLLER" --listen 0.0.0.0:19641 \
  --state "$STATE/controller/state.json" --key "$STATE/controller/controller.key" \
  --exit-grant-ttl 120 >"$STATE/controller/controller.log" 2>&1 &
CTRL_PID=$!
for _ in $(seq 1 100); do
  if ip netns exec exit curl -fsS "$CTRL/healthz" >/dev/null 2>&1; then break; fi
  sleep 0.1
done
PUB=$(ip netns exec exit curl -fsS "$CTRL/p1/controller" | python3 -c \
  'import json,sys; print(json.load(sys.stdin)["controller_public"])') \
  || fail "controller" "controller did not answer"
log "controller public=$PUB"

cli_a() {
  ip netns exec exit "$CLI" "$@" --store file --state-dir "$STATE/provider" \
    --profile provider --controller "$CTRL" --controller-pubkey "$PUB"
}
cli_b() {
  ip netns exec exit "$CLI" "$@" --store file --state-dir "$STATE/consumer" \
    --profile consumer --controller "$CTRL" --controller-pubkey "$PUB"
}
cli_c() {
  ip netns exec exit "$CLI" "$@" --store file --state-dir "$STATE/unauth" \
    --profile unauth --controller "$CTRL" --controller-pubkey "$PUB"
}
json_field() {
  python3 -c 'import json,sys; d=json.load(sys.stdin); print(eval("d" + sys.argv[1]))' "$1"
}

# Membership: provider is admin; consumer and unauthorized client are members.
NETWORK=$(cli_a network create --name "Exit E2E" | json_field '["network"]["network_id"]') \
  || fail "membership" "network creation failed"
INVITE=$(cli_a invite --network "$NETWORK" | json_field '["invite_code"]') \
  || fail "membership" "invite failed"
cli_b join --invite "$INVITE" --name Consumer --no-wait >"$STATE/consumer/join.json" \
  || fail "membership" "consumer join failed"
# An invite is reserved by the first pending device; issue a separate invite
# for the unauthorized member.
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

# E02: signed advertisement.
PUBLISHED=$(cli_a exit publish --network "$NETWORK" --display "E2E Exit" \
  --egress physical --interface veth-exit-svc --generation 1 --ttl 600 \
  --data-plane-ready --advert-out "$STATE/advert.json") \
  || fail "advertisement" "publish failed"
EGRESS=$(printf '%s' "$PUBLISHED" | json_field '["result"]["egress_id"]')
AVAIL=$(printf '%s' "$PUBLISHED" | json_field '["result"]["availability"]')
[ "$AVAIL" = "data_plane_ready" ] || fail "advertisement" "unexpected availability $AVAIL"
echo "{\"ok\":true,\"check\":\"signed_advertisement\",\"egress\":\"$EGRESS\",\"availability\":\"$AVAIL\"}" >>"$EVIDENCE/result.jsonl"

# E03: consumer request and admin approval, with grant artifact for the peers.
LISTED=$(cli_b exit list --network "$NETWORK") || fail "discovery" "list failed"
echo "$LISTED" >"$EVIDENCE/list-before-approval.json"
printf '%s' "$LISTED" | python3 -c \
  'import json,sys; d=json.load(sys.stdin)["result"]; assert len(d["nodes"])==1; assert not d["my_grants"]' \
  || fail "discovery" "unexpected list state"
APP_JSON=$(cli_b exit request --network "$NETWORK" --egress "$EGRESS" --ipv4 10.213.77.251) \
  || fail "request" "consumer request failed"
APP=$(printf '%s' "$APP_JSON" | json_field '["result"]["application"]["application_id"]')
GRANT_JSON=$(cli_a exit approve --network "$NETWORK" --application "$APP" --ttl 300 \
  --grant-out "$STATE/grant.json") || fail "approval" "approval failed"
GRANT=$(printf '%s' "$GRANT_JSON" | json_field '["result"]["grant"]["body"]["grant_id"]')
echo "{\"ok\":true,\"check\":\"approval\",\"application\":\"$APP\",\"grant\":\"$GRANT\"}" >>"$EVIDENCE/result.jsonl"
log "grant ready grant=$GRANT"

start_peer() {
  role=$1 mode=$2 ns=$3 state=$4 identity=$5 profile=$6 grant=$7 controller=$8
  local_ip=$9 peer_ip=${10} local_ip6=${11} peer_ip6=${12} local_udp=${13} peer_udp=${14}
  session=${15} token=${16}
  mkdir -p "$state"
  set -- --role "$role" --mode "$mode" --state-dir "$state" --network "$NETWORK" \
    --session "$session" --token "$token" --local-ip "$local_ip" --peer-ip "$peer_ip" \
    --local-ip6 "$local_ip6" --peer-ip6 "$peer_ip6" --local-udp "$local_udp" \
    --peer-udp "$peer_udp" --hold 300 --mtu 1280 --identity-dir "$identity" --profile "$profile" \
    --poll-ms 500
  if [ -n "$grant" ]; then set -- "$@" --grant-file "$grant"; fi
  if [ -n "$controller" ]; then
    set -- "$@" --controller "$controller" --controller-pubkey "$PUB"
  fi
  ip netns exec "$ns" "$BIN" "$@" >"$state/peer.log" 2>&1 &
  echo $! >"$state/peer.pid"
}

publish_record() {
  from=$1 to=$2 source_role=$3 peer_role=$4
  for _ in $(seq 1 200); do
    if [ -s "$from/$source_role.record.json" ] && [ -s "$to/$peer_role.record.json" ]; then
      cp "$from/$source_role.record.json" "$from/$source_role.record.json.tmp"
      mv "$from/$source_role.record.json.tmp" "$to/$source_role.record.json" 2>/dev/null || true
      cp "$to/$peer_role.record.json" "$to/$peer_role.record.json.tmp"
      mv "$to/$peer_role.record.json.tmp" "$from/$peer_role.record.json" 2>/dev/null || true
      return 0
    fi
    sleep 0.1
  done
  return 1
}

wait_tun() {
  state=$1
  for _ in $(seq 1 300); do
    if [ -s "$state/tun.name" ]; then cat "$state/tun.name"; return 0; fi
    sleep 0.1
  done
  return 1
}

bridge_stat() {
  python3 -c 'import json,sys
lines = [line for line in open(sys.argv[1]) if line.strip()]
if not lines: print(0)
else: print(json.loads(lines[-1]).get(sys.argv[2], 0))' "$1" "$2" 2>/dev/null || echo 0
}

# ---------------------------------------------------------------------------
# E01: unauthorized consumer - normal Mesh ping works, internet forwarding fails
# ---------------------------------------------------------------------------
TOKEN_C=$(randhex 32); SESSION_C=$(randhex 16)
start_peer client exit-client client "$STATE/unauth/client" "$STATE/unauth/identities" unauth "" "$CTRL_CLIENT" \
  10.213.77.250 10.213.77.253 fd7d:213:77::250 fd7d:213:77::253 172.31.1.2:41000 172.31.1.1:41001 "$SESSION_C" "$TOKEN_C"
start_peer exit exit-node exit "$STATE/unauth/exit" "$STATE/provider/identities" provider "" "$CTRL" \
  10.213.77.253 10.213.77.250 fd7d:213:77::253 fd7d:213:77::250 172.31.1.1:41001 172.31.1.2:41000 "$SESSION_C" "$TOKEN_C"
publish_record "$STATE/unauth/client" "$STATE/unauth/exit" client exit || fail "unauth" "record exchange failed"
U_TUN=$(wait_tun "$STATE/unauth/client") || fail "unauth" "unauthorized client TUN missing"
wait_tun "$STATE/unauth/exit" >/dev/null || fail "unauth" "unauthorized exit TUN missing"
# Give the unauthorized client a route into the exit so the packet really
# reaches the exit filter instead of failing with "network unreachable".
ip -n client route add 172.31.2.2/32 dev "$U_TUN" || fail "unauth" "cannot route to the service through the TUN"
ip netns exec client ip route get 172.31.2.2 | grep -q "$U_TUN" \
  || fail "unauth" "unauthorized service traffic did not select the MeshVia TUN"
sleep 1
ip netns exec client ping -c 2 -W 3 10.213.77.253 >"$EVIDENCE/unauth-ping.log" 2>&1 \
  || fail "unauth" "normal Mesh ping to the exit overlay failed"
if ip netns exec client curl -sS --max-time 4 -o /dev/null http://172.31.2.2:8080/ >"$EVIDENCE/unauth-curl.log" 2>&1; then
  fail "unauth" "unauthorized internet forwarding unexpectedly succeeded"
fi
for _ in $(seq 1 30); do
  [ "$(bridge_stat "$STATE/unauth/exit/bridge-status.jsonl" inbound_blocked)" -ge 1 ] && break
  sleep 0.1
done
BLOCKED=$(bridge_stat "$STATE/unauth/exit/bridge-status.jsonl" inbound_blocked)
[ "$BLOCKED" -ge 1 ] || fail "unauth" "exit did not reject the unauthorized packet at the data plane"
echo "{\"ok\":true,\"check\":\"unauthorized_forwarding_rejected\",\"mesh_ping\":true,\"inbound_blocked\":$BLOCKED}" >>"$EVIDENCE/result.jsonl"
kill "$(cat "$STATE/unauth/client/peer.pid")" "$(cat "$STATE/unauth/exit/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/unauth/client/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/unauth/exit/peer.pid")" 2>/dev/null || true
# Let the kernel release the closed TUNs and UDP sockets before reusing the
# same namespace for the authorized pair.
sleep 1
ip -n client route del default 2>/dev/null || true
log "E01 unauthorized forwarding rejected"

# ---------------------------------------------------------------------------
# E04: authorized data plane: TCP 1 MiB, UDP, ICMP, DNS, SNAT, default route
# ---------------------------------------------------------------------------
TOKEN_A=$(randhex 32); SESSION_A=$(randhex 16)
CLIENT_STATE="$STATE/auth/client"; EXIT_STATE="$STATE/auth/exit"
start_peer client exit-client client "$CLIENT_STATE" "$STATE/consumer/identities" consumer \
  "$STATE/grant.json" "$CTRL_CLIENT" 10.213.77.251 10.213.77.252 \
  fd7d:213:77::251 fd7d:213:77::252 172.31.1.2:40000 172.31.1.1:40001 "$SESSION_A" "$TOKEN_A"
start_peer exit exit-node exit "$EXIT_STATE" "$STATE/provider/identities" provider \
  "$STATE/grant.json" "$CTRL" 10.213.77.252 10.213.77.251 \
  fd7d:213:77::252 fd7d:213:77::251 172.31.1.1:40001 172.31.1.2:40000 "$SESSION_A" "$TOKEN_A"
publish_record "$CLIENT_STATE" "$EXIT_STATE" client exit || fail "data" "record exchange failed"
CLIENT_TUN=$(wait_tun "$CLIENT_STATE") || fail "data" "client TUN missing"
EXIT_TUN=$(wait_tun "$EXIT_STATE") || fail "data" "exit TUN missing"
echo "$CLIENT_TUN" >"$EVIDENCE/client.tun"; echo "$EXIT_TUN" >"$EVIDENCE/exit.tun"
ip -n client route add default dev "$CLIENT_TUN" || fail "route" "cannot install client default route"
ip -n client route get 172.31.2.2 >"$EVIDENCE/client-route.txt" 2>&1
ip -n exit route get 10.213.77.251 >"$EVIDENCE/exit-route.txt" 2>&1
sleep 1

HTTP_CODE=$(ip netns exec client curl -sS --max-time 20 -o "$STATE/client-download.bin" -w '%{http_code}' \
  http://172.31.2.2:8080/payload.bin) || fail "tcp" "client curl failed"
[ "$HTTP_CODE" = "200" ] || fail "tcp" "unexpected HTTP status $HTTP_CODE"
sha256sum "$STATE/client-download.bin" >"$EVIDENCE/payload.sha256.after"
cmp -s "$STATE/client-download.bin" "$STATE/svc-payload.bin" || fail "tcp" "HTTP payload differs"
grep -q '172.31.2.1' "$EVIDENCE/http.log" || fail "nat" "service did not observe the exit SNAT address"
echo '{"ok":true,"check":"tcp_http_1mib","status":200,"sha256":"match","snat":true}' >>"$EVIDENCE/result.jsonl"

ip netns exec client python3 "$STATE/svc/udp_client.py" \
  >"$EVIDENCE/udp-client.out" 2>"$EVIDENCE/udp-client.err" \
  || fail "udp" "UDP echo through the exit node failed"
grep -q 'udp-ok' "$EVIDENCE/udp-client.out" || fail "udp" "UDP payload mismatch"
echo '{"ok":true,"check":"udp_echo"}' >>"$EVIDENCE/result.jsonl"

ip netns exec client ping -c 2 -W 5 172.31.2.2 >>"$EVIDENCE/ping.log" 2>&1 \
  || fail "icmp" "ICMP echo through the exit node failed"
echo '{"ok":true,"check":"icmp_echo"}' >>"$EVIDENCE/result.jsonl"

ip netns exec client python3 "$STATE/svc/dns_client.py" \
  >"$EVIDENCE/dns-client.out" 2>"$EVIDENCE/dns-client.err" \
  || fail "dns" "DNS through the exit node failed"
grep -q 'dns-ok' "$EVIDENCE/dns-client.out" || fail "dns" "DNS response mismatch"
echo '{"ok":true,"check":"dns_udp"}' >>"$EVIDENCE/result.jsonl"

if ip netns exec client ip route get 172.31.2.2 | grep -q "$CLIENT_TUN"; then
  echo '{"ok":true,"check":"client_default_route_owns_service_traffic"}' >>"$EVIDENCE/result.jsonl"
else
  fail "route" "client traffic did not select the MeshVia TUN"
fi
ip netns exec exit iptables -t nat -L POSTROUTING -n -v >"$EVIDENCE/nat-counters-before-revoke.txt" 2>&1 || true
log "E04 authorized data plane PASS"

# ---------------------------------------------------------------------------
# E05: revocation must stop new and active flows
# ---------------------------------------------------------------------------
# Start a long-lived TCP flow through the exit.
ip netns exec client python3 "$STATE/svc/hold_client.py" >"$STATE/hold-client.out" 2>&1 &
HOLD_CLIENT=$!
for _ in $(seq 1 50); do
  grep -q '^hold-tick' "$STATE/hold-client.out" && break
  sleep 0.1
done
grep -q 'hold-connected' "$STATE/hold-client.out" || fail "revocation" "active TCP flow did not connect"
grep -q '^hold-tick' "$STATE/hold-client.out" || fail "revocation" "active TCP flow delivered no data before revocation"

REVOKE_AT=$(now_ms)
cli_a exit revoke --network "$NETWORK" --grant "$GRANT" --reason "E2E revocation" \
  >"$STATE/revoke.json" || fail "revocation" "revoke command failed"
for _ in $(seq 1 100); do
  [ -s "$CLIENT_STATE/revoked.at" ] && [ -s "$EXIT_STATE/revoked.at" ] && break
  sleep 0.1
done
[ -s "$CLIENT_STATE/revoked.at" ] || fail "revocation" "client did not record revocation"
[ -s "$EXIT_STATE/revoked.at" ] || fail "revocation" "exit did not record revocation"
CLIENT_STOP=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["at_ms"])' "$CLIENT_STATE/revoked.at")
EXIT_STOP=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["at_ms"])' "$EXIT_STATE/revoked.at")
FIRST_REJECT=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("first_reject_ms") or 0)' "$EXIT_STATE/revoked.at")
EFFECT_MS=$(( (CLIENT_STOP < EXIT_STOP ? CLIENT_STOP : EXIT_STOP) - REVOKE_AT ))
FIRST_REJECT_MS=$([ "$FIRST_REJECT" -gt 0 ] && echo $((FIRST_REJECT - REVOKE_AT)) || echo 0)
cat >"$EVIDENCE/revocation-timing.json" <<EOF
{"revoke_at_ms":$REVOKE_AT,"client_stop_ms":$CLIENT_STOP,"exit_stop_ms":$EXIT_STOP,"effect_ms":$EFFECT_MS,"first_reject_ms":$FIRST_REJECT_MS}
EOF
[ "$EFFECT_MS" -le 5000 ] || fail "revocation" "revocation propagation exceeded 5 s: ${EFFECT_MS} ms"
# The active TCP flow is a real flow through the exit. After revocation the
# client must not receive any payload more than 2 s later, even if the local
# socket has not been reset.
sleep 2
kill "$HOLD_CLIENT" 2>/dev/null || true
wait "$HOLD_CLIENT" 2>/dev/null || true
LATE_TICKS=$(awk -v t="$REVOKE_AT" '$1 == "hold-tick" && $2 > t + 2000 { count++ } END { print count + 0 }' "$STATE/hold-client.out")
[ "$LATE_TICKS" -eq 0 ] || fail "revocation" "active flow received $LATE_TICKS payload ticks after revocation"
if ip netns exec client curl -sS --max-time 3 -o /dev/null http://172.31.2.2:8080/ >/dev/null 2>&1; then
  fail "revocation" "new connection succeeded after revocation"
fi
echo "{\"ok\":true,\"check\":\"revocation_stops_flows\",\"effect_ms\":$EFFECT_MS,\"first_reject_ms\":$FIRST_REJECT_MS,\"late_ticks\":$LATE_TICKS}" >>"$EVIDENCE/result.jsonl"
log "E05 revocation PASS effect_ms=$EFFECT_MS first_reject_ms=$FIRST_REJECT_MS"

kill "$(cat "$CLIENT_STATE/peer.pid")" "$(cat "$EXIT_STATE/peer.pid")" 2>/dev/null || true
wait "$(cat "$CLIENT_STATE/peer.pid")" 2>/dev/null || true
wait "$(cat "$EXIT_STATE/peer.pid")" 2>/dev/null || true
ip -n client route del default 2>/dev/null || true
sleep 1

# ---------------------------------------------------------------------------
# E08: short-TTL expiry stops the data plane without a controller write
# ---------------------------------------------------------------------------
APP3_JSON=$(cli_b exit request --network "$NETWORK" --egress "$EGRESS" --ipv4 10.213.77.251) \
  || fail "expiry" "request failed"
APP3=$(printf '%s' "$APP3_JSON" | json_field '["result"]["application"]["application_id"]')
cli_a exit approve --network "$NETWORK" --application "$APP3" --ttl 15 \
  --grant-out "$STATE/grant3.json" >/dev/null || fail "expiry" "short-TTL approval failed"
SESSION_F=$(randhex 16); TOKEN_F=$(randhex 32)
start_peer client exit-client client "$STATE/expiry/client" "$STATE/consumer/identities" consumer \
  "$STATE/grant3.json" "$CTRL_CLIENT" 10.213.77.251 10.213.77.252 \
  fd7d:213:77::251 fd7d:213:77::252 172.31.1.2:44000 172.31.1.1:44001 "$SESSION_F" "$TOKEN_F"
start_peer exit exit-node exit "$STATE/expiry/exit" "$STATE/provider/identities" provider \
  "$STATE/grant3.json" "$CTRL" 10.213.77.252 10.213.77.251 \
  fd7d:213:77::252 fd7d:213:77::251 172.31.1.1:44001 172.31.1.2:44000 "$SESSION_F" "$TOKEN_F"
publish_record "$STATE/expiry/client" "$STATE/expiry/exit" client exit || fail "expiry" "record exchange failed"
E_TUN=$(wait_tun "$STATE/expiry/client") || fail "expiry" "client TUN missing"
wait_tun "$STATE/expiry/exit" >/dev/null || fail "expiry" "exit TUN missing"
ip -n client route add default dev "$E_TUN" || fail "expiry" "default route failed"
sleep 1
# The bounded TTL must still allow one real transfer before it elapses.
HTTP_CODE=$(ip netns exec client curl -sS --max-time 8 -o /dev/null -w '%{http_code}' \
  http://172.31.2.2:8080/payload.bin) || fail "expiry" "data plane failed before expiry"
[ "$HTTP_CODE" = "200" ] || fail "expiry" "unexpected pre-expiry status $HTTP_CODE"
for _ in $(seq 1 300); do
  if [ -s "$STATE/expiry/client/revoked.at" ] && [ -s "$STATE/expiry/exit/revoked.at" ]; then break; fi
  sleep 0.1
done
[ -s "$STATE/expiry/exit/revoked.at" ] || fail "expiry" "exit did not record expiry"
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["status"] == "expired", d' \
  "$STATE/expiry/exit/revoked.at" || fail "expiry" "exit did not record the grant as expired"
if ip netns exec client curl -sS --max-time 4 -o /dev/null http://172.31.2.2:8080/ >/dev/null 2>&1; then
  fail "expiry" "expired grant still forwarded a new connection"
fi
echo '{"ok":true,"check":"grant_expiry"}' >>"$EVIDENCE/result.jsonl"
kill "$(cat "$STATE/expiry/client/peer.pid")" "$(cat "$STATE/expiry/exit/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/expiry/client/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/expiry/exit/peer.pid")" 2>/dev/null || true
ip -n client route del default 2>/dev/null || true
sleep 1
log "E08 expiry PASS"

# ---------------------------------------------------------------------------
# E06: reauthorization; old grant stays invalid, new grant works
# ---------------------------------------------------------------------------
APP2_JSON=$(cli_b exit request --network "$NETWORK" --egress "$EGRESS" --ipv4 10.213.77.251) \
  || fail "reauth" "second request failed"
APP2=$(printf '%s' "$APP2_JSON" | json_field '["result"]["application"]["application_id"]')
GRANT2_JSON=$(cli_a exit approve --network "$NETWORK" --application "$APP2" --ttl 300 \
  --grant-out "$STATE/grant2.json") || fail "reauth" "second approval failed"
GRANT2=$(printf '%s' "$GRANT2_JSON" | json_field '["result"]["grant"]["body"]["grant_id"]')
[ "$GRANT2" != "$GRANT" ] || fail "reauth" "reapproval reused the revoked grant id"
# The old grant artifact must not be usable. The loader accepts its signature
# and TTL, but the real controller poll must mark it revoked.
SESSION_D=$(randhex 16); TOKEN_D=$(randhex 32)
start_peer client exit-client client "$STATE/oldgrant/client" "$STATE/consumer/identities" consumer \
  "$STATE/grant.json" "$CTRL_CLIENT" 10.213.77.250 10.213.77.252 \
  fd7d:213:77::250 fd7d:213:77::252 172.31.1.2:42000 172.31.1.1:42001 "$SESSION_D" "$TOKEN_D"
start_peer exit exit-node exit "$STATE/oldgrant/exit" "$STATE/provider/identities" provider \
  "$STATE/grant.json" "$CTRL" 10.213.77.252 10.213.77.250 \
  fd7d:213:77::252 fd7d:213:77::250 172.31.1.1:42001 172.31.1.2:42000 "$SESSION_D" "$TOKEN_D"
publish_record "$STATE/oldgrant/client" "$STATE/oldgrant/exit" client exit \
  || fail "reauth" "old-grant record exchange failed"
for _ in $(seq 1 200); do
  [ -s "$STATE/oldgrant/client/revoked.at" ] && break
  sleep 0.1
done
[ -s "$STATE/oldgrant/client/revoked.at" ] || fail "reauth" "old grant was not revoked at the client"
kill "$(cat "$STATE/oldgrant/client/peer.pid")" "$(cat "$STATE/oldgrant/exit/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/oldgrant/client/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/oldgrant/exit/peer.pid")" 2>/dev/null || true
sleep 1
log "E06 old grant rejected"

# Start the authorized pair with the new grant and verify one transfer.
SESSION_E=$(randhex 16); TOKEN_E=$(randhex 32)
start_peer client exit-client client "$STATE/reauth/client" "$STATE/consumer/identities" consumer \
  "$STATE/grant2.json" "$CTRL_CLIENT" 10.213.77.251 10.213.77.252 \
  fd7d:213:77::251 fd7d:213:77::252 172.31.1.2:45000 172.31.1.1:45001 "$SESSION_E" "$TOKEN_E"
start_peer exit exit-node exit "$STATE/reauth/exit" "$STATE/provider/identities" provider \
  "$STATE/grant2.json" "$CTRL" 10.213.77.252 10.213.77.251 \
  fd7d:213:77::252 fd7d:213:77::251 172.31.1.1:45001 172.31.1.2:45000 "$SESSION_E" "$TOKEN_E"
publish_record "$STATE/reauth/client" "$STATE/reauth/exit" client exit || fail "reauth" "record exchange failed"
R_TUN=$(wait_tun "$STATE/reauth/client") || fail "reauth" "client TUN missing"
wait_tun "$STATE/reauth/exit" >/dev/null || fail "reauth" "exit TUN missing"
ip -n client route add default dev "$R_TUN" || fail "reauth" "default route failed"
sleep 1
HTTP_CODE=$(ip netns exec client curl -sS --max-time 10 -o /dev/null -w '%{http_code}' \
  http://172.31.2.2:8080/payload.bin) || fail "reauth" "curl after reauthorization failed"
[ "$HTTP_CODE" = "200" ] || fail "reauth" "unexpected HTTP status after reauthorization"
echo '{"ok":true,"check":"reauthorization","grant":"'"$GRANT2"'","status":200}' >>"$EVIDENCE/result.jsonl"

# ---------------------------------------------------------------------------
# E07: controller restart preserves advertisement, grant and revocation state
# ---------------------------------------------------------------------------
kill "$CTRL_PID" 2>/dev/null || true
sleep 0.5
ip netns exec exit "$CONTROLLER" --listen 0.0.0.0:19641 \
  --state "$STATE/controller/state.json" --key "$STATE/controller/controller.key" \
  --exit-grant-ttl 120 >>"$STATE/controller/controller.log" 2>&1 &
CTRL_PID=$!
for _ in $(seq 1 100); do
  if ip netns exec exit curl -fsS "$CTRL/healthz" >/dev/null 2>&1; then break; fi
  sleep 0.1
done
STATUS_AFTER=$(cli_b exit status --network "$NETWORK") || fail "restart" "status failed after restart"
printf '%s' "$STATUS_AFTER" | python3 -c \
  'import json,sys; d=json.load(sys.stdin)["result"]; assert any(g["grant_id"]=="'"$GRANT2"'" and g["status"]=="active" for g in d["grants"])' \
  || fail "restart" "grant did not survive controller restart"
printf '%s' "$STATUS_AFTER" | python3 -c \
  'import json,sys; d=json.load(sys.stdin)["result"]; assert any(g["grant_id"]=="'"$GRANT"'" and g["status"]=="revoked" for g in d["grants"])' \
  || fail "restart" "revocation did not survive controller restart"
echo '{"ok":true,"check":"controller_restart_persistence"}' >>"$EVIDENCE/result.jsonl"
HTTP_CODE=$(ip netns exec client curl -sS --max-time 10 -o /dev/null -w '%{http_code}' \
  http://172.31.2.2:8080/payload.bin) || fail "restart" "data plane failed after restart"
[ "$HTTP_CODE" = "200" ] || fail "restart" "unexpected data plane status after restart"
log "E07 controller restart persistence PASS"

# ---------------------------------------------------------------------------
# E09: source-address binding - consumer identity with a different overlay IP
# ---------------------------------------------------------------------------
# The grant authorizes 10.213.77.251; this peer uses 10.213.77.250.
kill "$(cat "$STATE/reauth/client/peer.pid")" "$(cat "$STATE/reauth/exit/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/reauth/client/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/reauth/exit/peer.pid")" 2>/dev/null || true
ip -n client route del default 2>/dev/null || true
sleep 1
SESSION_G=$(randhex 16); TOKEN_G=$(randhex 32)
start_peer client exit-client client "$STATE/spoof/client" "$STATE/consumer/identities" consumer \
  "$STATE/grant2.json" "$CTRL_CLIENT" 10.213.77.250 10.213.77.252 \
  fd7d:213:77::250 fd7d:213:77::252 172.31.1.2:43000 172.31.1.1:43001 "$SESSION_G" "$TOKEN_G"
start_peer exit exit-node exit "$STATE/spoof/exit" "$STATE/provider/identities" provider \
  "$STATE/grant2.json" "$CTRL" 10.213.77.253 10.213.77.250 \
  fd7d:213:77::253 fd7d:213:77::250 172.31.1.1:43001 172.31.1.2:43000 "$SESSION_G" "$TOKEN_G"
publish_record "$STATE/spoof/client" "$STATE/spoof/exit" client exit || fail "spoof" "record exchange failed"
S_TUN=$(wait_tun "$STATE/spoof/client") || fail "spoof" "spoof client TUN missing"
wait_tun "$STATE/spoof/exit" >/dev/null || fail "spoof" "spoof exit TUN missing"
ip -n client route add default dev "$S_TUN" || fail "spoof" "default route failed"
ip netns exec client ip route get 172.31.2.2 | grep -q "$S_TUN" \
  || fail "spoof" "spoofed service traffic did not select the MeshVia TUN"
sleep 1
if ip netns exec client curl -sS --max-time 4 -o /dev/null http://172.31.2.2:8080/ >/dev/null 2>&1; then
  fail "spoof" "source-address spoof was forwarded"
fi
for _ in $(seq 1 30); do
  [ "$(bridge_stat "$STATE/spoof/exit/bridge-status.jsonl" inbound_blocked)" -ge 1 ] && break
  sleep 0.1
done
BLOCKED=$(bridge_stat "$STATE/spoof/exit/bridge-status.jsonl" inbound_blocked)
[ "$BLOCKED" -ge 1 ] || fail "spoof" "exit did not reject the spoofed source at the data plane"
echo "{\"ok\":true,\"check\":\"source_address_binding\",\"inbound_blocked\":$BLOCKED}" >>"$EVIDENCE/result.jsonl"
kill "$(cat "$STATE/spoof/client/peer.pid")" "$(cat "$STATE/spoof/exit/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/spoof/client/peer.pid")" 2>/dev/null || true
wait "$(cat "$STATE/spoof/exit/peer.pid")" 2>/dev/null || true
ip -n client route del default 2>/dev/null || true
log "E09 source binding PASS"

# Final status snapshots.
cli_a exit status --network "$NETWORK" >"$EVIDENCE/final-provider-status.json" 2>&1 || true
cli_b exit status --network "$NETWORK" >"$EVIDENCE/final-consumer-status.json" 2>&1 || true
ip netns exec exit iptables -t nat -L POSTROUTING -n -v >"$EVIDENCE/nat-counters-after.txt" 2>&1 || true
for f in "$CLIENT_STATE" "$EXIT_STATE" "$STATE/unauth/client" "$STATE/unauth/exit" \
  "$STATE/oldgrant/client" "$STATE/oldgrant/exit" "$STATE/expiry/client" "$STATE/expiry/exit" \
  "$STATE/reauth/client" "$STATE/reauth/exit" "$STATE/spoof/client" "$STATE/spoof/exit"; do
  [ -f "$f/bridge-status.jsonl" ] && cp "$f/bridge-status.jsonl" "$EVIDENCE/$(basename "$(dirname "$f")")-$(basename "$f")-bridge-status.jsonl" 2>/dev/null || true
  [ -f "$f/bridge-events.jsonl" ] && cp "$f/bridge-events.jsonl" "$EVIDENCE/$(basename "$(dirname "$f")")-$(basename "$f")-bridge-events.jsonl" 2>/dev/null || true
done
echo '{"ok":true,"stage":"complete","authorized_data":true,"revocation":true,"expiry":true,"restart":true,"unauthorized_rejected":true,"source_binding":true}' >"$EVIDENCE/result.json"
cat "$EVIDENCE/result.json"
