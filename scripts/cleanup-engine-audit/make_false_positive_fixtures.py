#!/usr/bin/env python3
"""Create isolated false-positive / protection fixtures under /private/tmp.

All fixtures live in /private/tmp/muxlayer-r9-fixtures/fp and are created from
scratch. They are only scanned read-only by bench-muxlayer dev-scan.
"""
import os
import shutil
import subprocess
import sys

BASE = "/private/tmp/muxlayer-r9-fixtures/fp"


def write(path, content):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    mode = "wb" if isinstance(content, bytes) else "w"
    with open(path, mode) as f:
        f.write(content)


def git_repo(path, files=None):
    subprocess.run(["git", "init", "-q", path], check=True)
    subprocess.run(["git", "-C", path, "config", "user.email", "audit@example.invalid"], check=True)
    subprocess.run(["git", "-C", path, "config", "user.name", "audit"], check=True)
    for rel, content in (files or {}).items():
        write(os.path.join(path, rel), content)
    subprocess.run(["git", "-C", path, "add", "-A"], check=True)
    subprocess.run(["git", "-C", path, "commit", "-qm", "fixture"], check=True)


def main():
    if os.path.exists(BASE):
        shutil.rmtree(BASE)
    os.makedirs(BASE)

    # 1. A Git repo with a personal-document directory literally named `target`
    re_user = os.path.join(BASE, "user_target_docs")
    git_repo(re_user, {
        "README.md": "personal notes\n",
        "target/important-thesis.docx": b"user document bytes" * 100,
        "build/my-photos/photo1.jpg": b"photo bytes" * 100,
    })

    # 2. Node project with user files in build/ and a git-tracked dist/
    re_node_generic = os.path.join(BASE, "node_generic_build")
    write(os.path.join(re_node_generic, "package.json"), '{"name":"fixture","version":"1.0.0"}\n')
    write(os.path.join(re_node_generic, "build/keep-manual.txt"), "user manual\n")
    write(os.path.join(re_node_generic, "dist/app.js"), "console.log('tracked dist');\n")
    git_repo(re_node_generic, {})

    # 3. Node project with git-tracked custom node_modules AND sensitive .env
    re_node_tracked = os.path.join(BASE, "node_tracked_modules")
    write(os.path.join(re_node_tracked, "package.json"), '{"name":"tracked","version":"1.0.0"}\n')
    write(os.path.join(re_node_tracked, "package-lock.json"), '{"lockfileVersion":3}\n')
    write(os.path.join(re_node_tracked, "node_modules/custom-patch/index.js"), "custom vendored code\n")
    git_repo(re_node_tracked, {})

    re_node_secret = os.path.join(BASE, "node_secret_env")
    write(os.path.join(re_node_secret, "package.json"), '{"name":"secret","version":"1.0.0"}\n')
    write(os.path.join(re_node_secret, "package-lock.json"), '{"lockfileVersion":3}\n')
    write(os.path.join(re_node_secret, "node_modules/dep/index.js"), "dep\n")
    write(os.path.join(re_node_secret, "node_modules/dep/.env"), "API_KEY=do-not-delete\n")

    # 4. Node project with a nested .git inside .next/cache
    re_nested_git = os.path.join(BASE, "nested_git_cache")
    write(os.path.join(re_nested_git, "package.json"), '{"name":"nested","version":"1.0.0"}\n')
    write(os.path.join(re_nested_git, ".next/cache/blob.bin"), b"x" * 2048)
    git_repo(os.path.join(re_nested_git, ".next/cache/nested-repo"), {"keep.txt": "nested repo\n"})

    # 5. Symlink inside node_modules pointing outside the asset tree
    re_symlink = os.path.join(BASE, "node_symlink_out")
    write(os.path.join(re_symlink, "package.json"), '{"name":"link","version":"1.0.0"}\n')
    write(os.path.join(re_symlink, "package-lock.json"), '{"lockfileVersion":3}\n')
    write(os.path.join(re_symlink, "node_modules/dep/index.js"), "dep\n")
    outside = os.path.join(re_symlink, "OUTSIDE_SECRET.txt")
    write(outside, "must not be deleted through symlink\n")
    os.symlink(outside, os.path.join(re_symlink, "node_modules/dep/link-to-outside"))

    # 6. Python venv containing .env (should be protected)
    re_pysec = os.path.join(BASE, "python_venv_secret")
    write(os.path.join(re_pysec, "pyproject.toml"), "[project]\nname='fixture'\n")
    write(os.path.join(re_pysec, ".venv/pyvenv.cfg"), "home = /usr/bin\n")
    write(os.path.join(re_pysec, ".venv/lib/site-packages/.env"), "SECRET=1\n")

    # 7. Rust project with user docs inside target/ (no valid Cargo build layout)
    re_rust = os.path.join(BASE, "rust_target_userdocs")
    write(os.path.join(re_rust, "Cargo.toml"), '[package]\nname = "fixture"\nversion = "0.1.0"\nedition = "2021"\n')
    write(os.path.join(re_rust, "src/main.rs"), "fn main() {}\n")
    write(os.path.join(re_rust, "target/user-docs/important.txt"), "user data inside target\n")
    write(os.path.join(re_rust, "target/debug/incremental/keep/notes.txt"), "not a Cargo session\n")

    print(f"false-positive fixtures ready under {BASE}")


if __name__ == "__main__":
    main()
