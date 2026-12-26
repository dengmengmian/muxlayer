#!/usr/bin/env python3
"""Isolated tests for native TUN journal handling in recover-network.sh.

They use a temporary state dir, a synthetic journal, fake helper and fake id
binary; no real routes, DNS or system files are touched.
"""
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "recover-network.sh"


def write_journal(path, txn="txn-native-0123456789abcdef", stage="applied"):
    journal = {
        "version": 1,
        "txn_id": txn,
        "owner_pid": 4242,
        "owner_started": "Thu Dec 24 00:00:00 2026",
        "created_at_ms": 1,
        "ifname": "utun9",
        "addresses": [{"address": "172.19.0.1", "prefix_len": 30}],
        "routes": [],
        "dns_mode": "system_configuration_temporary",
        "stage": stage,
        "conflicts": [],
        "updated_at_ms": 2,
    }
    path.write_text(json.dumps(journal))
    os.chmod(path, 0o600)


class NativeTunRecoveryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.base = pathlib.Path(self.temp.name).resolve()
        self.state = self.base / "state"
        self.state.mkdir()
        self.journal = self.base / "native-tun-journal.json"
        self.helper = self.base / "helper"
        self.helper_log = self.base / "helper.log"
        self.helper.write_text(
            "#!/bin/bash\n"
            f"printf '%s\\n' \"$*\" >> '{self.helper_log}'\n"
            "if [[ \"${FAKE_HELPER_RC:-0}\" != 0 ]]; then exit \"$FAKE_HELPER_RC\"; fi\n"
            "exit 0\n"
        )
        os.chmod(self.helper, 0o755)

    def tearDown(self):
        self.temp.cleanup()

    def env(self, extra=None, fake_root=False):
        env = os.environ.copy()
        env.update(
            {
                "MUXLAYER_NETWORK_STATE_DIR": str(self.state),
                "MUXLAYER_NATIVE_TUN_JOURNAL": str(self.journal),
                "MUXLAYER_TUN_HELPER_BIN": str(self.helper),
                "MUXLAYER_RECOVERY_SKIP_CONNECTIVITY": "1",
            }
        )
        if fake_root:
            bin_dir = self.base / "bin"
            bin_dir.mkdir(exist_ok=True)
            fake_id = bin_dir / "id"
            fake_id.write_text(
                "#!/bin/bash\n"
                "if [[ \"${1:-}\" == -u ]]; then echo 0; exit 0; fi\n"
                "if [[ \"${1:-}\" == -Gn ]]; then echo admin; exit 0; fi\n"
                "exec /usr/bin/id \"$@\"\n"
            )
            os.chmod(fake_id, 0o755)
            env["PATH"] = f"{bin_dir}:{env['PATH']}"
        if extra:
            env.update(extra)
        return env

    def run_script(self, args, extra=None, fake_root=False):
        return subprocess.run(
            ["bash", str(SCRIPT), *args],
            env=self.env(extra, fake_root),
            capture_output=True,
            text=True,
        )

    def test_default_diagnostics_is_read_only_and_reports_native_journal(self):
        write_journal(self.journal)
        before = self.journal.read_bytes()
        result = self.run_script([])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("-- native TUN journal --", result.stdout)
        self.assertIn("txn=txn-native-0123456789abcdef", result.stdout)
        self.assertIn("mode=0o600", result.stdout)
        self.assertIn("--recover --journal", result.stdout)
        self.assertEqual(self.journal.read_bytes(), before)
        self.assertFalse(self.helper_log.exists(), "diagnostics must not invoke the helper")

    def test_apply_requires_root_and_does_not_touch_journal_for_non_root(self):
        write_journal(self.journal)
        before = self.journal.read_bytes()
        result = self.run_script(["--apply"])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires root", result.stderr)
        self.assertFalse(self.helper_log.exists())
        self.assertEqual(self.journal.read_bytes(), before)

    def test_emergency_is_separate_and_does_not_allow_a_redirected_helper(self):
        write_journal(self.journal)
        denied = self.run_script(["--apply", "--emergency", "--skip-connectivity-check"])
        self.assertEqual(denied.returncode, 2)
        self.assertIn("fixed native", denied.stderr)
        self.assertFalse(self.helper_log.exists())
        self.assertTrue(self.journal.exists())

    def test_offline_emergency_uses_only_the_fixed_signed_helper_and_continues_proxy_verification(self):
        # Relocate fixed system paths into this isolated fixture.
        scripts = self.base / "scripts"
        scripts.mkdir()
        (scripts / "network_transaction.py").write_bytes((SCRIPT.parent / "network_transaction.py").read_bytes())
        recovery = scripts / SCRIPT.name
        sudo = self.base / "sudo"
        sudo.write_text('#!/bin/bash\nexec "$@"\n')
        sudo.chmod(0o700)
        sign = self.base / "codesign"
        sign.write_text('#!/bin/bash\nexit 0\n')
        sign.chmod(0o700)
        stat_bin = self.base / "stat"
        stat_bin.write_text('#!/bin/bash\necho "0:755"\n')
        stat_bin.chmod(0o700)
        recovery.write_text(SCRIPT.read_text().replace(
            "/usr/local/libexec/muxlayer/muxlayer-tun-helper", str(self.helper)
        ).replace("/usr/bin/sudo", str(sudo)).replace("/usr/bin/codesign", str(sign)).replace("/usr/bin/stat", str(stat_bin)))
        env = self.env()
        env["HOME"] = str(self.base)
        del env["MUXLAYER_NATIVE_TUN_JOURNAL"]
        del env["MUXLAYER_TUN_HELPER_BIN"]
        def emergency():
            return subprocess.run(["/bin/bash", str(recovery), "--apply", "--emergency",
                                   "--skip-connectivity-check"], env=env, capture_output=True, text=True)
        ok = emergency()
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertEqual(self.helper_log.read_text().splitlines(), ["--emergency-recover"])
        self.helper_log.unlink()
        stat_bin.write_text('#!/bin/bash\necho "501:775"\n')
        self.assertNotEqual(emergency().returncode, 0)
        self.assertFalse(self.helper_log.exists())
        stat_bin.write_text('#!/bin/bash\necho "0:755"\n')
        env["FAKE_HELPER_RC"] = "7"
        failed = emergency()
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn("snapshot", failed.stdout)
        self.helper_log.unlink()
        sign.write_text("#!/bin/bash\nexit 1\n")
        self.assertNotEqual(emergency().returncode, 0)
        self.assertFalse(self.helper_log.exists())

        log = self.base / "Library/Logs/MuxLayer-Recovery/events.jsonl"
        self.assertTrue(log.exists(), "missing offline recovery diagnostics")
        self.assertEqual(stat.S_IMODE(log.stat().st_mode), 0o600)
        events = [json.loads(line) for line in log.read_text().splitlines()]
        self.assertEqual([event["native"] for event in events],
                         ["ok", "unsafe_path", "helper_or_authorization_failed", "signature_rejected"])
        self.assertEqual(events[2]["exit"], 7)
        self.assertEqual(events[2]["connectivity"], "skipped")
        self.assertNotIn(str(self.base), log.read_text())
        self.assertNotIn("127.0.0.1", log.read_text())
        self.assertIn("utc", events[0])
        log.unlink()
        log.symlink_to(self.helper)
        before = self.helper.read_bytes()
        denied = emergency()
        self.assertIn("diagnostic log unavailable", denied.stderr)
        self.assertEqual(self.helper.read_bytes(), before)
        self.assertNotEqual(denied.returncode, 0)

    def test_targeted_recovery_hint_keeps_transaction_id(self):
        write_journal(self.journal)
        result = self.run_script(["--apply", "--txn-id", "txn-native-0123456789abcdef"])
        self.assertEqual(result.returncode, 3)
        self.assertIn("--txn-id txn-native-0123456789abcdef", result.stderr)

    def test_targeted_apply_passes_identity_through_the_helper_lock(self):
        write_journal(self.journal)
        result = self.run_script(["--apply", "--txn-id", "txn-native-0123456789abcdef"], fake_root=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.helper_log.read_text().strip(),
                         f"--recover --journal {self.journal} --txn-id txn-native-0123456789abcdef")

    def test_preflight_fails_if_journal_exists_without_recovery_binary(self):
        write_journal(self.journal)
        self.helper.unlink()
        result = self.run_script(["--preflight"])
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("preflight: FAIL", result.stdout)

    def test_offline_apply_cannot_report_success_after_verification_fails(self):
        write_journal(self.journal)
        result = self.run_script(["--apply", "--networksetup-bin", "/usr/bin/false"], fake_root=True)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("snapshot", result.stderr)

    def test_apply_with_root_invokes_helper_and_txn_filter(self):
        write_journal(self.journal)
        result = self.run_script(["--apply"], fake_root=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        calls = self.helper_log.read_text().splitlines()
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0], f"--recover --journal {self.journal}")

        # Mismatched --txn-id leaves the journal and does not call the helper.
        self.helper_log.unlink()
        mismatch = self.run_script(["--apply", "--txn-id", "txn-other"], fake_root=True)
        self.assertEqual(mismatch.returncode, 0, mismatch.stdout + mismatch.stderr)
        self.assertIn("does not match --txn-id", mismatch.stdout)
        self.assertFalse(self.helper_log.exists())

    def test_apply_propagates_helper_failure_and_leaves_journal(self):
        write_journal(self.journal)
        before = self.journal.read_bytes()
        result = self.run_script(
            ["--apply"], extra={"FAKE_HELPER_RC": "7"}, fake_root=True
        )
        self.assertEqual(result.returncode, 7, result.stdout + result.stderr)
        self.assertEqual(self.journal.read_bytes(), before)

    def test_apply_rejects_symlink_invalid_journal_and_missing_helper(self):
        target = self.base / "target.json"
        write_journal(target)
        os.symlink(target, self.journal)
        result = self.run_script(["--apply"], fake_root=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("symlink", result.stderr)
        self.assertFalse(self.helper_log.exists())
        self.assertEqual(target.read_bytes(), target.read_bytes())

        self.journal.unlink()
        self.journal.write_text("{not json")
        os.chmod(self.journal, 0o600)
        result = self.run_script(["--apply"], fake_root=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("validation", result.stderr)
        self.assertEqual(self.journal.read_text(), "{not json")

        write_journal(self.journal)
        os.chmod(self.journal, 0o644)
        result = self.run_script(["--apply"], fake_root=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("validation", result.stderr)

        write_journal(self.journal)
        self.helper.unlink()
        result = self.run_script(["--apply"], fake_root=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("signed helper", result.stderr)

    def test_preflight_reports_native_journal_and_helper_state(self):
        write_journal(self.journal)
        result = self.run_script(["--preflight"])
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("native TUN journal: valid", result.stdout)
        self.assertIn("native TUN helper: present", result.stdout)

        self.journal.write_text("{bad")
        os.chmod(self.journal, 0o600)
        result = self.run_script(["--preflight"])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("native TUN journal: INVALID", result.stdout)

    def test_unreadable_journal_directory_is_not_reported_as_none(self):
        if os.geteuid() == 0:
            self.skipTest("permission checks do not apply as root")
        hidden = self.base / "root-only"
        hidden.mkdir()
        journal = hidden / "native-tun-journal.json"
        write_journal(journal)
        before = journal.read_bytes()
        os.chmod(hidden, 0o000)
        extra = {"MUXLAYER_NATIVE_TUN_JOURNAL": str(journal)}
        try:
            diag = self.run_script([], extra=extra)
            self.assertEqual(diag.returncode, 0, diag.stderr)
            self.assertIn("native TUN journal", diag.stdout)
            self.assertIn("unreadable", diag.stdout)
            self.assertNotIn("native TUN journal --\nnone", diag.stdout)
            self.assertNotIn("--recover --journal", diag.stdout)

            pre = self.run_script(["--preflight"], extra=extra)
            self.assertNotEqual(pre.returncode, 0, pre.stdout + pre.stderr)
            self.assertIn("native TUN journal: UNKNOWN", pre.stdout)
            self.assertNotIn("native TUN journal: none", pre.stdout)

            applied = self.run_script(["--apply"], extra=extra)
            self.assertNotEqual(applied.returncode, 0, applied.stdout + applied.stderr)
            self.assertNotIn("No journals found", applied.stdout)
            self.assertIn("cannot be inspected", applied.stderr)
            targeted = self.run_script(["--apply", "--txn-id", "txn-native-0123456789abcdef"], extra=extra)
            self.assertEqual(targeted.returncode, 3)
            self.assertNotIn("run with sudo", targeted.stderr)
            self.assertIn("--txn-id txn-native-0123456789abcdef", targeted.stderr)
            self.assertFalse(self.helper_log.exists())
        finally:
            os.chmod(hidden, 0o700)
        self.assertTrue(journal.exists())
        self.assertEqual(journal.read_bytes(), before)

    def test_accessible_missing_journal_still_reports_none(self):
        accessible = self.base / "accessible"
        accessible.mkdir()
        journal = accessible / "native-tun-journal.json"
        extra = {"MUXLAYER_NATIVE_TUN_JOURNAL": str(journal)}
        result = self.run_script([], extra=extra)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("native TUN journal --\nnone", result.stdout)
        pre = self.run_script(["--preflight"], extra=extra)
        self.assertEqual(pre.returncode, 0, pre.stdout + pre.stderr)
        self.assertIn("native TUN journal: none", pre.stdout)


if __name__ == "__main__":
    unittest.main()
