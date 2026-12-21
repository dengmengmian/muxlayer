"""macOS read-only audit integration checks; never activates an Exit."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(sys.platform == 'darwin', 'requires the macOS system audit commands')
class ExitStateAuditTest(unittest.TestCase):
    def test_offline_snapshot_includes_failure_context(self):
        with tempfile.TemporaryDirectory() as folder:
            env = dict(os.environ, EVIDENCE=folder,
                       MESHVIA_UTUN_SOCKET=folder + '/absent.sock',
                       APP=folder + '/absent.app')
            subprocess.run(['bash', str(ROOT / 'scripts/exit-node-macos-state-audit.sh'),
                            'before'], env=env, check=True, capture_output=True, timeout=30)
            before = Path(folder) / 'before'
            for name in ['proxy', 'exit-events', 'session-diag', 'deadman']:
                self.assertTrue((before / (name + '.txt')).is_file(), name)
            expected = subprocess.check_output(['scutil', '--proxy'], text=True)
            self.assertEqual(expected, (before / 'proxy.txt').read_text())
            self.assertIn('exit-deadman', (before / 'deadman.txt').read_text())

    def test_comparison_reports_proxy_changes(self):
        with tempfile.TemporaryDirectory() as folder:
            for label, value in [('before', 'HTTPEnable : 0'), ('after', 'HTTPEnable : 1')]:
                path = Path(folder) / label
                path.mkdir()
                (path / 'proxy.txt').write_text(value + '\n')
            subprocess.run(['bash', str(ROOT / 'scripts/exit-node-macos-state-audit.sh'),
                            'compare'], env=dict(os.environ, EVIDENCE=folder),
                           check=True, capture_output=True, timeout=10)
            report = (Path(folder) / 'comparison.md').read_text()
            self.assertIn('-HTTPEnable : 0', report)
            self.assertIn('+HTTPEnable : 1', report)


if __name__ == '__main__':
    unittest.main()
