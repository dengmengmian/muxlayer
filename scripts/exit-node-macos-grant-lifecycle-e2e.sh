#!/bin/bash
# P1-C macOS Exit Node grant lifecycle E2E.
#
# Exercises a real controller, real Noise session, real macOS forwarding and
# the real installed helper:
#   E01  three automatic renewals while one HTTPS/TCP connection stays open
#   E02a controller outage shorter than the grant TTL -> renewal resumes
#   E02b controller outage longer than the grant TTL -> forwarding stops
#   E03  revocation wins while a renewal is near
#   E04  desktop frozen (SIGSTOP): the helper expires the grant by itself
#
# This script never runs sudo. The installed exit helper must already trust
# the controller key, and the isolated consumer helper must already be running:
#
#   ./scripts/exit-node-macos-grant-lifecycle-e2e.sh --prepare
#   sudo <prepare output for the consumer helper>
#   ./scripts/exit-node-macos-grant-lifecycle-e2e.sh
#
# Environment overrides: CONTROLLER, CLI, HARNESS, KEY, STATE, EVIDENCE, PORT,
# HTTP_URL, GRANT_TTL, RENEW_INTERVAL_MS, EGRESS.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONTROLLER="${CONTROLLER:-$ROOT/target/release/meshvia-controller}"
CLI="${CLI:-$ROOT/target/release/meshvia-p1-node}"
HARNESS="${HARNESS:-$ROOT/target/release/meshvia-macos-exit-harness}"
HELPER_SOCKET="${MESHVIA_UTUN_SOCKET:-/var/run/meshvia/utun.sock}"
HELPER_CLIENT_SOCKET="${MESHVIA_UTUN_CLIENT_SOCKET:-/var/run/meshvia/utun-client.sock}"
KEY="${KEY:-$ROOT/target/macos-exit-e2e/controller/controller.key}"
STATE="${STATE:-$ROOT/target/macos-exit-lifecycle}"
EVIDENCE="${EVIDENCE:-$ROOT/docs/roadmap/exit-node-macos-final-closure-evidence/grant-lifecycle}"
PORT="${PORT:-19643}"
CTRL="http://127.0.0.1:$PORT"
HTTP_URL="${HTTP_URL:-https://speed.cloudflare.com/__down?bytes=1024}"
GRANT_TTL="${GRANT_TTL:-8}"
RENEW_INTERVAL_MS="${RENEW_INTERVAL_MS:-2000}"
EGRESS="${EGRESS:-}"
PREPARE=0
[ "${1:-}" = "--prepare" ] && PREPARE=1

CTRL_PID=""
HARNESS_PIDS=()
TRAFFIC_PID=""

log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*" | tee -a "$EVIDENCE/setup.log"; }
pass() { printf '{"ok":true,"check":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"; }
fail() {
  printf '{"ok":false,"stage":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"
  exit 1
}
now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }

cleanup() {
  set +e
  [ -n "$TRAFFIC_PID" ] && kill "$TRAFFIC_PID" 2>/dev/null
  for pid in "${HARNESS_PIDS[@]:-}"; do
    kill -CONT "$pid" 2>/dev/null
    kill "$pid" 2>/dev/null
  done
  [ -n "$CTRL_PID" ] && kill "$CTRL_PID" 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$EVIDENCE" "$STATE/controller" "$STATE/run"
: >"$EVIDENCE/result.jsonl"
: >"$EVIDENCE/setup.log"

[ -x "$CONTROLLER" ] || fail "baseline" "controller binary missing: $CONTROLLER"
[ -x "$CLI" ] || fail "baseline" "CLI binary missing: $CLI"
[ -x "$HARNESS" ] || fail "baseline" "harness binary missing: $HARNESS"
[ -s "$KEY" ] || fail "baseline" "controller key missing: $KEY"
[ -S "$HELPER_SOCKET" ] || fail "helper" "exit helper socket missing: $HELPER_SOCKET"
[ -S "$HELPER_CLIENT_SOCKET" ] || fail "helper" \
  "consumer helper socket missing: $HELPER_CLIENT_SOCKET; run --prepare"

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

if [ -z "$EGRESS" ]; then
  EGRESS=$(route -n get default 2>/dev/null | awk '/interface:/{print $2}')
fi
[ -n "$EGRESS" ] || fail "egress" "no physical egress interface discovered"

# The controller is the only component that derives the public key from the
# seed. Prepare starts it briefly; the real run reads PUB from the running
# controller and compares it to the LaunchDaemon trust anchor.
if [ "$PREPARE" = "1" ]; then
  "$CONTROLLER" --listen "127.0.0.1:$PORT" --state "$STATE/controller/prepare-state.json" \
    --key "$KEY" --exit-grant-ttl "$GRANT_TTL" >"$STATE/controller/prepare.log" 2>&1 &
  PREPARE_PID=$!
  for _ in $(seq 1 100); do
    if curl -fsS "$CTRL/healthz" >/dev/null 2>&1; then break; fi
    sleep 0.1
  done
  KEY_PUB=$(curl -fsS "$CTRL/p1/controller" | python3 -c \
    'import json,sys; print(json.load(sys.stdin)["controller_public"])') \
    || fail "controller" "controller public key unavailable"
  kill "$PREPARE_PID" 2>/dev/null || true
  wait "$PREPARE_PID" 2>/dev/null || true
  echo "Exit helper trust anchor: ${INSTALLED_PUB:-none}"
  if [ "$INSTALLED_PUB" != "$KEY_PUB" ]; then
    echo "The installed exit helper does not trust $KEY_PUB."
    echo "Install the tested helper with:"
    echo "  sudo $ROOT/scripts/install-macos-helper.sh <helper> --controller-pubkey $KEY_PUB"
  fi
  echo
  echo "Start the isolated consumer-side helper (one UTUN per helper):"
  echo
  echo "  sudo $ROOT/target/release/meshvia-utun-helper \\"
  echo "    --socket $HELPER_CLIENT_SOCKET --uid $(id -u) --gid $(id -g) \\"
  echo "    --state /var/run/meshvia/client-utun-state.json \\"
  echo "    --exit-journal /var/run/meshvia/client-exit-state.json \\"
  echo "    --exit-log /var/log/meshvia-client-exit.log \\"
  echo "    --controller-pubkey $KEY_PUB &"
  exit 0
fi

helper_call() {
  python3 -I - "$1" <<'PY'
import json, socket, sys
path = sys.argv[1]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(10)
s.connect(path)
s.sendall(json.dumps({"op": "exit_diagnostics"}).encode() + b"\n")
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk:
        raise SystemExit("helper closed before replying")
    buf += chunk
line = buf.split(b"\n", 1)[0]
print(line.decode())
PY
}

helper_status() {
  python3 -I - "$1" <<'PY'
import json, socket, sys
path = sys.argv[1]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(10)
s.connect(path)
s.sendall(b'{"op":"exit_status"}\n')
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk:
        raise SystemExit("helper closed before replying")
    buf += chunk
print(buf.split(b"\n", 1)[0].decode())
PY
}

helper_active() {
  helper_status "$1" | python3 -c \
    'import json,sys; d=json.load(sys.stdin); print("yes" if d.get("exit_status") else "no")'
}

start_controller() {
  "$CONTROLLER" --listen "127.0.0.1:$PORT" --state "$STATE/controller/state.json" \
    --key "$KEY" --exit-grant-ttl "$GRANT_TTL" \
    >"$STATE/controller/controller.log" 2>&1 &
  CTRL_PID=$!
  for _ in $(seq 1 100); do
    if curl -fsS "$CTRL/healthz" >/dev/null 2>&1; then return 0; fi
    sleep 0.1
  done
  return 1
}

stop_controller() {
  local pid="$CTRL_PID"
  CTRL_PID=""
  [ -n "$pid" ] || return 0
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

start_controller || fail "controller" "controller did not start"
PUB=$(curl -fsS "$CTRL/p1/controller" | python3 -c \
  'import json,sys; print(json.load(sys.stdin)["controller_public"])') \
  || fail "controller" "controller public key unavailable"
[ "$PUB" = "$INSTALLED_PUB" ] || fail "controller" \
  "controller key $PUB does not match the installed helper trust anchor ${INSTALLED_PUB:-none}"

cli_a() { "$CLI" "$@" --store file --state-dir "$STATE/provider" --profile provider \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
cli_b() { "$CLI" "$@" --store file --state-dir "$STATE/consumer" --profile consumer \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
json_field() { python3 -c 'import json,sys; d=json.load(sys.stdin); print(eval("d" + sys.argv[1]))' "$1"; }

# Each scenario gets a fresh network so a revoked/expired grant from the
# previous phase cannot influence the next one.
prepare_scenario() {
  local tag=$1
  rm -rf "$STATE/$tag" "$STATE/run"
  mkdir -p "$STATE/$tag" "$STATE/run"
  NETWORK=$(cli_a network create --name "Lifecycle $tag" | json_field '["network"]["network_id"]') \
    || fail "membership" "network creation failed"
  local invite
  invite=$(cli_a invite --network "$NETWORK" | json_field '["invite_code"]') \
    || fail "membership" "invite failed"
  cli_b join --invite "$invite" --name Consumer --no-wait >"$STATE/$tag/join.json" \
    || fail "membership" "consumer join failed"
  local pending b_pid
  pending=$(cli_a pending --network "$NETWORK")
  b_pid=$(printf '%s' "$pending" | python3 -c \
    'import json,sys; d=json.load(sys.stdin); print([p["pending_id"] for p in d["pending"] if p["display_name"]=="Consumer"][0])')
  cli_a approve --network "$NETWORK" --pending "$b_pid" >/dev/null \
    || fail "membership" "consumer approval failed"
  local http_host http_ip dns_target icmp_target scope published egress_id app grant_json grant
  http_host=$(python3 - "$HTTP_URL" <<'PY'
import sys,urllib.parse
print(urllib.parse.urlparse(sys.argv[1]).hostname)
PY
)
  http_ip=$(python3 - "$http_host" <<'PY'
import socket,sys
print(socket.gethostbyname(sys.argv[1]))
PY
)
  HTTP_HOST_RESOLVED="$http_host"
  HTTP_IP_RESOLVED="$http_ip"
  dns_target="1.1.1.1"
  icmp_target=$(route -n get default 2>/dev/null | awk '/gateway:/{print $2}')
  scope=$(printf '%s\n' "$http_ip/32" "$dns_target/32" "$icmp_target/32" | sort -u | paste -sd, -)
  echo "$scope" >"$EVIDENCE/$tag-scope.txt"
  published=$(cli_a exit publish --network "$NETWORK" --display "Lifecycle Exit" \
    --egress physical --interface "$EGRESS" --generation 1 --ttl 600 \
    --scope-prefixes "$scope" --data-plane-ready \
    --advert-out "$STATE/$tag/advert.json") || fail "advertisement" "publish failed"
  egress_id=$(printf '%s' "$published" | json_field '["result"]["egress_id"]')
  app=$(cli_b exit request --network "$NETWORK" --egress "$egress_id" --ipv4 10.213.77.251 \
    | json_field '["result"]["application"]["application_id"]') \
    || fail "request" "consumer request failed"
  grant_json=$(cli_a exit approve --network "$NETWORK" --application "$app" \
    --ttl "$GRANT_TTL" --grant-out "$STATE/$tag/grant.json") \
    || fail "approval" "approval failed"
  GRANT=$(printf '%s' "$grant_json" | json_field '["result"]["grant"]["body"]["grant_id"]')
  printf '%s\n' "$grant_json" >"$EVIDENCE/$tag-grant.json"
  log "scenario $tag network=$NETWORK grant=$GRANT ttl=${GRANT_TTL}s"
}

start_peers() {
  local tag=$1 renew=$2
  local session token grant_file hold
  session=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
  token=$(python3 -c 'import secrets; print(secrets.token_hex(32))')
  grant_file="$STATE/$tag/grant.json"
  hold="${3:-180}"
  local renew_args=()
  if [ "$renew" = "yes" ]; then
    renew_args=(--renew-auto --renew-interval-ms "$RENEW_INTERVAL_MS")
  fi
  "$HARNESS" --role exit --mode exit-node --state-dir "$STATE/run" \
    --network "$NETWORK" --session "$session" --token "$token" \
    --local-ip 10.213.77.252 --peer-ip 10.213.77.251 \
    --local-ip6 fd7d:213:77::252 --peer-ip6 fd7d:213:77::251 \
    --local-udp 127.0.0.1:31002 --peer-udp 127.0.0.1:31001 \
    --hold "$hold" --mtu 1280 --identity-dir "$STATE/provider/identities" --profile provider \
    --grant-file "$grant_file" --controller "$CTRL" --controller-pubkey "$PUB" \
    --egress "$EGRESS" --helper-socket "$HELPER_SOCKET" \
    "${renew_args[@]}" >"$STATE/run/exit-peer.log" 2>&1 &
  EXIT_PID=$!
  "$HARNESS" --role client --mode exit-client --state-dir "$STATE/run" \
    --network "$NETWORK" --session "$session" --token "$token" \
    --local-ip 10.213.77.251 --peer-ip 10.213.77.252 \
    --local-ip6 fd7d:213:77::251 --peer-ip6 fd7d:213:77::252 \
    --local-udp 127.0.0.1:31001 --peer-udp 127.0.0.1:31002 \
    --hold "$hold" --mtu 1280 --identity-dir "$STATE/consumer/identities" --profile consumer \
    --grant-file "$grant_file" --controller "$CTRL" --controller-pubkey "$PUB" \
    --helper-socket "$HELPER_CLIENT_SOCKET" \
    "${renew_args[@]}" >"$STATE/run/client-peer.log" 2>&1 &
  CLIENT_PID=$!
  HARNESS_PIDS+=("$EXIT_PID" "$CLIENT_PID")
  for _ in $(seq 1 200); do
    if [ -s "$STATE/run/exit-exit" ] && [ -s "$STATE/run/client-exit" ]; then
      CLIENT_TUN=$(cat "$STATE/run/client-tun" 2>/dev/null || true)
      [ -n "$CLIENT_TUN" ] || fail "harness" "client tunnel name not recorded"
      return 0
    fi
    sleep 0.1
  done
  tail -20 "$STATE/run/exit-peer.log" "$STATE/run/client-peer.log" >>"$EVIDENCE/setup.log" 2>/dev/null || true
  return 1
}

stop_peers() {
  kill -CONT "${HARNESS_PIDS[@]:-}" 2>/dev/null || true
  kill "${HARNESS_PIDS[@]:-}" 2>/dev/null || true
  wait "${HARNESS_PIDS[@]:-}" 2>/dev/null || true
  HARNESS_PIDS=()
  sleep 1
}

renewal_count() {
  local file=$1
  [ -s "$file" ] || { echo 0; return; }
  grep -c '"result":"renewed"' "$file" 2>/dev/null || echo 0
}

wait_for_renewals() {
  local tag=$1 want=$2 timeout_s=$3
  local deadline=$(( $(now_ms) + timeout_s * 1000 ))
  while [ "$(now_ms)" -lt "$deadline" ]; do
    local provider consumer
    provider=$(renewal_count "$STATE/run/renewals-exit.jsonl")
    consumer=$(renewal_count "$STATE/run/renewals-client.jsonl")
    if [ "$provider" -ge "$want" ] && [ "$consumer" -ge "$want" ]; then
      return 0
    fi
    sleep 0.25
  done
  return 1
}

# The harness appends renewals to its own state-dir; both peers share
# $STATE/run, so copy the per-role evidence into separate files after each run.
collect_renewals() {
  local tag=$1
  [ -s "$STATE/run/renewals-exit.jsonl" ] && \
    cp "$STATE/run/renewals-exit.jsonl" "$EVIDENCE/$tag-renewals-exit.jsonl"
  [ -s "$STATE/run/renewals-client.jsonl" ] && \
    cp "$STATE/run/renewals-client.jsonl" "$EVIDENCE/$tag-renewals-client.jsonl"
  [ -s "$STATE/run/renewed.at" ] && cp "$STATE/run/renewed.at" "$EVIDENCE/$tag-renewed.at"
  [ -s "$STATE/run/revoked.at" ] && cp "$STATE/run/revoked.at" "$EVIDENCE/$tag-revoked.at"
  [ -s "$STATE/run/controller-errors.jsonl" ] && \
    cp "$STATE/run/controller-errors.jsonl" "$EVIDENCE/$tag-controller-errors.jsonl"
  helper_call "$HELPER_SOCKET" >"$EVIDENCE/$tag-provider-diagnostics.json" 2>&1 || true
  helper_call "$HELPER_CLIENT_SOCKET" >"$EVIDENCE/$tag-consumer-diagnostics.json" 2>&1 || true
}

traffic_probe() {
  local ifname=$1 out=$2 duration=$3 target_ip=$4 target_host=$5
  python3 -I - "$ifname" "$HTTP_URL" "$duration" "$out" "$target_ip" "$target_host" <<'PY'
import json, socket, ssl, struct, sys, time, urllib.parse
ifname, url, duration_s, out_path, target_ip, host = sys.argv[1:7]
duration_s = int(duration_s)
parsed = urllib.parse.urlparse(url)
port = parsed.port or 443
path = parsed.path + (("?" + parsed.query) if parsed.query else "")
ifindex = socket.if_nametoindex(ifname)
ctx = ssl.create_default_context()
sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
sock.setsockopt(socket.IPPROTO_IP, 25, ifindex)
sock.settimeout(5)
tls = None
deadline = time.time() + duration_s
sequence = 0

def connect():
    global tls
    sock.connect((target_ip, port))
    tls = ctx.wrap_socket(sock, server_hostname=host)

def one_request():
    global tls
    request = (
        f"GET {path} HTTP/1.1\r\nHost: {host}\r\n"
        "Connection: keep-alive\r\nUser-Agent: MeshVia-P1C-Lifecycle\r\n\r\n"
    )
    started = time.time()
    tls.sendall(request.encode())
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = tls.recv(4096)
        if not chunk:
            raise ConnectionError("closed during headers")
        data += chunk
    head, rest = data.split(b"\r\n\r\n", 1)
    status = int(head.split(b" ")[1])
    length = None
    for line in head.split(b"\r\n")[1:]:
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    body = rest
    while length is not None and len(body) < length:
        chunk = tls.recv(4096)
        if not chunk:
            raise ConnectionError("closed during body")
        body += chunk
    return status, len(body), time.time() - started

connected = False
try:
    with open(out_path, "a") as out:
        while time.time() < deadline:
            sequence += 1
            record = {"at_ms": int(time.time() * 1000), "sequence": sequence,
                      "target": target_ip}
            try:
                if not connected:
                    connect()
                    connected = True
                    record["connected"] = True
                status, size, elapsed = one_request()
                record.update({"ok": status == 200, "status": status, "bytes": size,
                               "elapsed_ms": int(elapsed * 1000)})
            except Exception as error:
                record.update({"ok": False, "error": f"{type(error).__name__}: {error}"})
                out.write(json.dumps(record) + "\n")
                out.flush()
                raise SystemExit(2)
            out.write(json.dumps(record) + "\n")
            out.flush()
            time.sleep(1)
finally:
    try:
        if tls is not None:
            tls.close()
    finally:
        sock.close()
PY
}

start_traffic() {
  local tag=$1 duration=$2
  local out="$EVIDENCE/$tag-traffic.jsonl"
  : >"$out"
  [ -n "${HTTP_IP_RESOLVED:-}" ] || fail "traffic" "HTTP target was not resolved"
  traffic_probe "$CLIENT_TUN" "$out" "$duration" "$HTTP_IP_RESOLVED" "${HTTP_HOST_RESOLVED:-$HTTP_URL}" &
  TRAFFIC_PID=$!
}

stop_traffic() {
  [ -n "$TRAFFIC_PID" ] && kill "$TRAFFIC_PID" 2>/dev/null || true
  TRAFFIC_PID=""
}

traffic_summary() {
  local file=$1
  python3 -I - "$file" <<'PY'
import json,sys
records=[json.loads(line) for line in open(sys.argv[1]) if line.strip()]
oks=[r for r in records if r.get("ok")]
fails=[r for r in records if not r.get("ok")]
print(json.dumps({
  "requests": len(records),
  "ok": len(oks),
  "failed": len(fails),
  "first_ms": records[0]["at_ms"] if records else None,
  "last_ms": records[-1]["at_ms"] if records else None,
  "first_failure": fails[0] if fails else None,
}, sort_keys=True))
PY
}

forwarding_after() {
  local expected=$1
  local value
  value=$(sysctl -n net.inet.ip.forwarding 2>/dev/null || echo unknown)
  if [ "$value" = "$expected" ]; then
    pass "forwarding_restore" "forwarding=$value"
  else
    printf '{"ok":false,"check":"forwarding_restore","detail":"forwarding=%s expected=%s"}\n' \
      "$value" "$expected" | tee -a "$EVIDENCE/result.jsonl"
    return 1
  fi
}

# ---------------------------------------------------------------------------
# E01: three renewals while one HTTPS/TCP connection stays open.
# ---------------------------------------------------------------------------
log "E01 start"
INITIAL_FORWARDING=$(sysctl -n net.inet.ip.forwarding)
: >"$STATE/run/renewals-exit.jsonl"
: >"$STATE/run/renewals-client.jsonl"
prepare_scenario e01
start_peers e01 yes 90 || fail "e01" "peers did not activate"
cp "$STATE/run/exit-exit" "$EVIDENCE/e01-provider-activation.json" 2>/dev/null || true
cp "$STATE/run/client-exit" "$EVIDENCE/e01-consumer-activation.json" 2>/dev/null || true
start_traffic e01 45
if wait_for_renewals e01 3 45; then
  pass "e01_renewals" "both sides logged at least 3 renewed generations"
else
  collect_renewals e01
  fail "e01_renewals" "renewal count did not reach 3"
fi
sleep 2
stop_traffic
wait "$TRAFFIC_PID" 2>/dev/null || true
TRAFFIC_PID=""
E01_SUMMARY=$(traffic_summary "$EVIDENCE/e01-traffic.jsonl")
printf '%s\n' "$E01_SUMMARY" >"$EVIDENCE/e01-summary.json"
python3 -I - "$EVIDENCE/e01-summary.json" <<'PY' || fail "e01_traffic" "traffic did not stay healthy across renewals"
import json,sys
s=json.load(open(sys.argv[1]))
assert s["ok"] >= 20, s
assert s["failed"] == 0, s
PY
pass "e01_traffic" "one kept-alive connection survived at least three renewals"
collect_renewals e01
stop_peers
forwarding_after "$INITIAL_FORWARDING" || fail "e01_cleanup" "forwarding was not restored"
[ "$(helper_active "$HELPER_SOCKET")" = "no" ] || fail "e01_cleanup" "provider helper still active"
[ "$(helper_active "$HELPER_CLIENT_SOCKET")" = "no" ] || fail "e01_cleanup" "consumer helper still active"
pass "e01_cleanup" "no activation remained"

# ---------------------------------------------------------------------------
# E02a: controller outage shorter than the grant TTL.
# ---------------------------------------------------------------------------
log "E02a start"
: >"$STATE/run/renewals-exit.jsonl"
: >"$STATE/run/renewals-client.jsonl"
: >"$STATE/run/controller-errors.jsonl"
prepare_scenario e02a
start_peers e02a yes 90 || fail "e02a" "peers did not activate"
start_traffic e02a 60
wait_for_renewals e02a 1 20 || fail "e02a" "no initial renewal"
OUTAGE_START=$(now_ms)
stop_controller
sleep 3
start_controller || fail "e02a" "controller did not restart"
OUTAGE_END=$(now_ms)
if wait_for_renewals e02a 2 20; then
  pass "e02a_recovery" "renewal resumed after $((OUTAGE_END - OUTAGE_START)) ms outage"
else
  collect_renewals e02a
  fail "e02a_recovery" "renewal did not resume after the controller restart"
fi
sleep 2
stop_traffic
wait "$TRAFFIC_PID" 2>/dev/null || true
TRAFFIC_PID=""
traffic_summary "$EVIDENCE/e02a-traffic.jsonl" >"$EVIDENCE/e02a-summary.json"
python3 -I - "$EVIDENCE/e02a-summary.json" <<'PY' || fail "e02a_traffic" "traffic broke during the short controller outage"
import json,sys
s=json.load(open(sys.argv[1]))
assert s["ok"] >= 10, s
assert s["failed"] == 0, s
PY
pass "e02a_traffic" "traffic continued across a controller outage shorter than the TTL"
collect_renewals e02a
stop_peers
forwarding_after "$INITIAL_FORWARDING" || fail "e02a_cleanup" "forwarding was not restored"

# ---------------------------------------------------------------------------
# E02b: controller outage longer than the grant TTL -> forwarding stops.
# ---------------------------------------------------------------------------
log "E02b start"
: >"$STATE/run/renewals-exit.jsonl"
: >"$STATE/run/renewals-client.jsonl"
: >"$STATE/run/controller-errors.jsonl"
prepare_scenario e02b
start_peers e02b yes 90 || fail "e02b" "peers did not activate"
start_traffic e02b 60
wait_for_renewals e02b 1 20 || fail "e02b" "no initial renewal"
stop_controller
OUTAGE_START=$(now_ms)
DEADLINE=$(( $(now_ms) + (GRANT_TTL + 8) * 1000 ))
EXPIRED=0
while [ "$(now_ms)" -lt "$DEADLINE" ]; do
  if [ "$(helper_active "$HELPER_SOCKET")" = "no" ] && \
     [ "$(helper_active "$HELPER_CLIENT_SOCKET")" = "no" ]; then
    EXPIRED=1
    break
  fi
  sleep 0.25
done
[ "$EXPIRED" = "1" ] || fail "e02b_expiry" "helper activation outlived the grant TTL by more than 8s"
EXPIRY_OBSERVED=$(now_ms)
pass "e02b_expiry" "both helpers released the activation after the controller outage exceeded the TTL"
forwarding_after "$INITIAL_FORWARDING" || fail "e02b_cleanup" "forwarding survived the expired grant"
sleep 2
stop_traffic
wait "$TRAFFIC_PID" 2>/dev/null || true
TRAFFIC_PID=""
traffic_summary "$EVIDENCE/e02b-traffic.jsonl" >"$EVIDENCE/e02b-summary.json"
python3 -I - "$EVIDENCE/e02b-summary.json" <<'PY' || fail "e02b_traffic" "traffic did not fail closed after expiry"
import json,sys
s=json.load(open(sys.argv[1]))
assert s["ok"] >= 1, s
assert s["failed"] >= 1, s
PY
pass "e02b_traffic" "traffic stopped only after the grant could no longer be renewed"
stop_peers
start_controller || fail "e02b" "controller did not restart"
STATUS=$(cli_a exit status --network "$NETWORK" 2>&1 || true)
printf '%s\n' "$STATUS" >"$EVIDENCE/e02b-status-after-controller-recovery.json"
python3 -I - "$EVIDENCE/e02b-status-after-controller-recovery.json" "$GRANT" <<'PY' \
  || fail "e02b_no_revive" "an expired grant was reported active after controller recovery"
import json,sys
d=json.loads(open(sys.argv[1]).read())
grant_id=sys.argv[2]
match=[g for g in d.get("result",{}).get("grants",[]) if g.get("grant_id")==grant_id]
assert not match or match[0].get("status") != "active", match
PY
pass "e02b_no_revive" "the expired grant stayed expired after the controller returned"
collect_renewals e02b

# ---------------------------------------------------------------------------
# E03: revocation wins against a renewal.
# ---------------------------------------------------------------------------
log "E03 start"
: >"$STATE/run/renewals-exit.jsonl"
: >"$STATE/run/renewals-client.jsonl"
prepare_scenario e03
start_peers e03 yes 90 || fail "e03" "peers did not activate"
start_traffic e03 60
wait_for_renewals e03 1 20 || fail "e03" "no initial renewal"
REVOKE_AT=$(now_ms)
cli_a exit revoke --network "$NETWORK" --grant "$GRANT" --reason "E03 raced revocation" \
  >"$EVIDENCE/e03-revoke-response.json" || fail "e03" "revoke failed"
REVOKED=0
DEADLINE=$(( $(now_ms) + 15 * 1000 ))
while [ "$(now_ms)" -lt "$DEADLINE" ]; do
  if [ "$(helper_active "$HELPER_SOCKET")" = "no" ] && \
     [ "$(helper_active "$HELPER_CLIENT_SOCKET")" = "no" ]; then
    REVOKED=1
    break
  fi
  sleep 0.1
done
[ "$REVOKED" = "1" ] || fail "e03_stop" "revocation did not stop the data plane within 15s"
OBSERVED_AT=$(now_ms)
pass "e03_stop" "forwarding stopped $((OBSERVED_AT - REVOKE_AT)) ms after the revoke call"
forwarding_after "$INITIAL_FORWARDING" || fail "e03_cleanup" "forwarding survived revocation"
sleep 2
stop_traffic
wait "$TRAFFIC_PID" 2>/dev/null || true
TRAFFIC_PID=""
traffic_summary "$EVIDENCE/e03-traffic.jsonl" >"$EVIDENCE/e03-summary.json"
python3 -I - "$EVIDENCE/e03-summary.json" <<'PY' || fail "e03_traffic" "traffic did not stop after revocation"
import json,sys
s=json.load(open(sys.argv[1]))
assert s["failed"] >= 1, s
PY
collect_renewals e03
touch "$EVIDENCE/e03-renewals-exit.jsonl" "$EVIDENCE/e03-renewals-client.jsonl"
OBSERVED_AT=$(python3 -I - "$EVIDENCE/e03-revoked.at" <<'PY'
import json,sys
print(json.load(open(sys.argv[1]))["at_ms"])
PY
) || fail "e03_late_renewal" "the harness did not record the observed revocation"
printf '{"revoke_call_ms":%s,"revocation_observed_ms":%s}
' \
  "$REVOKE_AT" "$OBSERVED_AT" >"$EVIDENCE/e03-timing.json"
python3 -I - "$EVIDENCE/e03-renewals-exit.jsonl" "$EVIDENCE/e03-renewals-client.jsonl" "$OBSERVED_AT" <<'PY' \
  || fail "e03_late_renewal" "a renewal was applied after the harness observed revocation"
import json,sys
paths, observed_at = sys.argv[1:3], int(sys.argv[3])
for path in paths:
    for line in open(path):
        if not line.strip():
            continue
        record=json.loads(line)
        if record.get("result") == "renewed" and record.get("at_ms", 0) > observed_at:
            raise SystemExit(f"renewal after observed revocation: {record}")
PY
pass "e03_late_renewal" "no renewal was applied after the observed revocation"
stop_peers

# ---------------------------------------------------------------------------
# E04: the desktop is frozen; the helper must expire the grant by itself.
# ---------------------------------------------------------------------------
log "E04 start"
: >"$STATE/run/renewals-exit.jsonl"
: >"$STATE/run/renewals-client.jsonl"
prepare_scenario e04
start_peers e04 no 90 || fail "e04" "peers did not activate"
start_traffic e04 60
FROZEN_AT=$(now_ms)
kill -STOP "${HARNESS_PIDS[@]}" 2>/dev/null || true
DEADLINE=$(( $(now_ms) + (GRANT_TTL + 8) * 1000 ))
EXPIRED=0
while [ "$(now_ms)" -lt "$DEADLINE" ]; do
  if [ "$(helper_active "$HELPER_SOCKET")" = "no" ] && \
     [ "$(helper_active "$HELPER_CLIENT_SOCKET")" = "no" ]; then
    EXPIRED=1
    break
  fi
  sleep 0.25
done
[ "$EXPIRED" = "1" ] || fail "e04_expiry" "helper did not expire a frozen desktop's grant"
EXPIRY_OBSERVED=$(now_ms)
pass "e04_expiry" "helpers released the activation $((EXPIRY_OBSERVED - FROZEN_AT)) ms after the desktop was frozen"
forwarding_after "$INITIAL_FORWARDING" || fail "e04_cleanup" "forwarding survived the frozen desktop's expiry"
kill -CONT "${HARNESS_PIDS[@]}" 2>/dev/null || true
stop_traffic
wait "$TRAFFIC_PID" 2>/dev/null || true
TRAFFIC_PID=""
traffic_summary "$EVIDENCE/e04-traffic.jsonl" >"$EVIDENCE/e04-summary.json"
python3 -I - "$EVIDENCE/e04-summary.json" <<'PY' || fail "e04_traffic" "traffic did not stop after the frozen desktop's grant expired"
import json,sys
s=json.load(open(sys.argv[1]))
assert s["failed"] >= 1, s
PY
collect_renewals e04
stop_peers

# ---------------------------------------------------------------------------
# Final system fact: no MeshVia activation is left behind.
# ---------------------------------------------------------------------------
[ "$(helper_active "$HELPER_SOCKET")" = "no" ] || fail "final" "provider helper still active"
[ "$(helper_active "$HELPER_CLIENT_SOCKET")" = "no" ] || fail "final" "consumer helper still active"
forwarding_after "$INITIAL_FORWARDING" || fail "final" "forwarding was not restored"
helper_call "$HELPER_SOCKET" >"$EVIDENCE/final-provider-diagnostics.json" 2>&1 || true
helper_call "$HELPER_CLIENT_SOCKET" >"$EVIDENCE/final-consumer-diagnostics.json" 2>&1 || true
pass "summary" "grant lifecycle E2E finished"
log "done"
