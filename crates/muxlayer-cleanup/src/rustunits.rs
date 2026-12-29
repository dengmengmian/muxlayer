//! R2.2-B build-unit level Rust artifact ownership and cleanup model.
//!
//! A profile whose `deps`/`.fingerprint`/`build` directories contain files
//! that cannot be attributed to Cargo previously blocked the whole profile
//! bundle. This module narrows the cleanup scope to individual verified Cargo
//! build units:
//!
//! * a `.fingerprint/<package>-<16hex-or-metadata-hash>` unit directory with a
//!   recognized Cargo fingerprint layout (target marker files + JSON pairs);
//! * `deps` artifacts (`<target>-<hash>[.d|.rlib|.rmeta|.dylib|.so|.a]`,
//!   extension-less executables, `<target>-<hash>.dSYM` bundles, dot/legacy
//!   `.rcgu.o` objects) whose hash AND normalized target name match the
//!   verified fingerprint unit and whose content/format passes validation;
//! * `build/<package>-<hash>` build-script output directories whose hash
//!   matches a verified build-script fingerprint unit and whose symlinks stay
//!   inside the unit directory;
//! * loose incremental CGU objects `deps/<crate>.<cgu>.<tag>.rcgu.o` (emitted
//!   by cdylib/staticlib crate types) that are valid relocatable objects and
//!   carry the internal CGU path marker `@/<cgu>` plus the project's workspace
//!   root path inside their DWARF data (multi-signal provenance, not name-only).
//!
//! Everything else in those directories (unknown files, unhashed outputs,
//! escaping symlinks, special files, protected paths, unverifiable dSYM
//! bundles) is left untouched and reported as residual. Nothing here deletes
//! anything by itself: the verified entries are wrapped in an `AssetCandidate`
//! and go through the same plan/revalidation/executor pipeline.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::protection::ProtectionPolicy;
use crate::rustmod::{display_path, path_within_roots, stable_id};
use crate::tree::{tree_snapshot_cancellable, tree_snapshots_match, TreeEntry, TreeSnapshot};
use crate::types::{AssetCandidate, RustBuildUnit, TreeTarget, UnitArtifactEntry};

pub const KIND_RUST_BUILD_ARTIFACTS: &str = "rust_build_artifacts";

/// Profile sub-directories that build-unit cleanup may touch.
pub const UNIT_ROOT_KEYS: [&str; 3] = ["deps", ".fingerprint", "build"];

#[derive(Debug, Clone, Default)]
pub struct ProfileUnitBuild {
    pub units: Vec<RustBuildUnit>,
    pub roots: Vec<TreeTarget>,
    pub residual_unknown_bytes: u64,
    pub residual_unknown_files: u64,
    pub residual_protected_bytes: u64,
    pub residual_protected_files: u64,
    pub reasons: Vec<String>,
}

fn norm_ident(s: &str) -> String {
    s.replace('-', "_").to_ascii_lowercase()
}

fn valid_crate_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn root_key_static(root: &str) -> &'static str {
    match root {
        "deps" => "deps",
        ".fingerprint" => ".fingerprint",
        "build" => "build",
        "examples" => "examples",
        _ => "deps",
    }
}

fn raw_stem_strip_lib(stem: &str) -> Option<&str> {
    let stem = stem.strip_suffix(".dSYM").unwrap_or(stem);
    let (base, hash) = stem.rsplit_once('-')?;
    if !is_16hex_lower(hash) {
        return None;
    }
    base.strip_prefix("lib")
}

fn is_16hex_lower(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * KIB;
    const GIB: f64 = 1024.0 * MIB;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn mtime_ns_of(meta: &fs::Metadata) -> i64 {
    meta.mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec())
}

// ---------------------------------------------------------------------------
// Fingerprint unit parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FpUnit {
    dir_name: String,
    base: String,
    hash: String,
    targets: BTreeSet<String>,
    kinds: BTreeSet<String>,
    /// None = verified; Some(reason) = unverifiable unit (kept protected).
    problem: Option<String>,
}

enum FpKind {
    Lib,
    Bin,
    Test,
    Example,
    BuildScript,
    RunBuildScript,
    Output,
}

struct FpParsed {
    kind: FpKind,
    target: Option<String>,
}

impl FpKind {
    fn label(&self) -> &'static str {
        match self {
            FpKind::Lib => "lib",
            FpKind::Bin => "bin",
            FpKind::Test => "test",
            FpKind::Example => "example",
            FpKind::BuildScript => "build-script",
            FpKind::RunBuildScript => "run-build-script",
            FpKind::Output => "output",
        }
    }
    fn needs_json(&self) -> bool {
        !matches!(self, FpKind::Output)
    }
}

/// Parse a Cargo fingerprint marker filename (after stripping an optional
/// `dep-` prefix and `.json` suffix). Covers:
/// `lib-X`, `bin-X`, `example-X`, `test-X`, `test-lib-X`, `test-bin-X`,
/// `test-integration-test-X`, `build-script-*`, `run-build-script-*`,
/// `output-*`.
fn parse_fp_bare(bare: &str) -> Option<FpParsed> {
    if let Some(rest) = bare.strip_prefix("run-build-script-") {
        if rest.is_empty() || !valid_crate_ident(rest) {
            return None;
        }
        return Some(FpParsed {
            kind: FpKind::RunBuildScript,
            target: None,
        });
    }
    if let Some(rest) = bare.strip_prefix("build-script-") {
        if rest.is_empty() || !valid_crate_ident(rest) {
            return None;
        }
        return Some(FpParsed {
            kind: FpKind::BuildScript,
            target: None,
        });
    }
    if let Some(rest) = bare.strip_prefix("output-") {
        if rest.is_empty() {
            return None;
        }
        return Some(FpParsed {
            kind: FpKind::Output,
            target: None,
        });
    }
    let (kind, rest) = if let Some(r) = bare.strip_prefix("lib-") {
        (FpKind::Lib, r)
    } else if let Some(r) = bare.strip_prefix("bin-") {
        (FpKind::Bin, r)
    } else if let Some(r) = bare.strip_prefix("example-") {
        (FpKind::Example, r)
    } else if let Some(r) = bare.strip_prefix("test-") {
        (FpKind::Test, r)
    } else {
        return None;
    };
    let target = match kind {
        FpKind::Test => {
            if let Some(t) = rest.strip_prefix("integration-test-") {
                t
            } else if let Some(t) = rest.strip_prefix("lib-") {
                t
            } else if let Some(t) = rest.strip_prefix("bin-") {
                t
            } else if let Some(t) = rest.strip_prefix("example-") {
                t
            } else {
                rest
            }
        }
        _ => rest,
    };
    if !valid_crate_ident(target) {
        return None;
    }
    Some(FpParsed {
        kind,
        target: Some(norm_ident(target)),
    })
}

fn parse_fp_units(fp_snapshot: &TreeSnapshot) -> Vec<FpUnit> {
    let mut children: BTreeMap<&str, Vec<&TreeEntry>> = BTreeMap::new();
    let mut top: Vec<&TreeEntry> = Vec::new();
    for e in &fp_snapshot.entries {
        if let Some((head, _)) = e.rel_path.split_once('/') {
            children.entry(head).or_default().push(e);
        } else {
            top.push(e);
        }
    }
    let mut out: Vec<FpUnit> = Vec::new();
    for top_entry in top {
        let name = top_entry.rel_path.clone();
        let unverified = |reason: &str, base: &str, hash: &str| FpUnit {
            dir_name: name.clone(),
            base: base.to_string(),
            hash: hash.to_string(),
            targets: BTreeSet::new(),
            kinds: BTreeSet::new(),
            problem: Some(reason.to_string()),
        };
        if top_entry.kind != "dir" {
            out.push(unverified("不是目录", "", ""));
            continue;
        }
        let Some((base, hash)) = name.rsplit_once('-') else {
            out.push(unverified("名称不含哈希", "", ""));
            continue;
        };
        if !valid_crate_ident(base) || !is_16hex_lower(hash) {
            out.push(unverified("名称格式无法识别", "", ""));
            continue;
        }
        let base = base.to_string();
        let hash = hash.to_string();
        let subs = children.get(name.as_str()).cloned().unwrap_or_default();
        let mut targets: BTreeSet<String> = BTreeSet::new();
        let mut kinds: BTreeSet<String> = BTreeSet::new();
        let mut non_json: BTreeSet<String> = BTreeSet::new();
        let mut has_json: BTreeSet<String> = BTreeSet::new();
        let mut problem: Option<String> = None;
        let mut kind_results: BTreeMap<String, FpKind> = BTreeMap::new();
        for c in &subs {
            let Some((_, sub)) = c.rel_path.split_once('/') else {
                continue;
            };
            if sub.contains('/') || c.kind != "file" {
                problem = Some(format!("指纹单元包含非普通文件条目 {sub}"));
                break;
            }
            if sub == "invoked.timestamp" {
                continue;
            }
            let (core, is_json) = match sub.strip_suffix(".json") {
                Some(x) => (x, true),
                None => (sub, false),
            };
            let is_dep = core.starts_with("dep-");
            let bare = core.strip_prefix("dep-").unwrap_or(core);
            let Some(parsed) = parse_fp_bare(bare) else {
                problem = Some(format!("无法识别的指纹条目 {sub}"));
                break;
            };
            kinds.insert(parsed.kind.label().to_string());
            if let Some(t) = parsed.target {
                targets.insert(t);
            }
            if !is_dep {
                kind_results.insert(bare.to_string(), parsed.kind);
                if is_json {
                    has_json.insert(bare.to_string());
                } else {
                    non_json.insert(bare.to_string());
                }
            }
        }
        if problem.is_none() {
            if subs.is_empty() {
                problem = Some("空指纹目录".to_string());
            } else if non_json.is_empty() && has_json.is_empty() {
                problem = Some("没有可识别的指纹条目".to_string());
            } else {
                for bare in &non_json {
                    if let Some(kind) = kind_results.get(bare) {
                        if kind.needs_json() && !has_json.contains(bare) {
                            problem = Some(format!("指纹条目 {bare} 缺少 .json"));
                            break;
                        }
                    }
                }
                for bare in &has_json {
                    if !non_json.contains(bare) {
                        problem = Some(format!("指纹条目 {bare}.json 缺少对应标记文件"));
                        break;
                    }
                }
            }
        }
        if problem.is_none() {
            let has_target_kind = kinds.contains("lib")
                || kinds.contains("bin")
                || kinds.contains("test")
                || kinds.contains("example");
            if has_target_kind && targets.is_empty() {
                problem = Some("指纹单元缺少目标名称".to_string());
            } else if !has_target_kind
                && !kinds.contains("build-script")
                && !kinds.contains("run-build-script")
            {
                problem = Some("指纹单元没有可识别的 Cargo 目标".to_string());
            }
        }
        out.push(FpUnit {
            dir_name: name.clone(),
            base,
            hash,
            targets,
            kinds,
            problem,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// artifact name parsing
// ---------------------------------------------------------------------------

/// `<name>-<16hex>` prefix (+ optional `.ext` suffix). Returns (name, hash, rest).
fn split_hashed(name: &str) -> Option<(&str, &str, &str)> {
    let stem = match name.find('.') {
        Some(i) => &name[..i],
        None => name,
    };
    let (front, hash) = stem.rsplit_once('-')?;
    if !valid_crate_ident(front) || !is_16hex_lower(hash) {
        return None;
    }
    Some((front, hash, &name[stem.len()..]))
}

enum RcguName {
    Dot { krate: String, hash: String },
    Legacy { krate: String, hash: String },
    Active { krate: String, cgu: String },
}

fn parse_rcgu(name: &str) -> Option<RcguName> {
    let rest = name.strip_suffix(".rcgu.o")?;
    let parts: Vec<&str> = rest.split('.').collect();
    let lower_alnum = |s: &str, min: usize, max: usize, underscore: bool| {
        (min..=max).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || (underscore && b == b'_'))
    };
    match parts.len() {
        3 => {
            if let Some((front, hash)) = parts[0].rsplit_once('-') {
                if valid_crate_ident(front)
                    && is_16hex_lower(hash)
                    && lower_alnum(parts[1], 8, 64, false)
                    && lower_alnum(parts[2], 4, 16, false)
                {
                    return Some(RcguName::Dot {
                        krate: front.to_string(),
                        hash: hash.to_string(),
                    });
                }
            }
            if valid_crate_ident(parts[0])
                && parts[0]
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                && lower_alnum(parts[1], 8, 64, false)
                && lower_alnum(parts[2], 4, 16, false)
            {
                return Some(RcguName::Active {
                    krate: parts[0].to_string(),
                    cgu: parts[1].to_string(),
                });
            }
            None
        }
        4 => {
            let (front, hash) = parts[0].rsplit_once('-')?;
            if !valid_crate_ident(front) || !is_16hex_lower(hash) {
                return None;
            }
            let inner = parts[1];
            if !valid_crate_ident(inner) || norm_ident(front) != norm_ident(inner) {
                return None;
            }
            let cgu_hash = parts[2].strip_suffix("-cgu")?;
            if !lower_alnum(cgu_hash, 8, 64, false) {
                return None;
            }
            if parts[3].is_empty() || !parts[3].bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(RcguName::Legacy {
                krate: front.to_string(),
                hash: hash.to_string(),
            })
        }
        _ => None,
    }
}

const LIB_SUFFIXES: [&str; 5] = [".rlib", ".rmeta", ".dylib", ".so", ".a"];
const ALLOWED_DEPS_SUFFIXES: [&str; 7] = ["", ".d", ".rlib", ".rmeta", ".dylib", ".so", ".a"];

// ---------------------------------------------------------------------------
// object header / content validation
// ---------------------------------------------------------------------------

fn is_relocatable_object_header(head: &[u8]) -> bool {
    if head.len() >= 4 {
        let magic = [head[0], head[1], head[2], head[3]];
        match magic {
            // Mach-O 64 LE / 32 LE (filetype at offset 12, little endian)
            [0xcf, 0xfa, 0xed, 0xfe] | [0xce, 0xfa, 0xed, 0xfe] => {
                if head.len() < 16 {
                    return false;
                }
                let ft = u32::from_le_bytes([head[12], head[13], head[14], head[15]]);
                ft == 1 // MH_OBJECT
            }
            // Mach-O 64 BE / 32 BE
            [0xfe, 0xed, 0xfa, 0xcf] | [0xfe, 0xed, 0xfa, 0xce] => {
                if head.len() < 16 {
                    return false;
                }
                let ft = u32::from_be_bytes([head[12], head[13], head[14], head[15]]);
                ft == 1
            }
            // Fat universal binaries are not CGU objects.
            [0xca, 0xfe, 0xba, 0xbe] => false,
            [0x7f, 0x45, 0x4c, 0x46] => {
                if head.len() < 18 {
                    return false;
                }
                let le = head[5] == 1;
                let e_type = if le {
                    u16::from_le_bytes([head[16], head[17]])
                } else {
                    u16::from_be_bytes([head[16], head[17]])
                };
                e_type == 1 // ET_REL
            }
            [0x00, 0x61, 0x73, 0x6d] => true,
            _ => {
                if head.len() >= 2 {
                    matches!(
                        [head[0], head[1]],
                        [0x64, 0x86] | [0x64, 0xaa] | [0x4c, 0x01]
                    )
                } else {
                    false
                }
            }
        }
    } else {
        false
    }
}

fn validate_cgu_object(path: &Path, entry: &TreeEntry, cgu: &str, workspace_root: &str) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file()
        || meta.dev() != entry.dev
        || meta.ino() != entry.ino
        || meta.len() != entry.size
    {
        return false;
    }
    if entry.size == 0 || entry.size > 512 * 1024 * 1024 {
        return false;
    }
    let ws = workspace_root.as_bytes();
    if ws.len() < 2 {
        return false;
    }
    let Ok(data) = fs::read(path) else {
        return false;
    };
    if data.len() as u64 != entry.size || !is_relocatable_object_header(&data) {
        return false;
    }
    let marker = format!("@/{cgu}");
    let mb = marker.as_bytes();
    if !data.windows(mb.len()).any(|w| w == mb) {
        return false;
    }
    if !data.windows(ws.len()).any(|w| w == ws) {
        return false;
    }
    let Ok(meta2) = fs::symlink_metadata(path) else {
        return false;
    };
    meta2.file_type().is_file()
        && meta2.dev() == entry.dev
        && meta2.ino() == entry.ino
        && meta2.len() == entry.size
        && mtime_ns_of(&meta2) == entry.mtime_ns
}

fn is_valid_object_header(path: &Path, entry: &TreeEntry) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file()
        || meta.dev() != entry.dev
        || meta.ino() != entry.ino
        || meta.len() != entry.size
    {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    use std::io::Read;
    let mut head = [0u8; 32];
    let mut read = 0usize;
    while read < head.len() {
        match file.read(&mut head[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(_) => return false,
        }
    }
    is_relocatable_object_header(&head[..read])
}

// ---------------------------------------------------------------------------
// subtree validation helpers
// ---------------------------------------------------------------------------

fn validate_dsym_subtree(top_name: &str, descendants: &[&TreeEntry]) -> Result<(), String> {
    let stem = top_name
        .strip_suffix(".dSYM")
        .ok_or_else(|| "目录名不是 .dSYM".to_string())?;
    let mut saw_contents = false;
    let mut saw_plist = false;
    let mut saw_resources = false;
    let mut saw_dwarf_dir = false;
    let mut saw_dwarf_file = false;
    let dwarf_rel = format!("{top_name}/Contents/Resources/DWARF/{stem}");
    for e in descendants {
        let Some(sub) = e.rel_path.strip_prefix(top_name) else {
            return Err(format!("dSYM 条目路径异常 {}", e.rel_path));
        };
        let sub = sub.trim_start_matches('/');
        match (e.kind.as_str(), sub) {
            ("dir", "Contents") => saw_contents = true,
            ("file", "Contents/Info.plist") => saw_plist = true,
            ("dir", "Contents/Resources") => saw_resources = true,
            ("dir", "Contents/Resources/DWARF") => saw_dwarf_dir = true,
            ("file", _) if e.rel_path == dwarf_rel => saw_dwarf_file = true,
            ("dir", "Contents/Resources/Relocations") => {}
            ("dir", p)
                if p.starts_with("Contents/Resources/Relocations/")
                    && !p["Contents/Resources/Relocations/".len()..].contains('/')
                    && p.len() > "Contents/Resources/Relocations/".len() => {}
            ("file", p) if p.starts_with("Contents/Resources/Relocations/") => {
                let rest = &p["Contents/Resources/Relocations/".len()..];
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() != 2
                    || parts[0].is_empty()
                    || !parts[1].ends_with(".yml")
                    || parts[1].len() <= 4
                {
                    return Err(format!("无法识别的 dSYM 重定位文件 {p}"));
                }
            }
            (kind, p) => return Err(format!("dSYM 中出现未识别内容 {p}（{kind}）")),
        }
    }
    if saw_contents && saw_plist && saw_resources && saw_dwarf_dir && saw_dwarf_file {
        Ok(())
    } else {
        Err("dSYM 结构不完整".to_string())
    }
}

fn norm_path_components(path: &Path) -> Option<Vec<OsString>> {
    let mut out: Vec<OsString> = Vec::new();
    for c in path.components() {
        match c {
            Component::RootDir => out.clear(),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop()?;
            }
            Component::Normal(x) => out.push(x.to_os_string()),
            Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn lexical_within(child: &Path, root: &Path) -> bool {
    match (norm_path_components(child), norm_path_components(root)) {
        (Some(c), Some(r)) => c.len() >= r.len() && c[..r.len()] == r[..],
        _ => false,
    }
}

fn validate_build_subtree(
    root_dir: &Path,
    top_name: &str,
    descendants: &[&TreeEntry],
) -> Result<(), String> {
    let unit_root = root_dir.join(top_name);
    for e in descendants {
        match e.kind.as_str() {
            "file" | "dir" => {}
            "symlink" => {
                let link_path = root_dir.join(&e.rel_path);
                let target = fs::read_link(&link_path)
                    .map_err(|err| format!("无法读取符号链接 {}：{err}", e.rel_path))?;
                if target.is_absolute() {
                    return Err(format!("符号链接指向外部绝对路径 {}", e.rel_path));
                }
                let parent_rel = Path::new(&e.rel_path)
                    .parent()
                    .and_then(|p| p.strip_prefix(top_name).ok())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_default();
                let resolved = unit_root.join(&parent_rel).join(&target);
                if !lexical_within(&resolved, &unit_root) {
                    return Err(format!("符号链接越出构建单元目录 {}", e.rel_path));
                }
            }
            other => {
                return Err(format!(
                    "构建单元目录中出现特殊条目 {}（{other}）",
                    e.rel_path
                ))
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// ownership verification over exact snapshots
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Accum {
    entries: Vec<UnitArtifactEntry>,
    alloc: u64,
    reclaim: u64,
    shared: u64,
    files: u64,
    newest: Option<i64>,
}

struct EntryAccount {
    alloc: u64,
    reclaim: u64,
    shared: u64,
    files: u64,
    newest: Option<i64>,
}

fn account_subtree(
    snapshot: &TreeSnapshot,
    top: &TreeEntry,
    descendants: &[&TreeEntry],
) -> EntryAccount {
    let mut acc = EntryAccount {
        alloc: 0,
        reclaim: 0,
        shared: 0,
        files: 0,
        newest: None,
    };
    let mut add = |e: &TreeEntry| {
        let blocks = e.blocks.saturating_mul(512);
        if e.kind == "file" {
            acc.files += 1;
            acc.alloc = acc.alloc.saturating_add(blocks);
            if e.nlink <= 1 {
                acc.reclaim = acc.reclaim.saturating_add(blocks);
            } else {
                acc.shared = acc.shared.saturating_add(blocks);
            }
            let ms = e.mtime_ns.div_euclid(1_000_000);
            acc.newest = Some(acc.newest.map_or(ms, |n| n.max(ms)));
        } else if e.kind == "symlink" {
            acc.files += 1;
            acc.alloc = acc.alloc.saturating_add(blocks);
        }
    };
    add(top);
    if top.kind == "dir" {
        for d in descendants {
            add(d);
        }
    }
    let _ = snapshot;
    acc
}

fn entry_is_dir_selected(top: &TreeEntry) -> bool {
    top.kind == "dir"
}

fn policy_hit_for_entry(
    profile_dir: &Path,
    root_dir: &Path,
    top: &TreeEntry,
    descendants: &[&TreeEntry],
    policy: &ProtectionPolicy,
) -> Option<String> {
    let check = |rel: &str| -> Option<String> {
        let p = root_dir.join(rel);
        if let Some(r) = policy.is_protected(&p) {
            return Some(format!("命中保护规则：{r}"));
        }
        if policy.is_excluded(&p) {
            return Some("已被排除".to_string());
        }
        if let Some(r) = policy.candidate_block_reason(profile_dir, &p) {
            return Some(format!("命中保护规则：{r}"));
        }
        None
    };
    if let Some(hit) = check(&top.rel_path) {
        return Some(hit);
    }
    if entry_is_dir_selected(top) {
        for d in descendants {
            if let Some(hit) = check(&d.rel_path) {
                return Some(hit);
            }
        }
    }
    None
}

struct ResidualCollector {
    unknown_bytes: u64,
    unknown_files: u64,
    protected_bytes: u64,
    protected_files: u64,
    /// (root, label) -> (count, bytes)
    unknown_samples: BTreeMap<&'static str, Vec<(String, u64, u64)>>,
    protected_samples: BTreeMap<&'static str, Vec<(String, u64)>>,
}

impl ResidualCollector {
    fn new() -> Self {
        Self {
            unknown_bytes: 0,
            unknown_files: 0,
            protected_bytes: 0,
            protected_files: 0,
            unknown_samples: BTreeMap::new(),
            protected_samples: BTreeMap::new(),
        }
    }

    fn add_unknown(&mut self, root: &'static str, label: &str, files: u64, bytes: u64) {
        self.unknown_bytes = self.unknown_bytes.saturating_add(bytes);
        self.unknown_files = self.unknown_files.saturating_add(files);
        let list = self.unknown_samples.entry(root).or_default();
        if let Some(item) = list.iter_mut().find(|(l, _, _)| l == label) {
            item.1 = item.1.saturating_add(files);
            item.2 = item.2.saturating_add(bytes);
        } else if list.len() < 64 {
            list.push((label.to_string(), files, bytes));
        }
    }

    fn add_protected(&mut self, root: &'static str, label: &str, files: u64, bytes: u64) {
        self.protected_bytes = self.protected_bytes.saturating_add(bytes);
        self.protected_files = self.protected_files.saturating_add(files);
        let list = self.protected_samples.entry(root).or_default();
        if let Some(item) = list.iter_mut().find(|(l, _)| l == label) {
            item.1 = item.1.saturating_add(bytes);
        } else if list.len() < 64 {
            list.push((label.to_string(), bytes));
        }
    }
}

/// Core verification: given exact snapshots of the profile roots, derive the
/// verified build units and the residual (protected/unknown) accounting.
pub fn build_profile_units(
    profile_dir: &Path,
    roots: &[(String, PathBuf, TreeSnapshot)],
    workspace_root: &Path,
    policy: &ProtectionPolicy,
    cancel: Option<&dyn Fn() -> bool>,
    inc_inodes: Option<&HashSet<(u64, u64)>>,
) -> ProfileUnitBuild {
    let mut out = ProfileUnitBuild::default();
    let cancelled = || cancel.map(|f| f()).unwrap_or(false);

    let root_of = |key: &str| roots.iter().find(|(k, _, _)| k == key);

    // descendants per top-level entry, per root
    struct RootView<'a> {
        dir: &'a Path,
        snapshot: &'a TreeSnapshot,
        top: Vec<&'a TreeEntry>,
        children: HashMap<&'a str, Vec<&'a TreeEntry>>,
    }
    fn build_view<'a>(dir: &'a Path, snapshot: &'a TreeSnapshot) -> RootView<'a> {
        let mut top = Vec::new();
        let mut children: HashMap<&str, Vec<&TreeEntry>> = HashMap::new();
        for e in &snapshot.entries {
            if let Some((head, _)) = e.rel_path.split_once('/') {
                children.entry(head).or_default().push(e);
            } else {
                top.push(e);
            }
        }
        top.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        RootView {
            dir,
            snapshot,
            top,
            children,
        }
    }
    let deps_view = root_of("deps").map(|(_, d, s)| build_view(d, s));
    let fp_view = root_of(".fingerprint").map(|(_, d, s)| build_view(d, s));
    let build_view_opt = root_of("build").map(|(_, d, s)| build_view(d, s));

    if deps_view.is_none() && fp_view.is_none() && build_view_opt.is_none() {
        return out;
    }
    if cancelled() {
        return out;
    }

    // ---- parse fingerprint units ----
    let fp_units: Vec<FpUnit> = match &fp_view {
        Some(v) => parse_fp_units(v.snapshot),
        None => Vec::new(),
    };
    let mut hash_counts: HashMap<&str, usize> = HashMap::new();
    for u in &fp_units {
        if u.problem.is_none() {
            *hash_counts.entry(u.hash.as_str()).or_default() += 1;
        }
    }
    let mut by_hash: HashMap<&str, usize> = HashMap::new();
    for (idx, u) in fp_units.iter().enumerate() {
        if u.problem.is_none() && hash_counts.get(u.hash.as_str()) == Some(&1) {
            by_hash.insert(u.hash.as_str(), idx);
        }
    }
    let mut all_targets: HashSet<String> = HashSet::new();
    for u in &fp_units {
        if u.problem.is_none() {
            for t in &u.targets {
                all_targets.insert(t.clone());
            }
        }
    }
    // Units whose `.fingerprint` directory hits a protection/exclusion rule
    // are excluded atomically: protecting the fingerprint dir protects the
    // whole build unit (deps/build artifacts included).
    let mut unit_policy_blocked: HashSet<usize> = HashSet::new();
    if let Some(view) = &fp_view {
        for (idx, u) in fp_units.iter().enumerate() {
            if u.problem.is_some() {
                continue;
            }
            if let Some(top) = view
                .top
                .iter()
                .find(|e| e.rel_path == u.dir_name && e.kind == "dir")
            {
                let descendants: &[&TreeEntry] = view
                    .children
                    .get(top.rel_path.as_str())
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                if policy_hit_for_entry(profile_dir, view.dir, top, descendants, policy).is_some() {
                    unit_policy_blocked.insert(idx);
                }
            }
        }
    }
    let matching_unit = |hash: &str, crate_name: &str| -> Option<usize> {
        let &idx = by_hash.get(hash)?;
        let u = &fp_units[idx];
        if u.targets.contains(&norm_ident(crate_name)) {
            Some(idx)
        } else {
            None
        }
    };
    let find_unit = |hash: &str, crate_name: &str, blocked: &HashSet<usize>| -> Option<usize> {
        let idx = matching_unit(hash, crate_name)?;
        if blocked.contains(&idx) {
            None
        } else {
            Some(idx)
        }
    };

    let mut accums: Vec<Accum> = (0..fp_units.len()).map(|_| Accum::default()).collect();
    let mut attributed: HashSet<(&'static str, String)> = HashSet::new();
    let mut blocked_build_packages: HashSet<String> = HashSet::new();
    let mut residual = ResidualCollector::new();
    let mut rcgu_unverified: Vec<(String, &'static str, u64)> = Vec::new(); // name, root, bytes

    // helper closure to attribute one top-level entry of a root to unit idx
    // (accounting + policy check). Returns false when policy blocks.
    let attribute = |idx: usize,
                     root_key: &'static str,
                     view: &RootView<'_>,
                     top: &TreeEntry,
                     accums: &mut Vec<Accum>,
                     attributed: &mut HashSet<(&'static str, String)>,
                     residual: &mut ResidualCollector,
                     unit_policy_blocked: &mut HashSet<usize>|
     -> bool {
        let descendants: &[&TreeEntry] = view
            .children
            .get(top.rel_path.as_str())
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        if let Some(_hit) = policy_hit_for_entry(profile_dir, view.dir, top, descendants, policy) {
            let acct = account_subtree(view.snapshot, top, descendants);
            residual.add_protected(root_key, &top.rel_path, acct.files, acct.alloc);
            unit_policy_blocked.insert(idx);
            return false;
        }
        let acct = account_subtree(view.snapshot, top, descendants);
        let acc = &mut accums[idx];
        acc.entries.push(UnitArtifactEntry {
            root: root_key.to_string(),
            rel_path: top.rel_path.clone(),
            kind: top.kind.clone(),
            dev: top.dev,
            ino: top.ino,
            size: top.size,
            mtime_ns: top.mtime_ns,
            nlink: top.nlink,
            blocks: top.blocks,
        });
        acc.alloc = acc.alloc.saturating_add(acct.alloc);
        acc.reclaim = acc.reclaim.saturating_add(acct.reclaim);
        acc.shared = acc.shared.saturating_add(acct.shared);
        acc.files = acc.files.saturating_add(acct.files);
        acc.newest = match (acc.newest, acct.newest) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        attributed.insert((root_key, top.rel_path.clone()));
        true
    };

    // ---- deps ----
    if let Some(view) = &deps_view {
        // pre-scan active rcgu candidates (deferred to content validation)
        let mut active_tops: Vec<(usize, String, String)> = Vec::new(); // (top index, crate, cgu)
        for (ti, top) in view.top.iter().enumerate() {
            if cancelled() {
                return out;
            }
            let name = top.rel_path.as_str();
            if top.kind == "dir" {
                if name.ends_with(".dSYM") {
                    let stem = &name[..name.len() - 5];
                    if let Some((crate_name, hash, rest)) = split_hashed(stem) {
                        if rest.is_empty() {
                            if let Some(idx) = find_unit(hash, crate_name, &unit_policy_blocked)
                                .or_else(|| {
                                    raw_stem_strip_lib(stem)
                                        .and_then(|b| find_unit(hash, b, &unit_policy_blocked))
                                })
                            {
                                let descendants: &[&TreeEntry] =
                                    view.children.get(name).map(|v| v.as_slice()).unwrap_or(&[]);
                                if validate_dsym_subtree(name, descendants).is_ok() {
                                    if attribute(
                                        idx,
                                        "deps",
                                        view,
                                        top,
                                        &mut accums,
                                        &mut attributed,
                                        &mut residual,
                                        &mut unit_policy_blocked,
                                    ) {
                                        continue;
                                    }
                                    continue;
                                }
                                let acct = account_subtree(view.snapshot, top, descendants);
                                residual.add_unknown(
                                    "deps",
                                    &format!("dSYM:{crate_name}"),
                                    acct.files,
                                    acct.alloc,
                                );
                                continue;
                            }
                        }
                    }
                    let descendants: &[&TreeEntry] =
                        view.children.get(name).map(|v| v.as_slice()).unwrap_or(&[]);
                    let acct = account_subtree(view.snapshot, top, descendants);
                    residual.add_unknown("deps", "dSYM-无法归属", acct.files, acct.alloc);
                } else {
                    let descendants: &[&TreeEntry] =
                        view.children.get(name).map(|v| v.as_slice()).unwrap_or(&[]);
                    let acct = account_subtree(view.snapshot, top, descendants);
                    residual.add_unknown("deps", "子目录", acct.files, acct.alloc);
                }
                continue;
            }
            if top.kind != "file" {
                let acct = account_subtree(view.snapshot, top, &[]);
                // symlink / special file: policy-protected or unknown residual
                if policy.is_protected(&view.dir.join(name)).is_some() {
                    residual.add_protected("deps", "符号链接/特殊文件", acct.files, acct.alloc);
                } else {
                    residual.add_unknown("deps", "符号链接/特殊文件", acct.files, acct.alloc);
                }
                continue;
            }
            if name.ends_with(".rcgu.o") {
                match parse_rcgu(name) {
                    Some(RcguName::Active { krate, cgu }) => {
                        active_tops.push((ti, krate, cgu));
                        continue;
                    }
                    Some(RcguName::Dot { krate, hash }) => {
                        let unit = find_unit(&hash, &krate, &unit_policy_blocked);
                        let object_ok = unit.is_some()
                            && (inc_inodes
                                .map(|s| s.contains(&(top.dev, top.ino)))
                                .unwrap_or(false)
                                || is_valid_object_header(&view.dir.join(name), top));
                        if let (Some(idx), true) = (unit, object_ok) {
                            if !attribute(
                                idx,
                                "deps",
                                view,
                                top,
                                &mut accums,
                                &mut attributed,
                                &mut residual,
                                &mut unit_policy_blocked,
                            ) {
                                // policy-protected: already recorded
                            }
                            continue;
                        }
                        rcgu_unverified.push((name.to_string(), "deps", top.blocks * 512));
                        residual.add_unknown("deps", "未通过校验的增量对象", 1, top.blocks * 512);
                        continue;
                    }
                    Some(RcguName::Legacy { krate, hash }) => {
                        let unit = find_unit(&hash, &krate, &unit_policy_blocked);
                        let object_ok =
                            unit.is_some() && is_valid_object_header(&view.dir.join(name), top);
                        if let (Some(idx), true) = (unit, object_ok) {
                            attribute(
                                idx,
                                "deps",
                                view,
                                top,
                                &mut accums,
                                &mut attributed,
                                &mut residual,
                                &mut unit_policy_blocked,
                            );
                            continue;
                        }
                        rcgu_unverified.push((name.to_string(), "deps", top.blocks * 512));
                        residual.add_unknown("deps", "未通过校验的增量对象", 1, top.blocks * 512);
                        continue;
                    }
                    None => {
                        rcgu_unverified.push((name.to_string(), "deps", top.blocks * 512));
                        residual.add_unknown("deps", "未通过校验的增量对象", 1, top.blocks * 512);
                        continue;
                    }
                }
            }
            if let Some((raw_name, hash, rest)) = split_hashed(name) {
                if ALLOWED_DEPS_SUFFIXES.contains(&rest) {
                    let base = if LIB_SUFFIXES.contains(&rest) {
                        raw_name.strip_prefix("lib").unwrap_or(raw_name)
                    } else {
                        raw_name
                    };
                    if let Some(idx) = find_unit(hash, base, &unit_policy_blocked) {
                        attribute(
                            idx,
                            "deps",
                            view,
                            top,
                            &mut accums,
                            &mut attributed,
                            &mut residual,
                            &mut unit_policy_blocked,
                        );
                        continue;
                    }
                    let acct = account_subtree(view.snapshot, top, &[]);
                    if matching_unit(hash, base)
                        .map(|i| unit_policy_blocked.contains(&i))
                        .unwrap_or(false)
                    {
                        residual.add_protected(
                            "deps",
                            "所属构建单元命中保护规则",
                            acct.files,
                            acct.alloc,
                        );
                    } else {
                        residual.add_unknown(
                            "deps",
                            "哈希未匹配 .fingerprint",
                            acct.files,
                            acct.alloc,
                        );
                    }
                    continue;
                }
                let acct = account_subtree(view.snapshot, top, &[]);
                residual.add_unknown("deps", "未归属文件", acct.files, acct.alloc);
                continue;
            }
            // unhashed files (e.g. cdylib/staticlib final outputs) stay protected
            let acct = account_subtree(view.snapshot, top, &[]);
            if policy_hit_for_entry(profile_dir, view.dir, top, &[], policy).is_some() {
                residual.add_protected("deps", "未归属文件", acct.files, acct.alloc);
            } else {
                residual.add_unknown("deps", "未归属文件", acct.files, acct.alloc);
            }
        }

        // ---- loose incremental CGU objects (cdylib/staticlib) ----
        let ws_text = display_path(workspace_root);
        let mut loose_groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (ti, krate, cgu) in active_tops {
            if cancelled() {
                return out;
            }
            let top = view.top[ti];
            let probed = all_targets.contains(&norm_ident(&krate));
            if probed && validate_cgu_object(&view.dir.join(&top.rel_path), top, &cgu, &ws_text) {
                loose_groups.entry(krate).or_default().push(ti);
            } else {
                rcgu_unverified.push((top.rel_path.clone(), "deps", top.blocks * 512));
                residual.add_unknown("deps", "未通过校验的增量对象", 1, top.blocks * 512);
            }
        }
        for (krate, top_indices) in loose_groups {
            let mut entries: Vec<UnitArtifactEntry> = Vec::new();
            let mut alloc = 0u64;
            let mut reclaim = 0u64;
            let mut shared = 0u64;
            let mut files = 0u64;
            let mut newest: Option<i64> = None;
            let mut blocked = false;
            for ti in &top_indices {
                let top = view.top[*ti];
                if policy_hit_for_entry(profile_dir, view.dir, top, &[], policy).is_some() {
                    let acct = account_subtree(view.snapshot, top, &[]);
                    residual.add_protected("deps", "增量对象命中保护规则", acct.files, acct.alloc);
                    blocked = true;
                    continue;
                }
                let acct = account_subtree(view.snapshot, top, &[]);
                entries.push(UnitArtifactEntry {
                    root: "deps".to_string(),
                    rel_path: top.rel_path.clone(),
                    kind: top.kind.clone(),
                    dev: top.dev,
                    ino: top.ino,
                    size: top.size,
                    mtime_ns: top.mtime_ns,
                    nlink: top.nlink,
                    blocks: top.blocks,
                });
                alloc = alloc.saturating_add(acct.alloc);
                reclaim = reclaim.saturating_add(acct.reclaim);
                shared = shared.saturating_add(acct.shared);
                files = files.saturating_add(acct.files);
                newest = match (newest, acct.newest) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                attributed.insert(("deps", top.rel_path.clone()));
            }
            let _ = blocked;
            if entries.is_empty() {
                continue;
            }
            let id = stable_id(
                "ub",
                format!("{}|cgu|{}", display_path(profile_dir), krate).as_bytes(),
            );
            out.units.push(RustBuildUnit {
                id,
                hash: None,
                label: krate,
                kinds: vec!["incremental_object".to_string()],
                evidence_level: "OBJECT_CGU_MARKER".to_string(),
                entries,
                allocated_bytes: alloc,
                reclaimable_bytes: reclaim,
                shared_hardlink_bytes: shared,
                files,
                newest_mtime_ms: newest,
            });
        }
    }

    // ---- build-script output directories ----
    if let Some(view) = &build_view_opt {
        // Pre-pass: a package whose build-script directory fails structural or
        // policy validation keeps BOTH coupled build-script units (and their
        // `.fingerprint` dirs) protected, and the residual accounting includes
        // every kept directory.
        for top in &view.top {
            let name = top.rel_path.as_str();
            if top.kind != "dir" {
                continue;
            }
            let Some((pkg, hash, rest)) = split_hashed(name) else {
                continue;
            };
            if !rest.is_empty() {
                continue;
            }
            let Some(&idx) = by_hash.get(hash) else {
                continue;
            };
            let u = &fp_units[idx];
            let build_unit =
                u.kinds.contains("build-script") || u.kinds.contains("run-build-script");
            if !build_unit || norm_ident(pkg) != norm_ident(&u.base) {
                continue;
            }
            let descendants: &[&TreeEntry] =
                view.children.get(name).map(|v| v.as_slice()).unwrap_or(&[]);
            let bad_structure = validate_build_subtree(view.dir, name, descendants).is_err();
            let policy_hit =
                policy_hit_for_entry(profile_dir, view.dir, top, descendants, policy).is_some();
            if bad_structure || policy_hit {
                blocked_build_packages.insert(norm_ident(&u.base));
            }
        }
        for top in &view.top {
            if cancelled() {
                return out;
            }
            let name = top.rel_path.as_str();
            let descendants: &[&TreeEntry] =
                view.children.get(name).map(|v| v.as_slice()).unwrap_or(&[]);
            if top.kind != "dir" {
                let acct = account_subtree(view.snapshot, top, &[]);
                residual.add_unknown("build", "非目录条目", acct.files, acct.alloc);
                continue;
            }
            let matched = split_hashed(name).and_then(|(pkg, hash, rest)| {
                if !rest.is_empty() {
                    return None;
                }
                let &idx = by_hash.get(hash)?;
                let u = &fp_units[idx];
                let build_unit =
                    u.kinds.contains("build-script") || u.kinds.contains("run-build-script");
                if build_unit && norm_ident(pkg) == norm_ident(&u.base) {
                    Some(idx)
                } else {
                    None
                }
            });
            let Some(idx) = matched else {
                let acct = account_subtree(view.snapshot, top, descendants);
                residual.add_unknown("build", "无法归属的构建目录", acct.files, acct.alloc);
                continue;
            };
            let acct = account_subtree(view.snapshot, top, descendants);
            if blocked_build_packages.contains(&norm_ident(&fp_units[idx].base)) {
                let label = if policy_hit_for_entry(profile_dir, view.dir, top, descendants, policy)
                    .is_some()
                {
                    residual.add_protected(
                        "build",
                        "构建脚本输出命中保护规则",
                        acct.files,
                        acct.alloc,
                    );
                    continue;
                } else if validate_build_subtree(view.dir, name, descendants).is_err() {
                    "符号链接越界的构建目录"
                } else {
                    "耦合保护构建目录"
                };
                residual.add_unknown("build", label, acct.files, acct.alloc);
                continue;
            }
            if validate_build_subtree(view.dir, name, descendants).is_err() {
                residual.add_unknown("build", "符号链接越界的构建目录", acct.files, acct.alloc);
                blocked_build_packages.insert(norm_ident(&fp_units[idx].base));
                continue;
            }
            if !attribute(
                idx,
                "build",
                view,
                top,
                &mut accums,
                &mut attributed,
                &mut residual,
                &mut unit_policy_blocked,
            ) {
                blocked_build_packages.insert(norm_ident(&fp_units[idx].base));
            }
        }
    }

    // Convert any unit blocked mid-pass by a policy hit (e.g. one protected
    // deps artifact) into protected residual for ALL of its attributed entries
    // so cleanup is atomic per unit and residual accounting is complete.
    let dynamic_blocked: Vec<usize> = unit_policy_blocked
        .iter()
        .copied()
        .filter(|idx| !accums[*idx].entries.is_empty())
        .collect();
    for idx in dynamic_blocked {
        let entries = std::mem::take(&mut accums[idx].entries);
        accums[idx].alloc = 0;
        accums[idx].reclaim = 0;
        accums[idx].shared = 0;
        accums[idx].files = 0;
        accums[idx].newest = None;
        for e in entries {
            attributed.remove(&(root_key_static(&e.root), e.rel_path.clone()));
            if let Some((root, dir, snapshot)) = roots
                .iter()
                .find(|(k, _, _)| k == &e.root)
                .map(|r| (r.0.clone(), r.1.clone(), r.2.clone()))
            {
                let top_entry = snapshot
                    .entries
                    .iter()
                    .find(|te| te.rel_path == e.rel_path && !te.rel_path.contains('/'));
                let descendants: Vec<&TreeEntry> = snapshot
                    .entries
                    .iter()
                    .filter(|te| te.rel_path.starts_with(&format!("{}/", e.rel_path)))
                    .collect();
                if let Some(top_entry) = top_entry {
                    let acct = account_subtree(&snapshot, top_entry, &descendants);
                    residual.add_protected(
                        root_key_static(&root),
                        &e.rel_path,
                        acct.files,
                        acct.alloc,
                    );
                } else {
                    residual.add_protected(
                        root_key_static(&root),
                        &e.rel_path,
                        1,
                        e.blocks.saturating_mul(512),
                    );
                }
                let _ = dir;
            } else {
                residual.add_protected("deps", &e.rel_path, 1, e.blocks.saturating_mul(512));
            }
        }
    }

    // ---- finalize units: include verified fingerprint directory itself ----
    if let Some(view) = &fp_view {
        for (idx, u) in fp_units.iter().enumerate() {
            if u.problem.is_some() {
                continue;
            }
            if accums[idx].entries.is_empty() {
                continue;
            }
            // add the unit's .fingerprint directory entry
            if let Some(top) = view
                .top
                .iter()
                .find(|e| e.rel_path == u.dir_name && e.kind == "dir")
            {
                let descendants: &[&TreeEntry] = view
                    .children
                    .get(top.rel_path.as_str())
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                if policy_hit_for_entry(profile_dir, view.dir, top, descendants, policy).is_none() {
                    let kept: Vec<&TreeEntry> = descendants.to_vec();
                    let acct = account_subtree(view.snapshot, top, &kept);
                    let acc = &mut accums[idx];
                    acc.entries.push(UnitArtifactEntry {
                        root: ".fingerprint".to_string(),
                        rel_path: top.rel_path.clone(),
                        kind: top.kind.clone(),
                        dev: top.dev,
                        ino: top.ino,
                        size: top.size,
                        mtime_ns: top.mtime_ns,
                        nlink: top.nlink,
                        blocks: top.blocks,
                    });
                    acc.alloc = acc.alloc.saturating_add(acct.alloc);
                    acc.reclaim = acc.reclaim.saturating_add(acct.reclaim);
                    acc.shared = acc.shared.saturating_add(acct.shared);
                    acc.files = acc.files.saturating_add(acct.files);
                    acc.newest = match (acc.newest, acct.newest) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                    attributed.insert((".fingerprint", top.rel_path.clone()));
                }
            }
        }
    }

    // ---- residuals for .fingerprint (unverified / empty / artifact-less) ----
    if let Some(view) = &fp_view {
        for top in &view.top {
            if attributed.contains(&(".fingerprint", top.rel_path.clone())) {
                continue;
            }
            let descendants: &[&TreeEntry] = view
                .children
                .get(top.rel_path.as_str())
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let acct = account_subtree(view.snapshot, top, descendants);
            if policy_hit_for_entry(profile_dir, view.dir, top, descendants, policy).is_some() {
                residual.add_protected(
                    ".fingerprint",
                    "指纹目录命中保护规则",
                    acct.files,
                    acct.alloc,
                );
            } else {
                residual.add_unknown(".fingerprint", "无法确认的指纹目录", acct.files, acct.alloc);
            }
        }
    }
    if let Some(view) = &deps_view {
        for top in &view.top {
            if attributed.contains(&("deps", top.rel_path.clone())) {
                continue;
            }
            // already counted during the main deps loop except loose groups
            // blocked by policy; skip double counting by checking residual
            // bookkeeping only for entries that were not recorded. The main
            // loop recorded every non-attributed top entry; nothing to add.
            let _ = top;
            let _ = view;
        }
    }
    if let Some(view) = &build_view_opt {
        for top in &view.top {
            if attributed.contains(&("build", top.rel_path.clone())) {
                continue;
            }
        }
    }
    let _ = &rcgu_unverified;

    // ---- assemble units from accums ----
    for (idx, u) in fp_units.iter().enumerate() {
        if u.problem.is_some() {
            continue;
        }
        let is_build_unit =
            u.kinds.contains("build-script") || u.kinds.contains("run-build-script");
        if is_build_unit && blocked_build_packages.contains(&norm_ident(&u.base)) {
            // Coupled build-script pair: keep the whole package protected.
            accums[idx].entries.clear();
            continue;
        }
        let acc = &mut accums[idx];
        if acc.entries.is_empty() {
            continue;
        }
        acc.entries.sort_by(|a, b| {
            a.root
                .cmp(&b.root)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        let id = stable_id(
            "ub",
            format!("{}|{}", display_path(profile_dir), u.dir_name).as_bytes(),
        );
        let args = std::mem::take(&mut acc.entries);
        out.units.push(RustBuildUnit {
            id,
            hash: Some(u.hash.clone()),
            label: u.base.clone(),
            kinds: u.kinds.iter().cloned().collect(),
            evidence_level: "FINGERPRINT_UNIT".to_string(),
            entries: args,
            allocated_bytes: acc.alloc,
            reclaimable_bytes: acc.reclaim,
            shared_hardlink_bytes: acc.shared,
            files: acc.files,
            newest_mtime_ms: acc.newest,
        });
    }
    out.units.sort_by(|a, b| {
        a.label
            .cmp(&b.label)
            .then_with(|| a.hash.cmp(&b.hash))
            .then_with(|| a.id.cmp(&b.id))
    });

    if out.units.is_empty() {
        return out;
    }

    // ---- snapshot roots: `.fingerprint` is always part of the evidence
    // context (needed to re-verify ownership); other roots only when they
    // hold at least one verified entry.
    for (key, dir, snap) in roots {
        let has_entry = out
            .units
            .iter()
            .any(|u| u.entries.iter().any(|e| e.root == *key));
        if has_entry || key == ".fingerprint" {
            out.roots.push(TreeTarget {
                path: display_path(dir),
                snapshot: snap.clone(),
            });
        }
    }

    // ---- residual summary reasons ----
    let mut reason_lines: Vec<String> = Vec::new();
    reason_lines.push(format!(
        "已验证 {} 个 Cargo 构建单元（{} 个文件，{}，可按单元清理；未归属内容保持不动）",
        out.units.len(),
        out.units.iter().map(|u| u.files).sum::<u64>(),
        human_bytes(out.units.iter().map(|u| u.reclaimable_bytes).sum::<u64>()),
    ));
    for (root, items) in &residual.unknown_samples {
        let files: u64 = items.iter().map(|(_, f, _)| *f).sum();
        let bytes: u64 = items.iter().map(|(_, _, b)| *b).sum();
        if files == 0 && bytes == 0 {
            continue;
        }
        let mut sorted = items.clone();
        sorted.sort_by(|a, b| b.2.cmp(&a.2));
        let samples: Vec<String> = sorted
            .iter()
            .take(3)
            .map(|(label, _, _)| {
                let mut l = label.clone();
                if l.chars().count() > 48 {
                    l = l.chars().take(48).collect::<String>() + "…";
                }
                l
            })
            .collect();
        let sample_text = if samples.is_empty() {
            String::new()
        } else {
            format!("：{}", samples.join("、"))
        };
        reason_lines.push(format!(
            "{} 中保留未归属内容 {} 个（{}）{}",
            root,
            files,
            human_bytes(bytes),
            sample_text
        ));
    }
    if residual.protected_bytes > 0 || residual.protected_files > 0 {
        reason_lines.push(format!(
            "保留受保护内容 {} 个（{}）",
            residual.protected_files,
            human_bytes(residual.protected_bytes)
        ));
    }
    out.reasons = reason_lines;
    out.residual_unknown_bytes = residual.unknown_bytes;
    out.residual_unknown_files = residual.unknown_files;
    out.residual_protected_bytes = residual.protected_bytes;
    out.residual_protected_files = residual.protected_files;
    out
}

/// Re-verify a `rust_build_artifacts` candidate against live state and return
/// a possibly narrowed candidate (only planned units that still fully verify).
/// Any change in the snapshotted root directories blocks cleanup
/// (`DIR_CHANGED`) because the planned entries are a fixed subset.
pub fn revalidate_unit_artifact_candidate(
    candidate: &AssetCandidate,
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<AssetCandidate, (String, String)> {
    if candidate.kind != KIND_RUST_BUILD_ARTIFACTS {
        return Err(("PROTECTED".to_string(), "资产类型不匹配".to_string()));
    }
    if candidate.units.is_empty() || candidate.unit_roots.is_empty() {
        return Err((
            "DIR_CHANGED".to_string(),
            "缺少已验证构建单元证据".to_string(),
        ));
    }
    let profile_dir = Path::new(&candidate.path);
    if !path_within_roots(profile_dir, authorized_roots) {
        return Err((
            "PATH_NOT_ALLOWED".to_string(),
            "Profile 目录不在授权范围".to_string(),
        ));
    }
    let mut roots: Vec<(String, PathBuf, TreeSnapshot)> = Vec::new();
    for target in &candidate.unit_roots {
        let root_path = PathBuf::from(&target.path);
        let key = root_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if !UNIT_ROOT_KEYS.contains(&key.as_str()) {
            return Err((
                "PATH_NOT_ALLOWED".to_string(),
                "构建产物根目录类型异常".to_string(),
            ));
        }
        if display_path(&profile_dir.join(&key)) != target.path {
            return Err((
                "DIR_CHANGED".to_string(),
                "构建产物根目录路径异常".to_string(),
            ));
        }
        if !path_within_roots(&root_path, authorized_roots) {
            return Err((
                "PATH_NOT_ALLOWED".to_string(),
                "构建产物目录不在授权范围".to_string(),
            ));
        }
        if cancel.map(|f| f()).unwrap_or(false) {
            return Err(("DIR_CHANGED".to_string(), "已取消".to_string()));
        }
        let live = tree_snapshot_cancellable(&root_path, cancel).map_err(|e| {
            (
                "DIR_CHANGED".to_string(),
                format!("无法复核构建产物目录：{}", e.message),
            )
        })?;
        if !tree_snapshots_match(&live, &target.snapshot) {
            return Err((
                "DIR_CHANGED".to_string(),
                "构建产物目录内容已变化，需要重新扫描".to_string(),
            ));
        }
        roots.push((key, root_path, target.snapshot.clone()));
    }
    let workspace = candidate.workspace_root.clone().unwrap_or_default();
    if workspace.is_empty() {
        return Err(("DIR_CHANGED".to_string(), "缺少工作区证据".to_string()));
    }
    let fresh = build_profile_units(
        profile_dir,
        &roots,
        Path::new(&workspace),
        policy,
        cancel,
        None,
    );
    let fresh_by_id: HashMap<&str, &RustBuildUnit> =
        fresh.units.iter().map(|u| (u.id.as_str(), u)).collect();
    let mut kept: Vec<RustBuildUnit> = Vec::new();
    for planned in &candidate.units {
        if let Some(live) = fresh_by_id.get(planned.id.as_str()) {
            if live.entries == planned.entries
                && live.kinds == planned.kinds
                && live.hash == planned.hash
                && live.evidence_level == planned.evidence_level
            {
                kept.push(planned.clone());
            }
        }
    }
    if kept.is_empty() {
        return Err((
            "DIR_CHANGED".to_string(),
            "所选构建单元已变化或无法再次确认，请重新扫描".to_string(),
        ));
    }
    let mut pruned = candidate.clone();
    pruned.allocated_bytes = kept
        .iter()
        .map(|u| u.allocated_bytes)
        .fold(0u64, |a, b| a.saturating_add(b));
    pruned.reclaimable_bytes = kept
        .iter()
        .map(|u| u.reclaimable_bytes)
        .fold(0u64, |a, b| a.saturating_add(b));
    pruned.shared_hardlink_bytes = kept
        .iter()
        .map(|u| u.shared_hardlink_bytes)
        .fold(0u64, |a, b| a.saturating_add(b));
    pruned.files = kept
        .iter()
        .map(|u| u.files)
        .fold(0u64, |a, b| a.saturating_add(b));
    pruned.newest_mtime_ms = kept.iter().filter_map(|u| u.newest_mtime_ms).max();
    pruned.units = kept;
    pruned.residual_unknown_bytes = fresh.residual_unknown_bytes;
    pruned.residual_unknown_files = fresh.residual_unknown_files;
    pruned.residual_protected_bytes = fresh.residual_protected_bytes;
    pruned.residual_protected_files = fresh.residual_protected_files;
    Ok(pruned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fp_name_parser_handles_cargo_target_kinds() {
        let p = parse_fp_bare("lib-leveler_core").unwrap();
        assert_eq!(p.target.as_deref(), Some("leveler_core"));
        let p = parse_fp_bare("bin-leveler").unwrap();
        assert_eq!(p.target.as_deref(), Some("leveler"));
        let p = parse_fp_bare("test-integration-test-mcp_management").unwrap();
        assert_eq!(p.target.as_deref(), Some("mcp_management"));
        let p = parse_fp_bare("test-lib-leveler_app").unwrap();
        assert_eq!(p.target.as_deref(), Some("leveler_app"));
        let p = parse_fp_bare("test-bin-demo").unwrap();
        assert_eq!(p.target.as_deref(), Some("demo"));
        let p = parse_fp_bare("run-build-script-build-script-main").unwrap();
        assert!(p.target.is_none());
        let p = parse_fp_bare("build-script-build-script-build").unwrap();
        assert!(p.target.is_none());
        assert!(parse_fp_bare("unknown-xyz").is_none());
    }

    #[test]
    fn rcgu_name_parser_classifies_formats() {
        match parse_rcgu("agentgate_lib-2eb9677839ed9c27.01yjg712htdnw3wxo2cwet17m.1majs67.rcgu.o")
        {
            Some(RcguName::Dot { krate, hash }) => {
                assert_eq!(krate, "agentgate_lib");
                assert_eq!(hash, "2eb9677839ed9c27");
            }
            _ => panic!("dot rcgu must parse"),
        }
        match parse_rcgu("agentgate_lib.00mfbn7jke8epu6ru0fdey7p6.0f4xxjo.rcgu.o") {
            Some(RcguName::Active { krate, cgu }) => {
                assert_eq!(krate, "agentgate_lib");
                assert_eq!(cgu, "00mfbn7jke8epu6ru0fdey7p6");
            }
            _ => panic!("active rcgu must parse"),
        }
        assert!(parse_rcgu("foo-bar-baz.rcgu.o").is_none());
        assert!(parse_rcgu("user-object.o").is_none());
    }

    #[test]
    fn hashed_split_handles_lib_suffixes_and_rejects_bad_hash() {
        let (name, hash, rest) = split_hashed("libleveler_core-056795b153a746f4.rmeta").unwrap();
        assert_eq!(name, "libleveler_core");
        assert_eq!(hash, "056795b153a746f4");
        assert_eq!(rest, ".rmeta");
        assert!(split_hashed("leveler_core-056795b153a746f4.d").is_some());
        assert!(split_hashed("shapes-bbbbbbbbbbbbbbbb.rlib").is_some());
        assert!(split_hashed("my-candidate").is_none());
        assert!(split_hashed("libcua_driver_sdk.rlib").is_none());
        assert!(split_hashed("foo-ABCDEF0123456789.d").is_none());
    }

    #[test]
    fn relocatable_header_requires_mh_object_elf_rel() {
        // Mach-O 64 LE MH_OBJECT
        let mut m = [0u8; 32];
        m[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        m[12..16].copy_from_slice(&1u32.to_le_bytes());
        assert!(is_relocatable_object_header(&m));
        // Mach-O executable (filetype 2) is rejected
        m[12..16].copy_from_slice(&2u32.to_le_bytes());
        assert!(!is_relocatable_object_header(&m));
        // ELF ET_REL
        let mut e = [0u8; 32];
        e[..4].copy_from_slice(&[0x7f, 0x45, 0x4c, 0x46]);
        e[5] = 1;
        e[16..18].copy_from_slice(&1u16.to_le_bytes());
        assert!(is_relocatable_object_header(&e));
        e[16..18].copy_from_slice(&2u16.to_le_bytes());
        assert!(!is_relocatable_object_header(&e));
    }

    fn te(rel: &str, kind: &str) -> TreeEntry {
        TreeEntry {
            rel_path: rel.to_string(),
            kind: kind.to_string(),
            dev: 1,
            ino: 1,
            size: 1,
            mtime_ns: 1,
            nlink: 1,
            blocks: 1,
        }
    }

    #[test]
    fn dsym_subtree_validation_positive_and_negative() {
        let top = "libfoo-0123456789abcdef.dSYM";
        let stem = "libfoo-0123456789abcdef";
        let ok: Vec<TreeEntry> = vec![
            te(&format!("{top}/Contents"), "dir"),
            te(&format!("{top}/Contents/Info.plist"), "file"),
            te(&format!("{top}/Contents/Resources"), "dir"),
            te(&format!("{top}/Contents/Resources/DWARF"), "dir"),
            te(&format!("{top}/Contents/Resources/DWARF/{stem}"), "file"),
            te(&format!("{top}/Contents/Resources/Relocations"), "dir"),
            te(
                &format!("{top}/Contents/Resources/Relocations/aarch64"),
                "dir",
            ),
            te(
                &format!("{top}/Contents/Resources/Relocations/aarch64/{stem}.yml"),
                "file",
            ),
        ];
        let refs: Vec<&TreeEntry> = ok.iter().collect();
        assert!(validate_dsym_subtree(top, &refs).is_ok());
        // symlink inside dSYM is rejected
        let mut bad = ok.clone();
        bad.push(te(&format!("{top}/Contents/evil-link"), "symlink"));
        let refs: Vec<&TreeEntry> = bad.iter().collect();
        assert!(validate_dsym_subtree(top, &refs).is_err());
        // unknown file is rejected
        let mut bad2 = ok.clone();
        bad2.push(te(&format!("{top}/Contents/Resources/user.txt"), "file"));
        let refs: Vec<&TreeEntry> = bad2.iter().collect();
        assert!(validate_dsym_subtree(top, &refs).is_err());
        // missing DWARF file is rejected
        let partial: Vec<TreeEntry> = ok
            .iter()
            .filter(|e| !e.rel_path.contains("/DWARF/"))
            .cloned()
            .collect();
        let refs: Vec<&TreeEntry> = partial.iter().collect();
        assert!(validate_dsym_subtree(top, &refs).is_err());
        // lib-prefixed dSYM stem maps to the bare target name
        assert_eq!(raw_stem_strip_lib(top), Some("foo"));
        assert_eq!(raw_stem_strip_lib("foo-0123456789abcdef.dSYM"), None);
    }

    #[test]
    fn lexical_within_rejects_parent_escape() {
        let root = Path::new("/tmp/x/build/pkg-0123456789abcdef");
        assert!(lexical_within(&root.join("out/sub/../a"), root));
        assert!(!lexical_within(&root.join("out/../../escape"), root));
    }
}
