#!/usr/bin/env python3
"""Isolated tests for scripts/network_transaction.py using a mock networksetup.

Never touches the real system network configuration.
"""
import copy
import importlib.util
import json
import os
import pathlib
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
TOOL = ROOT / "scripts" / "network_transaction.py"
MOCK = ROOT / "scripts" / "tests" / "mock_networksetup.py"


def load_transaction_module():
    spec = importlib.util.spec_from_file_location("network_transaction", TOOL)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


transaction = load_transaction_module()
process_identity = transaction.process_identity


def base_state():
    return {
        "services": {
            "Wi-Fi": {
                "web": {"enabled": True, "host": "127.0.0.1", "port": 7898, "authenticated": False},
                "secure_web": {"enabled": True, "host": "127.0.0.1", "port": 7898, "authenticated": False},
                "socks": {"enabled": True, "host": "127.0.0.1", "port": 7898, "authenticated": False},
                "auto_proxy": {"enabled": False, "url": ""},
                "auto_discovery": False,
                "bypass": ["127.0.0.1", "*.local", "192.168/16"],
                "dns": ["223.5.5.5", "119.29.29.29"],
            },
            "USB LAN": {
                "web": {"enabled": True, "host": "10.0.0.1", "port": 3128, "authenticated": False},
                "secure_web": {"enabled": False, "host": "10.0.0.2", "port": 8443, "authenticated": False},
                "socks": {"enabled": False, "host": "", "port": 0, "authenticated": False},
                "auto_proxy": {"enabled": True, "url": "http://pac.example.test/proxy.pac"},
                "auto_discovery": True,
                "bypass": [],
                "dns": ["1.1.1.1"],
            },
        },
        "fail": [],
        "fail_when_off": [],
    }


class TransactionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="muxlayer-txn-test-"))
        self.state_path = self.tmp / "state.json"
        self.journal_dir = self.tmp / "journals"
        self.state = base_state()
        self.write_state(self.state)
        self.env = os.environ.copy()
        self.env["MOCK_NETWORKSETUP_STATE"] = str(self.state_path)
        # Hard guard: never let a test fall back to the real networksetup.
        self.env["MUXLAYER_NETWORKSETUP_BIN"] = str(MOCK)

    def tearDown(self):
        self.write_state(self.state)
        for child in getattr(self, "children", []):
            try:
                child.kill()
                child.wait(timeout=2)
            except Exception:
                pass
            for stream in (child.stdout, child.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except Exception:
                        pass
        subprocess.run(["rm", "-rf", str(self.tmp)], check=False)

    def write_state(self, state):
        self.state_path.write_text(json.dumps(state))

    def read_state(self):
        return json.loads(self.state_path.read_text())

    def run_tool(self, *args, check=False, timeout=20):
        # Keep the global option before any subcommand so `run ... -- cmd`
        # remainder arguments never swallow the mock path.
        proc = subprocess.run(
            [sys.executable, str(TOOL), "--networksetup-bin", str(MOCK), *args],
            env=self.env, capture_output=True, text=True, timeout=timeout,
        )
        if check and proc.returncode != 0:
            raise AssertionError(f"tool failed rc={proc.returncode}: {proc.stdout}\n{proc.stderr}")
        return proc

    def begin(self):
        proc = self.run_tool(
            "begin", "--journal-dir", str(self.journal_dir),
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        payload = json.loads(proc.stdout)
        return pathlib.Path(payload["journal"])

    def test_write_journal_preserves_existing_temporary_path(self):
        target = self.tmp / "network.json"
        other = target.with_suffix(".json.tmp")
        other.write_text("other pending writer")
        transaction.write_journal(target, {"txn_id": "txn-one"})
        self.assertTrue(other.exists(), "another writer lost its temporary file")
        self.assertEqual(other.read_text(), "other pending writer")
        self.assertEqual(json.loads(target.read_bytes()), {"txn_id": "txn-one"})
        self.assertEqual(target.stat().st_mode & 0o777, 0o600)

    def test_round_trip_restores_every_field_and_disables_during_run(self):
        during = self.tmp / "during.json"
        code = (
            "import json,os,pathlib;"
            f"s=json.loads(pathlib.Path({str(self.state_path)!r}).read_text());"
            f"pathlib.Path({str(during)!r}).write_text(json.dumps(s))"
        )
        before = self.read_state()
        proc = self.run_tool(
            "run", "--journal-dir", str(self.journal_dir), "--",
            sys.executable, "-c", code,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        # During the transaction all proxies/PAC/auto discovery are off, while
        # bypass lists and DNS are untouched.
        mid = json.loads(during.read_text())
        for name in ("Wi-Fi", "USB LAN"):
            svc = mid["services"][name]
            for field in ("web", "secure_web", "socks"):
                self.assertFalse(svc[field]["enabled"], (name, field))
            self.assertFalse(svc["auto_proxy"]["enabled"], name)
            self.assertFalse(svc["auto_discovery"], name)
            self.assertEqual(svc["dns"], before["services"][name]["dns"])
            self.assertEqual(svc["bypass"], before["services"][name]["bypass"])
        # After the run the mock state is byte-for-byte logically restored.
        self.assertEqual(self.read_state(), before)
        self.assertEqual(list(self.journal_dir.glob("txn-*.json")), [])

    def test_apply_failure_rolls_back_partial_writes(self):
        self.state = base_state()
        self.state["fail_when_off"] = ["-setsecurewebproxystate"]
        self.write_state(self.state)
        before = copy.deepcopy(self.state)
        proc = self.run_tool("begin", "--journal-dir", str(self.journal_dir))
        self.assertNotEqual(proc.returncode, 0, "apply must fail when a write fails")
        self.assertEqual(self.read_state(), before, "partial writes must be rolled back")
        self.assertEqual(list(self.journal_dir.glob("txn-*.json")), [])

    def test_sigkill_of_owner_restores_via_detached_watchdog(self):
        wrapper = self.tmp / "wrapper.py"
        wrapper.write_text(
            "import os, subprocess, sys, time\n"
            "me = os.getpid()\n"
            "print(me, flush=True)\n"
            "child = subprocess.Popen([sys.executable, " + repr(str(TOOL)) + ", 'run',\n"
            "    '--journal-dir', " + repr(str(self.journal_dir)) + ",\n"
            "    '--owner-pid', str(me),\n"
            "    '--networksetup-bin', " + repr(str(MOCK)) + ",\n"
            "    '--', sys.executable, '-c', 'import time; time.sleep(6)'])\n"
            "time.sleep(30)\n"
        )
        proc = subprocess.Popen(
            [sys.executable, str(wrapper)], env=self.env,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        self.children = [proc]
        owner_pid = int(proc.stdout.readline().strip())

        def wait_until(predicate, timeout=6.0):
            deadline = time.time() + timeout
            while time.time() < deadline:
                if predicate():
                    return True
                time.sleep(0.05)
            return predicate()

        # Wait until the transaction is applied (proxies off in the mock).
        def applied():
            try:
                state = self.read_state()
            except Exception:
                return False
            return all(
                not state["services"][name][field]["enabled"]
                for name in ("Wi-Fi", "USB LAN")
                for field in ("web", "secure_web", "socks")
            )
        self.assertTrue(wait_until(applied), "transaction was not applied")
        self.assertTrue(list(self.journal_dir.glob("txn-*.json")), "journal must exist")

        # Hard-kill the test script owner; the detached watchdog must restore.
        os.kill(owner_pid, signal.SIGKILL)
        proc.wait(timeout=3)
        restored = wait_until(lambda: self.read_state() == self.state, timeout=6.0)
        self.assertTrue(restored, f"watchdog did not restore: {self.read_state()}")
        self.assertTrue(wait_until(lambda: not list(self.journal_dir.glob("txn-*.json")), timeout=3.0))
        # Let the orphaned runner/sleep finish; its idempotent restore is a no-op.
        time.sleep(3.5)

    def test_third_party_change_survives_restore_and_is_recorded_as_conflict(self):
        before = copy.deepcopy(self.read_state())
        journal_path = self.begin()
        # Third party changes Wi-Fi web proxy while the test holds the rest.
        state = self.read_state()
        current = state["services"]["Wi-Fi"]["web"]
        third_party = {"enabled": True, "host": "127.0.0.1", "port": 9999, "authenticated": False}
        state["services"]["Wi-Fi"]["web"] = copy.deepcopy(third_party)
        self.write_state(state)

        proc = self.run_tool("restore", "--journal", str(journal_path))
        self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
        after = self.read_state()
        self.assertEqual(after["services"]["Wi-Fi"]["web"], third_party, "third-party change must be preserved")
        self.assertEqual(after["services"]["Wi-Fi"]["socks"], before["services"]["Wi-Fi"]["socks"])
        self.assertEqual(after["services"]["USB LAN"], before["services"]["USB LAN"])
        self.assertTrue(journal_path.exists())
        journal = json.loads(journal_path.read_text())
        self.assertEqual(journal["stage"], "conflict")
        self.assertTrue(any(c["service"] == "Wi-Fi" and c["field"] == "web" for c in journal["conflicts"]))

        # Repeating restore is idempotent and still reports the conflict.
        proc2 = self.run_tool("restore", "--journal", str(journal_path))
        self.assertEqual(proc2.returncode, 2)
        self.assertEqual(self.read_state()["services"]["Wi-Fi"]["web"], third_party)

        # Once the user restores the original value manually, restore cleans up.
        state["services"]["Wi-Fi"]["web"] = copy.deepcopy(before["services"]["Wi-Fi"]["web"])
        self.write_state(state)
        proc3 = self.run_tool("restore", "--journal", str(journal_path))
        self.assertEqual(proc3.returncode, 0, proc3.stdout + proc3.stderr)
        self.assertFalse(journal_path.exists())

    def test_restore_is_idempotent_and_locked(self):
        before = copy.deepcopy(self.read_state())
        journal_path = self.begin()
        lock_path = journal_path.with_suffix(".lock")
        lock_path.write_text(json.dumps({"pid": os.getpid(), "started": process_identity(os.getpid())}))
        busy = self.run_tool("restore", "--journal", str(journal_path))
        self.assertEqual(busy.returncode, 4, busy.stdout + busy.stderr)
        self.assertIn("another recovery is running", busy.stdout + busy.stderr)
        self.assertTrue(journal_path.exists())
        lock_path.unlink()
        first = self.run_tool("restore", "--journal", str(journal_path))
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        self.assertFalse(journal_path.exists())
        self.assertEqual(self.read_state(), before)
        second = self.run_tool("restore", "--journal", str(journal_path))
        self.assertEqual(second.returncode, 0, second.stdout + second.stderr)
        self.assertEqual(self.read_state(), before)

    def test_status_is_read_only(self):
        journal_path = self.begin()
        state_before = self.read_state()
        status = self.run_tool("status", "--journal", str(journal_path))
        self.assertEqual(status.returncode, 0, status.stdout + status.stderr)
        payload = json.loads(status.stdout)
        self.assertEqual(payload["journal"]["stage"], "applied")
        self.assertEqual(payload["journal"]["ownership"], "test-environment")
        self.assertEqual(self.read_state(), state_before)
        self.run_tool("restore", "--journal", str(journal_path))

    def test_product_journal_restore_is_identity_checked_and_conflict_safe(self):
        snapshot = {
            "service": "Wi-Fi",
            "web": {"enabled": False, "host": "", "port": 0, "authenticated": False},
            "secure_web": {"enabled": False, "host": "", "port": 0, "authenticated": False},
            "socks": {"enabled": False, "host": "", "port": 0, "authenticated": False},
            "auto_proxy": {"enabled": False, "url": ""},
            "auto_discovery": False,
            "bypass": ["127.0.0.1", "*.local", "192.168/16"],
        }
        target = {"host": "127.0.0.1", "port": 7898}
        journal = {
            "created_at_ms": 1,
            "txn_id": "sp-test",
            "ownership": "muxlayer.product.system-proxy",
            "owner_pid": 123,
            "owner_started_us": 456,
            "stage": "applied",
            "snapshot": snapshot,
            "target": target,
        }
        journal_path = self.tmp / "system-proxy-journal.json"
        journal_path.write_text(json.dumps(journal))
        state = self.read_state()
        state["services"]["Wi-Fi"].update({
            "web": {"enabled": True, "host": "127.0.0.1", "port": 7898, "authenticated": False},
            "secure_web": {"enabled": True, "host": "127.0.0.1", "port": 7898, "authenticated": False},
            "socks": {"enabled": True, "host": "127.0.0.1", "port": 7898, "authenticated": False},
            "auto_proxy": {"enabled": False, "url": ""},
            "auto_discovery": False,
        })
        self.write_state(state)

        # Read-only inspection never modifies the network state.
        inspect = self.run_tool("product-journal", "--journal", str(journal_path))
        self.assertEqual(inspect.returncode, 0, inspect.stdout + inspect.stderr)
        info = json.loads(inspect.stdout)["identity"]
        self.assertEqual(info["txn_id"], "sp-test")
        self.assertEqual(info["service"], "Wi-Fi")
        self.assertTrue(journal_path.exists())
        self.assertEqual(self.read_state(), state)

        # Conflict: third-party changed the proxy; restore must not overwrite.
        state["services"]["Wi-Fi"]["web"]["port"] = 9999
        self.write_state(state)
        conflict = self.run_tool("product-journal", "--journal", str(journal_path), "--apply")
        self.assertEqual(conflict.returncode, 2, conflict.stdout + conflict.stderr)
        self.assertEqual(self.read_state()["services"]["Wi-Fi"]["web"]["port"], 9999)
        self.assertTrue(journal_path.exists())

        # Back to our target values, apply restores the snapshot.
        state["services"]["Wi-Fi"]["web"]["port"] = 7898
        self.write_state(state)
        applied = self.run_tool("product-journal", "--journal", str(journal_path), "--apply")
        self.assertEqual(applied.returncode, 0, applied.stdout + applied.stderr)
        after = self.read_state()["services"]["Wi-Fi"]
        for field in ("web", "secure_web", "socks"):
            self.assertFalse(after[field]["enabled"])
        self.assertFalse(after["auto_proxy"]["enabled"])
        self.assertFalse(after["auto_discovery"])
        self.assertEqual(after["bypass"], snapshot["bypass"])
        self.assertFalse(journal_path.exists())

    def test_dns_override_is_journaled_and_restored(self):
        before = copy.deepcopy(self.read_state())
        journal_path = self.begin()
        self.run_tool("restore", "--journal", str(journal_path))
        proc = self.run_tool(
            "run", "--journal-dir", str(self.journal_dir),
            "--dns", "Wi-Fi=127.0.0.1", "--", sys.executable, "-c", "pass",
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(self.read_state(), before)

    def wait_until(self, predicate, timeout=8.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            if predicate():
                return True
            time.sleep(0.05)
        return predicate()

    def begin_with(self, *extra):
        proc = self.run_tool(
            "begin", "--journal-dir", str(self.journal_dir), *extra,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        payload = json.loads(proc.stdout)
        return pathlib.Path(payload["journal"])

    def test_watchdog_restores_when_heartbeat_stalls_even_if_owner_alive(self):
        before = copy.deepcopy(self.read_state())
        # The calling test process is the owner and stays alive throughout;
        # only the heartbeat stops, which must still trigger recovery.
        journal_path = self.begin_with("--heartbeat-timeout", "1", "--max-duration", "60")
        self.assertNotEqual(self.read_state(), before)
        restored = self.wait_until(lambda: self.read_state() == before, timeout=8.0)
        self.assertTrue(restored, f"heartbeat timeout did not restore: {self.read_state()}")
        self.assertTrue(
            self.wait_until(lambda: not journal_path.exists(), timeout=3.0),
            "restored journal must be removed",
        )

    def test_watchdog_absolute_timeout_restores_even_with_heartbeats(self):
        before = copy.deepcopy(self.read_state())
        journal_path = self.begin_with("--heartbeat-timeout", "60", "--max-duration", "1")
        # Keep the heartbeat fresh while the absolute deadline passes.
        deadline = time.time() + 2.5
        while time.time() < deadline and journal_path.exists():
            self.run_tool("heartbeat", "--journal", str(journal_path))
            time.sleep(0.2)
        restored = self.wait_until(lambda: self.read_state() == before, timeout=6.0)
        self.assertTrue(restored, f"absolute timeout did not restore: {self.read_state()}")
        self.assertFalse(journal_path.exists())

    def test_heartbeat_command_extends_transaction_until_it_stops(self):
        before = copy.deepcopy(self.read_state())
        journal_path = self.begin_with("--heartbeat-timeout", "1", "--max-duration", "60")
        for _ in range(6):
            proc = self.run_tool("heartbeat", "--journal", str(journal_path))
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            payload = json.loads(proc.stdout)
            self.assertTrue(payload["ok"])
            self.assertNotEqual(self.read_state(), before, "heartbeat must keep transaction applied")
            time.sleep(0.3)
        restored = self.wait_until(lambda: self.read_state() == before, timeout=8.0)
        self.assertTrue(restored, "transaction must restore after heartbeat stops")

    def test_heartbeat_missing_journal_is_reported_without_side_effect(self):
        state_before = self.read_state()
        proc = self.run_tool("heartbeat", "--journal", str(self.tmp / "missing.json"))
        self.assertEqual(proc.returncode, 2)
        payload = json.loads(proc.stdout)
        self.assertFalse(payload["ok"])
        self.assertEqual(self.read_state(), state_before)

    def test_slow_apply_and_verification_refresh_on_each_progress_step(self):
        now = 10000
        gaps = {"apply": [], "verify": []}
        run = transaction.run_networksetup
        popen = subprocess.Popen

        def spawn(argv, **kwargs):
            if "_watchdog" in argv:
                return mock.Mock(pid=4242)
            return popen(argv, **kwargs)

        def slow_step(binary, argv, **kwargs):
            nonlocal now
            result = run(binary, argv, **kwargs)
            path = next(self.journal_dir.glob("txn-*.json"), None)
            if path:
                now += 400
                stage = "apply" if argv[0].startswith("-set") else "verify"
                gaps[stage].append(now - transaction.read_journal(path)["heartbeat_ms"])
            return result

        with mock.patch.dict(os.environ, {"MOCK_NETWORKSETUP_STATE": str(self.state_path)}), \
                mock.patch.object(transaction.subprocess, "Popen", side_effect=spawn), \
                mock.patch.object(transaction, "run_networksetup", side_effect=slow_step), \
                mock.patch.object(transaction, "now_ms", side_effect=lambda: now):
            _, path = transaction.apply_transaction(
                str(MOCK), self.journal_dir, {}, os.getpid(), 1000, 60000,
            )
        journal = transaction.read_journal(path)
        self.assertEqual(journal["created_at_ms"], 10000)
        for stage, samples in gaps.items():
            with self.subTest(stage=stage):
                self.assertGreater(len(samples) * 400, 1000)
                self.assertLessEqual(max(samples), 1000)
        self.assertEqual(journal["heartbeat_ms"], now)
        # The deadline must accommodate all writes and verification of all owned fields.
        self.assertEqual(len(gaps["verify"]), 1 + len(journal["changes"]))

    def test_watchdog_rechecks_heartbeat_under_restore_lock_then_honors_deadline(self):
        path = self.tmp / "txn.json"
        transaction.write_journal(path, {
            "ownership": "test-environment", "txn_id": "test-race", "changes": [],
            "created_at_ms": 1000, "heartbeat_ms": 1000,
            "heartbeat_timeout_ms": 1000, "max_duration_ms": 5000, "stage": "applied",
        })
        read = transaction.read_journal
        now = 2200
        snapshots = []

        def race_read(journal_path):
            nonlocal now
            journal = read(journal_path)
            if not path.with_suffix(".lock").exists():
                if journal["heartbeat_ms"] == 1000:
                    # Runner writes after the watchdog read but before the lock.
                    transaction.write_journal(path, dict(journal, heartbeat_ms=now))
                else:
                    now = 6100
                    journal["heartbeat_ms"] = now
                    transaction.write_journal(path, journal)
            return journal

        def snapshot(_binary):
            snapshots.append(now)
            return {"services": []}

        with mock.patch.object(transaction, "read_journal", side_effect=race_read), \
                mock.patch.object(transaction, "current_snapshot", side_effect=snapshot), \
                mock.patch.object(transaction, "process_identity", return_value="alive"), \
                mock.patch.object(transaction, "now_ms", side_effect=lambda: now):
            result = transaction.watchdog_main([
                "--journal", str(path), "--networksetup-bin", str(MOCK),
                "--txn-id", "test-race", "--owner-pid", str(os.getpid()), "--owner-started", "alive",
            ])
        self.assertEqual(result, 0)
        self.assertEqual(snapshots, [6100, 6100])
        self.assertFalse(path.exists())

    def test_apply_cannot_republish_a_transaction_after_recovery(self):
        def snapshot(_binary, *args, **kwargs):
            path = next(self.journal_dir.glob("txn-*.json"), None)
            if path:
                path.unlink()  # Watchdog finished while the final read was in flight.
            return {"services": []}

        with mock.patch.object(transaction, "current_snapshot", side_effect=snapshot), \
                mock.patch.object(transaction, "process_identity", return_value="alive"), \
                mock.patch.object(transaction.subprocess, "Popen", return_value=mock.Mock(pid=4242)):
            with self.assertRaises(RuntimeError):
                transaction.apply_transaction(str(MOCK), self.journal_dir, {}, os.getpid())
        self.assertEqual(list(self.journal_dir.glob("txn-*.json")), [])

    def test_apply_locks_each_write_and_limits_it_to_remaining_deadline(self):
        now = 10000
        attempts = []
        owner = os.getpid()
        service = dict(self.state["services"]["Wi-Fi"], service="Wi-Fi")

        def spawn(*args, **kwargs):
            nonlocal now
            now += 700
            return mock.Mock(pid=4242)

        def step(_binary, argv, **kwargs):
            nonlocal now
            path = next(self.journal_dir.glob("txn-*.json"))
            attempts.append((path.with_suffix(".lock").exists(), kwargs.get("timeout")))
            now += 300

        with mock.patch.object(transaction, "current_snapshot", return_value={"services": [service]}), \
                mock.patch.object(transaction.subprocess, "Popen", side_effect=spawn) as watchdog, \
                mock.patch.object(transaction, "run_networksetup", side_effect=step), \
                mock.patch.object(transaction, "process_identity", return_value="alive"), \
                mock.patch.object(transaction, "now_ms", side_effect=lambda: now):
            with self.assertRaises(RuntimeError):
                transaction.apply_transaction(str(MOCK), self.journal_dir, {}, owner, 2000, 1000)
        self.assertEqual(attempts, [(True, 0.3)])
        self.assertIn("--txn-id", watchdog.call_args.args[0])

    def test_submillisecond_limits_cannot_disable_the_watchdog(self):
        for option in ["--heartbeat-timeout", "--max-duration"]:
            with self.subTest(option=option), \
                    mock.patch.object(transaction, "process_identity", return_value="alive"), \
                    mock.patch.object(transaction, "apply_transaction") as apply:
                with self.assertRaises(SystemExit):
                    transaction.main(["--networksetup-bin", str(MOCK), "begin", option, "0.0001"])
                apply.assert_not_called()

    def test_lock_is_never_observable_as_an_empty_file(self):
        lock = self.tmp / "txn.lock"
        fdopen = os.fdopen
        observed = []

        def see_publication(fd, *args, **kwargs):
            if lock.exists():
                observed.append(lock.read_bytes())
            return fdopen(fd, *args, **kwargs)

        with mock.patch.object(transaction.os, "fdopen", side_effect=see_publication):
            with transaction.Lock(lock):
                self.assertTrue(transaction.lock_is_active(lock))
        self.assertNotIn(b"", observed)

    def test_runner_does_not_restore_a_replacement_transaction(self):
        path = self.tmp / "txn.json"
        replacement = {"ownership": "test-environment", "txn_id": "test-new", "changes": []}
        transaction.write_journal(path, replacement)
        with mock.patch.object(transaction, "apply_transaction", return_value=({"txn_id": "test-old"}, path)), \
                mock.patch.object(transaction, "process_identity", return_value="alive"), \
                mock.patch.object(transaction.subprocess, "Popen", return_value=mock.Mock(poll=lambda: 0)), \
                mock.patch.object(transaction, "current_snapshot", return_value={"services": []}):
            transaction.main(["--networksetup-bin", str(MOCK), "run", "--", "test-child"])
        self.assertTrue(path.exists())
        self.assertEqual(transaction.read_journal(path), replacement)

    def test_run_refreshes_heartbeat_while_child_runs(self):
        before = copy.deepcopy(self.read_state())
        during = self.tmp / "during.json"
        code = (
            "import json,pathlib,time;time.sleep(1.8);"
            f"s=json.loads(pathlib.Path({str(self.state_path)!r}).read_text());"
            f"pathlib.Path({str(during)!r}).write_text(json.dumps(s))"
        )
        proc = self.run_tool(
            "run", "--journal-dir", str(self.journal_dir),
            "--heartbeat-timeout", "1", "--max-duration", "60",
            "--", sys.executable, "-c", code,
            timeout=30,
        )
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        mid = json.loads(during.read_text())
        for name in ("Wi-Fi", "USB LAN"):
            self.assertFalse(mid["services"][name]["web"]["enabled"], (name, "run must keep heartbeat alive"))
        self.assertEqual(self.read_state(), before)
        self.assertEqual(list(self.journal_dir.glob("txn-*.json")), [])

    def test_invalid_journal_is_rejected_without_changing_state(self):
        before = copy.deepcopy(self.read_state())
        bad = self.tmp / "bad-journal.json"
        bad.write_text("{not json")
        proc = self.run_tool("restore", "--journal", str(bad))
        self.assertEqual(proc.returncode, 4, proc.stdout + proc.stderr)
        self.assertEqual(self.read_state(), before)
        self.assertTrue(bad.exists(), "invalid journal must be kept for inspection")

    def test_restore_txn_id_filter_leaves_other_journals_untouched(self):
        before = copy.deepcopy(self.read_state())
        journal_path = self.begin()
        journal = json.loads(journal_path.read_text())
        other = self.run_tool("restore", "--journal", str(journal_path), "--txn-id", "someone-else")
        self.assertEqual(other.returncode, 0, other.stdout + other.stderr)
        self.assertTrue(journal_path.exists())
        self.assertNotEqual(self.read_state(), before)
        matched = self.run_tool("restore", "--journal", str(journal_path), "--txn-id", journal["txn_id"])
        self.assertEqual(matched.returncode, 0, matched.stdout + matched.stderr)
        self.assertEqual(self.read_state(), before)
        self.assertFalse(journal_path.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
