#!/bin/bash
# P1-C dual-Mac Exit Node E2E.
#
# Company Mac (this host): consumer harness + main Candidate C helper.
# Home Mac Studio: provider harness + Candidate C helper, physical egress en1.
# Controller: this host, listening on the Tailscale address so the home Mac can
# reach it.
#
# Prerequisites:
#   - Tailscale SSH to HOME_HOST as HOME_USER, home helper installed and running
#     with the test controller trust anchor 164ea70c...
#   - both hosts' main helper sockets exist; no other exit activation active.
#
# This script does not run sudo. All privileged work is done by the already
# installed helpers. It copies only test binaries/identity/grant/records to the
# home Mac's temporary directory and removes them at the end.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONTROLLER="${CONTROLLER:-$ROOT/target/release/meshvia-controller}"
CLI="${CLI:-$ROOT/target/release/meshvia-p1-node}"
HARNESS="${HARNESS:-$ROOT/target/release/meshvia-macos-exit-harness}"
KEY="${KEY:-$ROOT/target/macos-exit-e2e/controller/controller.key}"
STATE="${STATE:-$ROOT/target/macos-exit-dual}"
EVIDENCE="${EVIDENCE:-$ROOT/docs/roadmap/exit-node-macos-final-closure-evidence/dual-mac}"
HOME_HOST="${HOME_HOST:-100.122.109.61}"
HOME_USER="${HOME_USER:-mengmian}"
COMPANY_TS_IP="${COMPANY_TS_IP:-100.65.91.95}"
HOME_TS_IP="${HOME_TS_IP:-100.122.109.61}"
HOME_EGRESS="${HOME_EGRESS:-en1}"
HOME_DIR="${HOME_DIR:-/tmp/meshvia-dual-e2e}"
PORT="${PORT:-19645}"
CTRL="http://127.0.0.1:$PORT"
CTRL_FOR_HOME="http://$COMPANY_TS_IP:$PORT"
HTTP_URL="${HTTP_URL:-https://speed.cloudflare.com/__down?bytes=1048576}"
OBSERVE_URL="${OBSERVE_URL:-http://ifconfig.me/ip}"
GRANT_TTL="${GRANT_TTL:-600}"
RENEW_INTERVAL_MS="${RENEW_INTERVAL_MS:-120000}"
HOLD="${HOLD:-150}"
HTTP_MAX_TIME="${HTTP_MAX_TIME:-30}"
HTTP_RATE_LIMIT="${HTTP_RATE_LIMIT:-}"

CTRL_PID=""
CONSUMER_PID=""
HOME_PROVIDER_PID=""
SSH="ssh -o BatchMode=yes -o ConnectTimeout=8 $HOME_USER@$HOME_HOST"
SCP="scp -o BatchMode=yes -o ConnectTimeout=8"

log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*" | tee -a "$EVIDENCE/setup.log"; }
pass() { printf '{"ok":true,"check":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"; }
fail() {
  printf '{"ok":false,"stage":"%s","detail":"%s"}\n' "$1" "$2" | tee -a "$EVIDENCE/result.jsonl"
  exit 1
}
now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }

cleanup() {
  set +e
  [ -n "$CONSUMER_PID" ] && kill "$CONSUMER_PID" 2>/dev/null
  if [ -n "$HOME_PROVIDER_PID" ]; then
    $SSH "kill $HOME_PROVIDER_PID 2>/dev/null" || true
  fi
  $SSH "pkill -f '$HOME_DIR/meshvia-macos-exit-harness' 2>/dev/null" || true
  [ -n "$CTRL_PID" ] && kill "$CTRL_PID" 2>/dev/null
  wait 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$EVIDENCE" "$STATE/controller" "$STATE/provider" "$STATE/consumer" "$STATE/run"
: >"$EVIDENCE/result.jsonl"
: >"$EVIDENCE/setup.log"

[ -x "$CONTROLLER" ] || fail "baseline" "controller missing"
[ -x "$CLI" ] || fail "baseline" "CLI missing"
[ -x "$HARNESS" ] || fail "baseline" "harness missing"
[ -s "$KEY" ] || fail "baseline" "controller key missing"
[ -S /var/run/meshvia/utun.sock ] || fail "baseline" "company helper socket missing"
$SSH true || fail "ssh" "cannot SSH to $HOME_USER@$HOME_HOST"
$SSH "test -S /var/run/meshvia/utun.sock" || fail "home_helper" "home helper socket missing"
$SSH "ps aux | grep -q '[m]eshvia-utun-helper'" || fail "home_helper" "home helper not running"

"$CONTROLLER" --listen "0.0.0.0:$PORT" --state "$STATE/controller/state.json" \
  --key "$KEY" --exit-grant-ttl "$GRANT_TTL" >"$STATE/controller/controller.log" 2>&1 &
CTRL_PID=$!
for _ in $(seq 1 100); do
  curl -fsS "$CTRL/healthz" >/dev/null 2>&1 && break
  sleep 0.1
done
curl -fsS "$CTRL/healthz" >/dev/null || fail "controller" "controller did not start"
PUB=$(curl -fsS "$CTRL/p1/controller" | python3 -c \
  'import json,sys; print(json.load(sys.stdin)["controller_public"])') \
  || fail "controller" "controller public key unavailable"
log "controller public=$PUB"
$SSH "curl -fsS --max-time 8 '$CTRL_FOR_HOME/healthz' >/dev/null" \
  || fail "controller_reach" "home Mac cannot reach the controller"
pass "controller_reach" "home Mac reached $CTRL_FOR_HOME"

# The installed helpers must trust this controller; the helper reports
# exit_supported only when a trust anchor is configured.
helper_ok() {
  python3 -I - "$1" <<'PY'
import json,socket,sys
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);s.settimeout(5);s.connect(sys.argv[1])
s.sendall(b'{"op":"exit_status"}\n');b=b""
while b"\n" not in b: b+=s.recv(65536)
d=json.loads(b.split(b"\n",1)[0]);print("yes" if d.get("ok") and not d.get("exit_status") else "no")
PY
}
[ "$(helper_ok /var/run/meshvia/utun.sock)" = "yes" ] || fail "company_helper" "company helper is not idle"
HOME_OK=$($SSH "python3 -I - <<'PY'
import json,socket
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);s.settimeout(5);s.connect('/var/run/meshvia/utun.sock')
s.sendall(b'{\"op\":\"exit_status\"}\n');b=b''
while b'\n' not in b: b+=s.recv(65536)
d=json.loads(b.split(b'\n',1)[0]);print('yes' if d.get('ok') and not d.get('exit_status') else 'no')
PY" 2>/dev/null || true)
[ "$HOME_OK" = "yes" ] || fail "home_helper" "home helper is not idle"

cli_a() { "$CLI" "$@" --store file --state-dir "$STATE/provider" --profile provider \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
cli_b() { "$CLI" "$@" --store file --state-dir "$STATE/consumer" --profile consumer \
  --controller "$CTRL" --controller-pubkey "$PUB"; }
json_field() { python3 -c 'import json,sys; d=json.load(sys.stdin); print(eval("d" + sys.argv[1]))' "$1"; }

log "creating dual-Mac network"
NETWORK=$(cli_a network create --name "Dual Mac Exit" | json_field '["network"]["network_id"]') \
  || fail "membership" "network creation failed"
INVITE=$(cli_a invite --network "$NETWORK" | json_field '["invite_code"]') \
  || fail "membership" "invite failed"
cli_b join --invite "$INVITE" --name Consumer --no-wait >"$STATE/consumer/join.json" \
  || fail "membership" "consumer join failed"
PENDING=$(cli_a pending --network "$NETWORK")
B_PID=$(printf '%s' "$PENDING" | python3 -c \
  'import json,sys; d=json.load(sys.stdin); print([p["pending_id"] for p in d["pending"] if p["display_name"]=="Consumer"][0])')
cli_a approve --network "$NETWORK" --pending "$B_PID" >/dev/null \
  || fail "membership" "consumer approval failed"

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
OBSERVE_HOST=$(python3 - "$OBSERVE_URL" <<'PY'
import sys,urllib.parse
print(urllib.parse.urlparse(sys.argv[1]).hostname)
PY
)
OBSERVE_IP=$(python3 - "$OBSERVE_HOST" <<'PY'
import socket,sys
print(socket.gethostbyname(sys.argv[1]))
PY
)
SCOPE=$(printf '%s\n' "$HTTP_IP/32" "$OBSERVE_IP/32" "1.1.1.1/32" "10.9.9.1/32" | sort -u | paste -sd, -)
printf '%s\n' "$SCOPE" >"$EVIDENCE/scope.txt"
log "scope=$SCOPE http_ip=$HTTP_IP observe_ip=$OBSERVE_IP"

# Stage the large harness and provider identity before approval so a short
# grant TTL cannot expire during SCP. The grant and records are copied after
# approval.
$SSH "rm -rf '$HOME_DIR'; mkdir -p '$HOME_DIR/run' '$HOME_DIR/identities'"
$SCP "$HARNESS" "$HOME_USER@$HOME_HOST:$HOME_DIR/meshvia-macos-exit-harness" >/dev/null
$SCP "$STATE/provider/identities/provider.identity.json" \
  "$HOME_USER@$HOME_HOST:$HOME_DIR/identities/provider.identity.json" >/dev/null
$SSH "chmod +x '$HOME_DIR/meshvia-macos-exit-harness'"

PUBLISHED=$(cli_a exit publish --network "$NETWORK" --display "Home Mac Studio" \
  --egress physical --interface "$HOME_EGRESS" --generation 1 --ttl 600 \
  --scope-prefixes "$SCOPE" --data-plane-ready --advert-out "$STATE/advert.json") \
  || fail "advertisement" "publish failed"
EGRESS_ID=$(printf '%s' "$PUBLISHED" | json_field '["result"]["egress_id"]')
APP=$(cli_b exit request --network "$NETWORK" --egress "$EGRESS_ID" --ipv4 10.213.77.251 \
  | json_field '["result"]["application"]["application_id"]') \
  || fail "request" "consumer request failed"
APPROVED=$(cli_a exit approve --network "$NETWORK" --application "$APP" --ttl "$GRANT_TTL" \
  --grant-out "$STATE/grant.json") || fail "approval" "approval failed"
GRANT=$(printf '%s' "$APPROVED" | json_field '["result"]["grant"]["body"]["grant_id"]')
PROVIDER_ID=$(printf '%s' "$APPROVED" | json_field '["result"]["grant"]["body"]["exit_node_device_id"]')
CONSUMER_ID=$(printf '%s' "$APPROVED" | json_field '["result"]["grant"]["body"]["grantee_device_id"]')
printf '%s\n' "$APPROVED" >"$EVIDENCE/approval.json"
cp "$STATE/advert.json" "$EVIDENCE/advert.json"
pass "authorization" "grant=$GRANT provider=$PROVIDER_ID consumer=$CONSUMER_ID"

# Device records come from the controller's persisted members. The harnesses
# also write their own; pre-seeding both sides avoids a 20s deadlock.
python3 - "$STATE/controller/state.json" "$NETWORK" "$PROVIDER_ID" "$CONSUMER_ID" \
  "$STATE/run/exit.record.json" "$STATE/run/client.record.json" <<'PY'
import json,sys
state=json.load(open(sys.argv[1])); network=sys.argv[2]; provider=sys.argv[3]; consumer=sys.argv[4]
members=state["networks"][network]["members"]
for device_id, path in ((provider, sys.argv[5]), (consumer, sys.argv[6])):
    with open(path, "w") as f:
        json.dump(members[device_id]["device"], f)
PY
[ -s "$STATE/run/exit.record.json" ] && [ -s "$STATE/run/client.record.json" ] \
  || fail "records" "could not write device records"
$SCP "$STATE/grant.json" "$HOME_USER@$HOME_HOST:$HOME_DIR/grant.json" >/dev/null
$SCP "$STATE/run/exit.record.json" "$STATE/run/client.record.json" \
  "$HOME_USER@$HOME_HOST:$HOME_DIR/run/" >/dev/null


SESSION=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
TOKEN=$(python3 -c 'import secrets; print(secrets.token_hex(32))')

log "starting home provider harness"
HOME_PROVIDER_PID=$($SSH "cd '$HOME_DIR'; nohup ./meshvia-macos-exit-harness \
  --role exit --mode exit-node --state-dir '$HOME_DIR/run' \
  --network '$NETWORK' --session '$SESSION' --token '$TOKEN' \
  --local-ip 10.213.77.252 --peer-ip 10.213.77.251 \
  --local-ip6 fd7d:213:77::252 --peer-ip6 fd7d:213:77::251 \
  --local-udp 0.0.0.0:41002 --peer-udp '$COMPANY_TS_IP:41001' \
  --hold '$HOLD' --mtu 1280 --identity-dir '$HOME_DIR/identities' --profile provider \
  --grant-file '$HOME_DIR/grant.json' --controller '$CTRL_FOR_HOME' \
  --controller-pubkey '$PUB' --egress '$HOME_EGRESS' \
  --helper-socket /var/run/meshvia/utun.sock \
  --install-peer-route --renew-auto --renew-interval-ms '$RENEW_INTERVAL_MS' \
  >'$HOME_DIR/run/exit-peer.log' 2>&1 & echo \$!")
echo "$HOME_PROVIDER_PID" >"$STATE/home-provider.pid"
log "home provider pid=$HOME_PROVIDER_PID"

log "starting company consumer harness"
"$HARNESS" --role client --mode exit-client --state-dir "$STATE/run" \
  --network "$NETWORK" --session "$SESSION" --token "$TOKEN" \
  --local-ip 10.213.77.251 --peer-ip 10.213.77.252 \
  --local-ip6 fd7d:213:77::251 --peer-ip6 fd7d:213:77::252 \
  --local-udp 0.0.0.0:41001 --peer-udp "$HOME_TS_IP:41002" \
  --hold "$HOLD" --mtu 1280 --identity-dir "$STATE/consumer/identities" --profile consumer \
  --grant-file "$STATE/grant.json" --controller "$CTRL" --controller-pubkey "$PUB" \
  --helper-socket /var/run/meshvia/utun.sock \
  --renew-auto --renew-interval-ms "$RENEW_INTERVAL_MS" \
  >"$STATE/run/client-peer.log" 2>&1 &
CONSUMER_PID=$!

for _ in $(seq 1 400); do
  if [ -s "$STATE/run/client-exit" ] && \
     $SSH "test -s '$HOME_DIR/run/exit-exit'" 2>/dev/null; then
    break
  fi
  sleep 0.1
done
[ -s "$STATE/run/client-exit" ] || {
  tail -30 "$STATE/run/client-peer.log" >>"$EVIDENCE/setup.log" 2>/dev/null || true
  fail "harness" "company consumer did not activate"
}
$SSH "test -s '$HOME_DIR/run/exit-exit'" || {
  $SSH "tail -30 '$HOME_DIR/run/exit-peer.log'" >>"$EVIDENCE/setup.log" 2>/dev/null || true
  fail "home_harness" "home provider did not activate"
}
CLIENT_TUN=$(cat "$STATE/run/client-tun")
cp "$STATE/run/client-exit" "$EVIDENCE/client-activation.json"
$SSH "cat '$HOME_DIR/run/exit-exit'" >"$EVIDENCE/provider-activation.json"
pass "activation" "client_tun=$CLIENT_TUN"
log "peers activated"

# Helper diagnostics on both sides while the activation is live.
python3 -I - /var/run/meshvia/utun.sock >"$EVIDENCE/company-diagnostics.json" <<'PY'
import json,socket,sys
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);s.settimeout(10);s.connect(sys.argv[1])
s.sendall(b'{"op":"exit_diagnostics"}\n');b=b""
while b"\n" not in b: b+=s.recv(65536)
print(json.dumps(json.loads(b.split(b"\n",1)[0]),indent=2))
PY
$SSH "python3 -I - <<'PY'
import json,socket
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);s.settimeout(10);s.connect('/var/run/meshvia/utun.sock')
s.sendall(b'{\"op\":\"exit_diagnostics\"}\n');b=b''
while b'\n' not in b: b+=s.recv(65536)
print(json.dumps(json.loads(b.split(b'\n',1)[0]),indent=2))
PY" >"$EVIDENCE/home-diagnostics.json" 2>&1 || true

# The home physical egress reference is measured directly on en1; the exit
# result must match this, and must differ from the company's direct source.
HOME_DIRECT_IP=$($SSH "curl -sS --max-time 10 --interface '$HOME_EGRESS' '$OBSERVE_URL'" 2>/dev/null || true)
company_direct_ip=$(curl -sS --max-time 10 "$OBSERVE_URL" 2>/dev/null || true)
printf 'home_direct=%s\ncompany_direct=%s\n' "$HOME_DIRECT_IP" "$company_direct_ip" \
  >"$EVIDENCE/external-ip-references.txt"
log "home direct external IP=$HOME_DIRECT_IP company direct=$company_direct_ip"

EXIT_IP=$(curl -sS --max-time 20 --interface "$CLIENT_TUN" \
  --resolve "$OBSERVE_HOST:80:$OBSERVE_IP" "$OBSERVE_URL") \
  || fail "external_ip" "external observation through the exit failed"
printf '%s\n' "$EXIT_IP" >"$EVIDENCE/external-ip-through-exit.txt"
[ "$EXIT_IP" = "$HOME_DIRECT_IP" ] || fail "external_ip" \
  "exit source $EXIT_IP != home physical source $HOME_DIRECT_IP"
pass "external_ip" "exit source matches home physical egress: $EXIT_IP"

RATE_ARGS=()
if [ -n "$HTTP_RATE_LIMIT" ]; then
  read -r -a RATE_ARGS <<<"$HTTP_RATE_LIMIT"
fi
HTTP_START=$(now_ms)
HTTP_CODE=$(curl -sS --max-time "$HTTP_MAX_TIME" "${RATE_ARGS[@]}" \
  -o "$STATE/run/http.bin" -w '%{http_code}' \
  --interface "$CLIENT_TUN" --resolve "$HTTP_HOST:443:$HTTP_IP" "$HTTP_URL") \
  || fail "https" "HTTPS through the dual-Mac exit failed"
HTTP_ELAPSED=$(( $(now_ms) - HTTP_START ))
[ "$HTTP_CODE" = "200" ] || fail "https" "unexpected HTTPS status $HTTP_CODE"
shasum -a 256 "$STATE/run/http.bin" >"$EVIDENCE/http.sha256.through"
pass "https" "status=200 bytes=$(wc -c <"$STATE/run/http.bin" | tr -d ' ') elapsed_ms=$HTTP_ELAPSED"

HTTP_CODE_PLAIN=$(curl -sS --max-time 20 -o /dev/null -w '%{http_code}' \
  --interface "$CLIENT_TUN" --resolve "1.1.1.1:80:1.1.1.1" "http://1.1.1.1/") \
  || fail "http" "plain HTTP through the exit failed"
pass "http" "status=$HTTP_CODE_PLAIN"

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
flags = struct.unpack("!H", data[2:4])[0]
assert flags & 0x8000 and (flags & 0x000F) == 0, hex(flags)
print(f"dns bytes={len(data)} rcode={flags & 0xF}")
DNSPY
if python3 "$STATE/dns_probe.py" "$CLIENT_TUN" 1.1.1.1 example.com >"$EVIDENCE/dns.txt" 2>&1; then
  pass "udp_dns" "DNS via dual-Mac exit answered"
else
  fail "udp_dns" "DNS via dual-Mac exit failed; see dns.txt"
fi

cat >"$STATE/icmp_probe.py" <<'ICMPPY'
import socket, struct, sys, os, time
ifname, target, expected_source = sys.argv[1], sys.argv[2], sys.argv[3]
def checksum(data):
    if len(data) % 2: data += b"\x00"
    total = sum(struct.unpack("!%dH" % (len(data)//2), data))
    total = (total >> 16) + (total & 0xFFFF); total += total >> 16
    return (~total) & 0xFFFF
ident = os.getpid() & 0xFFFF; seq = 1
payload = b"meshvia-dual-icmp"
hdr = struct.pack("!BBHHH", 8, 0, 0, ident, seq)
icmp = struct.pack("!BBHHH", 8, 0, checksum(hdr + payload), ident, seq) + payload
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_ICMP)
sock.setsockopt(socket.IPPROTO_IP, 25, socket.if_nametoindex(ifname))
sock.settimeout(0.5); sock.sendto(icmp, (target, 0))
deadline = time.time() + 5
while time.time() < deadline:
    try: data, addr = sock.recvfrom(4096)
    except socket.timeout: continue
    ip = data; src = dst = None
    if ip and ip[0] >> 4 == 4:
        ihl = (ip[0] & 0xF) * 4
        src = socket.inet_ntoa(ip[12:16]); dst = socket.inet_ntoa(ip[16:20]); data = ip[ihl:]
    if len(data) < 8: continue
    t, c = data[0], data[1]
    print(f"recv src={src} dst={dst} type={t} code={c}")
    if t == 0 and struct.unpack("!HH", data[4:8]) == (ident, seq):
        print("matched echo reply"); raise SystemExit(0)
    if t == 3 and len(data) >= 28:
        inner = data[8:]; ihl = (inner[0] & 0xF) * 4
        print("embedded", socket.inet_ntoa(inner[12:16]), "->", socket.inet_ntoa(inner[16:20]), "proto", inner[9])
        if inner[9] == 1 and inner[ihl+4:ihl+8] == struct.pack("!HH", ident, seq):
            raise SystemExit(1)
raise SystemExit("no matching echo reply")
ICMPPY
if python3 "$STATE/icmp_probe.py" "$CLIENT_TUN" 10.9.9.1 10.213.77.251 >"$EVIDENCE/icmp-gateway.txt" 2>&1; then
  pass "icmp_gateway" "ICMP echo reply from home gateway via exit"
else
  fail "icmp_gateway" "ICMP to home gateway failed"
fi
if python3 "$STATE/icmp_probe.py" "$CLIENT_TUN" 1.1.1.1 10.213.77.251 >"$EVIDENCE/icmp-public.txt" 2>&1; then
  pass "icmp_public" "ICMP echo reply from 1.1.1.1 via exit"
else
  fail "icmp_public" "ICMP to 1.1.1.1 failed"
fi

# The dual path must survive at least three controller grant renewals.
RENEW_DEADLINE=$(( $(now_ms) + 60000 ))
HOME_RENEWALS=0
COMPANY_RENEWALS=0
while [ "$(now_ms)" -lt "$RENEW_DEADLINE" ]; do
  HOME_RENEWALS=$($SSH "grep -c '\"result\":\"renewed\"' '$HOME_DIR/run/renewals-exit.jsonl' 2>/dev/null || echo 0" 2>/dev/null || echo 0)
  COMPANY_RENEWALS=$(grep -c '"result":"renewed"' "$STATE/run/renewals-client.jsonl" 2>/dev/null || echo 0)
  if [ "$HOME_RENEWALS" -ge 3 ] && [ "$COMPANY_RENEWALS" -ge 3 ]; then break; fi
  sleep 0.5
done
[ "$HOME_RENEWALS" -ge 3 ] && [ "$COMPANY_RENEWALS" -ge 3 ] \
  || fail "dual_renewal" "renewals home=$HOME_RENEWALS company=$COMPANY_RENEWALS"
pass "dual_renewal" "home=$HOME_RENEWALS company=$COMPANY_RENEWALS renewals"
EXIT_IP_AFTER=$(curl -sS --max-time 20 --interface "$CLIENT_TUN" \
  --resolve "$OBSERVE_HOST:80:$OBSERVE_IP" "$OBSERVE_URL") \
  || fail "dual_renewal" "external observation failed after renewals"
[ "$EXIT_IP_AFTER" = "$HOME_DIRECT_IP" ] || fail "dual_renewal" \
  "exit source changed after renewals: $EXIT_IP_AFTER != $HOME_DIRECT_IP"
pass "dual_renewal_path" "external source stayed $EXIT_IP_AFTER after renewals"
# Renewal evidence so far; revocation stops both sides.
sleep 2
REVOKE_AT=$(now_ms)
cli_a exit revoke --network "$NETWORK" --grant "$GRANT" --reason "dual-Mac E2E revoke" \
  >"$EVIDENCE/revoke-response.json" || fail "revocation" "revoke failed"
REVOKED=0
for _ in $(seq 1 300); do
  if [ -e "$STATE/run/revoked.at" ] || ! kill -0 "$CONSUMER_PID" 2>/dev/null; then
    REVOKED=1; break
  fi
  sleep 0.1
done
[ "$REVOKED" = "1" ] || fail "revocation" "consumer did not stop after revocation"
pass "revocation" "consumer stopped after revoke"
# The provider harness polls the controller grant and exits on revocation.
for _ in $(seq 1 300); do
  if ! $SSH "kill -0 $HOME_PROVIDER_PID" 2>/dev/null; then break; fi
  sleep 0.1
done
sleep 2
HOME_FORWARDING=$($SSH "sysctl -n net.inet.ip.forwarding" 2>/dev/null || echo unknown)
COMPANY_FORWARDING=$(sysctl -n net.inet.ip.forwarding 2>/dev/null || echo unknown)
printf 'home_forwarding=%s\ncompany_forwarding=%s\n' "$HOME_FORWARDING" "$COMPANY_FORWARDING" \
  >"$EVIDENCE/forwarding-after.txt"
[ "$HOME_FORWARDING" = "0" ] || fail "home_cleanup" "home forwarding not restored: $HOME_FORWARDING"
[ "$COMPANY_FORWARDING" = "0" ] || fail "company_cleanup" "company forwarding not restored"
[ "$(helper_ok /var/run/meshvia/utun.sock)" = "yes" ] || fail "company_cleanup" "company helper still active"
HOME_IDLE=$($SSH "python3 -I - <<'PY'
import json,socket
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);s.settimeout(5);s.connect('/var/run/meshvia/utun.sock')
s.sendall(b'{\"op\":\"exit_status\"}\n');b=b''
while b'\n' not in b: b+=s.recv(65536)
d=json.loads(b.split(b'\n',1)[0]);print('yes' if d.get('ok') and not d.get('exit_status') else 'no')
PY" 2>/dev/null || true)
[ "$HOME_IDLE" = "yes" ] || fail "home_cleanup" "home helper still active"
pass "cleanup" "forwarding restored and both helpers idle"

$SSH "cat '$HOME_DIR/run/renewals-exit.jsonl'" >"$EVIDENCE/home-renewals.jsonl" 2>/dev/null || true
cat "$STATE/run/renewals-client.jsonl" >"$EVIDENCE/company-renewals.jsonl" 2>/dev/null || true
$SSH "cat '$HOME_DIR/run/exit-peer.log'" >"$EVIDENCE/home-peer.log" 2>/dev/null || true
cp "$STATE/run/client-peer.log" "$EVIDENCE/company-peer.log" 2>/dev/null || true
$SSH "rm -rf '$HOME_DIR'" 2>/dev/null || true
pass "summary" "dual-Mac E2E finished; grant=$GRANT"
log "done"
