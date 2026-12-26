#!/usr/bin/env python3
"""Isolated tests for scripts/recover-network.sh using the mock networksetup."""
import copy
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "recover-network.sh"
TOOL = ROOT / "scripts" / "network_transaction.py"
MOCK = ROOT / "scripts" / "tests" / "mock_networksetup.py"

sys.path.insert(0, str(ROOT / "scripts"))
from test_network_transaction import base_state  # noqa: E402


class RecoverNetworkTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="muxlayer-recover-test-"))
        self.state_path = self.tmp / "state.json"
        self.state_dir = self.tmp / "network-state"
        self.txn_dir = self.state_dir / "test-transactions"
        self.state = base_state()
        self.write_state(self.state)
        self.env = os.environ.copy()
        self.env["MOCK_NETWORKSETUP_STATE"] = str(self.state_path)
        self.env["MUXLAYER_NETWORKSETUP_BIN"] = str(MOCK)
        self.env["HOME"] = str(self.tmp / "home")
        (self.tmp / "home").mkdir()
        # Isolate the host's root-only helper journal/helper so these tests do
        # not depend on whether the real machine has a readable TUN state dir.
        self.env["MUXLAYER_NATIVE_TUN_JOURNAL"] = str(self.tmp / "native-tun-journal.json")
        self.env["MUXLAYER_TUN_HELPER_BIN"] = str(self.tmp / "muxlayer-tun-helper")

    def tearDown(self):
        self.write_state(base_state())
        subprocess.run(["rm", "-rf", str(self.tmp)], check=False)

    def write_state(self, state):
        self.state_path.write_text(json.dumps(state))

    def read_state(self):
        return json.loads(self.state_path.read_text())

    def run_script(self, *args, timeout=20):
        return subprocess.run(
            ["bash", str(SCRIPT), "--networksetup-bin", str(MOCK), *args],
            env=self.env, capture_output=True, text=True, timeout=timeout,
        )

    def run_tool(self, *args):
        return subprocess.run(
            [sys.executable, str(TOOL), "--networksetup-bin", str(MOCK), *args],
            env=self.env, capture_output=True, text=True, timeout=20,
        )

    def product_journal(self, stage="applied", ownership="muxlayer.product.system-proxy"):
        self.state_dir.mkdir(exist_ok=True)
        path = self.state_dir / "system-proxy-journal.json"
        snapshot = copy.deepcopy(self.state["services"]["Wi-Fi"])
        snapshot["service"] = "Wi-Fi"
        for field in ("web", "secure_web", "socks"):
            snapshot[field] = {"enabled": False, "host": "", "port": 0, "authenticated": False}
        path.write_text(json.dumps({
            "txn_id": "sp-retry", "stage": stage, "ownership": ownership,
            "target": {"host": "127.0.0.1", "port": 7898}, "snapshot": snapshot,
        }))
        return path

    def apply_offline(self):
        return self.run_script("--apply", "--state-dir", str(self.state_dir),
                               "--txn-id", "sp-retry", "--skip-connectivity-check")

    def test_failed_rollback_restores_only_owned_fields(self):
        path = self.product_journal(stage="rollback_failed")
        svc = self.state["services"]["Wi-Fi"]
        svc["web"]["port"] = 9999
        svc["socks"]["authenticated"] = True
        svc["auto_proxy"] = {"enabled": True, "url": "https://third-party.test/proxy.pac"}
        svc["auto_discovery"] = True
        self.write_state(self.state)
        result = self.apply_offline()
        self.assertEqual(result.returncode, 2, result.stderr)
        svc["secure_web"]["enabled"] = False
        self.assertEqual(self.read_state(), self.state)
        self.assertTrue(path.exists())
        self.assertEqual(self.apply_offline().returncode, 2)
        self.assertEqual(self.read_state(), self.state)

    def test_failed_product_restore_retries_after_partial_write(self):
        path = self.product_journal()
        self.state["fail"] = ["-setsecurewebproxystate"]
        self.write_state(self.state)
        self.assertEqual(self.apply_offline().returncode, 3)
        self.assertTrue(path.exists())
        mid = self.read_state()
        self.assertFalse(mid["services"]["Wi-Fi"]["web"]["enabled"])
        self.assertTrue(mid["services"]["Wi-Fi"]["secure_web"]["enabled"])
        mid["fail"] = []
        self.write_state(mid)
        retry = self.apply_offline()
        self.assertEqual(retry.returncode, 0, retry.stdout + retry.stderr)
        after = self.read_state()
        for name in ("web", "secure_web", "socks"):
            self.assertFalse(after["services"]["Wi-Fi"][name]["enabled"])
        self.assertFalse(path.exists())
        self.assertEqual(self.apply_offline().returncode, 0)
        self.assertEqual(self.read_state(), after)

    def test_product_restore_rejects_unowned_journal(self):
        path = self.product_journal(ownership="foreign")
        self.assertNotEqual(self.run_script("--preflight", "--state-dir", str(self.state_dir)).returncode, 0)
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertTrue(path.exists())
        self.assertEqual(self.read_state(), self.state)

    def test_incomplete_product_journal_never_starts_recovery(self):
        path = self.product_journal()
        data = json.loads(path.read_text())
        del data["snapshot"]["socks"]
        path.write_text(json.dumps(data))
        self.assertNotEqual(self.run_script("--preflight", "--state-dir", str(self.state_dir)).returncode, 0)
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertEqual(self.read_state(), self.state)
        self.assertTrue(path.exists())

    def test_test_transaction_preserves_disabled_proxy_and_pac_edits(self):
        started = self.run_tool("begin", "--journal-dir", str(self.txn_dir))
        self.assertEqual(started.returncode, 0, started.stderr)
        path = pathlib.Path(json.loads(started.stdout)["journal"])
        state = self.read_state()
        svc = state["services"]["USB LAN"]
        svc["web"]["host"] = "elsewhere.test"
        svc["auto_proxy"]["url"] = "https://other.test/next.pac"
        self.write_state(state)
        restored = self.run_script("--apply", "--state-dir", str(self.state_dir), "--skip-connectivity-check")
        self.assertEqual(restored.returncode, 2)
        after = self.read_state()
        for field in ("web", "auto_proxy"):
            self.assertEqual(after["services"]["USB LAN"][field], svc[field])
        self.assertEqual(after["services"]["Wi-Fi"], self.state["services"]["Wi-Fi"])
        self.assertTrue(path.exists())

    def test_uninspectable_test_transactions_block_recovery_checks(self):
        if os.geteuid() == 0:
            self.skipTest("permission checks do not apply as root")
        self.txn_dir.mkdir(parents=True)
        link = self.txn_dir / "txn-unsafe.json"
        link.symlink_to(self.tmp / "missing")
        try:
            for mode in (0o700, 0):
                with self.subTest(mode=mode):
                    self.txn_dir.chmod(mode)
                    check = self.run_script("--preflight", "--state-dir", str(self.state_dir))
                    self.assertNotEqual(check.returncode, 0)
                    applied = self.apply_offline()
                    self.assertNotEqual(applied.returncode, 0)
                    self.assertNotIn("No journals found", applied.stdout)
        finally:
            self.txn_dir.chmod(0o700)
        self.assertTrue(link.is_symlink())
        self.assertEqual(self.read_state(), self.state)

    def test_product_restore_respects_desktop_recovery_lock(self):
        path = self.product_journal()
        lock = self.state_dir / "system-proxy-recovery.lock"
        lock.write_text(f"{os.getpid()}:0")
        check = self.run_script("--preflight", "--state-dir", str(self.state_dir))
        self.assertNotEqual(check.returncode, 0)
        self.assertIn("active recovery lock:", check.stdout)
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertTrue(path.exists())
        self.assertTrue(lock.exists())
        self.assertEqual(self.read_state(), self.state)

    def test_recovery_lock_link_is_not_a_stale_lock(self):
        path = self.product_journal()
        lock = self.state_dir / "system-proxy-recovery.lock"
        target = self.tmp / "other.lock"
        lock.symlink_to(target)
        check = self.run_script("--preflight", "--state-dir", str(self.state_dir))
        self.assertNotEqual(check.returncode, 0)
        target.write_text("99999999:0")
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertTrue(lock.is_symlink())
        self.assertTrue(path.exists())
        self.assertEqual(self.read_state(), self.state)
        lock.unlink()
        os.mkfifo(lock)
        check = self.run_script("--preflight", "--state-dir", str(self.state_dir), timeout=5)
        self.assertNotEqual(check.returncode, 0)
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertTrue(lock.is_fifo())
        self.assertEqual(self.read_state(), self.state)

    def test_product_journal_under_unreadable_directory_is_not_absent(self):
        if os.geteuid() == 0:
            self.skipTest("permission checks do not apply as root")
        path = self.product_journal()
        before = path.read_bytes()
        self.state_dir.chmod(0)
        try:
            diag = self.run_script("--state-dir", str(self.state_dir))
            self.assertIn("unreadable", diag.stdout)
            check = self.run_script("--preflight", "--state-dir", str(self.state_dir))
            self.assertNotEqual(check.returncode, 0)
            applied = self.apply_offline()
            self.assertNotEqual(applied.returncode, 0)
            self.assertNotIn("No journals found", applied.stdout)
        finally:
            self.state_dir.chmod(0o700)
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual(self.read_state(), self.state)

    def test_product_restore_rejects_symlink_and_wrong_journal_type(self):
        path = self.product_journal()
        target = path.rename(self.tmp / "untouched.json")
        contents = target.read_bytes()
        path.symlink_to(target)
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertTrue(path.is_symlink())
        self.assertEqual(target.read_bytes(), contents)
        self.assertEqual(self.read_state(), self.state)
        target.unlink()
        self.assertNotEqual(self.apply_offline().returncode, 0)
        self.assertTrue(path.is_symlink())
        target.write_bytes(contents)
        wrong = self.run_script("--state-dir", str(self.tmp / "other"), "--apply",
                                "--journal", str(target), "--skip-connectivity-check")
        self.assertNotEqual(wrong.returncode, 0)
        self.assertEqual(target.read_bytes(), contents)
        self.assertEqual(self.read_state(), self.state)

    def test_default_mode_is_read_only_diagnostics_for_all_services(self):
        before = copy.deepcopy(self.read_state())
        proc = self.run_script("--state-dir", str(self.state_dir))
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("read-only", proc.stdout)
        self.assertIn("Wi-Fi", proc.stdout)
        self.assertIn("USB LAN", proc.stdout)
        self.assertIn("No settings were modified", proc.stdout)
        self.assertEqual(self.read_state(), before)

    def test_apply_without_journals_does_not_guess_or_change_anything(self):
        before = copy.deepcopy(self.read_state())
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir), "--skip-connectivity-check")
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("No journals found", proc.stdout)
        self.assertEqual(self.read_state(), before)

    def test_apply_restores_owned_test_transaction_across_services(self):
        before = copy.deepcopy(self.read_state())
        started = self.run_tool(
            "begin", "--journal-dir", str(self.txn_dir),
            "--owner-pid", str(os.getpid()),
        )
        self.assertEqual(started.returncode, 0, started.stdout + started.stderr)
        self.assertNotEqual(self.read_state(), before, "transaction should have changed the state")
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir), "--skip-connectivity-check")
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertEqual(self.read_state(), before)
        self.assertEqual(list(self.txn_dir.glob("txn-*.json")), [])

    def test_apply_restores_product_journal_only_when_still_owned(self):
        snapshot = {
            "service": "Wi-Fi",
            "web": {"enabled": False, "host": "", "port": 0, "authenticated": False},
            "secure_web": {"enabled": False, "host": "", "port": 0, "authenticated": False},
            "socks": {"enabled": False, "host": "", "port": 0, "authenticated": False},
            "auto_proxy": {"enabled": False, "url": ""},
            "auto_discovery": False,
            "bypass": ["127.0.0.1", "*.local", "192.168/16"],
        }
        journal = {
            "created_at_ms": 1,
            "txn_id": "sp-recover-test",
            "ownership": "muxlayer.product.system-proxy",
            "owner_pid": 1,
            "owner_started_us": 2,
            "stage": "applied",
            "snapshot": snapshot,
            "target": {"host": "127.0.0.1", "port": 7898},
        }
        journal_path = self.state_dir / "system-proxy-journal.json"
        self.state_dir.mkdir(parents=True, exist_ok=True)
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

        # Third-party conflict: port 9999 must stay untouched and journal kept.
        conflicted = copy.deepcopy(state)
        conflicted["services"]["Wi-Fi"]["web"]["port"] = 9999
        self.write_state(conflicted)
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir), "--skip-connectivity-check")
        self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
        self.assertIn("conflict", proc.stdout + proc.stderr)
        self.assertEqual(self.read_state()["services"]["Wi-Fi"]["web"]["port"], 9999)
        self.assertTrue(journal_path.exists())

        # Back to our target values: recovery restores and removes the journal.
        self.write_state(state)
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir), "--skip-connectivity-check")
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        after = self.read_state()["services"]["Wi-Fi"]
        for field in ("web", "secure_web", "socks"):
            self.assertFalse(after[field]["enabled"])
        self.assertFalse(after["auto_proxy"]["enabled"])
        self.assertFalse(after["auto_discovery"])
        self.assertFalse(journal_path.exists())


    def test_baseline_capture_and_verify_are_read_only(self):
        baseline = self.tmp / "baseline.txt"
        before = copy.deepcopy(self.read_state())
        captured = self.run_script(
            "--capture-baseline", str(baseline), "--state-dir", str(self.state_dir)
        )
        self.assertEqual(captured.returncode, 0, captured.stdout + captured.stderr)
        self.assertTrue(baseline.is_file())
        self.assertEqual(baseline.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.read_state(), before)

        verified = self.run_script(
            "--verify-baseline", str(baseline), "--state-dir", str(self.state_dir)
        )
        self.assertEqual(verified.returncode, 0, verified.stdout + verified.stderr)
        self.assertIn("matches", verified.stdout)
        self.assertEqual(self.read_state(), before)

        state = self.read_state()
        state["services"]["Wi-Fi"]["web"]["port"] = 9999
        self.write_state(state)
        changed = copy.deepcopy(self.read_state())
        drift = self.run_script(
            "--verify-baseline", str(baseline), "--state-dir", str(self.state_dir)
        )
        self.assertEqual(drift.returncode, 1, drift.stdout + drift.stderr)
        self.assertIn("differences", (drift.stdout + drift.stderr).lower())
        self.assertEqual(self.read_state(), changed)

        conflict = self.run_script(
            "--capture-baseline", str(baseline),
            "--verify-baseline", str(baseline),
            "--state-dir", str(self.state_dir),
        )
        self.assertEqual(conflict.returncode, 2)
        guarded = self.run_script(
            "--apply", "--verify-baseline", str(baseline),
            "--state-dir", str(self.state_dir),
        )
        self.assertEqual(guarded.returncode, 2)
        self.assertEqual(self.read_state(), changed)

    def test_failed_snapshot_does_not_replace_or_validate_baseline(self):
        self.state["fail"] = ["-listallnetworkservices"]
        self.write_state(self.state)
        baseline = self.tmp / "baseline.txt"
        baseline.write_text("prior evidence")
        capture = self.run_script("--capture-baseline", str(baseline))
        self.assertNotEqual(capture.returncode, 0)
        self.assertNotIn("Baseline captured", capture.stdout)
        self.assertEqual(baseline.read_text(), "prior evidence")
        verify = self.run_script("--verify-baseline", str(baseline))
        self.assertNotEqual(verify.returncode, 0)
        self.assertNotIn("matches", verify.stdout)
        self.assertEqual(self.read_state(), self.state)

    def test_apply_prints_connectivity_check_after_successful_restore(self):
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        stub = bin_dir / "curl"
        stub.write_text("#!/usr/bin/env bash\necho '200 0.012'\n")
        stub.chmod(0o755)
        self.env["PATH"] = f"{bin_dir}:{self.env.get('PATH', '')}"
        self.run_tool("begin", "--journal-dir", str(self.txn_dir), "--owner-pid", str(os.getpid()))
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir))
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("[connectivity]", proc.stdout)
        self.assertIn("OK", proc.stdout)

    def test_apply_reports_connectivity_failure(self):
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        stub = bin_dir / "curl"
        stub.write_text("#!/usr/bin/env bash\necho '000 0.001'\nexit 7\n")
        stub.chmod(0o755)
        self.env["PATH"] = f"{bin_dir}:{self.env.get('PATH', '')}"
        self.run_tool("begin", "--journal-dir", str(self.txn_dir), "--owner-pid", str(os.getpid()))
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir))
        self.assertNotEqual(proc.returncode, 0, "connectivity failure must be reported")
        self.assertIn("[connectivity]", proc.stdout)
        self.assertIn("FAILED", proc.stdout)

    def test_apply_txn_id_filter_only_restores_matching_journal(self):
        before = copy.deepcopy(self.read_state())
        started = self.run_tool("begin", "--journal-dir", str(self.txn_dir), "--owner-pid", str(os.getpid()))
        journal_path = pathlib.Path(json.loads(started.stdout)["journal"])
        txn_id = json.loads(journal_path.read_text())["txn_id"]
        mismatched = self.run_script(
            "--apply", "--state-dir", str(self.state_dir), "--txn-id", "other-round",
            "--skip-connectivity-check",
        )
        self.assertEqual(mismatched.returncode, 0, mismatched.stdout + mismatched.stderr)
        self.assertTrue(journal_path.exists(), "non-matching journal must be kept")
        self.assertNotEqual(self.read_state(), before)
        matched = self.run_script(
            "--apply", "--state-dir", str(self.state_dir), "--txn-id", txn_id,
            "--skip-connectivity-check",
        )
        self.assertEqual(matched.returncode, 0, matched.stdout + matched.stderr)
        self.assertEqual(self.read_state(), before)
        self.assertFalse(journal_path.exists())

    def test_preflight_is_read_only_and_reports_checks(self):
        before = copy.deepcopy(self.read_state())
        proc = self.run_script("--preflight", "--state-dir", str(self.state_dir))
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("preflight", proc.stdout.lower())
        self.assertIn("networksetup", proc.stdout)
        self.assertIn("python3", proc.stdout)
        self.assertEqual(self.read_state(), before)


if __name__ == "__main__":
    unittest.main(verbosity=2)
