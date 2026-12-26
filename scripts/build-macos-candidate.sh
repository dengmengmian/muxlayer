#!/usr/bin/env bash
# Builds a distributable macOS candidate from an already compiled app bundle:
# stages a copy, signs nested binaries, builds and embeds the transparent proxy
# system extension with the Developer ID provisioning profiles, notarizes the
# app, staples the ticket, verifies it and records a candidate manifest.
#
# Usage: scripts/build-macos-candidate.sh <source-app> <output-app> [--manifest <json>] [--allow-dirty]
#
# Inputs (environment):
#   MUXLAYER_HOST_PROFILE / MUXLAYER_EXTENSION_PROFILE   profile paths (or *_BASE64)
#   MUXLAYER_TUN_EXTENSION_PROFILE                      optional Packet Tunnel profile (or *_BASE64);
#                                                        when present the TUN extension is built/embedded too
#   MUXLAYER_SIGN_IDENTITY                              Developer ID Application identity
#   MUXLAYER_APPLE_TEAM_ID                              Team ID (default 2X563CM9Y5)
#   MUXLAYER_NOTARY_KEYCHAIN_PROFILE                    local notarytool keychain profile
#     or APPLE_API_KEY_CONTENT + APPLE_API_KEY + APPLE_API_ISSUER (CI notarization)
#   MUXLAYER_TUN_HELPER_BIN                             signed native TUN helper to embed
#                                                        (default: target/release/muxlayer-tun-helper)
# Never mutates the source app. Never stores keys or profile contents in output.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

if [[ $# -lt 2 ]]; then
  echo "Usage: $0 <source-app> <output-app> [--manifest <json>] [--allow-dirty]" >&2
  exit 2
fi
SOURCE_APP="$1"
OUTPUT_APP="$2"
shift 2
MANIFEST=""
ALLOW_DIRTY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --manifest)
      MANIFEST="${2:?missing manifest path}"
      shift 2
      ;;
    --allow-dirty)
      ALLOW_DIRTY=1
      shift
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

[[ -d "$SOURCE_APP" && -f "$SOURCE_APP/Contents/Info.plist" ]] || {
  echo "Source app is missing or has no Contents/Info.plist: $SOURCE_APP" >&2
  exit 2
}
[[ -x "$SOURCE_APP/Contents/MacOS/agentgate-serve" ]] || {
  echo "Source app is missing the agentgate-serve sidecar: $SOURCE_APP" >&2
  exit 2
}
TUN_HELPER_SOURCE="${MUXLAYER_TUN_HELPER_BIN:-$ROOT/target/release/muxlayer-tun-helper}"
[[ -x "$TUN_HELPER_SOURCE" ]] || {
  echo "Missing native TUN helper binary: $TUN_HELPER_SOURCE (build with cargo build -p muxlayer-native-tun --release --bin muxlayer-tun-helper)" >&2
  exit 2
}
if [[ -L "$TUN_HELPER_SOURCE" || ! -f "$TUN_HELPER_SOURCE" ]]; then
  echo "Native TUN helper must be a regular file, not a symlink: $TUN_HELPER_SOURCE" >&2
  exit 2
fi
if [[ -e "$OUTPUT_APP" ]]; then
  echo "Output app already exists: $OUTPUT_APP" >&2
  exit 2
fi

if [[ "$ALLOW_DIRTY" != 1 && "${MUXLAYER_ALLOW_DIRTY:-0}" != 1 ]]; then
  if ! git diff --quiet || ! git diff --cached --quiet || [[ -n "$(git status --porcelain --untracked-files=normal)" ]]; then
    echo "Refusing to build a candidate from a dirty work tree (use --allow-dirty for local experiments)" >&2
    exit 2
  fi
fi

TEAM_ID="${MUXLAYER_APPLE_TEAM_ID:-${APPLE_TEAM_ID:-2X563CM9Y5}}"
HOST_BUNDLE_ID="$(plutil -extract CFBundleIdentifier raw "$SOURCE_APP/Contents/Info.plist")"
HOST_VERSION="$(plutil -extract CFBundleShortVersionString raw "$SOURCE_APP/Contents/Info.plist")"
HOST_BUILD="$(plutil -extract CFBundleVersion raw "$SOURCE_APP/Contents/Info.plist")"
EXTENSION_BUNDLE_ID="${MUXLAYER_EXTENSION_BUNDLE_ID:-${HOST_BUNDLE_ID}.transparent}"
TUN_EXTENSION_BUNDLE_ID="${MUXLAYER_TUN_EXTENSION_BUNDLE_ID:-${HOST_BUNDLE_ID}.tun}"
INCLUDE_TUN=0
if [[ -n "${MUXLAYER_TUN_EXTENSION_PROFILE:-}" || -n "${MUXLAYER_TUN_EXTENSION_PROFILE_BASE64:-}" ]]; then
  INCLUDE_TUN=1
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/muxlayer-candidate.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
umask 077

resolve_profile() {
  local path_var=$1 b64_var=$2 target=$3
  if [[ -n "${!path_var:-}" ]]; then
    [[ -f "${!path_var}" ]] || { echo "Missing provisioning profile file: ${!path_var}" >&2; exit 1; }
    cp "${!path_var}" "$target"
  elif [[ -n "${!b64_var:-}" ]]; then
    printf '%s' "${!b64_var}" | base64 -D > "$target"
  else
    echo "Missing provisioning profile: set $path_var (or $b64_var)" >&2
    exit 1
  fi
  chmod 600 "$target"
}

HOST_PROFILE="$tmp/host.provisionprofile"
EXTENSION_PROFILE="$tmp/extension.provisionprofile"
TUN_PROFILE="$tmp/tun.provisionprofile"
resolve_profile MUXLAYER_HOST_PROFILE MUXLAYER_HOST_PROFILE_BASE64 "$HOST_PROFILE"
resolve_profile MUXLAYER_EXTENSION_PROFILE MUXLAYER_EXTENSION_PROFILE_BASE64 "$EXTENSION_PROFILE"
if [[ "$INCLUDE_TUN" -eq 1 ]]; then
  resolve_profile MUXLAYER_TUN_EXTENSION_PROFILE MUXLAYER_TUN_EXTENSION_PROFILE_BASE64 "$TUN_PROFILE"
fi

# Decode and validate profiles before touching the app or calling codesign.
security cms -D -i "$HOST_PROFILE" > "$tmp/host.plist" || {
  echo "Invalid provisioning profile: host" >&2
  exit 1
}
security cms -D -i "$EXTENSION_PROFILE" > "$tmp/extension.plist" || {
  echo "Invalid provisioning profile: extension" >&2
  exit 1
}
if [[ "$INCLUDE_TUN" -eq 1 ]]; then
  security cms -D -i "$TUN_PROFILE" > "$tmp/tun.plist" || {
    echo "Invalid provisioning profile: tun" >&2
    exit 1
  }
fi
GROUP_ID="$TEAM_ID.$EXTENSION_BUNDLE_ID"
python3 - "$tmp" "$TEAM_ID" "$HOST_BUNDLE_ID" "$EXTENSION_BUNDLE_ID" "$TUN_EXTENSION_BUNDLE_ID" "$INCLUDE_TUN" <<'PY'
import datetime, pathlib, plistlib, sys
root = pathlib.Path(sys.argv[1])
team, host_id, ext_id, tun_id = sys.argv[2:6]
include_tun = sys.argv[6] == "1"
now = datetime.datetime.utcnow()
parts = [("host", ""), ("extension", ".transparent")]
if include_tun:
    parts.append(("tun", ".tun"))
for part, suffix in parts:
    path = root / (part + ".plist")
    try:
        profile = plistlib.loads(path.read_bytes())
    except Exception as error:
        sys.exit(f"Invalid provisioning profile: {part} ({error})")
    e = profile.get("Entitlements") or {}
    expected_id = (team + "." + tun_id) if part == "tun" else (team + "." + host_id + suffix)
    network = e.get("com.apple.developer.networking.networkextension")
    problems = []
    if profile.get("ExpirationDate", now) <= now:
        problems.append("expired")
    if not profile.get("ProvisionsAllDevices"):
        problems.append("not a Developer ID profile")
    if "OSX" not in (profile.get("Platform") or []):
        problems.append("platform does not include OSX")
    if profile.get("TeamIdentifier") != [team]:
        problems.append("team identifier mismatch")
    if e.get("com.apple.application-identifier") != expected_id:
        problems.append("application identifier mismatch")
    required = []
    if part in ("host", "extension"):
        required.append("app-proxy-provider-systemextension")
    if part == "host" and include_tun:
        required.append("packet-tunnel-provider-systemextension")
    if part == "tun":
        required.append("packet-tunnel-provider-systemextension")
    if not isinstance(network, list):
        network = []
    for capability in required:
        if capability not in network:
            problems.append("missing " + capability)
    if part == "host" and e.get("com.apple.developer.system-extension.install") is not True:
        problems.append("missing system-extension.install")
    # App Groups are requested through the extension's signed entitlements;
    # Developer ID profiles on macOS do not enumerate them, so only the
    # Network Extension + application identifier capabilities are checked here.
    if problems:
        sys.exit(f"Invalid provisioning profile: {part}: " + "; ".join(problems))
PY

SIGN_IDENTITY="${MUXLAYER_SIGN_IDENTITY:-}"
if [[ -z "$SIGN_IDENTITY" ]]; then
  # Prefer the certificate SHA-1 fingerprint: the same Developer ID certificate
  # can appear in both the login and System keychains, which makes codesign
  # reject a display-name selector as ambiguous.
  SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null |
    sed -n "s/^ *[0-9]*) \([0-9A-F]\{40\}\) \"Developer ID Application: .*(${TEAM_ID})\"$/\1/p" | head -1)"
fi
if [[ -z "$SIGN_IDENTITY" ]]; then
  echo "No Developer ID Application signing identity found for team $TEAM_ID" >&2
  exit 1
fi

# Notarization credentials: prefer a local keychain profile, otherwise API key.
NOTARY_ARGS=()
NOTARY_METHOD=""
if [[ -n "${MUXLAYER_NOTARY_KEYCHAIN_PROFILE:-}" ]]; then
  NOTARY_METHOD="keychain_profile"
  NOTARY_ARGS=(--keychain-profile "$MUXLAYER_NOTARY_KEYCHAIN_PROFILE")
else
  if [[ -z "${APPLE_API_KEY_CONTENT:-}" || -z "${APPLE_API_KEY:-}" || -z "${APPLE_API_ISSUER:-}" ]]; then
    echo "Missing notarization credentials: set MUXLAYER_NOTARY_KEYCHAIN_PROFILE or APPLE_API_KEY_CONTENT/APPLE_API_KEY/APPLE_API_ISSUER" >&2
    exit 1
  fi
  NOTARY_METHOD="api_key"
  printf '%s' "$APPLE_API_KEY_CONTENT" > "$tmp/AuthKey.p8"
  chmod 600 "$tmp/AuthKey.p8"
  NOTARY_ARGS=(--key "$tmp/AuthKey.p8" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER")
fi

# Artifacts are consumed by sysextd and security services as other users;
# keep only the temporary credential files private (chmod 600) and restore a
# normal umask before creating/copying the app bundle.
umask 022
STAGING="$tmp/MuxLayer.app"
ditto "$SOURCE_APP" "$STAGING"
# Only the freshly built extension may ship in the candidate.
rm -rf "$STAGING/Contents/Library/SystemExtensions"
rm -f "$STAGING/Contents/embedded.provisionprofile"
mkdir -p "$STAGING/Contents/Library/SystemExtensions"
# ditto preserves the source modes even after umask is reset. Only the
# staged distributable needs to be traversable by system services.
chmod -R a+rX "$STAGING"

# Apple's timestamp service is occasionally unreachable; retry only that
# known transient failure a few times instead of abandoning the candidate.
timestamp_sign() {
  local attempt=1 output
  while true; do
    if output=$(codesign "$@" 2>&1); then
      printf '%s\n' "$output" >&2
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

# Sign nested binaries before the bundle; codesign seals them when it signs the
# app after the extension has been embedded.
for nested in "$STAGING/Contents/MacOS/agentgate-serve"; do
  if [[ -f "$nested" ]]; then
    timestamp_sign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$nested"
  fi
done
cp "$TUN_HELPER_SOURCE" "$STAGING/Contents/MacOS/muxlayer-tun-helper"
chmod 0755 "$STAGING/Contents/MacOS/muxlayer-tun-helper"
timestamp_sign --force --options runtime --timestamp   --identifier com.mengmian.agentgate.tun-helper   --sign "$SIGN_IDENTITY" "$STAGING/Contents/MacOS/muxlayer-tun-helper"
# Ship the helper installer and the independent recovery tool inside the
# signed app bundle. Keep the repository-relative scripts/ layout so
# recover-network.sh resolves network_transaction.py via ROOT.
mkdir -p "$STAGING/Contents/Resources/scripts"
cp "$ROOT/scripts/install-muxlayer-tun-helper.sh" "$STAGING/Contents/Resources/scripts/"
cp "$ROOT/scripts/recover-network.sh" "$STAGING/Contents/Resources/scripts/"
cp "$ROOT/scripts/network_transaction.py" "$STAGING/Contents/Resources/scripts/"
cp "$ROOT/scripts/test_recover_native_tun.py" "$STAGING/Contents/Resources/scripts/"
chmod 0755 "$STAGING/Contents/Resources/scripts/install-muxlayer-tun-helper.sh" \
  "$STAGING/Contents/Resources/scripts/recover-network.sh"
chmod 0644 "$STAGING/Contents/Resources/scripts/network_transaction.py" \
  "$STAGING/Contents/Resources/scripts/test_recover_native_tun.py"
[[ -x "$STAGING/Contents/MacOS/muxlayer-tun-helper" ]] || {
  echo "Native TUN helper was not staged" >&2
  exit 1
}

export MUXLAYER_ARCH="${MUXLAYER_ARCH:-arm64}"
export MUXLAYER_VERSION="$HOST_VERSION"
export MUXLAYER_BUILD_NUMBER="$HOST_BUILD"
export MUXLAYER_HOST_BUNDLE_ID="$HOST_BUNDLE_ID"
export MUXLAYER_EXTENSION_BUNDLE_ID="$EXTENSION_BUNDLE_ID"
export MUXLAYER_APPLE_TEAM_ID="$TEAM_ID"
export MUXLAYER_SIGN_IDENTITY="$SIGN_IDENTITY"
export MUXLAYER_HOST_APP="$STAGING"
export MUXLAYER_HOST_PROFILE="$HOST_PROFILE"
export MUXLAYER_EXTENSION_PROFILE="$EXTENSION_PROFILE"

bash scripts/build-macos-transparent-extension.sh "$tmp/extension-build" > "$tmp/extension-build.log"

EXTENSION_PATH="$STAGING/Contents/Library/SystemExtensions/$EXTENSION_BUNDLE_ID.systemextension"
EXTENSION_BINARY="$EXTENSION_PATH/Contents/MacOS/TransparentProxy"
[[ -x "$EXTENSION_BINARY" ]] || { echo "Built extension is missing its executable" >&2; exit 1; }
[[ -s "$EXTENSION_PATH/Contents/embedded.provisionprofile" ]] || { echo "Extension profile was not embedded" >&2; exit 1; }
[[ -s "$STAGING/Contents/embedded.provisionprofile" ]] || { echo "Host profile was not embedded" >&2; exit 1; }
cmp -s "$HOST_PROFILE" "$STAGING/Contents/embedded.provisionprofile" || { echo "Host profile copy mismatch" >&2; exit 1; }
cmp -s "$EXTENSION_PROFILE" "$EXTENSION_PATH/Contents/embedded.provisionprofile" || { echo "Extension profile copy mismatch" >&2; exit 1; }

EXTENSION_VERSION="$(plutil -extract CFBundleShortVersionString raw "$EXTENSION_PATH/Contents/Info.plist")"
EXTENSION_BUILD="$(plutil -extract CFBundleVersion raw "$EXTENSION_PATH/Contents/Info.plist")"
MACH_SERVICE="$(plutil -extract NetworkExtension.NEMachServiceName raw "$EXTENSION_PATH/Contents/Info.plist")"
[[ "$EXTENSION_VERSION" == "$HOST_VERSION" && "$EXTENSION_BUILD" == "$HOST_BUILD" ]] || {
  echo "Extension version $EXTENSION_VERSION/$EXTENSION_BUILD does not match host $HOST_VERSION/$HOST_BUILD" >&2
  exit 1
}
[[ "$MACH_SERVICE" == "$TEAM_ID.$EXTENSION_BUNDLE_ID.provider" ]] || {
  echo "Unexpected NEMachServiceName: $MACH_SERVICE" >&2
  exit 1
}

TUN_PATH="$STAGING/Contents/Library/SystemExtensions/$TUN_EXTENSION_BUNDLE_ID.systemextension"
TUN_BINARY="$TUN_PATH/Contents/MacOS/TunProvider"
TUN_MACH_SERVICE=""
if [[ "$INCLUDE_TUN" -eq 1 ]]; then
  MUXLAYER_TUN_EXTENSION_PROFILE="$TUN_PROFILE" \
  MUXLAYER_TUN_EXTENSION_BUNDLE_ID="$TUN_EXTENSION_BUNDLE_ID" \
  MUXLAYER_HOST_APP= MUXLAYER_HOST_PROFILE= \
    bash scripts/build-macos-tun-extension.sh "$tmp/tun-extension-build" > "$tmp/tun-extension-build.log"
  TUN_BUILT="$tmp/tun-extension-build/$TUN_EXTENSION_BUNDLE_ID.systemextension"
  [[ -d "$TUN_BUILT" ]] || { echo "Built TUN extension bundle is missing" >&2; exit 1; }
  ditto "$TUN_BUILT" "$TUN_PATH"
  [[ -x "$TUN_BINARY" ]] || { echo "Built TUN extension is missing its executable" >&2; exit 1; }
  [[ -s "$TUN_PATH/Contents/embedded.provisionprofile" ]] || { echo "TUN extension profile was not embedded" >&2; exit 1; }
  cmp -s "$TUN_PROFILE" "$TUN_PATH/Contents/embedded.provisionprofile" || { echo "TUN extension profile copy mismatch" >&2; exit 1; }
  TUN_VERSION="$(plutil -extract CFBundleShortVersionString raw "$TUN_PATH/Contents/Info.plist")"
  TUN_BUILD="$(plutil -extract CFBundleVersion raw "$TUN_PATH/Contents/Info.plist")"
  TUN_MACH_SERVICE="$(plutil -extract NetworkExtension.NEMachServiceName raw "$TUN_PATH/Contents/Info.plist")"
  [[ "$TUN_VERSION" == "$HOST_VERSION" && "$TUN_BUILD" == "$HOST_BUILD" ]] || {
    echo "TUN extension version $TUN_VERSION/$TUN_BUILD does not match host $HOST_VERSION/$HOST_BUILD" >&2
    exit 1
  }
  [[ "$TUN_MACH_SERVICE" == "$TEAM_ID.$TUN_EXTENSION_BUNDLE_ID.provider" ]] || {
    echo "Unexpected TUN NEMachServiceName: $TUN_MACH_SERVICE" >&2
    exit 1
  }
  # The host profile must seal both network-extension capabilities once the
  # Packet Tunnel extension is embedded.
  timestamp_sign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" \
    --entitlements "$ROOT/packaging/macos/tun/MuxLayer-NetworkExtensions.entitlements.template" "$STAGING"
  codesign --verify --deep --strict --verbose=2 "$STAGING"
fi

codesign --verify --deep --strict --verbose=2 "$STAGING" > "$tmp/codesign-verify.log" 2>&1

# Notarize, staple and verify the staged app. Nothing may modify the signed
# bundle after this point; the output copy is only read and copied.
ditto -c -k --keepParent "$STAGING" "$tmp/app.zip"
xcrun notarytool submit "$tmp/app.zip" "${NOTARY_ARGS[@]}" \
  --wait --timeout 20m --output-format plist > "$tmp/notary-result.plist"
NOTARY_STATUS="$(plutil -extract status raw "$tmp/notary-result.plist")"
NOTARY_ID="$(plutil -extract id raw "$tmp/notary-result.plist" 2>/dev/null || true)"
if [[ "$NOTARY_STATUS" != "Accepted" ]]; then
  echo "Notarization failed with status: $NOTARY_STATUS" >&2
  exit 1
fi
xcrun stapler staple "$STAGING"
xcrun stapler validate "$STAGING"
spctl --assess --type exec --verbose "$STAGING"

mkdir -p "$(dirname "$OUTPUT_APP")"
ditto "$STAGING" "$OUTPUT_APP"
xcrun stapler validate "$OUTPUT_APP" >/dev/null
spctl --assess --type exec --verbose "$OUTPUT_APP" >/dev/null

if [[ -z "$MANIFEST" ]]; then
  MANIFEST="$(dirname "$OUTPUT_APP")/candidate-manifest.json"
fi
mkdir -p "$(dirname "$MANIFEST")"

python3 - "$OUTPUT_APP" "$MANIFEST" "$TEAM_ID" "$HOST_BUNDLE_ID" "$EXTENSION_BUNDLE_ID" \
  "$HOST_VERSION" "$HOST_BUILD" "$NOTARY_STATUS" "$NOTARY_ID" "$NOTARY_METHOD" "$MACH_SERVICE" \
  "$TUN_EXTENSION_BUNDLE_ID" "$INCLUDE_TUN" "$TUN_MACH_SERVICE" <<'PY'
import datetime, hashlib, json, pathlib, plistlib, subprocess, sys

(app_path, manifest_path, team, host_id, ext_id, version, build,
 notary_status, notary_id, notary_method, mach_service,
 tun_id, include_tun, tun_mach_service) = sys.argv[1:15]
include_tun = include_tun == "1"
app = pathlib.Path(app_path)
ext = app / "Contents/Library/SystemExtensions" / (ext_id + ".systemextension")
host_binary = app / "Contents/MacOS/MuxLayer"
sidecar = app / "Contents/MacOS/agentgate-serve"
helper_binary = app / "Contents/MacOS/muxlayer-tun-helper"
ext_binary = ext / "Contents/MacOS/TransparentProxy"

def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None

def git(*args):
    try:
        return subprocess.check_output(["git", *args], text=True).strip()
    except Exception:
        return ""

def cdhash(path):
    try:
        out = subprocess.check_output(
            ["codesign", "-d", "--verbose=4", str(path)],
            stderr=subprocess.STDOUT, text=True,
        )
        for line in out.splitlines():
            line = line.strip()
            if line.startswith("CDHash="):
                return line.split("=", 1)[1].strip()
    except Exception:
        return None
    return None

with open(ext / "Contents/Info.plist", "rb") as handle:
    ext_plist = plistlib.load(handle)
with open(app / "Contents/Info.plist", "rb") as handle:
    host_plist = plistlib.load(handle)

commit = git("rev-parse", "HEAD")
tree = git("rev-parse", "HEAD^{tree}")
manifest = {
    "schema": 1,
    "candidate_id": f"{host_id}-{host_plist.get('CFBundleShortVersionString')}-{host_plist.get('CFBundleVersion')}-{commit[:12]}",
    "built_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "git": {
        "commit": commit,
        "tree": tree,
        "branch": git("rev-parse", "--abbrev-ref", "HEAD"),
        "dirty": bool(git("status", "--porcelain")),
    },
    "host": {
        "path": str(app),
        "bundle_id": host_id,
        "version": host_plist.get("CFBundleShortVersionString"),
        "build": host_plist.get("CFBundleVersion"),
        "team_id": team,
        "cdhash": cdhash(host_binary),
        "sha256": {
            "binary": sha256(host_binary),
            "sidecar": sha256(sidecar),
            "info_plist": sha256(app / "Contents/Info.plist"),
            "embedded_profile": sha256(app / "Contents/embedded.provisionprofile"),
        },
    },
    "native_tun_helper": {
        "path": str(helper_binary),
        "installed_path": "/usr/local/libexec/muxlayer/muxlayer-tun-helper",
        "signing_identifier": "com.mengmian.agentgate.tun-helper",
        "team_id": team,
        "requirement": f'anchor apple generic and identifier "com.mengmian.agentgate.tun-helper" and certificate leaf[subject.OU] = "{team}"',
        "cdhash": cdhash(helper_binary),
        "sha256": sha256(helper_binary),
        "wire_version": 2,
    },
    "recovery_tools": {
        "scripts/install-muxlayer-tun-helper.sh": sha256(app / "Contents/Resources/scripts/install-muxlayer-tun-helper.sh"),
        "scripts/recover-network.sh": sha256(app / "Contents/Resources/scripts/recover-network.sh"),
        "scripts/network_transaction.py": sha256(app / "Contents/Resources/scripts/network_transaction.py"),
    },
    "extension": {
        "path": str(ext),
        "bundle_id": ext_id,
        "version": ext_plist.get("CFBundleShortVersionString"),
        "build": ext_plist.get("CFBundleVersion"),
        "team_id": team,
        "mach_service": mach_service,
        "cdhash": cdhash(ext_binary),
        "sha256": {
            "binary": sha256(ext_binary),
            "info_plist": sha256(ext / "Contents/Info.plist"),
            "embedded_profile": sha256(ext / "Contents/embedded.provisionprofile"),
        },
    },
    "signing": {
        "identity": "Developer ID Application",
        "team_id": team,
        "hardened_runtime": True,
        "deep_strict_verified": True,
    },
    "notarization": {
        "status": notary_status,
        "id": notary_id,
        "method": notary_method,
        "stapled": True,
        "staple_verified": True,
    },
    "gatekeeper": {
        "spctl_assess": "accepted",
    },
}
if include_tun:
    tun = app / "Contents/Library/SystemExtensions" / (tun_id + ".systemextension")
    tun_binary = tun / "Contents/MacOS/TunProvider"
    with open(tun / "Contents/Info.plist", "rb") as handle:
        tun_plist = plistlib.load(handle)
    manifest["tun_extension"] = {
        "path": str(tun),
        "bundle_id": tun_id,
        "version": tun_plist.get("CFBundleShortVersionString"),
        "build": tun_plist.get("CFBundleVersion"),
        "team_id": team,
        "mach_service": tun_mach_service,
        "cdhash": cdhash(tun_binary),
        "sha256": {
            "binary": sha256(tun_binary),
            "info_plist": sha256(tun / "Contents/Info.plist"),
            "embedded_profile": sha256(tun / "Contents/embedded.provisionprofile"),
        },
    }
pathlib.Path(manifest_path).write_text(json.dumps(manifest, indent=2) + "\n")
PY

echo "Built signed, notarized candidate: $OUTPUT_APP"
echo "Manifest: $MANIFEST"