#!/bin/bash
# Reproducible Batch A.1 storage benchmark (synthetic 100k/1M/5M + optional real roots).
# Writes only under a private temp work dir; never touches user files.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK="${WORK_DIR:-/private/tmp/muxlayer-r9-a1-bench}"
OUT="${OUT_JSON:-$REPO/scripts/cleanup-engine-audit/results/a1-index-bench.json}"
SCALES="${SCALES:-100000,1000000,5000000}"
mkdir -p "$WORK" "$(dirname "$OUT")"
cd "$REPO"
cargo build --release -p muxlayer-index --bin muxlayer-index-bench --offline
MUXLAYER_INDEX_PROFILE=1 ./target/release/muxlayer-index-bench \
  --scales "$SCALES" --work-dir "$WORK" --out "$OUT" 2> "$WORK/bench-profile.log"
echo "synthetic results: $OUT"
echo "profile log: $WORK/bench-profile.log"
