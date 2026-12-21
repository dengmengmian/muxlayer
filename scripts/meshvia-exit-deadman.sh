#!/bin/bash
# MeshVia full-tunnel dead-man timer.
#
# Installed as a root LaunchDaemon. It is a no-op unless a deadline file was
# written by `meshvia-exit-recover --arm SECONDS`. At the deadline it runs the
# same local emergency recovery as the manual command. This is a test safety
# mechanism; the production default remains fail-closed until an explicit stop.

set -u

DEADLINE_FILE="${MESHVIA_EXIT_DEADLINE:-/var/run/meshvia/exit-deadman.deadline}"
RECOVERY="${MESHVIA_EXIT_RECOVERY:-/usr/local/bin/meshvia-exit-recover}"
LOG="${MESHVIA_EXIT_DEADMAN_LOG:-/var/log/meshvia-exit-deadman.log}"

if [ "$(id -u)" -ne 0 ]; then
  echo "meshvia-exit-deadman must run as root" >&2
  exit 1
fi

deadline=$(cat "$DEADLINE_FILE" 2>/dev/null) || exit 0
case "$deadline" in
  ''|*[!0-9]*) exit 0 ;;
esac

now=$(date +%s)
if [ "$now" -lt "$deadline" ]; then
  sleep $((deadline - now))
fi

# A disarm or re-arm may have changed the file while we slept. Only the exact
# deadline that started this process may trigger a restore.
current=$(cat "$DEADLINE_FILE" 2>/dev/null) || exit 0
if [ "$current" != "$deadline" ]; then
  exit 0
fi

echo "$(date -u +%FT%TZ) deadline=$deadline reached; restoring" >>"$LOG"
"$RECOVERY" --root-one-shot >>"$LOG" 2>&1
status=$?
rm -f "$DEADLINE_FILE"
echo "$(date -u +%FT%TZ) recovery exit=$status" >>"$LOG"
exit "$status"
