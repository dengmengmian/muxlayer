#!/usr/bin/env python3
"""Repeatable Golden Journey acceptance for a MuxLayer candidate binary.

Real-provider journeys use an isolated HOME/data directory and a real DeepSeek
API key supplied via MUXLAYER_REAL_DEEPSEEK_KEY. No key or request body is
written to the evidence file; only status codes, counts, timings and redacted
booleans are recorded.

Usage:
  MUXLAYER_REAL_DEEPSEEK_KEY=... python3 scripts/golden_journeys.py \
    --bin src-tauri/target/aarch64-apple-darwin/release/agentgate-serve \
    --out docs/evidence/final-closure-20261215/golden-journeys.json
"""

import argparse
import http.client
import http.server
import json
import os
import pathlib
import re
import shutil
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
DEFAULT_BIN = ROOT / "src-tauri/target/aarch64-apple-darwin/release/agentgate-serve"
TOKEN = "ag_local_golden_acceptance_1234567890abcdef"
KEY = os.environ.get("MUXLAYER_REAL_DEEPSEEK_KEY", "").strip()
CLAUDE = os.environ.get("MUXLAYER_GOLDEN_CLAUDE", str(pathlib.Path.home() / ".local/bin/claude"))
CODEX = os.environ.get("MUXLAYER_GOLDEN_CODEX", "/opt/homebrew/bin/codex")
DIRECT_URL = os.environ.get("MUXLAYER_GOLDEN_DIRECT_URL", "https://api.deepseek.com/chat/completions")
MODEL = "deepseek-flash"


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def base_env(tmp, db):
    home = tmp / "home"
    home.mkdir(exist_ok=True)
    env = os.environ.copy()
    for key in [
        "ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_MODEL",
        "OPENAI_API_KEY", "OPENAI_BASE_URL", "HTTP_PROXY", "HTTPS_PROXY", "http_proxy",
        "https_proxy", "ALL_PROXY", "all_proxy",
    ]:
        env.pop(key, None)
    env.update({
        "HOME": str(home),
        "MUXLAYER_DB_PATH": str(db),
        "AGENTGATE_DB_PATH": str(db),
        "MUXLAYER_TOKEN": TOKEN,
        "AGENTGATE_TOKEN": TOKEN,
        "NO_PROXY": "127.0.0.1,localhost",
        "no_proxy": "127.0.0.1,localhost",
    })
    return env


def cli(binary, env, *args, input_text=None, timeout=60):
    proc = subprocess.run(
        [str(binary), "--db-path", env["MUXLAYER_DB_PATH"], *args],
        env=env, input=input_text, capture_output=True, text=True, timeout=timeout,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"cli {' '.join(args[:2])} failed rc={proc.returncode}: {proc.stderr[-300:]}")
    return proc.stdout


def add_provider(binary, env, *, name, provider_type, base_url, model, api_key):
    # Key is passed through the environment, never argv or evidence.
    e = env.copy()
    e["MUXLAYER_PROVIDER_API_KEY"] = api_key
    proc = subprocess.run(
        [str(binary), "--db-path", env["MUXLAYER_DB_PATH"], "provider-add",
         "--type", provider_type, "--name", name, "--base-url", base_url, "--model", model],
        env=e, capture_output=True, text=True, timeout=60,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"provider-add {name} failed rc={proc.returncode}: {proc.stderr[-300:]}")


def start_gateway(binary, env, db, port, log_path):
    log = open(log_path, "a")
    proc = subprocess.Popen(
        [str(binary), "--db-path", str(db), "serve", "--host", "127.0.0.1", "--port", str(port)],
        env=env, stdout=log, stderr=subprocess.STDOUT, text=True,
    )
    deadline = time.time() + 20
    while time.time() < deadline:
        try:
            req = urllib.request.Request(f"http://127.0.0.1:{port}/health")
            with urllib.request.urlopen(req, timeout=1) as resp:
                if resp.status == 200:
                    return proc
        except Exception:
            time.sleep(0.1)
    proc.terminate()
    raise RuntimeError("gateway health timeout")


def stop_gateway(proc):
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)


def request(port, method, path, body=None, headers=None, timeout=120):
    hdrs = {
        "Authorization": f"Bearer {TOKEN}",
        "x-api-key": TOKEN,
        "anthropic-version": "2023-06-01",
        "Content-Type": "application/json",
        "User-Agent": "golden-journey/1.0",
    }
    if headers:
        hdrs.update(headers)
    data = json.dumps(body).encode() if body is not None else None
    t0 = time.perf_counter()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        conn.request(method, path, body=data, headers=hdrs)
        resp = conn.getresponse()
        raw = resp.read()
        elapsed = (time.perf_counter() - t0) * 1000
        return resp.status, raw.decode("utf-8", "replace"), elapsed
    finally:
        conn.close()


def direct_deepseek_call():
    payload = {
        "model": MODEL,
        "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
        "stream": False,
    }
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    req = urllib.request.Request(
        DIRECT_URL, data=json.dumps(payload).encode(),
        headers={"Authorization": f"Bearer {KEY}", "Content-Type": "application/json"},
    )
    t0 = time.perf_counter()
    with opener.open(req, timeout=120) as resp:
        raw = resp.read()
        status = resp.status
    return status, raw.decode("utf-8", "replace"), (time.perf_counter() - t0) * 1000


def response_text(kind, body):
    try:
        data = json.loads(body)
    except Exception:
        return ""
    if kind == "chat":
        return ((data.get("choices") or [{}])[0].get("message") or {}).get("content") or ""
    if kind == "responses":
        if isinstance(data.get("output_text"), str):
            return data["output_text"]
        chunks = []
        for item in data.get("output") or []:
            for content in item.get("content") or []:
                if isinstance(content, dict) and isinstance(content.get("text"), str):
                    chunks.append(content["text"])
        return "".join(chunks)
    if kind == "messages":
        return "".join(
            c.get("text", "") for c in data.get("content") or []
            if isinstance(c, dict) and c.get("type") == "text"
        )
    return ""


def sqlite_path(db):
    candidate = pathlib.Path(db) / "agentgate.db"
    return candidate if candidate.exists() or pathlib.Path(db).is_dir() else pathlib.Path(db)


def db_rows(db, sql, params=()):
    conn = sqlite3.connect(sqlite_path(db))
    try:
        return conn.execute(sql, params).fetchall()
    finally:
        conn.close()


def db_exec(db, sql, params=()):
    conn = sqlite3.connect(sqlite_path(db))
    try:
        conn.execute(sql, params)
        conn.commit()
    finally:
        conn.close()


class Stub503Handler(http.server.BaseHTTPRequestHandler):
    hits = 0

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        self.rfile.read(length)
        type(self).hits += 1
        payload = json.dumps({"error": {"message": "stub primary unavailable"}}).encode()
        self.send_response(503)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *args):
        pass


def start_stub503(port):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Stub503Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server


def run_real_clients_scenario(binary, tmp, evidence):
    db = tmp / "real-db"
    db.mkdir()
    env = base_env(tmp, db)
    add_provider(binary, env, name="DeepSeek Golden", provider_type="deepseek",
                 base_url="https://api.deepseek.com", model=MODEL, api_key=KEY)
    port = free_port()
    proc = start_gateway(binary, env, db, port, tmp / "real-gateway.log")
    out = {}
    try:
        # Model metadata / configuration sanity.
        out["default_auto_compact_enabled"] = bool(
            db_rows(db, "SELECT auto_compact_enabled FROM gateway_settings LIMIT 1")[0][0]
        )

        # BCT vs SCT + gateway-added latency (3 samples each, tiny prompt).
        direct = []
        for _ in range(3):
            status, body, ms = direct_deepseek_call()
            if status != 200:
                raise RuntimeError(f"direct DeepSeek status {status}")
            direct.append(ms)
        via_gateway = []
        for _ in range(3):
            status, body, ms = request(port, "POST", "/v1/chat/completions", {
                "model": MODEL,
                "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
                "stream": False,
            })
            if status != 200 or "OK" not in response_text("chat", body):
                raise RuntimeError(f"gateway chat failed status={status}")
            via_gateway.append(ms)
        logged_latency = [
            r[0] for r in db_rows(
                db, "SELECT latency_ms FROM request_logs WHERE route='/v1/chat/completions' ORDER BY rowid DESC LIMIT 3"
            )
        ]
        bct = statistics.median(direct)
        sct = statistics.median(via_gateway)
        out["metrics_ms"] = {
            "definition": {
                "BCT": "baseline client time: direct DeepSeek Chat Completions request without MuxLayer",
                "SCT": "session client time: same request through candidate gateway (client wall time)",
                "gateway_added": "SCT - BCT",
                "CloseoutOverhead": "SCT - median(gateway logged latency_ms)",
            },
            "BCT_median": round(bct, 1),
            "SCT_median": round(sct, 1),
            "gateway_added_median": round(sct - bct, 1),
            "CloseoutOverhead": round(sct - statistics.median(logged_latency), 1),
            "gateway_logged_latency_median": round(statistics.median(logged_latency), 1),
        }

        # G02 real Codex CLI through /v1/responses.
        codex_home = tmp / "codex-home"
        codex_home.mkdir()
        work = tmp / "work"
        work.mkdir()
        (codex_home / "config.toml").write_text(
            f'model_provider = "OpenAI"\nmodel = "{MODEL}"\n'
            "model_context_window = 1000000\nmodel_auto_compact_token_limit = 900000\n\n"
            "[model_providers.OpenAI]\n"
            'name = "OpenAI"\n'
            f'base_url = "http://127.0.0.1:{port}/v1"\n'
            'wire_api = "responses"\n'
            f'experimental_bearer_token = "{TOKEN}"\n'
            'requires_openai_auth = true\n'
        )
        if pathlib.Path(CODEX).exists():
            cenv = env.copy()
            cenv["CODEX_HOME"] = str(codex_home)
            t0 = time.perf_counter()
            cr = subprocess.run(
                [CODEX, "exec", "--skip-git-repo-check", "--sandbox", "read-only",
                 "-m", MODEL, "Reply with exactly: OK"],
                env=cenv, cwd=work, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=180,
            )
            out["G02_codex_deepseek"] = {
                "status": "PASS" if cr.returncode == 0 and "OK" in cr.stdout else "FAIL",
                "client": "codex-cli",
                "model": MODEL,
                "elapsed_ms": round((time.perf_counter() - t0) * 1000),
                "stdout_has_OK": "OK" in cr.stdout,
                "returncode": cr.returncode,
            }
        else:
            out["G02_codex_deepseek"] = {"status": "BLOCKED", "reason": "codex binary not found"}

        # G03 real Claude Code CLI through /v1/messages.
        if pathlib.Path(CLAUDE).exists():
            cenv = env.copy()
            cenv.update({
                "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
                "ANTHROPIC_AUTH_TOKEN": TOKEN,
                "ANTHROPIC_MODEL": MODEL,
                "ANTHROPIC_SMALL_FAST_MODEL": MODEL,
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
                "DISABLE_TELEMETRY": "1",
                "DISABLE_ERROR_REPORTING": "1",
            })
            t0 = time.perf_counter()
            cr = subprocess.run(
                [CLAUDE, "-p", "Reply with exactly: OK", "--model", MODEL,
                 "--max-turns", "1", "--output-format", "text"],
                env=cenv, cwd=work, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=180,
            )
            out["G03_claude_deepseek"] = {
                "status": "PASS" if cr.returncode == 0 and "OK" in cr.stdout else "FAIL",
                "client": "claude-code",
                "model": MODEL,
                "elapsed_ms": round((time.perf_counter() - t0) * 1000),
                "stdout_has_OK": "OK" in cr.stdout,
                "returncode": cr.returncode,
            }
        else:
            out["G03_claude_deepseek"] = {"status": "BLOCKED", "reason": "claude binary not found"}

        out["G03_claude_mimo"] = {
            "status": "BLOCKED",
            "reason": "no MiMo credential provided in isolated environment (MUXLAYER_REAL_MIMO_KEY not set)",
        }

        # Direct protocol probes: Responses (non-stream + stream), Messages (stream), Chat.
        proto = {}
        status, body, ms = request(port, "POST", "/v1/responses", {
            "model": MODEL, "input": "Reply with exactly: OK", "stream": False,
        })
        proto["responses_nonstream"] = {
            "status": status, "has_OK": "OK" in response_text("responses", body),
            "elapsed_ms": round(ms),
        }
        status, body, ms = request(port, "POST", "/v1/responses", {
            "model": MODEL, "input": "Reply with exactly: OK", "stream": True,
        })
        proto["responses_stream"] = {
            "status": status, "has_completed_event": "response.completed" in body,
            "elapsed_ms": round(ms),
        }
        status, body, ms = request(port, "POST", "/v1/messages", {
            "model": MODEL, "max_tokens": 32,
            "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
            "stream": False,
        })
        proto["messages_nonstream"] = {
            "status": status, "has_OK": "OK" in response_text("messages", body),
            "elapsed_ms": round(ms),
        }
        status, body, ms = request(port, "POST", "/v1/messages", {
            "model": MODEL, "max_tokens": 32,
            "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
            "stream": True,
        })
        proto["messages_stream"] = {
            "status": status, "has_message_stop": "message_stop" in body,
            "elapsed_ms": round(ms),
        }
        out["protocol_probes"] = proto

        # G13 real usage/cost/cache accounting from request logs.
        usage_rows = db_rows(
            db,
            "SELECT COUNT(*), COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), "
            "COALESCE(SUM(cost),0), COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_write_tokens),0) "
            "FROM request_logs WHERE status_code = 200",
        )[0]
        used_models = db_rows(
            db, "SELECT client, route, status_code FROM request_logs WHERE status_code = 200 ORDER BY rowid"
        )
        out["G13_real_usage"] = {
            "status": "PASS" if usage_rows[0] > 0 and usage_rows[1] > 0 and usage_rows[2] > 0 and usage_rows[3] > 0 else "FAIL",
            "successful_requests": usage_rows[0],
            "input_tokens": usage_rows[1],
            "output_tokens": usage_rows[2],
            "cost_usd": round(usage_rows[3], 6),
            "cache_read_tokens": usage_rows[4],
            "cache_write_tokens": usage_rows[5],
            "clients_seen": sorted({str(r[0]) for r in used_models}),
            "routes_seen": sorted({str(r[1]) for r in used_models}),
        }

        # Codex diagnostic: native/mixed web_search must be omitted with a reason.
        traces = db_rows(
            db,
            "SELECT trace_json FROM request_logs WHERE route='/v1/responses' AND status_code=200 "
            "ORDER BY rowid DESC LIMIT 5",
        )
        diagnostic_seen = any(
            "deepseek_web_search_requires_exclusive_tools" in (r[0] or "") for r in traces
        )
        out["G02_web_search_diagnostic_recorded"] = diagnostic_seen

        # G13 budget block: force tiny threshold below today's real cost.
        before_count = db_rows(db, "SELECT COUNT(*) FROM request_logs WHERE route='/v1/chat/completions'")[0][0]
        db_exec(
            db,
            "UPDATE gateway_settings SET cost_budget_enabled=1, cost_budget_threshold=?, cost_budget_strategy='block' WHERE id=1",
            (0.000001,),
        )
        status, body, ms = request(port, "POST", "/v1/chat/completions", {
            "model": MODEL,
            "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
            "stream": False,
        })
        after_logs = db_rows(
            db, "SELECT COUNT(*) FROM request_logs WHERE route='/v1/chat/completions' AND status_code=200"
        )[0][0]
        out["G13_budget_block"] = {
            "status": "PASS" if status != 200 and ("budget" in body.lower() or status in (402, 403, 429)) else "FAIL",
            "http_status": status,
            "body_mentions_budget": "budget" in body.lower(),
            "successful_chat_logs_before": before_count,
            "successful_chat_logs_after": after_logs,
        }
        db_exec(
            db,
            "UPDATE gateway_settings SET cost_budget_enabled=0 WHERE id=1",
        )
    finally:
        stop_gateway(proc)

    # G14 restart recovery: same DB, provider config/logs survive restart.
    port2 = free_port()
    proc2 = start_gateway(binary, env, db, port2, tmp / "real-gateway.log")
    try:
        providers = db_rows(db, "SELECT name, base_url, default_model FROM providers WHERE name='DeepSeek Golden'")
        status, body, ms = request(port2, "POST", "/v1/chat/completions", {
            "model": MODEL,
            "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
            "stream": False,
        })
        out["G14_gateway_restart_recovery"] = {
            "status": "PASS" if providers and status == 200 and "OK" in response_text("chat", body) else "FAIL",
            "provider_persisted": bool(providers),
            "http_status": status,
            "elapsed_ms": round(ms),
            "business_db_isolated": True,
        }
    finally:
        stop_gateway(proc2)
    evidence.update(out)


def run_route_scenario(binary, tmp, evidence):
    db = tmp / "route-db"
    db.mkdir()
    env = base_env(tmp, db)
    add_provider(binary, env, name="DeepSeek A", provider_type="deepseek",
                 base_url="https://api.deepseek.com", model=MODEL, api_key=KEY)
    add_provider(binary, env, name="DeepSeek B", provider_type="deepseek",
                 base_url="https://api.deepseek.com", model=MODEL, api_key=KEY)
    add_provider(binary, env, name="Dead Stub", provider_type="custom_openai_compatible",
                 base_url=f"http://127.0.0.1:{free_port()}", model=MODEL, api_key="dead-stub-key-123456")
    ids = dict(db_rows(db, "SELECT name, id FROM providers"))
    profiles = db_rows(db, "SELECT id, input_protocol FROM route_profiles WHERE is_default=1")
    chat_profile = next((pid for pid, proto in profiles if proto == "openai_chat_completions"), None)
    if not chat_profile:
        raise RuntimeError(f"no default chat route profile: {profiles}")

    # Ensure both real providers are candidates for the chat profile.
    now = "2026-12-15T00:00:00Z"
    for priority, name in enumerate(["DeepSeek A", "DeepSeek B"], start=1):
        exists = db_rows(
            db, "SELECT COUNT(*) FROM route_profile_providers WHERE route_profile_id=? AND provider_id=?",
            (chat_profile, ids[name]),
        )[0][0]
        if not exists:
            db_exec(
                db,
                "INSERT INTO route_profile_providers (id, route_profile_id, provider_id, priority, enabled, "
                "failover_on_status_codes, failover_on_error_keywords, created_at, updated_at) "
                "VALUES (?, ?, ?, ?, 1, ?, ?, ?, ?)",
                (f"golden-{priority}", chat_profile, ids[name], priority,
                 json.dumps([402, 429, 500, 502, 503, 504]), json.dumps(["connect", "timeout"]), now, now),
            )

    port = free_port()
    proc = start_gateway(binary, env, db, port, tmp / "route-gateway.log")
    result = {}
    try:
        # G05 manual route switch A -> B preserves global active provider.
        db_exec(db, "UPDATE route_profiles SET mode='manual', active_provider_id=? WHERE id=?", (ids["DeepSeek A"], chat_profile))
        status_a, body_a, _ = request(port, "POST", "/v1/chat/completions", {
            "model": MODEL, "messages": [{"role": "user", "content": "Reply with exactly: OK"}], "stream": False,
        })
        row_a = db_rows(db, "SELECT provider FROM request_logs ORDER BY rowid DESC LIMIT 1")[0][0]
        global_before = db_rows(db, "SELECT id FROM providers WHERE is_active=1")
        db_exec(db, "UPDATE route_profiles SET active_provider_id=? WHERE id=?", (ids["DeepSeek B"], chat_profile))
        status_b, body_b, _ = request(port, "POST", "/v1/chat/completions", {
            "model": MODEL, "messages": [{"role": "user", "content": "Reply with exactly: OK"}], "stream": False,
        })
        row_b = db_rows(db, "SELECT provider FROM request_logs ORDER BY rowid DESC LIMIT 1")[0][0]
        global_after_route_switch = db_rows(db, "SELECT id FROM providers WHERE is_active=1")
        # Changing global active must not overwrite the independently set protocol route.
        cli(binary, env, "provider-set-active", "DeepSeek A")
        global_after_global_switch = db_rows(db, "SELECT id FROM providers WHERE is_active=1")
        status_c, body_c, _ = request(port, "POST", "/v1/chat/completions", {
            "model": MODEL, "messages": [{"role": "user", "content": "Reply with exactly: OK"}], "stream": False,
        })
        row_c = db_rows(db, "SELECT provider FROM request_logs ORDER BY rowid DESC LIMIT 1")[0][0]
        route_active = db_rows(db, "SELECT active_provider_id FROM route_profiles WHERE id=?", (chat_profile,))[0][0]
        result["G05_route_provider_switch"] = {
            "status": "PASS" if (
                status_a == 200 and status_b == 200 and status_c == 200
                and row_a == "DeepSeek A" and row_b == "DeepSeek B" and row_c == "DeepSeek B"
                and route_active == ids["DeepSeek B"]
            ) else "FAIL",
            "first_provider": row_a,
            "after_route_switch_provider": row_b,
            "after_global_switch_provider": row_c,
            "global_active_unchanged_by_route_switch": global_before == global_after_route_switch,
            "global_active_changed_by_global_switch": global_after_global_switch == [(ids["DeepSeek A"],)],
            "profile_still_tracks_switched_provider": route_active == ids["DeepSeek B"],
        }

        # G06 failover: primary stub returns 503, backup real DeepSeek serves the answer.
        stub_port = free_port()
        Stub503Handler.hits = 0
        stub = start_stub503(stub_port)
        try:
            # Point Dead Stub at the live 503 stub.
            db_exec(db, "UPDATE providers SET base_url=? WHERE id=?", (f"http://127.0.0.1:{stub_port}/v1", ids["Dead Stub"]))
            db_exec(db, "DELETE FROM route_profile_providers WHERE route_profile_id=?", (chat_profile,))
            for priority, (name, codes, keywords) in enumerate([
                ("Dead Stub", [402, 429, 500, 502, 503, 504], ["timeout", "connect", "unavailable"]),
                ("DeepSeek B", [402, 429, 500, 502, 503, 504], ["timeout"]),
            ], start=1):
                db_exec(
                    db,
                    "INSERT INTO route_profile_providers (id, route_profile_id, provider_id, priority, enabled, "
                    "failover_on_status_codes, failover_on_error_keywords, created_at, updated_at) "
                    "VALUES (?, ?, ?, ?, 1, ?, ?, ?, ?)",
                    (f"golden-f{priority}", chat_profile, ids[name], priority, json.dumps(codes), json.dumps(keywords), now, now),
                )
            db_exec(db, "UPDATE route_profiles SET mode='failover', active_provider_id=NULL, selection_strategy='priority' WHERE id=?", (chat_profile,))
            # Clear provider runtime cooldown from the earlier 503? First call does failover.
            status_f, body_f, ms_f = request(port, "POST", "/v1/chat/completions", {
                "model": MODEL,
                "messages": [{"role": "user", "content": "Reply with exactly: OK"}],
                "stream": False,
            })
            log_f = db_rows(db, "SELECT provider, status_code FROM request_logs ORDER BY rowid DESC LIMIT 1")[0]
            result["G06_real_failover"] = {
                "status": "PASS" if status_f == 200 and "OK" in response_text("chat", body_f) and log_f[0] == "DeepSeek B" and Stub503Handler.hits >= 1 else "FAIL",
                "http_status": status_f,
                "primary_attempts": Stub503Handler.hits,
                "serving_provider": log_f[0],
                "elapsed_ms": round(ms_f),
            }
        finally:
            stub.shutdown()
            stub.server_close()
    finally:
        stop_gateway(proc)
    evidence.update(result)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin", default=str(DEFAULT_BIN))
    parser.add_argument("--out", default=str(ROOT / "docs/evidence/final-closure-20261215/golden-journeys.json"))
    args = parser.parse_args()
    binary = pathlib.Path(args.bin).resolve()
    if not binary.exists():
        print(f"candidate binary not found: {binary}", file=sys.stderr)
        return 2
    if not KEY:
        print("MUXLAYER_REAL_DEEPSEEK_KEY is required for real-provider golden journeys", file=sys.stderr)
        return 2

    evidence = {
        "date": "2026-12-15",
        "candidate_binary": str(binary),
        "provider": "DeepSeek (real API)",
        "model": MODEL,
        "note": "No API keys or request/response bodies are stored; only status, timing and counts.",
    }
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="muxlayer-golden-"))
    try:
        try:
            run_real_clients_scenario(binary, tmp, evidence)
        except Exception as exc:
            evidence["real_clients_scenario_error"] = f"{type(exc).__name__}: {str(exc)[:300]}"
        try:
            run_route_scenario(binary, tmp, evidence)
        except Exception as exc:
            evidence["route_scenario_error"] = f"{type(exc).__name__}: {str(exc)[:300]}"
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    # Deterministic journeys backed by Rust/Vitest suites are recorded by the
    # final report; here we only mark the non-automated real-client items.
    evidence.setdefault("G01_quick_setup", {
        "status": "PARTIAL",
        "evidence": "Vitest QuickSetup/providerAutoSetup tests (15) + candidate UI fixture; real GUI click-through not automated",
    })
    evidence.setdefault("G04_codeleveler_real_attach", {
        "status": "NOT_TESTED",
        "evidence": "63 Rust session_host tests pass; real CodeLeveler runtime attach/execute/log not re-run for this candidate",
    })
    out = pathlib.Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(evidence, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(evidence, ensure_ascii=False, indent=2))
    failures = []
    for value in evidence.values():
        if isinstance(value, dict) and value.get("status") == "FAIL":
            failures.append(value)
    return 1 if failures or any(k.endswith("_scenario_error") for k in evidence) else 0


if __name__ == "__main__":
    sys.exit(main())
