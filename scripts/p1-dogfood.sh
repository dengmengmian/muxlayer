#!/bin/zsh
# MeshVia P1 two-process dogfood.
#
# This proves real controller pairing, controller-pinned signaling, Noise E2EE
# over real UDP, direct and relay paths, encrypted bidirectional data and Noise
# key rotation. It runs two processes on one host. It is not cross-device,
# cross-network or NAT traversal evidence.
#
# Usage:
#   ROOT=/tmp/meshvia-p1-dogfood STORE=keychain scripts/p1-dogfood.sh
#   ROOT=/tmp/meshvia-p1-dogfood STORE=file     scripts/p1-dogfood.sh
#
# STORE=keychain uses the macOS login Keychain with the given profiles. The
# script does not delete those items; remove the test profiles after use.
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd)
ROOT=${ROOT:-/tmp/meshvia-p1-dogfood}
STORE=${STORE:-keychain}
PROFILE_A=${PROFILE_A:-p1-dogfood-a}
PROFILE_B=${PROFILE_B:-p1-dogfood-b}
BIN=${BIN:-$REPO/target/debug}
NODE=$BIN/meshvia-p1-node
CONTROLLER=$BIN/meshvia-controller
RELAY=$BIN/meshvia-relay
CTRL=http://127.0.0.1:19531
STUN_SERVER=${STUN_SERVER:-stun.l.google.com:19302}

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
cleanup() {
  for pid in "${NODE_PIDS[@]:-}"; do kill "$pid" 2>/dev/null || true; done
  [[ -n "${CPID:-}" ]] && kill "$CPID" 2>/dev/null || true
  [[ -n "${RPID:-}" ]] && kill "$RPID" 2>/dev/null || true
}
trap cleanup EXIT

echo "=== services ==="
"$CONTROLLER" --listen 127.0.0.1:19531 --state "$ROOT/controller.json" \
  --key "$ROOT/controller.key" --relay 127.0.0.1:19533 \
  >"$ROOT/logs/controller.log" 2>&1 &
CPID=$!
for _ in {1..80}; do
  grep -q controller_ready "$ROOT/logs/controller.log" 2>/dev/null && break
  sleep 0.1
done
grep -q controller_ready "$ROOT/logs/controller.log" || {
  echo "controller did not start" >&2
  cat "$ROOT/logs/controller.log" >&2
  exit 1
}
CPUB=$(sed -n 's/^controller_public=//p' "$ROOT/logs/controller.log" | head -1)
[[ -n "$CPUB" ]] || { echo "controller public key missing" >&2; exit 1; }
"$RELAY" --listen 127.0.0.1:19533 --health 127.0.0.1:19534 \
  --controller-pubkey "$CPUB" >"$ROOT/logs/relay.log" 2>&1 &
RPID=$!
sleep 0.3

COMMON=(--store "$STORE" --controller "$CTRL" --controller-pubkey "$CPUB")
A=(--state-dir "$ROOT/a" --profile "$PROFILE_A" "${COMMON[@]}")
B=(--state-dir "$ROOT/b" --profile "$PROFILE_B" "${COMMON[@]}")
STUN=(--stun "$STUN_SERVER")

A_ID=$("$NODE" identity init "${A[@]}" | tee "$ROOT/logs/identity-a.json" | jq -r .identity)
B_ID=$("$NODE" identity init "${B[@]}" | tee "$ROOT/logs/identity-b.json" | jq -r .identity)
NET=$("$NODE" network create --name "P1 Dogfood" --device-name "Node A" "${A[@]}" \
  | tee "$ROOT/logs/create.json" | jq -r .network.network_id)
INVITE=$("$NODE" invite --network "$NET" "${A[@]}" | tee "$ROOT/logs/invite.json" | jq -r .invite_code)
"$NODE" join --invite "$INVITE" --name "Node B" --no-wait "${B[@]}" \
  | tee "$ROOT/logs/join.json" | jq -e '.join.status == "pending"' >/dev/null
"$NODE" pending --network "$NET" "${A[@]}" | tee "$ROOT/logs/pending.json" >/dev/null
PENDING=$(jq -r '.pending[0].pending_id' "$ROOT/logs/pending.json")
"$NODE" approve --network "$NET" --pending "$PENDING" "${A[@]}" \
  | tee "$ROOT/logs/approve.json" | jq -e '.ok == true' >/dev/null
"$NODE" members --network "$NET" "${B[@]}" | tee "$ROOT/logs/members-b.json" \
  | jq -e '.members.members | length == 2' >/dev/null
"$NODE" members --network "$NET" "${A[@]}" | tee "$ROOT/logs/members-a.json" \
  | jq -e '.members.members | length == 2' >/dev/null

start_responder() {
  local label=$1
  shift
  "$NODE" connect --wait --network "$NET" --peer "$A_ID" "${STUN[@]}" "${B[@]}" \
    >"$ROOT/logs/b-connect-$label.log" 2>&1 &
  B_PID=$!
  NODE_PIDS+=("$B_PID")
  sleep 0.5
}

echo "=== direct ==="
start_responder direct
"$NODE" connect --network "$NET" --peer "$B_ID" --data "meshvia p1 direct" "${STUN[@]}" "${A[@]}" \
  | tee "$ROOT/logs/a-connect-direct.json" | jq -c .
wait "$B_PID"
jq -s -e 'any(.[]; .path == "direct")' "$ROOT/logs/a-connect-direct.json" >/dev/null
jq -s -e 'any(.[]; .path == "direct")' "$ROOT/logs/b-connect-direct.log" >/dev/null
jq -c . "$ROOT/logs/b-connect-direct.log"

echo "=== relay ==="
start_responder relay
"$NODE" connect --no-direct --network "$NET" --peer "$B_ID" --data "meshvia p1 relay" "${STUN[@]}" "${A[@]}" \
  | tee "$ROOT/logs/a-connect-relay.json" | jq -c .
wait "$B_PID"
jq -s -e 'any(.[]; .path == "relayed")' "$ROOT/logs/a-connect-relay.json" >/dev/null
jq -s -e 'any(.[]; .path == "relayed")' "$ROOT/logs/b-connect-relay.log" >/dev/null
sleep 0.2
HEALTH=$(curl -sS http://127.0.0.1:19534/healthz) || {
  echo "relay health request failed" >&2
  exit 1
}
echo "$HEALTH" | tee "$ROOT/logs/relay-health.json" >/dev/null
echo "$HEALTH" | jq -e '.forwarded_packets > 0 and .rejected == 0' >/dev/null || {
  echo "relay health counters failed: $HEALTH" >&2
  exit 1
}

echo "=== noise key rotation ==="
OLD_NOISE=$("$NODE" identity show "${A[@]}" | jq -r .noise_public)
"$NODE" identity rotate-noise --network "$NET" --name "Node A" "${A[@]}" \
  | tee "$ROOT/logs/rotate.json" | jq -e '.published == true' >/dev/null
NEW_NOISE=$("$NODE" identity show "${A[@]}" | jq -r .noise_public)
[[ "$OLD_NOISE" != "$NEW_NOISE" ]] || { echo "noise key did not rotate" >&2; exit 1; }
"$NODE" members --network "$NET" "${B[@]}" | tee "$ROOT/logs/members-after-rotate-b.json" \
  | jq -e --arg noise "$NEW_NOISE" \
      '.members.members[] | select(.device.noise_public == $noise)' >/dev/null
"$NODE" members --network "$NET" "${A[@]}" >"$ROOT/logs/members-after-rotate-a.json"

echo "=== direct after rotation ==="
start_responder rotated
"$NODE" connect --network "$NET" --peer "$B_ID" --data "meshvia p1 rotated" "${STUN[@]}" "${A[@]}" \
  | tee "$ROOT/logs/a-connect-rotated.json" | jq -c .
wait "$B_PID"
jq -s -e 'any(.[]; .path == "direct")' "$ROOT/logs/a-connect-rotated.json" >/dev/null
jq -s -e 'any(.[]; .path == "direct")' "$ROOT/logs/b-connect-rotated.log" >/dev/null

echo "=== active revocation ==="
"$NODE" connect --wait --network "$NET" --peer "$A_ID" --revocation-poll 1 "${STUN[@]}" "${B[@]}" \
  >"$ROOT/logs/b-revocation.log" 2>&1 &
B_PID=$!
NODE_PIDS+=("$B_PID")
sleep 0.5
"$NODE" connect --network "$NET" --peer "$B_ID" --hold 30 --revocation-poll 1 "${STUN[@]}" "${A[@]}" \
  >"$ROOT/logs/a-revocation.log" 2>&1 &
A_PID=$!
NODE_PIDS+=("$A_PID")
for _ in {1..40}; do
  jq -e '.state == "connected"' "$ROOT/a/p1-dogfood-a.status.json" >/dev/null 2>&1 && break
  sleep 0.25
done
"$NODE" revoke --network "$NET" --device "$B_ID" "${A[@]}" \
  | tee "$ROOT/logs/revoke-active.json" \
  | jq -e --arg device "$B_ID" '.revoked == $device' >/dev/null
A_EXIT=0
B_EXIT=0
wait "$A_PID" || A_EXIT=$?
wait "$B_PID" || B_EXIT=$?
[[ "$A_EXIT" -ne 0 && "$B_EXIT" -ne 0 ]] || {
  echo "revoked session did not terminate with an error" >&2
  exit 1
}
jq -e '.state == "failed"' "$ROOT/a/p1-dogfood-a.status.json" >/dev/null
jq -e '.state == "failed"' "$ROOT/b/p1-dogfood-b.status.json" >/dev/null
jq -s -e 'any(.[]; (.error.code? // empty) == 4103)' "$ROOT/logs/a-revocation.log" >/dev/null
jq -s -e 'any(.[]; (.error.code? // empty) == 4103)' "$ROOT/logs/b-revocation.log" >/dev/null
if "$NODE" connect --network "$NET" --peer "$B_ID" "${STUN[@]}" "${A[@]}" \
  >"$ROOT/logs/a-after-revoke.log" 2>&1; then
  echo "connection after revoke unexpectedly succeeded" >&2
  exit 1
fi
echo "active revocation denied the new connection"

jq -n \
  --arg controller_public "$CPUB" \
  --arg network "$NET" \
  --arg device_a "$A_ID" \
  --arg device_b "$B_ID" \
  --arg old_noise "$OLD_NOISE" \
  --arg new_noise "$NEW_NOISE" \
  '{ok:true, controller_public:$controller_public, network:$network, device_a:$device_a, device_b:$device_b, direct:"pass", relay:"pass", rotation:"pass", active_revocation:"pass", revoked_device:$device_b, old_noise:$old_noise, new_noise:$new_noise, note:"two processes on one host; not cross-device or cross-network evidence"}' \
  | tee "$ROOT/logs/summary.json" | jq -c .
