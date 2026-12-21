#!/bin/bash
# Read-only macOS state audit for the P1-C Exit Node closure.
#
# Usage:
#   ./scripts/exit-node-macos-state-audit.sh before
#   ./scripts/exit-node-macos-state-audit.sh after
#   ./scripts/exit-node-macos-state-audit.sh compare
#
# `before`/`after` capture independent snapshots. `compare` diffs them and
# never changes system state. The script does not use sudo; privileged fields
# that cannot be read are recorded as BLOCKED instead of guessed.
set -euo pipefail
# Snapshots contain local network addresses and session metadata.
umask 077

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
EVIDENCE="${EVIDENCE:-$ROOT/docs/roadmap/exit-node-macos-final-closure-evidence/system-audit}"
LABEL="${1:-before}"
PLIST="/Library/LaunchDaemons/com.meshvia.utun-helper.plist"
HELPER="/usr/local/libexec/meshvia/meshvia-utun-helper"
APP="${APP:-$ROOT/apps/client/src-tauri/target/release/bundle/macos/MeshVia.app}"
SOCKET="${MESHVIA_UTUN_SOCKET:-/var/run/meshvia/utun.sock}"

mkdir -p "$EVIDENCE"

if [ "$LABEL" = "compare" ]; then
  BEFORE="$EVIDENCE/before"
  AFTER="$EVIDENCE/after"
  [ -d "$BEFORE" ] && [ -d "$AFTER" ] || {
    echo "capture before/after first" >&2
    exit 1
  }
  {
    echo "# P1-C system audit comparison"
    echo
    for file in forwarding routes routes6 dns proxy utun processes listeners launchd pf-diagnostics exit-events session-diag deadman; do
      [ -f "$BEFORE/$file.txt" ] || continue
      echo "## $file"
      if diff -u "$BEFORE/$file.txt" "$AFTER/$file.txt" >/tmp/meshvia-audit-diff.$$ 2>&1; then
        echo "no change"
      else
        cat /tmp/meshvia-audit-diff.$$
      fi
      rm -f /tmp/meshvia-audit-diff.$$
      echo
    done
  } >"$EVIDENCE/comparison.md"
  echo "wrote $EVIDENCE/comparison.md"
  exit 0
fi

OUT="$EVIDENCE/$LABEL"
mkdir -p "$OUT"
STAMP=$(date -u +%FT%TZ)
printf 'captured_at=%s\n' "$STAMP" >"$OUT/captured-at.txt"

{
  sw_vers
  uname -a
} >"$OUT/os.txt" 2>&1

{
  echo "ipv4=$(sysctl -n net.inet.ip.forwarding 2>&1)"
  echo "ipv6=$(sysctl -n net.inet6.ip6.forwarding 2>&1)"
} >"$OUT/forwarding.txt" 2>&1

{
  route -n get default 2>&1 || true
  echo
  route -n get -ifscope utun0 2>&1 || true
} >"$OUT/default-route.txt" 2>&1

netstat -rn -f inet >"$OUT/routes.txt" 2>&1 || true
netstat -rn -f inet6 >"$OUT/routes6.txt" 2>&1 || true
scutil --dns >"$OUT/dns.txt" 2>&1 || true
scutil --proxy >"$OUT/proxy.txt" 2>&1 || true
# Preserve the cause before an explicit stop removes routes/PF state. These
# local reads work without the Controller, internet or a running Desktop.
for entry in \
  "exit-events:/var/log/meshvia-exit-events.log" \
  "session-diag:$HOME/Library/Application Support/MeshVia/desktop/session-diag.log"; do
  name="${entry%%:*}"
  path="${entry#*:}"
  if [ -r "$path" ]; then
    tail -n 300 "$path" >"$OUT/$name.txt"
  else
    printf 'BLOCKED: cannot read %s\n' "$path" >"$OUT/$name.txt"
  fi
done
{
  echo "== exit-deadman deadline =="
  deadline=/var/run/meshvia/exit-deadman.deadline
  if [ -r "$deadline" ]; then
    cat "$deadline"
    date -u +%FT%TZ
  elif [ -e "$deadline" ]; then
    echo "BLOCKED: deadline is root-only"
  else
    echo "no armed dead-man"
  fi
  launchctl print system/com.meshvia.exit-deadman 2>&1 || echo "BLOCKED: cannot inspect dead-man service"
  if [ -r /var/log/meshvia-exit-deadman.log ]; then
    tail -n 80 /var/log/meshvia-exit-deadman.log
  else
    echo "BLOCKED: cannot read dead-man log"
  fi
} >"$OUT/deadman.txt" 2>&1
ifconfig -a >"$OUT/ifconfig.txt" 2>&1 || true
ifconfig -l | tr ' ' '\n' | grep -E '^utun' >"$OUT/utun.txt" 2>&1 || true
ps aux | grep -Ei 'meshvia|utun-helper|exit-harness|p1-node' | grep -v grep \
  >"$OUT/processes.txt" 2>&1 || true
lsof -nP -iTCP -sTCP:LISTEN 2>/dev/null | grep -Ei 'meshvia|utun' \
  >"$OUT/listeners.txt" 2>&1 || true

{
  echo "== plist =="
  if [ -r "$PLIST" ]; then
    cat "$PLIST"
    echo
    shasum -a 256 "$PLIST"
  else
    echo "BLOCKED: cannot read $PLIST"
  fi
  echo "== helper =="
  if [ -f "$HELPER" ]; then
    shasum -a 256 "$HELPER"
    codesign -dv --verbose=4 "$HELPER" 2>&1 || true
    "$HELPER" --version 2>&1 || true
  else
    echo "helper not installed at $HELPER"
  fi
  echo "== app =="
  if [ -d "$APP" ]; then
    /usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' \
      "$APP/Contents/Info.plist" 2>&1 || true
    codesign -dv --verbose=4 "$APP" 2>&1 | head -20 || true
    find "$APP/Contents/MacOS" -type f -maxdepth 1 -exec shasum -a 256 {} \; \
      2>/dev/null || true
  else
    echo "app not found at $APP"
  fi
  echo "== launchd =="
  launchctl print "system/com.meshvia.utun-helper" 2>&1 || \
    echo "BLOCKED: launchctl print requires privileges"
} >"$OUT/identity.txt" 2>&1

{
  echo "== helper diagnostics =="
  if [ -S "$SOCKET" ]; then
    python3 -I - "$SOCKET" <<'PY' 2>&1 || true
import json, socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(5)
s.connect(sys.argv[1])
s.sendall(b'{"op":"exit_diagnostics"}\n')
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk:
        break
    buf += chunk
print(buf.decode(errors="replace"))
PY
  else
    echo "socket $SOCKET not present"
  fi
  echo "== pfctl (non-interactive sudo only) =="
  if sudo -n /sbin/pfctl -s info >/dev/null 2>&1; then
    sudo -n /sbin/pfctl -s info
    sudo -n /sbin/pfctl -a com.apple/250.meshvia-exit -s rules
    sudo -n /sbin/pfctl -a com.apple/250.meshvia-exit -s nat
    sudo -n /sbin/pfctl -a com.apple/250.meshvia-exit -s state
  else
    echo "BLOCKED: pfctl requires root and no non-interactive sudo is available"
  fi
} >"$OUT/pf-diagnostics.txt" 2>&1

echo "captured $LABEL at $STAMP -> $OUT"
