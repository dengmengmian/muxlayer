#!/usr/bin/env bash
# Contract tests for scripts/build-macos-candidate.sh using local fake
# toolchains. No Apple, Developer ID, or notarization network calls are made.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/fixtures"

python3 - "$tmp/fixtures" <<'PY'
import pathlib, plistlib, sys
root = pathlib.Path(sys.argv[1])
import datetime
future = datetime.datetime(2099, 12, 31, 0, 0, 0)
def profile(name, app_id, extra):
    entitlements = {
        "com.apple.application-identifier": app_id,
        "com.apple.developer.team-identifier": "2X563CM9Y5",
        "com.apple.developer.networking.networkextension": [
            "packet-tunnel-provider-systemextension",
            "app-proxy-provider-systemextension",
        ],
        "com.apple.security.application-groups": ["2X563CM9Y5.com.mengmian.agentgate.transparent"],
        "com.apple.developer.team-identifier": "2X563CM9Y5",
        **extra,
    }
    with open(root / (name + ".plist"), "wb") as handle:
        plistlib.dump({
            "Name": name,
            "TeamIdentifier": ["2X563CM9Y5"],
            "Platform": ["OSX"],
            "ProvisionsAllDevices": True,
            "ExpirationDate": future,
            "DeveloperCertificates": [b"fake-cert"],
            "Entitlements": entitlements,
        }, handle)
profile("host", "2X563CM9Y5.com.mengmian.agentgate", {
    "com.apple.developer.system-extension.install": True,
})
profile("extension", "2X563CM9Y5.com.mengmian.agentgate.transparent", {})
profile("tun", "2X563CM9Y5.com.mengmian.agentgate.tun", {
    "com.apple.developer.networking.networkextension": [
        "packet-tunnel-provider-systemextension",
    ],
})
PY

export TEST_PROFILE_DIR="$tmp/fixtures" SIGN_LOG="$tmp/sign.log" XCRUN_LOG="$tmp/xcrun.log"
export MUXLAYER_HOST_PROFILE="$tmp/host.provisionprofile"
export MUXLAYER_EXTENSION_PROFILE="$tmp/extension.provisionprofile"
export MUXLAYER_TUN_EXTENSION_PROFILE="$tmp/tun.provisionprofile"
cp "$tmp/fixtures/host.plist" "$MUXLAYER_HOST_PROFILE"
cp "$tmp/fixtures/extension.plist" "$MUXLAYER_EXTENSION_PROFILE"
cp "$tmp/fixtures/tun.plist" "$MUXLAYER_TUN_EXTENSION_PROFILE"

cat > "$tmp/bin/security" <<'MOCK'
#!/usr/bin/env bash
if [[ "$1" == cms && "$2" == -D && "$3" == -i ]]; then
  cat "$4"
  exit 0
fi
if [[ "$1" == find-identity ]]; then
  exit 0
fi
exec /usr/bin/security "$@"
MOCK
chmod +x "$tmp/bin/security"

cat > "$tmp/bin/codesign" <<'MOCK'
#!/usr/bin/env bash
printf 'codesign %s\n' "$*" >> "$SIGN_LOG"
if [[ "$1" == --verify ]]; then
  exit 0
fi
if [[ "$1" == -d ]]; then
  echo "CDHash=0123456789abcdef0123456789abcdef01234567" >&2
  exit 0
fi
# A --force signing call must have an existing embedded profile when signing a bundle.
for arg in "$@"; do :; done
if [[ "$*" == *"--entitlements"* ]]; then
  bundle="${!#}"
  if [[ "$bundle" == *.app ]]; then
    test -s "$bundle/Contents/embedded.provisionprofile" || { echo "host profile missing during signing" >&2; exit 4; }
  fi
  if [[ "$bundle" == *.systemextension ]]; then
    test -s "$bundle/Contents/embedded.provisionprofile" || { echo "extension profile missing during signing" >&2; exit 4; }
  fi
fi
exit 0
MOCK
chmod +x "$tmp/bin/codesign"

cat > "$tmp/bin/xcrun" <<'MOCK'
#!/usr/bin/env bash
printf 'xcrun %s\n' "$*" >> "$XCRUN_LOG"
if [[ "$1" == notarytool && "$2" == submit ]]; then
  if [[ "${TEST_NOTARY_STATUS:-Accepted}" == Accepted ]]; then
    echo "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>status</key><string>Accepted</string><key>id</key><string>test-notary-id</string></dict></plist>"
  else
    echo "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>status</key><string>Invalid</string></dict></plist>"
  fi
  exit 0
fi
if [[ "$1" == stapler ]]; then
  exit 0
fi
exit 0
MOCK
chmod +x "$tmp/bin/xcrun"

cat > "$tmp/bin/spctl" <<'MOCK'
#!/usr/bin/env bash
echo "spctl $*" >> "$XCRUN_LOG"
exit 0
MOCK
chmod +x "$tmp/bin/spctl"

cat > "$tmp/bin/swiftc" <<'MOCK'
#!/usr/bin/env bash
out=""
while [[ $# -gt 0 ]]; do
  if [[ "$1" == -o ]]; then out="$2"; shift 2; else shift; fi
done
test -n "$out" || exit 1
mkdir -p "$(dirname "$out")"
printf '#!/bin/sh\nexit 0\n' > "$out"
chmod +x "$out"
MOCK
chmod +x "$tmp/bin/swiftc"

make_app() {
  local app=$1
  mkdir -p "$app/Contents/MacOS"
  python3 - "$app" <<'PY'
import pathlib, plistlib, sys
app = pathlib.Path(sys.argv[1])
plistlib.dump({
    "CFBundleIdentifier": "com.mengmian.agentgate",
    "CFBundleShortVersionString": "2.0.16",
    "CFBundleVersion": "2.0.16",
    "CFBundleExecutable": "MuxLayer",
}, open(app / "Contents/Info.plist", "wb"))
(app / "Contents/MacOS/MuxLayer").write_text("host binary\n")
(app / "Contents/MacOS/agentgate-serve").write_text("sidecar binary\n")
PY
  chmod +x "$app/Contents/MacOS/MuxLayer" "$app/Contents/MacOS/agentgate-serve"
}

printf '#!/bin/sh\nexit 0\n' > "$tmp/helper-bin"
chmod +x "$tmp/helper-bin"
export MUXLAYER_TUN_HELPER_BIN="$tmp/helper-bin"
export PATH="$tmp/bin:$PATH"
export MUXLAYER_SIGN_IDENTITY="Developer ID Application: Test (2X563CM9Y5)"
export MUXLAYER_NOTARY_KEYCHAIN_PROFILE="test-notary-profile"
unset APPLE_API_KEY APPLE_API_KEY_CONTENT APPLE_API_ISSUER || true

# 1. Valid local candidate pipeline: signs extension before app, notarizes
#    with the keychain profile, staples, verifies and writes a manifest.
# A local release build can inherit a restrictive umask. The candidate
# must be traversable by system services without changing its source.
(umask 077; make_app "$tmp/source/MuxLayer.app")
bash scripts/build-macos-candidate.sh "$tmp/source/MuxLayer.app" "$tmp/out/MuxLayer-M1-R9-Final.app" \
  --manifest "$tmp/out/manifest.json" --allow-dirty > "$tmp/run.log" 2>&1 || { cat "$tmp/run.log"; exit 1; }
final="$tmp/out/MuxLayer-M1-R9-Final.app"
ext="$final/Contents/Library/SystemExtensions/com.mengmian.agentgate.transparent.systemextension"
test -f "$final/Contents/embedded.provisionprofile" || { echo "host profile not embedded"; exit 1; }
test -f "$ext/Contents/embedded.provisionprofile" || { echo "extension profile not embedded"; exit 1; }
test -x "$ext/Contents/MacOS/TransparentProxy" || { echo "extension executable missing"; exit 1; }
test -x "$final/Contents/MacOS/muxlayer-tun-helper" || { echo "native TUN helper missing"; exit 1; }
test -f "$final/Contents/Resources/scripts/install-muxlayer-tun-helper.sh" || { echo "helper installer missing"; exit 1; }
test -f "$final/Contents/Resources/scripts/recover-network.sh" || { echo "recovery script missing"; exit 1; }
grep -q -- '--identifier com.mengmian.agentgate.tun-helper' "$SIGN_LOG" || { cat "$SIGN_LOG"; exit 1; }
grep -q 'xcrun notarytool submit' "$XCRUN_LOG" || { cat "$XCRUN_LOG"; exit 1; }
grep -q -- '--keychain-profile test-notary-profile' "$XCRUN_LOG" || { cat "$XCRUN_LOG"; exit 1; }
grep -q 'xcrun stapler staple' "$XCRUN_LOG" || { cat "$XCRUN_LOG"; exit 1; }
grep -q 'xcrun stapler validate' "$XCRUN_LOG" || { cat "$XCRUN_LOG"; exit 1; }
grep -q 'spctl --assess' "$XCRUN_LOG" || { cat "$XCRUN_LOG"; exit 1; }
first_helper=$(grep -n -- '--identifier com.mengmian.agentgate.tun-helper' "$SIGN_LOG" | head -1 | cut -d: -f1)
first_ext=$(grep -n "com.mengmian.agentgate.transparent.systemextension" "$SIGN_LOG" | head -1 | cut -d: -f1)
last_app=$(grep -n "/MuxLayer.app$" "$SIGN_LOG" | head -1 | cut -d: -f1)
test -n "$first_helper" && test -n "$first_ext" && test -n "$last_app" && test "$first_helper" -lt "$last_app" && test "$first_ext" -lt "$last_app" || { cat "$SIGN_LOG"; exit 1; }
python3 - "$final" "$ext" <<'PY'
import os, stat, sys
app, ext = sys.argv[1], sys.argv[2]
source = os.path.join(os.path.dirname(os.path.dirname(app)), "source", "MuxLayer.app")
assert stat.S_IMODE(os.stat(source).st_mode) == 0o700
for path in [app, app + "/Contents", app + "/Contents/MacOS/MuxLayer",
             app + "/Contents/MacOS/agentgate-serve", app + "/Contents/Library",
             app + "/Contents/Library/SystemExtensions", ext,
             ext + "/Contents/MacOS", ext + "/Contents/MacOS/TransparentProxy"]:
    mode = os.stat(path).st_mode
    assert mode & stat.S_IROTH and mode & stat.S_IXOTH, (
        "candidate artifact must stay readable by system services: "
        + oct(mode) + " " + path)
PY
python3 - "$tmp/out/manifest.json" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
assert m["host"]["bundle_id"] == "com.mengmian.agentgate"
assert m["host"]["version"] == "2.0.16"
assert m["extension"]["bundle_id"] == "com.mengmian.agentgate.transparent"
assert m["extension"]["version"] == "2.0.16"
assert m["extension"]["build"] == "2.0.16"
assert len(m["host"]["sha256"]["binary"]) == 64
assert len(m["extension"]["sha256"]["binary"]) == 64
assert len(m["host"]["cdhash"]) == 40
assert len(m["extension"]["cdhash"]) == 40
assert m["notarization"]["status"] == "Accepted"
helper = m["native_tun_helper"]
assert helper["signing_identifier"] == "com.mengmian.agentgate.tun-helper"
assert helper["team_id"] == "2X563CM9Y5"
assert helper["installed_path"] == "/usr/local/libexec/muxlayer/muxlayer-tun-helper"
assert len(helper["cdhash"]) == 40
assert len(helper["sha256"]) == 64
assert m["recovery_tools"]["scripts/recover-network.sh"]
assert m["candidate_id"].startswith("com.mengmian.agentgate-2.0.16-2.0.16-")
assert m["gatekeeper"]["spctl_assess"] == "accepted"
PY

# 2. Rejected notarization must fail without leaving a final candidate.
make_app "$tmp/source2/MuxLayer.app"
if TEST_NOTARY_STATUS=Invalid bash scripts/build-macos-candidate.sh "$tmp/source2/MuxLayer.app" "$tmp/out2/Rejected.app" \
  --manifest "$tmp/out2/manifest.json" --allow-dirty > "$tmp/rejected.log" 2>&1; then
  echo "Rejected notarization accepted" >&2
  exit 1
fi
test ! -e "$tmp/out2/Rejected.app" || { echo "Failed candidate was copied"; exit 1; }

# 3. A profile without Network Extension entitlement must be rejected before signing.
python3 - "$tmp/fixtures/extension.plist" "$tmp/bad-ext.provisionprofile" <<'PY'
import pathlib, plistlib, sys
p = pathlib.Path(sys.argv[1])
d = plistlib.loads(p.read_bytes())
d["Entitlements"].pop("com.apple.developer.networking.networkextension")
pathlib.Path(sys.argv[2]).write_bytes(plistlib.dumps(d, fmt=plistlib.FMT_BINARY))
PY
make_app "$tmp/source3/MuxLayer.app"
if MUXLAYER_EXTENSION_PROFILE="$tmp/bad-ext.provisionprofile" \
   bash scripts/build-macos-candidate.sh "$tmp/source3/MuxLayer.app" "$tmp/out3/Bad.app" \
   --manifest "$tmp/out3/manifest.json" --allow-dirty > "$tmp/bad.log" 2>&1; then
  echo "Invalid extension profile accepted" >&2
  exit 1
fi
grep -q 'Invalid provisioning profile' "$tmp/bad.log" || { cat "$tmp/bad.log"; exit 1; }

# 4. Optional Packet Tunnel extension: build, embed, seal both capabilities and
#    record the TUN extension in the candidate manifest.
printf '' > "$SIGN_LOG"
printf '' > "$XCRUN_LOG"
make_app "$tmp/source4/MuxLayer.app"
bash scripts/build-macos-candidate.sh "$tmp/source4/MuxLayer.app" "$tmp/out4/MuxLayer-M1-R9-Tun.app" \
  --manifest "$tmp/out4/manifest.json" --allow-dirty > "$tmp/tun-run.log" 2>&1 || { cat "$tmp/tun-run.log"; exit 1; }
tun_final="$tmp/out4/MuxLayer-M1-R9-Tun.app"
tun_ext="$tun_final/Contents/Library/SystemExtensions/com.mengmian.agentgate.tun.systemextension"
transparent_ext="$tun_final/Contents/Library/SystemExtensions/com.mengmian.agentgate.transparent.systemextension"
test -x "$tun_ext/Contents/MacOS/TunProvider" || { echo "TUN extension executable missing"; exit 1; }
test -x "$transparent_ext/Contents/MacOS/TransparentProxy" || { echo "transparent extension missing with TUN candidate"; exit 1; }
test -s "$tun_ext/Contents/embedded.provisionprofile" || { echo "TUN profile not embedded"; exit 1; }
cmp -s "$tmp/tun.provisionprofile" "$tun_ext/Contents/embedded.provisionprofile" || { echo "TUN profile mismatch"; exit 1; }
grep -q 'TunProvider.entitlements' "$SIGN_LOG" || { cat "$SIGN_LOG"; exit 1; }
grep -q 'MuxLayer-NetworkExtensions.entitlements.template' "$SIGN_LOG" || { cat "$SIGN_LOG"; exit 1; }
last_tun=$(grep -n 'TunProvider.entitlements' "$SIGN_LOG" | tail -1 | cut -d: -f1)
last_combined=$(grep -n 'MuxLayer-NetworkExtensions.entitlements.template' "$SIGN_LOG" | tail -1 | cut -d: -f1)
test -n "$last_tun" && test -n "$last_combined" && test "$last_tun" -lt "$last_combined" || { cat "$SIGN_LOG"; exit 1; }
python3 - "$tmp/out4/manifest.json" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
assert m["extension"]["bundle_id"] == "com.mengmian.agentgate.transparent"
tun = m["tun_extension"]
assert tun["bundle_id"] == "com.mengmian.agentgate.tun"
assert tun["version"] == "2.0.16"
assert tun["build"] == "2.0.16"
assert tun["mach_service"] == "2X563CM9Y5.com.mengmian.agentgate.tun.provider"
assert len(tun["cdhash"]) == 40
assert len(tun["sha256"]["binary"]) == 64
PY

echo "PASS candidate signing/notarization contract tests"