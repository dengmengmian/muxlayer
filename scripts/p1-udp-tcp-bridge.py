#!/usr/bin/env python3
"""Test-only UDP-over-TCP bridge for the cross-host relay dogfood.

This is NOT part of MeshVia and is never used by product code. It exists only
to carry the relay's UDP datagrams between a NATed development Mac and an
existing server over an SSH TCP tunnel when the server's cloud security group
does not allow public UDP. Evidence produced with it is labeled as
TCP-tunneled, not as real UDP/NAT traversal.
"""
import argparse
import socket
import struct
import select
import sys

MAX = 4096


def recv_exact(sock, size):
    data = b""
    while len(data) < size:
        chunk = sock.recv(size - len(data))
        if not chunk:
            raise ConnectionError("tcp closed")
        data += chunk
    return data


def frame(payload):
    return struct.pack("!H", len(payload)) + payload


def read_frame(sock):
    header = recv_exact(sock, 2)
    length = struct.unpack("!H", header)[0]
    if length > MAX:
        raise ValueError("frame too large")
    return recv_exact(sock, length)


def udp_listen(udp_address, tcp_address):
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(udp_address)
    tcp = socket.create_connection(tcp_address)
    tcp.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    peer = None
    print(f"udp-listen {udp_address} -> tcp {tcp_address}", flush=True)
    while True:
        readable, _, _ = select.select([udp, tcp], [], [])
        for ready in readable:
            if ready is udp:
                payload, address = udp.recvfrom(MAX)
                peer = address
                tcp.sendall(frame(payload))
            else:
                payload = read_frame(tcp)
                if peer is not None:
                    udp.sendto(payload, peer)


def tcp_listen(tcp_address, udp_target):
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(tcp_address)
    listener.listen(1)
    print(f"tcp-listen {tcp_address} -> udp {udp_target}", flush=True)
    connection, _ = listener.accept()
    connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.connect(udp_target)
    while True:
        readable, _, _ = select.select([connection, udp], [], [])
        for ready in readable:
            if ready is connection:
                payload = read_frame(connection)
                udp.send(payload)
            else:
                payload = udp.recv(MAX)
                connection.sendall(frame(payload))


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="mode")
    a = sub.add_parser("udp-listen")
    a.add_argument("--udp", required=True)
    a.add_argument("--tcp", required=True)
    b = sub.add_parser("tcp-listen")
    b.add_argument("--tcp", required=True)
    b.add_argument("--udp", required=True)
    args = parser.parse_args()
    if not args.mode:
        parser.error("mode is required")

    def endpoint(value):
        host, port = value.rsplit(":", 1)
        return (host, int(port))

    try:
        if args.mode == "udp-listen":
            udp_listen(endpoint(args.udp), endpoint(args.tcp))
        else:
            tcp_listen(endpoint(args.tcp), endpoint(args.udp))
    except (ConnectionError, ValueError) as error:
        print(f"bridge stopped: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
