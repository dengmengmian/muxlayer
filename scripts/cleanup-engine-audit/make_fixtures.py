#!/usr/bin/env python3
"""Create reproducible read-only benchmark fixtures under /private/tmp.

Usage: python3 make_fixtures.py [base_dir]
Never creates anything inside the repository or the user's home.
"""
import os
import sys

BASE = sys.argv[1] if len(sys.argv) > 1 else "/private/tmp/muxlayer-r9-fixtures/bench"


def write(path: str, size: int) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        if size:
            f.write(b"a" * min(size, 4096))
            if size > 4096:
                f.truncate(size)


def many_small() -> None:
    root = f"{BASE}/many_small"
    for d in range(400):
        for f in range(100):
            write(f"{root}/d{d:03d}/sub{f % 7}/file-{f:03d}.txt", 64 + (f % 17))


def wide() -> None:
    root = f"{BASE}/wide"
    for f in range(20000):
        write(f"{root}/file-{f:06d}.dat", 128 + (f % 53))


def deep() -> None:
    root = f"{BASE}/deep"
    cur = root
    for d in range(100):
        cur = f"{cur}/level-{d:02d}"
        for f in range(5):
            write(f"{cur}/f{f}.txt", 100 + d)


def node_modules_like() -> None:
    root = f"{BASE}/node_modules_like/node_modules"
    for p in range(150):
        for f in range(60):
            write(f"{root}/pkg-{p:03d}/lib/mod{f}.js", 200 + (f % 31))


def rust_target_like() -> None:
    root = f"{BASE}/rust_target_like/target/debug"
    for sub in ("incremental", "deps", "build", ".fingerprint"):
        for d in range(60):
            for f in range(40):
                write(f"{root}/{sub}/unit-{d:02d}/obj-{f}.rmeta", 512 + f)


def os_semantics() -> None:
    root = f"{BASE}/os_semantics"
    os.makedirs(f"{root}/sub", exist_ok=True)
    write(f"{root}/plain.bin", 8192)
    os.link(f"{root}/plain.bin", f"{root}/sub/plain-hardlink.bin")
    os.symlink("plain.bin", f"{root}/plain-symlink")
    with open(f"{root}/sparse.bin", "wb") as f:
        f.truncate(32 * 1024 * 1024)
    # APFS clone (same volume); ignored where unsupported
    os.system(f"cp -c '{root}/plain.bin' '{root}/plain-clone.bin' 2>/dev/null || true")


if __name__ == "__main__":
    os.makedirs(BASE, exist_ok=True)
    many_small()
    wide()
    deep()
    node_modules_like()
    rust_target_like()
    os_semantics()
    print(f"fixtures ready under {BASE}")
