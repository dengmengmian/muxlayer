//! Cross-module cleanup candidate selection and physical-space accounting.
//!
//! Business modules (Developer, Smart, Large, Dupes, Apps) may each discover
//! the same path or the same physical file object. This module provides the
//! unified candidate model that merges candidates by path, enforces
//! conservative protection and duplicate-keep constraints, removes
//! parent/child overlap, and computes `eligible_bytes`, `recommended_bytes`,
//! `selected_bytes` and `estimated_reclaimable_bytes` from one selected set.
//! It is not yet wired into the production UI/IPC plan pipeline; `fileplans`
//! keeps its own execution-time safety checks until that adapter lands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::accounting::AccountingSummary;
use crate::types::{Candidate as DevCandidate, FileIdentity, ScanIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateModule {
    Developer,
    Smart,
    Large,
    Dupes,
    Apps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

impl RiskLevel {
    fn rank(self) -> u8 {
        match self {
            RiskLevel::Low => 0,
            RiskLevel::Medium => 1,
            RiskLevel::High => 2,
        }
    }
    fn max(self, other: Self) -> Self {
        if self.rank() >= other.rank() { self } else { other }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionState {
    Allowed,
    Protected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recoverability {
    Recoverable,
    Permanent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateKind {
    File,
    Dir,
}

/// Physical identity of a regular file candidate. `nlink` is the total link
/// count reported by the filesystem, not just links in this candidate set.
/// `clone_group` groups full APFS clones (all refs sharing the same data
/// stream) and `clone_refs` is the total reference count known for that group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalObjectId {
    pub dev: u64,
    pub ino: u64,
    #[serde(default)]
    pub ino_hi: u64,
    #[serde(default = "default_one")]
    pub nlink: u64,
    #[serde(default)]
    pub clone_group: Option<String>,
    #[serde(default = "default_one")]
    pub clone_refs: u64,
    /// True when allocation/sharing cannot be proven. Such an object is never
    /// claimed as reclaimable and is counted as unknown bytes.
    #[serde(default)]
    pub sharing_unknown: bool,
    #[serde(default)]
    pub allocated_known: bool,
}

fn default_one() -> u64 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateAccounting {
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    #[serde(default)]
    pub attributed_bytes: u64,
    #[serde(default)]
    pub shared_bytes: u64,
    #[serde(default)]
    pub unknown_bytes: u64,
    #[serde(default)]
    pub estimated_reclaimable_bytes: u64,
    #[serde(default)]
    pub files: u64,
    /// observed | estimated | unknown
    #[serde(default = "default_confidence")]
    pub confidence: String,
}

fn default_confidence() -> String {
    "observed".to_string()
}

impl CandidateAccounting {
    pub fn from_summary(s: &AccountingSummary) -> Self {
        Self {
            logical_bytes: s.logical_bytes,
            allocated_bytes: s.allocated_bytes,
            attributed_bytes: s.attributed_bytes,
            shared_bytes: s.shared_bytes,
            unknown_bytes: s.unknown_bytes,
            // A generic scope summary only carries a physical-level estimate;
            // it cannot authorize a cleanup candidate's reclaimable bytes.
            estimated_reclaimable_bytes: 0,
            files: s.files,
            confidence: s.confidence.clone(),
        }
    }
}

/// Backend-only provenance needed to turn a merged global candidate into a
/// project-agnostic cleanup plan item. Never serialized to the frontend: it
/// carries scan identities, duplicate keep-copy facts and (for developer
/// artifacts) the revalidation snapshot used by the Cargo/git safety checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CandidatePlanHint {
    pub source: String,
    pub title: String,
    pub rule_id: String,
    pub category: String,
    pub tier: String,
    pub reason: String,
    pub evidence: String,
    pub allow_system_paths: bool,
    pub app_bundle_id: Option<String>,
    pub app_must_be_stopped: bool,
    pub scan_identity: Option<ScanIdentity>,
    pub group_id: Option<String>,
    pub keep_path: Option<String>,
    pub keep_identity: Option<FileIdentity>,
    pub sha256: Option<String>,
    pub copy_identity: Option<FileIdentity>,
    /// Present for developer artifacts; revalidated before planning and
    /// again immediately before quarantine.
    pub dev_candidate: Option<DevCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupCandidate {
    pub candidate_id: String,
    pub source_modules: Vec<CandidateModule>,
    #[serde(default)]
    pub matched_rules: Vec<String>,
    pub path: String,
    pub kind: CandidateKind,
    pub risk: RiskLevel,
    pub protection: ProtectionState,
    pub recoverability: Recoverability,
    #[serde(default)]
    pub default_selected: bool,
    #[serde(default)]
    pub eligible: bool,
    /// A directory candidate containing protected files may never be selected
    /// as an opaque cleanup target; the protection must be handled per file.
    #[serde(default)]
    pub contains_protected: bool,
    /// Duplicate group id (if any) and the path that must remain as the keep
    /// copy. Selecting the keep path or a parent directory containing it is
    /// rejected conservatively.
    #[serde(default)]
    pub duplicate_group: Option<String>,
    #[serde(default)]
    pub keep_path: Option<String>,
    /// Present for file candidates backed by a physical object identity.
    #[serde(default)]
    pub object: Option<PhysicalObjectId>,
    #[serde(skip)]
    pub plan: Option<CandidatePlanHint>,
    pub accounting: CandidateAccounting,
}

impl CleanupCandidate {
    fn normalized_path(&self) -> PathBuf {
        normalize(&self.path)
    }
}

fn normalize(path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in Path::new(path).components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(path)
    } else {
        out
    }
}

fn path_truthy_prefix(candidate: &str, keep: &str) -> bool {
    let c = normalize(candidate);
    let k = normalize(keep);
    !k.as_os_str().is_empty() && c == k
}

fn path_inside(child: &Path, parent: &Path) -> bool {
    child != parent && child.starts_with(parent)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalAccounting {
    pub logical_bytes: u64,
    pub attributed_bytes: u64,
    pub allocated_bytes: u64,
    pub shared_bytes: u64,
    pub unknown_bytes: u64,
    pub protected_bytes: u64,
    pub eligible_bytes: u64,
    pub recommended_bytes: u64,
    pub selected_bytes: u64,
    pub estimated_reclaimable_bytes: u64,
    pub quarantined_bytes: u64,
    pub purged_bytes: u64,
    pub observed_volume_delta_bytes: Option<i64>,
    pub confidence: String,
    pub files_selected: u64,
    pub selected_candidates: usize,
    pub blocked_candidates: Vec<String>,
}

impl Default for GlobalAccounting {
    fn default() -> Self {
        Self {
            logical_bytes: 0,
            attributed_bytes: 0,
            allocated_bytes: 0,
            shared_bytes: 0,
            unknown_bytes: 0,
            protected_bytes: 0,
            eligible_bytes: 0,
            recommended_bytes: 0,
            selected_bytes: 0,
            estimated_reclaimable_bytes: 0,
            quarantined_bytes: 0,
            purged_bytes: 0,
            observed_volume_delta_bytes: None,
            confidence: "observed".to_string(),
            files_selected: 0,
            selected_candidates: 0,
            blocked_candidates: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GlobalCandidateSet {
    candidates: Vec<CleanupCandidate>,
    /// Source candidate ids (from any module) mapped to the merged primary id.
    aliases: BTreeMap<String, String>,
}

impl GlobalCandidateSet {
    /// Build a de-duplicated candidate set. Candidates sharing a normalized
    /// path are merged into one business candidate: source modules and rules
    /// are unioned, risk/protection use the most conservative value, and
    /// per-path accounting is counted once (max of module estimates).
    pub fn from_candidates(input: Vec<CleanupCandidate>) -> Self {
        let mut by_path: BTreeMap<PathBuf, CleanupCandidate> = BTreeMap::new();
        let mut aliases: BTreeMap<String, String> = BTreeMap::new();
        for mut cand in input {
            let norm = cand.normalized_path();
            cand.path = norm.to_string_lossy().into_owned();
            let source_id = cand.candidate_id.clone();
            match by_path.get_mut(&norm) {
                Some(existing) => {
                    aliases.insert(source_id, existing.candidate_id.clone());
                    merge_into(existing, cand);
                }
                None => {
                    cand.source_modules.sort();
                    cand.source_modules.dedup();
                    cand.matched_rules.sort();
                    cand.matched_rules.dedup();
                    aliases.insert(source_id, cand.candidate_id.clone());
                    by_path.insert(norm, cand);
                }
            }
        }
        Self {
            candidates: by_path.into_values().collect(),
            aliases,
        }
    }

    pub fn candidates(&self) -> &[CleanupCandidate] {
        &self.candidates
    }

    /// Resolve the final retained candidates for a selection using the same
    /// protection/keep/overlap rules as `summarize_selection`. Candidate ids
    /// from any module are mapped through aliases to the merged primary id;
    /// blocked selections are reported instead of silently dropped so plan
    /// creation can surface the reason.
    pub fn selected_candidates(
        &self,
        selected: &[String],
        blocked: &mut Vec<String>,
    ) -> Vec<CleanupCandidate> {
        let selected_set: BTreeSet<String> = selected
            .iter()
            .filter_map(|id| {
                self.aliases
                    .get(id)
                    .cloned()
                    .or_else(|| self.candidates.iter().any(|c| &c.candidate_id == id).then(|| id.clone()))
            })
            .collect();
        let all_keeps: BTreeSet<PathBuf> = self
            .candidates
            .iter()
            .filter_map(|c| c.keep_path.as_deref().map(normalize))
            .collect();
        let mut selected_candidates: Vec<CleanupCandidate> = Vec::new();
        for cand in &self.candidates {
            if !selected_set.contains(&cand.candidate_id) {
                continue;
            }
            if let Some(reason) = self.blocked_reason(cand, &all_keeps) {
                blocked.push(format!("{}:{reason}", cand.candidate_id));
                continue;
            }
            selected_candidates.push(cand.clone());
        }
        selected_candidates.sort_by(|a, b| {
            let ac = a.normalized_path().components().count();
            let bc = b.normalized_path().components().count();
            ac.cmp(&bc).then_with(|| a.path.cmp(&b.path))
        });
        let mut retained_dirs: Vec<PathBuf> = Vec::new();
        let mut retained: Vec<CleanupCandidate> = Vec::new();
        for cand in selected_candidates {
            let p = cand.normalized_path();
            if retained_dirs.iter().any(|dir| path_inside(&p, dir) || &p == dir) {
                continue;
            }
            if cand.kind == CandidateKind::Dir {
                retained_dirs.push(p);
            }
            retained.push(cand);
        }
        retained
    }

    /// Compute the global accounting for the current selected candidate ids.
    /// Unknown ids are ignored; selected protected/unsafe candidates are
    /// reported in `blocked_candidates` and contribute only to
    /// `protected_bytes` (never to eligible/recommended/selected/reclaimable).
    pub fn summarize_selection(&self, selected: &[String]) -> GlobalAccounting {
        // Resolve every module's source candidate id to the merged primary id.
        let selected_set: BTreeSet<String> = selected
            .iter()
            .filter_map(|id| {
                self.aliases
                    .get(id)
                    .cloned()
                    .or_else(|| self.candidates.iter().any(|c| &c.candidate_id == id).then(|| id.clone()))
            })
            .collect();
        let mut out = GlobalAccounting::default();
        let all_keeps: BTreeSet<PathBuf> = self
            .candidates
            .iter()
            .filter_map(|c| c.keep_path.as_deref().map(normalize))
            .collect();
        // Eligible/recommended use the same keep/protection/eligibility rules
        // and overlap/physical dedup as an actual selection.
        let eligible = self.resolve_roots(
            self.candidates
                .iter()
                .filter(|c| {
                    c.eligible && self.blocked_reason(c, &all_keeps).is_none()
                })
                .cloned()
                .collect(),
            &mut Vec::new(),
            &mut Vec::new(),
        );
        out.eligible_bytes = eligible.allocated_bytes;
        let recommended = self.resolve_roots(
            self.candidates
                .iter()
                .filter(|c| {
                    c.eligible && c.default_selected && self.blocked_reason(c, &all_keeps).is_none()
                })
                .cloned()
                .collect(),
            &mut Vec::new(),
            &mut Vec::new(),
        );
        out.recommended_bytes = recommended.allocated_bytes;

        // Selected candidates: enforce protection, keep-copy, parent/child and
        // duplicate-group constraints before physical accounting.
        let mut selected_candidates: Vec<CleanupCandidate> = Vec::new();
        for cand in &self.candidates {
            if !selected_set.contains(&cand.candidate_id) {
                continue;
            }
            if let Some(reason) = self.blocked_reason(cand, &all_keeps) {
                out.blocked_candidates.push(format!("{}:{reason}", cand.candidate_id));
                if matches!(reason, "protected" | "contains_protected" | "keep_copy") {
                    out.protected_bytes = out.protected_bytes.saturating_add(cand.accounting.allocated_bytes);
                }
                continue;
            }
            selected_candidates.push(cand.clone());
        }

        let mut blocked = Vec::new();
        let totals = self.resolve_roots(selected_candidates, &mut blocked, &mut Vec::new());
        out.selected_candidates = totals.selected_candidates;
        out.files_selected = totals.files_selected;
        out.selected_bytes = totals.allocated_bytes;
        out.allocated_bytes = totals.allocated_bytes;
        out.logical_bytes = totals.logical_bytes;
        out.shared_bytes = totals.shared_bytes;
        out.unknown_bytes = totals.unknown_bytes;
        out.estimated_reclaimable_bytes = totals.estimated_reclaimable_bytes;
        out.confidence = totals.confidence;
        out
    }

    fn blocked_reason(
        &self,
        cand: &CleanupCandidate,
        all_keeps: &BTreeSet<PathBuf>,
    ) -> Option<&'static str> {
        let cand_path = cand.normalized_path();
        if cand.protection != ProtectionState::Allowed {
            return Some("protected");
        }
        if cand.kind == CandidateKind::Dir && cand.contains_protected {
            return Some("contains_protected");
        }
        if !cand.eligible {
            return Some("ineligible");
        }
        if let Some(keep) = cand.keep_path.as_deref() {
            if path_truthy_prefix(&cand.path, keep) {
                return Some("keep_copy");
            }
        }
        if all_keeps.iter().any(|k| path_truthy_prefix(k.to_string_lossy().as_ref(), &cand.path)) {
            return Some("keep_copy");
        }
        if cand.kind == CandidateKind::Dir {
            if all_keeps.iter().any(|k| path_inside(k, &cand_path)) {
                return Some("keep_copy");
            }
            // A directory selection may not include a protected candidate.
            if self.candidates.iter().any(|other| {
                other.protection != ProtectionState::Allowed
                    && path_inside(&other.normalized_path(), &cand_path)
            }) {
                return Some("contains_protected");
            }
        }
        // Duplicate group keep safety: keep paths and directories containing a
        // keep path are already rejected above.
        None
    }

    fn resolve_roots(
        &self,
        mut selected: Vec<CleanupCandidate>,
        blocked: &mut Vec<String>,
        _all_keeps: &mut Vec<PathBuf>,
    ) -> GlobalAccounting {
        let mut out = GlobalAccounting::default();
        if selected.is_empty() {
            return out;
        }
        selected.sort_by(|a, b| {
            let ac = a.normalized_path().components().count();
            let bc = b.normalized_path().components().count();
            ac.cmp(&bc).then_with(|| a.path.cmp(&b.path))
        });
        let mut retained_dirs: Vec<PathBuf> = Vec::new();
        let mut retained_files: Vec<CleanupCandidate> = Vec::new();
        for cand in selected {
            let p = cand.normalized_path();
            if retained_dirs.iter().any(|dir| path_inside(&p, dir) || &p == dir) {
                continue;
            }
            if cand.kind == CandidateKind::Dir {
                retained_dirs.push(p);
            } else {
                retained_files.push(cand);
            }
        }

        let mut confidence_unknown = false;
        let mut confidence_estimated = false;
        // Opaque directory candidates are disjoint after overlap elimination.
        for dir in &retained_dirs {
            if let Some(cand) = self
                .candidates
                .iter()
                .find(|c| c.kind == CandidateKind::Dir && c.normalized_path() == *dir)
            {
                out.selected_candidates += 1;
                out.files_selected = out.files_selected.saturating_add(cand.accounting.files);
                out.logical_bytes = out.logical_bytes.saturating_add(cand.accounting.logical_bytes);
                out.allocated_bytes = out.allocated_bytes.saturating_add(cand.accounting.allocated_bytes);
                out.attributed_bytes = out.attributed_bytes.saturating_add(cand.accounting.attributed_bytes);
                out.shared_bytes = out.shared_bytes.saturating_add(cand.accounting.shared_bytes);
                out.unknown_bytes = out.unknown_bytes.saturating_add(cand.accounting.unknown_bytes);
                out.estimated_reclaimable_bytes = out
                    .estimated_reclaimable_bytes
                    .saturating_add(cand.accounting.estimated_reclaimable_bytes);
                match cand.accounting.confidence.as_str() {
                    "unknown" => confidence_unknown = true,
                    "estimated" => confidence_estimated = true,
                    _ => {}
                }
            }
        }

        // File candidates: deduplicate by physical object identity when known.
        // APFS full clones have distinct inodes but one data stream, so group
        // them by clone_group first; hard links share the same inode.
        let mut by_key: BTreeMap<ObjectKey, Vec<CleanupCandidate>> = BTreeMap::new();
        for cand in retained_files {
            let key = match &cand.object {
                Some(obj) => {
                    if let Some(group) = &obj.clone_group {
                        ObjectKey::Clone(obj.dev, group.clone())
                    } else {
                        ObjectKey::Physical(obj.dev, obj.ino_hi, obj.ino)
                    }
                }
                None => ObjectKey::Path(cand.normalized_path()),
            };
            by_key.entry(key).or_default().push(cand);
        }
        for (_key, group) in by_key {
            let first = &group[0];
            out.selected_candidates += 1;
            out.logical_bytes = out.logical_bytes.saturating_add(
                group
                    .iter()
                    .map(|c| c.accounting.logical_bytes)
                    .max()
                    .unwrap_or(0),
            );
            let allocated = group
                .iter()
                .map(|c| c.accounting.allocated_bytes)
                .max()
                .unwrap_or(0);
            out.allocated_bytes = out.allocated_bytes.saturating_add(allocated);
            out.attributed_bytes = out.attributed_bytes.saturating_add(
                group
                    .iter()
                    .map(|c| c.accounting.attributed_bytes.max(c.accounting.allocated_bytes))
                    .sum::<u64>(),
            );
            out.files_selected = out
                .files_selected
                .saturating_add(group.len() as u64);
            let obj = first.object.as_ref();
            let unknown_sharing = obj
                .map(|o| o.sharing_unknown || !o.allocated_known)
                .unwrap_or(false);
            let clone_group = obj.and_then(|o| o.clone_group.as_ref());
            let clone_refs = obj.map(|o| o.clone_refs.max(1)).unwrap_or(1);
            let mut remaining = false;
            if let Some(cg) = clone_group {
                let all_refs = self
                    .candidates
                    .iter()
                    .filter(|c| {
                        c.object
                            .as_ref()
                            .and_then(|o| o.clone_group.as_ref())
                            .map(|g| g == cg && c.kind == CandidateKind::File)
                            .unwrap_or(false)
                    })
                    .count() as u64;
                let selected_refs = group.len() as u64;
                if all_refs.max(clone_refs) > selected_refs {
                    remaining = true;
                }
                // Clone inodes normally have nlink=1; any extra hard link to
                // one clone path still keeps blocks alive.
                if group.iter().any(|c| {
                    let n = c.object.as_ref().map(|o| o.nlink.max(1)).unwrap_or(1);
                    n > group
                        .iter()
                        .filter(|other| {
                            other
                                .object
                                .as_ref()
                                .map(|o| Some((o.ino_hi, o.ino)) == c.object.as_ref().map(|x| (x.ino_hi, x.ino)))
                                .unwrap_or(false)
                        })
                        .count() as u64
                }) {
                    remaining = true;
                }
            } else {
                let nlink = obj.map(|o| o.nlink.max(1)).unwrap_or(1);
                let selected_same_inode = obj
                    .map(|o| {
                        group
                            .iter()
                            .filter(|c| {
                                c.object
                                    .as_ref()
                                    .map(|x| (x.dev, x.ino_hi, x.ino) == (o.dev, o.ino_hi, o.ino))
                                    .unwrap_or(false)
                            })
                            .count() as u64
                    })
                    .unwrap_or(group.len() as u64);
                if nlink > selected_same_inode {
                    remaining = true;
                }
            }
            if unknown_sharing {
                out.unknown_bytes = out.unknown_bytes.saturating_add(allocated);
                confidence_unknown = true;
            } else if remaining {
                out.shared_bytes = out.shared_bytes.saturating_add(allocated);
            } else {
                out.estimated_reclaimable_bytes = out
                    .estimated_reclaimable_bytes
                    .saturating_add(allocated);
            }
            for c in &group {
                match c.accounting.confidence.as_str() {
                    "unknown" => {
                        confidence_unknown = true;
                    }
                    "estimated" => {
                        confidence_estimated = true;
                    }
                    _ => {}
                }
            }
        }
        out.confidence = if confidence_unknown {
            "unknown".to_string()
        } else if confidence_estimated {
            "estimated".to_string()
        } else {
            "observed".to_string()
        };
        let _ = blocked;
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ObjectKey {
    Physical(u64, u64, u64),
    Clone(u64, String),
    Path(PathBuf),
}

fn merge_into(existing: &mut CleanupCandidate, incoming: CleanupCandidate) {
    for m in incoming.source_modules {
        if !existing.source_modules.contains(&m) {
            existing.source_modules.push(m);
        }
    }
    existing.source_modules.sort();
    for r in incoming.matched_rules {
        if !existing.matched_rules.contains(&r) {
            existing.matched_rules.push(r);
        }
    }
    existing.matched_rules.sort();
    existing.risk = existing.risk.max(incoming.risk);
    if incoming.protection == ProtectionState::Protected {
        existing.protection = ProtectionState::Protected;
        existing.eligible = false;
        existing.default_selected = false;
    }
    if incoming.recoverability == Recoverability::Permanent {
        existing.recoverability = Recoverability::Permanent;
    }
    existing.contains_protected |= incoming.contains_protected;
    existing.default_selected |= incoming.default_selected && existing.eligible;
    existing.eligible |= incoming.eligible && existing.protection == ProtectionState::Allowed;
    if existing.duplicate_group.is_none() {
        existing.duplicate_group = incoming.duplicate_group;
    }
    if existing.keep_path.is_none() {
        existing.keep_path = incoming.keep_path;
    }
    if existing.plan.is_none() {
        existing.plan = incoming.plan;
    }
    match (&existing.object, &incoming.object) {
        (None, Some(o)) => existing.object = Some(o.clone()),
        (Some(a), Some(b)) if a != b => {
            if let Some(o) = existing.object.as_mut() {
                o.sharing_unknown = true;
            }
        }
        _ => {}
    }
    existing.accounting.logical_bytes = existing.accounting.logical_bytes.max(incoming.accounting.logical_bytes);
    existing.accounting.allocated_bytes = existing.accounting.allocated_bytes.max(incoming.accounting.allocated_bytes);
    existing.accounting.attributed_bytes = existing.accounting.attributed_bytes.max(incoming.accounting.attributed_bytes);
    existing.accounting.shared_bytes = existing.accounting.shared_bytes.max(incoming.accounting.shared_bytes);
    existing.accounting.unknown_bytes = existing.accounting.unknown_bytes.max(incoming.accounting.unknown_bytes);
    existing.accounting.estimated_reclaimable_bytes = existing
        .accounting
        .estimated_reclaimable_bytes
        .max(incoming.accounting.estimated_reclaimable_bytes);
    existing.accounting.files = existing.accounting.files.max(incoming.accounting.files);
    if incoming.accounting.confidence == "unknown" || existing.accounting.confidence == "unknown" {
        existing.accounting.confidence = "unknown".to_string();
    } else if incoming.accounting.confidence == "estimated" || existing.accounting.confidence == "estimated" {
        existing.accounting.confidence = "estimated".to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acct(logical: u64, allocated: u64, files: u64) -> CandidateAccounting {
        CandidateAccounting {
            logical_bytes: logical,
            allocated_bytes: allocated,
            attributed_bytes: allocated,
            shared_bytes: 0,
            unknown_bytes: 0,
            estimated_reclaimable_bytes: allocated,
            files,
            confidence: "observed".to_string(),
        }
    }

    fn file_candidate(
        id: &str,
        module: CandidateModule,
        path: &str,
        allocated: u64,
        object: Option<PhysicalObjectId>,
    ) -> CleanupCandidate {
        CleanupCandidate {
            candidate_id: id.to_string(),
            source_modules: vec![module],
            matched_rules: vec![],
            path: path.to_string(),
            kind: CandidateKind::File,
            risk: RiskLevel::Low,
            protection: ProtectionState::Allowed,
            recoverability: Recoverability::Recoverable,
            default_selected: true,
            eligible: true,
            contains_protected: false,
            duplicate_group: None,
            keep_path: None,
            object,
            plan: None,
            accounting: acct(allocated, allocated, 1),
        }
    }

    fn dir_candidate(id: &str, module: CandidateModule, path: &str, allocated: u64) -> CleanupCandidate {
        CleanupCandidate {
            candidate_id: id.to_string(),
            source_modules: vec![module],
            matched_rules: vec![],
            path: path.to_string(),
            kind: CandidateKind::Dir,
            risk: RiskLevel::Medium,
            protection: ProtectionState::Allowed,
            recoverability: Recoverability::Recoverable,
            default_selected: true,
            eligible: true,
            contains_protected: false,
            duplicate_group: None,
            keep_path: None,
            object: None,
            plan: None,
            accounting: CandidateAccounting {
                logical_bytes: allocated,
                allocated_bytes: allocated,
                attributed_bytes: allocated,
                shared_bytes: 0,
                unknown_bytes: 0,
                estimated_reclaimable_bytes: allocated,
                files: 1,
                confidence: "observed".to_string(),
            },
        }
    }

    fn ids(cands: &[&str]) -> Vec<String> {
        cands.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn same_file_across_modules_is_counted_once_and_keeps_strictest_risk() {
        let mut dev = file_candidate("dev-1", CandidateModule::Developer, "/w/target/debug/app", 2_000_000, None);
        dev.risk = RiskLevel::Medium;
        dev.matched_rules = vec!["rust-profile".into()];
        let large = file_candidate("large-1", CandidateModule::Large, "/w/target/debug/app", 2_000_000, None);
        let dupes = file_candidate("dupes-1", CandidateModule::Dupes, "/w/target/debug/app", 2_000_000, None);
        let set = GlobalCandidateSet::from_candidates(vec![dev, large, dupes]);
        assert_eq!(set.candidates().len(), 1);
        let merged = &set.candidates()[0];
        assert_eq!(merged.source_modules.len(), 3);
        assert_eq!(merged.risk, RiskLevel::Medium);
        let summary = set.summarize_selection(&ids(&["dev-1"]));
        assert_eq!(summary.eligible_bytes, 2_000_000);
        assert_eq!(summary.recommended_bytes, 2_000_000);
        assert_eq!(summary.selected_bytes, 2_000_000);
        assert_eq!(summary.estimated_reclaimable_bytes, 2_000_000);
        assert_eq!(summary.files_selected, 1);
    }

    #[test]
    fn protected_duplicate_of_same_path_keeps_conservative_protection() {
        let smart = file_candidate("smart-1", CandidateModule::Smart, "/Users/x/cache/a", 4096, None);
        let mut asset = file_candidate("app-1", CandidateModule::Apps, "/Users/x/cache/a", 4096, None);
        asset.protection = ProtectionState::Protected;
        asset.risk = RiskLevel::High;
        let set = GlobalCandidateSet::from_candidates(vec![smart, asset]);
        assert_eq!(set.candidates().len(), 1);
        let c = &set.candidates()[0];
        assert_eq!(c.protection, ProtectionState::Protected);
        assert!(!c.eligible);
        let summary = set.summarize_selection(&ids(&["smart-1"]));
        assert_eq!(summary.selected_bytes, 0);
        assert_eq!(summary.protected_bytes, 4096);
        assert_eq!(summary.blocked_candidates.len(), 1);
    }

    #[test]
    fn parent_child_selection_dedups_and_protected_child_blocks_parent() {
        let parent = dir_candidate("p", CandidateModule::Developer, "/w/target", 10_000);
        let child = file_candidate("c", CandidateModule::Large, "/w/target/debug/app", 10_000, None);
        let set = GlobalCandidateSet::from_candidates(vec![parent, child]);
        let summary = set.summarize_selection(&ids(&["p", "c"]));
        assert_eq!(summary.selected_candidates, 1);
        assert_eq!(summary.selected_bytes, 10_000);
        assert_eq!(summary.estimated_reclaimable_bytes, 10_000);

        let mut protected_child = file_candidate("pc", CandidateModule::Apps, "/w/target/secret", 512, None);
        protected_child.protection = ProtectionState::Protected;
        let dir = dir_candidate("dir", CandidateModule::Developer, "/w/target", 512);
        let set = GlobalCandidateSet::from_candidates(vec![dir, protected_child]);
        let summary = set.summarize_selection(&ids(&["dir"]));
        assert_eq!(summary.selected_bytes, 0, "parent containing protected file must be blocked");
        assert!(summary.blocked_candidates.iter().any(|b| b.contains("contains_protected")));
    }

    #[test]
    fn parent_directory_containing_duplicate_keep_is_blocked_for_global_selection() {
        let mut keep = file_candidate(
            "dupes:g:keep",
            CandidateModule::Dupes,
            "/w/dup-a.bin",
            1_000_000,
            None,
        );
        keep.duplicate_group = Some("g".into());
        keep.keep_path = Some("/w/dup-a.bin".into());
        let mut copy = file_candidate(
            "dupes:g:copy",
            CandidateModule::Dupes,
            "/w/sub/dup-b.bin",
            1_000_000,
            None,
        );
        copy.duplicate_group = Some("g".into());
        copy.keep_path = Some("/w/dup-a.bin".into());
        let parent = dir_candidate("parent", CandidateModule::Developer, "/w", 2_000_000);
        let set = GlobalCandidateSet::from_candidates(vec![keep, copy, parent]);
        let mut blocked = Vec::new();
        let retained = set.selected_candidates(&ids(&["parent"]), &mut blocked);
        assert!(
            retained.is_empty(),
            "a parent directory containing the duplicate keep path must not be selectable"
        );
        assert!(
            blocked.iter().any(|b| b.contains("keep_copy")),
            "blocked reasons must expose keep_copy: {blocked:?}"
        );
        // Selecting only the non-keep copy is allowed.
        let mut blocked2 = Vec::new();
        let retained2 = set.selected_candidates(&ids(&["dupes:g:copy"]), &mut blocked2);
        assert_eq!(retained2.len(), 1);
        assert!(blocked2.is_empty());
    }

    #[test]
    fn hardlink_selection_only_claims_release_when_all_links_selected() {
        let obj = PhysicalObjectId {
            dev: 1,
            ino: 42,
            ino_hi: 0,
            nlink: 2,
            clone_group: None,
            clone_refs: 1,
            sharing_unknown: false,
            allocated_known: true,
        };
        let a = file_candidate("a", CandidateModule::Smart, "/Users/x/a.bin", 1_048_576, Some(obj.clone()));
        let b = file_candidate("b", CandidateModule::Large, "/Users/x/b.bin", 1_048_576, Some(obj));
        let set = GlobalCandidateSet::from_candidates(vec![a, b]);
        let one = set.summarize_selection(&ids(&["a"]));
        assert_eq!(one.selected_bytes, 1_048_576, "physical bytes selected once");
        assert_eq!(one.estimated_reclaimable_bytes, 0, "external link keeps blocks");
        assert_eq!(one.shared_bytes, 1_048_576);
        let two = set.summarize_selection(&ids(&["a", "b"]));
        assert_eq!(two.selected_bytes, 1_048_576, "hardlink object counted once");
        assert_eq!(two.estimated_reclaimable_bytes, 1_048_576);
        assert_eq!(two.shared_bytes, 0);
        assert_eq!(two.files_selected, 2);
    }

    #[test]
    fn clone_group_is_counted_once_and_partial_selection_stays_conservative() {
        let obj = |ino: u64| PhysicalObjectId {
            dev: 1,
            ino,
            ino_hi: 0,
            nlink: 1,
            clone_group: Some("clone-stream-1".to_string()),
            clone_refs: 2,
            sharing_unknown: false,
            allocated_known: true,
        };
        let a = file_candidate("a", CandidateModule::Dupes, "/Users/x/a.bin", 4_194_304, Some(obj(101)));
        let b = file_candidate("b", CandidateModule::Dupes, "/Users/x/b.bin", 4_194_304, Some(obj(102)));
        let set = GlobalCandidateSet::from_candidates(vec![a, b]);
        let one = set.summarize_selection(&ids(&["a"]));
        assert_eq!(one.selected_bytes, 4_194_304);
        assert_eq!(one.shared_bytes, 4_194_304);
        assert_eq!(one.estimated_reclaimable_bytes, 0);
        let two = set.summarize_selection(&ids(&["a", "b"]));
        assert_eq!(two.selected_bytes, 4_194_304, "clone stream counted once");
        assert_eq!(two.estimated_reclaimable_bytes, 4_194_304);
    }

    #[test]
    fn duplicate_keep_path_and_parent_containing_keep_are_blocked() {
        let keep = "/Users/x/keep.bin";
        let mut copy = file_candidate("copy", CandidateModule::Dupes, "/Users/x/copy.bin", 2048, None);
        copy.duplicate_group = Some("g1".into());
        copy.keep_path = Some(keep.into());
        let keep_cand = file_candidate("keep", CandidateModule::Dupes, keep, 2048, None);
        let mut parent = dir_candidate("parent", CandidateModule::Smart, "/Users/x", 9999);
        parent.default_selected = true;
        let set = GlobalCandidateSet::from_candidates(vec![copy, keep_cand, parent]);
        let keep_summary = set.summarize_selection(&ids(&["keep"]));
        assert_eq!(keep_summary.selected_bytes, 0);
        assert!(keep_summary.blocked_candidates.iter().any(|b| b.contains("keep_copy")));
        assert_eq!(keep_summary.eligible_bytes, 2048, "parent containing keep is not eligible");
        let parent_summary = set.summarize_selection(&ids(&["parent"]));
        assert_eq!(parent_summary.selected_bytes, 0);
        assert!(parent_summary.blocked_candidates.iter().any(|b| b.contains("keep_copy")));
        assert_eq!(parent_summary.recommended_bytes, 2048, "recommended excludes keep-containing parent");
        let copy_summary = set.summarize_selection(&ids(&["copy"]));
        assert_eq!(copy_summary.selected_bytes, 2048);
    }

    #[test]
    fn merged_module_aliases_select_the_same_candidate_and_ineligible_is_not_selected() {
        let dev = file_candidate("dev-1", CandidateModule::Developer, "/w/target/debug/app", 2_000_000, None);
        let large = file_candidate("large-1", CandidateModule::Large, "/w/target/debug/app", 2_000_000, None);
        let mut ineligible = file_candidate("no", CandidateModule::Smart, "/Users/x/no.bin", 1024, None);
        ineligible.eligible = false;
        let set = GlobalCandidateSet::from_candidates(vec![dev, large, ineligible]);
        let by_alias = set.summarize_selection(&ids(&["large-1"]));
        assert_eq!(by_alias.selected_bytes, 2_000_000);
        assert_eq!(by_alias.estimated_reclaimable_bytes, 2_000_000);
        let blocked = set.summarize_selection(&ids(&["no"]));
        assert_eq!(blocked.selected_bytes, 0);
        assert!(blocked.blocked_candidates.iter().any(|b| b.contains("ineligible")));
        assert_eq!(blocked.eligible_bytes, 2_000_000, "ineligible candidate excluded from eligible");
    }

    #[test]
    fn unknown_or_estimated_sharing_is_never_claimed_reclaimable() {
        let obj = PhysicalObjectId {
            dev: 1,
            ino: 77,
            ino_hi: 0,
            nlink: 1,
            clone_group: None,
            clone_refs: 1,
            sharing_unknown: true,
            allocated_known: true,
        };
        let c = file_candidate("u", CandidateModule::Large, "/Users/x/u.bin", 8192, Some(obj));
        let set = GlobalCandidateSet::from_candidates(vec![c]);
        let s = set.summarize_selection(&ids(&["u"]));
        assert_eq!(s.selected_bytes, 8192);
        assert_eq!(s.unknown_bytes, 8192);
        assert_eq!(s.estimated_reclaimable_bytes, 0);
        assert_eq!(s.confidence, "unknown");
    }
}
