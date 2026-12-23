#!/usr/bin/env bash
# Sign the nested provider before the app. Only package the stapled app.
set -euo pipefail
cd "$(dirname "$0")/.."
case "$1" in
  aarch64-apple-darwin) arch=arm64; suffix=aarch64 ;;
  x86_64-apple-darwin) arch=x86_64; suffix=x64 ;;
  *) echo "Unsupported macOS target: $1" >&2; exit 2 ;;
esac
app=$2
dest=${3:-}
tmp=$(mktemp -d)
kc="$tmp/build.keychain-db"
cleanup() {
  if [[ -f "$kc" ]]; then
    security list-keychains -d user -s "${previous[@]}"
    security delete-keychain "$kc"
  fi
  rm -r "$tmp"
}
trap cleanup EXIT
umask 077
export MUXLAYER_HOST_PROFILE="$tmp/host.provisionprofile"
export MUXLAYER_EXTENSION_PROFILE="$tmp/extension.provisionprofile"
decode() { printf '%s' "$1" | base64 -D > "$2"; }
decode "${MUXLAYER_HOST_PROFILE_BASE64:?}" "$MUXLAYER_HOST_PROFILE"
decode "${MUXLAYER_EXTENSION_PROFILE_BASE64:?}" "$MUXLAYER_EXTENSION_PROFILE"
for part in host extension; do
  security cms -D -i "$tmp/$part.provisionprofile" > "$tmp/$part.plist" || {
    echo "Invalid provisioning profile: $part" >&2
    exit 1
  }
done
identity=$(python3 - "$tmp" <<'PY'
import datetime, hashlib, json, os, pathlib, plistlib, sys
root = pathlib.Path(sys.argv[1])
bundle = json.loads(pathlib.Path("src-tauri/tauri.conf.json").read_text())["identifier"]
team = os.environ["APPLE_TEAM_ID"]
certs = []
for part, suffix in (("host", ""), ("extension", ".transparent")):
    profile = plistlib.loads((root / (part + ".plist")).read_bytes())
    e = profile["Entitlements"]
    if (profile["ExpirationDate"] <= datetime.datetime.utcnow()
        or not profile.get("ProvisionsAllDevices")
        or e.get("com.apple.application-identifier") != team + "." + bundle + suffix
        or "app-proxy-provider-systemextension" not in e.get("com.apple.developer.networking.networkextension", [])
        or (part == "host" and not e.get("com.apple.developer.system-extension.install"))):
        sys.exit("Invalid provisioning profile: " + part)
    certs.append({hashlib.sha1(c).hexdigest().upper() for c in profile["DeveloperCertificates"]})
common = certs[0] & certs[1]
if len(common) != 1:
    sys.exit("Profiles must share one Developer ID certificate")
print(common.pop())
PY
)
previous=()
while IFS= read -r path; do previous+=("$path"); done < <(security list-keychains -d user | sed -E 's/^ *"//;s/"$//')
password=$(openssl rand -hex 24)
security create-keychain -p "$password" "$kc"
security list-keychains -d user -s "$kc" "${previous[@]}"
security unlock-keychain -p "$password" "$kc"
decode "${APPLE_CERTIFICATE:?}" "$tmp/sign.p12"
security import "$tmp/sign.p12" -k "$kc" -P "${APPLE_CERTIFICATE_PASSWORD?}" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$kc" >/dev/null
security find-identity -v -p codesigning "$kc" | grep -F "$identity" | grep -q 'Developer ID Application:' || {
  echo "APPLE_CERTIFICATE does not match both profiles. Installed public fingerprints:" >&2
  security find-identity -v -p codesigning "$kc" | awk '/Developer ID Application:/{print $2}' >&2
  exit 1
}
if [[ "$app" == --check ]]; then
  echo "Developer ID matches both provisioning profiles for $arch"
  exit 0
fi
export MUXLAYER_ARCH="$arch" MUXLAYER_SIGN_IDENTITY="$identity" MUXLAYER_APPLE_TEAM_ID="$APPLE_TEAM_ID"
export MUXLAYER_HOST_APP="$app"
MUXLAYER_VERSION=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
MUXLAYER_BUILD_NUMBER=$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")
export MUXLAYER_VERSION MUXLAYER_BUILD_NUMBER
codesign --force --options runtime --timestamp --sign "$identity" "$app/Contents/MacOS/agentgate-serve"
bash scripts/build-macos-transparent-extension.sh "$tmp/provider"
for binary in "$app/Contents/MacOS/MuxLayer" "$app/Contents/MacOS/agentgate-serve" "$app"/Contents/Library/SystemExtensions/*.systemextension/Contents/MacOS/TransparentProxy; do
  lipo "$binary" -verify_arch "$arch"
done
printf '%s' "${APPLE_API_KEY_CONTENT:?}" > "$tmp/AuthKey.p8"
notarize() {
  xcrun notarytool submit "$1" --key "$tmp/AuthKey.p8" --key-id "${APPLE_API_KEY:?}" \
    --issuer "${APPLE_API_ISSUER:?}" --wait --timeout 20m --output-format plist > "$tmp/result.plist"
  plutil -p "$tmp/result.plist"
  [[ "$(plutil -extract status raw "$tmp/result.plist")" == Accepted ]] || return 1
  xcrun stapler staple "$2"
  xcrun stapler validate "$2"
}
ditto -c -k --keepParent "$app" "$tmp/app.zip"
notarize "$tmp/app.zip" "$app"
spctl --assess --type exec "$app"
umask 022
mkdir "$dest"
prefix="$dest/MuxLayer_${MUXLAYER_VERSION}_$suffix"
mkdir "$tmp/image"
ditto "$app" "$tmp/image/MuxLayer.app"
ln -s /Applications "$tmp/image/Applications"
hdiutil create -volname MuxLayer -srcfolder "$tmp/image" -format UDZO "$prefix.dmg"
codesign --timestamp --sign "$identity" "$prefix.dmg"
notarize "$prefix.dmg" "$prefix.dmg"
tar -czf "$prefix.app.tar.gz" -C "$(dirname "$app")" MuxLayer.app
pnpm exec tauri signer sign "$prefix.app.tar.gz" >/dev/null
test -s "$prefix.app.tar.gz.sig"
