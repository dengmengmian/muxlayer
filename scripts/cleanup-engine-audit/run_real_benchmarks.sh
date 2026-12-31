#!/bin/bash
# R9 real-home read-only benchmark driver (macOS).
# Writes raw results to /private/tmp/muxlayer-r9-results. Never deletes or
# modifies user files. Run from the repository root.
set -u
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
B="$REPO/scripts/cleanup-engine-audit"
RES=/private/tmp/muxlayer-r9-results
HOME_DIR="${HOME_DIR:-$HOME}"
mkdir -p "$RES"

# 1. Native scanner PoC on real HOME (all four implementations, 1 run each)
for impl in std-serial std-parallel bulk-serial bulk-parallel; do
  "$B/macos-native-scanner/target/release/macos-native-scanner-poc" \
    --impl "$impl" --root "$HOME_DIR" --threads 4 \
    --json "$RES/home-native-$impl.json" >/dev/null
done

# 2. MuxLayer disk scan on real HOME (Home scope, shared snapshot enabled)
"$B/bench-muxlayer/target/release/bench-muxlayer" disk-scan \
  --roots "$HOME_DIR" --home "$HOME_DIR" --snapshot --scope-kind home \
  --out "$RES/diskscan-home.json" >/dev/null

# 3. MuxLayer smart scan on real HOME
"$B/bench-muxlayer/target/release/bench-muxlayer" smart-scan \
  --home "$HOME_DIR" --out "$RES/smart-home.json" >/dev/null

# 4. Application discovery + leftovers on real HOME (read-only)
"$B/bench-muxlayer/target/release/bench-muxlayer" apps \
  --home "$HOME_DIR" --probe-tools --out "$RES/apps-home.json" >/dev/null

# 5. Duplicate and large-file scans on the real developer directory
DEV_DIR="${DEV_DIR:-$HOME_DIR/Develop/app}"
"$B/bench-muxlayer/target/release/bench-muxlayer" dupes-scan \
  --roots "$DEV_DIR" --home "$HOME_DIR" --min-size 4194304 \
  --out "$RES/dupes-develop-app.json" >/dev/null
"$B/bench-muxlayer/target/release/bench-muxlayer" large-scan \
  --roots "$DEV_DIR" --home "$HOME_DIR" --min-size 524288000 \
  --out "$RES/large-develop-app.json" >/dev/null
echo done
