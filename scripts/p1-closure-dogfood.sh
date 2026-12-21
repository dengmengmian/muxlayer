#!/bin/zsh
# MeshVia P1 Security & Connectivity Closure dogfood.
#
# Two real processes on one host, real controller HTTP, real UDP relay, real
# UDP sockets. This is local evidence only: it does not prove cross-device LAN,
# carrier NAT traversal, or production relay capacity. Cross-host evidence is
# collected separately on qd_dev and recorded in p1-closure-evidence/.
#
# Covers:
#   - pairing, signed membership, direct and relay data;
#   - active Noise XX rekey on direct and relay paths (time and packet triggers);
#   - signed event push revocation while a rekey has already completed;
#   - relay session eviction on revocation;
#   - controller outage shorter than the lease (session survives);
#   - controller outage longer than the lease (session fails closed with 4118).
#
# Usage: ROOT=/tmp/meshvia-p1-closure STORE=file scripts/p1-closure-dogfood.sh
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
ROOT=${ROOT:-/tmp/meshvia-p1-closure}
STORE=${STORE:-file}
PROFILE_A=${PROFILE_A:-closure-a}
PROFILE_B=${PROFILE_B:-closure-b}
BIN=${BIN:-$REPO/target/debug}
NODE=$BIN/meshvia-p1-node
CONTROLLER=$BIN/meshvia-controller
RELAY=$BIN/meshvia-relay
CTRL_PORT=${CTRL_PORT:-19631}
RELAY_PORT=${RELAY_PORT:-19633}
HEALTH_PORT=${HEALTH_PORT:-19634}
CTRL=http://127.0.0.1:$CTRL_PORT
STUN_SERVER=${STUN_SERVER:-stun.l.google.com:19302}
LEASE_TTL=${LEASE_TTL:-10}
LEASE_WAIT=${LEASE_WAIT:-15}

if [[ "$ROOT" != /tmp/* ]]; then
  echo "ROOT must be under /tmp, got $ROOT" >&2
  exit 2
fi
rm -rf "$ROOT"
mkdir -p "$ROOT"/{a,b,logs}

for binary in "$NODE" "$CONTROLLER" "$RELAY"; do
  [[ -x "$binary" ]] || { echo "missing binary: $binary (cargo build first)" >&2; exit 2; }
done
command -v jq >/dev/null || { echo "jq is required" >&2; exit 2; }
if [[ "$STORE" == keychain && "$(uname -s)" != Darwin ]]; then
  echo "keychain store is macOS-only; use STORE=file" >&2
  exit 2
fi

NODE_PIDS=()
CPID=
RPID=
start_controller() {
  local log=$1
  "$CONTROLLER" --listen 127.0.0.1:$CTRL_PORT --state "$ROOT/controller.json" \
    --key "$ROOT/controller.key" --relay 127.0.0.1:$RELAY_PORT \
    --relay-admin http://127.0.0.1:$HEALTH_PORT \
    --lease-ttl "$LEASE_TTL" --event-wait-ms 1000 \
    >"$log" 2>&1 &
  CPID=$!
  for _ in {1..80}; do
    grep -q controller_ready "$log" 2>/dev/null && return 0
    sleep 0.1
  done
  echo "controller did not start" >&2
  cat "$log" >&2
  exit 1
}
start_relay() {
  local pub=$1
  "$RELAY" --listen 127.0.0.1:$RELAY_PORT --health 127.0.0.1:$HEALTH_PORT \
    --controller-pubkey "$pub" >"$ROOT/logs/relay.log" 2>&1 &
  RPID=$!
  sleep 0.3
}
cleanup() {
  for pid in "${NODE_PIDS[@]:-}"; do kill "$pid" 2>/dev/null || true; done
  [[ -n "${CPID:-}" ]] && kill "$CPID" 2>/dev/null || true
  [[ -n "${RPID:-}" ]] && kill "$RPID" 2>/dev/null || true
}
trap cleanup EXIT

wait_exit() {
  local pid=$1 seconds=$2 label=$3
  local waited=0
  while kill -0 "$pid" 2>/dev/null; do
    if (( waited >= seconds * 10 )); then
      echo "$label did not exit within ${seconds}s" >&2
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
      return 1
    fi
    sleep 0.1
    (( waited += 1 ))
  done
  wait "$pid" 2>/dev/null
  return $?
}

wait_updates() {
  local status_file=$1 target=$2 seconds=$3
  local waited=0 updates=0
  while true; do
    updates=$(jq -r '.authorization.updates // 0' "$status_file" 2>/dev/null || echo 0)
    (( updates >= target )) && return 0
    if (( waited >= seconds * 10 )); then
      echo "authorization updates stayed at $updates (wanted >= $target)" >&2
      return 1
    fi
    sleep 0.1
    (( waited += 1 ))
  done
}

wait_status_state() {
  local status_file=$1 state=$2 seconds=$3
  local waited=0
  while ! jq -e --arg state "$state" '.state == $state' "$status_file" >/dev/null 2>&1; do
    if (( waited >= seconds * 10 )); then
      echo "status $status_file did not reach $state" >&2
      return 1
    fi
    sleep 0.1
    (( waited += 1 ))
  done
}

echo "=== services ==="
start_controller "$ROOT/logs/controller.log"
CPUB=$(sed -n 's/^controller_public=//p' "$ROOT/logs/controller.log" | head -1)
[[ -n "$CPUB" ]] || { echo "controller public key missing" >&2; exit 1; }
start_relay "$CPUB"

COMMON=(--store "$STORE" --controller "$CTRL" --controller-pubkey "$CPUB")
A=(--state-dir "$ROOT/a" --profile "$PROFILE_A" "${COMMON[@]}")
B=(--state-dir "$ROOT/b" --profile "$PROFILE_B" "${COMMON[@]}")
STUN=(--stun "$STUN_SERVER")

A_ID=$("$NODE" identity init "${A[@]}" | tee "$ROOT/logs/identity-a.json" | jq -r .identity)
B_ID=$("$NODE" identity init "${B[@]}" | tee "$ROOT/logs/identity-b.json" | jq -r .identity)

pair_network() {
  local name=$1 tag=$2
  local net invite pending
  net=$("$NODE" network create --name "$name" --device-name "Node A" "${A[@]}" \
    | tee "$ROOT/logs/$tag-create.json" | jq -r .network.network_id)
  invite=$("$NODE" invite --network "$net" "${A[@]}" \
    | tee "$ROOT/logs/$tag-invite.json" | jq -r .invite_code)
  "$NODE" join --invite "$invite" --name "Node B" --no-wait "${B[@]}" \
    | tee "$ROOT/logs/$tag-join.json" | jq -e '.join.status == "pending"' >/dev/null
  "$NODE" pending --network "$net" "${A[@]}" | tee "$ROOT/logs/$tag-pending.json" >/dev/null
  pending=$(jq -r '.pending[0].pending_id' "$ROOT/logs/$tag-pending.json")
  "$NODE" approve --network "$net" --pending "$pending" "${A[@]}" \
    | tee "$ROOT/logs/$tag-approve.json" | jq -e '.ok == true' >/dev/null
  "$NODE" members --network "$net" "${B[@]}" \
    | tee "$ROOT/logs/$tag-members-b.json" | jq -e '.members.members | length == 2' >/dev/null
  echo "$net"
}

NET=$(pair_network "Closure Network" net1)
echo "network=$NET"

run_rekey_session() {
  local label=$1 path_args flag_args hold
  shift
  "$NODE" connect --wait --network "$NET" --peer "$A_ID" "${STUN[@]}" "${B[@]}" \
    >"$ROOT/logs/b-$label.log" 2>&1 &
  local b_pid=$!
  NODE_PIDS+=("$b_pid")
  sleep 0.5
  "$NODE" connect --network "$NET" --peer "$B_ID" "${STUN[@]}" "${A[@]}" "$@" \
    >"$ROOT/logs/a-$label.log" 2>&1
  wait_exit "$b_pid" 20 "responder-$label"
  jq -s -e 'any(.[]; .event.event == "rekey_completed")' "$ROOT/logs/a-$label.log" >/dev/null
  jq -s -e 'any(.[]; .event.event == "rekey_completed")' "$ROOT/logs/b-$label.log" >/dev/null
  jq -e '.state == "disconnected" and .rekeys_completed >= 1 and .epoch >= 1' \
    "$ROOT/a/$PROFILE_A.status.json" >/dev/null
}

echo "=== rekey: direct, time trigger ==="
run_rekey_session rekey-direct --rekey-after 1 --hold 4 --data "closure rekey direct"

echo "=== rekey: relay, packet trigger ==="
run_rekey_session rekey-relay --no-direct --rekey-packets 6 --hold 4 --data "closure rekey relay"

echo "=== revocation push during a rekeyed relay session ==="
"$NODE" connect --wait --network "$NET" --peer "$A_ID" --revocation-poll 1 "${STUN[@]}" "${B[@]}" \
  >"$ROOT/logs/b-revoke-push.log" 2>&1 &
B_REVOKE_PID=$!
NODE_PIDS+=("$B_REVOKE_PID")
sleep 0.5
"$NODE" connect --no-direct --network "$NET" --peer "$B_ID" --hold 30 \
  --rekey-after 2 --revocation-poll 1 --data "closure revocation" "${STUN[@]}" "${A[@]}" \
  >"$ROOT/logs/a-revoke-push.log" 2>&1 &
A_REVOKE_PID=$!
NODE_PIDS+=("$A_REVOKE_PID")
wait_status_state "$ROOT/a/$PROFILE_A.status.json" connected 10
sleep 3
"$NODE" revoke --network "$NET" --device "$B_ID" "${A[@]}" \
  | tee "$ROOT/logs/revoke-push.json" | jq -e --arg device "$B_ID" '.revoked == $device' >/dev/null
A_EXIT=0
B_EXIT=0
wait_exit "$A_REVOKE_PID" 10 "initiator-revoked" || A_EXIT=1
wait_exit "$B_REVOKE_PID" 10 "responder-revoked" || B_EXIT=1
(( A_EXIT == 1 && B_EXIT == 1 )) || {
  echo "revoked session did not terminate" >&2
  exit 1
}
jq -e '.state == "failed" and (.error.code == 4103) and .rekeys_completed >= 1' \
  "$ROOT/a/$PROFILE_A.status.json" >/dev/null
jq -e '.state == "failed" and .error.code == 4103' \
  "$ROOT/b/$PROFILE_B.status.json" >/dev/null
jq -s -e 'any(.[]; (.error.code? // empty) == 4103)' "$ROOT/logs/a-revoke-push.log" >/dev/null
jq -s -e 'any(.[]; (.error.code? // empty) == 4103)' "$ROOT/logs/b-revoke-push.log" >/dev/null
sleep 0.5
HEALTH=$(curl -sS http://127.0.0.1:$HEALTH_PORT/healthz)
echo "$HEALTH" | tee "$ROOT/logs/relay-health-revoked.json" >/dev/null
echo "$HEALTH" | jq -e '.revoked_sessions >= 1' >/dev/null

echo "=== authorization lease: short controller outage is tolerated ==="
NET2=$(pair_network "Lease Network" net2)
echo "lease_network=$NET2"
"$NODE" connect --wait --network "$NET2" --peer "$A_ID" --revocation-poll 1 "${STUN[@]}" "${B[@]}" \
  >"$ROOT/logs/b-lease.log" 2>&1 &
B_LEASE_PID=$!
NODE_PIDS+=("$B_LEASE_PID")
sleep 0.5
"$NODE" connect --no-direct --network "$NET2" --peer "$B_ID" --hold 30 \
  --revocation-poll 1 --data "lease outage" "${STUN[@]}" "${A[@]}" \
  >"$ROOT/logs/a-lease.log" 2>&1 &
A_LEASE_PID=$!
NODE_PIDS+=("$A_LEASE_PID")
wait_status_state "$ROOT/a/$PROFILE_A.status.json" connected 10
wait_updates "$ROOT/a/$PROFILE_A.status.json" 1 10
wait_updates "$ROOT/b/$PROFILE_B.status.json" 1 10
UPDATES_BEFORE=$(jq -r '.authorization.updates // 0' "$ROOT/a/$PROFILE_A.status.json")
echo "updates_before_outage=$UPDATES_BEFORE"
kill "$CPID" 2>/dev/null || true
wait "$CPID" 2>/dev/null || true
CPID=
sleep 2
start_controller "$ROOT/logs/controller-restarted.log"
CPUB2=$(sed -n 's/^controller_public=//p' "$ROOT/logs/controller-restarted.log" | head -1)
[[ "$CPUB2" == "$CPUB" ]] || { echo "controller key changed across restart" >&2; exit 1; }
kill -0 "$A_LEASE_PID" 2>/dev/null || { echo "session died during a tolerated outage" >&2; exit 1; }
wait_updates "$ROOT/a/$PROFILE_A.status.json" $((UPDATES_BEFORE + 1)) 10
jq -e '.state == "connected"' "$ROOT/a/$PROFILE_A.status.json" >/dev/null
UPDATES_AFTER=$(jq -r '.authorization.updates // 0' "$ROOT/a/$PROFILE_A.status.json")
echo "updates_after_recovery=$UPDATES_AFTER"

echo "=== authorization lease: prolonged controller outage fails closed ==="
kill "$CPID" 2>/dev/null || true
wait "$CPID" 2>/dev/null || true
CPID=
A_EXIT=0
B_EXIT=0
wait_exit "$A_LEASE_PID" $((LEASE_WAIT + 5)) "initiator-lease" || A_EXIT=1
wait_exit "$B_LEASE_PID" $((LEASE_WAIT + 5)) "responder-lease" || B_EXIT=1
(( A_EXIT == 1 && B_EXIT == 1 )) || {
  echo "lease expiry did not terminate both sessions" >&2
  exit 1
}
jq -e '.state == "failed" and (.error.code == 4118)' \
  "$ROOT/a/$PROFILE_A.status.json" >/dev/null
jq -e '.state == "failed" and (.error.code == 4118)' \
  "$ROOT/b/$PROFILE_B.status.json" >/dev/null
jq -s -e 'any(.[]; (.error.code? // empty) == 4118)' "$ROOT/logs/a-lease.log" >/dev/null
jq -s -e 'any(.[]; (.error.code? // empty) == 4118)' "$ROOT/logs/b-lease.log" >/dev/null

jq -n \
  --arg controller_public "$CPUB" \
  --arg network "$NET" \
  --arg lease_network "$NET2" \
  --arg device_a "$A_ID" \
  --arg device_b "$B_ID" \
  --argjson lease_ttl "$LEASE_TTL" \
  --argjson updates_before "$UPDATES_BEFORE" \
  --argjson updates_after "$UPDATES_AFTER" \
  '{ok:true, controller_public:$controller_public, network:$network, lease_network:$lease_network, device_a:$device_a, device_b:$device_b, direct:"pass", relay:"pass", rekey_direct:"pass", rekey_relay:"pass", revocation_push:"pass", relay_revocation:"pass", lease_ttl_seconds:$lease_ttl, short_outage_tolerated:"pass", lease_expiry_fail_closed:"pass", updates_before_outage:$updates_before, updates_after_recovery:$updates_after, note:"two processes on one host; not cross-device or cross-network evidence"}' \
  | tee "$ROOT/logs/summary.json" | jq -c .
