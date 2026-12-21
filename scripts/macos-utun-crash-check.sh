#!/bin/bash
# Gate C helper: prove that an abnormal dev-host exit destroys the utun and
# that the next start clears the stale state file. Must run as root (sudo).
#
# Usage: sudo scripts/macos-utun-crash-check.sh [path-to-meshvia-dev-host]
set -u

if [ "$(id -u)" -ne 0 ]; then
  echo "must run as root: sudo $0" >&2
  exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
BIN="${1:-$SCRIPT_DIR/../target/debug/meshvia-dev-host}"
if [ ! -x "$BIN" ]; then
  echo "missing binary: $BIN (run cargo build -p meshvia-dev-host)" >&2
  exit 2
fi

CAPTURE="/tmp/meshvia-utun-crash-check.pcap"
OUT="/tmp/meshvia-utun-crash-check.log"
rm -f "$CAPTURE" "$OUT"

echo "=== crash-after-start ==="
"$BIN" --backend utun --crash-after-start >"$OUT" 2>&1
CRASH_EXIT=$?
cat "$OUT"
echo "crash_exit=$CRASH_EXIT"

IFACE=$(sed -n 's/^utun=//p' "$OUT" | head -1)
STATE=$(sed -n 's/^state=//p' "$OUT" | head -1)
if [ -z "$IFACE" ] || [ -z "$STATE" ]; then
  echo "RESULT=FAIL reason=missing-utun-or-state-output"
  exit 1
fi

# The kernel removes the utun when the aborted process's fd closes; allow a
# short bounded settle window before declaring a leak.
for _ in $(seq 1 40); do
  ifconfig "$IFACE" >/dev/null 2>&1 || break
  sleep 0.05
done
if ifconfig "$IFACE" >/dev/null 2>&1; then
  echo "RESULT=FAIL reason=interface-survived-abort iface=$IFACE"
  exit 1
fi
echo "interface_after_abort=absent ($IFACE)"
if [ -f "$STATE" ]; then
  echo "state_after_abort=present ($STATE)"
else
  echo "state_after_abort=absent ($STATE)"
fi

echo "=== normal once (must clear stale state and pass) ==="
"$BIN" --backend utun --once --capture "$CAPTURE"
ONCE_EXIT=$?
echo "once_exit=$ONCE_EXIT"

if [ -f "$STATE" ]; then
  echo "RESULT=FAIL reason=state-survived-once"
  exit 1
fi
if [ "$ONCE_EXIT" -ne 0 ]; then
  echo "RESULT=FAIL reason=once-failed"
  exit 1
fi
echo "RESULT=PASS"
