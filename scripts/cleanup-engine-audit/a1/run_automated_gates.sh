#!/bin/bash
# Batch A.1 automated gate runner (macOS/Linux). Uses --offline and does not
# install toolchains or change user configuration.
set -uo pipefail
REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$REPO"
status=0
run() {
  echo "== $* =="
  if ! "$@"; then status=1; fi
}
run env RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-cleanup --offline --no-fail-fast
run env RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-index --offline --no-fail-fast
run bash -c 'cd src-tauri && RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test --test cleanup_r9_unified_test --offline'
run env RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline
run ./node_modules/.bin/tsc --noEmit
run ./node_modules/.bin/vitest run src/store/cleanupScan.test.ts src/store/cleanup.test.ts src/store/cleanupR3.test.ts src/lib/cleanupFormat.test.ts src/types/cleanup.test.ts src/components/cleanup src/pages/cleanup
exit $status
