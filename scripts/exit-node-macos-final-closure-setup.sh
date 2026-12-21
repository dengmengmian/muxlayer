#!/bin/bash
# Root-only setup/rollback for the P1-C Final Closure real-device run.
#
# This script is invoked through an explicit macOS administrator authorization
# dialog. It never runs from the E2E itself.
#
#   sudo ./scripts/exit-node-macos-final-closure-setup.sh <user> <uid> <gid>
#   sudo ./scripts/exit-node-macos-final-closure-setup.sh --rollback
#
# It backs up the currently installed Helper/plist, installs the frozen
# Release candidate, and starts the isolated consumer-side Helper. It does not
# touch the default route, DNS, other VPNs or PF rules outside the MeshVia
# anchor.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PUBKEY="164ea70c076bcccefbfc463c8282ca0430c12b0f758da469f0fc8f6921b78ae3"
RELEASE_HELPER="$ROOT/target/release/meshvia-utun-helper"
BACKUP="$ROOT/target/p1c-rollback"
PLIST="/Library/LaunchDaemons/com.meshvia.utun-helper.plist"
INSTALLED_HELPER="/usr/local/libexec/meshvia/meshvia-utun-helper"
CLIENT_LABEL="com.meshvia.utun-helper-client"
CLIENT_SOCKET="/var/run/meshvia/utun-client.sock"
CLIENT_STATE="/var/run/meshvia/client-utun-state.json"
CLIENT_JOURNAL="/var/run/meshvia/client-exit-state.json"
CLIENT_LOG="/var/log/meshvia-client-exit.log"
LOG="/tmp/meshvia-p1c-setup.log"

if [ "${EUID}" -ne 0 ]; then
  echo "this script must run as root" >&2
  exit 1
fi

log() { printf '%s\n' "$*" | tee -a "$LOG"; }

stop_client_helper() {
  launchctl bootout "system/${CLIENT_LABEL}" 2>/dev/null || true
  launchctl bootout "${CLIENT_LABEL}" 2>/dev/null || true
  launchctl remove "${CLIENT_LABEL}" 2>/dev/null || true
  rm -f "$CLIENT_SOCKET" "$CLIENT_STATE" "$CLIENT_JOURNAL"
}

if [ "${1:-}" = "--rollback" ]; then
  log "rollback requested"
  stop_client_helper
  if [ ! -f "$BACKUP/meshvia-utun-helper" ] || [ ! -f "$BACKUP/com.meshvia.utun-helper.plist" ]; then
    log "BLOCKED: no backup at $BACKUP"
    exit 1
  fi
  install -m 0755 -o root -g wheel "$BACKUP/meshvia-utun-helper" "$INSTALLED_HELPER"
  install -m 0644 -o root -g wheel "$BACKUP/com.meshvia.utun-helper.plist" "$PLIST"
  launchctl bootout "system/com.meshvia.utun-helper" 2>/dev/null || true
  launchctl bootstrap system "$PLIST"
  launchctl kickstart -k "system/com.meshvia.utun-helper"
  log "restored helper: $(shasum -a 256 "$INSTALLED_HELPER")"
  log "restored plist:  $(shasum -a 256 "$PLIST")"
  exit 0
fi

USER_NAME="${1:-}"
USER_UID="${2:-}"
USER_GID="${3:-}"
if [ -z "$USER_NAME" ] || [ -z "$USER_UID" ] || [ -z "$USER_GID" ]; then
  echo "usage: sudo $0 <user> <uid> <gid>" >&2
  exit 1
fi
if ! [[ "$USER_UID" =~ ^[0-9]+$ && "$USER_GID" =~ ^[0-9]+$ ]]; then
  echo "uid/gid must be numeric" >&2
  exit 1
fi
if [ ! -x "$RELEASE_HELPER" ]; then
  echo "release helper missing: $RELEASE_HELPER" >&2
  exit 1
fi

mkdir -p "$BACKUP"
if [ -f "$INSTALLED_HELPER" ] && [ ! -f "$BACKUP/meshvia-utun-helper" ]; then
  cp -p "$INSTALLED_HELPER" "$BACKUP/meshvia-utun-helper"
fi
if [ -f "$PLIST" ] && [ ! -f "$BACKUP/com.meshvia.utun-helper.plist" ]; then
  cp -p "$PLIST" "$BACKUP/com.meshvia.utun-helper.plist"
fi
chmod 0700 "$BACKUP"
{
  echo "backup_at=$(date -u +%FT%TZ)"
  [ -f "$BACKUP/meshvia-utun-helper" ] && shasum -a 256 "$BACKUP/meshvia-utun-helper"
  [ -f "$BACKUP/com.meshvia.utun-helper.plist" ] && shasum -a 256 "$BACKUP/com.meshvia.utun-helper.plist"
  shasum -a 256 "$RELEASE_HELPER"
} >"$BACKUP/SHA256SUMS" 2>&1
chmod 0644 "$BACKUP/SHA256SUMS"

log "backup: $(cat "$BACKUP/SHA256SUMS")"
log "installing release helper $RELEASE_HELPER with controller anchor $PUBKEY"
SUDO_USER="$USER_NAME" "$ROOT/scripts/install-macos-helper.sh" "$RELEASE_HELPER" \
  --controller-pubkey "$PUBKEY" | tee -a "$LOG"

stop_client_helper
log "starting isolated consumer helper as uid=$USER_UID gid=$USER_GID"
launchctl submit -l "$CLIENT_LABEL" -- "$RELEASE_HELPER" \
  --socket "$CLIENT_SOCKET" --uid "$USER_UID" --gid "$USER_GID" \
  --state "$CLIENT_STATE" --exit-journal "$CLIENT_JOURNAL" \
  --exit-log "$CLIENT_LOG" --controller-pubkey "$PUBKEY"
for _ in $(seq 1 100); do
  if [ -S "$CLIENT_SOCKET" ]; then break; fi
  sleep 0.1
done
if [ ! -S "$CLIENT_SOCKET" ]; then
  log "BLOCKED: consumer helper did not create $CLIENT_SOCKET; see $CLIENT_LOG"
  exit 1
fi
log "consumer helper socket: $(stat -f '%Su:%Sg %Sp' "$CLIENT_SOCKET")"
log "installed helper: $(shasum -a 256 "$INSTALLED_HELPER")"
log "installed helper identity: $("$INSTALLED_HELPER" --version | tr -d '\n')"
log "rollback: sudo $0 --rollback"
