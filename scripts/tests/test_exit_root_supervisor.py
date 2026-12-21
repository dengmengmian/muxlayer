"""Root orchestration must inspect Helpers using the configured desktop UID."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / 'docs/roadmap/exit-node-macos-final-closure-evidence/p1d-path-diagnosis-20261209/run-root-supervised.py'
spec = importlib.util.spec_from_file_location('exit_root_supervisor', SCRIPT)
supervisor = importlib.util.module_from_spec(spec)
spec.loader.exec_module(supervisor)


class RootSupervisorTest(unittest.TestCase):
    def test_root_does_not_open_the_authenticated_ipc_socket(self):
        reply = subprocess.CompletedProcess([], 0, '{"ok":true}\n', '')
        with mock.patch.object(supervisor.os, 'geteuid', return_value=0), \
             mock.patch.object(supervisor.socket, 'socket', side_effect=AssertionError('root opened IPC')), \
             mock.patch.object(supervisor.subprocess, 'run', return_value=reply) as run:
            result = supervisor.ipc('/var/run/meshvia/utun.sock', 'exit_status')
        self.assertTrue(result['ok'])
        command = run.call_args.args[0]
        self.assertEqual(command[:4], ['/usr/bin/sudo', '-u', 'mengmian', '-H'])
        self.assertEqual(command[-3:], ['--inspect', '/var/run/meshvia/utun.sock', 'exit_status'])

    @unittest.skipUnless(sys.platform == 'darwin' and Path('/var/run/meshvia/utun.sock').exists(),
                         'requires the installed native Helper')
    def test_unprivileged_inspection_uses_real_installed_helper(self):
        result = subprocess.run([sys.executable, str(SCRIPT), '--inspect',
                                 '/var/run/meshvia/utun.sock', 'exit_status'],
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(json.loads(result.stdout)['ok'])


if __name__ == '__main__':
    unittest.main()
