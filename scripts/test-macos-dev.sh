#!/usr/bin/env bash
# Isolated packaging contract. Never sign, install or submit anything to Apple.
set -euo pipefail
cd "$(dirname "$0")/.."
entry=$(node -p 'require("./package.json").scripts["dev:macos"]')
[[ "$entry" == 'bash scripts/build-macos-dev.sh' ]] || { echo "Missing dev:macos build entry" >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp"/{scripts,src-tauri,bin}
cp scripts/build-macos-dev.sh "$tmp/scripts/"
cp src-tauri/tauri.conf.json "$tmp/src-tauri/"
cd "$tmp"
export PATH="$tmp/bin:$PATH" LOG="$tmp/actions"
cat > scripts/prepare-desktop-cli.sh <<'FAKE'
#!/bin/bash
set -eu
[[ -z "${CARGO_TARGET_DIR:-}" ]]
mkdir -p src-tauri/binaries
cp /usr/bin/true "src-tauri/binaries/agentgate-serve-$1"
FAKE
cat > bin/pnpm <<'FAKE'
#!/bin/bash
set -eu
[[ "$*" == *"tauri build --debug"* && "$*" == *"--no-sign"* && "$*" == *"--bundles app"* ]]
test -x "src-tauri/binaries/agentgate-serve-$(rustc -vV | sed -n 's/^host: //p')" || { echo "Missing sidecar on clean checkout"; exit 1; }
echo build >> "$LOG"
contents="$CARGO_TARGET_DIR/debug/bundle/macos/MuxLayer.app/Contents"
mkdir -p "$contents/MacOS"
plutil -create xml1 "$contents/Info.plist"
plutil -insert CFBundleIdentifier -string com.mengmian.agentgate "$contents/Info.plist"
plutil -insert CFBundleShortVersionString -string 2.0.99 "$contents/Info.plist"
plutil -insert CFBundleVersion -string 999 "$contents/Info.plist"
FAKE
cat > scripts/build-macos-transparent-extension.sh <<'FAKE'
#!/bin/bash
set -eu
[[ -z "${MUXLAYER_SIGN_IDENTITY:-}${MUXLAYER_HOST_APP:-}${MUXLAYER_HOST_PROFILE:-}${MUXLAYER_EXTENSION_PROFILE:-}" ]]
[[ "$MUXLAYER_VERSION" == 2.0.99 && "$MUXLAYER_BUILD_NUMBER" == 999 && "$MUXLAYER_ARCH" == "$(uname -m)" ]]
mkdir -p "$1/com.mengmian.agentgate.transparent.systemextension/Contents/MacOS"
echo "int main(void){return 0;}" | clang -arch "$MUXLAYER_ARCH" -x c - -o "$1/com.mengmian.agentgate.transparent.systemextension/Contents/MacOS/TransparentProxy"
echo embedded >> "$LOG"
FAKE
cat > bin/security <<'FAKE'
#!/bin/bash
if [[ "$1" == cms ]]; then cat "$4"; else echo "0 valid identities found"; fi
FAKE
cat > bin/cargo <<'FAKE'
#!/bin/bash
echo helper >> "$LOG"
FAKE
cat > scripts/build-macos-candidate.sh <<'FAKE'
#!/bin/bash
set -eu
[[ "$MUXLAYER_SIGN_IDENTITY" == $(printf fake | shasum | awk '{print toupper($1)}') ]]
[[ "$1" == */debug/bundle/macos/MuxLayer.app && "$2" == */MuxLayer.app && "$3" == --allow-dirty ]]
echo notarize >> "$LOG"
FAKE
chmod +x bin/*
export MUXLAYER_HOST_PROFILE=host MUXLAYER_EXTENSION_PROFILE=ext MUXLAYER_SIGN_IDENTITY=ignored
bash scripts/build-macos-dev.sh
test -x target/macos-dev/debug/bundle/macos/MuxLayer.app/Contents/Library/SystemExtensions/com.mengmian.agentgate.transparent.systemextension/Contents/MacOS/TransparentProxy
[[ "$(cat "$LOG")" == $'build\nembedded' ]]
export MUXLAYER_NOTARY_KEYCHAIN_PROFILE=test
python3 - <<'PYTEST'
import plistlib
for path in ("host", "ext"):
    open(path, "wb").write(plistlib.dumps({"DeveloperCertificates": [b"fake"]}))
PYTEST
if bash scripts/build-macos-dev.sh --notarize >log 2>&1; then exit 1; fi
grep -q 'Developer ID' log
[[ "$(cat "$LOG")" == $'build\nembedded' ]]
sed -i '' "s/0 valid identities found/1) $(printf fake | shasum | awk '{print toupper($1)}') Developer ID Application: Test/" bin/security
bash scripts/build-macos-dev.sh --notarize
[[ "$(tail -1 "$LOG")" == notarize ]]
echo "macOS development bundle checks passed"
