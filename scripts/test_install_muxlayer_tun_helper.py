"""Run a relocated installer against inert launchd, identity and signing fixtures."""
import fcntl
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("install-muxlayer-tun-helper.sh")
LABEL = "com.mengmian.agentgate.tun-helper"
WATCH = "com.mengmian.agentgate.tun-watchdog"


# This shell fragment runs only in the temporary copy, with a restricted PATH.
FIXTURES = r"""
event() { echo "$*" >> "$PWD/events"; }
file() { echo Mach-O; }
id() { if [[ "$1" == -u ]]; then echo 501; else echo 20; fi; }
chown() { :; }
sleep() { :; }
install() {
  event install
  if [[ "$1" == -d ]]; then mkdir -p "${!#}"; else
    cp "${@: -2:1}" "${!#}"
    if [[ "$CASE" == bad_copy ]]; then echo modified >> "${!#}"; fi
  fi
}
ps() {
  [[ -f "pid-$2" ]] || return 1
  if [[ "$*" == *uid=* ]]; then echo 0; else echo "$2"; fi
}
lsof() {
  if [[ "$*" == *" -d txt "* ]]; then
    if [[ "$CASE" == bad_inode ]]; then echo i1; else echo "i$(stat -f '%i' "$BINARY")"; fi
    return 0
  fi
  [[ "$CASE" != bad_socket ]] || return 1
  echo "n$SOCKET"
}
codesign() {
  if [[ "$1" == --verify && "${!#}" == +* ]]; then
    [[ "$#" == 2 && "$CASE" != bad_dynamic ]] || return 3
    return 0
  fi
  if [[ "$CASE" == bad_binary && "${!#}" == "$BINARY" ]]; then return 1; fi
  [[ "$1" == -d ]] || return 0
  echo "Executable=$BINARY"
  echo "Identifier=$LABEL"
  echo 'TeamIdentifier=2X563CM9Y5'
  echo 'CodeDirectory flags=0x10000(runtime)'
  if [[ "$CASE" == bad_process && "${!#}" == +* ]]; then
    echo CDHash=ffffffffffffffffffffffffffffffffffffffff
  else
    echo CDHash=0123456789abcdef0123456789abcdef01234567
  fi
}
launchctl() {
  local job="${2#system/}" pid=101
  [[ "$1" != bootstrap ]] || job="${3##*/}"
  job="${job%.plist}"
  [[ "$job" != "$WATCHDOG_LABEL" ]] || pid=102
  case "$1" in
    print)
      [[ "$CASE" != unknown_job ]] || return 5
      if [[ ! -f "pid-$pid" ]]; then
        echo "Could not find service \"$job\" in domain for system" >&2
        return 113
      fi
      echo "path = ${PLIST%/*}/$job.plist"
      echo "program = $BINARY"
      echo "state = running"
      echo "pid = $pid" ;;
    bootout)
      event bootout "$job"
      if [[ "$job" == "$LABEL" && "$CASE" == failed_stop ]]; then return 5; fi
      rm -f "pid-$pid"
      if [[ "$CASE" == late_journal && "$job" == "$LABEL" ]]; then echo pending > "$JOURNAL"; fi ;;
    bootstrap)
      event bootstrap "$job"
      touch "pid-$pid"
      if [[ "$job" == "$WATCHDOG_LABEL" ]]; then
        local beat="${JOURNAL%.json}.watchdog-heartbeat"
        local stamp deadline="${DEADLINE_EPOCH:--}"
        stamp=$(python3 -Ic 'import time;print(time.time_ns() // 1000000)')
        case "$CASE" in
          wrong_pid) pid=999 ;;
          expired) stamp=10 ;;
          wrong_deadline) deadline=- ;;
        esac
        echo "$pid $stamp $deadline" > "$beat"
        chmod 600 "$beat"
      else
        python3 -Ic 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$SOCKET"
        chmod 600 "$SOCKET"
      fi ;;
    *) return 7 ;;
  esac
}
"""


class InstallerContract(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir="/tmp", prefix="ml-install-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        tools = self.root / "tools"
        tools.mkdir()
        (tools / "lsof").write_text("#!/bin/bash\nexit 1\n")
        (tools / "lsof").chmod(0o700)
        for name in ("python3", "rm", "mkdir", "cp", "touch", "chmod", "plutil",
                     "sort", "grep", "cat", "awk", "sed", "shasum", "date", "seq", "tr", "stat",
                     "mktemp", "mv", "rmdir"):
            (tools / name).symlink_to(shutil.which(name))
        code = SCRIPT.read_text()
        for prefix in ("/Library/", "/var/run/", "/var/log/", "/usr/local/"):
            code = code.replace(prefix, str(self.root) + prefix)
        code = code.replace('export PATH="/usr/bin:/bin:/usr/sbin:/sbin"', f'export PATH="{tools}"')
        guard = 'if [[ "${EUID}" -ne 0 ]]; then'
        self.assertIn(guard, code)
        self.assertNotIn('PATH="/usr/bin:', code)
        self.script = self.root / "installer"
        self.script.write_text(code.replace(guard, FIXTURES + "\nif false; then"))
        self.state = self.root / "Library/Application Support/MuxLayer"
        self.state.mkdir(parents=True, mode=0o700)
        self.journal = self.state / "native-tun-journal.json"
        self.binary = self.root / "usr/local/libexec/muxlayer/muxlayer-tun-helper"
        (self.root / "Library/LaunchDaemons").mkdir()
        (self.root / "candidate").write_text("new version")
        self.events = self.root / "events"
        self.events.touch()

    def run_install(self, case="", uninstall=False):
        args = ["--uninstall"] if uninstall else ["candidate", "--user", "fixture", "--window-seconds", "120"]
        result = subprocess.run(["/bin/bash", str(self.script), *args], cwd=self.root,
                                env={"CASE": case, "HOME": str(self.root)}, text=True,
                                capture_output=True, timeout=15)
        return result, self.events.read_text().splitlines()

    def old(self):
        import plistlib
        self.binary.parent.mkdir(parents=True)
        self.binary.write_text("installed version")
        for job, pid in [(LABEL, 101), (WATCH, 102)]:
            (self.root / f"pid-{pid}").touch()
            plist = self.root / f"Library/LaunchDaemons/{job}.plist"
            extra = ["--watchdog"] if job == WATCH else ["--socket", str(self.root / "var/run/muxlayer/tun.sock")]
            plist.write_bytes(plistlib.dumps({"Label": job, "ProgramArguments": [
                str(self.binary), *extra, "--journal", str(self.journal)]}))

    def test_pending_recovery_blocks_install_and_removal_before_changes(self):
        self.old()
        self.journal.write_text("pending")
        for mode in (True, False):
            result, events = self.run_install(uninstall=mode)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(events, [])
        self.journal.unlink()
        self.journal.symlink_to(self.state / "missing")
        result, events = self.run_install(uninstall=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(events, [])
        self.journal.unlink()
        self.journal.with_suffix(".watchdog-health.json").write_text(json.dumps({"state": "recovering"}))
        result, events = self.run_install(uninstall=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(events, [])

    def test_unknown_old_identity_never_stops_services(self):
        self.old()
        for case in ("bad_binary", "bad_process", "bad_dynamic", "bad_inode", "unknown_job"):
            result, events = self.run_install(case, True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(events, [])

    def test_held_recovery_lock_without_helper_blocks_removal(self):
        with self.journal.with_suffix(".lock").open("wb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            result, events = self.run_install(uninstall=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(events, [])
            self.old()
            result, events = self.run_install(uninstall=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(events, [], "registered helper does not hold the recovery lock")

    def test_inaccessible_state_directory_blocks_before_service_stop(self):
        self.old()
        self.state.chmod(0)
        try:
            result, events = self.run_install(uninstall=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(events, [])
        finally:
            self.state.chmod(0o700)

    def test_failed_helper_stop_preserves_watchdog_and_recovery_binary(self):
        self.old()
        result, events = self.run_install("failed_stop", True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(events, ["bootout " + LABEL])
        self.assertTrue(self.binary.exists())

    def test_journal_appearing_after_helper_stop_preserves_watchdog(self):
        self.old()
        result, events = self.run_install("late_journal")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(events, ["bootout " + LABEL])
        self.assertEqual(self.binary.read_text(), "installed version")

    def test_removal_stops_helper_before_watchdog(self):
        self.old()
        result, events = self.run_install(uninstall=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(events, ["bootout " + LABEL, "bootout " + WATCH])
        self.assertFalse(self.binary.exists())

    def test_install_bootstraps_watchdog_before_helper(self):
        self.old()
        result, events = self.run_install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(events[:2], ["bootout " + LABEL, "bootout " + WATCH])
        self.assertEqual(events[-2:], ["bootstrap " + WATCH, "bootstrap " + LABEL])
        self.assertIn("Installed", result.stdout)

    def test_bad_copy_or_heartbeat_never_bootstraps_helper(self):
        for case in ("bad_copy", "wrong_pid", "expired", "wrong_deadline"):
            with self.subTest(case=case):
                result, events = self.run_install(case)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("bootstrap " + LABEL, events)
                self.assertNotIn("Installed", result.stdout)
                if case == "bad_copy":
                    self.assertFalse(self.binary.exists())
                    self.assertEqual(list((self.root / "Library/LaunchDaemons").iterdir()), [])
                self.events.write_text("")

    def test_bad_copy_never_replaces_the_previous_recovery_tool(self):
        self.old()
        result, events = self.run_install("bad_copy")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.binary.read_text(), "installed version")
        self.assertNotIn("bootstrap " + WATCH, events)

    def test_socket_without_correct_listener_is_not_success(self):
        result, events = self.run_install("bad_socket")
        self.assertIn("bootstrap " + LABEL, events)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("Installed", result.stdout)


if __name__ == "__main__":
    unittest.main()
