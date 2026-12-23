#!/usr/bin/env bash
# Packaging contract only. Real Developer ID signing and activation require macOS.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT
app="$tmp/MuxLayer.app"
mkdir -p "$tmp/bin" "$app/Contents/MacOS"
id=$(plutil -extract identifier raw src-tauri/tauri.conf.json)
plutil -create xml1 "$app/Contents/Info.plist"
plutil -insert CFBundleIdentifier -string "$id" "$app/Contents/Info.plist"
printf host > "$tmp/host.profile"
printf extension > "$tmp/extension.profile"
cat > "$tmp/bin/codesign" <<'MOCK'
#!/usr/bin/env bash
if [[ "$1" == --force ]]; then
  bundle="${!#}"
  test -s "$bundle/Contents/embedded.provisionprofile" || exit 3
  echo "$bundle" >> "$SIGN_LOG"
fi
MOCK
chmod +x "$tmp/bin/codesign"
export PATH="$tmp/bin:$PATH" SIGN_LOG="$tmp/sign.log"
export MUXLAYER_SIGN_IDENTITY=test MUXLAYER_EXTENSION_PROFILE="$tmp/extension.profile"
export MUXLAYER_HOST_APP="$app" MUXLAYER_HOST_PROFILE="$tmp/host.profile"
bash scripts/build-macos-transparent-extension.sh "$tmp/out"
ext="$app/Contents/Library/SystemExtensions/$id.transparent.systemextension"
cmp "$tmp/host.profile" "$app/Contents/embedded.provisionprofile"
cmp "$tmp/extension.profile" "$ext/Contents/embedded.provisionprofile"
test "$(plutil -extract CFBundleIdentifier raw "$ext/Contents/Info.plist")" = "$id.transparent"
python3 - "$ext/Contents/Info.plist" "$tmp/out/TransparentProxy.entitlements" <<'CHECK'
import plistlib, sys
with open(sys.argv[1], "rb") as f:
    service = plistlib.load(f)["NetworkExtension"]["NEMachServiceName"]
with open(sys.argv[2], "rb") as f:
    groups = plistlib.load(f).get("com.apple.security.application-groups", [])
assert any(g.startswith("2X563CM9Y5.") and service.startswith(g + ".") for g in groups), (
    f"NEMachServiceName {service} has no matching team-prefixed App Group: {groups}"
)
CHECK
test "$(tail -1 "$SIGN_LOG")" = "$app"

# The Intel release must not contain an arm64-only provider.
export MUXLAYER_ARCH=x86_64
unset MUXLAYER_HOST_APP MUXLAYER_HOST_PROFILE MUXLAYER_SIGN_IDENTITY MUXLAYER_EXTENSION_PROFILE
bash scripts/build-macos-transparent-extension.sh "$tmp/intel"
lipo "$tmp/intel/$id.transparent.systemextension/Contents/MacOS/TransparentProxy" -verify_arch x86_64 || { echo "Intel extension missing x86_64"; exit 1; }

# OSSystemExtensionErrorValidationFailed includes category validation failures,
# such as a Mach service name outside the provider's App Groups.
cat > "$tmp/errors.m" <<'TEST'
#import "transparent_host.m"
int main(void) {
    @autoreleasepool {
        NSError *error = [NSError errorWithDomain:OSSystemExtensionErrorDomain
                                            code:OSSystemExtensionErrorValidationFailed
                                        userInfo:nil];
        NSString *kind = mux_extension_error_code(error);
        if (![kind isEqualToString:@"validation_failed"]) {
            NSLog(@"Expected validation_failed, got %@", kind);
            return 1;
        }
    }
    return 0;
}
TEST
clang -fobjc-arc -Wno-nullability-completeness -Wno-deprecated-declarations -Isrc-tauri/native "$tmp/errors.m" \
  -framework Foundation -framework NetworkExtension -framework SystemExtensions \
  -framework Security -o "$tmp/errors"
"$tmp/errors"
