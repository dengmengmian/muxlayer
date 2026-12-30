#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../../../.."
source "${R7_ENV:-scripts/cleanup-acceptance/r7env.sh}"
LAB="$R3_LAB"
LOG_DIR="$LAB/evidence/logs"; mkdir -p "$LOG_DIR"
run() { local name="$1"; shift; echo "=== $name ==="; python3 "scripts/cleanup-acceptance/$name" "$@" 2>&1 | tee "$LOG_DIR/${name%.py}-$*.log" | grep -E "^(==|FAIL|Traceback|TimeoutError|RuntimeError|IndexError|AssertionError)"; }
run s_ui.py
run s_quarantine_history.py
run s_cross.py
run s_sfltool.py
run s_stability.py
echo ALL_DONE
