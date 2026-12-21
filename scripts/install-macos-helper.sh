#!/bin/bash
# Install the MeshVia UTUN helper as a minimal-privilege LaunchDaemon.
#
# The helper only creates a utun interface inside the fixed development ranges
# (10.213.77.0/24 and fd7d:213:77::/64), relays IP packets over an authenticated
# same-user Unix socket, and never touches DNS, the default route, or any other
# interface. It is not the production Apple Network Extension.
#
# Usage:
#   cargo build --release -p meshvia-utun-helper
#   sudo ./scripts/install-macos-helper.sh target/release/meshvia-utun-helper \
#     [--controller-pubkey HEX]
#   sudo ./scripts/install-macos-helper.sh --uninstall
#
# --controller-pubkey is the Controller Ed25519 public key (hex). It is the
# only trust anchor the helper uses to authorize exit activation; without it
# exit ops are refused (the helper still serves UTUN).
set -euo pipefail

LABEL="com.meshvia.utun-helper"
PLIST="/Library/LaunchDaemons/${LABEL}.plist"
INSTALL_DIR="/usr/local/libexec/meshvia"
BINARY="${INSTALL_DIR}/meshvia-utun-helper"
SOCKET="/var/run/meshvia/utun.sock"
STATE="/var/run/meshvia/utun-state.json"
EXIT_JOURNAL="/Library/Application Support/MeshVia/exit-state.json"
LEGACY_EXIT_JOURNAL="/var/run/meshvia/exit-state.json"
LOG="/var/log/meshvia-utun-helper.log"

if [[ "${EUID}" -ne 0 ]]; then
  echo "this script must run as root: sudo $0 $*" >&2
  exit 1
fi

if [[ "${1:-}" == "--uninstall" ]]; then
  launchctl bootout "system/${LABEL}" 2>/dev/null || true
  rm -f "${PLIST}" "${BINARY}"
  rmdir "${INSTALL_DIR}" 2>/dev/null || true
  rm -f "${SOCKET}" "${STATE}"
  echo "MeshVia UTUN helper removed."
  exit 0
fi

SOURCE="${1:-}"
if [[ -z "${SOURCE}" ]]; then
  echo "usage: sudo $0 <path-to-meshvia-utun-helper> [--controller-pubkey HEX]" >&2
  exit 1
fi
PUBKEY=""
if [[ "${2:-}" == "--controller-pubkey" ]]; then
  PUBKEY="${3:-}"
  if [[ ! "${PUBKEY}" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "--controller-pubkey must be 64 hex characters" >&2
    exit 1
  fi
fi
PUBKEY_ARGS=""
if [[ -n "${PUBKEY}" ]]; then
  PUBKEY_ARGS="    <string>--controller-pubkey</string>
    <string>${PUBKEY}</string>"
fi
if [[ ! -f "${SOURCE}" ]]; then
  echo "helper binary not found: ${SOURCE}" >&2
  exit 1
fi
if [[ -L "${SOURCE}" ]]; then
  echo "refusing a symlinked helper binary: ${SOURCE}" >&2
  exit 1
fi

TARGET_USER="${SUDO_USER:-}"
if [[ -z "${TARGET_USER}" || "${TARGET_USER}" == "root" ]]; then
  echo "run this through sudo from the desktop user's account so the socket can be owned by that user" >&2
  exit 1
fi
TARGET_UID="$(id -u "${TARGET_USER}")"
TARGET_GID="$(id -g "${TARGET_USER}")"

if ! file "${SOURCE}" | grep -q "Mach-O"; then
  echo "helper is not a Mach-O binary: ${SOURCE}" >&2
  file "${SOURCE}" >&2
  exit 1
fi
if ! codesign --verify "${SOURCE}" >/dev/null 2>&1; then
  echo "warning: helper is not code-signed; this is a development installation" >&2
fi

install -d -m 0755 -o root -g wheel "${INSTALL_DIR}"
install -m 0755 -o root -g wheel "${SOURCE}" "${BINARY}"
install -d -m 0755 -o root -g wheel /var/run/meshvia

# Install the local emergency recovery command alongside the helper. It is
# intentionally independent of the desktop app, Controller and Mesh session.
RECOVERY_SOURCE="$(cd "$(dirname "$0")" && pwd)/meshvia-exit-recover.sh"
if [[ -f "${RECOVERY_SOURCE}" ]]; then
  install -d -m 0755 /usr/local/bin
  install -m 0755 -o root -g wheel "${RECOVERY_SOURCE}" /usr/local/bin/meshvia-exit-recover
fi

# The dead-man timer is a separate root LaunchDaemon. It only acts when the
# user explicitly arms a deadline before a full-tunnel test.
DEADMAN_SOURCE="$(cd "$(dirname "$0")" && pwd)/meshvia-exit-deadman.sh"
DEADMAN_PLIST="/Library/LaunchDaemons/com.meshvia.exit-deadman.plist"
if [[ -f "${DEADMAN_SOURCE}" ]]; then
  install -m 0755 -o root -g wheel "${DEADMAN_SOURCE}" "${INSTALL_DIR}/meshvia-exit-deadman"
  cat >"${DEADMAN_PLIST}" <<DEADMAN_PLIST_EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.meshvia.exit-deadman</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/bash</string>
    <string>${INSTALL_DIR}/meshvia-exit-deadman</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
  <key>ProcessType</key>
  <string>Background</string>
  <key>StandardOutPath</key>
  <string>/var/log/meshvia-exit-deadman.log</string>
  <key>StandardErrorPath</key>
  <string>/var/log/meshvia-exit-deadman.log</string>
</dict>
</plist>
DEADMAN_PLIST_EOF
  chmod 0644 "${DEADMAN_PLIST}"
  chown root:wheel "${DEADMAN_PLIST}"
  launchctl bootout system/com.meshvia.exit-deadman 2>/dev/null || true
  launchctl bootstrap system "${DEADMAN_PLIST}"
  launchctl kickstart -k system/com.meshvia.exit-deadman
fi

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
    <string>--state</string>
    <string>${STATE}</string>
    <string>--exit-journal</string>
    <string>${EXIT_JOURNAL}</string>
${PUBKEY_ARGS}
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
# The journal must survive reboot because it owns persistent DNS changes.
# Migrate a legacy /var/run journal once so the new helper can recover or keep
# a fail-closed full tunnel instead of silently dropping it.
install -d -m 0700 -o root -g wheel "/Library/Application Support/MeshVia"
if [[ -f "${LEGACY_EXIT_JOURNAL}" && ! -f "${EXIT_JOURNAL}" ]]; then
  install -m 0600 -o root -g wheel "${LEGACY_EXIT_JOURNAL}" "${EXIT_JOURNAL}"
  rm -f "${LEGACY_EXIT_JOURNAL}"
fi
chmod 0600 "${EXIT_JOURNAL}" 2>/dev/null || true
chown root:wheel "${EXIT_JOURNAL}" 2>/dev/null || true
launchctl bootstrap system "${PLIST}"
launchctl kickstart -k "system/${LABEL}"

for _ in $(seq 1 50); do
  if [[ -S "${SOCKET}" ]]; then
    break
  fi
  sleep 0.1
done

if [[ ! -S "${SOCKET}" ]]; then
  echo "helper did not create ${SOCKET}; see ${LOG}" >&2
  exit 1
fi

SOCKET_OWNER="$(stat -f '%Su:%Sg %Sp' "${SOCKET}")"
echo "Installed ${LABEL}."
echo "  binary: ${BINARY}"
echo "  socket: ${SOCKET} (${SOCKET_OWNER})"
echo "  target user: ${TARGET_USER} (uid ${TARGET_UID})"
echo "The helper runs as root but only accepts this user's socket requests and only configures the fixed development ranges."
if [[ -x /usr/local/bin/meshvia-exit-recover ]]; then
  echo "  emergency recovery: sudo /usr/local/bin/meshvia-exit-recover"
  echo "  dead-man arm:      sudo /usr/local/bin/meshvia-exit-recover --arm 600"
fi
if [[ -n "${PUBKEY}" ]]; then
  echo "Exit data-plane authorization trust anchor: ${PUBKEY}"
else
  echo "Exit data-plane activation is DISABLED (no --controller-pubkey)."
fi
