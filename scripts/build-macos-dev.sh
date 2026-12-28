#!/usr/bin/env bash
# Debug .app with bundled web assets and a real transparent provider.
# Only --notarize signs and submits to Apple. Neither path installs or launches.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo 'macOS required' >&2; exit 1; }
[[ $# == 0 || ( $# == 1 && "$1" == --notarize ) ]] || {
  echo "Usage: pnpm dev:macos [--notarize]" >&2; exit 2
}
export CARGO_TARGET_DIR="$PWD/target/macos-dev"
export MUXLAYER_ARCH="$(uname -m)"
app="$CARGO_TARGET_DIR/debug/bundle/macos/MuxLayer.app"
if [[ "${1:-}" == --notarize ]]; then
  : "${MUXLAYER_HOST_PROFILE:?Set the host Developer ID profile path}"
  : "${MUXLAYER_EXTENSION_PROFILE:?Set the provider Developer ID profile path}"
  : "${MUXLAYER_NOTARY_KEYCHAIN_PROFILE:?Set the notarytool keychain profile name}"
  # Never select an unrelated certificate just because it belongs to this team.
  identity=$(python3 - <<'PY'
import hashlib, os, plistlib, subprocess, sys
def fingerprints(var):
    data = subprocess.check_output(["security", "cms", "-D", "-i", os.environ[var]])
    return {hashlib.sha1(cert).hexdigest().upper() for cert in plistlib.loads(data)["DeveloperCertificates"]}
common = fingerprints("MUXLAYER_HOST_PROFILE") & fingerprints("MUXLAYER_EXTENSION_PROFILE")
identities = subprocess.check_output(["security", "find-identity", "-v", "-p", "codesigning"], text=True)
matches = [fp for fp in common if any(fp in line and "Developer ID Application:" in line for line in identities.splitlines())]
if len(matches) != 1:
    sys.exit("Expected one valid Developer ID Application identity matching both profiles")
print(matches[0])
PY
)
  export MUXLAYER_SIGN_IDENTITY="$identity"
fi

# Separate Cargo output prevents replacing the running tauri dev binary.
target=$(rustc -vV | sed -n 's/^host: //p')
if [[ ! -x "src-tauri/binaries/agentgate-serve-$target" ]]; then
  (unset CARGO_TARGET_DIR; bash scripts/prepare-desktop-cli.sh "$target")
fi
pnpm exec tauri build --debug --bundles app --no-sign --config '{"bundle":{"createUpdaterArtifacts":false}}'
if [[ "${1:-}" == --notarize ]]; then
  cargo build -p muxlayer-native-tun --bin muxlayer-tun-helper
  export MUXLAYER_TUN_HELPER_BIN="$CARGO_TARGET_DIR/debug/muxlayer-tun-helper"
  output=$(mktemp -d "$CARGO_TARGET_DIR/notarized.XXXXXX")
  bash scripts/build-macos-candidate.sh "$app" "$output/MuxLayer.app" --allow-dirty
  echo "Notarized debug app: $output/MuxLayer.app"
else
  unset MUXLAYER_SIGN_IDENTITY MUXLAYER_HOST_APP MUXLAYER_HOST_PROFILE MUXLAYER_EXTENSION_PROFILE
  unset MUXLAYER_HOST_BUNDLE_ID MUXLAYER_EXTENSION_BUNDLE_ID
  version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
  build=$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")
  provider="$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist").transparent.systemextension"
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  MUXLAYER_VERSION="$version" MUXLAYER_BUILD_NUMBER="$build" \
    bash scripts/build-macos-transparent-extension.sh "$tmp"
  extensions="$app/Contents/Library/SystemExtensions"
  mkdir -p "$extensions"
  ditto "$tmp/$provider" "$extensions/$provider"
  lipo "$extensions/$provider/Contents/MacOS/TransparentProxy" -verify_arch "$MUXLAYER_ARCH"
  echo "Unsigned debug app (extension cannot activate): $app"
fi
