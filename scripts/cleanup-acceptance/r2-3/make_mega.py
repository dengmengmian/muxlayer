#!/usr/bin/env python3
"""Generate the R2.3 large-scale real Cargo workspace source (120 crates)."""
import json, os, sys
from pathlib import Path

LAB = Path(os.environ["R23_LAB"]).resolve()
root_b = LAB / "lab/roots/root-b"
ws = root_b / "mega-ws"
assert str(ws).startswith(str(LAB))

N = 120
crates = ws / "crates"
crates.mkdir(parents=True, exist_ok=True)
members = "\n".join(f'    "crates/c{i:03d}",' for i in range(N))
(ws / "Cargo.toml").write_text(f'''[workspace]
resolver = "2"
members = [
{members}
]

[profile.dev]
debug = 2
''')
for i in range(N):
    name = f"c{i:03d}"
    d = crates / name
    (d / "src/bin").mkdir(parents=True, exist_ok=True)
    (d / "tests").mkdir(parents=True, exist_ok=True)
    big = i in range(0, 40, 3)   # 14 build-script crates produce real large outputs
    bs = '\nbuild = "build.rs"\n' if big else ''
    (d / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"{bs}\n'
        f'[features]\nextra = []\n')
    (d / "src/lib.rs").write_text(
        f'pub fn val() -> u32 {{ {i} }}\n\n'
        f'#[cfg(feature = "extra")]\npub fn extra_val() -> u32 {{ {i + 1000} }}\n')
    (d / "src/bin/tool.rs").write_text(
        f'fn main() {{ println!("{name}-ok {{}}", {name}::val()); }}\n')
    for t in range(3):
        (d / f"tests/it{t}.rs").write_text(
            f'#[test]\nfn test_{i:03d}_{t}() {{ assert_eq!({name}::val(), {i}); }}\n')
    if big:
        # ~24 MiB real generated OUT_DIR file per build variant.
        size = 24 * 1024 * 1024 if i != 0 else 64 * 1024 * 1024
        (d / "build.rs").write_text(
            'fn main() {\n'
            '    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());\n'
            f'    let mut data = vec![0x5au8; {size}];\n'
            '    data[0] = 0x23;\n'
            '    std::fs::write(out.join("generated_blob.bin"), &data).unwrap();\n'
            '    println!("cargo:rerun-if-changed=build.rs");\n'
            '}\n')
# Small node project in root-b for multi-project selection / large list.
node = root_b / "mega-node"
(node / "node_modules/local").mkdir(parents=True, exist_ok=True)
(node / "package.json").write_text(json.dumps({"name": "mega-node", "version": "1.0.0", "private": True}) + "\n")
(node / "index.js").write_text('console.log("mega-node-ok");\n')
(node / "node_modules/local/index.js").write_text('module.exports = 23;\n')
print("MEGA_SOURCE_READY", ws)
