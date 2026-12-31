#!/usr/bin/env python3
"""Create the R2.3 million-file benchmark dataset under the isolated lab."""
import json, os, time
from pathlib import Path

LAB = Path(os.environ["R23_LAB"]).resolve()
assert str(LAB).startswith("/private/tmp/muxlayer-cleanup-center-r2-3-") or str(LAB).startswith("/tmp/muxlayer-cleanup-center-r2-3-")
root = LAB / "benchmarks/million"
assert str(root).startswith(str(LAB))
root.mkdir(parents=True, exist_ok=True)
proj = root / "million-node"
nm = proj / "node_modules"
proj.mkdir(parents=True, exist_ok=True)
nm.mkdir(parents=True, exist_ok=True)
(proj / "package.json").write_text(json.dumps({"name": "million-node", "version": "1.0.0", "private": True}) + "\n")
(proj / "package-lock.json").write_text("{}\n")
(proj / "index.js").write_text('console.log("million-ok");\n')

# 1000 dirs x 1000 files = 1,000,000 files.
# size mix: 90% 1 byte, 9% 1 KiB, 1% 8 KiB (real allocated blocks on APFS).
t0 = time.time()
dirs = 1000
per_dir = 1000
one = b"x"
k1 = b"k" * 1024
k8 = b"z" * 8192
for d in range(dirs):
    dd = nm / f"m{d:04d}"
    dd.mkdir(exist_ok=True)
    for f in range(per_dir):
        # distribute size classes deterministically
        if f % 100 == 0:
            data = k8
        elif f % 10 == 0:
            data = k1
        else:
            data = one
        with open(dd / f"f{f:04d}.txt", "wb") as fh:
            fh.write(data)
print("created million dataset in %.1fs" % (time.time() - t0))
count = 0
dir_count = 0
for dirpath, dirnames, filenames in os.walk(proj):
    dir_count += 1
    count += len(filenames)
print(json.dumps({"files": count, "dirs": dir_count, "path": str(proj)}))
