//! Verified executor: holds Cargo's `.cargo-lock` for each affected profile
//! during deletion, revalidates every plan item right before acting, deletes
//! only the exact snapshotted incremental session directories via the
//! fd-relative safery primitives, and reports honest per-item outcomes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::fs_safety::{
    acquire_lock, delete_unit, volume_available_bytes, DeleteOutcome, LockError, LockGuard,
};
use crate::plan::{revalidate_candidate, MetadataCache, PlanSkipReason, RevalidateOptions};
use crate::platform::meta_dev;
use crate::protection::ProtectionPolicy;
use crate::types::{
    Candidate, ExecProgress, ExecReport, ExecTotals, ItemOutcome, OutcomeStatus, Plan, PlanError,
    PlanState,
};

pub struct ExecuteOptions<'a> {
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub cancel: &'a dyn Fn() -> bool,
    pub now_ms: i64,
    pub cargo_verified: bool,
    pub progress: &'a mut dyn FnMut(ExecProgress),
}

#[derive(Default)]
struct Counters {
    done: usize,
    completed: usize,
    partially: usize,
    skipped: usize,
    blocked: usize,
    failed: usize,
    cancelled: usize,
    freed: u64,
}

impl Counters {
    fn count(&mut self, outcome: &ItemOutcome) {
        self.done += 1;
        match outcome.status {
            OutcomeStatus::Completed => self.completed += 1,
            OutcomeStatus::PartiallyCompleted => {
                self.partially += 1;
                self.completed += 0;
            }
            OutcomeStatus::Skipped => self.skipped += 1,
            OutcomeStatus::Blocked => self.blocked += 1,
            OutcomeStatus::Failed => self.failed += 1,
            OutcomeStatus::Cancelled => self.cancelled += 1,
        }
        self.freed = self.freed.saturating_add(outcome.freed_bytes);
    }
}

fn base_outcome(candidate: &Candidate, status: OutcomeStatus) -> ItemOutcome {
    ItemOutcome {
        candidate_id: candidate.id.clone(),
        project_id: candidate.project_id.clone(),
        project_name: candidate.project_name.clone(),
        profile_label: candidate.profile_label.clone(),
        triple: candidate.triple.clone(),
        unit_path: candidate.unit_path.clone(),
        profile_dir: candidate.profile_dir.clone(),
        status,
        reason_code: None,
        reason: None,
        freed_bytes: 0,
        planned_bytes: candidate.reclaimable_bytes,
        allocated_bytes: candidate.allocated_bytes,
        files_deleted: 0,
        files_remaining: candidate.files,
        shared_hardlink_bytes: 0,
    }
}

fn skipped_from_reason(candidate: &Candidate, skip: PlanSkipReason) -> ItemOutcome {
    let status = if skip.code == "PERMISSION_DENIED" {
        OutcomeStatus::Blocked
    } else {
        OutcomeStatus::Skipped
    };
    let mut out = base_outcome(candidate, status);
    out.reason_code = Some(skip.code.to_string());
    out.reason = Some(skip.reason);
    out
}

fn cancelled_outcome(candidate: &Candidate) -> ItemOutcome {
    let mut out = base_outcome(candidate, OutcomeStatus::Cancelled);
    out.reason_code = Some("CANCELLED".to_string());
    out.reason = Some("清理已取消，此对象未处理".to_string());
    out
}

fn from_delete(candidate: &Candidate, outcome: DeleteOutcome) -> ItemOutcome {
    let mut out = base_outcome(candidate, outcome.status);
    out.reason_code = outcome.reason_code;
    out.reason = outcome.reason;
    out.freed_bytes = outcome.freed_bytes;
    out.shared_hardlink_bytes = outcome.shared_hardlink_bytes;
    out.files_deleted = outcome.files_deleted;
    out.files_remaining = outcome.files_remaining;
    out
}

fn lock_matches(candidate: &Candidate, first: &Candidate) -> bool {
    // A group is deleted while only `first`'s locks are held; every member must
    // therefore reference exactly the same lock file path and identity.
    if candidate.lock.path != first.lock.path || candidate.lock.identity != first.lock.identity {
        return false;
    }
    match (&candidate.target_lock, &first.target_lock) {
        (Some(a), Some(b)) => a.path == b.path && a.identity == b.identity,
        (None, None) => true,
        _ => false,
    }
}

fn acquire_group_locks(first: &Candidate) -> Result<Vec<LockGuard>, PlanSkipReason> {
    let mut requests: Vec<(&str, &crate::types::FileIdentity)> =
        vec![(first.lock.path.as_str(), &first.lock.identity)];
    if first.build_dir != first.target_dir {
        let Some(target_lock) = &first.target_lock else {
            return Err(PlanSkipReason {
                code: "BUILD_STATE_UNKNOWN",
                reason: "缺少目标目录构建锁快照，无法确认状态".to_string(),
            });
        };
        requests.push((target_lock.path.as_str(), &target_lock.identity));
    }
    requests.sort_by(|a, b| a.0.cmp(b.0));
    let mut guards: Vec<LockGuard> = Vec::new();
    for (path, identity) in requests {
        match acquire_lock(Path::new(path), identity) {
            Ok(guard) => guards.push(guard),
            Err(LockError::Busy) => {
                return Err(PlanSkipReason {
                    code: "BUILD_IN_PROGRESS",
                    reason: "目标正在构建中，已跳过（未删除任何文件）".to_string(),
                });
            }
            Err(LockError::IdentityMismatch(msg)) => {
                return Err(PlanSkipReason {
                    code: "BUILD_STATE_UNKNOWN",
                    reason: format!("构建锁身份不一致：{msg}"),
                });
            }
            Err(LockError::Missing(msg)) => {
                return Err(PlanSkipReason {
                    code: "BUILD_STATE_UNKNOWN",
                    reason: format!("构建锁缺失：{msg}"),
                });
            }
            Err(LockError::Io(msg)) => {
                return Err(PlanSkipReason {
                    code: "BUILD_STATE_UNKNOWN",
                    reason: format!("无法获取构建锁：{msg}"),
                });
            }
        }
    }
    Ok(guards)
}

pub fn execute_plan(plan: &Plan, opts: &mut ExecuteOptions<'_>) -> Result<ExecReport, PlanError> {
    if plan.state != PlanState::Pending {
        return Err(PlanError::new(
            "PLAN_ALREADY_EXECUTED",
            "该计划已执行或已失效，不能重复执行",
        ));
    }
    if plan.items.is_empty() {
        return Err(PlanError::new("INVALID_INPUT", "清理计划为空"));
    }
    if plan.is_expired(opts.now_ms) {
        return Err(PlanError::new(
            "PLAN_EXPIRED",
            "清理计划已过期，请重新扫描后生成计划",
        ));
    }
    let total = plan.items.len();
    let mut outcomes: Vec<Option<ItemOutcome>> = vec![None; total];

    // Volume free-space sampling per distinct device (reference only).
    let mut volumes: HashMap<u64, (PathBuf, u64)> = HashMap::new();
    for item in &plan.items {
        let p = Path::new(&item.candidate.profile_dir);
        if let Ok(meta) = std::fs::metadata(p) {
            let dev = meta_dev(&meta);
            if let std::collections::hash_map::Entry::Vacant(entry) = volumes.entry(dev) {
                if let Some(avail) = volume_available_bytes(p) {
                    entry.insert((p.to_path_buf(), avail));
                }
            }
        }
    }
    let before_total: Option<u64> = if volumes.is_empty() {
        None
    } else {
        Some(volumes.values().map(|(_, a)| *a).sum())
    };

    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, item) in plan.items.iter().enumerate() {
        let key = item.candidate.profile_dir.clone();
        if !groups.contains_key(&key) {
            group_order.push(key.clone());
        }
        groups.entry(key).or_default().push(idx);
    }

    let mut counters = Counters::default();
    let mut user_cancelled = false;
    let mut cache = MetadataCache::new();
    let revalidate_opts = RevalidateOptions {
        policy: opts.policy,
        authorized_roots: opts.authorized_roots,
        cargo_verified: opts.cargo_verified,
    };

    for key in group_order {
        let indices = groups[&key].clone();
        let mut eligible: Vec<usize> = Vec::new();
        for idx in indices {
            let candidate = &plan.items[idx].candidate;
            if (opts.cancel)() {
                user_cancelled = true;
                let outcome = cancelled_outcome(candidate);
                counters.count(&outcome);
                outcomes[idx] = Some(outcome);
                continue;
            }
            match revalidate_candidate(candidate, &revalidate_opts, &mut cache) {
                Ok(()) => eligible.push(idx),
                Err(skip) => {
                    let outcome = skipped_from_reason(candidate, skip);
                    counters.count(&outcome);
                    outcomes[idx] = Some(outcome);
                }
            }
        }
        if eligible.is_empty() {
            // Emit progress for skipped items in this group.
            let current_project = outcomes
                .iter()
                .flatten()
                .last()
                .map(|o| o.project_name.clone());
            (opts.progress)(ExecProgress {
                plan_id: plan.id.clone(),
                done_items: counters.done,
                total_items: total,
                completed_items: counters.completed + counters.partially,
                skipped_items: counters.skipped + counters.blocked,
                failed_items: counters.failed,
                freed_bytes: counters.freed,
                current_project,
                current_path: None,
            });
            continue;
        }
        let first_candidate = &plan.items[eligible[0]].candidate;
        match acquire_group_locks(first_candidate) {
            Err(skip) => {
                for idx in eligible {
                    let candidate = &plan.items[idx].candidate;
                    let outcome = skipped_from_reason(candidate, skip.clone());
                    counters.count(&outcome);
                    outcomes[idx] = Some(outcome);
                }
                (opts.progress)(ExecProgress {
                    plan_id: plan.id.clone(),
                    done_items: counters.done,
                    total_items: total,
                    completed_items: counters.completed + counters.partially,
                    skipped_items: counters.skipped + counters.blocked,
                    failed_items: counters.failed,
                    freed_bytes: counters.freed,
                    current_project: Some(first_candidate.project_name.clone()),
                    current_path: None,
                });
            }
            Ok(guards) => {
                for idx in eligible {
                    let candidate = &plan.items[idx].candidate;
                    let outcome = if (opts.cancel)() {
                        user_cancelled = true;
                        cancelled_outcome(candidate)
                    } else if !lock_matches(candidate, first_candidate) {
                        let mut o = base_outcome(candidate, OutcomeStatus::Skipped);
                        o.reason_code = Some("BUILD_STATE_UNKNOWN".to_string());
                        o.reason = Some("构建锁快照不一致，已跳过".to_string());
                        o
                    } else {
                        let delete = delete_unit(
                            Path::new(&candidate.unit_path),
                            &candidate.snapshot,
                            opts.cancel,
                        );
                        if delete.cancelled {
                            user_cancelled = true;
                        }
                        from_delete(candidate, delete)
                    };
                    counters.count(&outcome);
                    (opts.progress)(ExecProgress {
                        plan_id: plan.id.clone(),
                        done_items: counters.done,
                        total_items: total,
                        completed_items: counters.completed + counters.partially,
                        skipped_items: counters.skipped + counters.blocked,
                        failed_items: counters.failed,
                        freed_bytes: counters.freed,
                        current_project: Some(candidate.project_name.clone()),
                        current_path: Some(candidate.unit_path.clone()),
                    });
                    outcomes[idx] = Some(outcome);
                }
                drop(guards);
            }
        }
    }

    let outcomes: Vec<ItemOutcome> = outcomes
        .into_iter()
        .enumerate()
        .map(|(idx, o)| o.unwrap_or_else(|| cancelled_outcome(&plan.items[idx].candidate)))
        .collect();

    let mut totals = ExecTotals {
        total,
        processed: outcomes.len(),
        ..Default::default()
    };
    for o in &outcomes {
        match o.status {
            OutcomeStatus::Completed => totals.completed += 1,
            OutcomeStatus::PartiallyCompleted => totals.partially_completed += 1,
            OutcomeStatus::Skipped => totals.skipped += 1,
            OutcomeStatus::Blocked => totals.blocked += 1,
            OutcomeStatus::Failed => totals.failed += 1,
            OutcomeStatus::Cancelled => totals.cancelled += 1,
        }
        totals.freed_bytes = totals.freed_bytes.saturating_add(o.freed_bytes);
        totals.planned_bytes = totals.planned_bytes.saturating_add(o.planned_bytes);
        totals.shared_hardlink_bytes = totals
            .shared_hardlink_bytes
            .saturating_add(o.shared_hardlink_bytes);
        match o.status {
            OutcomeStatus::Skipped | OutcomeStatus::Blocked | OutcomeStatus::Cancelled => {
                totals.skipped_bytes = totals.skipped_bytes.saturating_add(o.planned_bytes);
            }
            OutcomeStatus::Failed => {
                totals.failed_bytes = totals.failed_bytes.saturating_add(o.planned_bytes);
            }
            _ => {}
        }
    }
    totals.deleted_count = totals.completed + totals.partially_completed;

    // After sampling (reference only; other processes / snapshots may affect it).
    let mut after_total: Option<u64> = None;
    if !volumes.is_empty() {
        let mut sum = 0u64;
        let mut all_ok = true;
        for (path, _) in volumes.values() {
            match volume_available_bytes(path) {
                Some(avail) => sum = sum.saturating_add(avail),
                None => {
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            after_total = Some(sum);
        }
    }
    totals.volume_before_bytes = before_total;
    totals.volume_after_bytes = after_total;
    totals.observed_volume_delta_bytes = match (before_total, after_total) {
        (Some(b), Some(a)) => Some(a as i64 - b as i64),
        _ => None,
    };

    let status = if user_cancelled {
        PlanState::Cancelled
    } else if totals.completed + totals.partially_completed == total
        && totals.partially_completed == 0
    {
        PlanState::Completed
    } else if totals.completed > 0 || totals.partially_completed > 0 {
        PlanState::PartiallyCompleted
    } else if totals.failed > 0
        && totals.skipped == 0
        && totals.blocked == 0
        && totals.cancelled == 0
    {
        PlanState::Failed
    } else if totals.failed == 0
        && totals.skipped == 0
        && totals.blocked == 0
        && totals.cancelled == 0
    {
        PlanState::Completed
    } else {
        PlanState::PartiallyCompleted
    };

    (opts.progress)(ExecProgress {
        plan_id: plan.id.clone(),
        done_items: total,
        total_items: total,
        completed_items: totals.completed + totals.partially_completed,
        skipped_items: totals.skipped + totals.blocked,
        failed_items: totals.failed,
        freed_bytes: totals.freed_bytes,
        current_project: None,
        current_path: None,
    });

    Ok(ExecReport {
        plan_id: plan.id.clone(),
        status,
        started_at_ms: opts.now_ms,
        finished_at_ms: opts.now_ms,
        outcomes,
        totals,
    })
}
