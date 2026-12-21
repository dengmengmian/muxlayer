#!/usr/bin/env python3
"""Interface-bound STUN mapping probe.

Binds a UDP socket exactly the way MeshVia does on macOS (IP_BOUND_IF to the
physical interface) or leaves it on the system route, then asks each STUN
server for the observed public endpoint. This measures the NAT mapping the
underlay path produces; it is not the session's live socket, which is why the
result is recorded as binding-semantics evidence, not as the session mapping
itself.

Usage:
  python3 stun_probe.py --interface en5
  python3 stun_probe.py --interface en5 --local-port 54321
  python3 stun_probe.py --system
"""

import argparse
import os
import socket
import struct
import sys
import time

IP_BOUND_IF = 25
STUN_MAGIC = 0x2112A442
STUN_SERVERS = [
    "stun.miwifi.com:3478",
    "stun.cloudflare.com:3478",
    "stun.l.google.com:19302",
]


def interface_index(name: str) -> int:
    import ctypes

    libc = ctypes.CDLL(None)
    libc.if_nametoindex.argtypes = [ctypes.c_char_p]
    libc.if_nametoindex.restype = ctypes.c_uint
    index = libc.if_nametoindex(name.encode())
    if index == 0:
        raise SystemExit(f"interface {name} does not exist")
    return index


def bind_if(sock: socket.socket, interface: str) -> None:
    # macOS IP_BOUND_IF; same option the MeshVia underlay socket uses.
    index = interface_index(interface)
    sock.setsockopt(socket.IPPROTO_IP, IP_BOUND_IF, struct.pack("i", index))


def stun_request():
    transaction = os.urandom(12)
    header = struct.pack(">HHI12s", 0x0001, 0, STUN_MAGIC, transaction)
    return header, transaction


def parse_mapped(packet: bytes, transaction: bytes):
    if len(packet) < 20:
        return None
    msg_type, length, magic, tid = struct.unpack(">HHI12s", packet[:20])
    if magic != STUN_MAGIC or tid != transaction:
        return None
    offset = 20
    end = min(20 + length, len(packet))
    mapped = {}
    while offset + 4 <= end:
        attr_type, attr_len = struct.unpack(">HH", packet[offset : offset + 4])
        value = packet[offset + 4 : offset + 4 + attr_len]
        offset += 4 + attr_len + ((4 - attr_len % 4) % 4)
        if attr_type in (0x0001, 0x0020) and len(value) >= 8:
            family = value[1]
            port = struct.unpack(">H", value[2:4])[0]
            if attr_type == 0x0020:
                port ^= STUN_MAGIC >> 16
            if family == 0x01:
                raw = struct.unpack(">I", value[4:8])[0]
                if attr_type == 0x0020:
                    raw ^= STUN_MAGIC
                ip = socket.inet_ntoa(struct.pack(">I", raw))
                mapped["xor" if attr_type == 0x0020 else "plain"] = f"{ip}:{port}"
    return mapped


def probe(sock: socket.socket, server: str, timeout: float):
    host, port = server.rsplit(":", 1)
    local = sock.getsockname()
    header, transaction = stun_request()
    start = time.time()
    sock.sendto(header, (host, int(port)))
    deadline = start + timeout
    while True:
        remaining = deadline - time.time()
        if remaining <= 0:
            return {
                "server": server,
                "local": f"{local[0]}:{local[1]}",
                "result": "timeout",
                "ms": round((time.time() - start) * 1000),
            }
        sock.settimeout(remaining)
        try:
            packet, source = sock.recvfrom(2048)
        except socket.timeout:
            continue
        mapped = parse_mapped(packet, transaction)
        if mapped is None:
            # A late answer to an earlier server; ignore it.
            continue
        return {
            "server": server,
            "local": f"{local[0]}:{local[1]}",
            "source": f"{source[0]}:{source[1]}",
            "mapped": mapped,
            "ms": round((time.time() - start) * 1000),
        }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--interface", default=None)
    parser.add_argument("--system", action="store_true")
    parser.add_argument("--local-port", type=int, default=0)
    parser.add_argument("--timeout", type=float, default=3.0)
    parser.add_argument("--servers", default=",".join(STUN_SERVERS))
    args = parser.parse_args()
    interface = None if args.system else args.interface
    if not args.system and not args.interface:
        raise SystemExit("pass --interface <name> or --system")
    print(f"interface={interface or 'system'} local_port={args.local_port}")
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("0.0.0.0", args.local_port))
    if interface:
        bind_if(sock, interface)
    try:
        for server in [item for item in args.servers.split(",") if item]:
            print(probe(sock, server, args.timeout))
    finally:
        sock.close()


if __name__ == "__main__":
    main()
