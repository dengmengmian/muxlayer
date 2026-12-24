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

if [[ "${1:-}" == "--uninstall" ]]; then
  launchctl bootout "system/${WATCHDOG_LABEL}" 2>/dev/null || true
  launchctl bootout "system/${LABEL}" 2>/dev/null || true
  rm -f "${WATCHDOG_PLIST}" "${PLIST}" "${BINARY}" "${SOCKET}"
  echo "MuxLayer native TUN helper and watchdog removed. The journal, if any, was kept at: ${JOURNAL}"
  echo "Recover remaining network state with the signed helper before removing it, or keep the binary installed until recovery completes."
  exit 0
fi

SOURCE="${1:-}"
if [[ -z "${SOURCE}" || ! -f "${SOURCE}" ]]; then
  echo "usage: sudo $0 <path-to-muxlayer-tun-helper> --user <desktop-user>" >&2
  exit 1
fi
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
if ! codesign --verify --strict --verbose=2 "${SOURCE}" >/dev/null 2>&1; then
  echo "refusing an unsigned or invalid helper binary: ${SOURCE}" >&2
  exit 1
fi
if ! codesign --verify --strict --verbose=2 -R "=${HELPER_REQUIREMENT}" "${SOURCE}" >/dev/null 2>&1; then
  echo "helper signature does not satisfy the fixed MuxLayer requirement (Team ${TEAM_ID}, identifier ${HELPER_IDENTIFIER})" >&2
  exit 1
fi
SIGN_INFO="$(codesign -d --verbose=4 "${SOURCE}" 2>&1 || true)"
if ! printf '%s\n' "${SIGN_INFO}" | grep -qx "Identifier=${HELPER_IDENTIFIER}"; then
  echo "helper signing identifier mismatch (expected ${HELPER_IDENTIFIER})" >&2
  exit 1
fi
if ! printf '%s\n' "${SIGN_INFO}" | grep -qx "TeamIdentifier=${TEAM_ID}"; then
  echo "helper TeamIdentifier mismatch (expected ${TEAM_ID})" >&2
  exit 1
fi
if ! printf '%s\n' "${SIGN_INFO}" | grep -q "(runtime)"; then
  echo "helper must be signed with Hardened Runtime enabled" >&2
  exit 1
fi

install -d -m 0755 -o root -g wheel "${INSTALL_DIR}"
install -m 0755 -o root -g wheel "${SOURCE}" "${BINARY}"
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
    <string>5</string>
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
launchctl bootout "system/${WATCHDOG_LABEL}" 2>/dev/null || true
launchctl bootout "system/${LABEL}" 2>/dev/null || true
launchctl bootstrap system "${PLIST}"
launchctl bootstrap system "${WATCHDOG_PLIST}"
launchctl kickstart -k "system/${LABEL}"
for _ in $(seq 1 50); do
  [[ -S "${SOCKET}" ]] && break
  sleep 0.1
done
if [[ ! -S "${SOCKET}" ]]; then
  echo "helper did not create ${SOCKET}; see ${LOG}" >&2
  exit 1
fi
echo "Installed ${LABEL} and ${WATCHDOG_LABEL}."
echo "  socket: ${SOCKET}"
echo "  journal: ${JOURNAL}"
echo "  independent recovery: sudo ${BINARY} --recover --journal \"${JOURNAL}\""
