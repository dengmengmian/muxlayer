#!/usr/bin/env python3
"""Create the isolated R8 lab on top of the R3 fixture builder.

Everything lives under /private/tmp/muxlayer-cleanup-r3-final-r8-lab (the
R3 prefix is required by make_r3_lab.py). Never touches real user data.
"""
import os
import random
import shutil
import subprocess
import sys
import time
from pathlib import Path

LAB = Path(
    os.environ.get(
        "R8_LAB", "/private/tmp/muxlayer-cleanup-r3-final-r8-lab"
    )
).resolve()
assert (
    str(LAB).startswith("/private/tmp/muxlayer-cleanup-r3-final-")
    or str(LAB).startswith("/tmp/muxlayer-cleanup-r3-final-")
    or str(LAB).startswith("/private/tmp/muxlayer-r9-a-final-")
), LAB
HOME = LAB / "lab/home"
OLD = time.time() - 10 * 86400
HERE = Path(__file__).parent
HOST_HOME = Path(os.environ.get("HOME") or Path.home())


def write(path: Path, data: bytes):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def touch_old(path: Path, t=OLD):
    os.utime(path, (t, t))


def build_base():
    env = dict(os.environ)
    env["R3_LAB"] = str(LAB)
    subprocess.run(
        [sys.executable, str(HERE / "make_r3_lab.py"), "--clean"],
        env=env,
        check=True,
    )


def add_rust_demo():
    proj = HOME / "Develop/RustDemo"
    (proj / "src").mkdir(parents=True, exist_ok=True)
    (proj / "Cargo.toml").write_text(
        '[package]\nname = "r8demo"\nversion = "0.1.0"\nedition = "2021"\n'
    )
    (proj / "src/main.rs").write_text(
        'fn main() { println!("r8 demo {}", add(2, 3)); }\nfn add(a: i32, b: i32) -> i32 { a + b }\n'
    )
    cargo_home = LAB / "cargo-home"
    cargo_home.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    env.update(
        {
            "HOME": str(HOME),
            "CARGO_HOME": str(cargo_home),
            "RUSTUP_HOME": str(HOST_HOME / ".rustup"),
            "RUSTUP_AUTO_INSTALL": "0",
            "GOTOOLCHAIN": "local",
            "CARGO_TARGET_DIR": str(proj / "target"),
        }
    )
    subprocess.run(
        [shutil.which("cargo") or "/Users/mengmian/.cargo/bin/cargo", "build"],
        cwd=str(proj),
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    # Make every project/target file older than keep_days so default
    # candidates are selected as "stale".
    for p in list(proj.rglob("*")) + [proj]:
        if p.is_symlink():
            continue
        try:
            touch_old(p)
        except OSError:
            pass


def add_large_files():
    """450 sparse 1.2 MiB files: enough for 3 pages at limit=200."""
    root = HOME / "Documents/R8Large"
    root.mkdir(parents=True, exist_ok=True)
    for i in range(450):
        p = root / f"sparse-{i:03}.bin"
        with open(p, "wb") as f:
            f.truncate(1200 * 1024)
        touch_old(p)


def add_duplicate_groups():
    """18 extra 2-copy groups so the duplicates list spans >1 page."""
    rng = random.Random(20261231)
    root = HOME / "Documents/R8Dupes"
    for i in range(18):
        data = rng.randbytes(1060 * 1024)
        a = root / f"g{i:02}/copy-a.bin"
        b = root / f"g{i:02}/copy-b.bin"
        write(a, data)
        write(b, data)
        touch_old(a)
        touch_old(b)


def main():
    build_base()
    add_rust_demo()
    add_large_files()
    add_duplicate_groups()
    print("R8_LAB", LAB)


if __name__ == "__main__":
    main()
