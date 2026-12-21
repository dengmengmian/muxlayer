#!/bin/bash
# MeshVia full-tunnel emergency recovery.
#
# Use this when the desktop app, Controller or Mesh session can no longer
# deliver the explicit "stop exit" action and the machine is left with the
# full-tunnel kill switch. It does not depend on the network.
#
#   meshvia-exit-recover                 recover now (socket, then root one-shot)
#   sudo meshvia-exit-recover --arm 600  arm a 10-minute dead-man timer
#   sudo meshvia-exit-recover --disarm   cancel a pending dead-man timer
#   meshvia-exit-recover --status        show the pending deadline
#
# The dead-man timer is installed as a root LaunchDaemon and runs the same
# one-shot recovery if the test cannot stop the exit by itself.

set -u

HELPER="${MESHVIA_HELPER:-/usr/local/libexec/meshvia/meshvia-utun-helper}"
SOCKET="${MESHVIA_UTUN_SOCKET:-/var/run/meshvia/utun.sock}"
JOURNAL="${MESHVIA_EXIT_JOURNAL:-/Library/Application Support/MeshVia/exit-state.json}"
DEADLINE_FILE="${MESHVIA_EXIT_DEADLINE:-/var/run/meshvia/exit-deadman.deadline}"
DEADMAN_LABEL="com.meshvia.exit-deadman"

MODE="auto"
ARM_SECONDS=""
case "${1:-}" in
  "") ;;
  --root-one-shot) MODE="root-one-shot" ;;
  --arm) MODE="arm"; ARM_SECONDS="${2:-}" ;;
  --disarm) MODE="disarm" ;;
  --status) MODE="status" ;;
  --help|-h)
    sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
  *)
    echo "unknown argument: $1" >&2
    echo "usage: meshvia-exit-recover [--arm SECONDS|--disarm|--status|--root-one-shot]" >&2
    exit 2
    ;;
esac

need_root() {
  if [ "$(id -u)" -ne 0 ]; then
    echo "$1 requires root; use sudo" >&2
    exit 1
  fi
}

case "$MODE" in
  arm)
    need_root "--arm"
    case "$ARM_SECONDS" in
      ''|*[!0-9]*)
        echo "--arm needs an integer number of seconds" >&2
        exit 2
        ;;
    esac
    if [ "$ARM_SECONDS" -lt 30 ] || [ "$ARM_SECONDS" -gt 86400 ]; then
      echo "--arm must be between 30 and 86400 seconds" >&2
      exit 2
    fi
    if ! launchctl print "system/$DEADMAN_LABEL" >/dev/null 2>&1; then
      echo "dead-man daemon $DEADMAN_LABEL is not installed" >&2
      exit 1
    fi
    mkdir -p "$(dirname "$DEADLINE_FILE")"
    now=$(date +%s)
    deadline=$((now + ARM_SECONDS))
    printf '%s\n' "$deadline" >"$DEADLINE_FILE"
    chmod 600 "$DEADLINE_FILE"
    chown root:wheel "$DEADLINE_FILE" 2>/dev/null || true
    launchctl kickstart -k "system/$DEADMAN_LABEL"
    echo "armed dead-man: $(date -u -r "$deadline" '+%Y-%m-%dT%H:%M:%SZ') (${ARM_SECONDS}s)"
    exit 0
    ;;
  disarm)
    need_root "--disarm"
    rm -f "$DEADLINE_FILE"
    launchctl kill SIGTERM "system/$DEADMAN_LABEL" 2>/dev/null || true
    echo "dead-man disarmed"
    exit 0
    ;;
  status)
    now=$(date +%s)
    if [ -e "$DEADLINE_FILE" ]; then
      if deadline=$(cat "$DEADLINE_FILE" 2>/dev/null); then
        echo "deadline=$deadline now=$now remaining=$((deadline - now))s"
      else
        echo "dead-man armed (deadline is root-only; run sudo $0 --status)"
      fi
    else
      echo "no armed dead-man"
    fi
    exit 0
    ;;
esac

echo "MeshVia exit emergency recovery"
echo "  helper: $HELPER"
echo "  socket: $SOCKET"
echo "  journal: $JOURNAL"

recovered=0

if [ "$MODE" != "root-one-shot" ] && [ -S "$SOCKET" ]; then
  reply=$(python3 - "$SOCKET" <<'PY'
import json
import socket
import sys

path = sys.argv[1]
try:
    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(5)
    client.connect(path)
    client.sendall(b'{"op":"exit_deactivate","activation_id":null,"mode":"stop"}\n')
    data = b""
    while b"\n" not in data:
        chunk = client.recv(4096)
        if not chunk:
            break
        data += chunk
    print(data.decode("utf-8", "replace").strip())
except Exception as error:
    print(json.dumps({"ok": False, "error": str(error)}))
PY
)
  echo "  helper reply: $reply"
  case "$reply" in
    *'"ok":true'*) recovered=1 ;;
  esac
else
  if [ "$MODE" != "root-one-shot" ]; then
    echo "  helper socket is not present"
  fi
fi

if [ "$recovered" -eq 0 ]; then
  need_root "the one-shot recovery path"
  "$HELPER" --emergency-stop-exit --exit-journal "$JOURNAL" || exit 1
fi

echo
echo "default route:"
route -n get default 2>&1 | sed -n '1,8p'
echo
echo "DNS (first resolvers):"
scutil --dns 2>/dev/null | sed -n '1,12p'
echo
if ping -c 1 -t 3 223.5.5.5 >/dev/null 2>&1; then
  echo "connectivity probe: OK"
else
  echo "connectivity probe: still down; check Wi-Fi/LAN or another VPN"
fi
