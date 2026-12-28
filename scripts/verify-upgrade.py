#!/usr/bin/env python3
"""旧版数据升级验证：旧程序建库 → 写入复杂数据 → 新程序打开 → 逐项比对。

全程在临时 HOME 里运行，不读写真实数据。供应商是本机模拟的，
所以这里证明的是数据兼容，不是真实供应商可用。

用法：
  python3 scripts/verify-upgrade.py --old <旧 agentgate-serve> --new <新 agentgate-serve> [--out 报告.json]
"""

import argparse
import contextlib
import http.server
import json
import os
import pathlib
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

# 内置价格表随版本更新，只比对用户自己设的价格（另有专门检查）。
REFRESHED_TABLES = {"model_pricing"}
results = []
untested = []


def check(name, ok, detail=""):
    results.append({"name": name, "ok": bool(ok), "detail": str(detail)[:400]})
    print("PASS" if ok else "FAIL", name, "" if ok else detail)


class Upstream(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        is_bad = self.path.startswith("/bad")
        body = {"error": {"message": "rate limited"}} if is_bad else {
            "id": "c1", "object": "chat.completion", "model": "m",
            "choices": [{"index": 0, "finish_reason": "stop",
                         "message": {"role": "assistant", "content": "OK"}}],
            "usage": {"prompt_tokens": 1000, "completion_tokens": 100, "total_tokens": 1100},
        }
        raw = json.dumps(body).encode()
        self.send_response(429 if is_bad else 200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Box:
    """一个隔离 HOME 加一个数据库目录。"""

    def __init__(self, root, name):
        self.home = root / name
        self.db_dir = self.home / "db"
        self.db_dir.mkdir(parents=True)
        self.env = {"HOME": str(self.home), "PATH": os.environ["PATH"], "RUST_LOG": "warn"}

    def cli(self, binary, *args):
        out = subprocess.run([binary, "--db-path", str(self.db_dir), *args], env=self.env,
                             capture_output=True, text=True, timeout=60)
        return out.returncode, out.stdout + out.stderr

    def db_file(self):
        return next(p for p in self.db_dir.rglob("*") if p.suffix in (".db", ".sqlite", ".sqlite3"))

    @contextlib.contextmanager
    def db(self):
        conn = sqlite3.connect(self.db_file())
        conn.row_factory = sqlite3.Row
        try:
            yield conn
            conn.commit()
        finally:
            conn.close()

    @contextlib.contextmanager
    def gateway(self, binary):
        port = free_port()
        log = open(self.home / "gateway.log", "a")
        proc = subprocess.Popen([binary, "--db-path", str(self.db_dir), "serve", "--port", str(port)],
                                env=self.env, stdout=log, stderr=log)
        try:
            for _ in range(100):
                with socket.socket() as s:
                    if s.connect_ex(("127.0.0.1", port)) == 0:
                        break
                if proc.poll() is not None:
                    raise RuntimeError((self.home / "gateway.log").read_text()[-600:])
                time.sleep(0.1)
            yield port
        finally:
            proc.terminate()
            proc.wait(timeout=15)
            log.close()

    def token(self, binary):
        _, out = self.cli(binary, "token")
        return next(w for w in out.split() if w.startswith("ag_"))

    def ask(self, port, token, model="client-model"):
        body = json.dumps({"model": model, "input": "hi", "stream": False}).encode()
        req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/responses", body, {
            "content-type": "application/json", "authorization": f"Bearer {token}"})
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                return resp.status
        except urllib.error.HTTPError as e:
            return e.code


def columns(conn, table):
    return [r[1] for r in conn.execute(f"PRAGMA table_info({table})")]


def snapshot(conn):
    """每张表的旧列内容；升级后用同一组列再取一次比对。"""
    taken = {}
    names = [r[0] for r in conn.execute(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")]
    for table in sorted(set(names) - REFRESHED_TABLES):
        cols = columns(conn, table)
        rows = conn.execute(f"SELECT {','.join(cols)} FROM {table} ORDER BY 1").fetchall()
        taken[table] = (cols, [tuple(r) for r in rows])
    return taken


def compare(conn, before):
    for table, (cols, rows) in before.items():
        if not rows:
            untested.append(table)
            continue
        missing = set(cols) - set(columns(conn, table))
        if missing:
            check(f"{table} 列都还在", False, missing)
            continue
        now = [tuple(r) for r in conn.execute(f"SELECT {','.join(cols)} FROM {table} ORDER BY 1")]
        label = "内容不变"
        if table == "providers":
            # 2.0.13 的一次性迁移只补官方 DeepSeek 的 Responses 地址和协议。
            # 从旧快照推导精确预期，仍逐列核对所有行，包括自定义代理与凭证。
            expected = []
            for row in rows:
                provider = dict(zip(cols, row))
                if (provider["provider_type"] == "deepseek"
                        and provider["base_url"] == "https://api.deepseek.com"
                        and not provider["responses_base_url"]):
                    protocols = json.loads(provider["protocol"])
                    if "openai_responses" not in protocols:
                        protocols.append("openai_responses")
                    provider["protocol"] = json.dumps(protocols, separators=(",", ":"))
                    provider["responses_base_url"] = "https://api.deepseek.com"
                    label = "仅按迁移契约补齐官方 DeepSeek Responses"
                expected.append(tuple(provider[col] for col in cols))
            rows = expected
        changed = sorted({col for old, new in zip(rows, now)
                          for col, a, b in zip(cols, old, new) if a != b})
        check(f"{table} 原有 {len(rows)} 行{label}", now == rows, changed or f"{len(rows)} → {len(now)} 行")


def seed(box, old, upstream):
    """用旧程序建库，再补旧界面才能写的数据。"""
    base = f"http://127.0.0.1:{upstream}"
    for name, path in [("好的", "/good/v1"), ("限流的", "/bad/v1"), ("备用", "/good2/v1")]:
        rc, out = box.cli(old, "provider-add", "--name", name, "--type",
                          "custom_openai_compatible", "--base-url", base + path,
                          "--model", "m", "--api-key", "sk-test-upgrade")
        if rc != 0:
            raise RuntimeError(out)
    with box.db() as c:
        ids = {r["name"]: r["id"] for r in c.execute("SELECT id, name FROM providers")}
        profile = c.execute("SELECT id FROM route_profiles WHERE input_protocol='openai_responses' "
                            "AND is_default=1").fetchone()["id"]
        c.execute("DELETE FROM route_profile_providers WHERE route_profile_id=?", [profile])
        cols = columns(c, "route_profile_providers")
        for priority, name in enumerate(["限流的", "好的", "备用"]):
            row = {"id": f"m{priority}", "route_profile_id": profile, "provider_id": ids[name],
                   "priority": priority, "enabled": 1, "cooldown_seconds": 60,
                   "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}
            if name == "备用":
                row["routing_conditions"] = json.dumps({"has_images": True})
            row = {k: v for k, v in row.items() if k in cols}
            c.execute(f"INSERT INTO route_profile_providers ({','.join(row)}) "
                      f"VALUES ({','.join('?' * len(row))})", list(row.values()))
        c.execute("UPDATE route_profiles SET mode='failover', active_provider_id=? WHERE id=?",
                  [ids["限流的"], profile])
        # 第二套方案：升级后仍要保留。
        source = dict(c.execute("SELECT * FROM route_profiles WHERE id=?", [profile]).fetchone())
        source.update(id="second-plan", name="省钱方案", is_default=0, mode="manual")
        c.execute(f"INSERT INTO route_profiles ({','.join(source)}) "
                  f"VALUES ({','.join('?' * len(source))})", list(source.values()))
        # 用户关过桌宠的位置、改过端口以外的偏好。
        c.execute("UPDATE pet_settings SET visible=1, pos_x=321.0")
        c.execute("UPDATE providers SET model_mapping=? WHERE id=?",
                  [json.dumps({"client-model": "mapped-model"}), ids["好的"]])
        c.execute("INSERT INTO model_pricing (id, provider, model_pattern, input_price, output_price, "
                  "is_custom, updated_at) VALUES ('mine', '好的', 'mapped-model', 7.0, 21.0, 1, "
                  "'2026-01-01T00:00:00Z')")
    rc, out = box.cli(old, "mapping-list")
    check("旧程序能读造好的数据", rc == 0, out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--old", required=True)
    parser.add_argument("--new", required=True)
    parser.add_argument("--out")
    args = parser.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    root = pathlib.Path(tempfile.mkdtemp(prefix="muxlayer-upgrade-"))
    try:
        run(args, root, server.server_address[1])
    finally:
        shutil.rmtree(root, ignore_errors=True)
    failed = [r for r in results if not r["ok"]]
    if args.out:
        report = {"checks": results, "empty_tables_not_tested": untested}
        pathlib.Path(args.out).write_text(json.dumps(report, ensure_ascii=False, indent=2))
    print("没有数据、未验证内容的表：" + "、".join(untested))
    print(f"{len(results) - len(failed)} 通过，{len(failed)} 失败")
    sys.exit(bool(failed))


def run(args, root, upstream):
    old, new = args.old, args.new
    box = Box(root, "upgrade")
    seed(box, old, upstream)
    token = box.token(old)
    with box.gateway(old) as port:
        check("旧程序：限流后切到下一家", box.ask(port, token) == 200)
    time.sleep(0.5)
    with box.db() as c:
        before = snapshot(c)
        old_version = c.execute("PRAGMA user_version").fetchone()[0]
        check("升级前已有历史请求", len(before["request_logs"][1]) > 0)
    backup = root / "before.db"
    shutil.copy(box.db_file(), backup)

    rc, out = box.cli(new, "provider-list")
    check("新程序打开旧库", rc == 0 and "限流的" in out, out)
    with box.db() as c:
        compare(c, before)
        check("完整性检查", c.execute("PRAGMA integrity_check").fetchone()[0] == "ok")
        check("外键检查", not c.execute("PRAGMA foreign_key_check").fetchall())
        check("数据库版本号没变（旧版还能打开）",
              c.execute("PRAGMA user_version").fetchone()[0] == old_version)
        pet = dict(c.execute("SELECT * FROM pet_settings").fetchone())
        check("老用户的桌宠保持显示，主动说话沿用旧行为",
              pet["visible"] == 1 and pet["proactive_enabled"] is None, pet)
        kept = c.execute("SELECT input_price, output_price FROM model_pricing WHERE id='mine'").fetchone()
        moved = c.execute("SELECT provider_name, input_price, output_price FROM model_price_records "
                          "WHERE model_pattern='mapped-model'").fetchall()
        check("自定义价格：旧表保留，新表迁入一条",
              tuple(kept) == (7.0, 21.0) and [tuple(r) for r in moved] == [("好的", 7.0, 21.0)],
              [tuple(r) for r in moved])
        first = {r[0]: r[1] for r in c.execute("SELECT name, sql FROM sqlite_master")}
    check("访问令牌没变", box.token(new) == token)

    box.cli(new, "provider-list")
    with box.db() as c:
        again = {r[0]: r[1] for r in c.execute("SELECT name, sql FROM sqlite_master")}
        check("再打开一次，表结构不再变化", first == again)
        count = c.execute("SELECT COUNT(*) FROM request_logs").fetchone()[0]

    for attempt in ("升级后", "重启后"):
        with box.gateway(new) as port:
            check(f"{attempt}：旧线路照常应答", box.ask(port, token) == 200)
        time.sleep(0.5)
    with box.db() as c:
        fresh = c.execute("SELECT * FROM request_logs ORDER BY rowid").fetchall()[count:]
        check("新请求记下供应商编号和尝试次序",
              fresh and all(r["provider_id"] and r["attempt_index"] for r in fresh),
              [dict(r) for r in fresh][:1])

    with box.db() as c:
        moved = c.execute("SELECT COUNT(*) FROM model_price_records WHERE model_pattern='mapped-model'")
        check("多次启动不重复迁移价格", moved.fetchone()[0] == 1)
        cost = fresh[-1]["cost"]
        # 1000 输入 × 7 + 100 输出 × 21，按每百万 token 计。
        check("升级后的请求按用户自定义价格计费", abs((cost or 0) - 0.0091) < 1e-9, cost)
    rc, out = box.cli(old, "provider-list")
    check("退回旧程序仍能打开", rc == 0 and "限流的" in out, out)
    with box.gateway(old) as port:
        check("退回旧程序仍能应答", box.ask(port, token) == 200)

    # 升级失败：库文件只读，不能留下改了一半的库。
    broken = Box(root, "readonly")
    target = broken.db_dir / box.db_file().relative_to(box.db_dir)
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy(backup, target)
    original = target.read_bytes()
    target.chmod(0o444)
    target.parent.chmod(0o555)
    rc, out = broken.cli(new, "provider-list")
    target.parent.chmod(0o755)
    target.chmod(0o644)
    check("库不可写时报错退出", rc != 0, f"rc={rc} {out}")
    check("库不可写时原文件一个字节都没动", target.read_bytes() == original)
    rc, out = broken.cli(new, "provider-list")
    check("恢复权限后能正常升级", rc == 0 and "限流的" in out, out)

    # 损坏的库不能被当成空库重建。
    bad = Box(root, "corrupt")
    target = bad.db_dir / box.db_file().relative_to(box.db_dir)
    target.parent.mkdir(parents=True, exist_ok=True)
    garbage = b"not a database" * 500
    target.write_bytes(garbage)
    rc, out = bad.cli(new, "provider-list")
    kept = any(p.is_file() and p.read_bytes() == garbage for p in bad.db_dir.rglob("*"))
    check("库损坏时不静默清空", kept, f"rc={rc} {out}")

    clean = Box(root, "fresh")
    rc, out = clean.cli(new, "provider-list")
    with clean.db() as c:
        pet = dict(c.execute("SELECT * FROM pet_settings").fetchone())
        settings = dict(c.execute("SELECT * FROM gateway_settings").fetchone())
    check("全新安装：桌宠默认隐藏，主动说话默认开启",
          rc == 0 and pet["visible"] == 0 and pet["proactive_enabled"] == 1, pet)
    compact = {k: v for k, v in settings.items() if "compact" in k}
    check("全新安装：自动压缩关闭", not compact.get("auto_compact_enabled"), compact)
    check("全新安装：预算拦截关闭", settings["cost_budget_enabled"] == 0)


if __name__ == "__main__":
    main()
