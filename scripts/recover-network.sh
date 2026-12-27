#!/usr/bin/env bash
# MuxLayer network recovery / diagnostics helper (last-resort safety net).
#
# By default this script is READ-ONLY: it prints the current network state,
# any product or test transaction journals, and the commands you can use to
# restore only settings owned by MuxLayer or by a test transaction.
#
#   bash scripts/recover-network.sh                    # diagnostics only
#   bash scripts/recover-network.sh --preflight        # read-only recovery permission checks
#   bash scripts/recover-network.sh --apply            # restore owned journals + connectivity check
#   bash scripts/recover-network.sh --apply --emergency --skip-connectivity-check
#     Run as the desktop user. Includes all owned product and test journals.
#   bash scripts/recover-network.sh --apply --journal <txn.json>
#   bash scripts/recover-network.sh --apply --txn-id <txn_id> # restore one transaction only
#   bash scripts/recover-network.sh --apply --skip-connectivity-check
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
#   - quit MuxLayer first. Only --emergency may stop the verified native
#     helper owning the current transaction, never other apps or VPNs;
#   - repeated --apply runs are idempotent.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOOL="$ROOT/scripts/network_transaction.py"
APPLY=0
EMERGENCY=0
PREFLIGHT=0
STATE_DIR="${MUXLAYER_NETWORK_STATE_DIR:-$HOME/Library/Application Support/com.mengmian.agentgate/network}"
NETWORKSETUP_BIN="${MUXLAYER_NETWORKSETUP_BIN:-}"
EXTRA_JOURNAL=""
CAPTURE_BASELINE=""
VERIFY_BASELINE=""
TXN_ID=""
SKIP_CONNECTIVITY="${MUXLAYER_RECOVERY_SKIP_CONNECTIVITY:-0}"
CONNECTIVITY_PROBES="${MUXLAYER_RECOVERY_PROBES:-https://www.baidu.com https://www.apple.com}"

usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "${BASH_SOURCE[0]}"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) APPLY=1; shift ;;
    --emergency) EMERGENCY=1; shift ;;
    --state-dir) STATE_DIR="${2:?missing directory}"; shift 2 ;;
    --journal) EXTRA_JOURNAL="${2:?missing journal path}"; shift 2 ;;
    --networksetup-bin) NETWORKSETUP_BIN="${2:?missing binary path}"; shift 2 ;;
    --capture-baseline) CAPTURE_BASELINE="${2:?missing baseline path}"; shift 2 ;;
    --verify-baseline) VERIFY_BASELINE="${2:?missing baseline path}"; shift 2 ;;
    --preflight) PREFLIGHT=1; shift ;;
    --txn-id) TXN_ID="${2:?missing transaction id}"; shift 2 ;;
    --skip-connectivity-check) SKIP_CONNECTIVITY=1; shift ;;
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
if [[ "$PREFLIGHT" -eq 1 && ( "$APPLY" -eq 1 || -n "$CAPTURE_BASELINE" || -n "$VERIFY_BASELINE" ) ]]; then
  echo "--preflight is read-only and cannot be combined with apply/baseline operations" >&2
  exit 2
fi
if [[ -n "$TXN_ID" && "$APPLY" -ne 1 ]]; then
  echo "--txn-id only applies together with --apply" >&2
  exit 2
fi

if [[ "$EMERGENCY" -eq 1 && ( "$EUID" -eq 0 || "$APPLY" -ne 1 || -n "$TXN_ID" || -n "$EXTRA_JOURNAL" ||
      -n "${MUXLAYER_NATIVE_TUN_JOURNAL+x}" || -n "${MUXLAYER_TUN_HELPER_BIN+x}" ) ]]; then
  echo "--emergency requires a desktop user, --apply, fixed native paths and no transaction selector" >&2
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
NATIVE_TUN_JOURNAL="${MUXLAYER_NATIVE_TUN_JOURNAL:-/Library/Application Support/MuxLayer/native-tun-journal.json}"
NATIVE_TUN_HELPER="${MUXLAYER_TUN_HELPER_BIN:-/usr/local/libexec/muxlayer/muxlayer-tun-helper}"

test_transactions_inspectable() {
  [[ "$(journal_state "$TEST_TXN_DIR")" == missing ]] && return 0
  if [[ -L "$TEST_TXN_DIR" || ! -d "$TEST_TXN_DIR" || ! -r "$TEST_TXN_DIR" || ! -x "$TEST_TXN_DIR" ]]; then
    echo "unsafe or unreadable test transaction directory: $TEST_TXN_DIR" >&2
    return 1
  fi
}

diagnose() {
  echo "== MuxLayer network diagnostics (read-only) =="
  echo "state dir: $STATE_DIR"
  echo
  echo "-- current proxy / PAC / auto-discovery snapshot (all active services) --"
  tool snapshot
  echo
  echo "-- product system-proxy journal --"
  case "$(journal_state "$PRODUCT_JOURNAL")" in
    present) tool product-journal --journal "$PRODUCT_JOURNAL" ;;
    missing) echo "none ($PRODUCT_JOURNAL not found)" ;;
    unreadable) echo "unreadable ($PRODUCT_JOURNAL); do not assume none" ;;
  esac
  echo
  echo "-- native TUN journal --"
  native_tun_summary "$NATIVE_TUN_JOURNAL"
  echo
  echo "-- test transaction journals --"
  local found=0
  if ! test_transactions_inspectable; then
    found=1
  elif [[ -d "$TEST_TXN_DIR" ]]; then
    for journal in "$TEST_TXN_DIR"/txn-*.json; do
      [[ -e "$journal" || -L "$journal" ]] || continue
      found=1
      echo "journal: $journal"
      if [[ -L "$journal" || ! -f "$journal" || ! -r "$journal" ]]; then
        echo "unsafe or unreadable journal"
      else
        tool status --journal "$journal"
      fi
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

# Distinguishes a genuinely missing journal from one whose parent directory
# cannot be inspected (for example the root-only helper state dir when this
# script runs as a regular user). Reporting "none" on EACCES would hide a
# pending takeover transaction.
journal_state() {
  local journal="$1" state
  state="$(python3 - "$journal" <<'PYSTATE' 2>/dev/null
import os, sys
try:
    os.lstat(sys.argv[1])
except FileNotFoundError:
    print("missing")
except OSError:
    print("unreadable")
else:
    print("present")
PYSTATE
)"
  case "$state" in
    present|missing|unreadable) printf '%s\n' "$state" ;;
    *) printf 'unreadable\n' ;;
  esac
}

native_tun_validate() {
  local journal="$1"
  [[ -e "$journal" ]] || return 0
  [[ -f "$journal" && ! -L "$journal" ]] || return 1
  python3 - "$journal" <<'PYNATIVE'
import json, os, sys
path = sys.argv[1]
try:
    mode = os.stat(path).st_mode & 0o777
    if mode & 0o077:
        raise PermissionError(f"permissions {oct(mode)} are too broad; expected 0600")
    data = json.load(open(path))
except Exception as error:
    print(f"native TUN journal invalid or unreadable: {error}", file=sys.stderr)
    sys.exit(1)
if not isinstance(data, dict) or not str(data.get("txn_id", "")).strip():
    print("native TUN journal missing txn_id", file=sys.stderr)
    sys.exit(1)
stage = data.get("stage")
if stage not in ("applying", "applied", "restoring", "conflict"):
    print(f"native TUN journal has unknown stage: {stage!r}", file=sys.stderr)
    sys.exit(1)
PYNATIVE
}

native_tun_summary() {
  local journal="$1" state
  state="$(journal_state "$journal")"
  if [[ "$state" == "missing" ]]; then
    echo "none ($journal not found)"
    return 0
  fi
  if [[ "$state" == "unreadable" ]]; then
    echo "unreadable (cannot inspect $journal: permission denied; use a verified native helper; do not assume none)"
    return 0
  fi
  if [[ -L "$journal" || ! -f "$journal" ]]; then
    echo "unsafe journal path (symlink or non-regular file): refusing to apply ($journal)"
    return 0
  fi
  if ! native_tun_validate "$journal"; then
    echo "journal invalid; leaving untouched ($journal)"
    return 0
  fi
  python3 - "$journal" "$NATIVE_TUN_HELPER" <<'PYNATIVE'
import json, os, sys
path = sys.argv[1]
data = json.load(open(path))
mode = oct(os.stat(path).st_mode & 0o777)
print(
    "journal: %s txn=%s ifname=%s stage=%s owner_pid=%s owner_started=%s routes=%d conflicts=%d mode=%s"
    % (
        path,
        data.get("txn_id"),
        data.get("ifname"),
        data.get("stage"),
        data.get("owner_pid"),
        data.get("owner_started"),
        len(data.get("routes") or []),
        len(data.get("conflicts") or []),
        mode,
    )
)
print(f"to recover: sudo {sys.argv[2]} --recover --journal \"{path}\" (signed helper required)")
PYNATIVE
}

native_recovery_hint() {
  local journal="$NATIVE_TUN_JOURNAL"
  local recovery_args=(--recover --journal "$journal")
  [[ -n "$TXN_ID" ]] && recovery_args+=(--txn-id "$TXN_ID")
  printf '  sudo %q' "$NATIVE_TUN_HELPER" >&2
  printf ' %q' "${recovery_args[@]}" >&2
  printf '\n' >&2
}

restore_native_tun_journal() {
  local journal="$NATIVE_TUN_JOURNAL"
  local state
  state="$(journal_state "$journal")"
  if [[ "$state" == "missing" ]]; then
    return 0
  fi
  if [[ "$state" == "unreadable" ]]; then
    native_recovery_hint
    echo "native TUN journal cannot be inspected ($journal): permission denied; use a verified native helper; refusing to assume there is no journal" >&2
    return 3
  fi
  if [[ -L "$journal" || ! -f "$journal" ]]; then
    echo "native TUN journal is a symlink or non-regular file; refusing to touch $journal" >&2
    return 3
  fi
  if ! native_tun_validate "$journal"; then
    echo "native TUN journal failed validation; refusing to guess or edit it: $journal" >&2
    return 3
  fi
  local journal_txn
  journal_txn="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("txn_id",""))' "$journal")"
  if [[ -n "$TXN_ID" && "$TXN_ID" != "$journal_txn" ]]; then
    echo "native TUN journal txn $journal_txn does not match --txn-id $TXN_ID; leaving it untouched"
    return 0
  fi
  if [[ ! -x "$NATIVE_TUN_HELPER" || "$(id -u)" -ne 0 ]]; then
    if [[ ! -x "$NATIVE_TUN_HELPER" ]]; then
      echo "native TUN recovery requires the signed helper; restore that helper first" >&2
    else
      echo "native TUN route recovery requires root" >&2
    fi
    native_recovery_hint
    return 3
  fi
  echo "== restore native TUN journal: $journal (txn $journal_txn) =="
  local recovery_args=(--recover --journal "$journal")
  [[ -n "$TXN_ID" ]] && recovery_args+=(--txn-id "$TXN_ID")
  "$NATIVE_TUN_HELPER" "${recovery_args[@]}"
}

# Read-only snapshot used before an authorized host network test. It records
# the host state as observed; it never writes proxy, DNS or route settings.
write_baseline() {
  local target="$1"
  {
    echo "# MuxLayer host network baseline (read-only capture)"
    echo "## proxy-pac-snapshot"
    tool snapshot || return 1
    echo "## scutil-proxy"
    scutil --proxy | awk '/HTTPEnable|HTTPProxy|HTTPPort|HTTPSEnable|HTTPSProxy|HTTPSPort|SOCKSEnable|SOCKSProxy|SOCKSPort|ProxyAutoConfigEnable|ProxyAutoConfigURLString|ProxyAutoDiscoveryEnable/' | sort || return 1
    echo "## dns"
    scutil --dns | awk '/resolver #|nameserver|search domain|if_index/' || return 1
    echo "## routes-v4"
    netstat -rn -f inet | awk '$1=="Destination" || $1=="default" || $1 ~ /\// || /^Routing tables/ || /^Internet/ {print}' | sed -E 's/[[:space:]]+[0-9]+$//' || return 1
    echo "## routes-v6"
    netstat -rn -f inet6 | awk '$1=="Destination" || $1=="default" || $1 ~ /\// || /^Routing tables/ || /^Internet/ {print}' | sed -E 's/[[:space:]]+[0-9]+$//' || return 1
    echo "## interfaces"
    # Kernel interface listing order is not stable across reads; sort the
    # extracted fields so --verify-baseline compares real state, not ordering.
    ifconfig -a | grep -E '^[a-z0-9]+:|inet |inet6 |status:|media:' | LC_ALL=C sort || return 1
    echo "## system-extensions"
    systemextensionsctl list || return 1
    echo "## muxlayer-processes"
    /bin/ps -axo pid=,comm= | awk '/MuxLayer|muxlayer-tun-|agentgate-serve|TransparentProxy/' | sort || return 1
  } > "$target"
}

preflight() {
  echo "== Recovery preflight (read-only) =="
  local rc=0
  local cmd
  for cmd in python3 networksetup scutil curl dscacheutil; do
    if command -v "$cmd" >/dev/null 2>&1; then
      echo "  $cmd: ok ($(command -v "$cmd"))"
    else
      echo "  $cmd: MISSING"
      rc=1
    fi
  done
  if [[ -n "$NETWORKSETUP_BIN" ]]; then
    if [[ -x "$NETWORKSETUP_BIN" ]]; then
      echo "  networksetup override: ok ($NETWORKSETUP_BIN)"
    else
      echo "  networksetup override: NOT EXECUTABLE ($NETWORKSETUP_BIN)"
      rc=1
    fi
  fi
  if id -Gn 2>/dev/null | tr ' ' '\n' | grep -qx admin; then
    echo "  administrator group: yes"
  else
    echo "  administrator group: NO (networksetup changes may require an administrator account)"
    rc=1
  fi
  local probe_dir="$STATE_DIR"
  while [[ ! -e "$probe_dir" && "$probe_dir" != "/" && "$probe_dir" != "." ]]; do
    probe_dir="$(dirname "$probe_dir")"
  done
  if [[ -d "$probe_dir" && -w "$probe_dir" ]]; then
    echo "  journal state dir writable: yes ($STATE_DIR)"
  else
    echo "  journal state dir writable: NO ($STATE_DIR)"
    rc=1
  fi
  case "$(journal_state "$PRODUCT_JOURNAL")" in
    present)
      if tool product-journal --journal "$PRODUCT_JOURNAL" >/dev/null; then
        echo "  product journal: present ($PRODUCT_JOURNAL)"
      else
        echo "  product journal: INVALID ($PRODUCT_JOURNAL)"
        rc=1
      fi ;;
    unreadable)
      echo "  product journal: UNKNOWN (cannot inspect $PRODUCT_JOURNAL)"
      rc=1 ;;
    missing) echo "  product journal: none" ;;
  esac
  local journal
  if ! test_transactions_inspectable; then
    rc=1
  else
    for journal in "$TEST_TXN_DIR"/txn-*.json; do
      [[ -e "$journal" || -L "$journal" ]] || continue
      if [[ -L "$journal" || ! -f "$journal" || ! -r "$journal" ]] || ! tool status --journal "$journal" >/dev/null; then
        echo "  test transaction: unsafe or unreadable ($journal)"
        rc=1
      else
        echo "  test transaction: present ($journal)"
      fi
    done
  fi
  local native_state
  native_state="$(journal_state "$NATIVE_TUN_JOURNAL")"
  if [[ "$native_state" == "unreadable" ]]; then
    echo "  native TUN journal: UNKNOWN (cannot inspect $NATIVE_TUN_JOURNAL: permission denied; use a verified native helper)"
    rc=1
  elif [[ "$native_state" == "present" ]]; then
    if [[ -L "$NATIVE_TUN_JOURNAL" || ! -f "$NATIVE_TUN_JOURNAL" ]]; then
      echo "  native TUN journal: UNSAFE (symlink or non-regular): $NATIVE_TUN_JOURNAL"
      rc=1
    elif native_tun_validate "$NATIVE_TUN_JOURNAL"; then
      echo "  native TUN journal: valid ($NATIVE_TUN_JOURNAL)"
    else
      echo "  native TUN journal: INVALID (will not be applied): $NATIVE_TUN_JOURNAL"
      rc=1
    fi
  else
    echo "  native TUN journal: none"
  fi
  if [[ -x "$NATIVE_TUN_HELPER" ]]; then
    echo "  native TUN helper: present ($NATIVE_TUN_HELPER)"
    if [[ "$(id -u)" -ne 0 ]]; then
      echo "  native TUN helper recovery requires root: use --apply --emergency as the desktop user to recover all owned journals"
    fi
  else
    echo "  native TUN helper: not installed (native TUN recovery will report BLOCKED if a journal exists)"
    if [[ "$native_state" == present ]]; then
      rc=1
    fi
  fi
  local active_locks=0
  local lock_file
  for lock_file in "$STATE_DIR"/test-transactions/*.lock "$STATE_DIR"/*.lock; do
    [[ -e "$lock_file" || -L "$lock_file" ]] || continue
    if ! python3 -B - "$lock_file" "$ROOT/scripts" <<'PYLOCK'
import pathlib, sys
sys.path.insert(0, sys.argv[2])
from network_transaction import lock_is_active
try:
    sys.exit(int(lock_is_active(pathlib.Path(sys.argv[1]))))
except (OSError, ValueError, KeyError, TypeError) as error:
    sys.exit(f"unsafe or unreadable recovery lock: {error}")
PYLOCK
    then
      echo "  active recovery lock: $lock_file"
      active_locks=$((active_locks + 1))
      rc=1
    fi
  done
  if [[ "$active_locks" -eq 0 ]]; then
    echo "  active recovery locks: none"
  fi
  if [[ "$rc" -eq 0 ]]; then
    echo "preflight: PASS"
  else
    echo "preflight: FAIL"
  fi
  return "$rc"
}

connectivity_check() {
  if [[ "$SKIP_CONNECTIVITY" == "1" ]]; then
    echo "[connectivity] skipped (--skip-connectivity-check)"
    return 0
  fi
  echo "[connectivity]"
  if ! command -v curl >/dev/null 2>&1; then
    echo "  curl unavailable; real connectivity was not verified"
    echo "connectivity: UNKNOWN"
    return 1
  fi
  local failures=0
  local url output code
  for url in $CONNECTIVITY_PROBES; do
    output="$(curl -sS -o /dev/null --connect-timeout 5 --max-time 8 -w '%{http_code} %{time_total}' "$url" 2>&1)" || true
    code="${output%% *}"
    case "$code" in
      2[0-9][0-9]|3[0-9][0-9])
        echo "  $url -> OK (HTTP $code, ${output#* }s)"
        ;;
      *)
        echo "  $url -> FAILED ($output)"
        failures=1
        ;;
    esac
  done
  if [[ "$failures" -eq 0 ]]; then
    echo "connectivity: OK"
  else
    echo "connectivity: FAILED"
  fi
  return "$failures"
}

capture_baseline() {
  local target="$1"
  mkdir -p "$(dirname "$target")" || return 1
  [[ ! -d "$target" ]] || return 1
  local tmp
  tmp="$(mktemp "$target.XXXXXX")" || return 1
  if ! write_baseline "$tmp" || ! chmod 600 "$tmp" || ! mv "$tmp" "$target"; then
    rm -f "$tmp"
    echo "Baseline capture failed; previous baseline preserved." >&2
    return 1
  fi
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
  if ! write_baseline "$tmp"; then
    rm -f "$tmp"
    echo "Cannot verify baseline: network snapshot failed." >&2
    return 1
  fi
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

emergency_native() {
  native_result=helper_missing_or_journal_unreadable
  # Never elevate this user-owned script, Python transaction data or a custom binary.
  if [[ ! -e "$NATIVE_TUN_HELPER" && ! -L "$NATIVE_TUN_HELPER" ]]; then
    if [[ "$1" == missing ]]; then
      echo "No native TUN journal or installed helper."
      return 0
    fi
    # The system journal directory is normally root-only. Distinguish ENOENT
    # from denied access or an unsafe file even after a clean uninstall.
    /usr/bin/sudo /usr/bin/python3 -I -S -c '
import os, sys
try:
    os.lstat("/Library/Application Support/MuxLayer/native-tun-journal.json")
except FileNotFoundError:
    sys.exit(0)
sys.exit("Native journal present but helper missing. Recovery incomplete.")
' || return 3
    echo "No native TUN journal or installed helper."
    return 0
  fi
  # The command must remain immutable to the caller during the sudo prompt.
  native_result=unsafe_path
  local component="$NATIVE_TUN_HELPER" mode
  while [[ -n "$component" ]]; do
    mode="$(/usr/bin/stat -f '%u:%OLp' "$component")" || return 3
    if [[ -L "$component" || ! "$mode" =~ ^0:[0-7][0145][0145]$ ]]; then
      echo "Untrusted native helper installation path. No elevation attempted." >&2
      return 3
    fi
    component="${component%/*}"
  done
  native_result=signature_rejected
  if [[ ! -f "$NATIVE_TUN_HELPER" || ! -x "$NATIVE_TUN_HELPER" || -L "$NATIVE_TUN_HELPER" ]] ||
      ! /usr/bin/codesign --verify --strict -R '=anchor apple generic and identifier "com.mengmian.agentgate.tun-helper" and certificate leaf[subject.OU] = "2X563CM9Y5"' "$NATIVE_TUN_HELPER"; then
    echo "Native helper not trusted. No elevated recovery attempted." >&2
    return 3
  fi
  native_result=helper_or_authorization_failed
  /usr/bin/sudo "$NATIVE_TUN_HELPER" --emergency-recover
}

# Log fixed stage labels only. Never persist subprocess output, settings,
# identifying paths, credentials, endpoint addresses or transaction contents.
record_emergency() {
  /usr/bin/python3 -I -S - "$@" <<'PYLOG'
import datetime, json, os, pathlib, stat, sys
folder = pathlib.Path.home() / "Library/Logs/MuxLayer-Recovery"
folder.mkdir(mode=0o700, parents=True, exist_ok=True)
meta = folder.lstat()
if not stat.S_ISDIR(meta.st_mode) or meta.st_uid != os.geteuid() or meta.st_mode & 0o077:
    sys.exit("unsafe diagnostics directory")
fd = os.open(folder / "events.jsonl", os.O_APPEND | os.O_WRONLY | os.O_CREAT |
             os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
with os.fdopen(fd, "a") as stream:
    meta = os.fstat(fd)
    if (not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.geteuid()
            or meta.st_nlink != 1 or meta.st_mode & 0o077):
        sys.exit("unsafe diagnostics file")
    event = dict(utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),
                 exit=int(sys.argv[1]), native=sys.argv[2], proxy=sys.argv[3],
                 test_journals=sys.argv[4], snapshot=sys.argv[5], connectivity=sys.argv[6])
    print(json.dumps(event), file=stream)
print("Recovery diagnostics: ~/Library/Logs/MuxLayer-Recovery/events.jsonl")
PYLOG
}

apply_journals() {
  local native_result=unknown proxy_result=none test_result=none snapshot_result=ok connectivity=skipped
  local rc=0
  local found=0
  local native_state
  native_state="$(journal_state "$NATIVE_TUN_JOURNAL")"
  if [[ "$EMERGENCY" -eq 1 ]]; then
    found=1
    if emergency_native "$native_state"; then
      native_result=ok
    else
      rc=$?
    fi
  elif [[ "$native_state" == "present" ]]; then
    found=1
    local native_rc=0
    restore_native_tun_journal || native_rc=$?
    if [[ "$native_rc" -ne 0 ]]; then
      echo "native TUN journal restore did not complete (rc=$native_rc); journal kept for review" >&2
      [[ "$rc" -eq 0 ]] && rc="$native_rc"
    fi
  elif [[ "$native_state" == "unreadable" ]]; then
    found=1
    native_recovery_hint
    echo "native TUN journal cannot be inspected ($NATIVE_TUN_JOURNAL): permission denied; use a verified native helper; not assuming absence" >&2
    [[ "$rc" -eq 0 ]] && rc=3
  fi
  if [[ -n "$EXTRA_JOURNAL" ]]; then
    found=1
    echo "== restore test transaction: $EXTRA_JOURNAL =="
    local extra_args=(restore --journal "$EXTRA_JOURNAL")
    [[ -n "$TXN_ID" ]] && extra_args+=(--txn-id "$TXN_ID")
    tool "${extra_args[@]}" || rc=$?
  fi
  local product_state
  product_state="$(journal_state "$PRODUCT_JOURNAL")"
  if [[ "$product_state" == "unreadable" ]]; then
    found=1
    proxy_result=unreadable
    echo "product journal cannot be inspected ($PRODUCT_JOURNAL); not assuming absence" >&2
    [[ "$rc" -eq 0 ]] && rc=3
  elif [[ "$product_state" == "present" ]]; then
    found=1
    echo "== restore product system-proxy journal =="
    proxy_result=ok
    local product_rc=0
    local product_args=(product-journal --journal "$PRODUCT_JOURNAL" --apply)
    [[ -n "$TXN_ID" ]] && product_args+=(--txn-id "$TXN_ID")
    tool "${product_args[@]}" || product_rc=$?
    if [[ "$product_rc" -ne 0 ]]; then
      proxy_result=restore_failed
      echo "product journal restore did not complete (rc=$product_rc); journal kept for review" >&2
      [[ "$rc" -eq 0 ]] && rc="$product_rc"
    fi
  fi
  if ! test_transactions_inspectable; then
    test_result=unreadable
    found=1
    [[ "$rc" -eq 0 ]] && rc=3
  elif [[ -d "$TEST_TXN_DIR" ]]; then
    for journal in "$TEST_TXN_DIR"/txn-*.json; do
      [[ -e "$journal" || -L "$journal" ]] || continue
      found=1
      echo "== restore test transaction: $journal =="
      [[ "$test_result" == none ]] && test_result=ok
      local txn_rc=0
      local txn_args=(restore --journal "$journal")
      [[ -n "$TXN_ID" ]] && txn_args+=(--txn-id "$TXN_ID")
      tool "${txn_args[@]}" || txn_rc=$?
      if [[ "$txn_rc" -ne 0 ]]; then
        test_result=restore_failed
        echo "test transaction restore did not complete (rc=$txn_rc); journal kept for review" >&2
        [[ "$rc" -eq 0 ]] && rc="$txn_rc"
      fi
    done
  fi
  if [[ "$found" -eq 0 ]]; then
    echo "No journals found under $STATE_DIR; no network settings were changed and no defaults were guessed."
  else
    echo "== verification: current snapshot after restore attempts =="
    if ! tool snapshot; then
      snapshot_result=failed
      echo "recovery verification failed: cannot read network snapshot" >&2
      [[ "$rc" -eq 0 ]] && rc=1
    fi
  fi
  local conn_rc=0
  connectivity_check || conn_rc=$?
  if [[ "$rc" -eq 0 && "$conn_rc" -ne 0 ]]; then
    rc="$conn_rc"
  fi
  if [[ "$EMERGENCY" -eq 1 ]]; then
    if [[ "$SKIP_CONNECTIVITY" != 1 ]]; then
      if [[ "$conn_rc" -eq 0 ]]; then connectivity=ok; else connectivity=failed; fi
    fi
    record_emergency "$rc" "$native_result" "$proxy_result" "$test_result" "$snapshot_result" "$connectivity" ||
      echo "Recovery diagnostic log unavailable. Preserve the terminal error." >&2
  fi
  return "$rc"
}

if [[ "$PREFLIGHT" -eq 1 ]]; then
  preflight
  exit $?
fi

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
