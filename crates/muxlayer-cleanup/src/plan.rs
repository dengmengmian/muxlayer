//! Immutable cleanup plans and execution-time revalidation.
//!
//! A plan is created only from backend-owned scan candidates. Invalid IDs are
//! rejected, zero selection is rejected, duplicates are deduped, and every
//! selected candidate is rechecked (protection, authorization, cargo config,
//! lock identity/state, exact unit snapshot) at plan creation and again right
//! before deletion. Revalidation can only shrink or block — it never adds an
//! item that was not selected.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::fs_safety::{probe_lock, unit_snapshot, LockState};
use crate::protection::ProtectionPolicy;
use crate::rustmod::{display_path, path_within_roots, probe_project, RustBase};
use crate::types::{Candidate, Plan, PlanError, PlanItem, PlanSkip, PlanState, PlanTotals};

pub type MetadataCache = HashMap<String, RustBase>;

#[derive(Debug, Clone)]
pub struct PlanSkipReason {
    pub code: &'static str,
    pub reason: String,
}

impl PlanSkipReason {
    fn new(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            code,
            reason: reason.into(),
        }
    }
}

pub struct RevalidateOptions<'a> {
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub cargo_verified: bool,
}

fn metadata_check(candidate: &Candidate, cache: &mut MetadataCache) -> Result<(), PlanSkipReason> {
    let key = candidate.manifest_path.clone();
    if !cache.contains_key(&key) {
        let manifest = Path::new(&candidate.manifest_path);
        let cwd = manifest
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| Path::new(&candidate.workspace_root).to_path_buf());
        let base = probe_project(&cwd, manifest);
        cache.insert(key.clone(), base);
    }
    let base = &cache[&key];
    if let Some(err) = &base.error {
        return Err(PlanSkipReason::new(
            "BUILD_STATE_UNKNOWN",
            format!("无法重新确认 Cargo 构建目录：{err}"),
        ));
    }
    let target = base.target_dir.as_ref().map(|p| display_path(p));
    let build = base.build_dir.as_ref().map(|p| display_path(p));
    let workspace = display_path(&base.workspace_root);
    if target.as_deref() != Some(candidate.target_dir.as_str())
        || build.as_deref() != Some(candidate.build_dir.as_str())
        || workspace != candidate.workspace_root
    {
        return Err(PlanSkipReason::new(
            "DIR_CHANGED",
            "Cargo 配置的构建目录已变化，需要重新扫描",
        ));
    }
    Ok(())
}

fn lock_check(candidate: &Candidate, expected_profile_dir: &str) -> Result<(), PlanSkipReason> {
    if Path::new(&candidate.profile_dir).to_str() != Some(expected_profile_dir) {
        return Err(PlanSkipReason::new("DIR_CHANGED", "Profile 目录不一致"));
    }
    let lock_path = Path::new(&candidate.lock.path);
    if lock_path.parent().map(display_path).as_deref() != Some(expected_profile_dir) {
        return Err(PlanSkipReason::new("DIR_CHANGED", "构建锁路径异常"));
    }
    match probe_lock(Path::new(&candidate.profile_dir)) {
        LockState::Idle(id) => {
            if id.dev != candidate.lock.identity.dev || id.ino != candidate.lock.identity.ino {
                return Err(PlanSkipReason::new(
                    "BUILD_STATE_UNKNOWN",
                    "Cargo 构建锁已被替换，状态未知",
                ));
            }
        }
        LockState::Building => {
            return Err(PlanSkipReason::new("BUILD_IN_PROGRESS", "目标正在构建中"));
        }
        LockState::Unknown(message) => {
            return Err(PlanSkipReason::new(
                "BUILD_STATE_UNKNOWN",
                format!("无法确认构建状态：{message}"),
            ));
        }
    }
    if candidate.build_dir != candidate.target_dir {
        let Some(target_lock) = &candidate.target_lock else {
            return Err(PlanSkipReason::new(
                "BUILD_STATE_UNKNOWN",
                "缺少目标目录构建锁快照，无法确认状态",
            ));
        };
        let target_profile = Path::new(&target_lock.path)
            .parent()
            .map(display_path)
            .unwrap_or_default();
        if target_profile.is_empty()
            || !Path::new(&target_profile)
                .starts_with(display_path(Path::new(&candidate.target_dir)))
        {
            return Err(PlanSkipReason::new("DIR_CHANGED", "目标目录构建锁路径异常"));
        }
        match probe_lock(Path::new(&target_profile)) {
            LockState::Idle(id) => {
                if id.dev != target_lock.identity.dev || id.ino != target_lock.identity.ino {
                    return Err(PlanSkipReason::new(
                        "BUILD_STATE_UNKNOWN",
                        "目标目录 Cargo 构建锁已被替换，状态未知",
                    ));
                }
            }
            LockState::Building => {
                return Err(PlanSkipReason::new("BUILD_IN_PROGRESS", "目标正在构建中"));
            }
            LockState::Unknown(message) => {
                return Err(PlanSkipReason::new(
                    "BUILD_STATE_UNKNOWN",
                    format!("无法确认目标目录构建状态：{message}"),
                ));
            }
        }
    }
    Ok(())
}

/// Full revalidation of one candidate. Used at plan creation and at execute.
pub fn revalidate_candidate(
    candidate: &Candidate,
    opts: &RevalidateOptions<'_>,
    cache: &mut MetadataCache,
) -> Result<(), PlanSkipReason> {
    let profile_dir = Path::new(&candidate.profile_dir);
    let unit_path = Path::new(&candidate.unit_path);
    if !path_within_roots(profile_dir, opts.authorized_roots)
        || !path_within_roots(unit_path, opts.authorized_roots)
        || !path_within_roots(Path::new(&candidate.target_dir), opts.authorized_roots)
        || !path_within_roots(Path::new(&candidate.build_dir), opts.authorized_roots)
    {
        return Err(PlanSkipReason::new(
            "PATH_NOT_ALLOWED",
            "目标已不在授权扫描范围内",
        ));
    }
    if !profile_dir.starts_with(Path::new(&candidate.build_dir))
        || profile_dir == Path::new(&candidate.build_dir)
    {
        return Err(PlanSkipReason::new(
            "DIR_CHANGED",
            "Profile 目录不在构建目录内",
        ));
    }
    if let Some(reason) = opts.policy.candidate_block_reason(profile_dir, unit_path) {
        return Err(PlanSkipReason::new(
            "PROTECTED",
            format!("命中保护规则：{reason}"),
        ));
    }
    if let Some(project_dir) = Path::new(&candidate.manifest_path).parent() {
        if let Some(reason) = opts.policy.is_protected(project_dir) {
            return Err(PlanSkipReason::new(
                "PROTECTED",
                format!("命中保护规则：{reason}"),
            ));
        }
    }
    if !opts.cargo_verified || !crate::rustmod::is_verified_cargo_version(&candidate.cargo_version)
    {
        return Err(PlanSkipReason::new(
            "BUILD_STATE_UNKNOWN",
            "未验证的 Cargo 版本，暂不开放清理",
        ));
    }
    metadata_check(candidate, cache)?;
    lock_check(candidate, &candidate.profile_dir)?;
    match unit_snapshot(unit_path) {
        Ok(snapshot) => {
            if snapshot != candidate.snapshot {
                return Err(PlanSkipReason::new(
                    "DIR_CHANGED",
                    "增量缓存内容已变化，需要重新扫描",
                ));
            }
        }
        Err(e) => {
            return Err(PlanSkipReason::new(
                "DIR_CHANGED",
                format!("增量缓存结构已变化：{}", e.message),
            ));
        }
    }
    Ok(())
}

pub struct CreatePlanInput<'a> {
    pub plan_id: &'a str,
    pub scan_id: &'a str,
    pub generation: u64,
    pub confirm_token: &'a str,
    pub selected_ids: &'a [String],
    pub candidates: &'a HashMap<String, Candidate>,
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub now_ms: i64,
    pub ttl_ms: i64,
    pub cargo_verified: bool,
}

fn static_code(code: &str) -> &'static str {
    match code {
        "PROTECTED" => "PROTECTED",
        "BUILD_IN_PROGRESS" => "BUILD_IN_PROGRESS",
        "BUILD_STATE_UNKNOWN" => "BUILD_STATE_UNKNOWN",
        "DIR_CHANGED" => "DIR_CHANGED",
        "PATH_NOT_ALLOWED" => "PATH_NOT_ALLOWED",
        "PERMISSION_DENIED" => "PERMISSION_DENIED",
        "CLEANUP_PLAN_INVALID_ITEM" => "CLEANUP_PLAN_INVALID_ITEM",
        _ => "BUILD_STATE_UNKNOWN",
    }
}

pub fn create_plan(input: &CreatePlanInput<'_>) -> Result<Plan, PlanError> {
    if input.selected_ids.is_empty() {
        return Err(PlanError::new("EMPTY_SELECTION", "未选择任何清理对象"));
    }
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut ordered: Vec<&Candidate> = Vec::new();
    for id in input.selected_ids {
        if !seen.insert(id.as_str()) {
            continue;
        }
        let Some(candidate) = input.candidates.get(id) else {
            return Err(PlanError::new(
                "CLEANUP_PLAN_INVALID_ITEM",
                format!("候选对象不存在或已失效：{id}"),
            ));
        };
        ordered.push(candidate);
    }
    let opts = RevalidateOptions {
        policy: input.policy,
        authorized_roots: input.authorized_roots,
        cargo_verified: input.cargo_verified,
    };
    let mut cache: MetadataCache = HashMap::new();
    let mut items: Vec<PlanItem> = Vec::new();
    let mut skipped: Vec<PlanSkip> = Vec::new();
    let mut freed_bytes = 0u64;
    for candidate in ordered {
        match revalidate_candidate(candidate, &opts, &mut cache) {
            Ok(()) => {
                freed_bytes = freed_bytes.saturating_add(candidate.reclaimable_bytes);
                items.push(PlanItem {
                    candidate: candidate.clone(),
                });
            }
            Err(skip) => {
                skipped.push(PlanSkip {
                    candidate_id: candidate.id.clone(),
                    project_name: candidate.project_name.clone(),
                    path: candidate.unit_path.clone(),
                    reason_code: skip.code.to_string(),
                    reason: skip.reason,
                });
            }
        }
    }
    if items.is_empty() {
        let first = skipped
            .first()
            .map(|s| static_code(&s.reason_code))
            .unwrap_or("EMPTY_SELECTION");
        let message = skipped
            .first()
            .map(|s| s.reason.clone())
            .unwrap_or_else(|| "所选对象当前不可清理".to_string());
        return Err(PlanError::new(first, message));
    }
    let item_count = items.len();
    Ok(Plan {
        id: input.plan_id.to_string(),
        scan_id: input.scan_id.to_string(),
        generation: input.generation,
        created_at_ms: input.now_ms,
        expires_at_ms: input.now_ms.saturating_add(input.ttl_ms),
        confirm_token: input.confirm_token.to_string(),
        totals: PlanTotals {
            item_count,
            freed_bytes,
        },
        items,
        skipped,
        state: PlanState::Pending,
    })
}

/// In-memory plan registry enforcing one-shot execution and expiry.
pub struct PlanStore {
    plans: HashMap<String, Plan>,
    max: usize,
}

impl Default for PlanStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PlanStore {
    pub fn new() -> Self {
        Self {
            plans: HashMap::new(),
            max: 20,
        }
    }

    pub fn insert(&mut self, plan: Plan) {
        if self.plans.len() >= self.max && !self.plans.contains_key(&plan.id) {
            if let Some(oldest) = self
                .plans
                .values()
                .min_by_key(|p| p.created_at_ms)
                .map(|p| p.id.clone())
            {
                self.plans.remove(&oldest);
            }
        }
        self.plans.insert(plan.id.clone(), plan);
    }

    pub fn get(&self, id: &str) -> Option<&Plan> {
        self.plans.get(id)
    }

    pub fn remove(&mut self, id: &str) {
        self.plans.remove(id);
    }

    /// CAS Pending -> Running. Returns an immutable snapshot of the plan for
    /// execution. Missing/expired plans are rejected; a second call for the
    /// same plan is rejected as already executed.
    pub fn begin_execute(&mut self, id: &str, token: &str, now_ms: i64) -> Result<Plan, PlanError> {
        let Some(plan) = self.plans.get_mut(id) else {
            return Err(PlanError::new(
                "PLAN_EXPIRED",
                "清理计划不存在或已失效，请重新扫描后生成计划",
            ));
        };
        if plan.state == PlanState::Pending && now_ms > plan.expires_at_ms {
            plan.state = PlanState::Expired;
        }
        match plan.state {
            PlanState::Pending => {}
            PlanState::Expired => {
                return Err(PlanError::new(
                    "PLAN_EXPIRED",
                    "清理计划已过期，请重新扫描后生成计划",
                ));
            }
            _ => {
                return Err(PlanError::new(
                    "PLAN_ALREADY_EXECUTED",
                    "该计划已执行，不能重复执行",
                ));
            }
        }
        if token != plan.confirm_token {
            return Err(PlanError::new("INVALID_INPUT", "确认凭据不匹配"));
        }
        let snapshot = plan.clone();
        plan.state = PlanState::Running;
        Ok(snapshot)
    }

    pub fn finish(&mut self, id: &str, status: PlanState) {
        if let Some(plan) = self.plans.get_mut(id) {
            plan.state = status;
        }
    }

    /// Mark plans left Running by an interrupted process as expired.
    pub fn mark_interrupted(&mut self) {
        for plan in self.plans.values_mut() {
            if plan.state == PlanState::Running {
                plan.state = PlanState::RecoveryRequired;
            }
        }
    }
}
