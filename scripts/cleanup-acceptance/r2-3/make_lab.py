#!/usr/bin/env python3
"""Create the isolated R2.3 lab fixtures (sources + real builds).

Only writes inside the lab root passed via R23_LAB (never real user dirs).
"""
import json
import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path

LAB = Path(os.environ["R23_LAB"]).resolve()
assert str(LAB).startswith("/private/tmp/muxlayer-cleanup-center-r2-3-") or str(LAB).startswith("/tmp/muxlayer-cleanup-center-r2-3-")
ROOT_A = LAB / "lab/roots/root-a"
ROOT_B = LAB / "lab/roots/root-b"
ROOT_2 = LAB / "lab/roots/root2"
HOME = LAB / "lab/home"
CARGO_HOME = LAB / "cargo-home"
GLOBAL = LAB / "global-caches"
FIXTURES = LAB / "fixtures"

ENV_BASE = dict(os.environ)
ENV_BASE.update({
    "HOME": str(HOME),
    "CARGO_HOME": str(CARGO_HOME),
    "RUSTUP_HOME": os.path.expanduser("~/.rustup"),
    "GOCACHE": str(GLOBAL / "go-build"),
    "GOMODCACHE": str(GLOBAL / "go-mod"),
    "GOPATH": str(GLOBAL / "go-path"),
    "PIP_CACHE_DIR": str(GLOBAL / "pip"),
    "UV_CACHE_DIR": str(GLOBAL / "uv"),
    "YARN_CACHE_FOLDER": str(GLOBAL / "yarn"),
    "NPM_CONFIG_CACHE": str(GLOBAL / "npm-cache"),
    "PNPM_HOME": str(GLOBAL / "pnpm-home"),
    "XDG_CACHE_HOME": str(HOME / "Library/Caches"),
})

for d in [ROOT_A, ROOT_B, ROOT_2, HOME, CARGO_HOME, GLOBAL, FIXTURES,
          HOME / "Library/Application Support", HOME / "Library/Caches"]:
    d.mkdir(parents=True, exist_ok=True)
for d in ["go-build", "go-mod", "go-path", "pip", "uv", "yarn", "npm-cache",
          "pnpm-home", "pnpm-store", "electron", "electron-builder", "xcode-derived"]:
    (GLOBAL / d).mkdir(parents=True, exist_ok=True)
(GLOBAL / "pnpm-home").mkdir(parents=True, exist_ok=True)
(CARGO_HOME / "registry/cache").mkdir(parents=True, exist_ok=True)
(CARGO_HOME / "registry/src").mkdir(parents=True, exist_ok=True)
(CARGO_HOME / "git/db").mkdir(parents=True, exist_ok=True)
(CARGO_HOME / "git/checkouts").mkdir(parents=True, exist_ok=True)


def run(cmd, cwd=None, env=None, check=True, capture=True):
    e = dict(ENV_BASE)
    if env:
        e.update(env)
    r = subprocess.run(cmd, cwd=str(cwd) if cwd else None, env=e,
                       capture_output=capture, text=True)
    if check and r.returncode != 0:
        print("CMD FAILED:", " ".join(cmd), "cwd=", cwd, file=sys.stderr)
        print("STDOUT:", (r.stdout or "")[-3000:], file=sys.stderr)
        print("STDERR:", (r.stderr or "")[-3000:], file=sys.stderr)
        raise SystemExit(1)
    return r


def cargo(project: Path, args, toolchain=None):
    env = {}
    if toolchain:
        env["RUSTUP_TOOLCHAIN"] = toolchain
        env["RUSTUP_AUTO_INSTALL"] = "0"
    r = run(["cargo"] + args, cwd=project, env=env, check=False)
    if r.returncode != 0:
        print(f"[cargo] failed {' '.join(args)} in {project} rc={r.returncode}")
        print(r.stderr[-2000:])
        raise SystemExit(1)
    return r


def write(path: Path, text: str, mode=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    if mode:
        path.chmod(mode)


def rust_pkg(dir_: Path, name: str, body: str, bins=None, tests=None,
             features=False, build_rs=False, crate_type=None, profile_extra=""):
    dir_.mkdir(parents=True, exist_ok=True)
    ct = ""
    if crate_type:
        ct = f'\n[lib]\ncrate-type = {json.dumps(crate_type)}\n'
    feat = "\n[features]\nextra = []\n" if features else ""
    build_line = '\nbuild = "build.rs"\n' if build_rs else ""
    write(dir_ / "Cargo.toml",
          f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"{build_line}{ct}{feat}{profile_extra}\n')
    write(dir_ / "src/lib.rs", body)
    for bn, bbody in (bins or {}).items():
        write(dir_ / f"src/bin/{bn}.rs", bbody)
    for tn, tbody in (tests or {}).items():
        write(dir_ / f"tests/{tn}.rs", tbody)
    if build_rs:
        write(dir_ / "build.rs",
              'fn main() {\n    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());\n'
              '    std::fs::write(out.join("generated.txt"), b"r23-build-output").unwrap();\n'
              '    println!("cargo:rerun-if-changed=build.rs");\n}\n')


def build_rust(project: Path, args, toolchain=None):
    cargo(project, args, toolchain)


# ---------------- root-a Rust fixtures ----------------

# pinned 1.90 lightweight cleanup + rebuild
p = ROOT_A / "pinned190"
rust_pkg(p, "pinned190",
         'pub fn val() -> u32 { 190 }\n',
         bins={"pinned190": 'fn main() { println!("pinned-190-ok"); }\n'},
         tests={"check": "#[test]\nfn t() { assert_eq!(pinned190::val(), 190); }\n"})
write(p / "rust-toolchain.toml", '[toolchain]\nchannel = "1.90.0"\n')
build_rust(p, ["build", "--tests", "--bins"], "1.90.0")
run([str(p / "target/debug/pinned190")])

# full clean profile (lib + bin + test)
p = ROOT_A / "rust-full"
rust_pkg(p, "rustfull",
         'pub fn add(a: i32, b: i32) -> i32 { a + b }\n',
         bins={"rustfull": 'fn main() { println!("rustfull-ok {}", rustfull::add(2, 3)); }\n'},
         tests={"t1": "#[test]\nfn t() { assert_eq!(rustfull::add(1, 2), 3); }\n"})
build_rust(p, ["build", "--tests", "--bins"])
run([str(p / "target/debug/rustfull")])

# debug + release profiles
p = ROOT_A / "rust-release"
rust_pkg(p, "rustrel",
         'pub fn val() -> u32 { 7 }\n',
         bins={"rustrel": 'fn main() { println!("rustrel-ok"); }\n'})
build_rust(p, ["build", "--release"])
build_rust(p, ["build"])
run([str(p / "target/debug/rustrel")])
run([str(p / "target/release/rustrel")])

# custom profile + split build-dir
p = ROOT_A / "rust-custom"
rust_pkg(p, "customapp",
         'pub fn val() -> u32 { 55 }\n',
         bins={"customapp": 'fn main() { println!("customapp-ok"); }\n'},
         profile_extra='\n[profile.customdev]\ninherits = "dev"\n')
write(p / ".cargo/config.toml", '[build]\ntarget-dir = "custom-target"\nbuild-dir = "custom-build"\n')
build_rust(p, ["build"])
build_rust(p, ["build", "--profile", "customdev"])
run([str(p / "custom-target/debug/customapp")])
run([str(p / "custom-target/customdev/customapp")])

# mixed build-unit workspace-ish project with build.rs, features, tests, bins
p = ROOT_A / "rust-units-mixed"
rust_pkg(p, "unitsapp",
         'pub fn feature_value() -> u32 {\n    #[cfg(feature = "extra")] { 42 }\n    #[cfg(not(feature = "extra"))] { 1 }\n}\n',
         bins={"unitsapp": 'fn main() { println!("unitsapp-ok {}", unitsapp::feature_value()); }\n'},
         tests={
             "t_alpha": "#[test]\nfn alpha() { assert!(unitsapp::feature_value() == 1 || unitsapp::feature_value() == 42); }\n",
             "t_beta": "#[test]\nfn beta() { assert_eq!(2 + 2, 4); }\n",
         },
         features=True, build_rs=True)
build_rust(p, ["build", "--tests", "--bins"])
build_rust(p, ["build", "--tests", "--bins", "--features", "extra"])
# inject unknown/protected content into debug deps after builds
deps = p / "target/debug/deps"
if not deps.is_dir():
    deps = p / "target/debug/deps"
write(deps / "user-note.txt", "KEEP-USER-NOTE-UNITS\n")
write(deps / ".env", "R23_SECRET_MARKER=do-not-delete\n")
write(deps / "fake-0123456789abcdef.rlib", "not-a-real-rlib-user-content\n")
write(deps / "unknown-dir/keep-me.txt", "UNKNOWN-DIR-CONTENT\n")
write(deps / "handmade-tool", "#!/bin/sh\necho user tool\n", mode=0o755)
outside_marker = FIXTURES / "outside-marker.txt"
write(outside_marker, "OUTSIDE-LINK-TARGET-MUST-STAY\n")
link = deps / "escape-link"
if link.exists() or link.is_symlink():
    link.unlink()
os.symlink(str(outside_marker), str(link))
run([str(p / "target/debug/unitsapp")])

# cdylib + staticlib (active-format CGU evidence + unhashed residual)
p = ROOT_A / "rust-cdylib"
rust_pkg(p, "cdyapp",
         '#[no_mangle]\npub extern "C" fn r23_add(a: i32, b: i32) -> i32 { a + b }\n',
         bins={"cdyapp": 'fn main() { println!("cdylib-ok {}", cdyapp::r23_add(2, 3)); }\n'},
         crate_type=["cdylib", "staticlib", "rlib"])
build_rust(p, ["build"])
run([str(p / "target/debug/cdyapp")])

# shared hardlinks (workspace two members)
ws = ROOT_A / "rust-shared"
(ws / "s1/src").mkdir(parents=True, exist_ok=True)
(ws / "s2/src").mkdir(parents=True, exist_ok=True)
write(ws / "Cargo.toml", '[workspace]\nmembers = ["s1", "s2"]\nresolver = "2"\n')
write(ws / "s1/Cargo.toml", '[package]\nname = "s1"\nversion = "0.1.0"\nedition = "2021"\n\n[features]\nextra = []\n')
write(ws / "s1/src/lib.rs", 'pub fn one() -> u32 { 1 }\n')
write(ws / "s1/src/main.rs", 'fn main() { println!("s1-ok {}", s1::one()); }\n')
write(ws / "s2/Cargo.toml", '[package]\nname = "s2"\nversion = "0.1.0"\nedition = "2021"\n\n[dependencies]\ns1 = { path = "../s1" }\n\n[features]\nextra = []\n')
write(ws / "s2/src/lib.rs", 'pub fn two() -> u32 { s1::one() + 1 }\n')
write(ws / "s2/tests/t2.rs", '#[test]\nfn t() { assert_eq!(s2::two(), 2); }\n')
build_rust(ws, ["build", "--tests", "--bins"])
build_rust(ws, ["build", "--tests", "--bins", "--features", "extra"])
run([str(ws / "target/debug/s1")])

# plan-stale: tiny node project used for post-plan target-removal (DIR_CHANGED) checks
p = ROOT_A / "plan-stale"
write(p / "package.json", json.dumps({"name": "plan-stale", "version": "1.0.0", "private": True}) + "\n")
write(p / "index.js", 'console.log("plan-stale-ok");\n')
write(p / "node_modules/pkg/index.js", "module.exports = 1;\n")

# slow build: real cargo build holds .cargo-lock long enough for concurrent-build tests
p = ROOT_A / "slow-build"
rust_pkg(p, "slowbuild", 'pub fn val() -> u32 { 8 }\n',
         bins={"slowbuild": 'fn main() { println!("slowbuild-ok"); }\n'}, build_rs=True)
write(p / "build.rs",
      'fn main() {\n    std::thread::sleep(std::time::Duration::from_secs(8));\n'
      '    println!("cargo:rerun-if-changed=build.rs");\n}\n')
build_rust(p, ["build"])
run([str(p / "target/debug/slowbuild")])

# pins: missing toolchain (no auto install) and conflicting pins
p = ROOT_A / "rust-missing-pin"
rust_pkg(p, "missingpin", 'pub fn v() -> u32 { 1 }\n', bins={"missingpin": 'fn main() { println!("missing"); }\n'})
write(p / "rust-toolchain.toml", '[toolchain]\nchannel = "1.96.0"\n')
write(p / "rust-toolchain", '1.96.0\n')
p2 = ROOT_A / "rust-pin-conflict"
rust_pkg(p2, "pinconflict", 'pub fn v() -> u32 { 2 }\n', bins={"pinconflict": 'fn main() { println!("ok"); }\n'})
write(p2 / "rust-toolchain.toml", '[toolchain]\nchannel = "1.95.0"\n')
write(p2 / "rust-toolchain", '1.95.0\n')

# ---------------- root-a Node / Python / Go ----------------

np = ROOT_A / "node-web"
write(np / "package.json", json.dumps({
    "name": "node-web", "version": "1.0.0", "private": True,
    "scripts": {"test": "node test.js"},
    "dependencies": {"local-dep": "file:./deps/local-dep"},
}, indent=2) + "\n")
write(np / "deps/local-dep/package.json", json.dumps({"name": "local-dep", "version": "1.0.0", "main": "index.js"}) + "\n")
write(np / "deps/local-dep/index.js", 'module.exports = { value: () => "dep-ok" };\n')
write(np / "test.js", 'const dep = require("local-dep");\nconsole.log("node-web-ok", dep.value());\n')
write(np / "src/app.js", 'export const x = 1;\n')
write(np / ".next/cache/blob.bin", "N" * (256 * 1024))
run(["npm", "install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=np)
run(["node", "test.js"], cwd=np)
# offline cache also in isolated npm cache
(NP_CACHE := GLOBAL / "npm-cache/_cacache").mkdir(parents=True, exist_ok=True)
write(NP_CACHE / "index-v5/r23-dummy", "npm-readonly-cache-bytes\n")

np_slow = ROOT_A / "node-slow"
write(np_slow / "package.json", json.dumps({"name": "node-slow", "version": "1.0.0", "private": True}) + "\n")
slow_root = np_slow / "node_modules/slow"
for d in range(40):
    dd = slow_root / f"d{d:02d}"
    dd.mkdir(parents=True, exist_ok=True)
    for f in range(1250):
        (dd / f"f{f:04d}.txt").write_text("x")
write(np_slow / "index.js", 'console.log("slow-ok");\n')

py = ROOT_A / "python-app"
# R7 current product contract requires a Python project marker
# (pyproject/requirements/setup.py) to discover/clean venv & __pycache__.
write(py / "pyproject.toml", '[project]\nname = "python-app"\nversion = "0.1.0"\n')
write(py / "app.py", 'print("python-app-ok")\n')
run([sys.executable, "-m", "venv", str(py / ".venv")], check=False)
if not (py / ".venv/bin/python").exists():
    run([sys.executable, "-m", "venv", str(py / ".venv")], check=True)
run([sys.executable, "-m", "py_compile", "app.py"], cwd=py)
write(py / "onlypyc/ghost.cpython-39.pyc.placeholder", "x")
onlypyc_cache = py / "onlypyc/__pycache__"
onlypyc_cache.mkdir(parents=True, exist_ok=True)
(onlypyc_cache / "ghost.cpython-39.pyc").write_bytes(b"\xf3\r\r\n" + b"\x00" * 32)
# remove placeholder helper
(py / "onlypyc/ghost.cpython-39.pyc.placeholder").unlink()
run([str(py / ".venv/bin/python"), "app.py"], cwd=py)

go_dir = ROOT_A / "go-app"
write(go_dir / "go.mod", "module r23go\n\ngo 1.21\n")
write(go_dir / "main.go", 'package main\n\nimport "fmt"\n\nfunc add(a, b int) int { return a + b }\n\nfunc main() { fmt.Println("go-app-ok", add(2, 3)) }\n')
write(go_dir / "main_test.go", 'package main\n\nimport "testing"\n\nfunc TestAdd(t *testing.T) {\n\tif add(2, 3) != 5 { t.Fatal("bad") }\n}\n')
run(["go", "build", "-o", "go-app", "."], cwd=go_dir)
run(["go", "test", "./..."], cwd=go_dir)
run([str(go_dir / "go-app")])
# Populate isolated pip cache with dummy purgeable files
write(GLOBAL / "pip/http-v2/r23-dummy.bin", "P" * 4096)
write(GLOBAL / "pip/wheels/r23-dummy.whl", "W" * 4096)

# ---------------- root-a Git repositories + worktrees ----------------

WT_BASE = ROOT_A / "worktrees"
WT_BASE.mkdir(parents=True, exist_ok=True)


def git(args, cwd):
    return run(["git"] + args, cwd=cwd)


def git_repo_with_worktrees(repo: Path, prefix: str, create_worktrees):
    repo.mkdir(parents=True, exist_ok=True)
    git(["init", "-q", "-b", "main"], repo)
    git(["config", "user.email", "r23@example.invalid"], repo)
    git(["config", "user.name", "R2.3 Lab"], repo)
    git(["config", "commit.gpgsign", "false"], repo)
    write(repo / ".gitignore", "target/\n.env\n*.cache\n")
    write(repo / "README.md", f"# {repo.name}\n")
    git(["add", "."], repo)
    git(["commit", "-q", "-m", "init"], repo)
    create_worktrees(repo, prefix)


def make_branch_worktree(repo: Path, wt_dir: Path, branch: str, files: dict, merge: bool = True,
                         commit: bool = True):
    git(["worktree", "add", "-b", branch, str(wt_dir), "main"], repo)
    for rel, text in files.items():
        write(wt_dir / rel, text)
    if files:
        git(["add", "."], wt_dir)
        git(["commit", "-q", "-m", f"{branch} work"], wt_dir)
    if merge and commit:
        git(["merge", "--no-ff", "-q", "-m", f"merge {branch}", branch], repo)
    return wt_dir


def create_demo(repo: Path, prefix: str):
    # wt-feature: clean merged
    wt = WT_BASE / f"{prefix}-feature"
    make_branch_worktree(repo, wt, "feature-merged", {"feature.txt": "merged feature\n"}, merge=True)
    # wt-regen: merged worktree with only rust target ignored
    wt = WT_BASE / f"{prefix}-regen"
    make_branch_worktree(repo, wt, "feature-regen", {
        "Cargo.toml": '[package]\nname = "demo-regen"\nversion = "0.1.0"\nedition = "2021"\n',
        "src/main.rs": 'fn main() { println!("regen-ok"); }\n',
    }, merge=False)
    build_rust(wt, ["build"])
    git(["add", "Cargo.lock"], wt)
    git(["commit", "-q", "-m", "feature-regen lock"], wt)
    git(["merge", "--no-ff", "-q", "-m", "merge feature-regen", "feature-regen"], repo)
    # wt-env: merged branch + ignored .env (protected)
    wt = WT_BASE / f"{prefix}-env"
    make_branch_worktree(repo, wt, "feature-env", {"envfile.txt": "x\n"}, merge=True)
    write(wt / ".env", "SECRET=lab-protected-env\n")
    # wt-unknown-ignored: merged branch + unknown ignored file
    wt = WT_BASE / f"{prefix}-unknown"
    make_branch_worktree(repo, wt, "feature-unknown", {"unknown.txt": "x\n"}, merge=True)
    write(wt / "private.cache", "unknown-ignored-payload\n")
    # wt-unmerged
    wt = WT_BASE / f"{prefix}-unmerged"
    make_branch_worktree(repo, wt, "feature-unmerged", {"unmerged.txt": "only on branch\n"}, merge=False)
    # wt-dirty
    wt = WT_BASE / f"{prefix}-dirty"
    make_branch_worktree(repo, wt, "feature-dirty", {"dirty.txt": "clean\n"}, merge=True)
    write(wt / "dirty.txt", "modified dirty\n")
    # wt-untracked
    wt = WT_BASE / f"{prefix}-untracked"
    make_branch_worktree(repo, wt, "feature-untracked", {"untracked.txt": "clean\n"}, merge=True)
    write(wt / "untracked-extra.txt", "untracked\n")
    # wt-detached
    wt = WT_BASE / f"{prefix}-detached"
    make_branch_worktree(repo, wt, "feature-detached", {"detached.txt": "x\n"}, merge=True)
    head = git(["rev-parse", "HEAD"], wt).stdout.strip()
    git(["checkout", "-q", "--detach", head], wt)
    # wt-locked
    wt = WT_BASE / f"{prefix}-locked"
    make_branch_worktree(repo, wt, "feature-locked", {"locked.txt": "x\n"}, merge=True)
    git(["worktree", "lock", "--reason", "r23 locked test", str(wt)], repo)
    # wt-prunable: registration whose directory disappears
    wt = WT_BASE / f"{prefix}-prunable"
    make_branch_worktree(repo, wt, "feature-prunable", {"prunable.txt": "x\n"}, merge=True)
    shutil.rmtree(wt)


git_demo = ROOT_A / "git-demo"
git_repo_with_worktrees(git_demo, "demo", create_demo)
git_r2 = ROOT_A / "git-r2"
git_repo_with_worktrees(git_r2, "r2", create_demo)

# root2: extra project for local refresh scenarios
p2 = ROOT_2 / "refresh-node"
write(p2 / "package.json", json.dumps({"name": "refresh-node", "version": "1.0.0", "private": True}) + "\n")
write(p2 / "index.js", 'console.log("refresh-node-ok");\n')
write(p2 / "node_modules/pkg/index.js", "module.exports = 1;\n")

print("LAB_FIXTURES_CREATED", LAB)