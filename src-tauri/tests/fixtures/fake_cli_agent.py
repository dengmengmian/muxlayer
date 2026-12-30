#!/usr/bin/env python3
"""Deterministic declarative-CLI fixture for MuxLayer Agent Gateway R0 tests.

NOT a real coding agent. Speaks the documented JSONL/text output contract used
by Agent Manifest `protocol = "cli"` tests: run / resume / error events / exit
codes / parse errors / argument-mode prompt delivery.
"""
import json
import os
import sys
import time
import uuid

STATE = os.environ.get("FAKE_CLI_STATE", "")
ARGV_OUT = os.environ.get("FAKE_CLI_ARGV", "")


def load_state():
    if STATE and os.path.exists(STATE):
        try:
            return json.load(open(STATE))
        except Exception:
            pass
    return {"sessions": {}}


def persist(state):
    if not STATE:
        return
    tmp = STATE + ".tmp"
    with open(tmp, "w") as f:
        json.dump(state, f)
    os.replace(tmp, STATE)


def main():
    args = sys.argv[1:]
    if "--version" in args:
        print("fake-cli 1.2.3")
        return 0
    if ARGV_OUT:
        with open(ARGV_OUT, "w") as f:
            json.dump(args, f)
    if not args:
        sys.stderr.write("missing command\n")
        return 2
    command = args[0]
    state = load_state()
    if command == "plain":
        prompt = sys.stdin.read()
        print("TEXT:" + prompt.strip()[:200])
        return 0
    if command in ("run", "resume"):
        prompt = sys.stdin.read()
        if command == "resume":
            sid = args[1] if len(args) > 1 else ""
            if sid not in state["sessions"]:
                sys.stderr.write("session not found: %s\n" % sid)
                return 4
            new_sid = sid
            prefix = "CLI-RESUMED"
            if "RESUME_NEW" in prompt:
                new_sid = "cli-other-" + uuid.uuid4().hex[:6]
                state["sessions"][new_sid] = {"history": []}
        else:
            new_sid = "cli-" + uuid.uuid4().hex[:10]
            state["sessions"][new_sid] = {"history": []}
            prefix = "CLI"
        state["sessions"][new_sid]["history"].append(prompt[:200])
        persist(state)
        if "SLOW" in prompt:
            print(json.dumps({"event": "message", "text": "working..."}), flush=True)
            time.sleep(120)
            return 0
        if "ERROR" in prompt:
            print(json.dumps({"event": "message", "text": "before-error"}), flush=True)
            print(json.dumps({"event": "error", "message": "simulated provider failure", "code": "rate_limited"}), flush=True)
            return 7
        if "BADJSON" in prompt:
            print("this is not json", flush=True)
        if "EXIT7" in prompt:
            return 7
        if "HUGE" in prompt:
            for _ in range(200):
                print(json.dumps({"event": "message", "text": "x" * 100}), flush=True)
            print(json.dumps({"event": "done", "session_id": new_sid}), flush=True)
            return 0
        if "ENVCHECK" in prompt:
            host_secret = os.environ.get("HOST_SECRET", "MISSING")
            fake_state = "SET" if os.environ.get("FAKE_CLI_STATE") else "MISSING"
            print(json.dumps({"event": "message", "text": "HOST_SECRET=%s FAKE_CLI_STATE=%s" % (host_secret, fake_state)}), flush=True)
            print(json.dumps({"event": "done", "session_id": new_sid}), flush=True)
            return 0
        reply = prefix + "[" + str(len(state["sessions"][new_sid]["history"])) + "]: " + prompt.strip()[:100]
        half = max(1, len(reply) // 2)
        print(json.dumps({"event": "message", "text": reply[:half]}), flush=True)
        print(json.dumps({"event": "message", "text": reply[half:]}), flush=True)
        print(json.dumps({"event": "done", "session_id": new_sid, "model": "fake-cli-model", "provider": "fake-cli-provider"}), flush=True)
        return 0
    if command == "run-arg":
        # Runner inserts `--` before the prompt argument.
        prompt = ""
        if "--" in args:
            prompt = args[args.index("--") + 1] if args.index("--") + 1 < len(args) else ""
        new_sid = "cli-" + uuid.uuid4().hex[:10]
        state["sessions"][new_sid] = {"history": [prompt[:200]]}
        persist(state)
        # Emit argv for assertions in a side-channel line (not a message event).
        print(json.dumps({"event": "message", "text": "ARG:" + prompt[:100], "session_id": new_sid}), flush=True)
        return 0
    sys.stderr.write("unknown command: %s\n" % command)
    return 2


if __name__ == "__main__":
    sys.exit(main())
