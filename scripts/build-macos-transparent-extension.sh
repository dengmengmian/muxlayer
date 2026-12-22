#!/usr/bin/env bash
# Builds the macOS transparent proxy system extension bundle.
#
# Default output is an UNSIGNED compile artifact for verification only: macOS
# will not activate it. To produce an activatable bundle, set
#   MUXLAYER_SIGN_IDENTITY="Developer ID Application: ... (TEAMID)"
#   MUXLAYER_EXTENSION_PROFILE=/path/to/developer-id-networkextension.provisionprofile
# The profile must be a Developer ID provisioning profile whose App ID has the
# Network Extensions capability (com.apple.developer.networking.networkextension
# with app-proxy-provider) and the App Group below.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/native/macos/transparent-extension"
TEAM_ID="${MUXLAYER_APPLE_TEAM_ID:-2X563CM9Y5}"
HOST_BUNDLE_ID="${MUXLAYER_HOST_BUNDLE_ID:-com.mengmian.agentgate.m1r9}"
EXTENSION_ID="${MUXLAYER_EXTENSION_BUNDLE_ID:-${HOST_BUNDLE_ID}.transparent}"
VERSION="${MUXLAYER_VERSION:-2.0.19}"
BUILD_NUMBER="${MUXLAYER_BUILD_NUMBER:-1}"
OUT="${1:-$SRC/build}"
SIGN_IDENTITY="${MUXLAYER_SIGN_IDENTITY:-}"
PROFILE="${MUXLAYER_EXTENSION_PROFILE:-}"

BUNDLE="$OUT/$EXTENSION_ID.systemextension"
rm -rf "$OUT"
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
  -target arm64-apple-macos15.0 \
  -module-name MuxLayerTransparent \
  -framework NetworkExtension -framework Network -framework Security -framework Foundation \
  "$SRC/main.swift" "$SRC/TransparentIPC.swift" "$SRC/TransparentProxyProvider.swift" \
  -o "$BUNDLE/Contents/MacOS/TransparentProxy"

render "$SRC/Info.plist.template" > "$BUNDLE/Contents/Info.plist"
render "$SRC/TransparentProxy.entitlements.template" > "$OUT/TransparentProxy.entitlements"

plutil -lint "$BUNDLE/Contents/Info.plist" >/dev/null

if [[ -n "$SIGN_IDENTITY" ]]; then
  if [[ -z "$PROFILE" || ! -f "$PROFILE" ]]; then
    echo "ERROR: sealed signing requires MUXLAYER_EXTENSION_PROFILE (Developer ID provisioning profile)" >&2
    exit 2
  fi
  cp "$PROFILE" "$BUNDLE/Contents/embedded.provisionprofile"
  codesign --force --options runtime --timestamp \
    --sign "$SIGN_IDENTITY" \
    --entitlements "$OUT/TransparentProxy.entitlements" \
    "$BUNDLE"
  codesign --verify --strict --verbose=2 "$BUNDLE"
  echo "signed: $BUNDLE"
else
  echo "unsigned compile artifact (not activatable): $BUNDLE"
fi
