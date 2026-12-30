#!/usr/bin/env python3
"""Deterministic Pi RPC fixture for MuxLayer Agent Gateway R0 tests.

NOT the real Pi. Speaks the subset of `pi --mode rpc` JSONL protocol the native
Pi adapter depends on: get_state (sessionId/model/provider/thinkingLevel/
messageCount), prompt (text_delta updates + message_end + agent_settled),
abort, get_available_thinking_levels, and session persistence via --session-id.
"""
import json
import os
import sys
import threading
import time
import uuid

STATE = os.environ.get("PI_TEST_STATE", "")
LOCK = threading.Lock()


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


def send(obj):
    with LOCK:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()


def respond(req_id, command, data=None, error=None):
    msg = {"id": req_id, "type": "response", "command": command}
    if error is not None:
        msg["success"] = False
        msg["error"] = error
    else:
        msg["success"] = True
        if data is not None:
            msg["data"] = data
    send(msg)


def main():
    args = sys.argv[1:]
    if "--version" in args:
        print("1.5.0")
        return 0
    if "rpc" not in args:
        sys.stderr.write("fixture only supports --mode rpc\n")
        return 2
    session_arg = None
    provider = os.environ.get("PI_TEST_DEFAULT_PROVIDER", "fake-provider")
    model = os.environ.get("PI_TEST_DEFAULT_MODEL", "fake-model")
    thinking = os.environ.get("PI_TEST_DEFAULT_THINKING", "high")
    if "--session-id" in args:
        session_arg = args[args.index("--session-id") + 1]
    explicit_provider = None
    explicit_model = None
    explicit_thinking = None
    if "--provider" in args:
        explicit_provider = args[args.index("--provider") + 1]
    if "--model" in args:
        explicit_model = args[args.index("--model") + 1]
    if "--thinking" in args:
        explicit_thinking = args[args.index("--thinking") + 1]
    if os.environ.get("PI_TEST_IGNORE_MODEL", "0") != "1":
        if explicit_provider:
            provider = explicit_provider
        if explicit_model:
            model = explicit_model
    if explicit_thinking:
        thinking = explicit_thinking
    state = load_state()
    if session_arg and session_arg in state["sessions"]:
        sid = session_arg
        session = state["sessions"][sid]
    else:
        sid = session_arg or ("pi-" + uuid.uuid4().hex[:10])
        if session_arg:
            # Simulate Pi creating a brand-new (empty) session with the requested id.
            session = {"messages": [], "fresh": True}
        else:
            session = {"messages": [], "created": True}
        state["sessions"][sid] = session
        persist(state)
    active_abort = threading.Event()
    abort_requested = {"value": False}
    abort_lock = threading.Lock()

    def handle_prompt(req_id, message):
        session["messages"].append(message)
        persist(state)
        respond(req_id, "prompt", {"disposition": "handled"})
        send({"type": "agent_start"})
        if "SLOW" in message:
            send({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": "working..."}})
            while not abort_requested["value"]:
                time.sleep(0.02)
            with abort_lock:
                abort_requested["value"] = False
            send({"type": "message_end", "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "working..."}],
                "model": model, "provider": provider, "thinkingLevel": thinking,
                "stopReason": "aborted", "usage": {},
            }})
            send({"type": "agent_end", "messages": []})
            send({"type": "agent_settled", "aborted": True})
            return
        if "ERROR" in message:
            send({"type": "message_end", "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": ""}],
                "model": model, "provider": provider,
                "stopReason": "error",
                "errorMessage": "HTTP 429 rate limit exceeded",
                "usage": {},
            }})
            send({"type": "agent_end", "messages": []})
            send({"type": "agent_settled", "aborted": False})
            return
        reply = "PI[%d]: %s" % (len(session["messages"]), message[:80])
        half = max(1, len(reply) // 2)
        send({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": reply[:half]}})
        send({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": reply[half:]}})
        send({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": reply}],
            "model": model, "provider": provider, "thinkingLevel": thinking,
            "stopReason": "stop", "usage": {},
        }})
        send({"type": "agent_end", "messages": []})
        send({"type": "agent_settled", "aborted": False})

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            cmd = json.loads(line)
        except Exception:
            continue
        cid = cmd.get("id")
        ctype = cmd.get("type")
        if ctype == "get_state":
            respond(cid, "get_state", {
                "model": {"id": model, "provider": provider},
                "thinkingLevel": thinking,
                "isStreaming": False,
                "sessionId": sid,
                "sessionFile": "/tmp/" + sid + ".jsonl",
                "messageCount": len(session["messages"]),
                "pendingMessageCount": 0,
            })
        elif ctype == "get_available_thinking_levels":
            respond(cid, "get_available_thinking_levels", {"levels": ["off", "minimal", "low", "medium", "high", "xhigh", "max"]})
        elif ctype == "prompt":
            t = threading.Thread(target=handle_prompt, args=(cid, cmd.get("message", "")), daemon=True)
            t.start()
        elif ctype == "abort":
            with abort_lock:
                abort_requested["value"] = True
            respond(cid, "abort", None)
        elif ctype == "set_model":
            provider = cmd.get("provider", provider)
            model = cmd.get("modelId", model)
            respond(cid, "set_model", {"id": model, "provider": provider})
        elif ctype == "set_thinking_level":
            thinking = cmd.get("level", thinking)
            respond(cid, "set_thinking_level", None)
        else:
            respond(cid, ctype or "unknown", None, error="unknown command")
    return 0


if __name__ == "__main__":
    sys.exit(main())
