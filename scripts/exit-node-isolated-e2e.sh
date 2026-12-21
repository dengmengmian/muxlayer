#!/bin/sh
# Isolated Exit Node data-plane E2E.
#
# Topology (all inside one disposable privileged Linux container):
#
#   client netns --veth-- exit netns --veth-- service netns
#        |                    |
#     TUN 10.213.77.251    TUN 10.213.77.252
#
# The client's default route points at its TUN. Its MeshVia Noise session
# carries real IP packets to the exit node, whose kernel forwards and SNATs
# them to the service namespace. There is no simulated TCP and no fake socket
# in the payload path.
#
# This script runs inside meshvia-e2e:alpine with --privileged.
set -eu

case "$(uname -m)" in
  aarch64|arm64) DEFAULT_TARGET=aarch64-unknown-linux-musl ;;
  *) DEFAULT_TARGET=x86_64-unknown-linux-musl ;;
esac
BIN="${BIN:-/repo/target/$DEFAULT_TARGET/debug/examples/exit_node_peer}"
STATE="${STATE:-/state}"
EVIDENCE="$STATE/evidence"
NETWORK="abababababababababababababababab"
SESSION="cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd"
TOKEN="00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"

log() {
  printf '%s\n' "$*" | tee -a "$EVIDENCE/setup.log"
}

fail() {
  printf '{"ok":false,"stage":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"
  exit 1
}

cleanup() {
  set +e
  for ns in client exit svc; do
    ip netns pids "$ns" 2>/dev/null | while read -r pid; do kill "$pid" 2>/dev/null; done
  done
  ip netns del client 2>/dev/null
  ip netns del exit 2>/dev/null
  ip netns del svc 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$EVIDENCE" "$STATE/client" "$STATE/exit" "$STATE/svc"
: >"$EVIDENCE/result.jsonl"

[ -x "$BIN" ] || fail "baseline" "harness binary $BIN is missing"
[ -e /dev/net/tun ] || {
  mkdir -p /dev/net
  mknod /dev/net/tun c 10 200 || fail "baseline" "cannot create /dev/net/tun"
}
chmod 666 /dev/net/tun

ip netns add client || fail "netns" "cannot create client namespace"
ip netns add exit || fail "netns" "cannot create exit namespace"
ip netns add svc || fail "netns" "cannot create service namespace"

# client <-> exit
ip link add veth-client type veth peer name veth-exitc
ip link set veth-client netns client
ip link set veth-exitc netns exit
ip -n client addr add 172.31.1.2/24 dev veth-client
ip -n exit addr add 172.31.1.1/24 dev veth-exitc
ip -n client link set veth-client up
ip -n exit link set veth-exitc up
ip -n client link set lo up
ip -n exit link set lo up

# exit <-> service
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

# Service: a 1 MiB payload, HTTP, UDP echo, ICMP.
dd if=/dev/urandom of="$STATE/svc/payload.bin" bs=1024 count=1024 2>>"$EVIDENCE/setup.log"
sha256sum "$STATE/svc/payload.bin" >"$EVIDENCE/payload.sha256.before"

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

(cd "$STATE/svc" && ip netns exec svc python3 -m http.server 8080 --bind 172.31.2.2 \
  >"$EVIDENCE/http.log" 2>&1) &
ip netns exec svc python3 "$STATE/svc/udp_echo.py" >"$EVIDENCE/udp.log" 2>&1 &

# Wait for the service listeners. Empty logs with a silent failure must not be
# mistaken for "the service is up".
for _ in $(seq 1 100); do
  if ip netns exec svc nc -z 172.31.2.2 8080 >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
ip netns pids svc >"$EVIDENCE/svc-pids.txt" 2>&1 || true
ip netns exec svc nc -z 172.31.2.2 8080 >>"$EVIDENCE/service-check.log" 2>&1 \
  || fail "service" "HTTP test service did not start"

start_peer() {
  role=$1
  mode=$2
  local_ip=$3
  peer_ip=$4
  local_ip6=$5
  peer_ip6=$6
  local_udp=$7
  peer_udp=$8
  ns=$9
  ip netns exec "$ns" "$BIN" \
    --role "$role" --mode "$mode" \
    --state-dir "$STATE/$role" \
    --network "$NETWORK" --session "$SESSION" --token "$TOKEN" \
    --local-ip "$local_ip" --peer-ip "$peer_ip" \
    --local-ip6 "$local_ip6" --peer-ip6 "$peer_ip6" \
    --local-udp "$local_udp" --peer-udp "$peer_udp" \
    --hold 300 --mtu 1280 \
    >"$EVIDENCE/$role.log" 2>&1 &
}

start_peer client exit-client 10.213.77.251 10.213.77.252 fd7d:213:77::251 fd7d:213:77::252 172.31.1.2:40000 172.31.1.1:40001 client
start_peer exit exit-node 10.213.77.252 10.213.77.251 fd7d:213:77::252 fd7d:213:77::251 172.31.1.1:40001 172.31.1.2:40000 exit

# The harness writes its own identity record before waiting for the peer. Put
# each record where the other role expects it (atomic rename avoids partial
# JSON reads).
for _ in $(seq 1 200); do
  if [ -s "$STATE/client/client.record.json" ] && [ -s "$STATE/exit/exit.record.json" ]; then
    cp "$STATE/client/client.record.json" "$STATE/client/client.record.json.tmp"
    mv "$STATE/client/client.record.json.tmp" "$STATE/exit/client.record.json"
    cp "$STATE/exit/exit.record.json" "$STATE/exit/exit.record.json.tmp"
    mv "$STATE/exit/exit.record.json.tmp" "$STATE/client/exit.record.json"
    break
  fi
  sleep 0.1
done

wait_for_tun() {
  role=$1
  for _ in $(seq 1 200); do
    if [ -s "$STATE/$role/tun.name" ]; then
      cat "$STATE/$role/tun.name"
      return 0
    fi
    sleep 0.1
  done
  return 1
}

CLIENT_TUN=$(wait_for_tun client) || fail "session" "client TUN did not start"
EXIT_TUN=$(wait_for_tun exit) || fail "session" "exit TUN did not start"
log "client tun=$CLIENT_TUN exit tun=$EXIT_TUN"
echo "$CLIENT_TUN" >"$EVIDENCE/client.tun"
echo "$EXIT_TUN" >"$EVIDENCE/exit.tun"

# Default route through MeshVia. The veth /24 route is more specific, so the
# underlay and service networks stay reachable.
ip -n client route add default dev "$CLIENT_TUN" || fail "route" "cannot install client default route"
ip -n client route get 172.31.2.2 >>"$EVIDENCE/client-route.txt" 2>&1
ip -n exit route get 10.213.77.251 >>"$EVIDENCE/exit-route.txt" 2>&1
ip netns exec exit iptables -t nat -L POSTROUTING -n -v >"$EVIDENCE/nat-rules.txt" 2>&1

sleep 1

# 1. Real TCP through the encrypted session, forwarding and SNAT.
HTTP_CODE=$(ip netns exec client curl -sS --max-time 20 -o "$STATE/client/download.bin" -w '%{http_code}' http://172.31.2.2:8080/payload.bin) \
  || fail "tcp" "client curl failed"
[ "$HTTP_CODE" = "200" ] || fail "tcp" "unexpected HTTP status $HTTP_CODE"
sha256sum "$STATE/client/download.bin" >"$EVIDENCE/payload.sha256.after"
cmp -s "$STATE/client/download.bin" "$STATE/svc/payload.bin" || fail "tcp" "HTTP payload differs"
grep -q '172.31.2.1' "$EVIDENCE/http.log" || fail "nat" "service did not observe the exit SNAT address"
echo '{"ok":true,"check":"tcp_http_1mib","status":200}' >>"$EVIDENCE/result.jsonl"

# 2. UDP through the same session and NAT.
ip netns exec client python3 "$STATE/svc/udp_client.py" \
  >"$EVIDENCE/udp-client.out" 2>"$EVIDENCE/udp-client.err" \
  || fail "udp" "UDP echo through the exit node failed"
grep -q 'udp-ok' "$EVIDENCE/udp-client.out" || fail "udp" "UDP payload mismatch"
echo '{"ok":true,"check":"udp_echo"}' >>"$EVIDENCE/result.jsonl"

# 3. ICMP echo through the same path.
ip netns exec client ping -c 2 -W 5 172.31.2.2 >>"$EVIDENCE/ping.log" 2>&1 \
  || fail "icmp" "ICMP echo through the exit node failed"
echo '{"ok":true,"check":"icmp_echo"}' >>"$EVIDENCE/result.jsonl"

# 4. The client's service traffic must select the MeshVia TUN.
if ip netns exec client ip route get 172.31.2.2 | grep -q "$CLIENT_TUN"; then
  echo '{"ok":true,"check":"client_default_route_owns_service_traffic"}' >>"$EVIDENCE/result.jsonl"
else
  fail "route" "client traffic did not select the MeshVia TUN"
fi

# 5. Post-test NAT counters and bridge status.
ip netns exec exit iptables -t nat -L POSTROUTING -n -v >"$EVIDENCE/nat-counters-after.txt" 2>&1 || true

# 6. Counters/status evidence.
cp "$STATE/client/bridge-status.jsonl" "$EVIDENCE/client-bridge-status.jsonl" 2>/dev/null || true
cp "$STATE/exit/bridge-status.jsonl" "$EVIDENCE/exit-bridge-status.jsonl" 2>/dev/null || true
cp "$STATE/client/bridge-events.jsonl" "$EVIDENCE/client-bridge-events.jsonl" 2>/dev/null || true
cp "$STATE/exit/bridge-events.jsonl" "$EVIDENCE/exit-bridge-events.jsonl" 2>/dev/null || true

echo '{"ok":true,"stage":"complete","tcp":true,"udp":true,"icmp":true,"sha256":"match"}' >"$EVIDENCE/result.json"
cat "$EVIDENCE/result.json"
