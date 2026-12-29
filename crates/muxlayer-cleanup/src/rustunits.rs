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
    /// Top-level entries in deps/.fingerprint/build that were neither
    /// attributed to a verified unit nor otherwise accounted (including empty
    /// directories). Zero only when every entry has verified ownership.
    pub residual_entries: u64,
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

fn parse_fp_units(fp_dir: &Path, fp_snapshot: &TreeSnapshot) -> Vec<FpUnit> {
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
            if is_json {
                // A fingerprint JSON must be a real Cargo fingerprint document;
                // a truncated/crafted placeholder is not valid ownership evidence.
                let json_path = fp_dir.join(&name).join(sub);
                if !validate_fp_json(&json_path, c, !core.starts_with("dep-")) {
                    problem = Some(format!("指纹 JSON 内容无效 {sub}"));
                    break;
                }
            }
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

/// Word-at-a-time first-byte search. The SWAR zero-byte probe is used only
/// as a fast skip: when it fires we fall back to a byte scan from the same
/// index, so false positives never change the result.
fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    let mut i = 0usize;
    let repeated = (needle as u64).wrapping_mul(0x0101_0101_0101_0101);
    while i + 8 <= haystack.len() {
        let mut arr = [0u8; 8];
        arr.copy_from_slice(&haystack[i..i + 8]);
        let x = u64::from_le_bytes(arr) ^ repeated;
        let has_zero = x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080;
        if has_zero != 0 {
            break;
        }
        i += 8;
    }
    while i < haystack.len() {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.len() < needle.len() {
        return false;
    }
    let first = needle[0];
    let last_start = haystack.len() - needle.len();
    let mut start = 0usize;
    while start <= last_start {
        let Some(pos) = find_byte(&haystack[start..=last_start], first) else {
            return false;
        };
        let idx = start + pos;
        if &haystack[idx..idx + needle.len()] == needle {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn fill_buffer(file: &mut fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read;
    let mut filled = 0usize;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn lock_identity_matches_meta(entry: &TreeEntry, meta: &fs::Metadata) -> bool {
    meta.file_type().is_file()
        && meta.dev() == entry.dev
        && meta.ino() == entry.ino
        && meta.len() == entry.size
        && mtime_ns_of(meta) == entry.mtime_ns
}

fn stat_matches_entry(path: &Path, entry: &TreeEntry) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    lock_identity_matches_meta(entry, &meta)
}

/// Open `path`, verify the opened descriptor is the exact snapshotted inode,
/// read at most `max_read` bytes, and re-verify the path still references the
/// same inode/mtime/size afterwards.
fn read_verified_prefix(
    path: &Path,
    entry: &TreeEntry,
    max_read: usize,
) -> Option<(Vec<u8>, fs::File)> {
    use std::io::Read;
    if !stat_matches_entry(path, entry) {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !lock_identity_matches_meta(entry, &meta) {
        return None;
    }
    let want = usize::try_from(entry.size).ok()?.min(max_read);
    let mut buf = vec![0u8; want.max(1).min(max_read.max(1))];
    let mut filled = 0usize;
    while filled < want {
        match file.read(&mut buf[filled..want]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    buf.truncate(filled);
    if filled < want {
        return None;
    }
    if !stat_matches_entry(path, entry) {
        return None;
    }
    Some((buf, file))
}

fn validate_fp_json(path: &Path, entry: &TreeEntry, require_keys: bool) -> bool {
    use std::io::Read;
    if entry.size == 0 || entry.size > 4 * 1024 * 1024 || !stat_matches_entry(path, entry) {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if !lock_identity_matches_meta(entry, &meta) {
        return false;
    }
    let mut data = Vec::with_capacity(entry.size as usize);
    if file.read_to_end(&mut data).is_err() || data.len() as u64 != entry.size {
        return false;
    }
    if !stat_matches_entry(path, entry) {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&data) else {
        return false;
    };
    let Some(obj) = value.as_object() else {
        return false;
    };
    if !require_keys {
        return !obj.is_empty();
    }
    // Cargo fingerprint JSON documents (round-trip deps) carry these fields
    // across the verified Cargo 1.90/1.94/1.95/1.98 versions.
    obj.get("rustc")
        .map(|v| v.is_i64() || v.is_u64())
        .unwrap_or(false)
        && obj.get("features").map(|v| v.is_string()).unwrap_or(false)
        && obj
            .get("target")
            .map(|v| v.is_i64() || v.is_u64())
            .unwrap_or(false)
        && obj
            .get("profile")
            .map(|v| v.is_i64() || v.is_u64())
            .unwrap_or(false)
        && obj
            .get("path")
            .map(|v| v.is_i64() || v.is_u64())
            .unwrap_or(false)
}

fn macho_filetype(head: &[u8]) -> Option<u32> {
    if head.len() < 16 {
        return None;
    }
    let magic = [head[0], head[1], head[2], head[3]];
    match magic {
        [0xcf, 0xfa, 0xed, 0xfe] | [0xce, 0xfa, 0xed, 0xfe] => {
            Some(u32::from_le_bytes([head[12], head[13], head[14], head[15]]))
        }
        [0xfe, 0xed, 0xfa, 0xcf] | [0xfe, 0xed, 0xfa, 0xce] => {
            Some(u32::from_be_bytes([head[12], head[13], head[14], head[15]]))
        }
        _ => None,
    }
}

fn elf_etype(head: &[u8]) -> Option<u16> {
    if head.len() < 18 || head[0..4] != [0x7f, 0x45, 0x4c, 0x46] {
        return None;
    }
    if head[5] == 1 {
        Some(u16::from_le_bytes([head[16], head[17]]))
    } else if head[5] == 2 {
        Some(u16::from_be_bytes([head[16], head[17]]))
    } else {
        None
    }
}

/// Content-format check for hashed deps artifacts. Name+hash matching alone is
/// not sufficient: user files that reuse a valid Cargo artifact name (or a
/// hardlink to external data) must not be attributed.
fn artifact_content_matches(path: &Path, entry: &TreeEntry, suffix: &str) -> bool {
    if entry.kind != "file" {
        return false;
    }
    let max_read = if suffix == ".d" { 8192 } else { 64 };
    let Some((head, _file)) = read_verified_prefix(path, entry, max_read) else {
        return false;
    };
    match suffix {
        "" => macho_filetype(&head) == Some(2) || matches!(elf_etype(&head), Some(2 | 3)),
        ".dylib" | ".so" => {
            matches!(macho_filetype(&head), Some(6 | 8)) || elf_etype(&head) == Some(3)
        }
        ".rlib" | ".a" => head.starts_with(b"!<arch>\n") || head.starts_with(b"!<thin>\n"),
        ".rmeta" => head.len() >= 8 && head.starts_with(b"rust"),
        ".d" => {
            // Cargo dep-info: first line is `<absolute target path>: <sources>`.
            let first_line_end = head.iter().position(|&b| b == b'\n').unwrap_or(head.len());
            let first = &head[..first_line_end];
            !first.is_empty()
                && first[0] == b'/'
                && first.windows(2).any(|w| w == b": ")
                && head.windows(3).any(|w| w == b".rs")
        }
        _ => false,
    }
}

fn validate_cgu_object(
    path: &Path,
    entry: &TreeEntry,
    cgu: &str,
    workspace_root: &str,
    cancel: Option<&dyn Fn() -> bool>,
) -> bool {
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
    if entry.size == 0 {
        return false;
    }
    let ws = workspace_root.as_bytes();
    if ws.len() < 2 {
        return false;
    }
    let marker = format!("@/{cgu}");
    let mb = marker.as_bytes();
    if mb.is_empty() {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    // Re-check on the opened descriptor so a path swap between lstat/open cannot
    // feed bytes from a different file into validation.
    let Ok(fmeta) = file.metadata() else {
        return false;
    };
    if fmeta.dev() != entry.dev || fmeta.ino() != entry.ino || fmeta.len() != entry.size {
        return false;
    }
    // Bounded streaming scan: at most one chunk (+ pattern overlap) in memory.
    // The overlap preserves matches that straddle a chunk boundary.
    const CHUNK: usize = 256 * 1024;
    let overlap = mb.len().max(ws.len()).saturating_sub(1);
    let mut buf = vec![0u8; CHUNK + overlap];
    let mut carry = 0usize;
    let mut header_checked = false;
    let mut found_marker = false;
    let mut found_ws = false;
    let mut total_read = 0u64;
    let mut reached_eof = false;
    loop {
        if cancel.map(|f| f()).unwrap_or(false) {
            return false;
        }
        let n = match fill_buffer(&mut file, &mut buf[carry..]) {
            Ok(n) => n,
            Err(_) => return false,
        };
        if n == 0 {
            reached_eof = true;
            break;
        }
        total_read += n as u64;
        let filled = carry + n;
        let slice = &buf[..filled];
        if !header_checked {
            if !is_relocatable_object_header(slice) {
                return false;
            }
            header_checked = true;
        }
        if !found_marker && contains_subslice(slice, mb) {
            found_marker = true;
        }
        if !found_ws && contains_subslice(slice, ws) {
            found_ws = true;
        }
        if found_marker && found_ws {
            break;
        }
        let keep = overlap.min(filled);
        if keep > 0 {
            buf.copy_within(filled - keep..filled, 0);
        }
        carry = keep;
    }
    if !header_checked || !found_marker || !found_ws {
        return false;
    }
    if reached_eof && total_read != entry.size {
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

fn validate_dsym_subtree(
    root_dir: &Path,
    top_name: &str,
    descendants: &[&TreeEntry],
) -> Result<(), String> {
    let stem = top_name
        .strip_suffix(".dSYM")
        .ok_or_else(|| "目录名不是 .dSYM".to_string())?;
    let mut saw_contents = false;
    let mut saw_plist = false;
    let mut saw_resources = false;
    let mut saw_dwarf_dir = false;
    let mut saw_dwarf_file = false;
    let mut plist_entry: Option<&TreeEntry> = None;
    let mut dwarf_entry: Option<&TreeEntry> = None;
    let mut reloc_entries: Vec<&TreeEntry> = Vec::new();
    let dwarf_rel = format!("{top_name}/Contents/Resources/DWARF/{stem}");
    for e in descendants {
        let Some(sub) = e.rel_path.strip_prefix(top_name) else {
            return Err(format!("dSYM 条目路径异常 {}", e.rel_path));
        };
        let sub = sub.trim_start_matches('/');
        match (e.kind.as_str(), sub) {
            ("dir", "Contents") => saw_contents = true,
            ("file", "Contents/Info.plist") => {
                saw_plist = true;
                plist_entry = Some(e);
            }
            ("dir", "Contents/Resources") => saw_resources = true,
            ("dir", "Contents/Resources/DWARF") => saw_dwarf_dir = true,
            ("file", _) if e.rel_path == dwarf_rel => {
                saw_dwarf_file = true;
                dwarf_entry = Some(e);
            }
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
                reloc_entries.push(e);
            }
            (kind, p) => return Err(format!("dSYM 中出现未识别内容 {p}（{kind}）")),
        }
    }
    if !(saw_contents && saw_plist && saw_resources && saw_dwarf_dir && saw_dwarf_file) {
        return Err("dSYM 结构不完整".to_string());
    }
    let Some(plist) = plist_entry else {
        return Err("dSYM 缺少 Info.plist".to_string());
    };
    let Some((plist_head, _)) = read_verified_prefix(&root_dir.join(&plist.rel_path), plist, 64)
    else {
        return Err("dSYM Info.plist 无法读取或身份已变化".to_string());
    };
    let plist_trim: &[u8] = {
        let start = plist_head
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(plist_head.len());
        &plist_head[start..]
    };
    if !(plist_trim.starts_with(b"<?xml") || plist_trim.starts_with(b"bplist")) {
        return Err("dSYM Info.plist 内容不是 plist".to_string());
    }
    let Some(dwarf) = dwarf_entry else {
        return Err("dSYM 缺少 DWARF 文件".to_string());
    };
    let Some((dwarf_head, _)) = read_verified_prefix(&root_dir.join(&dwarf.rel_path), dwarf, 32)
    else {
        return Err("dSYM DWARF 文件无法读取或身份已变化".to_string());
    };
    if macho_filetype(&dwarf_head) != Some(10) {
        return Err("dSYM DWARF 文件不是 Mach-O dSYM 文件".to_string());
    }
    for reloc in reloc_entries {
        let Some((head, _)) = read_verified_prefix(&root_dir.join(&reloc.rel_path), reloc, 512)
        else {
            return Err("dSYM 重定位文件无法读取或身份已变化".to_string());
        };
        let text = String::from_utf8_lossy(&head);
        let trimmed = text.trim_start();
        if !trimmed.starts_with("---") || !trimmed.contains("triple") {
            return Err("dSYM 重定位文件内容无效".to_string());
        }
    }
    Ok(())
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
    let top_hash = top_name.rsplit_once('-').map(|(_, h)| h).unwrap_or("");
    for e in descendants {
        let Some(sub) = e.rel_path.strip_prefix(top_name) else {
            return Err(format!("构建目录条目路径异常 {}", e.rel_path));
        };
        let sub = sub.strip_prefix('/').unwrap_or(sub);
        if sub.is_empty() {
            return Err(format!("构建目录条目路径异常 {}", e.rel_path));
        }
        let (first, rest) = match sub.split_once('/') {
            Some((a, b)) => (a, Some(b)),
            None => (sub, None),
        };
        let allowed = match first {
            "out" => rest.is_some() || e.kind == "dir",
            "output" | "root-output" | "stderr" | "invoked.timestamp" | "build-script-build" => {
                rest.is_none() && e.kind == "file"
            }
            _ if top_hash.len() == 16
                && (first == format!("build_script_build-{top_hash}")
                    || first == format!("build_script_build-{top_hash}.d")) =>
            {
                rest.is_none() && e.kind == "file"
            }
            _ => false,
        };
        if !allowed {
            return Err(format!("构建目录中出现未知条目 {sub}"));
        }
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
        // Every `rel` comes from a TreeSnapshot built with O_NOFOLLOW walks, so
        // no path component is a symlink and lexical matching is equivalent.
        if let Some(r) = policy.is_protected_lexical(&p) {
            return Some(format!("命中保护规则：{r}"));
        }
        if policy.is_excluded(&p) {
            return Some("已被排除".to_string());
        }
        if let Some(r) = policy.candidate_block_reason_lexical(profile_dir, &p) {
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
    roots: Vec<(String, PathBuf, TreeSnapshot)>,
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
        Some(v) => parse_fp_units(v.dir, v.snapshot),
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
                if let Some(stem) = name.strip_suffix(".dSYM") {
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
                                if validate_dsym_subtree(view.dir, name, descendants).is_ok() {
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
                if policy.is_protected_lexical(&view.dir.join(name)).is_some() {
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
                        if artifact_content_matches(&view.dir.join(name), top, rest) {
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
                        } else {
                            let acct = account_subtree(view.snapshot, top, &[]);
                            residual.add_unknown(
                                "deps",
                                "内容校验未通过的文件",
                                acct.files,
                                acct.alloc,
                            );
                        }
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
            if probed
                && validate_cgu_object(&view.dir.join(&top.rel_path), top, &cgu, &ws_text, cancel)
            {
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
            if let Some((root, _dir, snapshot)) = roots.iter().find(|(k, _, _)| k == &e.root) {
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
                    let acct = account_subtree(snapshot, top_entry, &descendants);
                    residual.add_protected(
                        root_key_static(root),
                        &e.rel_path,
                        acct.files,
                        acct.alloc,
                    );
                } else {
                    residual.add_protected(
                        root_key_static(root),
                        &e.rel_path,
                        1,
                        e.blocks.saturating_mul(512),
                    );
                }
            } else {
                residual.add_protected("deps", &e.rel_path, 1, e.blocks.saturating_mul(512));
            }
        }
    }

    // Build-script units coupled to a blocked/failed build dir keep every
    // attributed entry as residual (atomic per coupled package).
    let blocked_build_units: Vec<usize> = fp_units
        .iter()
        .enumerate()
        .filter_map(|(idx, u)| {
            let is_build_unit =
                u.kinds.contains("build-script") || u.kinds.contains("run-build-script");
            if u.problem.is_none()
                && is_build_unit
                && blocked_build_packages.contains(&norm_ident(&u.base))
                && !accums[idx].entries.is_empty()
            {
                Some(idx)
            } else {
                None
            }
        })
        .collect();
    for idx in blocked_build_units {
        let entries = std::mem::take(&mut accums[idx].entries);
        accums[idx].alloc = 0;
        accums[idx].reclaim = 0;
        accums[idx].shared = 0;
        accums[idx].files = 0;
        accums[idx].newest = None;
        for e in entries {
            attributed.remove(&(root_key_static(&e.root), e.rel_path.clone()));
            if let Some((root, _dir, snapshot)) = roots.iter().find(|(k, _, _)| k == &e.root) {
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
                    let acct = account_subtree(snapshot, top_entry, &descendants);
                    residual.add_unknown(
                        root_key_static(root),
                        "耦合保护构建目录",
                        acct.files,
                        acct.alloc,
                    );
                } else {
                    residual.add_unknown(
                        root_key_static(root),
                        "耦合保护构建目录",
                        1,
                        e.blocks.saturating_mul(512),
                    );
                }
            } else {
                residual.add_unknown("deps", "耦合保护构建目录", 1, e.blocks.saturating_mul(512));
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

    // Count top-level entries that no unit owns (including empty dirs).
    let mut residual_entries = 0u64;
    for (key, _, snap) in &roots {
        if !matches!(key.as_str(), "deps" | ".fingerprint" | "build") {
            continue;
        }
        let root_key = root_key_static(key);
        for e in &snap.entries {
            if !e.rel_path.contains('/') && !attributed.contains(&(root_key, e.rel_path.clone())) {
                residual_entries += 1;
            }
        }
    }
    out.residual_entries = residual_entries;

    // ---- snapshot roots: `.fingerprint` is always part of the evidence
    // context (needed to re-verify ownership); other roots only when they
    // hold at least one verified entry.
    for (key, dir, snap) in roots {
        let has_entry = out
            .units
            .iter()
            .any(|u| u.entries.iter().any(|e| e.root == key));
        if has_entry || key == ".fingerprint" {
            out.roots.push(TreeTarget {
                path: display_path(&dir),
                snapshot: snap,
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
        sorted.sort_by_key(|(_, _, b)| std::cmp::Reverse(*b));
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
        roots,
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

    fn real_entry(root: &Path, rel: &str, kind: &str) -> TreeEntry {
        let path = root.join(rel);
        let meta = fs::symlink_metadata(&path).unwrap();
        TreeEntry {
            rel_path: rel.to_string(),
            kind: kind.to_string(),
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_ns: mtime_ns_of(&meta),
            nlink: meta.nlink(),
            blocks: meta.blocks(),
        }
    }

    #[test]
    fn dsym_subtree_validation_positive_and_negative() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let top = "libfoo-0123456789abcdef.dSYM";
        let stem = "libfoo-0123456789abcdef";
        let dwarf_rel = format!("{top}/Contents/Resources/DWARF/{stem}");
        let yml_rel = format!("{top}/Contents/Resources/Relocations/aarch64/{stem}.yml");
        for dir in [
            format!("{top}/Contents"),
            format!("{top}/Contents/Resources"),
            format!("{top}/Contents/Resources/DWARF"),
            format!("{top}/Contents/Resources/Relocations"),
            format!("{top}/Contents/Resources/Relocations/aarch64"),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(
            root.join(format!("{top}/Contents/Info.plist")),
            b"<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict/></plist>\n",
        )
        .unwrap();
        let mut dwarf = vec![0u8; 64];
        dwarf[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        dwarf[12..16].copy_from_slice(&10u32.to_le_bytes()); // MH_DSYM
        fs::write(root.join(&dwarf_rel), &dwarf).unwrap();
        fs::write(root.join(&yml_rel), b"---\ntriple: arm64\n").unwrap();

        let rels = [
            (format!("{top}/Contents"), "dir"),
            (format!("{top}/Contents/Info.plist"), "file"),
            (format!("{top}/Contents/Resources"), "dir"),
            (format!("{top}/Contents/Resources/DWARF"), "dir"),
            (dwarf_rel.clone(), "file"),
            (format!("{top}/Contents/Resources/Relocations"), "dir"),
            (
                format!("{top}/Contents/Resources/Relocations/aarch64"),
                "dir",
            ),
            (yml_rel.clone(), "file"),
        ];
        let ok: Vec<TreeEntry> = rels
            .iter()
            .map(|(rel, kind)| real_entry(&root, rel, kind))
            .collect();
        let refs: Vec<&TreeEntry> = ok.iter().collect();
        assert!(validate_dsym_subtree(&root, top, &refs).is_ok());

        // Wrong DWARF file type is rejected.
        let mut bad_dwarf = dwarf.clone();
        bad_dwarf[12..16].copy_from_slice(&2u32.to_le_bytes());
        fs::write(root.join(&dwarf_rel), &bad_dwarf).unwrap();
        let refs: Vec<TreeEntry> = rels
            .iter()
            .map(|(rel, kind)| real_entry(&root, rel, kind))
            .collect();
        let ok_refs: Vec<&TreeEntry> = refs.iter().collect();
        assert!(validate_dsym_subtree(&root, top, &ok_refs).is_err());
        // Restore valid DWARF; corrupt plist content.
        fs::write(root.join(&dwarf_rel), &dwarf).unwrap();
        fs::write(
            root.join(format!("{top}/Contents/Info.plist")),
            b"not a plist at all",
        )
        .unwrap();
        let refs: Vec<TreeEntry> = rels
            .iter()
            .map(|(rel, kind)| real_entry(&root, rel, kind))
            .collect();
        let ok_refs: Vec<&TreeEntry> = refs.iter().collect();
        assert!(validate_dsym_subtree(&root, top, &ok_refs).is_err());

        // Unsupported extra file inside a valid dSYM structure.
        let mut bad = ok.clone();
        bad.push(te(&format!("{top}/Contents/evil.txt"), "file"));
        let refs: Vec<&TreeEntry> = bad.iter().collect();
        assert!(validate_dsym_subtree(&root, top, &refs).is_err());
        // Symlink inside dSYM is rejected.
        let mut bad_link = ok.clone();
        bad_link.push(te(&format!("{top}/Contents/evil-link"), "symlink"));
        let refs: Vec<&TreeEntry> = bad_link.iter().collect();
        assert!(validate_dsym_subtree(&root, top, &refs).is_err());
        // Missing DWARF file is rejected.
        let partial: Vec<TreeEntry> = ok
            .iter()
            .filter(|e| !e.rel_path.contains("/DWARF/"))
            .cloned()
            .collect();
        let refs: Vec<&TreeEntry> = partial.iter().collect();
        assert!(validate_dsym_subtree(&root, top, &refs).is_err());
        // lib-prefixed dSYM stem maps to the bare target name.
        assert_eq!(raw_stem_strip_lib(top), Some("foo"));
        assert_eq!(raw_stem_strip_lib("foo-0123456789abcdef.dSYM"), None);
    }

    #[test]
    fn fingerprint_json_must_be_a_real_cargo_document() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let path = root.join("lib-foo.json");
        let valid = r#"{"rustc":1,"features":"[]","declared_features":"[]","target":2,"profile":3,"path":4,"deps":[],"local":[],"rustflags":[]}"#;
        fs::write(&path, valid).unwrap();
        let entry = real_entry(&root, "lib-foo.json", "file");
        assert!(validate_fp_json(&path, &entry, true));
        assert!(validate_fp_json(&path, &entry, false));
        fs::write(&path, r#"{"unrelated":true}"#).unwrap();
        let entry = real_entry(&root, "lib-foo.json", "file");
        assert!(!validate_fp_json(&path, &entry, true));
        assert!(validate_fp_json(&path, &entry, false));
        fs::write(&path, "{broken").unwrap();
        let entry = real_entry(&root, "lib-foo.json", "file");
        assert!(!validate_fp_json(&path, &entry, true));
        // Entry metadata mismatch (stale snapshot) fails even for valid JSON.
        let stale = real_entry(&root, "lib-foo.json", "file");
        assert!(!validate_fp_json(
            &path,
            &TreeEntry {
                size: stale.size + 1,
                ..stale
            },
            true
        ));
    }

    #[test]
    fn artifact_content_checks_reject_lookalike_user_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let make = |name: &str, bytes: &[u8]| -> (PathBuf, TreeEntry) {
            let p = root.join(name);
            fs::write(&p, bytes).unwrap();
            let e = real_entry(&root, name, "file");
            (p, e)
        };
        let mut macho_exec = vec![0u8; 32];
        macho_exec[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        macho_exec[12..16].copy_from_slice(&2u32.to_le_bytes());
        let (p, e) = make("exe", &macho_exec);
        assert!(artifact_content_matches(&p, &e, ""));
        let (p, e) = make("script", b"#!/bin/sh\necho hi\n");
        assert!(!artifact_content_matches(&p, &e, ""));
        let (p, e) = make("lib.rlib", b"!<arch>\n/ 0 0 0 0 0 0 0\n");
        assert!(artifact_content_matches(&p, &e, ".rlib"));
        let (p, e) = make("fake.rlib", b"user notes stored here");
        assert!(!artifact_content_matches(&p, &e, ".rlib"));
        let (p, e) = make("lib.rmeta", b"rust\0\0\0\n#rustc 1.95\0");
        assert!(artifact_content_matches(&p, &e, ".rmeta"));
        let (p, e) = make("fake.rmeta", b"user notes");
        assert!(!artifact_content_matches(&p, &e, ".rmeta"));
        let mut macho_dylib = vec![0u8; 32];
        macho_dylib[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        macho_dylib[12..16].copy_from_slice(&6u32.to_le_bytes());
        let (p, e) = make("lib.dylib", &macho_dylib);
        assert!(artifact_content_matches(&p, &e, ".dylib"));
        let (p, e) = make("dep.d", b"/abs/target/debug/deps/foo: src/lib.rs\n");
        assert!(artifact_content_matches(&p, &e, ".d"));
        let (p, e) = make("fake.d", b"user notes without colon");
        assert!(!artifact_content_matches(&p, &e, ".d"));
    }

    #[test]
    fn build_dir_rejects_unknown_top_level_entries() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let hash = "0123456789abcdef";
        let top = format!("pkg-{hash}");
        for dir in [
            format!("build/{top}/out/sub"),
            format!("build/{top}/out"),
            format!("build/{top}"),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let allowed = [
            (format!("build/{top}/out"), "dir"),
            (format!("build/{top}/out/sub"), "dir"),
            (format!("build/{top}/out/sub/blob.bin"), "file"),
            (format!("build/{top}/output"), "file"),
            (format!("build/{top}/root-output"), "file"),
            (format!("build/{top}/stderr"), "file"),
            (format!("build/{top}/invoked.timestamp"), "file"),
            (format!("build/{top}/build-script-build"), "file"),
            (format!("build/{top}/build_script_build-{hash}"), "file"),
            (format!("build/{top}/build_script_build-{hash}.d"), "file"),
        ];
        for (rel, kind) in &allowed {
            if *kind == "file" {
                fs::write(root.join(rel), b"x").unwrap();
            }
        }
        let build_root = root.join("build");
        let entries: Vec<TreeEntry> = allowed
            .iter()
            .map(|(rel, kind)| real_entry(&build_root, rel.strip_prefix("build/").unwrap(), kind))
            .collect();
        let refs: Vec<&TreeEntry> = entries.iter().collect();
        let res = validate_build_subtree(&build_root, &top, &refs);
        assert!(res.is_ok(), "unexpected error: {res:?}");
        fs::write(root.join(format!("build/{top}/user-note.txt")), b"user").unwrap();
        let mut with_user = entries.clone();
        with_user.push(real_entry(
            &build_root,
            &format!("{top}/user-note.txt"),
            "file",
        ));
        let refs: Vec<&TreeEntry> = with_user.iter().collect();
        assert!(validate_build_subtree(&build_root, &top, &refs).is_err());
    }

    #[test]
    fn streaming_cgu_validation_accepts_markers_split_across_chunks() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("crate.cgu.tag.rcgu.o");
        let mut data = Vec::new();
        // Mach-O 64 LE object header.
        data.extend_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        data.extend_from_slice(&[0u8; 8]);
        data.extend_from_slice(&1u32.to_le_bytes());
        // Pad so the marker starts one byte before the first chunk boundary.
        let chunk = 256 * 1024;
        data.resize(chunk - 1, 0u8);
        data.extend_from_slice(b"@/cgu12345");
        data.extend_from_slice(&vec![0u8; chunk]);
        data.extend_from_slice(b"/workspace/project\0");
        fs::write(&path, &data).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        let entry = TreeEntry {
            rel_path: "crate.cgu.tag.rcgu.o".to_string(),
            kind: "file".to_string(),
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_ns: mtime_ns_of(&meta),
            nlink: meta.nlink(),
            blocks: meta.blocks(),
        };
        assert!(validate_cgu_object(
            &path,
            &entry,
            "cgu12345",
            "/workspace/project",
            None
        ));
        // Missing workspace marker is rejected.
        assert!(!validate_cgu_object(
            &path,
            &entry,
            "cgu12345",
            "/other/workspace",
            None
        ));
        // Wrong header is rejected even when both strings exist.
        let mut bad = data.clone();
        bad[12..16].copy_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
        fs::write(&path, &bad).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        let entry = TreeEntry {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_ns: mtime_ns_of(&meta),
            nlink: meta.nlink(),
            blocks: meta.blocks(),
            kind: "file".to_string(),
            rel_path: "crate.cgu.tag.rcgu.o".to_string(),
        };
        assert!(!validate_cgu_object(
            &path,
            &entry,
            "cgu12345",
            "/workspace/project",
            None
        ));
        // Cancellation is observed.
        assert!(!validate_cgu_object(
            &path,
            &entry,
            "cgu12345",
            "/workspace/project",
            Some(&|| true)
        ));
    }

    #[test]
    fn lexical_within_rejects_parent_escape() {
        let root = Path::new("/tmp/x/build/pkg-0123456789abcdef");
        assert!(lexical_within(&root.join("out/sub/../a"), root));
        assert!(!lexical_within(&root.join("out/../../escape"), root));
    }
}
