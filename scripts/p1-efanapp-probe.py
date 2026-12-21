#!/usr/bin/env python3
"""Read-only efanapp capability probe for the P1 gateway round.

This script never changes efanapp settings, the system proxy, routes or DNS.
It performs three real protocol exchanges against the local listener:

1. HTTP CONNECT to https://example.com
2. SOCKS5 CONNECT to example.com:80 and a real HTTP request
3. SOCKS5 UDP ASSOCIATE plus a DNS query, proving the UDP data plane

It intentionally has no credentials and does not read efanapp's private config.
"""

import http.client
import socket
import struct
import sys
import time

PROXY_HOST = "127.0.0.1"
PROXY_PORT = 7898


def http_connect() -> str:
    started = time.time()
    connection = http.client.HTTPSConnection(PROXY_HOST, PROXY_PORT, timeout=10)
    connection.set_tunnel("example.com", 443)
    connection.request("GET", "/", headers={"User-Agent": "MeshVia-P1-Probe"})
    response = connection.getresponse()
    body = response.read(64)
    connection.close()
    return f"status={response.status} bytes={len(body)} elapsed={time.time() - started:.3f}s"


def recv_exact(sock: socket.socket, length: int) -> bytes:
    buffer = b""
    while len(buffer) < length:
        chunk = sock.recv(length - len(buffer))
        if not chunk:
            raise RuntimeError("connection closed")
        buffer += chunk
    return buffer


def socks5_greeting(sock: socket.socket) -> None:
    sock.sendall(b"\x05\x01\x00")
    reply = recv_exact(sock, 2)
    if reply != b"\x05\x00":
        raise RuntimeError(f"SOCKS5 greeting rejected: {reply.hex()}")


def socks5_tcp() -> str:
    started = time.time()
    sock = socket.create_connection((PROXY_HOST, PROXY_PORT), timeout=10)
    socks5_greeting(sock)
    host = b"example.com"
    request = b"\x05\x01\x00\x03" + bytes([len(host)]) + host + struct.pack("!H", 80)
    sock.sendall(request)
    head = recv_exact(sock, 4)
    if head[0] != 5 or head[1] != 0:
        raise RuntimeError(f"SOCKS5 CONNECT rejected: {head.hex()}")
    atyp = head[3]
    if atyp == 1:
        recv_exact(sock, 4 + 2)
    elif atyp == 4:
        recv_exact(sock, 16 + 2)
    elif atyp == 3:
        length = recv_exact(sock, 1)[0]
        recv_exact(sock, length + 2)
    else:
        raise RuntimeError(f"unknown SOCKS5 address type {atyp}")
    sock.sendall(b"HEAD / HTTP/1.0\r\nHost: example.com\r\n\r\n")
    line = b""
    while b"\r\n" not in line and len(line) < 1024:
        line += sock.recv(1)
    sock.close()
    return f"status_line={line.decode('latin-1').strip()!r} elapsed={time.time() - started:.3f}s"


def dns_query(hostname: str, query_id: int = 0x4D56) -> bytes:
    labels = b"".join(bytes([len(part)]) + part.encode() for part in hostname.split("."))
    return struct.pack("!HHHHHH", query_id, 0x0100, 1, 0, 0, 0) + labels + b"\x00" + struct.pack("!HH", 1, 1)


def socks5_udp() -> str:
    started = time.time()
    control = socket.create_connection((PROXY_HOST, PROXY_PORT), timeout=10)
    socks5_greeting(control)
    control.sendall(b"\x05\x03\x00\x01\x00\x00\x00\x00\x00\x00")
    head = recv_exact(control, 4)
    if head[0] != 5 or head[1] != 0:
        raise RuntimeError(f"UDP ASSOCIATE rejected: {head.hex()}")
    atyp = head[3]
    if atyp == 1:
        host = socket.inet_ntoa(recv_exact(control, 4))
        port = struct.unpack("!H", recv_exact(control, 2))[0]
    elif atyp == 4:
        host = socket.inet_ntop(socket.AF_INET6, recv_exact(control, 16))
        port = struct.unpack("!H", recv_exact(control, 2))[0]
    else:
        length = recv_exact(control, 1)[0]
        host = recv_exact(control, length).decode()
        port = struct.unpack("!H", recv_exact(control, 2))[0]
    if host in ("0.0.0.0", "::"):
        host = PROXY_HOST
    relay = (host, port)
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.settimeout(8)
    query = dns_query("example.com")
    header = b"\x00\x00\x00\x01" + socket.inet_aton("8.8.8.8") + struct.pack("!H", 53)
    udp.sendto(header + query, relay)
    try:
        response, _ = udp.recvfrom(4096)
    except socket.timeout:
        # Some networks block 8.8.8.8; retry with a resolver from the local
        # configuration without changing any setting.
        header = b"\x00\x00\x00\x01" + socket.inet_aton("223.5.5.5") + struct.pack("!H", 53)
        udp.sendto(header + query, relay)
        response, _ = udp.recvfrom(4096)
    udp.close()
    control.close()
    if len(response) < 10:
        raise RuntimeError(f"short UDP response: {response.hex()}")
    # Strip RSV(2) FRAG(1) ATYP(1) DST(4) PORT(2) before the DNS message.
    if response[3] != 1:
        raise RuntimeError(f"unexpected response address type {response[3]}")
    dns = response[10:]
    if len(dns) < 12:
        raise RuntimeError(f"short DNS response: {dns.hex()}")
    flags, answers = struct.unpack("!HH", dns[2:6])
    rcode = flags & 0xF
    return f"relay={relay[0]}:{relay[1]} dns_id={struct.unpack('!H', dns[0:2])[0]:#06x} rcode={rcode} answers={answers} elapsed={time.time() - started:.3f}s"


def main() -> int:
    failures = 0
    for name, probe in (
        ("http_connect", http_connect),
        ("socks5_tcp", socks5_tcp),
        ("socks5_udp_dns", socks5_udp),
    ):
        try:
            print(f"{name}: PASS {probe()}")
        except Exception as error:  # noqa: BLE001 - evidence tool, report the real error
            failures += 1
            print(f"{name}: FAIL {type(error).__name__}: {error}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
