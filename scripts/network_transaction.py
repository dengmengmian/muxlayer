#!/usr/bin/env python3
"""Transactional, journal-backed system network changes for isolated tests.

Product code owns its own system-proxy transaction. This helper gives test
tooling the same guarantees without hardcoding the user's baseline:

  * snapshot every network service (proxies, PAC, auto discovery, bypass, DNS)
    before touching anything;
  * write a 0600 journal recording the original state, the values this
    transaction owns, the network service identity, owner process identity,
    stage and recovery result;
  * spawn an independent detached watchdog that restores on owner death,
    including SIGKILL / closed test windows;
  * restore only fields that still equal what this transaction wrote; a third
    party's change is reported as a conflict and never overwritten;
  * repeated restores are idempotent and serialized by a lock file.

`--networksetup-bin` (or MUXLAYER_NETWORKSETUP_BIN) allows tests to exercise
all of this against a mock without touching the real machine network.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import signal
import stat
import subprocess
import sys
import tempfile
import time
import uuid

PRODUCT_DIR_NAME = "test-transactions"
PRODUCT_LOCK = "system-proxy-recovery.lock"
PROXY_STATE_COMMAND = {
    "web": "-setwebproxystate",
    "secure_web": "-setsecurewebproxystate",
    "socks": "-setsocksfirewallproxystate",
}
DEFAULT_NETWORKSETUP = "/usr/sbin/networksetup"
DEFAULT_HEARTBEAT_TIMEOUT_S = float(os.environ.get("MUXLAYER_TXN_HEARTBEAT_TIMEOUT_SECONDS", "120"))
DEFAULT_MAX_DURATION_S = float(os.environ.get("MUXLAYER_TXN_MAX_DURATION_SECONDS", "1800"))


def now_ms() -> int:
    return int(time.time() * 1000)


def bin_path(args) -> str:
    return args.networksetup_bin or os.environ.get("MUXLAYER_NETWORKSETUP_BIN") or DEFAULT_NETWORKSETUP


def run_networksetup(bin, argv, check=True, *, timeout=None):
    proc = subprocess.run([bin, *argv], capture_output=True, text=True, timeout=timeout)
    if check and proc.returncode != 0:
        raise RuntimeError(
            f"networksetup {' '.join(argv)} failed rc={proc.returncode}: {proc.stderr.strip() or proc.stdout.strip()}"
        )
    return proc


# ── process identity ────────────────────────────────────────────────

def process_identity(pid: int):
    """Return a stable process start identity (lstart text) or None if dead/zombie."""
    if pid <= 0:
        return None
    proc = subprocess.run(
        ["/bin/ps", "-p", str(pid), "-o", "lstart=,stat="],
        capture_output=True,
        text=True,
    )
    out = proc.stdout.strip()
    if proc.returncode != 0 or not out:
        return None
    parts = out.split()
    if len(parts) < 2:
        return None
    state = parts[-1]
    if state.startswith("Z"):
        return None
    return " ".join(parts[:-1])


# ── parsing networksetup output ─────────────────────────────────────

def parse_bool_flag(text: str) -> bool:
    return text.strip().lower() in ("yes", "on", "1", "true")


def parse_proxy_output(text: str) -> dict:
    setting = {"enabled": False, "host": "", "port": 0, "authenticated": False}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, _, value = line.partition(":")
        key = key.strip().lower()
        value = value.strip()
        if key == "enabled":
            setting["enabled"] = parse_bool_flag(value)
        elif key == "server":
            setting["host"] = value
        elif key == "port":
            try:
                setting["port"] = int(value)
            except ValueError:
                setting["port"] = 0
        elif key == "authenticated proxy enabled":
            setting["authenticated"] = parse_bool_flag(value)
    return setting


def parse_auto_proxy_output(text: str) -> dict:
    result = {"enabled": False, "url": ""}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, _, value = line.partition(":")
        key = key.strip().lower()
        value = value.strip()
        if key == "url":
            result["url"] = value
        elif key == "enabled":
            result["enabled"] = parse_bool_flag(value)
    return result


def parse_auto_discovery_output(text: str) -> bool:
    for line in text.splitlines():
        if ":" in line:
            _, _, value = line.partition(":")
            return parse_bool_flag(value)
    return False


def parse_bypass_output(text: str) -> list:
    trimmed = text.strip()
    if not trimmed or "there aren't any bypass" in trimmed.lower():
        return []
    return [line.strip() for line in trimmed.splitlines() if line.strip()]


def parse_dns_output(text: str) -> list:
    trimmed = text.strip()
    if not trimmed or "there aren't any dns servers" in trimmed.lower():
        return []
    return [line.strip() for line in trimmed.splitlines() if line.strip()]


SERVICE_READERS = {
    "web": ("-getwebproxy", parse_proxy_output),
    "secure_web": ("-getsecurewebproxy", parse_proxy_output),
    "socks": ("-getsocksfirewallproxy", parse_proxy_output),
    "auto_proxy": ("-getautoproxyurl", parse_auto_proxy_output),
    "auto_discovery": ("-getproxyautodiscovery", parse_auto_discovery_output),
    "bypass": ("-getproxybypassdomains", parse_bypass_output),
    "dns": ("-getdnsservers", parse_dns_output),
}


def service_snapshot(bin, service: str, progress=None, fields=None) -> dict:
    result = {"service": service}
    for name, (command, parse) in SERVICE_READERS.items():
        if fields is not None and name not in fields:
            continue
        result[name] = parse(run_networksetup(bin, [command, service]).stdout)
        if progress:
            progress()
    return result


def current_snapshot(bin, progress=None, verify_changes=None) -> dict:
    services = run_networksetup(bin, ["-listallnetworkservices"]).stdout.splitlines()
    if progress:
        progress()
    result = {"services": []}
    for line in services:
        name = line.strip()
        if not name or name.startswith("An asterisk") or name.startswith("*"):
            continue
        fields = None if verify_changes is None else {
            change["field"] for change in verify_changes if change["service"] == name
        }
        result["services"].append(service_snapshot(bin, name, progress, fields))
    return result


def find_service(snapshot: dict, name: str):
    for svc in snapshot["services"]:
        if svc["service"] == name:
            return svc
    return None


# ── equality / ownership helpers ────────────────────────────────────

def proxy_equal(left: dict, right: dict) -> bool:
    if bool(left.get("enabled")) != bool(right.get("enabled")):
        return False
    if bool(left.get("authenticated")) != bool(right.get("authenticated")):
        return False
    if not left.get("enabled"):
        return True
    return left.get("host") == right.get("host") and int(left.get("port") or 0) == int(right.get("port") or 0)


def field_equal(section: str, left, right) -> bool:
    if section in ("web", "secure_web", "socks"):
        return proxy_equal(left or {}, right or {})
    if section == "auto_proxy":
        return bool(left.get("enabled")) == bool(right.get("enabled")) and (
            not left.get("enabled") or left.get("url") == right.get("url")
        )
    return left == right


def owned_fields_for_proxy_off(svc: dict, disable_dns=None):
    """Return (owned dict, planned write operations) for a proxy-off transaction."""
    owned = {}
    ops = []
    for name, state_command in PROXY_STATE_COMMAND.items():
        current = svc[name]
        if current.get("authenticated") and current.get("enabled"):
            # Credentials cannot be read back; never rewrite an authenticated proxy.
            continue
        if current.get("enabled"):
            owned[name] = {"enabled": False, "host": current.get("host", ""), "port": int(current.get("port") or 0), "authenticated": False}
            ops.append((state_command, svc["service"], "off"))
    if svc["auto_proxy"].get("enabled"):
        owned["auto_proxy"] = {"enabled": False, "url": svc["auto_proxy"].get("url", "")}
        ops.append(("-setautoproxystate", svc["service"], "off"))
    if svc["auto_discovery"]:
        owned["auto_discovery"] = False
        ops.append(("-setproxyautodiscovery", svc["service"], "off"))
    if disable_dns is not None:
        owned["dns"] = list(disable_dns)
        if disable_dns:
            ops.append(("-setdnsservers", svc["service"], *disable_dns))
        else:
            ops.append(("-setdnsservers", svc["service"], "Empty"))
    return owned, ops


def write_journal(path: pathlib.Path, journal: dict):
    path.parent.mkdir(parents=True, exist_ok=True)
    data = json.dumps(journal, ensure_ascii=False, indent=2).encode()
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "wb") as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
        os.replace(tmp, path)
    finally:
        pathlib.Path(tmp).unlink(missing_ok=True)


def read_regular_file(path: pathlib.Path) -> str:
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd) as source:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f"not a regular file: {path}")
        return source.read()


def read_journal(path: pathlib.Path) -> dict:
    return json.loads(read_regular_file(path))


def lock_is_active(path: pathlib.Path) -> bool:
    raw = read_regular_file(path)
    if path.name == PRODUCT_LOCK:
        # The desktop uses pid:start_us. Conservatively block recovery for a
        # live PID even if its exact start time cannot be confirmed.
        pid, started = raw.strip().split(":")
        if int(pid) <= 0 or int(started) < 0:
            raise ValueError("invalid desktop recovery lock")
        return process_identity(int(pid)) is not None
    info = json.loads(raw)
    if int(info["pid"]) <= 0 or not info["started"]:
        raise ValueError("invalid test transaction lock")
    return process_identity(int(info["pid"])) == info["started"]


class RecoveryBusy(RuntimeError):
    pass


class Lock:
    def __init__(self, path: pathlib.Path):
        self.path = path

    def __enter__(self):
        desktop = self.path.name == PRODUCT_LOCK
        # Publish the fully written identity exclusively. A peer must never
        # mistake an empty, newly created lock for a malformed owner.
        fd, tmp = tempfile.mkstemp(dir=self.path.parent, prefix=f".{self.path.name}.")
        try:
            with os.fdopen(fd, "w") as output:
                if desktop:
                    # Zero asks the desktop to check PID liveness.
                    output.write(f"{os.getpid()}:0")
                else:
                    json.dump({"pid": os.getpid(), "started": process_identity(os.getpid())}, output)
            for _ in range(2):
                try:
                    os.link(tmp, self.path)
                    return self
                except FileExistsError:
                    try:
                        active = lock_is_active(self.path)
                    except FileNotFoundError:
                        continue
                    if active:
                        raise RecoveryBusy(f"another recovery is running (lock {self.path})")
                    self.path.unlink(missing_ok=True)
            raise RecoveryBusy(f"could not acquire lock {self.path}")
        finally:
            pathlib.Path(tmp).unlink(missing_ok=True)

    def __exit__(self, *_exc):
        self.path.unlink(missing_ok=True)


# ── restore ─────────────────────────────────────────────────────────

def restore_proxy_field(bin, service: str, section: str, original: dict):
    base = {"web": ("-setwebproxy", "-setwebproxystate"),
            "secure_web": ("-setsecurewebproxy", "-setsecurewebproxystate"),
            "socks": ("-setsocksfirewallproxy", "-setsocksfirewallproxystate")}[section]
    host = original.get("host", "")
    port = int(original.get("port") or 0)
    if original.get("authenticated"):
        raise RuntimeError(f"{service} {section}: authenticated proxy cannot be restored safely")
    if host and port > 0:
        run_networksetup(bin, [base[0], service, host, str(port)])
    run_networksetup(bin, [base[1], service, "on" if original.get("enabled") else "off"])


def restore_field(bin, service: str, section: str, original):
    if section in ("web", "secure_web", "socks"):
        restore_proxy_field(bin, service, section, original)
    elif section == "auto_proxy":
        # Both transaction types only toggle PAC and never own its URL.
        run_networksetup(bin, ["-setautoproxystate", service, "on" if original.get("enabled") else "off"])
    elif section == "auto_discovery":
        run_networksetup(bin, ["-setproxyautodiscovery", service, "on" if original else "off"])
    elif section == "dns":
        argv = ["-setdnsservers", service, *(original if original else ["Empty"])]
        run_networksetup(bin, argv)
    else:
        raise RuntimeError(f"unknown field {section}")


def restore_transaction(
    journal_path: pathlib.Path, bin: str, by: str = "caller", txn_id: str | None = None,
    *, watchdog_owner=None, apply_error=None,
) -> int | None:
    """Return 0 restored/no-op, 2 conflict, 3 failure, None to resume monitoring."""
    with Lock(journal_path.with_suffix(".lock")):
        if not journal_path.exists() and not journal_path.is_symlink():
            return 0
        journal = read_journal(journal_path)
        if (journal.get("ownership") != "test-environment" or not journal.get("txn_id")
                or not isinstance(journal.get("changes"), list)):
            raise ValueError("expected a test transaction journal")
        if txn_id and journal.get("txn_id") != txn_id:
            print(json.dumps({
                "ok": True, "stage": "skipped", "reason": "txn_id_mismatch",
                "txn_id": journal.get("txn_id"),
            }, ensure_ascii=False))
            return 0
        if journal.get("stage") == "restored":
            journal_path.unlink(missing_ok=True)
            return 0
        if watchdog_owner is not None:
            # A progress update can win the lock after the watchdog's first read.
            reason = watchdog_reason(journal, *watchdog_owner)
            if reason is None:
                return None
            by = f"watchdog:{reason}"
        if apply_error is not None:
            journal["apply_error"] = apply_error
        current = current_snapshot(bin)
        conflicts = []
        restored = 0
        for change in journal.get("changes", []):
            service = change["service"]
            section = change["field"]
            original = change["original"]
            owned = change["owned"]
            svc = find_service(current, service)
            if svc is None:
                conflicts.append({"service": service, "field": section, "reason": "network service no longer exists"})
                continue
            now_value = svc[section]
            if field_equal(section, now_value, original):
                continue
            if now_value != owned:
                conflicts.append({"service": service, "field": section, "reason": "changed by another application", "current": now_value})
                continue
            try:
                if section in PROXY_STATE_COMMAND:
                    # Test transactions only flipped the switch. Restoring the
                    # full endpoint would also overwrite dormant proxy edits.
                    run_networksetup(bin, [PROXY_STATE_COMMAND[section], service, "on" if original["enabled"] else "off"])
                else:
                    restore_field(bin, service, section, original)
                restored += 1
            except Exception as error:  # noqa: BLE001 - recorded in journal for the user
                conflicts.append({"service": service, "field": section, "reason": str(error)})
        after = current_snapshot(bin)
        verify_failed = []
        for change in journal.get("changes", []):
            if any(c["service"] == change["service"] and c["field"] == change["field"] for c in conflicts):
                continue
            svc = find_service(after, change["service"])
            if svc is None or not field_equal(change["field"], svc[change["field"]], change["original"]):
                verify_failed.append({"service": change["service"], "field": change["field"]})
        journal["restored_at_ms"] = now_ms()
        journal["restored_by"] = by
        journal["restored_fields"] = restored
        if conflicts or verify_failed:
            journal["stage"] = "conflict" if conflicts else "restore_failed"
            journal["conflicts"] = conflicts if conflicts else verify_failed
            journal["recovery_result"] = (
                "not restored; conflicting fields were left untouched" if conflicts else "restore verification failed"
            )
            write_journal(journal_path, journal)
            print(json.dumps({"ok": False, "stage": journal["stage"], "conflicts": journal["conflicts"]}, ensure_ascii=False))
            return 2 if conflicts else 3
        journal["stage"] = "restored"
        journal["conflicts"] = []
        journal["recovery_result"] = "restored" if restored else "no changes"
        write_journal(journal_path, journal)
        journal_path.unlink(missing_ok=True)
        print(json.dumps({"ok": True, "stage": "restored", "restored_fields": restored, "by": by}, ensure_ascii=False))
        return 0


def apply_transaction(
    bin: str,
    journal_dir: pathlib.Path,
    operations: dict,
    owner_pid: int,
    heartbeat_timeout_ms: int | None = None,
    max_duration_ms: int | None = None,
) -> dict:
    original = current_snapshot(bin)
    journal_id = uuid.uuid4().hex
    path = journal_dir / f"txn-{journal_id}.json"
    created_at_ms = now_ms()
    if heartbeat_timeout_ms is None:
        heartbeat_timeout_ms = int(DEFAULT_HEARTBEAT_TIMEOUT_S * 1000)
    if max_duration_ms is None:
        max_duration_ms = int(DEFAULT_MAX_DURATION_S * 1000)
    changes = []
    planned_ops = []
    for svc in original["services"]:
        disable_dns = operations.get("dns", {}).get(svc["service"])
        owned, ops = owned_fields_for_proxy_off(svc, disable_dns=disable_dns)
        for field, value in owned.items():
            changes.append({"service": svc["service"], "field": field, "original": svc[field], "owned": value})
        planned_ops.extend(ops)
    journal = {
        "version": 1,
        "txn_id": f"test-{journal_id}",
        "ownership": "test-environment",
        "created_at_ms": created_at_ms,
        "heartbeat_ms": created_at_ms,
        "heartbeat_timeout_ms": heartbeat_timeout_ms,
        "max_duration_ms": max_duration_ms,
        "owner_pid": owner_pid,
        "owner_started": process_identity(owner_pid),
        "stage": "prepared",
        "original": original,
        "changes": changes,
        "recovery_result": None,
        "conflicts": [],
    }
    journal_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(journal_dir, 0o700)
    write_journal(path, journal)
    # Spawn the detached recovery watchdog before any network setting changes.
    watchdog = subprocess.Popen(
        [sys.executable, str(pathlib.Path(__file__).resolve()), "_watchdog",
         "--journal", str(path), "--txn-id", journal["txn_id"], "--owner-pid", str(owner_pid),
         "--owner-started", journal["owner_started"] or "",
         "--networksetup-bin", bin],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        start_new_session=True, close_fds=True,
    )
    journal["watchdog_pid"] = watchdog.pid

    def progress(stage="applying", op=None):
        # Only successful writes and completed verification reads renew the lease.
        result = heartbeat_journal(
            path, journal["txn_id"], stage=stage, watchdog_pid=watchdog.pid,
            setter=(bin, list(op)) if op else None,
        )
        if not result["ok"]:
            raise RuntimeError(f"transaction no longer active: {result['error']}")
        journal["stage"] = stage
        journal["heartbeat_ms"] = result["heartbeat_ms"]

    try:
        progress()
        for op in planned_ops:
            progress(op=op)
        # Only these fields are compared below. Full inventory remains mandatory
        # for the initial baseline, recovery and standalone diagnostics.
        after = current_snapshot(bin, progress, verify_changes=changes)
        mismatches = []
        for change in changes:
            svc = find_service(after, change["service"])
            if svc is None or not field_equal(change["field"], svc[change["field"]], change["owned"]):
                mismatches.append(change)
        if mismatches:
            raise RuntimeError(f"post-apply verification failed for {len(mismatches)} field(s)")
        progress("applied")
    except Exception as error:  # noqa: BLE001 - roll back and record
        # Never republish our local copy after a concurrent recovery.
        code = restore_transaction(
            path, bin, by="apply-rollback", txn_id=journal["txn_id"], apply_error=str(error),
        )
        if code != 0:
            raise
        raise RuntimeError(f"transaction apply failed and was rolled back: {error}") from error
    return journal, path


# ── product journal restore (read-only diagnostics / apply) ─────────

def product_matches_snapshot(svc: dict, snap: dict) -> bool:
    if snap.get("service") != svc["service"]:
        return False
    for name in ("web", "secure_web", "socks"):
        if not proxy_equal(svc[name], snap.get(name, {})):
            return False
    if svc["auto_proxy"] != snap["auto_proxy"]:
        return False
    return svc["auto_discovery"] == bool(snap.get("auto_discovery"))


def restore_product_journal(
    journal_path: pathlib.Path, bin: str, apply: bool, txn_id: str | None = None
) -> int:
    if not journal_path.exists() and not journal_path.is_symlink():
        print(json.dumps({"ok": True, "journal": False, "detail": "no product journal"}))
        return 0
    try:
        journal = read_journal(journal_path)
        snapshot = journal["snapshot"]
        target = journal["target"]
        service = snapshot["service"]
        if txn_id and journal.get("txn_id") != txn_id:
            print(json.dumps({
                "ok": True, "skipped": True, "reason": "txn_id_mismatch",
                "txn_id": journal.get("txn_id"),
            }, ensure_ascii=False))
            return 0
        if (journal.get("ownership") != "muxlayer.product.system-proxy" or not journal.get("txn_id")
                or target.get("host") != "127.0.0.1" or type(target.get("port")) is not int
                or not 0 < target["port"] <= 65535):
            raise ValueError("invalid product journal ownership or target")
        for name in PROXY_STATE_COMMAND:
            setting = snapshot[name]
            if (not isinstance(setting["enabled"], bool) or not isinstance(setting["authenticated"], bool)
                    or not isinstance(setting["host"], str) or type(setting["port"]) is not int
                    or not 0 <= setting["port"] <= 65535
                    or (setting["enabled"] and not (setting["host"] and setting["port"]))):
                raise ValueError(f"invalid {name} proxy snapshot")
        if (not isinstance(service, str) or not service.strip()
                or not isinstance(snapshot["auto_proxy"]["enabled"], bool)
                or not isinstance(snapshot["auto_proxy"]["url"], str)
                or not isinstance(snapshot["auto_discovery"], bool)):
            raise ValueError("invalid service or automatic proxy snapshot")
    except Exception as error:  # noqa: BLE001
        print(json.dumps({"ok": False, "error": f"invalid journal: {error}"}))
        return 2
    identity = {
        "txn_id": journal.get("txn_id", ""),
        "owner_pid": journal.get("owner_pid", 0),
        "owner_started_us": journal.get("owner_started_us", 0),
        "stage": journal.get("stage", "legacy"),
        "service": service,
        "target": target,
        "snapshot": snapshot,
    }
    if not apply:
        print(json.dumps({"ok": True, "journal": True, "identity": identity}, ensure_ascii=False))
        return 0
    with Lock(journal_path.with_name(PRODUCT_LOCK)):
        if read_journal(journal_path) != journal:
            raise RuntimeError("product journal changed before recovery")
        current = current_snapshot(bin)
        svc = find_service(current, service)
        if svc is None:
            print(json.dumps({"ok": False, "error": f"network service {service} no longer exists"}))
            return 2
        if product_matches_snapshot(svc, snapshot):
            journal_path.unlink(missing_ok=True)
            print(json.dumps({"ok": True, "restored": True, "detail": "already equal to snapshot"}))
            return 0
        if any(snapshot.get(name, {}).get("authenticated") and snapshot.get(name, {}).get("enabled") for name in ("web", "secure_web", "socks")):
            print(json.dumps({"ok": False, "error": "authenticated proxy snapshot cannot be restored safely"}))
            return 3
        # A failed write can leave a mix of target, original and foreign
        # settings. A journal stage never proves ownership of a field.
        endpoint = {"enabled": True, "host": target["host"], "port": target["port"], "authenticated": False}
        owned = {
            "web": endpoint, "secure_web": endpoint, "socks": endpoint,
            "auto_proxy": {"enabled": False, "url": snapshot["auto_proxy"]["url"]},
            "auto_discovery": False,
        }
        conflicts = []
        try:
            for field, expected in owned.items():
                original = snapshot[field]
                current_value = svc[field]
                if current_value == original or (field in ("web", "secure_web", "socks")
                                                 and proxy_equal(current_value, original)):
                    continue
                if current_value != expected:
                    conflicts.append(field)
                    continue
                restore_field(bin, service, field, original)
        except Exception as error:  # noqa: BLE001
            print(json.dumps({"ok": False, "error": f"restore failed: {error}"}))
            return 3
        if conflicts:
            print(json.dumps({"ok": False, "conflict": True, "fields_left_untouched": conflicts}))
            return 2
        after = current_snapshot(bin)
        svc_after = find_service(after, service)
        if svc_after is None or not product_matches_snapshot(svc_after, snapshot):
            print(json.dumps({"ok": False, "error": "restore verification failed"}))
            return 3
        if read_journal(journal_path) != journal:
            raise RuntimeError("product journal changed during recovery")
        journal_path.unlink(missing_ok=True)
        print(json.dumps({"ok": True, "restored": True, "service": service}))
        return 0


def heartbeat_journal(
    journal_path: pathlib.Path, txn_id: str | None = None, *, stage=None, watchdog_pid=None, setter=None,
) -> dict:
    with Lock(journal_path.with_suffix(".lock")):
        if not journal_path.exists():
            return {"ok": False, "error": "journal_missing"}
        journal = read_journal(journal_path)
        if txn_id and journal.get("txn_id") != txn_id:
            return {"ok": False, "error": "txn_id_mismatch"}
        if journal.get("stage") not in ("prepared", "applying", "applied"):
            return {"ok": False, "error": "transaction_not_active"}
        now = now_ms()
        deadline = journal["created_at_ms"] + journal["max_duration_ms"]
        if now >= deadline:
            return {"ok": False, "error": "max_duration_exceeded"}
        if stage is not None:
            if setter is not None:
                # Serialize a single bounded mutation with recovery. On timeout
                # subprocess.run kills and reaps the command before unlocking.
                expires = journal["heartbeat_ms"] + journal["heartbeat_timeout_ms"]
                remaining = min(deadline, expires) - now
                if remaining <= 0:
                    return {"ok": False, "error": "heartbeat_timeout"}
                run_networksetup(*setter, timeout=remaining / 1000)
                now = now_ms()
                if now >= deadline:
                    return {"ok": False, "error": "max_duration_exceeded"}
            journal["stage"] = stage
            journal["watchdog_pid"] = watchdog_pid
        journal["heartbeat_ms"] = now
        write_journal(journal_path, journal)
        return {"ok": True, "txn_id": journal.get("txn_id"), "heartbeat_ms": journal["heartbeat_ms"]}


# ── CLI ─────────────────────────────────────────────────────────────

def default_journal_dir() -> pathlib.Path:
    return pathlib.Path.home() / "Library/Application Support/com.mengmian.agentgate/network" / PRODUCT_DIR_NAME


def watchdog_reason(journal, owner_pid, expected):
    identity = process_identity(owner_pid)
    if identity is None or (expected is not None and identity != expected):
        return "owner_exit"
    now = now_ms()
    created = int(journal.get("created_at_ms") or now)
    heartbeat = int(journal.get("heartbeat_ms") or created)
    heartbeat_timeout = int(journal.get("heartbeat_timeout_ms") or 0)
    max_duration = int(journal.get("max_duration_ms") or 0)
    if max_duration > 0 and now - created >= max_duration:
        return "max_duration_exceeded"
    if heartbeat_timeout > 0 and now - heartbeat >= heartbeat_timeout:
        return "heartbeat_timeout"
    return None


def watchdog_main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--journal", required=True)
    parser.add_argument("--txn-id", required=True)
    parser.add_argument("--owner-pid", type=int, required=True)
    parser.add_argument("--owner-started", default="")
    parser.add_argument("--networksetup-bin", default=DEFAULT_NETWORKSETUP)
    args = parser.parse_args(argv)
    journal_path = pathlib.Path(args.journal)
    owner = (args.owner_pid, args.owner_started or None)
    while journal_path.exists():
        try:
            journal = read_journal(journal_path)
        except Exception:  # noqa: BLE001 - journal being replaced; re-check next tick
            time.sleep(0.1)
            continue
        if journal.get("txn_id") != args.txn_id:
            return 0
        if watchdog_reason(journal, *owner) is not None:
            try:
                result = restore_transaction(
                    journal_path, args.networksetup_bin, txn_id=args.txn_id, watchdog_owner=owner,
                )
                if result is not None:
                    return result
            except RecoveryBusy:
                # Another writer may be publishing progress or restoring.
                time.sleep(0.1)
                continue
            except Exception as error:  # noqa: BLE001
                print(
                    json.dumps({"ok": False, "stage": "watchdog_error", "error": str(error)}),
                    file=sys.stderr,
                )
                return 3
        time.sleep(0.1)
    return 0


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv and argv[0] == "_watchdog":
        return watchdog_main(argv[1:])
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--networksetup-bin", default=None)
    sub = parser.add_subparsers(dest="command", required=True)

    snap = sub.add_parser("snapshot", help="read-only snapshot of all services")
    snap.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)

    begin = sub.add_parser("begin", help="snapshot, journal, watchdog and apply isolated changes")
    begin.add_argument("--journal-dir", default=None)
    begin.add_argument("--owner-pid", type=int, default=None)
    begin.add_argument("--dns", action="append", default=[], help="service=server1,server2 or service=Empty")
    begin.add_argument("--heartbeat-timeout", type=float, default=DEFAULT_HEARTBEAT_TIMEOUT_S,
                        help="seconds without heartbeat before watchdog restores")
    begin.add_argument("--max-duration", type=float, default=DEFAULT_MAX_DURATION_S,
                       help="absolute seconds before watchdog restores")
    begin.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)

    restore = sub.add_parser("restore", help="restore a test transaction (idempotent, conflict-aware)")
    restore.add_argument("--journal", required=True)
    restore.add_argument("--txn-id", default=None, help="only restore this transaction id")
    restore.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)

    beat = sub.add_parser("heartbeat", help="refresh a test transaction heartbeat")
    beat.add_argument("--journal", required=True)
    beat.add_argument("--txn-id", default=None)
    beat.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)

    status = sub.add_parser("status", help="read-only transaction status")
    status.add_argument("--journal", required=True)
    status.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)

    product = sub.add_parser("product-journal", help="read-only inspect or restore the product proxy journal")
    product.add_argument("--journal", required=True)
    product.add_argument("--apply", action="store_true")
    product.add_argument("--txn-id", default=None, help="only restore this transaction id")
    product.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)

    run = sub.add_parser("run", help="apply changes, run a command, then restore")
    run.add_argument("--journal-dir", default=None)
    run.add_argument("--owner-pid", type=int, default=None)
    run.add_argument("--dns", action="append", default=[])
    run.add_argument("--heartbeat-timeout", type=float, default=DEFAULT_HEARTBEAT_TIMEOUT_S,
                        help="seconds without heartbeat before watchdog restores")
    run.add_argument("--max-duration", type=float, default=DEFAULT_MAX_DURATION_S,
                       help="absolute seconds before watchdog restores")
    run.add_argument("--networksetup-bin", dest="networksetup_bin_sub", default=None)
    run.add_argument("child_command", nargs=argparse.REMAINDER)

    args = parser.parse_args(argv)
    if args.networksetup_bin_sub:
        args.networksetup_bin = args.networksetup_bin_sub
    bin = bin_path(args)

    if args.command == "snapshot":
        print(json.dumps({"ok": True, "snapshot": current_snapshot(bin)}, ensure_ascii=False, indent=2))
        return 0
    if args.command == "status":
        path = pathlib.Path(args.journal)
        if not path.exists():
            print(json.dumps({"ok": True, "journal": False}))
            return 0
        journal = read_journal(path)
        print(json.dumps({"ok": True, "journal": journal}, ensure_ascii=False, indent=2))
        return 0
    if args.command == "heartbeat":
        try:
            result = heartbeat_journal(pathlib.Path(args.journal), txn_id=args.txn_id)
        except Exception as error:  # noqa: BLE001 - surfaced to the operator
            result = {"ok": False, "error": str(error)}
        print(json.dumps(result, ensure_ascii=False))
        return 0 if result.get("ok") else 2
    if args.command == "restore":
        try:
            return restore_transaction(
                pathlib.Path(args.journal), bin, by="manual", txn_id=args.txn_id
            )
        except Exception as error:  # noqa: BLE001 - surfaced to the operator
            print(json.dumps({"ok": False, "stage": "restore_error", "error": str(error)}, ensure_ascii=False))
            return 4
    if args.command == "product-journal":
        try:
            return restore_product_journal(
                pathlib.Path(args.journal), bin, apply=args.apply, txn_id=args.txn_id
            )
        except Exception as error:  # noqa: BLE001 - surfaced to the operator
            print(json.dumps({"ok": False, "stage": "restore_error", "error": str(error)}, ensure_ascii=False))
            return 4
    if args.command in ("begin", "run"):
        journal_dir = pathlib.Path(args.journal_dir) if args.journal_dir else default_journal_dir()
        # `begin` returns immediately, so its owner is the calling test script
        # (parent process); `run` stays alive as the owner while the command runs.
        default_owner = os.getppid() if args.command == "begin" else os.getpid()
        owner = args.owner_pid or default_owner
        if process_identity(owner) is None:
            print(json.dumps({"ok": False, "error": f"owner process {owner} is not alive"}))
            return 2
        if args.heartbeat_timeout < 0.001 or args.max_duration < 0.001:
            parser.error("--heartbeat-timeout and --max-duration must be at least 1 ms")
        operations = {"dns": {}}
        for item in args.dns:
            if "=" not in item:
                parser.error("--dns expects service=server1,server2")
            service, _, servers = item.partition("=")
            operations["dns"][service.strip()] = [] if servers.strip().lower() == "empty" else [s.strip() for s in servers.split(",") if s.strip()]
        try:
            journal, journal_path = apply_transaction(
                bin, journal_dir, operations, owner,
                heartbeat_timeout_ms=int(args.heartbeat_timeout * 1000),
                max_duration_ms=int(args.max_duration * 1000),
            )
        except Exception as error:  # noqa: BLE001
            print(json.dumps({"ok": False, "error": str(error)}, ensure_ascii=False))
            return 1
        if args.command == "begin":
            print(json.dumps({"ok": True, "journal": str(journal_path), "txn_id": journal["txn_id"], "applied": True}, ensure_ascii=False))
            return 0
        command = args.child_command
        if command and command[0] == "--":
            command = command[1:]
        if not command:
            parser.error("run needs a command after --")
        child = subprocess.Popen(command)
        code = 1
        # Refresh the journal heartbeat while the child is alive so the
        # watchdog only fires when the runner is actually gone or stalled.
        heartbeat_timeout = float(journal.get("heartbeat_timeout_ms") or 2000) / 1000.0
        interval = max(0.05, min(1.0, heartbeat_timeout / 4.0))
        last_heartbeat = 0.0
        try:
            while True:
                try:
                    exit_code = child.poll()
                except Exception:  # noqa: BLE001
                    exit_code = None
                if exit_code is not None:
                    code = exit_code
                    break
                now = time.monotonic()
                if now - last_heartbeat >= interval:
                    try:
                        heartbeat_journal(journal_path, txn_id=journal.get("txn_id"))
                    except Exception as error:  # noqa: BLE001 - surfaced below
                        print(
                            f"heartbeat failed: {error}",
                            file=sys.stderr,
                        )
                    last_heartbeat = now
                time.sleep(0.05)
        except KeyboardInterrupt:
            child.terminate()
            try:
                child.wait(timeout=5)
            except Exception:  # noqa: BLE001 - force stop after grace period
                child.kill()
            code = 130
        finally:
            restore_code = restore_transaction(journal_path, bin, by="runner", txn_id=journal["txn_id"])
            if restore_code != 0 and code == 0:
                code = restore_code
        return code
    return 2


if __name__ == "__main__":
    sys.exit(main())
