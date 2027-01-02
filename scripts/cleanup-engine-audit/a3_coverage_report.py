#!/usr/bin/env python3
"""A3.5 read-only coverage / reverse-reconciliation report over a persisted
MuxLayer index database (schema v5). Never mutates the index or filesystem.

Usage:
  a3_coverage_report.py --db INDEX --root ROOT [--scope FINGERPRINT]
                        [--out report.json] [--reference-root ROOT]

The report partitions indexed allocation by per-directory direct bytes (from
index_directory_aggregates) and classifies paths with explicit, auditable path
rules. Top100 lists are reported with parent/child overlap called out.
"""
import argparse, json, os, sqlite3, stat, sys, time

MARKER_ECOSYSTEM = {
    b"Cargo.toml": "rust",
    b"package.json": "node",
    b"pyproject.toml": "python",
    b"requirements.txt": "python",
    b"setup.py": "python",
    b"Package.swift": "swift",
    b"go.mod": "go",
    b"pom.xml": "java",
    b"build.gradle": "java",
    b"build.gradle.kts": "java",
    b"AndroidManifest.xml": "android",
    b"Dockerfile": "docker",
}

BROWSER_HINTS = ("Google/Chrome", "Chromium", "Microsoft Edge", "BraveSoftware", "Firefox", "Safari")

def decode_name(raw: bytes) -> str:
    try:
        return raw.decode("utf-8", "surrogateescape")
    except Exception:
        return repr(raw)

def resolve_scope(con, fp):
    if fp:
        row = con.execute("SELECT scope_fingerprint, root_path, volume_id, storage_key, active_generation, root_dir_id FROM index_scopes WHERE scope_fingerprint=? AND active_generation>0", (fp,)).fetchone()
        if not row: raise SystemExit(f"scope not active: {fp}")
        return row
    rows = con.execute("SELECT scope_fingerprint, root_path, volume_id, storage_key, active_generation, root_dir_id FROM index_scopes WHERE active_generation>0 ORDER BY updated_ms DESC").fetchall()
    if not rows: raise SystemExit("no active scope in index")
    if len(rows) > 1:
        print(f"note: {len(rows)} active scopes; using most recently updated", file=sys.stderr)
    return rows[0]

CATEGORIES = [
    ("Rust", ["rust"]), ("Node", ["node"]), ("Python", ["python"]), ("Swift", ["swift"]),
    ("Go", ["go"]), ("Java/Gradle", ["java"]), ("Android", ["android"]),
    ("Docker", ["docker"]), ("AI 模型与工具", ["ai"]), ("浏览器", ["browser"]),
    ("国内常用应用", ["cn_app"]), ("开发工具", ["dev_tool", "cache"]),
    ("系统数据", ["system"]), ("应用数据", ["app_data"]), ("用户文件", ["user"]),
    ("临时与日志", ["temp", "log"]), ("未分类", ["unclassified"]),
]

CN_APP_HINTS = ("com.tencent", "com.tencent.xin", "qq", "wechat", "dingtalk", "feishu", "lark", "wps", "baidu", "alipay", "taobao", "jd.", "netease", "bilibili", "douyin", "qqmusic")
AI_HINTS = ("huggingface", ".ollama", "lm-studio", "lmstudio", "whisper", "torch", "transformers", "openai", "claude", "codex", "cursor", "modelscope")

def classify(abs_parts, parent_cat, marker_eco):
    """Return (category_key, explanation). Specific component rules win over
    inherited project ecosystem for descendants; marker projects set
    ecosystem for their subtree.

    `abs_parts` MUST be the absolute path split on "/" (including the leading
    empty component so `joined` starts with "/"). Classification must not
    depend on the scan root: the same file scanned from `/`, `$HOME` or a
    project subdirectory gets the same absolute-path evidence. When an
    ancestor marker is outside the scanned root, the caller conservatively
    degrades to no marker ecosystem instead of guessing."""
    low = [p.lower() for p in abs_parts]
    joined = "/".join(low)
    # Marker project at this exact directory.
    if marker_eco:
        return marker_eco if marker_eco in ("rust","node","python","swift","go","java","android","docker") else "dev_tool"
    # Special build/dependency/cache components.
    if "node_modules" in low or ".pnpm-store" in low or ".npm" in low or ".yarn" in low:
        return "node"
    if "target" in low or ".cargo" in low or "rustup" in low:
        return "rust"
    if ".venv" in low or "venv" in low or "__pycache__" in low or ".tox" in low or "/pip/" in joined or "uv" in low and "cache" in low:
        return "python"
    if "deriveddata" in low or "xcode" in joined or "/.build/" in joined:
        return "swift"
    if "go-build" in joined or ("/go/pkg/mod" in joined) or joined.endswith("/go/pkg"):
        return "go"
    if ".gradle" in low or ".m2" in low or "gradle" in low:
        return "java"
    if ".docker" in low or "docker" in low:
        return "docker"
    if any(h in joined for h in AI_HINTS):
        return "ai"
    if any(h.lower() in joined for h in BROWSER_HINTS):
        return "browser"
    if any(h in joined for h in CN_APP_HINTS):
        return "cn_app"
    if "/library/caches" in joined or "cache" in low or "caches" in low:
        if any(h.lower() in joined for h in BROWSER_HINTS):
            return "browser"
        return "cache"
    if "/library/logs" in joined or "logs" in low:
        return "log"
    if "/library/" in joined and ("application support" in joined or "containers" in joined or "webkit" in joined or "httpstorages" in joined or "application scripts" in joined):
        if any(h.lower() in joined for h in BROWSER_HINTS):
            return "browser"
        return "app_data"
    if "/system/" in joined or joined.startswith("system/") or "/private/var/db" in joined or "/library/developer" in joined or "/usr/" in joined:
        return "system"
    if "/applications/" in joined or joined.endswith(".app") or "/applications/" in ("/" + joined):
        return "app_data"
    if any(seg in low for seg in ("documents", "desktop", "downloads", "pictures", "music", "movies")) and "/library/" not in joined:
        return "user"
    if "tmp" in low or "temp" in low or "var/folders" in joined:
        return "temp"
    if parent_cat and parent_cat not in ("unclassified", "root"):
        return parent_cat
    return "unclassified"

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", required=True)
    ap.add_argument("--root")
    ap.add_argument("--scope")
    ap.add_argument("--out")
    ap.add_argument("--reference-root")
    ap.add_argument("--skip-reference", action="store_true")
    args = ap.parse_args()
    started = time.time()
    con = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True)
    fp, root_raw, volume_id, storage_key, active_gen, root_dir_id = resolve_scope(con, args.scope)
    key = storage_key or fp
    sid = con.execute("SELECT id FROM index_storage_keys WHERE key=?", (key,)).fetchone()
    if not sid: raise SystemExit(f"storage key missing: {key}")
    sid = sid[0]
    root = decode_name(root_raw) if isinstance(root_raw, bytes) else str(root_raw)
    if args.root and os.path.abspath(args.root) != os.path.abspath(root):
        print(f"warning: --root {args.root} != indexed root {root}", file=sys.stderr)

    # Directories and aggregates.
    dirs = {}
    for did, pid, name, depth in con.execute(
        "SELECT id, parent_id, name, depth FROM index_directories WHERE scope_id=? ORDER BY depth, id", (sid,)):
        dirs[did] = {"parent": pid, "name": decode_name(name), "depth": depth}
    aggs = {}
    for row in con.execute(
        "SELECT dir_id, total_allocated, total_logical, file_count, dir_count, direct_bytes, shared_bytes, unknown_bytes FROM index_directory_aggregates WHERE scope_id=?", (sid,)):
        aggs[row[0]] = row[1:]

    # Marker directories (ecosystem projects).
    marker_dirs = {}
    markers = list(MARKER_ECOSYSTEM.keys())
    ph = ",".join("?" for _ in markers)
    for did, name in con.execute(
        f"SELECT e.dir_id, e.name FROM index_directory_entries e WHERE e.scope_id=? AND e.kind=0 AND e.name IN ({ph})",
        [sid] + markers):
        eco = MARKER_ECOSYSTEM.get(name)
        if eco:
            marker_dirs.setdefault(did, set()).add(eco)
    marker_eco = {}
    for did, ecos in marker_dirs.items():
        marker_eco[did] = "rust" if "rust" in ecos else sorted(ecos)[0]

    # Direct file counts per directory (partition for file coverage counts).
    direct_files = {}
    for did, cnt in con.execute(
        "SELECT dir_id, COUNT(*) FROM index_directory_entries WHERE scope_id=? AND kind=0 GROUP BY dir_id", (sid,)):
        direct_files[did] = cnt

    # Build paths and categories in parent-before-child order.
    paths = {}
    cats = {}
    for did, d in sorted(dirs.items(), key=lambda kv: kv[1]["depth"]):
        pid = d["parent"]
        if did == root_dir_id or pid == 0 or pid not in paths:
            paths[did] = root if did == root_dir_id else d["name"]
            parent_cat = "root"
        else:
            parent_path = paths[pid].rstrip("/")
            paths[did] = parent_path + "/" + d["name"]
            parent_cat = cats.get(pid, "unclassified")
        # Use the absolute path components (not path relative to the scan
        # root) so category decisions are invariant across scan roots.
        cat = classify(paths[did].split("/"), parent_cat, marker_eco.get(did))
        # root itself is not unclassified noise
        if did == root_dir_id:
            cat = "root"
        cats[did] = cat

    # Coverage partition by category using direct_bytes / direct file counts.
    cov = {}
    for did, agg in aggs.items():
        total_alloc, total_logical, file_count, dir_count, direct_bytes, shared_bytes, unknown_bytes = agg
        cat = cats.get(did, "unclassified")
        key_cat = "unclassified" if cat == "root" else cat
        row = cov.setdefault(key_cat, {"dirs": 0, "directFiles": 0, "directAllocated": 0, "directShared": 0, "directUnknown": 0, "subtreeFiles": 0})
        row["dirs"] += 1
        row["directFiles"] += direct_files.get(did, 0)
        row["directAllocated"] += max(direct_bytes or 0, 0)
        row["directShared"] += max(shared_bytes or 0, 0)
        row["directUnknown"] += max(unknown_bytes or 0, 0)
        row["subtreeFiles"] += max(file_count or 0, 0)

    cat_rows = []
    for label, keys in CATEGORIES:
        r = {"category": label, "dirs": 0, "files": 0, "allocatedBytes": 0, "sharedBytes": 0, "unknownBytes": 0, "recognized": label != "未分类", "cleanable": "unknown(not evaluated by index-only report)", "protected": "unknown"}
        for k in keys:
            row = cov.get(k)
            if row:
                r["dirs"] += row["dirs"]
                r["files"] += row["directFiles"]
                r["allocatedBytes"] += row["directAllocated"]
                r["sharedBytes"] += row["sharedShared"] if "sharedShared" in row else row["directShared"]
                r["unknownBytes"] += row["directUnknown"]
        cat_rows.append(r)

    def dir_row(did, agg=None):
        a = aggs.get(did) or (0,0,0,0,0,0,0)
        return {
            "id": did, "path": paths.get(did, ""), "depth": dirs[did]["depth"],
            "category": cats.get(did), "allocatedBytes": max(a[0],0), "logicalBytes": max(a[1],0),
            "files": max(a[2],0), "dirs": max(a[3],0), "directBytes": max(a[4],0),
        }

    # Unclassified-only allocation: direct bytes of unclassified dirs plus
    # unclassified descendants (post-order); classified children are excluded
    # so a parent folder containing only recognized projects/caches is not
    # misreported as unclassified space.
    children = {}
    for did, d in dirs.items():
        children.setdefault(d["parent"], []).append(did)
    unclass_alloc = {}
    unclass_files = {}
    for did in sorted(dirs.keys(), key=lambda d: -dirs[d]["depth"]):
        if cats.get(did) == "unclassified":
            a = aggs.get(did) or (0,0,0,0,0,0,0)
            ua = max(a[4] or 0, 0) + sum(unclass_alloc.get(c, 0) for c in children.get(did, []))
            uf = direct_files.get(did, 0) + sum(unclass_files.get(c, 0) for c in children.get(did, []))
            unclass_alloc[did] = ua
            unclass_files[did] = uf
        else:
            unclass_alloc[did] = 0
            unclass_files[did] = 0

    def unclass_row(did):
        return {
            "id": did, "path": paths.get(did, ""), "depth": dirs[did]["depth"],
            "unclassifiedAllocatedBytes": unclass_alloc.get(did, 0),
            "unclassifiedFiles": unclass_files.get(did, 0),
            "directBytes": max((aggs.get(did) or (0,0,0,0,0,0,0))[4] or 0, 0),
        }

    # Top100 lists.
    level1 = [did for did, d in dirs.items() if d["parent"] == root_dir_id]
    top_level1 = sorted((dir_row(d) for d in level1), key=lambda r: -r["allocatedBytes"])[:100]
    deep = [did for did, d in dirs.items() if did != root_dir_id and d["depth"] >= 2]
    top_deep = sorted((dir_row(d) for d in deep), key=lambda r: -r["allocatedBytes"])[:100]

    # Files top100 (representative paths from file_objects; unique objects).
    top_files = []
    for row in con.execute(
        """SELECT id, allocated_bytes, logical_bytes, nlink, nlink_known, rep_dir_id, rep_name, mtime_ns
           FROM index_file_objects WHERE scope_id=? AND kind=0
           ORDER BY allocated_bytes DESC, id ASC LIMIT 100""", (sid,)):
        fid, alloc, logical, nlink, nlink_known, rdir, rname, mtime = row
        parent = paths.get(rdir, root)
        path = (parent.rstrip("/") + "/" + decode_name(rname)) if rdir else decode_name(rname)
        top_files.append({"fileId": fid, "path": path, "allocatedBytes": max(alloc,0), "logicalBytes": max(logical,0), "nlink": nlink, "nlinkKnown": bool(nlink_known)})

    # Top unclassified subtrees (mutually exclusive topmost) + raw directory list.
    unclass_top = []
    for did in sorted(dirs.keys(), key=lambda d: dirs[d]["depth"]):
        if cats.get(did) != "unclassified":
            continue
        pid = dirs[did]["parent"]
        if pid in cats and cats[pid] == "unclassified":
            continue  # rolled up into topmost unclassified ancestor
        if unclass_alloc.get(did, 0) <= 0 and unclass_files.get(did, 0) <= 0:
            continue
        unclass_top.append(unclass_row(did))
    unclass_top.sort(key=lambda r: -r["unclassifiedAllocatedBytes"])
    raw_unclassified = sorted(
        (unclass_row(d) for d in dirs if cats.get(d) == "unclassified"),
        key=lambda r: -r["unclassifiedAllocatedBytes"])[:100]

    # Ecosystem projects (from marker dirs) top100.
    projects = []
    for did, eco in marker_eco.items():
        if did not in paths: continue
        projects.append({**dir_row(did), "ecosystem": eco})
    projects.sort(key=lambda r: -r["allocatedBytes"])

    accounting = con.execute(
        "SELECT summary_json FROM index_accounting WHERE scope_fingerprint=? AND generation=? LIMIT 1", (key, active_gen)).fetchone()
    acct = json.loads(accounting[0]) if accounting else None
    total_direct = sum(max((a[4] or 0),0) for a in aggs.values())

    report = {
        "generatedAtMs": int(time.time()*1000),
        "runId": os.environ.get("RUN_ID", ""),
        "indexDb": args.db,
        "scopeFingerprint": fp,
        "root": root,
        "volumeId": volume_id,
        "activeGeneration": active_gen,
        "method": {
            "coverage": "Per-directory direct allocation (index_directory_aggregates.direct_bytes) partitioned by path classification; direct file count from entries GROUP BY dir_id.",
            "classification": "Path-component heuristics + marker directories (Cargo.toml/package.json/...); project ecosystems inherit to descendants unless a more specific rule matches.",
            "topDirectories": "subtree totals from index_directory_aggregates; parent/child overlap possible in topDeep and topProjects (not a mutually exclusive ranking).",
            "topFiles": "unique file objects ordered by allocated_bytes (hardlinks counted once).",
        },
        "dirs": len(dirs),
        "directAllocatedTotalBytes": total_direct,
        "accounting": acct,
        "coverage": cat_rows,
        "top100": {
            "level1Directories": top_level1,
            "deepDirectories": top_deep,
            "files": top_files,
            "unclassifiedExclusive": unclass_top[:100],
            "unclassifiedRawDirectories": raw_unclassified,
            "projects": projects[:100],
            "projectCount": len(projects),
            "projectEcosystems": {eco: sum(1 for p in projects if p["ecosystem"] == eco) for eco in sorted({p["ecosystem"] for p in projects})},
        },
        "limitations": [
            "Index-only report: cleanup eligibility/protection and duplicate content groups are not computed here (see module results / global candidate view).",
            "Deep directory and project rankings include parent/child overlap; unclassifiedExclusive is mutually exclusive.",
            "Direct allocation partition uses naive per-entry allocation (hardlinks/clones may be counted at each path); authoritative deduplicated accounting is in accounting.",
        ],
    }

    # Optional independent reference comparison (no symlink follow).
    if args.reference_root and not args.skip_reference:
        ref_root = os.path.abspath(args.reference_root)
        ref = {}
        perm_denied = 0
        walk_errors = []
        other_volume_skipped = 0
        other_volume_samples = []
        system_volumes_skipped = []
        try:
            root_dev = os.lstat(ref_root).st_dev
        except OSError:
            root_dev = None

        def _on_walk_error(err):
            nonlocal perm_denied
            perm_denied += 1
            if len(walk_errors) < 50:
                walk_errors.append(str(getattr(err, "filename", "")))

        for base, dnames, fnames in os.walk(
            ref_root, topdown=True, onerror=_on_walk_error, followlinks=False
        ):
            keep_dirs = []
            for d in list(dnames):
                p = os.path.join(base, d)
                try:
                    st = os.lstat(p)
                except OSError:
                    perm_denied += 1
                    continue
                if stat.S_ISLNK(st.st_mode):
                    # Record the symlink as an entry but never descend into it.
                    ref[p] = (st.st_dev, st.st_ino, 0, 0, "symlink")
                elif p == "/System/Volumes":
                    # APFS firmlinks expose the same data volumes here under
                    # the root namespace; MuxLayer's scope does not cross
                    # into other mounted system volumes (index children of
                    # this directory are empty). Record the directory entry
                    # but do not descend.
                    ref[p] = (st.st_dev, st.st_ino, 0, 0, "dir")
                    system_volumes_skipped.append(p)
                elif root_dev is not None and st.st_dev != root_dev:
                    # Same volume-boundary rule as the index scope: do not
                    # cross into mounted/other volumes and never follow
                    # firmlinks into a second volume's tree.
                    other_volume_skipped += 1
                    if len(other_volume_samples) < 20:
                        other_volume_samples.append(p)
                else:
                    ref[p] = (st.st_dev, st.st_ino, 0, 0, "dir")
                    keep_dirs.append(d)
            dnames[:] = keep_dirs
            for f in fnames:
                p = os.path.join(base, f)
                try:
                    st = os.lstat(p)
                    if stat.S_ISLNK(st.st_mode):
                        ref[p] = (st.st_dev, st.st_ino, 0, 0, "symlink")
                    else:
                        ref[p] = (st.st_dev, st.st_ino, st.st_size, st.st_blocks * 512, "file")
                except OSError:
                    perm_denied += 1
        # Index entries -> path map (files/symlinks plus dirs).
        idx = {}
        for did, d in dirs.items():
            if did == root_dir_id: continue
            idx[paths[did]] = (None, None, 0, 0, "dir")
        for e_dir, e_name, e_kind, logical, alloc, alloc_known, ik, ihi, ilo in con.execute(
            """SELECT e.dir_id, e.name, e.kind, COALESCE(f.logical_bytes,0), COALESCE(f.allocated_bytes,0),
                      COALESCE(f.allocated_known,0), COALESCE(f.identity_known,0), COALESCE(f.identity_hi,0), COALESCE(f.identity_lo,0)
               FROM index_directory_entries e LEFT JOIN index_file_objects f ON f.id=e.file_object_id
               WHERE e.scope_id=? AND e.kind IN (0,2)""", (sid,)):
            p = paths.get(e_dir, root).rstrip("/") + "/" + decode_name(e_name)
            kind = "file" if e_kind == 0 else "symlink"
            idx[p] = ((ihi, ilo) if ik else None, None, logical, alloc, kind)
        ref_only = sorted(set(ref) - set(idx))
        mux_only = sorted(set(idx) - set(ref))
        same_id_diff_size, same_path_diff_id = [], []
        both = set(ref) & set(idx)
        for p in both:
            r = ref[p]; m = idx[p]
            if r[4] != m[4]:
                same_path_diff_id.append({"path": p, "referenceKind": r[4], "indexKind": m[4]})
                continue
            if r[4] == "dir": continue
            if m[0] is not None and (m[0][1] != r[1]):
                same_path_diff_id.append({"path": p, "referenceIno": r[1], "indexIdLo": m[0][1]})
            elif r[4] == "file" and r[2] != m[2]:
                same_id_diff_size.append({"path": p, "referenceSize": r[2], "indexSize": m[2]})
        report["referenceReconciliation"] = {
            "referenceRoot": ref_root,
            "referenceEntries": len(ref),
            "indexEntries": len(idx),
            "samePathSameObject": len(both) - len(same_path_diff_id),
            "referenceOnly": len(ref_only),
            "referenceOnlySamples": ref_only[:50],
            "muxlayerOnly": len(mux_only),
            "muxlayerOnlySamples": mux_only[:50],
            "samePathDifferentIdentityOrKind": len(same_path_diff_id),
            "samePathDifferentIdentitySamples": same_path_diff_id[:50],
            "sameIdentityDifferentSize": len(same_id_diff_size),
            "sameIdentityDifferentSizeSamples": same_id_diff_size[:50],
            "permissionDenied": perm_denied,
            "otherVolumeSkipped": other_volume_skipped,
            "otherVolumeSkippedSamples": other_volume_samples,
            "systemVolumesFirmlinkSkipped": system_volumes_skipped,
            "referenceWalkPermissionErrors": len(walk_errors),
            "referenceWalkErrorSamples": walk_errors[:10],
            "changedDuringScan": "not_measured(reference walk runs after index build)",
            "unexplained": len(ref_only) + len(mux_only) + len(same_path_diff_id) + len(same_id_diff_size),
        }

    report["elapsedMs"] = int((time.time() - started) * 1000)
    text = json.dumps(report, ensure_ascii=False, indent=2)
    if args.out:
        os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(text)
    else:
        print(text)

if __name__ == "__main__":
    main()
