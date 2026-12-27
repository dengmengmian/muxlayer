#!/usr/bin/env python3
"""Generate bounded short-lived connections through a running local gateway.

Starts a local echo server and issues HTTP proxy GET requests through the
MuxLayer local listener (default 127.0.0.1:17680). Used with an isolated HOME
to populate the real UI connection list with >1000 records for large-dataset
validation. Never modifies system network settings.
"""
import argparse
import socket
import threading
import time


class Echo:
    def __init__(self, host):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind((host, 0))
        self.sock.listen(256)
        self.sock.settimeout(0.5)
        self.port = self.sock.getsockname()[1]
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()

    def _serve(self):
        while not self.stop.is_set():
            try:
                conn, _ = self.sock.accept()
            except OSError:
                continue
            threading.Thread(target=self._handle, args=(conn,), daemon=True).start()

    @staticmethod
    def _handle(conn):
        try:
            conn.settimeout(5)
            data = conn.recv(4096)
            if data:
                conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
        except OSError:
            pass
        finally:
            conn.close()

    def close(self):
        self.stop.set()
        self.sock.close()


def request_once(proxy_host, proxy_port, target_host, target_port, index, timeout):
    sock = socket.create_connection((proxy_host, proxy_port), timeout=timeout)
    sock.settimeout(timeout)
    req = (
        f"GET http://{target_host}:{target_port}/conn-{index} HTTP/1.1\r\n"
        f"Host: {target_host}:{target_port}\r\nConnection: close\r\n\r\n"
    ).encode()
    sock.sendall(req)
    data = b""
    while b"\r\n" not in data:
        chunk = sock.recv(1024)
        if not chunk:
            break
        data += chunk
    ok = b" 200 " in data.split(b"\r\n", 1)[0]
    try:
        while sock.recv(65536):
            pass
    except OSError:
        pass
    sock.close()
    return ok


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--proxy-host", default="127.0.0.1")
    parser.add_argument("--proxy-port", type=int, default=17680)
    parser.add_argument("--target-host", default="127.0.0.1")
    parser.add_argument("--count", type=int, default=1200)
    parser.add_argument("--concurrency", type=int, default=32)
    parser.add_argument("--timeout", type=float, default=5.0)
    args = parser.parse_args()
    echo = Echo("127.0.0.1")
    ok = 0
    failed = 0
    lock = threading.Lock()
    counter = {"next": 0}

    def worker():
        nonlocal ok, failed
        while True:
            with lock:
                index = counter["next"]
                if index >= args.count:
                    return
                counter["next"] += 1
            try:
                if request_once(args.proxy_host, args.proxy_port, args.target_host,
                                echo.port, index, args.timeout):
                    with lock:
                        ok += 1
                else:
                    with lock:
                        failed += 1
            except OSError:
                with lock:
                    failed += 1

    started = time.time()
    threads = [threading.Thread(target=worker) for _ in range(args.concurrency)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join(timeout=args.timeout * 4)
    echo.close()
    print(f"requested={args.count} ok={ok} failed={failed} elapsed={time.time()-started:.2f}s")
    return 0 if ok > 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())