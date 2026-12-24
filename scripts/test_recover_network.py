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
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir))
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
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir))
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
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir))
        self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
        self.assertIn("conflict", proc.stdout + proc.stderr)
        self.assertEqual(self.read_state()["services"]["Wi-Fi"]["web"]["port"], 9999)
        self.assertTrue(journal_path.exists())

        # Back to our target values: recovery restores and removes the journal.
        self.write_state(state)
        proc = self.run_script("--apply", "--state-dir", str(self.state_dir))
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


if __name__ == "__main__":
    unittest.main(verbosity=2)
