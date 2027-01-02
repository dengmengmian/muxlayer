//! Production adapter for the unified cleanup candidate registry (R9 Batch A
//! Final v2 / A3.5). Every cleanup source (Developer, Smart, Large, Dupes)
//! maps its real results into `CleanupCandidate`, is merged by normalized path
//! with conservative protection/risk/keep semantics, and is accounted once by
//! physical object identity.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use muxlayer_cleanup::candidates::{
    CandidateAccounting, CandidateKind, CandidateModule, CandidatePlanHint, CleanupCandidate,
    GlobalAccounting, GlobalCandidateSet, PhysicalObjectId, ProtectionState, Recoverability,
    RiskLevel,
};
use muxlayer_cleanup::dupes::{DupCopy, DupGroup};
use muxlayer_cleanup::large::LargeFile;
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rules::SmartItem;
use muxlayer_cleanup::types::{Candidate as DevCandidate, ScanIdentity};
use muxlayer_cleanup::util::fnv1a_hex;

use crate::errors::AppError;

use super::fileplans::{create_file_plan, FilePlanItemSpec, FilePlanView};
use super::manager::CleanupManager;
use super::shared::CleanupShared;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalCandidatesView {
    pub candidates: Vec<CleanupCandidate>,
    pub accounting: GlobalAccounting,
    pub selected_ids: Vec<String>,
    /// Source module -> raw candidate count before merge.
    pub source_counts: BTreeMap<String, u64>,
    pub loaded_sources: Vec<String>,
}

fn risk_from_str(risk: &str) -> RiskLevel {
    match risk.to_ascii_lowercase().as_str() {
        "high" => RiskLevel::High,
        "medium" => RiskLevel::Medium,
        _ => RiskLevel::Low,
    }
}

fn policy_state(policy: &ProtectionPolicy, path: &str) -> ProtectionState {
    let p = std::path::Path::new(path);
    if policy.is_protected(p).is_some() || policy.is_excluded(p) {
        ProtectionState::Protected
    } else {
        ProtectionState::Allowed
    }
}

pub fn candidate_from_smart(item: &SmartItem, policy: &ProtectionPolicy) -> CleanupCandidate {
    let protected_by_rule = item.protected || item.blocked;
    let protection = if protected_by_rule {
        ProtectionState::Protected
    } else {
        policy_state(policy, &item.path)
    };
    let eligible = item.selectable && protection == ProtectionState::Allowed && !item.blocked;
    let kind = if item.kind == "dir" {
        CandidateKind::Dir
    } else {
        CandidateKind::File
    };
    let allocated = item.allocated_bytes;
    let object = if kind == CandidateKind::File {
        item.scan_identity.as_ref().map(|id| PhysicalObjectId {
            dev: id.dev,
            ino: id.ino,
            ino_hi: id.ino_hi,
            nlink: 1,
            clone_group: None,
            clone_refs: 1,
            // Smart items do not carry link count/clone metadata, so a file
            // candidate cannot prove its blocks are exclusive to this path.
            sharing_unknown: true,
            allocated_known: item.size_known,
        })
    } else {
        None
    };
    CleanupCandidate {
        candidate_id: format!("smart:{}", item.id),
        source_modules: vec![CandidateModule::Smart],
        matched_rules: vec![item.rule_id.clone()],
        path: item.path.clone(),
        kind,
        risk: risk_from_str(&item.risk),
        protection,
        recoverability: Recoverability::Recoverable,
        default_selected: item.default_selected && eligible,
        eligible,
        contains_protected: false,
        duplicate_group: None,
        keep_path: None,
        object,
        plan: Some(CandidatePlanHint {
            source: "smart".to_string(),
            title: item.name.clone(),
            rule_id: item.rule_id.clone(),
            category: item.category.clone(),
            tier: item.tier.clone(),
            reason: item.reason.clone(),
            evidence: item.evidence.clone(),
            allow_system_paths: false,
            app_bundle_id: if matches!(
                item.guard.as_str(),
                "app_not_running" | "browser_not_running"
            ) {
                item.app_bundle_id.clone()
            } else {
                None
            },
            app_must_be_stopped: matches!(
                item.guard.as_str(),
                "app_not_running" | "browser_not_running"
            ) && item.app_bundle_id.is_some(),
            scan_identity: item.scan_identity,
            ..Default::default()
        }),
        accounting: CandidateAccounting {
            logical_bytes: item.logical_bytes,
            allocated_bytes: allocated,
            attributed_bytes: allocated,
            shared_bytes: 0,
            unknown_bytes: if item.size_known {
                0
            } else {
                item.logical_bytes
            },
            estimated_reclaimable_bytes: if eligible && item.size_known {
                allocated
            } else {
                0
            },
            files: item.files.max(1),
            confidence: if item.size_known && item.accessible {
                "observed".to_string()
            } else {
                "unknown".to_string()
            },
        },
    }
}

pub fn candidate_from_large(file: &LargeFile, policy: &ProtectionPolicy) -> CleanupCandidate {
    let protection = if file.protected {
        ProtectionState::Protected
    } else {
        policy_state(policy, &file.path)
    };
    let eligible = file.selectable && protection == ProtectionState::Allowed;
    let allocated = file.blocks.saturating_mul(512);
    let allocated_known = file.blocks > 0 || file.logical_bytes == 0;
    CleanupCandidate {
        candidate_id: format!("large:{}", file.id),
        source_modules: vec![CandidateModule::Large],
        matched_rules: vec![],
        path: file.path.clone(),
        kind: CandidateKind::File,
        risk: RiskLevel::Medium,
        protection,
        recoverability: Recoverability::Recoverable,
        default_selected: false,
        eligible,
        contains_protected: false,
        duplicate_group: None,
        keep_path: None,
        object: Some(PhysicalObjectId {
            dev: file.dev,
            ino: file.ino,
            ino_hi: file.ino_hi,
            nlink: file.nlink.max(1),
            clone_group: None,
            clone_refs: 1,
            sharing_unknown: !allocated_known,
            allocated_known,
        }),
        plan: Some(CandidatePlanHint {
            source: "large_files".to_string(),
            title: file.name.clone(),
            rule_id: "large.file.v1".to_string(),
            category: file.file_type.clone(),
            tier: "E".to_string(),
            reason: "cleanup.large.why.selected".to_string(),
            evidence: "large_file_user_selection".to_string(),
            scan_identity: Some(ScanIdentity {
                dev: file.dev,
                ino: file.ino,
                ino_hi: file.ino_hi,
                size: file.logical_bytes,
                blocks: file.blocks,
                mtime_ms: file.mtime_ms,
                regular: true,
            }),
            ..Default::default()
        }),
        accounting: CandidateAccounting {
            logical_bytes: file.logical_bytes,
            allocated_bytes: if allocated_known { allocated } else { 0 },
            attributed_bytes: if allocated_known { allocated } else { 0 },
            shared_bytes: 0,
            unknown_bytes: if allocated_known {
                0
            } else {
                file.logical_bytes
            },
            estimated_reclaimable_bytes: if eligible && allocated_known {
                allocated
            } else {
                0
            },
            files: 1,
            confidence: if allocated_known {
                "observed".to_string()
            } else {
                "unknown".to_string()
            },
        },
    }
}

pub fn candidate_from_dupe_copy(
    group: &DupGroup,
    copy: &DupCopy,
    keep_path: &str,
    policy: &ProtectionPolicy,
) -> CleanupCandidate {
    let protection = policy_state(policy, &copy.path);
    let is_keep = copy.recommended_keep || copy.path == keep_path;
    let eligible = copy.selectable && !is_keep && protection == ProtectionState::Allowed;
    let allocated = copy.allocated_bytes;
    let nlink = copy.identity.nlink.max(1);
    let estimated = if eligible && nlink <= 1 { allocated } else { 0 };
    CleanupCandidate {
        candidate_id: format!("dupes:{}:{}", group.id, fnv1a_hex(&[copy.path.as_str()])),
        source_modules: vec![CandidateModule::Dupes],
        matched_rules: vec![format!("dup.size.{}", group.size_bytes)],
        path: copy.path.clone(),
        kind: CandidateKind::File,
        risk: RiskLevel::Medium,
        protection,
        recoverability: Recoverability::Recoverable,
        default_selected: false,
        eligible,
        contains_protected: false,
        duplicate_group: Some(group.id.clone()),
        keep_path: Some(keep_path.to_string()),
        object: Some(PhysicalObjectId {
            dev: copy.identity.dev,
            ino: copy.identity.ino,
            ino_hi: copy.identity.ino_hi,
            nlink,
            clone_group: None,
            clone_refs: 1,
            sharing_unknown: false,
            allocated_known: true,
        }),
        plan: Some(CandidatePlanHint {
            source: "duplicates".to_string(),
            title: copy.name.clone(),
            rule_id: "duplicate.file.v1".to_string(),
            category: "duplicates".to_string(),
            tier: "E".to_string(),
            reason: "cleanup.duplicates.why.copy".to_string(),
            evidence: "full_sha256_content_match".to_string(),
            scan_identity: Some(ScanIdentity {
                dev: copy.identity.dev,
                ino: copy.identity.ino,
                ino_hi: copy.identity.ino_hi,
                size: copy.identity.size,
                blocks: copy.identity.blocks,
                mtime_ms: copy.identity.mtime_ns.div_euclid(1_000_000),
                regular: copy.identity.regular,
            }),
            group_id: Some(group.id.clone()),
            keep_path: Some(keep_path.to_string()),
            keep_identity: group
                .copies
                .iter()
                .find(|c| c.path == keep_path)
                .map(|c| c.identity.clone()),
            sha256: Some(group.sha256.clone()),
            copy_identity: Some(copy.identity.clone()),
            ..Default::default()
        }),
        accounting: CandidateAccounting {
            logical_bytes: copy.size_bytes,
            allocated_bytes: allocated,
            attributed_bytes: allocated,
            shared_bytes: if nlink > 1 { allocated } else { 0 },
            unknown_bytes: 0,
            estimated_reclaimable_bytes: estimated,
            files: 1,
            confidence: if group.clone_uncertain {
                "estimated".to_string()
            } else {
                "observed".to_string()
            },
        },
    }
}

pub fn candidate_from_dev(item: &DevCandidate, policy: &ProtectionPolicy) -> CleanupCandidate {
    let path = item.unit_path.clone();
    let protection = policy_state(policy, &path);
    let eligible = protection == ProtectionState::Allowed && item.reclaimable_bytes > 0;
    let allocated = item.allocated_bytes;
    CleanupCandidate {
        candidate_id: format!("dev:{}", item.id),
        source_modules: vec![CandidateModule::Developer],
        matched_rules: vec![format!("dev.{}", item.profile_label)],
        path,
        kind: CandidateKind::Dir,
        risk: RiskLevel::Medium,
        protection,
        recoverability: Recoverability::Recoverable,
        default_selected: item.default_selected && eligible,
        eligible,
        contains_protected: false,
        duplicate_group: None,
        keep_path: None,
        object: None,
        plan: Some(CandidatePlanHint {
            source: "dev".to_string(),
            title: item.unit_name.clone(),
            rule_id: format!("dev.{}", item.profile_label),
            category: "developer".to_string(),
            tier: "E".to_string(),
            reason: "cleanup.dev.why.selected".to_string(),
            evidence: item.evidence_level.clone(),
            dev_candidate: Some(item.clone()),
            ..Default::default()
        }),
        accounting: CandidateAccounting {
            logical_bytes: item.logical_bytes,
            allocated_bytes: allocated,
            attributed_bytes: allocated,
            shared_bytes: item.shared_hardlink_bytes.min(allocated),
            unknown_bytes: 0,
            estimated_reclaimable_bytes: if eligible { item.reclaimable_bytes } else { 0 },
            files: item.files,
            confidence: if item.evidence_level == "heuristic" {
                "estimated".to_string()
            } else {
                "observed".to_string()
            },
        },
    }
}

struct Collected {
    raw: Vec<CleanupCandidate>,
    source_counts: BTreeMap<String, u64>,
    loaded_sources: Vec<String>,
}

fn collect_real_candidates(
    shared: &CleanupShared,
    manager: &CleanupManager,
) -> Result<Collected, AppError> {
    let policy = shared.try_policy_now()?;
    let mut raw = Vec::new();
    let mut source_counts = BTreeMap::new();
    let mut loaded_sources = Vec::new();

    if let Some(items) = super::smart_api::all_items(shared) {
        let n = items.len() as u64;
        for item in &items {
            raw.push(candidate_from_smart(item, &policy));
        }
        source_counts.insert("smart".to_string(), n);
        loaded_sources.push("smart".to_string());
    }
    if let Some(files) = super::largej::all_files(shared) {
        let n = files.len() as u64;
        for file in &files {
            raw.push(candidate_from_large(file, &policy));
        }
        source_counts.insert("large".to_string(), n);
        loaded_sources.push("large".to_string());
    }
    if let Some(groups) = super::dupesj::all_groups(shared) {
        let mut n = 0u64;
        for group in &groups {
            let keep_path = group
                .copies
                .get(group.keep_index)
                .map(|c| c.path.clone())
                .unwrap_or_default();
            for copy in &group.copies {
                raw.push(candidate_from_dupe_copy(group, copy, &keep_path, &policy));
                n += 1;
            }
        }
        source_counts.insert("dupes".to_string(), n);
        loaded_sources.push("dupes".to_string());
    }
    if let Some(snapshot) = manager.current_snapshot() {
        let n = snapshot.candidates.len() as u64;
        for item in snapshot.candidates.values() {
            raw.push(candidate_from_dev(item, &policy));
        }
        source_counts.insert("dev".to_string(), n);
        loaded_sources.push("dev".to_string());
    }
    Ok(Collected {
        raw,
        source_counts,
        loaded_sources,
    })
}

/// Build the merged candidate view and accounting for the stored (or supplied)
/// selection. Provisional/incomplete module results are never included: each
/// adapter only exposes the last completed result (`state == "completed"`).
pub fn global_candidates_view(
    shared: &CleanupShared,
    manager: &CleanupManager,
    selection_override: Option<Vec<String>>,
) -> Result<GlobalCandidatesView, AppError> {
    if let Some(ids) = selection_override {
        if let Ok(mut guard) = shared.global_selection.lock() {
            *guard = ids;
        }
    }
    let selected_ids = shared
        .global_selection
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let collected = collect_real_candidates(shared, manager)?;
    let set = GlobalCandidateSet::from_candidates(collected.raw);
    let accounting = set.summarize_selection(&selected_ids);
    Ok(GlobalCandidatesView {
        candidates: set.candidates().to_vec(),
        accounting,
        selected_ids,
        source_counts: collected.source_counts,
        loaded_sources: collected.loaded_sources,
    })
}

/// Build the authoritative unified cleanup plan from the current global
/// candidate registry and a selected candidate-id set. Every item is mapped
/// through its backend-only plan hint; developer artifacts are revalidated
/// with the same Cargo-lock/git/toolchain checks as the developer pipeline
/// (and revalidated again immediately before quarantine in `fileplans`).
pub fn create_global_plan(
    manager: &std::sync::Arc<CleanupManager>,
    selected_ids: Vec<String>,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    if selected_ids.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要清理的项目"));
    }
    let collected = collect_real_candidates(shared, manager)?;
    let set = GlobalCandidateSet::from_candidates(collected.raw);
    let mut blocked: Vec<String> = Vec::new();
    let retained = set.selected_candidates(&selected_ids, &mut blocked);
    if !blocked.is_empty() {
        return Err(AppError::new(
            "PROTECTED",
            format!("所选项目包含受保护或不可清理的内容：{}", blocked.join(", ")),
        ));
    }
    if retained.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "所选候选不在当前全局候选集中"));
    }
    let mut specs: Vec<FilePlanItemSpec> = Vec::with_capacity(retained.len());
    for cand in retained {
        let hint = cand.plan.clone().ok_or_else(|| {
            AppError::new(
                "PLAN_REVALIDATION_FAILED",
                format!("候选缺少计划来源信息：{}", cand.path),
            )
        })?;
        if let Some(dev) = hint.dev_candidate.as_ref() {
            manager
                .validate_global_dev_candidate(dev)
                .map_err(|(code, reason)| {
                    AppError::new(code, format!("开发者资产校验失败：{reason}"))
                })?;
        }
        specs.push(FilePlanItemSpec {
            id: cand.candidate_id.clone(),
            title: hint.title.clone(),
            path: cand.path.clone(),
            source: hint.source.clone(),
            rule_id: hint.rule_id.clone(),
            category: hint.category.clone(),
            risk: match cand.risk {
                RiskLevel::High => "high".to_string(),
                RiskLevel::Medium => "medium".to_string(),
                RiskLevel::Low => "low".to_string(),
            },
            tier: hint.tier.clone(),
            reason: hint.reason.clone(),
            evidence: hint.evidence.clone(),
            mode: "quarantine".to_string(),
            allow_system_paths: hint.allow_system_paths,
            app_bundle_id: hint.app_bundle_id.clone(),
            app_path: None,
            app_must_be_stopped: hint.app_must_be_stopped,
            group_id: hint.group_id.clone(),
            group_keep: match (
                hint.keep_path.as_ref(),
                hint.keep_identity.as_ref(),
                hint.sha256.as_ref(),
            ) {
                (Some(path), Some(identity), Some(sha)) => Some(
                    muxlayer_cleanup::dupes::DupKeepRef {
                        path: path.clone(),
                        identity: identity.clone(),
                        sha256: sha.clone(),
                        size_bytes: identity.size,
                    },
                ),
                _ => None,
            },
            sha256: hint.sha256.clone(),
            copy_identity: hint.copy_identity.clone(),
            scan_identity: hint.scan_identity,
            entry: None,
            dev_candidate: hint.dev_candidate.clone(),
        });
    }
    let notes = vec![
        "统一清理计划来自全局候选中心；受保护项、保留副本与父目录重叠在选择时已被合并或阻断"
            .to_string(),
        "所有项目移入 MuxLayer 隔离区（可恢复，不立即释放空间），执行前会重新校验身份与保护规则"
            .to_string(),
    ];
    create_file_plan(shared, "global", "统一清理", specs, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxlayer_cleanup::types::{FileIdentity, ScanIdentity};

    fn policy() -> ProtectionPolicy {
        ProtectionPolicy::new(&[], &[])
    }

    fn smart(path: &str, rule: &str, allocated: u64) -> SmartItem {
        SmartItem {
            id: format!("id-{path}"),
            rule_id: rule.to_string(),
            rule_version: 1,
            category: "cache".to_string(),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            path: path.to_string(),
            kind: "dir".to_string(),
            tier: "A".to_string(),
            risk: "low".to_string(),
            evidence: "rule_path".to_string(),
            confidence: "certain".to_string(),
            default_selected: true,
            batch_allowed: true,
            selectable: true,
            recoverable: true,
            action: "quarantine".to_string(),
            size_known: true,
            accessible: true,
            allocated_bytes: allocated,
            logical_bytes: allocated,
            files: 1,
            mtime_ms: Some(1),
            scan_identity: None,
            reason: "r".to_string(),
            impact: "i".to_string(),
            guard: "user_confirm".to_string(),
            app_bundle_id: None,
            blocked: false,
            blocked_reason: None,
            protected: false,
            notes: vec![],
        }
    }

    fn large(path: &str, alloc: u64) -> LargeFile {
        LargeFile {
            id: format!("large-{path}"),
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            dir: "/d".to_string(),
            root: "/".to_string(),
            size_bytes: alloc,
            logical_bytes: alloc,
            mtime_ms: 1,
            file_type: "other".to_string(),
            extension: "bin".to_string(),
            protected: false,
            protected_reasons: vec![],
            warning_tags: vec![],
            selectable: true,
            dev: 1,
            ino: 99,
            ino_hi: 0,
            nlink: 1,
            blocks: alloc / 512,
        }
    }

    fn dup_group() -> DupGroup {
        let identity = |_path: &str, ino: u64, nlink: u64| FileIdentity {
            dev: 1,
            ino,
            ino_hi: 0,
            size: 4096,
            mtime_ns: 1,
            nlink,
            blocks: 8,
            regular: true,
        };
        DupGroup {
            id: "g1".to_string(),
            sha256: "aa".to_string(),
            size_bytes: 4096,
            total_logical_bytes: 8192,
            total_allocated_bytes: 8192,
            reclaimable_estimated_bytes: 4096,
            clone_uncertain: true,
            keep_index: 0,
            copies: vec![
                DupCopy {
                    path: "/data/a.bin".to_string(),
                    name: "a.bin".to_string(),
                    dir: "/data".to_string(),
                    size_bytes: 4096,
                    allocated_bytes: 4096,
                    mtime_ms: 1,
                    identity: identity("/data/a.bin", 10, 1),
                    warning_tags: vec![],
                    hardlink_paths: vec![],
                    selectable: true,
                    recommended_keep: true,
                },
                DupCopy {
                    path: "/data/b.bin".to_string(),
                    name: "b.bin".to_string(),
                    dir: "/data".to_string(),
                    size_bytes: 4096,
                    allocated_bytes: 4096,
                    mtime_ms: 2,
                    identity: identity("/data/b.bin", 11, 1),
                    warning_tags: vec![],
                    hardlink_paths: vec![],
                    selectable: true,
                    recommended_keep: false,
                },
            ],
        }
    }

    #[test]
    fn cross_module_same_path_merges_conservatively_and_counts_once() {
        let p = policy();
        let mut a = candidate_from_smart(
            &smart("/home/user/Caches/foo", "smart.app_cache.v1", 4096),
            &p,
        );
        let mut b = candidate_from_large(&large("/home/user/Caches/foo", 4096), &p);
        // Force different source ids for the same path.
        a.candidate_id = "smart:a".into();
        a.path = "/home/user/Caches/foo".into();
        b.candidate_id = "large:b".into();
        b.path = "/home/user/Caches/foo".into();
        let set = GlobalCandidateSet::from_candidates(vec![a, b]);
        assert_eq!(set.candidates().len(), 1);
        let merged = &set.candidates()[0];
        assert_eq!(merged.source_modules.len(), 2);
        assert!(merged.source_modules.contains(&CandidateModule::Smart));
        assert!(merged.source_modules.contains(&CandidateModule::Large));
        assert_eq!(merged.accounting.allocated_bytes, 4096);
        let acct = set.summarize_selection(&["large:b".to_string(), "smart:a".to_string()]);
        assert_eq!(acct.selected_candidates, 1);
        assert_eq!(acct.selected_bytes, 4096);
        assert_eq!(acct.estimated_reclaimable_bytes, 4096);
    }

    #[test]
    fn duplicate_keep_copy_is_blocked_and_parent_dir_blocks_keep_path() {
        let p = policy();
        let group = dup_group();
        let keep = group.copies[0].path.clone();
        let keep_cand = candidate_from_dupe_copy(&group, &group.copies[0], &keep, &p);
        let copy_cand = candidate_from_dupe_copy(&group, &group.copies[1], &keep, &p);
        let parent = candidate_from_smart(&smart("/data", "smart.leftovers.v1", 4096), &p);
        let set = GlobalCandidateSet::from_candidates(vec![
            keep_cand.clone(),
            copy_cand.clone(),
            parent.clone(),
        ]);
        // Selecting the keep copy or its parent is blocked; selecting the
        // removable copy succeeds.
        let acct = set.summarize_selection(&[keep_cand.candidate_id.clone()]);
        assert_eq!(acct.selected_bytes, 0);
        assert_eq!(acct.estimated_reclaimable_bytes, 0);
        let acct = set.summarize_selection(&[parent.candidate_id.clone()]);
        assert_eq!(acct.selected_bytes, 0);
        assert!(!acct.blocked_candidates.is_empty());
        let acct = set.summarize_selection(&[copy_cand.candidate_id.clone()]);
        assert_eq!(acct.selected_bytes, 4096);
        assert_eq!(acct.estimated_reclaimable_bytes, 4096);
    }

    #[test]
    fn smart_file_with_identity_never_claims_exclusive_reclaimable_bytes() {
        let p = policy();
        let mut item = smart("/home/user/Caches/foo.bin", "smart.app_cache.v1", 4096);
        item.kind = "file".to_string();
        item.scan_identity = Some(ScanIdentity {
            dev: 1,
            ino: 77,
            ino_hi: 0,
            size: 4096,
            blocks: 8,
            mtime_ms: 1,
            regular: true,
        });
        let cand = candidate_from_smart(&item, &p);
        assert_eq!(
            cand.object.as_ref().map(|o| o.sharing_unknown),
            Some(true),
            "smart items lack nlink/clone evidence and must stay conservatively shared"
        );
        let set = GlobalCandidateSet::from_candidates(vec![cand.clone()]);
        let acct = set.summarize_selection(&[cand.candidate_id.clone()]);
        assert_eq!(acct.selected_bytes, 4096);
        assert_eq!(acct.unknown_bytes, 4096);
        assert_eq!(acct.estimated_reclaimable_bytes, 0);
        assert_eq!(acct.confidence, "unknown");
    }

    #[test]
    fn external_hardlink_is_shared_not_promised_reclaimable() {
        let p = policy();
        let group = dup_group();
        let keep = group.copies[0].path.clone();
        let mut copy = group.copies[1].clone();
        copy.identity.nlink = 2; // another link exists outside the selection
        let cand = candidate_from_dupe_copy(&group, &copy, &keep, &p);
        let set = GlobalCandidateSet::from_candidates(vec![cand.clone()]);
        let acct = set.summarize_selection(&[cand.candidate_id.clone()]);
        assert_eq!(acct.selected_bytes, 4096);
        assert_eq!(acct.estimated_reclaimable_bytes, 0);
        assert_eq!(acct.shared_bytes, 4096);
    }
}
