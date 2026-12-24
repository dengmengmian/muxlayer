#!/usr/bin/env bash
# Builds the macOS native Packet Tunnel system extension bundle.
#
# Default output is an UNSIGNED compile artifact for verification only: macOS
# will not activate it. To produce an activatable bundle, set
#   MUXLAYER_SIGN_IDENTITY="Developer ID Application: ... (TEAMID)"
#   MUXLAYER_TUN_EXTENSION_PROFILE=/path/to/developer-id-packettunnel.provisionprofile
# Both the extension profile and the embedding host profile need
# packet-tunnel-provider-systemextension; the host also needs
# com.apple.developer.system-extension.install. Never use the installed app as
# staging.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/native/macos/packet-tunnel-extension"
SHARED="$ROOT/native/macos/transparent-extension/TransparentIPC.swift"
TEAM_ID="${MUXLAYER_APPLE_TEAM_ID:-2X563CM9Y5}"
HOST_BUNDLE_ID="${MUXLAYER_HOST_BUNDLE_ID:-$(plutil -extract identifier raw "$ROOT/src-tauri/tauri.conf.json")}"
EXTENSION_ID="${MUXLAYER_TUN_EXTENSION_BUNDLE_ID:-${HOST_BUNDLE_ID}.tun}"
VERSION="${MUXLAYER_VERSION:-2.0.21}"
BUILD_NUMBER="${MUXLAYER_BUILD_NUMBER:-1}"
OUT="${1:-$SRC/build}"
SIGN_IDENTITY="${MUXLAYER_SIGN_IDENTITY:-}"
PROFILE="${MUXLAYER_TUN_EXTENSION_PROFILE:-}"

APP="${MUXLAYER_HOST_APP:-}"
HOST_PROFILE="${MUXLAYER_HOST_PROFILE:-}"
if [[ -n "$APP" || -n "$HOST_PROFILE" ]]; then
  if [[ -z "$SIGN_IDENTITY" || ! -f "$HOST_PROFILE" || ! -f "$APP/Contents/Info.plist" ]]; then
    echo "ERROR: staged signing requires a signing identity, host app and host profile" >&2
    exit 2
  fi
  if [[ "$(plutil -extract CFBundleIdentifier raw "$APP/Contents/Info.plist")" != "$HOST_BUNDLE_ID" ||
        "$EXTENSION_ID" != "$HOST_BUNDLE_ID.tun" ]]; then
    echo "ERROR: host and extension bundle identifiers do not match" >&2
    exit 2
  fi
fi

BUNDLE="$OUT/$EXTENSION_ID.systemextension"
if [[ -e "$BUNDLE" ]]; then
  echo "ERROR: use a fresh build directory: $BUNDLE already exists" >&2
  exit 2
fi
mkdir -p "$BUNDLE/Contents/MacOS" "$BUNDLE/Contents/Resources"

render() {
  sed \
    -e "s|__EXTENSION_BUNDLE_ID__|$EXTENSION_ID|g" \
    -e "s|__TEAM_ID__|$TEAM_ID|g" \
    -e "s|__VERSION__|$VERSION|g" \
    -e "s|__BUILD_NUMBER__|$BUILD_NUMBER|g" \
    "$1"
}

echo "==> swiftc $EXTENSION_ID"
swiftc -O \
  -target "${MUXLAYER_ARCH:-arm64}-apple-macos15.0" \
  -module-name MuxLayerTunnel \
  -framework NetworkExtension -framework Network -framework Security -framework Foundation \
  "$SRC/main.swift" "$SRC/PacketTunnelProvider.swift" "$SHARED" \
  -o "$BUNDLE/Contents/MacOS/TunProvider"

render "$SRC/Info.plist.template" > "$BUNDLE/Contents/Info.plist"
render "$SRC/TunProvider.entitlements.template" > "$OUT/TunProvider.entitlements"

plutil -lint "$BUNDLE/Contents/Info.plist" >/dev/null

if [[ -n "$SIGN_IDENTITY" ]]; then
  if [[ -z "$PROFILE" || ! -f "$PROFILE" ]]; then
    echo "ERROR: sealed signing requires MUXLAYER_TUN_EXTENSION_PROFILE (Developer ID provisioning profile)" >&2
    exit 2
  fi
  cp "$PROFILE" "$BUNDLE/Contents/embedded.provisionprofile"
  sign_with_timestamp_retry() {
    local attempt=1 output
    while true; do
      if output=$(codesign "$@" 2>&1); then
        return 0
      fi
      if [[ "$output" == *"timestamp service is not available"* && "$attempt" -lt 3 ]]; then
        sleep "$attempt"
        attempt=$((attempt + 1))
        continue
      fi
      printf '%s\n' "$output" >&2
      return 1
    done
  }
  sign_with_timestamp_retry --force --options runtime --timestamp \
    --sign "$SIGN_IDENTITY" \
    --entitlements "$OUT/TunProvider.entitlements" \
    "$BUNDLE"
  codesign --verify --strict --verbose=2 "$BUNDLE"
  echo "signed: $BUNDLE"
  if [[ -n "$APP" ]]; then
    extensions="$APP/Contents/Library/SystemExtensions"
    mkdir -p "$extensions"
    ditto "$BUNDLE" "$extensions/$EXTENSION_ID.systemextension"
    cp "$HOST_PROFILE" "$APP/Contents/embedded.provisionprofile"
    sign_with_timestamp_retry --force --options runtime --timestamp --sign "$SIGN_IDENTITY" \
      --entitlements "$ROOT/packaging/macos/tun/MuxLayer-NetworkExtensions.entitlements.template" "$APP"
    codesign --verify --deep --strict --verbose=2 "$APP"
    echo "signed: $APP"
  fi
else
  echo "unsigned compile artifact (not activatable): $BUNDLE"
fi
