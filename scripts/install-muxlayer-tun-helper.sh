#!/bin/bash
# Install the MuxLayer native TUN helper and its independent recovery watchdog
# as root LaunchDaemons (manual step). The helper only creates the utun
# interface and installs journaled routes / session-scoped temporary DNS for a
# signed MuxLayer client of one configured user. It requires explicit
# administrator approval; run only during an authorized test window and never
# on a machine whose network you must not touch.
#
# Trust root is fixed in the helper binary itself:
#   Team ID    2X563CM9Y5
#   identifier com.mengmian.agentgate.tun-helper (helper/watchdog)
#   identifier com.mengmian.agentgate (client)
# This installer verifies the helper binary against the same fixed identity and
# refuses unsigned, ad-hoc, wrong-team, wrong-identifier or non-hardened
# binaries. It never accepts a client-supplied signing requirement.
#
# Usage:
#   sudo ./scripts/install-muxlayer-tun-helper.sh <path-to-muxlayer-tun-helper> --user <desktop-user> [--window-seconds N]
#   sudo ./scripts/install-muxlayer-tun-helper.sh --uninstall
set -euo pipefail
export PATH="/usr/bin:/bin:/usr/sbin:/sbin"
unset DYLD_INSERT_LIBRARIES DYLD_LIBRARY_PATH DYLD_FRAMEWORK_PATH 2>/dev/null || true

LABEL="com.mengmian.agentgate.tun-helper"
WATCHDOG_LABEL="com.mengmian.agentgate.tun-watchdog"
PLIST="/Library/LaunchDaemons/${LABEL}.plist"
WATCHDOG_PLIST="/Library/LaunchDaemons/${WATCHDOG_LABEL}.plist"
INSTALL_DIR="/usr/local/libexec/muxlayer"
BINARY="${INSTALL_DIR}/muxlayer-tun-helper"
SOCKET="/var/run/muxlayer/tun.sock"
JOURNAL="/Library/Application Support/MuxLayer/native-tun-journal.json"
LOG="/var/log/muxlayer-tun-helper.log"
TEAM_ID="2X563CM9Y5"
HELPER_IDENTIFIER="com.mengmian.agentgate.tun-helper"
HELPER_REQUIREMENT="anchor apple generic and identifier \"${HELPER_IDENTIFIER}\" and certificate leaf[subject.OU] = \"${TEAM_ID}\""

if [[ "${EUID}" -ne 0 ]]; then
  echo "this script must run as root: sudo $0 $*" >&2
  exit 1
fi

export LC_ALL=C
HEARTBEAT="${JOURNAL%.json}.watchdog-heartbeat"

fail() { echo "MuxLayer installer: $*" >&2; exit 1; }

# Both the on-disk executable and launchd's real processes must satisfy the
# fixed signing requirement. A pathname or a leftover socket is not identity.
signed_cdhash() {
  local subject="$1" info hash
  if [[ "$subject" == +* ]]; then
    # macOS does not accept a custom -R requirement for a running PID.
    # Bind the dynamic signature to the strictly verified file below.
    codesign --verify "$subject" || fail "invalid running signature: $subject"
  else
    codesign --verify --strict --verbose=2 -R "=${HELPER_REQUIREMENT}" "$subject" >/dev/null 2>&1 ||
      fail "untrusted helper signature: $subject"
  fi
  info="$(codesign -d --verbose=4 "$subject" 2>&1)" || fail "cannot inspect signature: $subject"
  grep -Fxq "Identifier=$HELPER_IDENTIFIER" <<<"$info" || fail "wrong helper identifier"
  grep -Fxq "TeamIdentifier=$TEAM_ID" <<<"$info" || fail "wrong helper Team ID"
  grep -Fq '(runtime)' <<<"$info" || fail "Hardened Runtime is required"
  if [[ "$subject" == +* ]]; then
    grep -Fxq "Executable=$BINARY" <<<"$info" || fail "unexpected executable for $subject"
  fi
  hash="$(awk -F= '/^CDHash=/ {print $2}' <<<"$info")"
  [[ "$hash" =~ ^[[:xdigit:]]{40}$ ]] || fail "missing or invalid CDHash"
  echo "$hash"
}

# Only launchd's explicit service-not-found response means absent.
job_pid() {
  local label="$1" info pid rc
  if info="$(launchctl print "system/$label" 2>&1)"; then
    [[ "$(awk '/^[[:space:]]*path = / {print $3; exit}' <<<"$info")" == "/Library/LaunchDaemons/$label.plist" ]] ||
      fail "unexpected plist for $label"
    [[ "$(awk '/^[[:space:]]*program = / {print $3; exit}' <<<"$info")" == "$BINARY" ]] ||
      fail "unexpected program for $label"
    pid="$(awk '/^[[:space:]]*pid = / {print $3; exit}' <<<"$info")"
    [[ "$pid" =~ ^[1-9][0-9]*$ ]] || fail "no verifiable PID for $label"
    echo "$pid"
  else
    rc=$?
    [[ "$rc" == 113 && "$info" == *"Could not find service \"$label\" in domain for system"* ]] ||
      fail "cannot determine launchd state for $label (status $rc)"
    echo 0
  fi
}

verify_process() {
  local label="$1" pid="$2" expected="$3" actual inode
  [[ "$pid" != 0 && "$(ps -p "$pid" -o uid= | tr -d '[:space:]')" == 0 ]] ||
    fail "$label is not running as root"
  actual="$(signed_cdhash "+$pid")"
  inode="$(stat -f '%i' "$BINARY")"
  lsof -nP -a -p "$pid" -d txt -Fi -- "$BINARY" | grep -Fxq "i$inode" ||
    fail "running $label is mapped to a different executable"
  [[ "$actual" == "$expected" && "$(job_pid "$label")" == "$pid" ]] ||
    fail "running $label does not match the installed binary"
}

verify_listener() {
  lsof -nP -a -p "$1" -U -Fn |
    awk -v path="$SOCKET" '$0=="n"path || $0=="n/private"path {found=1} END {exit !found}' ||
    fail "cannot establish helper socket ownership"
}

# Inspect metadata without following links. A helper normally owns the
# journal lock for its lifetime. Once stopped, even that lock must be free.
require_idle() {
  python3 -I -B - "$JOURNAL" "$BINARY" "$PLIST" "$WATCHDOG_PLIST" "$SOCKET" "$LOG" "$1" "$2" <<'PY'
import fcntl, json, os, pathlib, plistlib, stat, subprocess, sys
journal, binary, helper, watchdog, sock, log = map(pathlib.Path, sys.argv[1:7])
helper_pid, watchdog_pid = sys.argv[7:9]
def inspect(path, kind=stat.S_ISREG):
    try:
        meta = path.lstat()
    except FileNotFoundError:
        return False
    if (not kind(meta.st_mode) or meta.st_uid != os.geteuid() or meta.st_mode & 0o022
            or (kind == stat.S_ISREG and meta.st_nlink != 1)):
        sys.exit(f"unsafe installer path: {path}")
    return True
for directory in (journal.parent, binary.parent, sock.parent, helper.parent):
    inspect(directory, stat.S_ISDIR)
if inspect(journal):
    sys.exit("pending native TUN journal; recover before changing services")
health = journal.with_suffix(".watchdog-health.json")
if inspect(health) and json.loads(health.read_bytes())["state"] != "recovered":
    sys.exit("watchdog recovery unresolved; keeping installed services")
inspect(journal.with_suffix(".watchdog-heartbeat"))
inspect(log)
installed = inspect(binary)
for path, pid in ((helper, helper_pid), (watchdog, watchdog_pid)):
    if inspect(path):
        data = plistlib.loads(path.read_bytes())
        args = data["ProgramArguments"]
        if (data["Label"] != path.stem or args[0] != str(binary)
                or ("--watchdog" in args) != (path == watchdog)
                or args[args.index("--journal") + 1] != str(journal)
                or (path == helper and args[args.index("--socket") + 1] != str(sock))):
            sys.exit(f"unrecognized launch daemon: {path}")
    elif pid != "0":
        sys.exit(f"missing launch daemon: {path}")
    if pid != "0" and not installed:
        sys.exit("missing running helper executable")
try:
    if not stat.S_ISSOCK(sock.lstat().st_mode):
        sys.exit("unsafe helper socket path")
except FileNotFoundError:
    pass
lock = journal.with_suffix(".lock")
if inspect(lock):
    with lock.open("rb") as stream:
        try:
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            if helper_pid == "0":
                sys.exit("recovery still owns the journal lock")
            owner = subprocess.run(["lsof", "-nP", "-a", "-p", helper_pid, "-Fi", "--", str(lock)],
                                   capture_output=True, text=True, timeout=5)
            if owner.returncode or f"i{os.fstat(stream.fileno()).st_ino}" not in owner.stdout.splitlines():
                sys.exit("journal lock is not open in the registered helper")
PY
}

stop_job() {
  local label="$1" pid="$2" rc
  [[ "$pid" != 0 ]] || return 0
  [[ "$(job_pid "$label")" == "$pid" ]] || fail "$label changed during preflight"
  launchctl bootout "system/$label"
  for _ in {1..50}; do
    if ps -p "$pid" -o pid= >/dev/null; then
      sleep 0.1
    else
      rc=$?
      [[ "$rc" == 1 ]] || fail "cannot confirm $label termination"
      [[ "$(job_pid "$label")" == 0 ]] || fail "$label is still registered"
      return 0
    fi
  done
  fail "$label did not stop; keeping the recovery binary"
}

stop_existing() {
  local helper watchdog hash
  helper="$(job_pid "$LABEL")"
  watchdog="$(job_pid "$WATCHDOG_LABEL")"
  require_idle "$helper" "$watchdog"
  if [[ -f "$BINARY" ]]; then
    hash="$(signed_cdhash "$BINARY")"
    if [[ "$helper" != 0 ]]; then verify_process "$LABEL" "$helper" "$hash"; fi
    if [[ "$watchdog" != 0 ]]; then verify_process "$WATCHDOG_LABEL" "$watchdog" "$hash"; fi
  fi
  if [[ -S "$SOCKET" ]]; then
    [[ "$helper" != 0 ]] || fail "unmanaged helper socket"
    verify_listener "$helper"
  fi
  require_idle "$helper" "$watchdog"
  stop_job "$LABEL" "$helper"
  require_idle 0 "$watchdog"
  stop_job "$WATCHDOG_LABEL" "$watchdog"
  require_idle 0 0
}

if [[ "${1:-}" == "--uninstall" ]]; then
  [[ $# == 1 ]] || fail "unexpected uninstall arguments"
  stop_existing
  rm -f "$WATCHDOG_PLIST" "$PLIST" "$BINARY" "$SOCKET"
  echo "MuxLayer native TUN helper and watchdog removed."
  exit 0
fi

SOURCE="${1:-}"
if [[ -z "${SOURCE}" || ! -f "${SOURCE}" ]]; then
  echo "usage: sudo $0 <path-to-muxlayer-tun-helper> --user <desktop-user>" >&2
  exit 1
fi
[[ "$SOURCE" == /* ]] || SOURCE="$PWD/$SOURCE"
shift
TARGET_USER=""
WINDOW_SECONDS=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --user) TARGET_USER="${2:-}"; shift 2 ;;
    --window-seconds) WINDOW_SECONDS="${2:-}"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
if ! [[ "${WINDOW_SECONDS}" =~ ^[0-9]+$ ]]; then
  echo "--window-seconds must be a non-negative integer" >&2
  exit 2
fi
WATCHDOG_DEADLINE_ARGS=""
DEADLINE_EPOCH="-"
if [[ "${WINDOW_SECONDS}" -gt 0 ]]; then
  if [[ "${WINDOW_SECONDS}" -lt 60 || "${WINDOW_SECONDS}" -gt 7200 ]]; then
    echo "--window-seconds must be 0 (none) or 60..7200" >&2
    exit 2
  fi
  DEADLINE_EPOCH=$(( $(date +%s) + WINDOW_SECONDS ))
  WATCHDOG_DEADLINE_ARGS="<string>--deadline-epoch</string><string>${DEADLINE_EPOCH}</string>"
fi
if [[ -z "${TARGET_USER}" || "${TARGET_USER}" == "root" ]]; then
  echo "--user must name the non-root desktop user" >&2
  exit 2
fi
TARGET_UID="$(id -u "${TARGET_USER}")"
TARGET_GID="$(id -g "${TARGET_USER}")"
if [[ "${TARGET_UID}" -eq 0 || "${TARGET_GID}" -eq 0 ]]; then
  echo "refusing target uid/gid 0 for the helper socket" >&2
  exit 2
fi

if [[ -L "${SOURCE}" ]]; then
  echo "refusing a symlink as helper source binary: ${SOURCE}" >&2
  exit 1
fi
if ! file "${SOURCE}" | grep -q "Mach-O"; then
  echo "helper is not a Mach-O binary: ${SOURCE}" >&2
  exit 1
fi
SOURCE_CDHASH="$(signed_cdhash "$SOURCE")"
SOURCE_SHA="$(shasum -a 256 "$SOURCE" | awk '{print $1}')"
[[ "$SOURCE_SHA" =~ ^[[:xdigit:]]{64}$ ]] || fail "missing source SHA-256"
verify_copy() {
  [[ "$(shasum -a 256 "$1" | awk '{print $1}')" == "$SOURCE_SHA" &&
     "$(signed_cdhash "$1")" == "$SOURCE_CDHASH" ]] || fail "installed helper differs from source"
}

stop_existing
install -d -m 0755 -o root -g wheel "${INSTALL_DIR}"
# Existing RunAtLoad plists may still refer to BINARY. Never publish an
# unverified copy there, even briefly, or destroy the recovery tool on error.
STAGE="$(mktemp -d "$INSTALL_DIR/.helper.XXXXXXXX")"
trap 'rm -f "$STAGE/muxlayer-tun-helper"; rmdir "$STAGE"' EXIT
install -m 0755 -o root -g wheel "$SOURCE" "$STAGE/muxlayer-tun-helper"
verify_copy "$STAGE/muxlayer-tun-helper"
require_idle 0 0
mv -f "$STAGE/muxlayer-tun-helper" "$BINARY"
verify_copy "$BINARY"
install -d -m 0755 -o root -g wheel /var/run/muxlayer
install -d -m 0700 -o root -g wheel "/Library/Application Support/MuxLayer"

cat > "${PLIST}" <<PLIST_EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>${LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${BINARY}</string>
    <string>--socket</string>
    <string>${SOCKET}</string>
    <string>--uid</string>
    <string>${TARGET_UID}</string>
    <string>--gid</string>
    <string>${TARGET_GID}</string>
    <string>--journal</string>
    <string>${JOURNAL}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>StandardOutPath</key>
  <string>${LOG}</string>
  <key>StandardErrorPath</key>
  <string>${LOG}</string>
</dict>
</plist>
PLIST_EOF

cat > "${WATCHDOG_PLIST}" <<PLIST_EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>${WATCHDOG_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${BINARY}</string>
    <string>--watchdog</string>
    <string>--journal</string>
    <string>${JOURNAL}</string>
    <string>--interval</string>
    <string>2</string>
    ${WATCHDOG_DEADLINE_ARGS}
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ProcessType</key>
  <string>Background</string>
  <key>StandardOutPath</key>
  <string>${LOG}</string>
  <key>StandardErrorPath</key>
  <string>${LOG}</string>
</dict>
</plist>
PLIST_EOF
chmod 0644 "${PLIST}" "${WATCHDOG_PLIST}"
chown root:wheel "${PLIST}" "${WATCHDOG_PLIST}"
plutil -lint "${PLIST}" >/dev/null
plutil -lint "${WATCHDOG_PLIST}" >/dev/null
verify_copy "$BINARY"
require_idle 0 0

check_heartbeat() {
  python3 -I -B - "$HEARTBEAT" "$WATCHDOG_PID" "$START_MS" "${DEADLINE_EPOCH:--}" <<'PY'
import os, pathlib, stat, sys, time
path = pathlib.Path(sys.argv[1])
pid, started, deadline = sys.argv[2:]
end = time.monotonic() + 5
while time.monotonic() < end:
    try:
        meta = path.lstat()
        if not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid() or stat.S_IMODE(meta.st_mode) != 0o600:
            sys.exit("unsafe watchdog heartbeat")
        owner, updated, limit = path.read_text().split()
        now = time.time_ns() // 1_000_000
        if int(updated) >= int(started):
            if (owner == pid and deadline == limit and 0 <= now - int(updated) <= 20_000
                    and (deadline == "-" or int(deadline) * 1000 > now)):
                sys.exit(0)
            sys.exit("watchdog PID, time or authorization deadline mismatch")
    except FileNotFoundError:
        pass
    time.sleep(0.1)
sys.exit("no fresh heartbeat from the newly started watchdog")
PY
}

START_MS="$(python3 -Ic 'import time;print(time.time_ns() // 1000000)')"
launchctl bootstrap system "$WATCHDOG_PLIST"
WATCHDOG_PID="$(job_pid "$WATCHDOG_LABEL")"
verify_process "$WATCHDOG_LABEL" "$WATCHDOG_PID" "$SOURCE_CDHASH"
check_heartbeat
require_idle 0 "$WATCHDOG_PID"
launchctl bootstrap system "$PLIST"
for _ in {1..50}; do
  [[ -S "$SOCKET" ]] && break
  sleep 0.1
done
[[ -S "$SOCKET" ]] || fail "helper socket unavailable; see $LOG"
HELPER_PID="$(job_pid "$LABEL")"
verify_copy "$BINARY"
verify_process "$LABEL" "$HELPER_PID" "$SOURCE_CDHASH"
verify_process "$WATCHDOG_LABEL" "$WATCHDOG_PID" "$SOURCE_CDHASH"
verify_listener "$HELPER_PID"
check_heartbeat
echo "Installed ${LABEL} and ${WATCHDOG_LABEL}."
echo "  socket: ${SOCKET}"
echo "  journal: ${JOURNAL}"
echo "  independent recovery: sudo ${BINARY} --recover --journal \"${JOURNAL}\""
