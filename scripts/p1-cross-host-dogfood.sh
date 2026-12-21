#!/bin/zsh
# MeshVia P1 cross-host dogfood (Mac node A <-> qd_dev node B).
#
# Topology and honest scope:
#   - Controller and Relay bind 127.0.0.1 on qd_dev.
#   - Controller HTTP reaches the Mac through an SSH local forward.
#   - The Mac's UDP relay traffic crosses an SSH TCP tunnel through the
#     test-only udp/tcp bridge. This is NOT public UDP and NOT NAT traversal.
#   - Direct P2P is attempted first and recorded as failed when the carrier
#     NAT/proxy mapping is symmetric and the cloud security group drops
#     inbound UDP.
#   - Node B is a separate host, process, identity store, network stack and
#     UDP socket. Node A is the development Mac.
#
# Requires: ssh alias qd_dev, remote release binaries, jq, python3, rsync-free
# scp. No private keys or controller key material are copied out.
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
REMOTE=${REMOTE:-qd_dev}
JUMP=${JUMP:-qd_pro}
REMOTE_ROOT=${REMOTE_ROOT:-/root/meshvia-closure}
REMOTE_DIR=${REMOTE_DIR:-/tmp/meshvia-cross}
LOCAL_DIR=${LOCAL_DIR:-/tmp/meshvia-cross-evidence}
PUBKEY_FILE=$REMOTE_DIR/controller.pub
CTRL_PORT=${CTRL_PORT:-29631}
RELAY_PORT=${RELAY_PORT:-29633}
HEALTH_PORT=${HEALTH_PORT:-29634}
BRIDGE_PORT=${BRIDGE_PORT:-29635}
LOCAL_CTRL_PORT=${LOCAL_CTRL_PORT:-29641}
LOCAL_BRIDGE_PORT=${LOCAL_BRIDGE_PORT:-29633}
STUN_SERVER=${STUN_SERVER:-stun.l.google.com:19302}
LEASE_TTL=${LEASE_TTL:-10}
NODE=$REPO/target/debug/meshvia-p1-node
BRIDGE=$REPO/scripts/p1-udp-tcp-bridge.py
R_NODE=$REMOTE_ROOT/target/release/meshvia-p1-node
R_CTRL=$REMOTE_ROOT/target/release/meshvia-controller
R_RELAY=$REMOTE_ROOT/target/release/meshvia-relay
CTRL=http://127.0.0.1:$LOCAL_CTRL_PORT

SSH_CMD=(ssh -o BatchMode=yes)
SCP_CMD=(scp -o BatchMode=yes)
if [[ -n "$JUMP" ]]; then
  SSH_CMD+=(-J "$JUMP")
  SCP_CMD+=(-J "$JUMP")
fi

# Stop only processes recorded by a previous run; no broad pkill patterns.
for file in /tmp/meshvia-cross-tunnel.pid /tmp/meshvia-cross-bridge.pid; do
  [ -f "$file" ] && kill "$(cat "$file")" 2>/dev/null || true
done
"${SSH_CMD[@]}" "$REMOTE" "for f in $REMOTE_DIR/controller.pid $REMOTE_DIR/relay.pid $REMOTE_DIR/bridge.pid $REMOTE_DIR/b-*.pid; do [ -f \"\$f\" ] && kill \$(cat \"\$f\") 2>/dev/null || true; done; sleep 0.5"

mkdir -p "$LOCAL_DIR"
rm -rf "$LOCAL_DIR"/* "$REMOTE_DIR/a" "$REMOTE_DIR/b" 2>/dev/null || true
mkdir -p "$LOCAL_DIR"
"${SSH_CMD[@]}" "$REMOTE" "rm -rf $REMOTE_DIR/a $REMOTE_DIR/b; mkdir -p $REMOTE_DIR/a $REMOTE_DIR/b"

LOCAL_PIDS=()
cleanup() {
  for pid in "${LOCAL_PIDS[@]:-}"; do kill "$pid" 2>/dev/null || true; done
  for file in controller relay bridge; do
    "${SSH_CMD[@]}" "$REMOTE" "kill \$(cat $REMOTE_DIR/$file.pid 2>/dev/null) 2>/dev/null || true" || true
  done
  "${SSH_CMD[@]}" "$REMOTE" "for f in $REMOTE_DIR/b-*.pid; do [ -f \"\$f\" ] && kill \$(cat \"\$f\") 2>/dev/null || true; done" || true
}
trap cleanup EXIT

"${SCP_CMD[@]}" "$BRIDGE" "$REMOTE:$REMOTE_DIR/bridge.py" >/dev/null

echo "=== remote services ==="
"${SSH_CMD[@]}" "$REMOTE" "nohup setsid $R_CTRL --listen 127.0.0.1:$CTRL_PORT --state $REMOTE_DIR/controller.json --key $REMOTE_DIR/controller.key --relay 127.0.0.1:$RELAY_PORT --relay-admin http://127.0.0.1:$HEALTH_PORT --lease-ttl $LEASE_TTL --event-wait-ms 1000 >$REMOTE_DIR/controller.log 2>&1 < /dev/null & echo \$! >$REMOTE_DIR/controller.pid"
sleep 1
PUB=$("${SSH_CMD[@]}" "$REMOTE" "sed -n 's/^controller_public=//p' $REMOTE_DIR/controller.log | head -1")
[[ -n "$PUB" ]] || { echo "controller failed to start" >&2; exit 1; }
echo "$PUB" >"$LOCAL_DIR/controller.pub"
"${SSH_CMD[@]}" "$REMOTE" "echo '$PUB' >$PUBKEY_FILE"
"${SSH_CMD[@]}" "$REMOTE" "nohup setsid $R_RELAY --listen 127.0.0.1:$RELAY_PORT --health 127.0.0.1:$HEALTH_PORT --controller-pubkey '$PUB' >$REMOTE_DIR/relay.log 2>&1 < /dev/null & echo \$! >$REMOTE_DIR/relay.pid"
"${SSH_CMD[@]}" "$REMOTE" "nohup setsid python3 $REMOTE_DIR/bridge.py tcp-listen --tcp 127.0.0.1:$BRIDGE_PORT --udp 127.0.0.1:$RELAY_PORT >$REMOTE_DIR/bridge.log 2>&1 < /dev/null & echo \$! >$REMOTE_DIR/bridge.pid"
sleep 1

echo "=== tunnels and local bridge ==="
"${SSH_CMD[@]}" -N -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 \
  -L "$LOCAL_CTRL_PORT:127.0.0.1:$CTRL_PORT" \
  -L "$BRIDGE_PORT:127.0.0.1:$BRIDGE_PORT" "$REMOTE" \
  >"$LOCAL_DIR/tunnel.log" 2>&1 &
TUNNEL_PID=$!
LOCAL_PIDS+=("$TUNNEL_PID")
for _ in {1..80}; do
  curl -sS --max-time 1 "$CTRL/healthz" >/dev/null 2>&1 && break
  sleep 0.1
done
curl -sS --max-time 2 "$CTRL/healthz" | tee "$LOCAL_DIR/controller-health.json" >/dev/null
sleep 0.5
python3 "$BRIDGE" udp-listen --udp "127.0.0.1:$LOCAL_BRIDGE_PORT" --tcp "127.0.0.1:$BRIDGE_PORT" \
  >"$LOCAL_DIR/bridge.log" 2>&1 &
BRIDGE_PID=$!
LOCAL_PIDS+=("$BRIDGE_PID")
sleep 0.5

# The Mac uses the local state dir, not the remote path.
A=(--state-dir /tmp/meshvia-cross-evidence/a --profile cross-a --store file --controller "$CTRL" --controller-pubkey "$PUB")
rm -rf /tmp/meshvia-cross-evidence/a
mkdir -p /tmp/meshvia-cross-evidence/a
R() { "${SSH_CMD[@]}" "$REMOTE" "$R_NODE $*"; }
R_BG() {
  local label=$1
  shift
  "${SSH_CMD[@]}" "$REMOTE" "sh -c 'echo \$\$ >$REMOTE_DIR/$label.pid; exec $R_NODE $*'" >"$LOCAL_DIR/$label.log" 2>&1 &
  R_BG_PID=$!
}

A_ID=$("$NODE" identity init "${A[@]}" | tee "$LOCAL_DIR/identity-a.json" | jq -r .identity)
B_ID=$(R "identity init --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB" | tee "$LOCAL_DIR/identity-b.json" | jq -r .identity)
echo "A=$A_ID B=$B_ID"

pair() {
  local name=$1 tag=$2
  local net invite pending
  net=$("$NODE" network create --name "$name" --device-name "Mac A" "${A[@]}" | tee "$LOCAL_DIR/$tag-create.json" | jq -r .network.network_id)
  invite=$("$NODE" invite --network "$net" "${A[@]}" | jq -r .invite_code)
  R "join --invite $invite --name qd_dev_B --no-wait --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB" >"$LOCAL_DIR/$tag-join.json"
  pending=$("$NODE" pending --network "$net" "${A[@]}" | jq -r '.pending[0].pending_id')
  "$NODE" approve --network "$net" --pending "$pending" "${A[@]}" >"$LOCAL_DIR/$tag-approve.json"
  R "members --network $net --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB" >"$LOCAL_DIR/$tag-members-b.json"
  echo "$net"
}

wait_local_status() {
  local file=$1 value=$2 seconds=$3
  local ticks=0
  while ! jq -e --arg state "$value" '.state == $state' "$file" >/dev/null 2>&1; do
    (( ticks >= seconds * 10 )) && return 1
    sleep 0.1
    (( ticks += 1 ))
  done
}

wait_exit() {
  local pid=$1 seconds=$2 label=$3
  local ticks=0
  while kill -0 "$pid" 2>/dev/null; do
    if (( ticks >= seconds * 10 )); then
      echo "$label did not exit within ${seconds}s" >&2
      kill "$pid" 2>/dev/null || true
      return 1
    fi
    sleep 0.1
    (( ticks += 1 ))
  done
  wait "$pid" 2>/dev/null
  return $?
}

NET=$(pair crossnet net1)
echo "network=$NET"

echo "=== direct attempt (expected environment failure) ==="
R_BG b-direct "connect --wait --no-relay --network $NET --peer $A_ID --stun $STUN_SERVER --revocation-poll 1 --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB"
B_DIRECT=$R_BG_PID
LOCAL_PIDS+=("$B_DIRECT")
sleep 0.8
A_DIRECT_EXIT=0
"$NODE" connect --no-relay --network "$NET" --peer "$B_ID" --stun "$STUN_SERVER" --hold 6 \
  --revocation-poll 1 --data "cross direct" "${A[@]}" >"$LOCAL_DIR/a-direct.log" 2>&1 || A_DIRECT_EXIT=$?
echo "direct_exit=$A_DIRECT_EXIT"
grep -q '"code":4116' "$LOCAL_DIR/a-direct.log" || {
  echo "direct attempt did not fail with the expected environment error" >&2
  cat "$LOCAL_DIR/a-direct.log" >&2
  exit 1
}
wait_exit "$B_DIRECT" 20 b-direct || true

echo "=== relay, rekey and encrypted data across hosts ==="
R_BG b-relay "connect --wait --network $NET --peer $A_ID --stun $STUN_SERVER --revocation-poll 1 --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB"
B_RELAY=$R_BG_PID
LOCAL_PIDS+=("$B_RELAY")
sleep 0.8
"$NODE" connect --no-direct --network "$NET" --peer "$B_ID" --stun "$STUN_SERVER" --hold 8 \
  --rekey-after 2 --revocation-poll 1 --data "cross relay" "${A[@]}" >"$LOCAL_DIR/a-relay.log" 2>&1
wait_exit "$B_RELAY" 20 b-relay
grep '^{' "$LOCAL_DIR/a-relay.log" | jq -s -e 'any(.[]; .path == "relayed") and any(.[]; .event.event == "rekey_completed")' >/dev/null
sleep 0.3
"${SSH_CMD[@]}" "$REMOTE" "curl -sS http://127.0.0.1:$HEALTH_PORT/healthz" >"$LOCAL_DIR/relay-health.json"
jq -e '.forwarded_packets > 0 and .rejected == 0' "$LOCAL_DIR/relay-health.json" >/dev/null
jq '{state,path,epoch,rekeys_completed,rtt_ms,tx_bytes,rx_bytes}' /tmp/meshvia-cross-evidence/a/cross-a.status.json >"$LOCAL_DIR/a-relay-status.json"

echo "=== revocation push across hosts and relay eviction ==="
R_BG b-revoke "connect --wait --network $NET --peer $A_ID --stun $STUN_SERVER --revocation-poll 1 --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB"
B_REVOKE=$R_BG_PID
LOCAL_PIDS+=("$B_REVOKE")
sleep 0.8
"$NODE" connect --no-direct --network "$NET" --peer "$B_ID" --stun "$STUN_SERVER" --hold 30 \
  --rekey-after 2 --revocation-poll 1 --data "cross revoke" "${A[@]}" >"$LOCAL_DIR/a-revoke.log" 2>&1 &
A_REVOKE_PID=$!
LOCAL_PIDS+=("$A_REVOKE_PID")
wait_local_status /tmp/meshvia-cross-evidence/a/cross-a.status.json connected 10
sleep 3
"$NODE" revoke --network "$NET" --device "$B_ID" "${A[@]}" >"$LOCAL_DIR/revoke.json"
wait "$A_REVOKE_PID" 2>/dev/null || true
wait_exit "$B_REVOKE" 15 b-revoke || true
grep -q '"code":4103' "$LOCAL_DIR/a-revoke.log" || { echo "A did not observe revocation" >&2; exit 1; }
grep -q '"code":4103' "$LOCAL_DIR/b-revoke.log" || { echo "B did not observe revocation" >&2; exit 1; }
"${SSH_CMD[@]}" "$REMOTE" "curl -sS http://127.0.0.1:$HEALTH_PORT/healthz" >"$LOCAL_DIR/relay-health-revoked.json"
jq -e '.revoked_sessions >= 1' "$LOCAL_DIR/relay-health-revoked.json" >/dev/null
jq '{state,error,epoch,rekeys_completed}' /tmp/meshvia-cross-evidence/a/cross-a.status.json >"$LOCAL_DIR/a-revoke-status.json"

echo "=== lease: short outage tolerated, prolonged outage fails closed ==="
NET2=$(pair crosslease net2)
R_BG b-lease "connect --wait --network $NET2 --peer $A_ID --stun $STUN_SERVER --revocation-poll 1 --state-dir $REMOTE_DIR/b --profile cross-b --store file --controller http://127.0.0.1:$CTRL_PORT --controller-pubkey $PUB"
B_LEASE=$R_BG_PID
LOCAL_PIDS+=("$B_LEASE")
sleep 0.8
"$NODE" connect --no-direct --network "$NET2" --peer "$B_ID" --stun "$STUN_SERVER" --hold 40 \
  --rekey-after 2 --revocation-poll 1 --data "cross lease" "${A[@]}" >"$LOCAL_DIR/a-lease.log" 2>&1 &
A_LEASE_PID=$!
LOCAL_PIDS+=("$A_LEASE_PID")
wait_local_status /tmp/meshvia-cross-evidence/a/cross-a.status.json connected 10
for _ in {1..100}; do
  UPDATES=$(jq -r '.authorization.updates // 0' /tmp/meshvia-cross-evidence/a/cross-a.status.json 2>/dev/null || echo 0)
  (( UPDATES >= 1 )) && break
  sleep 0.1
done
UPDATES_BEFORE=$UPDATES
echo "updates_before=$UPDATES_BEFORE"
"${SSH_CMD[@]}" "$REMOTE" "kill \$(cat $REMOTE_DIR/controller.pid) 2>/dev/null || true; sleep 2"
"${SSH_CMD[@]}" "$REMOTE" "nohup setsid $R_CTRL --listen 127.0.0.1:$CTRL_PORT --state $REMOTE_DIR/controller.json --key $REMOTE_DIR/controller.key --relay 127.0.0.1:$RELAY_PORT --relay-admin http://127.0.0.1:$HEALTH_PORT --lease-ttl $LEASE_TTL --event-wait-ms 1000 >$REMOTE_DIR/controller2.log 2>&1 < /dev/null & echo \$! >$REMOTE_DIR/controller.pid"
sleep 1
for _ in {1..150}; do
  UPDATES=$(jq -r '.authorization.updates // 0' /tmp/meshvia-cross-evidence/a/cross-a.status.json 2>/dev/null || echo 0)
  (( UPDATES > UPDATES_BEFORE )) && break
  sleep 0.1
done
UPDATES_AFTER=$UPDATES
echo "updates_after=$UPDATES_AFTER"
(( UPDATES_AFTER > UPDATES_BEFORE )) || { echo "lease did not renew after restart" >&2; exit 1; }
jq -e '.state == "connected"' /tmp/meshvia-cross-evidence/a/cross-a.status.json >/dev/null
kill -0 "$A_LEASE_PID" 2>/dev/null || { echo "session died during tolerated outage" >&2; exit 1; }
"${SSH_CMD[@]}" "$REMOTE" "kill \$(cat $REMOTE_DIR/controller.pid) 2>/dev/null || true"
wait "$A_LEASE_PID" 2>/dev/null || true
wait_exit "$B_LEASE" 25 b-lease || true
grep -q '"code":4118' "$LOCAL_DIR/a-lease.log" || { echo "A did not fail closed" >&2; exit 1; }
grep -q '"code":4118' "$LOCAL_DIR/b-lease.log" || { echo "B did not fail closed" >&2; exit 1; }
jq '{state,error,epoch,rekeys_completed}' /tmp/meshvia-cross-evidence/a/cross-a.status.json >"$LOCAL_DIR/a-lease-status.json"

# Copy only B's public status/logs; no private key material is stored in them.
"${SCP_CMD[@]}" "$REMOTE:$REMOTE_DIR/b/cross-b.status.json" "$LOCAL_DIR/b-lease-status.json" >/dev/null || true
"${SCP_CMD[@]}" "$REMOTE:$REMOTE_DIR/relay.log" "$LOCAL_DIR/relay.log" >/dev/null || true

jq -n \
  --arg controller_public "$PUB" \
  --arg network "$NET" \
  --arg lease_network "$NET2" \
  --arg device_a "$A_ID" \
  --arg device_b "$B_ID" \
  --argjson direct_exit "$A_DIRECT_EXIT" \
  --argjson lease_ttl "$LEASE_TTL" \
  --argjson updates_before "$UPDATES_BEFORE" \
  --argjson updates_after "$UPDATES_AFTER" \
  '{ok:true, topology:"Mac node A <-> qd_dev node B; controller/relay on qd_dev; relay underlay is SSH/TCP bridge, not public UDP", controller_public:$controller_public, network:$network, lease_network:$lease_network, device_a:$device_a, device_b:$device_b, cross_host_direct:{result:"failed",error:"4116",cause:"symmetric carrier/proxy NAT plus cloud security-group inbound UDP block"}, cross_host_relay:{result:"pass",path:"relayed",rekey:"pass"}, revocation_push:{result:"pass",error:"4103",relay_evicted:"pass"}, lease:{ttl_seconds:$lease_ttl,short_outage:"pass",expiry:"pass",updates_before:$updates_before,updates_after:$updates_after}}' \
  | tee "$LOCAL_DIR/summary.json" | jq -c .
