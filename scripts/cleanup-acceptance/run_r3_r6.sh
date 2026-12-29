#!/bin/bash
# Run R3–R6 desktop acceptance scenarios against the isolated debug app.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
source "${R7_ENV:-scripts/cleanup-acceptance/r7env.sh}"
LOG_DIR="$R3_LAB/evidence/logs"
mkdir -p "$LOG_DIR"
run() {
  local mod="$1"; shift
  echo "=== $mod $* ==="
  python3 "scripts/cleanup-acceptance/$mod" "$@" 2>&1 | tee "$LOG_DIR/${mod%.py}-$*.log" | grep -E "^(==|FAIL|Traceback|TimeoutError|RuntimeError|IndexError)"
}
run s_r3.py 01 02 03 04 05 06 07 08
run s_r4.py 01 03 02 04
run s_r5_disk.py 01 02
run s_r5_large.py 01 02
run s_r5_dupes.py 01 02
run s_r6.py 01 02
echo DONE
