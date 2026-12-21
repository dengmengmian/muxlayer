"""Build the native example first: cargo build -p meshvia-desktop --example exit_lifecycle_probe."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / 'target/debug/examples/exit_lifecycle_probe'


@unittest.skipUnless(sys.platform == 'darwin', 'native macOS acceptance driver')
class ExitLifecycleProbeTest(unittest.TestCase):
    def run_probe(self, folder, data='', isolated=True):
        env = dict(os.environ)
        if isolated:
            env['MESHVIA_UTUN_SOCKET'] = '/var/run/meshvia/p1c-isolated.sock'
        else:
            env.pop('MESHVIA_UTUN_SOCKET', None)
        return subprocess.run([str(BINARY), folder], input=data, text=True,
                              capture_output=True, env=env, timeout=20)

    def test_refuses_unmarked_state_before_creating_identity(self):
        with tempfile.TemporaryDirectory() as folder:
            result = self.run_probe(folder)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((Path(folder) / 'identity').exists())

    def test_refuses_installed_helper(self):
        with tempfile.TemporaryDirectory() as folder:
            result = self.run_probe(folder, isolated=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((Path(folder) / 'identity').exists())

    def test_unknown_command_is_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / '.meshvia-exit-test.json').write_text(
                '{"version":1,"isolated_test":true}\n')
            result = self.run_probe(folder, '{"id":1,"command":{"op":"unknown"}}\n')
            self.assertEqual(result.returncode, 0, result.stderr)
            replies = [json.loads(line) for line in result.stdout.splitlines()]
            self.assertTrue(replies[0]['ready'])
            self.assertFalse(replies[1]['ok'])


if __name__ == '__main__':
    unittest.main()
