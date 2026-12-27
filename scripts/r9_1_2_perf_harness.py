#!/usr/bin/env python3
"""MuxLayer R9.1.2 five-mode performance / resource harness.

Runs a fixed, repeatable workload and prints raw + percentile data for the
modes: baseline, local_proxy, system_proxy, smart_proxy, tun, tun_tailscale.
All controlled services are local (started by this script unless --no-local):
  - HTTP/1.1 server: /ping, /download?bytes=N, /upload (echo)
  - TCP echo server
  - UDP echo server
  - DNS responder (fixed A record) for controlled DNS latency

This script never modifies system network settings. System proxy / transparent
proxy / TUN capture must be enabled by the caller (stage B). For proxy modes,
`--http-proxy` (or auto-detected macOS system proxy) is used by the client; for
smart_proxy/tun modes the client connects directly and relies on the active
system capture. Every operation has a hard timeout and failures are counted
instead of hanging.
"""
import argparse
import json
import math
import os
import pathlib
import re
import socket
import ssl
import statistics
import subprocess
import sys
import threading
import time


# ── controlled local services ──────────────────────────────────────


class LocalServices:
    def __init__(self, bind_host: str):
        self.bind_host = bind_host
        self.stop = threading.Event()
        self.threads = []
        self.http_port = 0
        self.tcp_echo_port = 0
        self.udp_echo_port = 0
        self.dns_port = 0
        self.sockets = []

    def start(self):
        self.threads.append(threading.Thread(target=self._http, daemon=True))
        self.threads.append(threading.Thread(target=self._tcp_echo, daemon=True))
        self.threads.append(threading.Thread(target=self._udp_echo, daemon=True))
        self.threads.append(threading.Thread(target=self._dns, daemon=True))
        for thread in self.threads:
            thread.start()
        deadline = time.time() + 5
        while time.time() < deadline and not (self.http_port and self.tcp_echo_port and self.udp_echo_port and self.dns_port):
            time.sleep(0.01)

    def stop_all(self):
        self.stop.set()
        for sock in self.sockets:
            try:
                sock.close()
            except OSError:
                pass

    def _http(self):
        sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind((self.bind_host, 0))
        sock.listen(128)
        sock.settimeout(0.5)
        self.sockets.append(sock)
        self.http_port = sock.getsockname()[1]
        while not self.stop.is_set():
            try:
                conn, _ = sock.accept()
            except OSError:
                continue
            threading.Thread(target=self._handle_http, args=(conn,), daemon=True).start()

    def _handle_http(self, conn):
        try:
            conn.settimeout(5)
            data = b""
            while b"\r\n\r\n" not in data and len(data) < 65536:
                chunk = conn.recv(4096)
                if not chunk:
                    return
                data += chunk
            line = data.split(b"\r\n", 1)[0].decode("latin1")
            parts = line.split()
            if len(parts) < 2:
                return
            method, path = parts[0], parts[1]
            if path.startswith("/download"):
                m = re.search(r"bytes=(\d+)", path)
                size = int(m.group(1)) if m else 65536
                body = b"x" * size
                header = (
                    f"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n"
                    f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n"
                ).encode()
                conn.sendall(header)
                conn.sendall(body)
            elif path.startswith("/upload"):
                length = 0
                for row in data.split(b"\r\n")[1:]:
                    if row.lower().startswith(b"content-length:"):
                        length = int(row.split(b":", 1)[1].strip())
                received = len(data.split(b"\r\n\r\n", 1)[1]) if b"\r\n\r\n" in data else 0
                while received < length:
                    chunk = conn.recv(min(65536, length - received))
                    if not chunk:
                        break
                    received += len(chunk)
                body = b"ok"
                conn.sendall(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n" + body
                )
            else:
                body = b"pong"
                conn.sendall(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n" + body
                )
        except OSError:
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def _tcp_echo(self):
        sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind((self.bind_host, 0))
        sock.listen(256)
        sock.settimeout(0.5)
        self.sockets.append(sock)
        self.tcp_echo_port = sock.getsockname()[1]
        while not self.stop.is_set():
            try:
                conn, _ = sock.accept()
            except OSError:
                continue
            threading.Thread(target=self._handle_echo, args=(conn,), daemon=True).start()

    @staticmethod
    def _handle_echo(conn):
        try:
            conn.settimeout(10)
            while True:
                data = conn.recv(65536)
                if not data:
                    return
                conn.sendall(data)
        except OSError:
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def _udp_echo(self):
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind((self.bind_host, 0))
        sock.settimeout(0.5)
        self.sockets.append(sock)
        self.udp_echo_port = sock.getsockname()[1]
        while not self.stop.is_set():
            try:
                data, peer = sock.recvfrom(65535)
            except OSError:
                continue
            try:
                sock.sendto(data, peer)
            except OSError:
                pass

    def _dns(self):
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.bind((self.bind_host, 0))
        sock.settimeout(0.5)
        self.sockets.append(sock)
        self.dns_port = sock.getsockname()[1]
        while not self.stop.is_set():
            try:
                data, peer = sock.recvfrom(4096)
            except OSError:
                continue
            if len(data) < 12:
                continue
            # parse question end
            pos = 12
            while pos < len(data) and data[pos] != 0:
                pos += 1 + data[pos]
            pos += 1
            if pos + 4 > len(data):
                continue
            question = data[12:pos + 4]
            qtype = int.from_bytes(question[-4:-2], "big")
            response = bytearray(data[:2])
            response += (0x8180).to_bytes(2, "big")
            response += (1).to_bytes(2, "big")
            answers = 1 if qtype == 1 else 0
            response += answers.to_bytes(2, "big")
            response += (0).to_bytes(2, "big") * 2
            response += question
            if answers:
                response += b"\xc0\x0c"
                response += (1).to_bytes(2, "big") + (1).to_bytes(2, "big")
                response += (30).to_bytes(4, "big") + (4).to_bytes(2, "big")
                response += socket.inet_aton("10.0.0.9")
            try:
                sock.sendto(bytes(response), peer)
            except OSError:
                pass


# ── client helpers ────────────────────────────────────────────────


def pct(values, q):
    if not values:
        return None
    ordered = sorted(values)
    rank = max(1, math.ceil(q / 100.0 * len(ordered)))
    return ordered[min(len(ordered), rank) - 1]


def stats(values):
    if not values:
        return {"count": 0, "p50_ms": None, "p95_ms": None, "p99_ms": None,
                "mean_ms": None, "min_ms": None, "max_ms": None}
    return {
        "count": len(values),
        "p50_ms": round(pct(values, 50), 3),
        "p95_ms": round(pct(values, 95), 3),
        "p99_ms": round(pct(values, 99), 3),
        "mean_ms": round(statistics.fmean(values), 3),
        "min_ms": round(min(values), 3),
        "max_ms": round(max(values), 3),
    }


def encode_dns_query(qid, name, qtype=1):
    out = bytearray(qid.to_bytes(2, "big"))
    out += b"\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00"
    for label in name.split("."):
        out.append(len(label))
        out += label.encode("ascii")
    out.append(0)
    out += qtype.to_bytes(2, "big") + b"\x00\x01"
    return bytes(out)


class HTTPProxy:
    def __init__(self, host, port):
        self.host = host
        self.port = int(port)

    def connect_tunnel(self, target_host, target_port, timeout=5.0):
        sock = socket.create_connection((self.host, self.port), timeout=timeout)
        sock.settimeout(timeout)
        req = (
            f"CONNECT {target_host}:{target_port} HTTP/1.1\r\n"
            f"Host: {target_host}:{target_port}\r\n\r\n"
        ).encode()
        sock.sendall(req)
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = sock.recv(1024)
            if not chunk:
                raise OSError("proxy closed during CONNECT")
            buf += chunk
            if len(buf) > 16384:
                raise OSError("proxy CONNECT response too large")
        first = buf.split(b"\r\n", 1)[0]
        parts = first.split()
        if len(parts) < 2 or not parts[1].startswith(b"200"):
            raise OSError(f"CONNECT failed: {first!r}")
        return sock

    def http_get(self, host, port, path, timeout=5.0):
        sock = socket.create_connection((self.host, self.port), timeout=timeout)
        sock.settimeout(timeout)
        req = (
            f"GET http://{host}:{port}{path} HTTP/1.1\r\n"
            f"Host: {host}:{port}\r\nConnection: close\r\n\r\n"
        ).encode()
        start = time.perf_counter()
        sock.sendall(req)
        first = b""
        while b"\r\n" not in first:
            chunk = sock.recv(1)
            if not chunk:
                raise OSError("proxy closed before response")
            first += chunk
        ttfb = (time.perf_counter() - start) * 1000
        total = 0
        while True:
            chunk = sock.recv(65536)
            if not chunk:
                break
            total += len(chunk)
        sock.close()
        if not first.startswith(b"HTTP/1.1 200") and not first.startswith(b"HTTP/1.0 200"):
            raise OSError(f"unexpected response: {first!r}")
        return ttfb, total


class Socks5Proxy:
    def __init__(self, host, port):
        self.host = host
        self.port = int(port)

    @staticmethod
    def _recv_exact(sock, n):
        out = b""
        while len(out) < n:
            chunk = sock.recv(n - len(out))
            if not chunk:
                raise OSError("unexpected EOF")
            out += chunk
        return out

    def udp_associate(self, timeout=5.0):
        sock = socket.create_connection((self.host, self.port), timeout=timeout)
        sock.settimeout(timeout)
        sock.sendall(b"\x05\x01\x00")
        reply = self._recv_exact(sock, 2)
        if reply != b"\x05\x00":
            sock.close()
            raise OSError("SOCKS5 no-auth rejected")
        sock.sendall(b"\x05\x03\x00\x01\x00\x00\x00\x00\x00\x00")
        head = self._recv_exact(sock, 4)
        if head[1] != 0:
            sock.close()
            raise OSError(f"SOCKS5 UDP associate failed: {head[1]}")
        atyp = head[3]
        if atyp == 1:
            addr = socket.inet_ntoa(self._recv_exact(sock, 4))
        elif atyp == 3:
            length = self._recv_exact(sock, 1)[0]
            addr = self._recv_exact(sock, length).decode()
        elif atyp == 4:
            addr = socket.inet_ntop(socket.AF_INET6, self._recv_exact(sock, 16))
        else:
            raise OSError("SOCKS5 bad relay address type")
        port = int.from_bytes(self._recv_exact(sock, 2), "big")
        if addr in ("0.0.0.0", "::"):
            addr = self.host
        return sock, (addr, port)


def parse_macos_system_proxy():
    out = subprocess.run(["/usr/sbin/scutil", "--proxy"], capture_output=True, text=True, timeout=5).stdout
    values = {}
    for line in out.splitlines():
        if ":" in line:
            key, value = line.split(":", 1)
            values[key.strip()] = value.strip()
    http = None
    socks = None
    if values.get("HTTPEnable") == "1":
        http = (values.get("HTTPProxy"), values.get("HTTPPort"))
    if values.get("SOCKSEnable") == "1":
        socks = (values.get("SOCKSProxy"), values.get("SOCKSPort"))
    return http, socks


def first_system_dns():
    out = subprocess.run(["/usr/sbin/scutil", "--dns"], capture_output=True, text=True, timeout=5).stdout
    for line in out.splitlines():
        m = re.match(r"\s*nameserver\[\d+\]\s*:\s*(\S+)", line)
        if m:
            return m.group(1).split("%")[0]
    return None


def sample_processes(regex):
    if not regex:
        return None
    try:
        out = subprocess.run(
            ["/bin/ps", "-axo", "pid=,rss=,%cpu=,comm="],
            capture_output=True, text=True, timeout=5,
        ).stdout
    except Exception:
        return None
    try:
        matcher = re.compile(regex)
    except re.error:
        return None
    rows = []
    for line in out.splitlines():
        parts = line.strip().split(None, 3)
        if len(parts) < 4:
            continue
        pid, rss, cpu, comm = parts
        if not matcher.search(comm):
            continue
        try:
            fds = len(subprocess.run(
                ["/usr/sbin/lsof", "-nP", "-p", pid],
                capture_output=True, text=True, timeout=5,
            ).stdout.splitlines()) - 1
        except Exception:
            fds = None
        rows.append({"pid": int(pid), "rss_kb": int(rss), "cpu_pct": float(cpu),
                     "comm": comm, "fds": fds})
    return rows


def udp_path_selection(http_proxy, socks):
    if socks is not None:
        return "socks5"
    if http_proxy is not None:
        return "unsupported"
    return "direct"


# ── workload ──────────────────────────────────────────────────────


class Runner:
    def __init__(self, args, local):
        self.args = args
        self.local = local
        self.http_proxy = None
        self.socks = None
        mode = args.mode
        if args.http_proxy:
            host, port = args.http_proxy.rsplit(":", 1)
            self.http_proxy = HTTPProxy(host, port)
        if args.socks5:
            host, port = args.socks5.rsplit(":", 1)
            self.socks = Socks5Proxy(host, port)
        if mode == "system_proxy" and not self.http_proxy and not self.socks:
            http, socks = parse_macos_system_proxy()
            if http and http[0] and http[1]:
                self.http_proxy = HTTPProxy(http[0], http[1])
            if socks and socks[0] and socks[1]:
                self.socks = Socks5Proxy(socks[0], socks[1])
        if mode in ("local_proxy", "system_proxy") and not self.http_proxy and not self.socks:
            raise SystemExit(f"mode {mode} requires --http-proxy/--socks5 or an active macOS system proxy")
        self.target_host = args.target_host or "127.0.0.1"
        self.target_port = args.target_port or (local.http_port if local else 0)
        self.tcp_port = args.tcp_echo_port or (local.tcp_echo_port if local else 0)
        self.udp_port = args.udp_echo_port or (local.udp_echo_port if local else 0)
        self.dns_server = args.dns_server
        if not self.dns_server:
            if mode in ("baseline", "local_proxy") and local:
                self.dns_server = f"127.0.0.1:{local.dns_port}"
            else:
                host = first_system_dns() or "127.0.0.1"
                self.dns_server = f"{host}:53"

    def connect_raw(self, host, port, timeout):
        if self.http_proxy:
            return self.http_proxy.connect_tunnel(host, port, timeout=timeout)
        return socket.create_connection((host, port), timeout=timeout)

    def dns_round(self, iterations):
        host, port = self.dns_server.rsplit(":", 1)
        port = int(port)
        timings = []
        errors = 0
        for index in range(iterations):
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            sock.settimeout(self.args.timeout)
            query = encode_dns_query(0x5200 + (index % 1000), self.args.dns_name)
            start = time.perf_counter()
            try:
                sock.sendto(query, (host, port))
                data, _ = sock.recvfrom(4096)
                if len(data) < 12 or data[3] & 0x0F not in (0, 3):
                    errors += 1
                else:
                    timings.append((time.perf_counter() - start) * 1000)
            except OSError:
                errors += 1
            finally:
                sock.close()
        return timings, errors

    def tcp_connect_round(self, iterations):
        timings = []
        errors = 0
        for _ in range(iterations):
            start = time.perf_counter()
            try:
                sock = self.connect_raw(self.target_host, self.tcp_port, self.args.timeout)
                sock.close()
                timings.append((time.perf_counter() - start) * 1000)
            except OSError:
                errors += 1
            finally:
                time.sleep(0)
        return timings, errors

    def http_round(self, iterations, path):
        timings = []
        errors = 0
        for _ in range(iterations):
            start = time.perf_counter()
            try:
                if self.http_proxy:
                    ttfb, _ = self.http_proxy.http_get(self.target_host, self.target_port, path, self.args.timeout)
                    timings.append(ttfb)
                else:
                    sock = socket.create_connection((self.target_host, self.target_port), timeout=self.args.timeout)
                    sock.settimeout(self.args.timeout)
                    req = (
                        f"GET {path} HTTP/1.1\r\nHost: {self.target_host}:{self.target_port}\r\n"
                        f"Connection: close\r\n\r\n"
                    ).encode()
                    sock.sendall(req)
                    first = b""
                    while b"\r\n" not in first:
                        chunk = sock.recv(1)
                        if not chunk:
                            raise OSError("EOF before headers")
                        first += chunk
                    timings.append((time.perf_counter() - start) * 1000)
                    sock.close()
            except OSError:
                errors += 1
        return timings, errors

    def throughput_round(self, bytes_count):
        try:
            sock = self.connect_raw(self.target_host, self.tcp_port, self.args.timeout)
            sock.settimeout(self.args.timeout)
            payload = b"x" * bytes_count
            start = time.perf_counter()
            sock.sendall(payload)
            received = 0
            while received < len(payload):
                chunk = sock.recv(min(65536, len(payload) - received))
                if not chunk:
                    raise OSError("early EOF")
                received += len(chunk)
            elapsed = time.perf_counter() - start
            sock.close()
            return {
                "bytes": len(payload),
                "seconds": round(elapsed, 6),
                "mbps": round(len(payload) * 8 / max(elapsed, 1e-6) / 1e6, 3),
            }
        except OSError:
            return {"bytes": bytes_count, "seconds": None, "mbps": None}

    def udp_round(self, iterations):
        timings = []
        errors = 0
        host = self.target_host
        port = self.udp_port
        selection = udp_path_selection(self.http_proxy, self.socks)
        if selection == "unsupported":
            return [], iterations or 1
        if selection == "socks5":
            # SOCKS5 UDP path (used by proxy modes that expose SOCKS).
            try:
                control, relay = self.socks.udp_associate(self.args.timeout)
                sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                sock.settimeout(self.args.timeout)
                for index in range(iterations):
                    payload = f"muxlayer-udp-{index}".encode()
                    relay_host = relay[0]
                    # Gateway relay may be 127.0.0.1; send to its reported addr.
                    header = b"\x00\x00\x00\x01" + socket.inet_aton(host) + port.to_bytes(2, "big")
                    start = time.perf_counter()
                    try:
                        sock.sendto(header + payload, (relay_host, relay[1]))
                        data, _ = sock.recvfrom(65535)
                        body = data[10:] if data[:3] == b"\x00\x00\x00" else data
                        if payload in body:
                            timings.append((time.perf_counter() - start) * 1000)
                        else:
                            errors += 1
                    except OSError:
                        errors += 1
                sock.close()
                control.close()
            except OSError:
                return [], iterations or 1
            return timings, errors
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.settimeout(self.args.timeout)
        for index in range(iterations):
            payload = f"muxlayer-udp-{index}".encode()
            start = time.perf_counter()
            try:
                sock.sendto(payload, (host, port))
                data, _ = sock.recvfrom(65535)
                if data == payload:
                    timings.append((time.perf_counter() - start) * 1000)
                else:
                    errors += 1
            except OSError:
                errors += 1
        sock.close()
        return timings, errors

    def concurrency_round(self, count):
        results = []
        lock = threading.Lock()

        def worker():
            try:
                sock = self.connect_raw(self.target_host, self.tcp_port, self.args.timeout)
                sock.sendall(b"ping")
                sock.recv(4)
                sock.close()
                with lock:
                    results.append(True)
            except OSError:
                with lock:
                    results.append(False)

        threads = [threading.Thread(target=worker) for _ in range(count)]
        start = time.perf_counter()
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join(timeout=self.args.timeout + 2)
        elapsed = (time.perf_counter() - start) * 1000
        ok = sum(1 for item in results if item)
        return {"requested": count, "ok": ok, "failed": count - ok,
                "elapsed_ms": round(elapsed, 2)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--mode", required=True, choices=[
        "baseline", "local_proxy", "system_proxy", "smart_proxy", "tun", "tun_tailscale"])
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--iterations", type=int, default=20)
    parser.add_argument("--concurrency", type=int, default=8)
    parser.add_argument("--payload-bytes", type=int, default=65536)
    parser.add_argument("--timeout", type=float, default=5.0)
    parser.add_argument("--http-proxy", help="host:port for HTTP CONNECT proxy client")
    parser.add_argument("--socks5", help="host:port for SOCKS5 UDP proxy client")
    parser.add_argument("--target-host", help="HTTP/TCP echo target host (default 127.0.0.1 local service)")
    parser.add_argument("--target-port", type=int, help="HTTP target port")
    parser.add_argument("--tcp-echo-port", type=int, help="TCP echo port")
    parser.add_argument("--udp-echo-port", type=int, help="UDP echo port")
    parser.add_argument("--dns-server", help="host:port raw UDP DNS target")
    parser.add_argument("--dns-name", default="perf.muxlayer.test")
    parser.add_argument("--bind-host", default="127.0.0.1", help="local service bind address")
    parser.add_argument("--no-local", action="store_true", help="use external targets only")
    parser.add_argument("--sample-process-regex", help="regex of processes to sample for RSS/CPU/FD")
    parser.add_argument("--sample-interval", type=float, default=2.0)
    parser.add_argument("--output", help="raw JSON output path")
    args = parser.parse_args()

    if args.rounds < 1 or args.iterations < 1 or args.timeout <= 0:
        raise SystemExit("rounds/iterations must be >=1 and timeout > 0")
    local = None
    if not args.no_local:
        local = LocalServices(args.bind_host)
        local.start()
    try:
        runner = Runner(args, local)
        samples = []
        stop_sampling = threading.Event()

        def sampler():
            while not stop_sampling.is_set():
                row = sample_processes(args.sample_process_regex)
                if row is not None:
                    samples.append({"at": time.time(), "processes": row})
                stop_sampling.wait(args.sample_interval)

        sampler_thread = None
        if args.sample_process_regex:
            sampler_thread = threading.Thread(target=sampler, daemon=True)
            sampler_thread.start()

        report = {
            "mode": args.mode,
            "started_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
            "target": {
                "http_host": runner.target_host,
                "http_port": runner.target_port,
                "tcp_echo_port": runner.tcp_port,
                "udp_echo_port": runner.udp_port,
                "dns_server": runner.dns_server,
                "dns_name": args.dns_name,
                "http_proxy": args.http_proxy,
                "socks5": args.socks5,
                "local_services": not args.no_local,
            },
            "rounds": [],
        }
        for round_index in range(args.rounds):
            started = time.time()
            dns, dns_err = runner.dns_round(args.iterations)
            tcp, tcp_err = runner.tcp_connect_round(args.iterations)
            http_ping, http_ping_err = runner.http_round(args.iterations, "/ping")
            http_download, http_dl_err = runner.http_round(min(args.iterations, 10), f"/download?bytes={args.payload_bytes}")
            throughput = runner.throughput_round(args.payload_bytes)
            udp, udp_err = runner.udp_round(args.iterations)
            conc = runner.concurrency_round(args.concurrency)
            report["rounds"].append({
                "round": round_index + 1,
                "started_at": time.strftime("%Y-%m-%dT%H:%M:%S%z", time.localtime(started)),
                "duration_s": round(time.time() - started, 3),
                "dns": {"stats": stats(dns), "errors": dns_err},
                "tcp_connect": {"stats": stats(tcp), "errors": tcp_err},
                "http_ttfb": {"stats": stats(http_ping), "errors": http_ping_err},
                "http_download": {"stats": stats(http_download), "errors": http_dl_err},
                "tcp_echo_throughput": throughput,
                "udp_echo": {"stats": stats(udp), "errors": udp_err},
                "concurrency": conc,
            })
        stop_sampling.set()
        if sampler_thread:
            sampler_thread.join(timeout=2)
        if samples:
            report["resources"] = samples
    finally:
        if local:
            local.stop_all()
    print(json.dumps(report, ensure_ascii=False, indent=2))
    if args.output:
        pathlib.Path(args.output).parent.mkdir(parents=True, exist_ok=True)
        pathlib.Path(args.output).write_text(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()