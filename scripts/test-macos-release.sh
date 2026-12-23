#!/usr/bin/env bash
# Exercise release packaging with isolated fixtures. No Apple or GitHub requests.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT
mkdir "$tmp/bin"
export PATH="$tmp/bin:$PATH" APPLE_TEAM_ID=2X563CM9Y5
export MUXLAYER_HOST_PROFILE_BASE64=$(printf invalid | base64)
export MUXLAYER_EXTENSION_PROFILE_BASE64="$MUXLAYER_HOST_PROFILE_BASE64"
export APPLE_CERTIFICATE="$MUXLAYER_HOST_PROFILE_BASE64" APPLE_CERTIFICATE_PASSWORD=test
export APPLE_API_KEY_CONTENT=test APPLE_API_KEY=test APPLE_API_ISSUER=test
export TAURI_SIGNING_PRIVATE_KEY=test
# The old release workflow would upload a plain app with no extension.
grep -q 'bash scripts/release-macos.sh' .github/workflows/release.yml || {
  echo "Release workflow does not package the transparent provider" >&2
  exit 1
}
if bash scripts/release-macos.sh aarch64-apple-darwin "$tmp/MuxLayer.app" "$tmp/dist" >"$tmp/log" 2>&1; then
  echo "Invalid profiles accepted" >&2
  exit 1
fi
grep -q 'Invalid provisioning profile' "$tmp/log" || { cat "$tmp/log";exit 1; }
test ! -e "$tmp/dist"
# A manual verification must never upload, create or publish a release.
python3 - <<'PY'
import pathlib
workflow = pathlib.Path('.github/workflows/release.yml').read_text()
build = workflow.split('\n  build:\n')[1].split('\n  updater-json:')[0]
assert "github.event_name == 'workflow_dispatch'" in build
assert "if: runner.os == 'macOS' && github.event_name == 'push'" in build
assert "if: runner.os != 'macOS' && github.event_name == 'push'" in build
assert "if: github.event_name == 'push'" in workflow.split('\n  preflight:\n')[1].split('steps:')[0]
assert 'Validate Developer ID before compilation' in build
assert build.index('Validate Developer ID before compilation') < build.index('Build frontend')
PY
# Run the Mach service and CPU checks before packaging release artifacts.
grep -q 'bash scripts/test-macos-transparent-signing.sh' .github/workflows/release.yml || {
  echo "Missing network extension packaging check in release workflow" >&2
  exit 1
}
