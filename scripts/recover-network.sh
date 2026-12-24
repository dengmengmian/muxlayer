#!/usr/bin/env bash
# MuxLayer network recovery / diagnostics helper (last-resort safety net).
#
# By default this script is READ-ONLY: it prints the current network state,
# any product or test transaction journals, and the commands you can use to
# restore only settings owned by MuxLayer or by a test transaction.
#
#   bash scripts/recover-network.sh                    # diagnostics only
#   bash scripts/recover-network.sh --apply            # restore owned journals
#   bash scripts/recover-network.sh --apply --journal <txn.json>
#   bash scripts/recover-network.sh --capture-baseline <file> # read-only baseline
#   bash scripts/recover-network.sh --verify-baseline <file>  # read-only diff
#   bash scripts/recover-network.sh --state-dir <dir>  # custom state dir
#
# Safety properties:
#   - baseline capture/verification and diagnostics never modify network state;
#   - --apply restores only journals written before a MuxLayer/test transaction
#     changed settings, never guessed defaults;
#   - never assumes a particular proxy/DNS baseline or a particular Wi-Fi
#     service; every value comes from a journal written before modification;
#   - never edits proxy, PAC, auto-discovery, bypass or DNS settings without a
#     journal;
#   - restores only fields that still equal what the owning transaction wrote;
#     a third party's settings are reported as a conflict and left untouched;
#   - does not kill MuxLayer or unrelated processes; quit the test app first;
#   - repeated --apply runs are idempotent.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOOL="$ROOT/scripts/network_transaction.py"
APPLY=0
STATE_DIR="${MUXLAYER_NETWORK_STATE_DIR:-$HOME/Library/Application Support/com.mengmian.agentgate/network}"
NETWORKSETUP_BIN="${MUXLAYER_NETWORKSETUP_BIN:-}"
EXTRA_JOURNAL=""
CAPTURE_BASELINE=""
VERIFY_BASELINE=""

usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) APPLY=1; shift ;;
    --state-dir) STATE_DIR="${2:?missing directory}"; shift 2 ;;
    --journal) EXTRA_JOURNAL="${2:?missing journal path}"; shift 2 ;;
    --networksetup-bin) NETWORKSETUP_BIN="${2:?missing binary path}"; shift 2 ;;
    --capture-baseline) CAPTURE_BASELINE="${2:?missing baseline path}"; shift 2 ;;
    --verify-baseline) VERIFY_BASELINE="${2:?missing baseline path}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [[ -n "$CAPTURE_BASELINE" && -n "$VERIFY_BASELINE" ]]; then
  echo "--capture-baseline and --verify-baseline cannot be combined" >&2
  exit 2
fi
if [[ "$APPLY" -eq 1 && ( -n "$CAPTURE_BASELINE" || -n "$VERIFY_BASELINE" ) ]]; then
  echo "--apply cannot be combined with baseline capture/verification" >&2
  exit 2
fi

if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required for journal-based recovery" >&2
  exit 2
fi

tool() {
  if [[ -n "$NETWORKSETUP_BIN" ]]; then
    python3 "$TOOL" --networksetup-bin "$NETWORKSETUP_BIN" "$@"
  else
    python3 "$TOOL" "$@"
  fi
}

TEST_TXN_DIR="$STATE_DIR/test-transactions"
PRODUCT_JOURNAL="$STATE_DIR/system-proxy-journal.json"

diagnose() {
  echo "== MuxLayer network diagnostics (read-only) =="
  echo "state dir: $STATE_DIR"
  echo
  echo "-- current proxy / PAC / auto-discovery snapshot (all active services) --"
  tool snapshot
  echo
  echo "-- product system-proxy journal --"
  if [[ -f "$PRODUCT_JOURNAL" ]]; then
    tool product-journal --journal "$PRODUCT_JOURNAL"
  else
    echo "none ($PRODUCT_JOURNAL not found)"
  fi
  echo
  echo "-- test transaction journals --"
  local found=0
  if [[ -d "$TEST_TXN_DIR" ]]; then
    for journal in "$TEST_TXN_DIR"/txn-*.json; do
      [[ -e "$journal" ]] || continue
      found=1
      echo "journal: $journal"
      tool status --journal "$journal"
    done
  fi
  [[ "$found" -eq 0 ]] && echo "none"
  if [[ -n "$EXTRA_JOURNAL" ]]; then
    echo "explicit journal: $EXTRA_JOURNAL"
    [[ -e "$EXTRA_JOURNAL" ]] && tool status --journal "$EXTRA_JOURNAL" || echo "missing"
  fi
  echo
  echo "-- system summary (read-only) --"
  echo "[scutil proxy]"
  scutil --proxy 2>/dev/null | grep -E 'HTTPEnable|HTTPProxy|HTTPPort|HTTPSEnable|HTTPSProxy|HTTPSPort|SOCKSEnable|SOCKSProxy|SOCKSPort|ProxyAutoConfigEnable|ProxyAutoDiscoveryEnable' || true
  echo "[dns]"
  scutil --dns 2>/dev/null | grep -m4 nameserver || true
  echo "[default routes]"
  netstat -rn -f inet 2>/dev/null | grep -E '^default' || true
  echo "[utun interfaces]"
  ifconfig 2>/dev/null | grep -E '^utun[0-9]+:' || true
  echo "[MuxLayer-related processes]"
  pgrep -lf 'MuxLayer|agentgate-serve|TransparentProxy' 2>/dev/null | head -20 || true
  echo "[system extensions]"
  systemextensionsctl list 2>/dev/null | grep -E 'mengmian|activated enabled' | head -10 || true
  echo
  echo "No settings were modified. To restore journals owned by MuxLayer/test transactions:"
  echo "  bash scripts/recover-network.sh --apply --state-dir \"$STATE_DIR\""
  echo "If a conflict is reported, another application changed that field; this script leaves it untouched."
  echo "Capture the read-only host baseline before any authorized network test:"
  echo "  bash scripts/recover-network.sh --capture-baseline <file>"
}

# Read-only snapshot used before an authorized host network test. It records
# the host state as observed; it never writes proxy, DNS or route settings.
write_baseline() {
  local target="$1"
  {
    echo "# MuxLayer host network baseline (read-only capture)"
    echo "## proxy-pac-snapshot"
    tool snapshot || true
    echo "## scutil-proxy"
    scutil --proxy 2>/dev/null | grep -E 'HTTPEnable|HTTPProxy|HTTPPort|HTTPSEnable|HTTPSProxy|HTTPSPort|SOCKSEnable|SOCKSProxy|SOCKSPort|ProxyAutoConfigEnable|ProxyAutoConfigURLString|ProxyAutoDiscoveryEnable' | sort || true
    echo "## dns"
    scutil --dns 2>/dev/null | grep -E 'resolver #|nameserver|search domain|if_index' || true
    echo "## routes-v4"
    netstat -rn -f inet 2>/dev/null | awk '$1=="Destination" || $1=="default" || $1 ~ /\// || /^Routing tables/ || /^Internet/ {print}' | sed -E 's/[[:space:]]+[0-9]+$//' || true
    echo "## routes-v6"
    netstat -rn -f inet6 2>/dev/null | awk '$1=="Destination" || $1=="default" || $1 ~ /\// || /^Routing tables/ || /^Internet/ {print}' | sed -E 's/[[:space:]]+[0-9]+$//' || true
    echo "## interfaces"
    ifconfig -a 2>/dev/null | grep -E '^[a-z0-9]+:|inet |inet6 |status:|media:' || true
    echo "## system-extensions"
    systemextensionsctl list 2>/dev/null || true
    echo "## muxlayer-processes"
    pgrep -lf 'MuxLayer|agentgate-serve|TransparentProxy' 2>/dev/null | sort || true
  } > "$target"
}

capture_baseline() {
  local target="$1"
  mkdir -p "$(dirname "$target")"
  local tmp
  tmp="$(mktemp "${TMPDIR:-/tmp}/muxlayer-baseline.XXXXXX")" || return 1
  write_baseline "$tmp"
  chmod 600 "$tmp" 2>/dev/null || true
  mv "$tmp" "$target"
  echo "Baseline captured (read-only, 0600): $target"
}

verify_baseline() {
  local baseline="$1"
  [[ -f "$baseline" ]] || {
    echo "Missing baseline file: $baseline" >&2
    return 2
  }
  local tmp
  tmp="$(mktemp "${TMPDIR:-/tmp}/muxlayer-baseline-check.XXXXXX")" || return 1
  write_baseline "$tmp"
  local rc=0
  if ! diff -u "$baseline" "$tmp"; then
    echo "Baseline differences detected above. This check is read-only; nothing was changed." >&2
    rc=1
  else
    echo "Current read-only network baseline matches $baseline"
  fi
  rm -f "$tmp"
  return "$rc"
}

apply_journals() {
  local rc=0
  local found=0
  if [[ -n "$EXTRA_JOURNAL" ]]; then
    found=1
    echo "== restore test transaction: $EXTRA_JOURNAL =="
    tool restore --journal "$EXTRA_JOURNAL" || rc=$?
  fi
  if [[ -f "$PRODUCT_JOURNAL" ]]; then
    found=1
    echo "== restore product system-proxy journal =="
    local product_rc=0
    tool product-journal --journal "$PRODUCT_JOURNAL" --apply || product_rc=$?
    if [[ "$product_rc" -ne 0 ]]; then
      echo "product journal restore did not complete (rc=$product_rc); journal kept for review" >&2
      [[ "$rc" -eq 0 ]] && rc="$product_rc"
    fi
  fi
  if [[ -d "$TEST_TXN_DIR" ]]; then
    for journal in "$TEST_TXN_DIR"/txn-*.json; do
      [[ -e "$journal" ]] || continue
      found=1
      echo "== restore test transaction: $journal =="
      local txn_rc=0
      tool restore --journal "$journal" || txn_rc=$?
      if [[ "$txn_rc" -ne 0 ]]; then
        echo "test transaction restore did not complete (rc=$txn_rc); journal kept for review" >&2
        [[ "$rc" -eq 0 ]] && rc="$txn_rc"
      fi
    done
  fi
  if [[ "$found" -eq 0 ]]; then
    echo "No journals found under $STATE_DIR; no network settings were changed and no defaults were guessed."
    return 0
  fi
  echo "== verification: current snapshot after restore attempts =="
  tool snapshot
  return "$rc"
}

if [[ -n "$VERIFY_BASELINE" ]]; then
  verify_baseline "$VERIFY_BASELINE"
  exit $?
fi

if [[ -n "$CAPTURE_BASELINE" ]]; then
  capture_baseline "$CAPTURE_BASELINE"
  exit $?
fi

if [[ "$APPLY" -eq 0 ]]; then
  diagnose
  exit 0
fi

apply_journals
exit $?
