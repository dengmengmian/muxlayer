#!/bin/bash
# Install the MuxLayer native TUN helper as a root LaunchDaemon (manual step).
# The helper only creates the utun interface and installs the journaled routes
# and temporary resolver for a signed MuxLayer client of one configured user.
# It requires explicit administrator approval; run only during an authorized
# test window and never on a machine whose network you must not touch.
#
# Usage:
#   sudo ./scripts/install-muxlayer-tun-helper.sh \
#     <path-to-muxlayer-tun-helper> --user <desktop-user> \
#     --require 'identifier "com.mengmian.agentgate" and anchor apple generic and certificate leaf[subject.OU] = "2X563CM9Y5"'
#   sudo ./scripts/install-muxlayer-tun-helper.sh --uninstall
set -euo pipefail

LABEL="com.mengmian.agentgate.tun-helper"
PLIST="/Library/LaunchDaemons/${LABEL}.plist"
INSTALL_DIR="/usr/local/libexec/muxlayer"
BINARY="${INSTALL_DIR}/muxlayer-tun-helper"
SOCKET="/var/run/muxlayer/tun.sock"
JOURNAL="/Library/Application Support/MuxLayer/native-tun-journal.json"
LOG="/var/log/muxlayer-tun-helper.log"

if [[ "${EUID}" -ne 0 ]]; then
  echo "this script must run as root: sudo $0 $*" >&2
  exit 1
fi

if [[ "${1:-}" == "--uninstall" ]]; then
  launchctl bootout "system/${LABEL}" 2>/dev/null || true
  rm -f "${PLIST}" "${BINARY}" "${SOCKET}"
  echo "MuxLayer native TUN helper removed. The journal, if any, was kept at: ${JOURNAL}"
  exit 0
fi

SOURCE="${1:-}"
if [[ -z "${SOURCE}" || ! -f "${SOURCE}" ]]; then
  echo "usage: sudo $0 <path-to-muxlayer-tun-helper> --user <desktop-user> --require <code-signature-requirement>" >&2
  exit 1
fi
shift
TARGET_USER=""
REQUIREMENT=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --user) TARGET_USER="${2:-}"; shift 2 ;;
    --require) REQUIREMENT="${2:-}"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
if [[ -z "${TARGET_USER}" || "${TARGET_USER}" == "root" ]]; then
  echo "--user must name the non-root desktop user" >&2
  exit 2
fi
if [[ -z "${REQUIREMENT}" ]]; then
  echo "--require is required; the helper refuses to run without a code-signature boundary" >&2
  exit 2
fi
TARGET_UID="$(id -u "${TARGET_USER}")"
TARGET_GID="$(id -g "${TARGET_USER}")"

xml_escape() {
  local value="$1"
  value="${value//&/&amp;}"
  value="${value//</&lt;}"
  value="${value//>/&gt;}"
  printf '%s' "${value}"
}
REQUIREMENT_XML="$(xml_escape "${REQUIREMENT}")"

if ! file "${SOURCE}" | grep -q "Mach-O"; then
  echo "helper is not a Mach-O binary: ${SOURCE}" >&2
  exit 1
fi
if ! codesign --verify --strict "${SOURCE}" >/dev/null 2>&1; then
  echo "refusing an unsigned or invalid helper binary: ${SOURCE}" >&2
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
    <string>--client-requirement</string>
    <string>${REQUIREMENT_XML}</string>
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
chmod 0644 "${PLIST}"
chown root:wheel "${PLIST}"
launchctl bootout "system/${LABEL}" 2>/dev/null || true
launchctl bootstrap system "${PLIST}"
launchctl kickstart -k "system/${LABEL}"
for _ in $(seq 1 50); do
  [[ -S "${SOCKET}" ]] && break
  sleep 0.1
done
if [[ ! -S "${SOCKET}" ]]; then
  echo "helper did not create ${SOCKET}; see ${LOG}" >&2
  exit 1
fi
echo "Installed ${LABEL}."
echo "  socket: ${SOCKET}"
echo "  journal: ${JOURNAL}"
echo "  independent recovery: sudo ${BINARY} --recover --journal \"${JOURNAL}\""
