#!/usr/bin/env python3
"""Multi-target interface-bound UDP punch probe.

Registers on mafan's rendezvous, learns its domestic and Cloudflare-observed
mappings on the same socket, sends labelled punches to every target in a
target file, and logs which peers/payloads arrive. Used to check whether an
advertised candidate endpoint is actually reachable from the other Mac.
"""

import ctypes
import os
import socket
import struct
import sys
import time

interface, local_port, label, target_file, seconds, log_path = sys.argv[1:7]
local_port = int(local_port)
seconds = float(seconds)
MAGIC = 0x2112A442
STUN_SERVERS = ["stun.miwifi.com:3478", "stun.cloudflare.com:3478"]

libc = ctypes.CDLL(None)
libc.if_nametoindex.argtypes = [ctypes.c_char_p]
libc.if_nametoindex.restype = ctypes.c_uint
index = libc.if_nametoindex(interface.encode())
if index == 0:
    raise SystemExit(f"no interface {interface}")

sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.bind(("0.0.0.0", local_port))
sock.setsockopt(socket.IPPROTO_IP, 25, struct.pack("i", index))
sock.settimeout(0.3)
log = open(log_path, "a", buffering=1)
log.write(f"start label={label} if={interface} local={sock.getsockname()} {time.time()}\n")


def mapped_address(packet, tid):
    if len(packet) < 20:
        return None
    _, length, magic, got = struct.unpack(">HHI12s", packet[:20])
    if magic != MAGIC or got != tid:
        return None
    offset, end = 20, min(20 + length, len(packet))
    while offset + 4 <= end:
        attr_type, attr_len = struct.unpack(">HH", packet[offset : offset + 4])
        value = packet[offset + 4 : offset + 4 + attr_len]
        offset += 4 + attr_len + ((4 - attr_len % 4) % 4)
        if attr_type in (0x0001, 0x0020) and len(value) >= 8 and value[1] == 1:
            port = struct.unpack(">H", value[2:4])[0]
            raw_ip = struct.unpack(">I", value[4:8])[0]
            if attr_type == 0x0020:
                port ^= MAGIC >> 16
                raw_ip ^= MAGIC
            return f"{socket.inet_ntoa(struct.pack('>I', raw_ip))}:{port}"
    return None


def learn_mappings():
    for server in STUN_SERVERS:
        host, sport = server.rsplit(":", 1)
        tid = os.urandom(12)
        sock.sendto(struct.pack(">HHI12s", 0x0001, 0, MAGIC, tid), (host, int(sport)))
        deadline = time.time() + 3
        while time.time() < deadline:
            try:
                packet, source = sock.recvfrom(2048)
            except socket.timeout:
                break
            mapped = mapped_address(packet, tid)
            if mapped:
                log.write(f"stun {server} source={source} mapped={mapped} {time.time()}\n")
                break


learn_mappings()
sock.sendto(f"REG-{label}".encode(), ("59.110.116.66", 19645))

deadline = time.time() + seconds
seq = 0
while time.time() < deadline:
    targets = []
    try:
        with open(target_file) as handle:
            targets = [line.strip() for line in handle if line.strip()]
    except FileNotFoundError:
        pass
    for target in targets:
        host, port = target.rsplit(":", 1)
        seq += 1
        try:
            sock.sendto(
                f"PUNCH-{label}-{target}-{seq}".encode(), (host, int(port))
            )
        except OSError as error:
            log.write(f"send_error {target} {error} {time.time()}\n")
    try:
        data, addr = sock.recvfrom(2048)
    except socket.timeout:
        continue
    log.write(f"rx {addr} {data[:96]!r} {time.time()}\n")
log.write("stop\n")
