#!/usr/bin/env python3
"""Production sentinel diff helper for R7 suites.

When another MuxLayer process (outside this isolated acceptance worktree/build)
is running concurrently with the production bundle id, its own WebKit/Cache
writes are external to the test build. Keep production AppSupport/DB and all
test-ID paths strict, and only discount those runtime paths while such an
external process is actually present.
"""
import subprocess

import r7lib as _r

RUNTIME_MARKERS = (
    f"/Library/WebKit/{_r.PROD_ID}",
    f"/Library/Caches/{_r.PROD_ID}",
    f"/Library/Preferences/{_r.PROD_ID}.plist",
    f"/Library/HTTPStorages/{_r.PROD_ID}",
    f"/Library/Saved Application State/{_r.PROD_ID}.savedState",
)


def external_muxlayer_pids():
    out = subprocess.run(
        ["ps", "-axo", "pid=,command="], capture_output=True, text=True
    ).stdout
    pids = []
    for line in out.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2:
            continue
        try:
            pid = int(parts[0])
        except ValueError:
            continue
        cmd = parts[1]
        if "/MuxLayer-cleanup-r7/" in cmd:
            continue
        if _r.e.BIN and str(_r.e.BIN) in cmd:
            continue
        if "/Contents/MacOS/MuxLayer" in cmd:
            pids.append(pid)
    return pids


def diff_sentinel(before, after):
    changes = _r.diff_sentinel(before, after)
    if not changes:
        return changes
    pids = external_muxlayer_pids()
    if not pids:
        return changes
    return [c for c in changes if not any(m in c for m in RUNTIME_MARKERS)]
