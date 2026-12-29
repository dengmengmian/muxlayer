//! R7 — unified scan scope resolution and read-only volume discovery.
//!
//! A [`ScanScope`] is the single product-level scope model shared by disk
//! analysis, large-file discovery and duplicate-file discovery. The backend
//! resolves it to concrete filesystem roots, validates every custom path,
//! deduplicates overlapping directories, validates selected volumes and
//! applies exclusions. The frontend never supplies raw roots as an
//! authorization source: callers always pass a `ScanScope` (or the legacy
//! explicit roots, which are folded into `Directories`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::disk::{disk_volumes, volume_info, VolumeInfo};
use crate::fs_safety::normalize_absolute;
use crate::util::fnv1a_hex;

/// Maximum number of custom/selected roots in one scope.
pub const MAX_SCOPE_ROOTS: usize = 20;
/// Maximum number of exclusion entries.
pub const MAX_EXCLUSIONS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ScanScopeKind {
    #[default]
    EntireMac,
    Home,
    Volumes,
    Directories,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanScope {
    #[serde(default)]
    pub kind: ScanScopeKind,
    /// Volume identifiers (id, mount point, or path) for `Volumes`.
    #[serde(default)]
    pub volumes: Vec<String>,
    /// Absolute directory paths for `Directories`.
    #[serde(default)]
    pub directories: Vec<String>,
    /// User exclusions (files or directories) applied on top of protection
    /// rules with kind `exclude`.
    #[serde(default)]
    pub exclusions: Vec<String>,
}

impl Default for ScanScope {
    fn default() -> Self {
        Self {
            kind: ScanScopeKind::EntireMac,
            volumes: Vec::new(),
            directories: Vec::new(),
            exclusions: Vec::new(),
        }
    }
}

impl ScanScope {
    pub fn entire_mac() -> Self {
        Self::default()
    }

    pub fn home() -> Self {
        Self {
            kind: ScanScopeKind::Home,
            ..Self::default()
        }
    }

    pub fn directories(dirs: Vec<String>) -> Self {
        Self {
            kind: ScanScopeKind::Directories,
            directories: dirs,
            ..Self::default()
        }
    }

    pub fn volumes(vols: Vec<String>) -> Self {
        Self {
            kind: ScanScopeKind::Volumes,
            volumes: vols,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeView {
    pub id: String,
    pub name: String,
    pub mount_point: String,
    /// Root path to scan when this volume is selected.
    pub path: String,
    pub device: Option<String>,
    pub fs_type: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub read_only: bool,
    pub local: bool,
    pub network: bool,
    pub internal: bool,
    pub external: bool,
    pub system: bool,
    pub data: bool,
    pub virtual_fs: bool,
    pub time_machine: bool,
    pub mounted: bool,
    pub accessible: bool,
    pub selectable: bool,
    /// `startup` | `external` | `network` | `system_support` | `virtual` | `time_machine`
    pub role: String,
    pub volume_group: Option<String>,
    /// Stable reason key users can translate (not a raw sentence).
    pub skip_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedScope {
    pub kind: ScanScopeKind,
    /// Label key for the UI (`cleanup.scope.entireMac` etc.).
    pub label_key: String,
    /// Concrete scan roots (absolute, normalized/canonical where applicable).
    pub roots: Vec<String>,
    pub roots_display: Vec<String>,
    pub volume_ids: Vec<String>,
    pub exclusions: Vec<String>,
    pub skipped_volumes: Vec<VolumeView>,
    pub warnings: Vec<String>,
    /// Deterministic fingerprint of roots + exclusions + scope kind. Used for
    /// snapshot cache validation.
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeError {
    pub code: &'static str,
    pub message: String,
}

impl ScopeError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Pseudo/duplicate filesystem locations that must never be recursively
/// scanned from an ancestor walk (mount points are reported separately).
pub fn is_pseudo_scan_path(path: &Path) -> bool {
    matches!(
        path.to_string_lossy().as_ref(),
        "/System/Volumes" | "/Volumes" | "/dev" | "/private/var/vm" | "/.vol"
    )
}

/// Hidden system bookkeeping directories we do not descend into for the
/// entire-Mac scope (spotlight/fsevents/revisions are not user files and are
/// huge/noisy; VM/swap is a pseudo path above).
pub fn is_system_metadata_dir(name: &str) -> bool {
    matches!(
        name,
        ".Spotlight-V100"
            | ".fseventsd"
            | ".DocumentRevisions-V100"
            | ".TemporaryItems"
            | ".dbfseventsd"
            | ".MobileBackups"
            | ".timemachine"
    )
}

fn container_of(device: &str) -> Option<String> {
    let dev = device.strip_prefix("/dev/").unwrap_or(device);
    if !dev.starts_with("disk") {
        return None;
    }
    let rest = &dev[4..];
    let digits_len = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    let after = &rest[digits_len..];
    if after.starts_with('s') || after.is_empty() {
        Some(format!("disk{}", &rest[..digits_len]))
    } else {
        None
    }
}

fn is_virtual_fs(fs_type: &str) -> bool {
    matches!(
        fs_type.to_ascii_lowercase().as_str(),
        "devfs" | "autofs" | "tmpfs" | "procfs" | "nullfs" | "fdesc" | "mtmfs"
    )
}

fn is_network_fs(fs_type: &str) -> bool {
    matches!(
        fs_type.to_ascii_lowercase().as_str(),
        "nfs"
            | "smbfs"
            | "afpfs"
            | "cifs"
            | "webdav"
            | "9p"
            | "ftp"
            | "osxfuse"
            | "macfuse"
            | "fskit"
    ) && !fs_type.eq_ignore_ascii_case("fskit")
}

fn startup_volume_name() -> String {
    if let Ok(rd) = fs::read_dir("/Volumes") {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if let Ok(target) = fs::canonicalize(entry.path()) {
                if target == Path::new("/") {
                    return name;
                }
            }
        }
    }
    "Macintosh HD".to_string()
}

fn is_support_mount(path: &str) -> bool {
    path == "/Volumes/Recovery"
        || path.starts_with("/System/Volumes/")
        || path.contains("/CoreSimulator/Volumes/")
        || path.contains("/CoreSimulator/Cryptex/")
        || path == "/System/Volumes/Data/home"
}

fn is_time_machine_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains(".timemachine") || lower.contains("/com.apple.timemachine")
}

fn accessible_dir(path: &str, network: bool) -> bool {
    if network {
        // Never touch a network mount just to test accessibility.
        return false;
    }
    let p = Path::new(path);
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        _ => return false,
    }
    fs::read_dir(p).is_ok()
}

/// Discover local/internal/external mounted volumes. APFS system + data
/// volumes from the same container are merged into one logical startup volume
/// so callers can never double-count or present them as two disks.
pub fn discover_volumes() -> Vec<VolumeView> {
    let rows = crate::disk::cached_mount_table();
    let raw: Vec<VolumeInfo> = disk_volumes();
    let info_by_mount: HashMap<String, VolumeInfo> = raw
        .iter()
        .map(|v| (v.mount_point.clone(), v.clone()))
        .collect();

    let root_row = rows.iter().find(|r| r.mount_point == "/");
    let startup_device = root_row.map(|r| r.device.clone()).unwrap_or_default();
    let startup_container = container_of(&startup_device);
    let data_info = info_by_mount
        .get("/System/Volumes/Data")
        .or_else(|| info_by_mount.get("/"))
        .cloned();

    let mut out: Vec<VolumeView> = Vec::new();
    if let Some(base) = data_info.clone() {
        let name = startup_volume_name();
        let container = startup_container.clone();
        out.push(VolumeView {
            id: container
                .as_ref()
                .map(|c| format!("volume:{c}:startup"))
                .unwrap_or_else(|| "volume:startup".to_string()),
            name,
            mount_point: "/".to_string(),
            path: "/".to_string(),
            device: root_row.map(|r| r.device.clone()),
            fs_type: base.fs_type.clone(),
            total_bytes: base.total_bytes,
            free_bytes: base.free_bytes,
            available_bytes: base.available_bytes,
            used_bytes: base.used_bytes,
            read_only: base.read_only && !Path::new("/System/Volumes/Data").exists(),
            local: true,
            network: false,
            internal: true,
            external: false,
            system: true,
            data: true,
            virtual_fs: false,
            time_machine: false,
            mounted: true,
            accessible: accessible_dir("/", false),
            selectable: accessible_dir("/", false),
            role: "startup".to_string(),
            volume_group: container.clone(),
            skip_reason: if accessible_dir("/", false) {
                None
            } else {
                Some("permission_denied".to_string())
            },
        });
    }

    for row in &rows {
        let mount = row.mount_point.as_str();
        if mount == "/" || mount == "/System/Volumes/Data" {
            continue;
        }
        let inf = info_by_mount
            .get(mount)
            .cloned()
            .or_else(|| volume_info(Path::new(mount)));
        let Some(info) = inf else {
            continue;
        };
        let container = container_of(info.device.as_deref().unwrap_or(&row.device));
        let is_startup_container = container.is_some() && container == startup_container;
        let virtual_fs = is_virtual_fs(&info.fs_type);
        let network = info.network || is_network_fs(&info.fs_type);
        let time_machine = is_time_machine_path(mount);
        let support = is_support_mount(mount)
            || (is_startup_container && mount.starts_with("/System/Volumes/"));
        let under_volumes = mount.starts_with("/Volumes/");
        let hidden_vol = under_volumes && mount.trim_start_matches("/Volumes/").starts_with('.');
        let external = under_volumes && !support && !time_machine && !hidden_vol && !network;
        let role = if time_machine {
            "time_machine"
        } else if network {
            "network"
        } else if virtual_fs {
            "virtual"
        } else if support {
            "system_support"
        } else if external {
            "external"
        } else {
            "virtual"
        };
        let accessible = accessible_dir(mount, network);
        let selectable = matches!(role, "external") && accessible && !info.read_only;
        let skip_reason = if selectable {
            None
        } else {
            Some(match role {
                "network" => "network_volume".to_string(),
                "virtual" => "virtual_filesystem".to_string(),
                "time_machine" => "time_machine".to_string(),
                "system_support" => "system_support".to_string(),
                _ if info.read_only => "read_only".to_string(),
                _ => "not_selectable".to_string(),
            })
        };
        let name = Path::new(mount)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| mount.to_string());
        let id = if support {
            format!("support:{}", info.device.as_deref().unwrap_or(mount))
        } else if container.is_some() && role == "external" {
            format!("volume:{}:{}", container.as_deref().unwrap_or(""), mount)
        } else {
            format!("mount:{mount}")
        };
        out.push(VolumeView {
            id,
            name,
            mount_point: mount.to_string(),
            path: mount.to_string(),
            device: info.device.clone().or(Some(row.device.clone())),
            fs_type: info.fs_type.clone(),
            total_bytes: info.total_bytes,
            free_bytes: info.free_bytes,
            available_bytes: info.available_bytes,
            used_bytes: info.used_bytes,
            read_only: info.read_only,
            local: !network,
            network,
            internal: !external && !network && !virtual_fs,
            external,
            system: support || is_startup_container,
            data: false,
            virtual_fs,
            time_machine,
            mounted: true,
            accessible,
            selectable,
            role: role.to_string(),
            volume_group: container,
            skip_reason,
        });
    }

    // Stable order: startup first, selectable externals next, then skipped.
    out.sort_by(|a, b| {
        let rank = |v: &VolumeView| -> u8 {
            match v.role.as_str() {
                "startup" => 0,
                "external" => 1,
                "network" => 2,
                "time_machine" => 3,
                "system_support" => 4,
                _ => 5,
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.mount_point.cmp(&b.mount_point))
    });
    out
}

/// Volumes that should be displayed in the "Selected Volumes" list.
pub fn listable_volumes() -> Vec<VolumeView> {
    discover_volumes()
        .into_iter()
        .filter(|v| v.selectable || v.role == "network")
        .collect()
}

fn normalize_exclusion(raw: &str) -> Option<PathBuf> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let norm = normalize_absolute(Path::new(s)).ok()?;
    // Existing paths are canonicalized so /tmp aliases and case differences
    // match the canonical on-disk paths used by the walker.
    Some(std::fs::canonicalize(&norm).unwrap_or(norm))
}

fn dedup_strings(values: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for v in values {
        let norm = v.trim().trim_end_matches('/').to_string();
        if norm.is_empty() {
            continue;
        }
        if seen.insert(norm.to_ascii_lowercase()) {
            out.push(norm);
        }
    }
    out
}

/// Resolve a scope into concrete roots + exclusions. `policy_exclusions` are
/// the `exclude`-kind protection rules, merged with the scope's own list.
pub fn resolve_scope(
    scope: &ScanScope,
    home: &Path,
    policy_exclusions: &[PathBuf],
) -> Result<ResolvedScope, ScopeError> {
    let mut warnings: Vec<String> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut roots_display: Vec<String> = Vec::new();
    let mut volume_ids: Vec<String> = Vec::new();
    let mut skipped_volumes: Vec<VolumeView> = Vec::new();

    match scope.kind {
        ScanScopeKind::EntireMac => {
            let volumes = discover_volumes();
            for v in &volumes {
                if v.role == "startup" {
                    volume_ids.push(v.id.clone());
                } else if !v.selectable {
                    skipped_volumes.push(v.clone());
                }
            }
            if !accessible_dir("/", false) {
                return Err(ScopeError::new(
                    "SCOPE_ROOT_UNREADABLE",
                    "无法读取本机启动磁盘根目录",
                ));
            }
            roots.push(PathBuf::from("/"));
            roots_display.push("/".to_string());
        }
        ScanScopeKind::Home => {
            let canonical = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
            if !canonical.is_dir() {
                return Err(ScopeError::new(
                    "SCOPE_ROOT_UNREADABLE",
                    "个人目录不存在或不可访问",
                ));
            }
            roots.push(canonical.clone());
            roots_display.push(canonical.to_string_lossy().into_owned());
            if let Some(v) = volume_info(&canonical) {
                volume_ids.push(format!("mount:{}", v.mount_point));
            }
        }
        ScanScopeKind::Volumes => {
            let sel = dedup_strings(&scope.volumes);
            if sel.is_empty() {
                return Err(ScopeError::new("INVALID_SCOPE", "请选择至少一个磁盘"));
            }
            let all_volumes = discover_volumes();
            skipped_volumes.extend(all_volumes.iter().filter(|v| !v.selectable).cloned());
            let mut matched: Vec<VolumeView> = Vec::new();
            for want in &sel {
                let found = all_volumes.iter().find(|v| {
                    v.id == *want
                        || v.mount_point == *want
                        || v.path == *want
                        || v.device.as_deref() == Some(want.as_str())
                        || v.name == *want
                });
                match found {
                    Some(v) if v.selectable => {
                        if !matched.iter().any(|m| m.id == v.id) {
                            matched.push(v.clone());
                        }
                    }
                    Some(v) => {
                        warnings.push(format!(
                            "{}:{}",
                            v.name,
                            v.skip_reason.as_deref().unwrap_or("not_selectable")
                        ));
                    }
                    None => {
                        warnings.push(format!("{want}:volume_not_found"));
                    }
                }
            }
            if matched.is_empty() {
                return Err(ScopeError::new(
                    "VOLUME_UNAVAILABLE",
                    "所选磁盘当前不可用或不可访问",
                ));
            }
            for v in matched {
                roots.push(PathBuf::from(&v.path));
                roots_display.push(v.path.clone());
                volume_ids.push(v.id.clone());
            }
        }
        ScanScopeKind::Directories => {
            let dirs = dedup_strings(&scope.directories);
            if dirs.is_empty() {
                return Err(ScopeError::new("INVALID_SCOPE", "请选择至少一个目录"));
            }
            if dirs.len() > MAX_SCOPE_ROOTS {
                return Err(ScopeError::new(
                    "INVALID_SCOPE",
                    format!("单次最多选择 {MAX_SCOPE_ROOTS} 个目录"),
                ));
            }
            let mut candidates: Vec<PathBuf> = Vec::new();
            for raw in dirs {
                let norm = match normalize_absolute(Path::new(&raw)) {
                    Ok(p) => p,
                    Err(m) => {
                        warnings.push(format!("{raw}:{m}"));
                        continue;
                    }
                };
                let meta = match fs::symlink_metadata(&norm) {
                    Ok(m) => m,
                    Err(_) => {
                        warnings.push(format!("{raw}:not_found"));
                        continue;
                    }
                };
                if meta.file_type().is_symlink() {
                    warnings.push(format!("{raw}:symlink_root"));
                    continue;
                }
                if !meta.is_dir() {
                    warnings.push(format!("{raw}:not_directory"));
                    continue;
                }
                if let Some(v) = volume_info(&norm) {
                    if v.network {
                        warnings.push(format!("{raw}:network_volume"));
                        continue;
                    }
                    if is_virtual_fs(&v.fs_type) {
                        warnings.push(format!("{raw}:virtual_filesystem"));
                        continue;
                    }
                    if is_time_machine_path(&norm.to_string_lossy()) {
                        warnings.push(format!("{raw}:time_machine"));
                        continue;
                    }
                }
                if !accessible_dir(&norm.to_string_lossy(), false) {
                    warnings.push(format!("{raw}:permission_denied"));
                    continue;
                }
                let canon = fs::canonicalize(&norm).unwrap_or(norm);
                candidates.push(canon);
            }
            if candidates.is_empty() {
                return Err(ScopeError::new(
                    "NO_VALID_ROOTS",
                    "所选目录不存在或不可访问",
                ));
            }
            // Parent/child + duplicate dedup: keep the shortest root.
            candidates.sort_by(|a, b| {
                a.components()
                    .count()
                    .cmp(&b.components().count())
                    .then_with(|| a.cmp(b))
            });
            for cand in candidates {
                if roots.iter().any(|r| cand.starts_with(r)) {
                    warnings.push(format!("{}:covered_by_parent", cand.display()));
                    continue;
                }
                if let Some(v) = volume_info(&cand) {
                    volume_ids.push(format!("mount:{}", v.mount_point));
                }
                roots_display.push(cand.to_string_lossy().into_owned());
                roots.push(cand);
            }
        }
    }

    // Policy exclusions consume the quota first so user scope exclusions can
    // never push protection rules out when the list is truncated.
    let mut exclusion_paths: Vec<PathBuf> = Vec::new();
    for p in policy_exclusions {
        if let Some(norm) = normalize_exclusion(&p.to_string_lossy()) {
            if !exclusion_paths.contains(&norm) {
                exclusion_paths.push(norm);
            }
        }
    }
    for raw in &scope.exclusions {
        if let Some(p) = normalize_exclusion(raw) {
            if !exclusion_paths.contains(&p) {
                exclusion_paths.push(p);
            }
        } else if !raw.trim().is_empty() {
            warnings.push(format!("{raw}:invalid_exclusion"));
        }
    }
    if exclusion_paths.len() > MAX_EXCLUSIONS {
        exclusion_paths.truncate(MAX_EXCLUSIONS);
        warnings.push("exclusions_truncated".to_string());
    }

    let label_key = match scope.kind {
        ScanScopeKind::EntireMac => "cleanup.scope.entireMac",
        ScanScopeKind::Home => "cleanup.scope.home",
        ScanScopeKind::Volumes => "cleanup.scope.volumes",
        ScanScopeKind::Directories => "cleanup.scope.directories",
    }
    .to_string();

    let mut fp_parts: Vec<String> = vec![format!("{:?}", scope.kind)];
    fp_parts.extend(roots_display.iter().cloned());
    fp_parts.push("|".to_string());
    fp_parts.extend(
        exclusion_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned()),
    );
    let fingerprint = fnv1a_hex(&fp_parts.iter().map(|s| s.as_str()).collect::<Vec<_>>());

    Ok(ResolvedScope {
        kind: scope.kind,
        label_key,
        roots: roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect(),
        roots_display,
        volume_ids,
        exclusions: exclusion_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        skipped_volumes,
        warnings,
        fingerprint,
    })
}

/// Validate that a path is excluded by either the explicit list or the
/// protection policy (callers use lexical matching on un-followed paths).
pub fn is_excluded_path(path: &Path, exclusions: &[PathBuf]) -> bool {
    exclusions.iter().any(|e| path == e || path.starts_with(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_parsing_dedups_apfs_slices() {
        assert_eq!(container_of("/dev/disk3s1s1").as_deref(), Some("disk3"));
        assert_eq!(container_of("/dev/disk3s5").as_deref(), Some("disk3"));
        assert_eq!(container_of("/dev/disk6s2").as_deref(), Some("disk6"));
        assert_eq!(container_of("/dev/disk3"), Some("disk3".to_string()));
        assert_eq!(container_of("map auto_home"), None);
    }

    #[test]
    fn default_scope_is_entire_mac() {
        let s = ScanScope::default();
        assert_eq!(s.kind, ScanScopeKind::EntireMac);
        let json = serde_json::to_string(&s).unwrap();
        let back: ScanScope = serde_json::from_str(&json).unwrap();
        assert_eq!(back.kind, ScanScopeKind::EntireMac);
    }

    #[test]
    fn directory_scope_dedups_duplicates_and_nested_roots() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = a.join("b");
        fs::create_dir_all(&b).unwrap();
        let scope = ScanScope::directories(vec![
            a.to_string_lossy().into_owned(),
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
            dir.path().join("missing").to_string_lossy().into_owned(),
        ]);
        let resolved = resolve_scope(&scope, dir.path(), &[]).unwrap();
        assert_eq!(resolved.roots.len(), 1);
        assert_eq!(
            resolved.roots[0],
            fs::canonicalize(&a).unwrap().to_string_lossy()
        );
        assert!(resolved
            .warnings
            .iter()
            .any(|w| w.contains("covered_by_parent")));
        assert!(resolved.warnings.iter().any(|w| w.contains("not_found")));
    }

    #[test]
    fn directory_scope_with_only_invalid_paths_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let scope = ScanScope::directories(vec!["relative/path".into()]);
        let err = resolve_scope(&scope, dir.path(), &[]).unwrap_err();
        assert_eq!(err.code, "NO_VALID_ROOTS");
        let empty = ScanScope::directories(vec![]);
        assert_eq!(
            resolve_scope(&empty, dir.path(), &[]).unwrap_err().code,
            "INVALID_SCOPE"
        );
    }

    #[test]
    fn exclusions_merge_request_and_policy_and_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let scope = ScanScope {
            kind: ScanScopeKind::Home,
            exclusions: vec![dir.path().join("x").to_string_lossy().into_owned()],
            ..Default::default()
        };
        let resolved = resolve_scope(
            &scope,
            dir.path(),
            &[dir.path().join("x"), dir.path().join("y")],
        )
        .unwrap();
        assert_eq!(resolved.exclusions.len(), 2);
        assert!(resolved.exclusions.iter().any(|e| e.ends_with("/x")));
        assert!(resolved.exclusions.iter().any(|e| e.ends_with("/y")));
    }

    #[test]
    fn home_scope_resolves_current_home() {
        let dir = tempfile::tempdir().unwrap();
        let resolved = resolve_scope(&ScanScope::home(), dir.path(), &[]).unwrap();
        assert_eq!(resolved.kind, ScanScopeKind::Home);
        assert_eq!(
            resolved.roots,
            vec![fs::canonicalize(dir.path())
                .unwrap()
                .to_string_lossy()
                .to_string()]
        );
    }

    #[test]
    fn fingerprint_changes_with_scope_and_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        let a = resolve_scope(&ScanScope::home(), dir.path(), &[]).unwrap();
        let b = resolve_scope(
            &ScanScope {
                kind: ScanScopeKind::Home,
                exclusions: vec!["/tmp/example-excluded".into()],
                ..Default::default()
            },
            dir.path(),
            &[],
        )
        .unwrap();
        assert_ne!(a.fingerprint, b.fingerprint);
    }

    #[test]
    fn volumes_are_deduplicated_by_container() {
        let vols = discover_volumes();
        let startup: Vec<_> = vols.iter().filter(|v| v.role == "startup").collect();
        assert!(startup.len() <= 1, "startup container must appear once");
        let ids: std::collections::HashSet<_> = vols.iter().map(|v| v.id.clone()).collect();
        assert_eq!(ids.len(), vols.len(), "volume ids must be unique");
        for v in &vols {
            if v.role == "external" {
                assert!(!v.network);
                assert!(v.mount_point.starts_with("/Volumes/"));
            }
        }
    }
}
