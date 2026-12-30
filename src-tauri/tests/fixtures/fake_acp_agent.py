#!/usr/bin/env python3
"""Deterministic ACP v1 protocol fixture for MuxLayer Agent Gateway R0 tests.

NOT a real coding agent. Implements the ACP v1 JSON-RPC surface over stdio:
initialize (capability negotiation), session/new, session/load, session/prompt
(streaming agent_message_chunk), session/cancel, session/request_permission
(the client must reject it in read-only mode), and persistence for resume.
"""
import json
import os
import sys
import threading
import time
import uuid

STATE = os.environ.get("FAKE_ACP_STATE", "")
PERM_OUT = os.environ.get("FAKE_ACP_PERM_OUT", "")
WRITE_LOCK = threading.Lock()
SESSIONS = {}
CANCEL_EVENTS = {}
PENDING = {}


def load_state():
    global SESSIONS
    if STATE and os.path.exists(STATE):
        try:
            SESSIONS = json.load(open(STATE))
        except Exception:
            SESSIONS = {}


def persist():
    if not STATE:
        return
    tmp = STATE + ".tmp"
    with open(tmp, "w") as f:
        json.dump(SESSIONS, f)
    os.replace(tmp, STATE)


def send(obj):
    with WRITE_LOCK:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()


def respond(req_id, result=None, error=None):
    msg = {"jsonrpc": "2.0", "id": req_id}
    if error is not None:
        msg["error"] = error
    else:
        msg["result"] = result
    send(msg)


def notify(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})


def handle_prompt(req_id, params):
    sid = params.get("sessionId")
    blocks = params.get("prompt") or []
    text = " ".join(b.get("text", "") for b in blocks if isinstance(b, dict))
    if sid not in SESSIONS:
        respond(req_id, error={"code": -32000, "message": "session not found"})
        return
    SESSIONS[sid]["history"].append(text)
    persist()
    if "MALFORMED" in text:
        sys.stdout.write("this is not json\n")
        sys.stdout.flush()
    if "PERM" in text:
        cap_id = "perm-" + uuid.uuid4().hex[:8]
        PENDING[cap_id] = None
        send({
            "jsonrpc": "2.0",
            "id": cap_id,
            "method": "session/request_permission",
            "params": {
                "sessionId": sid,
                "toolCall": {"toolCallId": "tc1", "title": "Write file", "kind": "edit"},
                "options": [
                    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
                ],
            },
        })
        outcome = "timeout"
        deadline = time.time() + 8
        while time.time() < deadline:
            if PENDING.get(cap_id) is not None:
                outcome = json.dumps(PENDING[cap_id])
                break
            time.sleep(0.02)
        PENDING.pop(cap_id, None)
        if PERM_OUT:
            with open(PERM_OUT, "w") as f:
                f.write(outcome)
        reply = "PERM-OUTCOME: " + outcome
        notify("session/update", {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": reply}},
        })
        respond(req_id, {"stopReason": "end_turn"})
        return
    if "SLOW" in text:
        notify("session/update", {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "working..."}},
        })
        ev = CANCEL_EVENTS.setdefault(sid, threading.Event())
        cancelled = ev.wait(timeout=60)
        ev.clear()
        respond(req_id, {"stopReason": "cancelled" if cancelled else "end_turn"})
        return
    if "ERROR" in text:
        notify("session/update", {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "partial"}},
        })
        respond(req_id, {"stopReason": "refusal"})
        return
    if "AUTHERR" in text:
        respond(req_id, error={"code": -32000, "message": "Authentication required"})
        return
    history_len = len(SESSIONS[sid]["history"])
    prefix = "ACP-RESUMED" if SESSIONS[sid].get("loaded") else "ACP"
    reply = f"{prefix}[{history_len}]: {text[:120]}"
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": reply[:12]}},
        },
    })
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": reply[12:]}},
        },
    })
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": sid,
            "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thinking"}},
        },
    })
    respond(req_id, {"stopReason": "end_turn"})


def main():
    load_state()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        method = msg.get("method")
        req_id = msg.get("id")
        params = msg.get("params") or {}
        if method is None and req_id is not None:
            # Client response to our permission request.
            if str(req_id).startswith("perm-"):
                PENDING[str(req_id)] = msg.get("result") or msg.get("error")
            continue
        if method == "initialize":
            respond(req_id, {
                "protocolVersion": 1,
                "agentInfo": {"name": "fake-acp-fixture", "version": "0.1.0"},
                "agentCapabilities": {
                    "loadSession": os.environ.get("FAKE_ACP_LOAD", "1") == "1",
                    "promptCapabilities": {"image": False, "audio": False, "embeddedContext": False},
                    "sessionCapabilities": {"resume": os.environ.get("FAKE_ACP_LOAD", "1") == "1"},
                    "mcpCapabilities": {"http": False, "sse": False},
                },
                "authMethods": [],
            })
        elif method == "session/new":
            cwd = params.get("cwd", "")
            sid = "acp-" + uuid.uuid4().hex[:12]
            SESSIONS[sid] = {"cwd": cwd, "history": [], "loaded": False}
            persist()
            respond(req_id, {"sessionId": sid, "models": {"currentModelId": "fake-acp-model"}})
        elif method == "session/load":
            sid = params.get("sessionId")
            if sid in SESSIONS:
                SESSIONS[sid]["loaded"] = True
                persist()
                # ACP replay: history updates must not leak into the next answer.
                send({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": sid,
                        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "REPLAYED-HISTORY"}},
                    },
                })
                respond(req_id, {})
            else:
                respond(req_id, error={"code": -32000, "message": "session not found"})
        elif method == "session/prompt":
            t = threading.Thread(target=handle_prompt, args=(req_id, params), daemon=True)
            t.start()
        elif method == "session/cancel":
            sid = params.get("sessionId")
            ev = CANCEL_EVENTS.setdefault(sid, threading.Event())
            ev.set()
        elif method == "session/close":
            respond(req_id, {})
        elif req_id is not None:
            respond(req_id, error={"code": -32601, "message": "method not found: %s" % method})


if __name__ == "__main__":
    main()
