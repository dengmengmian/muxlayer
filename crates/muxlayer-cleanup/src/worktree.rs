//! Read-only Git worktree analysis.
//!
//! R1 never removes worktrees, prunes registrations or deletes branches. Git
//! is invoked with explicit argument arrays, a sanitized environment
//! (`GIT_OPTIONAL_LOCKS=0`, no inherited `GIT_DIR`/`GIT_*` overrides, fsmonitor
//! disabled), hard timeouts and no shell. Paths outside the authorized dev
//! roots are never inspected beyond Git's own worktree registry output.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::accounting::summarize_dir_fast;
use crate::proc::CmdOutput;
use crate::protection::ProtectionPolicy;
use crate::rustmod::stable_id;
use crate::types::{
    BuildState, IgnoredEntry, IntegrationLevel, Project, ProjectKind, WorktreeInfo,
};

const GIT_TIMEOUT_MS: u64 = 5_000;
pub(crate) const GIT_TIMEOUT_MS_PUB: u64 = GIT_TIMEOUT_MS;

fn git_env() -> Vec<(OsString, OsString)> {
    let mut env = Vec::new();
    for key in ["PATH", "HOME", "TMPDIR", "USER", "LOGNAME"] {
        if let Some(value) = std::env::var_os(key) {
            env.push((OsString::from(key), value));
        }
    }
    env.push((OsString::from("LC_ALL"), OsString::from("C")));
    env.push((OsString::from("GIT_OPTIONAL_LOCKS"), OsString::from("0")));
    env.push((OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0")));
    env.push((OsString::from("GIT_PAGER"), OsString::from("cat")));
    env.push((
        OsString::from("GIT_ASKPASS"),
        OsString::from("/usr/bin/false"),
    ));
    env.push((
        OsString::from("SSH_ASKPASS"),
        OsString::from("/usr/bin/false"),
    ));
    env.push((OsString::from("GIT_SSH_COMMAND"), OsString::from("false")));
    env.push((
        OsString::from("GIT_PROTOCOL_FROM_USER"),
        OsString::from("0"),
    ));
    // Never load user/system Git config or system attributes: repository-owned
    // filter/fsmonitor/external programs must not be executed by read-only
    // probes. Repository-local filters are additionally neutralised below.
    env.push((
        OsString::from("GIT_CONFIG_GLOBAL"),
        OsString::from("/dev/null"),
    ));
    env.push((OsString::from("GIT_CONFIG_NOSYSTEM"), OsString::from("1")));
    env.push((OsString::from("GIT_ATTR_NOSYSTEM"), OsString::from("1")));
    env
}

fn resolve_config_path(base: &Path, value: &str) -> PathBuf {
    let p = Path::new(value.trim());
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn worktree_config_paths(cwd: &Path) -> Vec<PathBuf> {
    let dotgit = cwd.join(".git");
    let Ok(meta) = fs::symlink_metadata(&dotgit) else {
        return Vec::new();
    };
    let (git_dir, common_dir) = if meta.file_type().is_dir() {
        (dotgit.clone(), dotgit)
    } else if meta.file_type().is_file() {
        let Ok(text) = fs::read_to_string(&dotgit) else {
            return Vec::new();
        };
        if text.len() > 4096 {
            return Vec::new();
        }
        let Some(gitdir) = text
            .lines()
            .find_map(|l| l.trim().strip_prefix("gitdir:").map(|s| s.trim()))
        else {
            return Vec::new();
        };
        let resolved = resolve_config_path(cwd, gitdir);
        let canonical = crate::rustmod::canon_path(&resolved);
        let mut common = canonical.clone();
        if let Ok(rel) = fs::read_to_string(canonical.join("commondir")) {
            if rel.len() <= 4096 {
                if let Some(line) = rel.lines().next() {
                    common = crate::rustmod::canon_path(&resolve_config_path(&canonical, line));
                }
            }
        }
        (canonical, common)
    } else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let gd_config = git_dir.join("config");
    if gd_config.is_file() {
        out.push(gd_config);
    }
    let common_config = common_dir.join("config");
    if common_config.is_file() && !out.contains(&common_config) {
        out.push(common_config);
    }
    out
}

fn parse_config_section(inner: &str) -> (String, String) {
    let inner = inner.trim();
    if let Some(quote) = inner.find('"') {
        let sec = inner[..quote].trim().to_string();
        let sub = inner[quote + 1..].trim().trim_end_matches('"').to_string();
        return (sec, sub);
    }
    if let Some((a, b)) = inner.split_once('.') {
        return (a.trim().to_string(), b.trim().to_string());
    }
    (inner.to_string(), String::new())
}

fn collect_filter_names(
    path: &Path,
    out: &mut std::collections::BTreeSet<String>,
    depth: usize,
    budget: &mut usize,
) {
    if depth > 4 || *budget == 0 || out.len() >= 64 {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if !meta.file_type().is_file() || meta.len() > 64 * 1024 {
        return;
    }
    *budget -= 1;
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let mut in_include = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let (sec, sub) = parse_config_section(&line[1..line.len() - 1]);
            in_include =
                sec.eq_ignore_ascii_case("include") || sec.eq_ignore_ascii_case("includeif");
            if sec.eq_ignore_ascii_case("filter") && !sub.is_empty() && sub.len() <= 128 {
                out.insert(sub);
            }
            continue;
        }
        if in_include {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("path") {
                let inc = resolve_config_path(path.parent().unwrap_or(path), value);
                collect_filter_names(&inc, out, depth + 1, budget);
            }
        }
    }
}

fn local_filter_driver_names(cwd: &Path) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    let mut budget = 32usize;
    for cfg in worktree_config_paths(cwd) {
        collect_filter_names(&cfg, &mut names, 0, &mut budget);
    }
    names.into_iter().collect()
}

fn run_git_c(
    args: &[&str],
    cwd: Option<&Path>,
    timeout_ms: u64,
    cancel: Option<&dyn Fn() -> bool>,
) -> CmdOutput {
    let mut full: Vec<OsString> = Vec::new();
    if let Some(cwd) = cwd {
        for name in local_filter_driver_names(cwd) {
            for (key, value) in [
                (format!("filter.{name}.clean"), "cat"),
                (format!("filter.{name}.smudge"), "cat"),
                (format!("filter.{name}.process"), ""),
                (format!("filter.{name}.required"), "false"),
            ] {
                full.push(OsString::from("-c"));
                full.push(OsString::from(format!("{key}={value}")));
            }
        }
    }
    full.extend([
        OsString::from("-c"),
        OsString::from("core.fsmonitor=false"),
        OsString::from("-c"),
        OsString::from("core.hooksPath=/dev/null"),
        OsString::from("-c"),
        OsString::from("core.untrackedCache=false"),
        OsString::from("-c"),
        OsString::from("core.quotepath=false"),
        OsString::from("-c"),
        OsString::from("gc.auto=0"),
        OsString::from("-c"),
        OsString::from("maintenance.auto=false"),
        OsString::from("-c"),
        OsString::from("core.pager=cat"),
    ]);
    full.extend(args.iter().map(OsString::from));
    let existing = crate::proc::capture_context();
    let reason = if existing.reason.is_empty() {
        "git_worktree".to_string()
    } else {
        existing.reason
    };
    let repository_id = existing.repository_id.or_else(|| {
        cwd.map(|c| crate::proc::anonymous_id("repo", &c.to_string_lossy()))
    });
    crate::proc::with_process_fields(
        &reason,
        existing.project_id,
        repository_id,
        existing.rule_id,
        || {
            crate::proc::run_command_cancellable(
                std::ffi::OsStr::new("/usr/bin/git"),
                &full,
                cwd,
                &git_env(),
                Duration::from_millis(timeout_ms),
                8 * 1024 * 1024,
                cancel,
            )
        },
    )
}

fn run_git(args: &[&str], cwd: Option<&Path>, timeout_ms: u64) -> CmdOutput {
    run_git_c(args, cwd, timeout_ms, None)
}

pub(crate) fn run_git_command(
    args: &[&str],
    cwd: Option<&Path>,
    timeout_ms: u64,
    cancel: Option<&dyn Fn() -> bool>,
) -> CmdOutput {
    run_git_c(args, cwd, timeout_ms, cancel)
}

/// Read-only git helper that observes scan cancellation; only kills its own child.
pub(crate) fn git_ok_cancel(
    args: &[&str],
    cwd: &Path,
    cancel: &dyn Fn() -> bool,
) -> Option<String> {
    let out = run_git_c(args, Some(cwd), GIT_TIMEOUT_MS, Some(cancel));
    if out.ok() {
        Some(out.stdout_lossy().trim().to_string())
    } else {
        None
    }
}

fn git_version() -> Option<(u32, u32)> {
    static VERSION: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *VERSION.get_or_init(|| {
        let out = run_git(&["--version"], None, 3_000);
        if !out.ok() {
            return None;
        }
        let text = out.stdout_lossy();
        let mut parts = text.split_whitespace();
        if parts.next()? != "git" || parts.next()? != "version" {
            return None;
        }
        let version = parts.next()?;
        let mut nums = version.split('.');
        let major = nums.next()?.parse::<u32>().ok()?;
        let minor = nums.next()?.parse::<u32>().ok()?;
        Some((major, minor))
    })
}

/// One raw `git status --ignored` entry (directories collapsed by Git are
/// kept as a single path; classification against verified regenerable roots
/// happens after project analysis).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawIgnored {
    pub path: String,
    /// Protection-policy hit on the path itself (permanent protection).
    pub rule_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RawWorktree {
    pub path: PathBuf,
    pub repo_root: PathBuf,
    pub repo_name: String,
    pub repository_id: String,
    pub common_git_dir: String,
    pub git_dir: String,
    pub name: String,
    pub branch: Option<String>,
    pub branch_full: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    pub locked: bool,
    pub locked_reason: Option<String>,
    pub detached: bool,
    pub prunable: bool,
    pub dirty_count: u32,
    pub staged_count: u32,
    pub untracked_count: u32,
    pub conflicted_count: u32,
    pub ignored_items: Vec<RawIgnored>,
    pub untracked_protected: Vec<IgnoredEntry>,
    pub integration: IntegrationLevel,
    pub integration_evidence: String,
    pub base_ref: Option<String>,
    pub outside_roots: bool,
    pub accessible: bool,
    pub git_status_unknown: bool,
    pub active_agent: String,
    pub active_state: String,
    pub protected_reasons: Vec<String>,
    pub has_submodule: bool,
}

#[derive(Debug, Clone)]
pub struct RawRepo {
    pub root: PathBuf,
    pub name: String,
    pub worktrees: Vec<RawWorktree>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedWorktree {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub locked: Option<String>,
    pub prunable: Option<String>,
}

pub(crate) fn parse_worktree_records(bytes: &[u8]) -> Vec<ParsedWorktree> {
    let mut entries: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for part in bytes.split(|b| *b == 0) {
        if part.is_empty() {
            if !cur.is_empty() {
                entries.push(std::mem::take(&mut cur));
            }
            continue;
        }
        cur.push(String::from_utf8_lossy(part).to_string());
    }
    if !cur.is_empty() {
        entries.push(cur);
    }
    let mut out = Vec::new();
    for entry in entries {
        let mut parsed = ParsedWorktree::default();
        for line in entry {
            if let Some(rest) = line.strip_prefix("worktree ") {
                parsed.path = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("HEAD ") {
                parsed.head = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("branch ") {
                parsed.branch = Some(rest.trim().to_string());
            } else if line == "detached" {
                parsed.detached = true;
            } else if let Some(rest) = line.strip_prefix("locked") {
                parsed.locked = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("prunable") {
                parsed.prunable = Some(rest.trim().to_string());
            }
        }
        if !parsed.path.is_empty() {
            out.push(parsed);
        }
    }
    out
}

fn parse_worktree_records_plain(text: &str) -> Vec<ParsedWorktree> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let mut parsed = ParsedWorktree::default();
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("worktree ") {
                parsed.path = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("HEAD ") {
                parsed.head = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("branch ") {
                parsed.branch = Some(rest.trim().to_string());
            } else if line == "detached" {
                parsed.detached = true;
            } else if let Some(rest) = line.strip_prefix("locked") {
                parsed.locked = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("prunable") {
                parsed.prunable = Some(rest.trim().to_string());
            }
        }
        if !parsed.path.is_empty() {
            out.push(parsed);
        }
    }
    out
}

fn is_safe_relative(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains('\0')
        && rel.split('/').all(|seg| seg != ".." && seg != ".")
}

fn protected_entry_size(worktree: &Path, rel: &str) -> (u64, u64) {
    if !is_safe_relative(rel) {
        return (0, 0);
    }
    let full = worktree.join(rel);
    let Ok(meta) = fs::symlink_metadata(&full) else {
        return (0, 0);
    };
    if meta.file_type().is_file() {
        let size = meta.len();
        let alloc = crate::platform::meta_blocks(&meta).saturating_mul(512);
        (alloc, size)
    } else if meta.file_type().is_dir() {
        let summary = summarize_dir_fast(&full);
        (summary.size.allocated_bytes, summary.size.logical_bytes)
    } else {
        (0, 0)
    }
}

struct StatusSummary {
    dirty: u32,
    staged: u32,
    untracked: u32,
    conflicted: u32,
    ignored_items: Vec<RawIgnored>,
    untracked_protected: Vec<IgnoredEntry>,
}

fn parse_status_z(bytes: &[u8], worktree: &Path, policy: &ProtectionPolicy) -> StatusSummary {
    let mut dirty = 0u32;
    let mut staged = 0u32;
    let mut untracked = 0u32;
    let mut conflicted = 0u32;
    let mut ignored_items: Vec<RawIgnored> = Vec::new();
    let mut untracked_protected: Vec<IgnoredEntry> = Vec::new();
    for record in bytes.split(|b| *b == 0) {
        if record.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(record);
        if line.starts_with("# ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("? ") {
            untracked += 1;
            if policy.is_protected(&worktree.join(rest)).is_some() {
                let (alloc, size) = protected_entry_size(worktree, rest);
                let name = rest.rsplit('/').next().unwrap_or(rest).to_string();
                untracked_protected.push(IgnoredEntry {
                    path: rest.to_string(),
                    name,
                    allocated_bytes: alloc,
                    size_bytes: size,
                    protected: true,
                    reason: Some("受保护的本地文件（未跟踪）".to_string()),
                    class: "protected".to_string(),
                });
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("! ") {
            let trimmed = rest.trim_end_matches('/');
            let rule_reason = is_safe_relative(trimmed)
                .then(|| policy.is_protected(&worktree.join(trimmed)))
                .flatten();
            if !trimmed.is_empty() {
                ignored_items.push(RawIgnored {
                    path: trimmed.to_string(),
                    rule_reason,
                });
            }
            continue;
        }
        if line.starts_with('1') || line.starts_with('2') {
            let mut parts = line.split([' ', '\t']);
            let _kind = parts.next();
            let xy = parts.next().unwrap_or("..");
            let bytes = xy.as_bytes();
            let x = bytes.first().copied().unwrap_or(b'.');
            let y = bytes.get(1).copied().unwrap_or(b'.');
            if x != b'.' {
                staged += 1;
            }
            if y != b'.' {
                dirty += 1;
            }
            continue;
        }
        if line.starts_with('u') {
            conflicted += 1;
            staged += 1;
            dirty += 1;
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
    }
    StatusSummary {
        dirty,
        staged,
        untracked,
        conflicted,
        ignored_items,
        untracked_protected,
    }
}

#[derive(Clone)]
struct BaseChoice {
    rev: String,
    display: String,
}

fn pick_base(worktree: &Path, cancel: &dyn Fn() -> bool) -> Option<BaseChoice> {
    if let Some(origin_head) = git_ok_cancel(
        &["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"],
        worktree,
        cancel,
    ) {
        if !origin_head.is_empty()
            && git_ok_cancel(
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{origin_head}^{{commit}}"),
                ],
                worktree,
                cancel,
            )
            .is_some()
        {
            return Some(BaseChoice {
                rev: origin_head.clone(),
                display: origin_head,
            });
        }
    }
    for name in ["main", "master"] {
        if git_ok_cancel(
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ],
            worktree,
            cancel,
        )
        .is_some()
        {
            return Some(BaseChoice {
                rev: format!("refs/heads/{name}"),
                display: name.to_string(),
            });
        }
    }
    None
}

fn determine_integration(
    worktree: &Path,
    branch_full: &Option<String>,
    base_choice: Option<BaseChoice>,
    cancel: &dyn Fn() -> bool,
) -> (IntegrationLevel, String, Option<String>) {
    let Some(branch) = branch_full else {
        return (
            IntegrationLevel::Unknown,
            "分离 HEAD（detached）或无分支信息".to_string(),
            None,
        );
    };
    let Some(base) = base_choice else {
        return (
            IntegrationLevel::Unknown,
            "无法确定基准分支（无 origin/HEAD、main 或 master）".to_string(),
            None,
        );
    };
    if branch == &base.rev {
        return (
            IntegrationLevel::Integrated,
            format!("当前分支即基准分支（{}）", base.display),
            Some(base.display),
        );
    }
    let out = run_git_c(
        &["merge-base", "--is-ancestor", branch, &base.rev],
        Some(worktree),
        GIT_TIMEOUT_MS,
        Some(cancel),
    );
    if out.spawn_error.is_some() || out.timed_out {
        return (
            IntegrationLevel::Unknown,
            "无法确认合并状态（git 命令失败或超时）".to_string(),
            Some(base.display),
        );
    }
    match out.status {
        Some(0) => (
            IntegrationLevel::Integrated,
            format!("分支尖端是 {} 的祖先（ancestry，明确已集成）", base.display),
            Some(base.display),
        ),
        Some(1) => {
            // Suspect content-only evidence. Never upgrades to integrated.
            if let (Some(t1), Some(t2)) = (
                git_ok_cancel(
                    &["rev-parse", &format!("{branch}^{{tree}}")],
                    worktree,
                    cancel,
                ),
                git_ok_cancel(
                    &["rev-parse", &format!("{}^{{tree}}", base.rev)],
                    worktree,
                    cancel,
                ),
            ) {
                if !t1.is_empty() && t1 == t2 {
                    return (
                        IntegrationLevel::Suspect,
                        format!(
                            "树对象与 {} 一致（仅内容证据，需人工审查，不自动处理）",
                            base.display
                        ),
                        Some(base.display),
                    );
                }
            }
            if let Some(cherry) = git_ok_cancel(&["cherry", &base.rev, branch], worktree, cancel) {
                let lines: Vec<&str> = cherry
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect();
                if !lines.is_empty() && lines.iter().all(|l| l.starts_with('-')) {
                    return (
                        IntegrationLevel::Suspect,
                        format!(
                            "patch-id 与 {} 上的提交等价（仅内容证据，需人工审查，不自动处理）",
                            base.display
                        ),
                        Some(base.display),
                    );
                }
            }
            (
                IntegrationLevel::Unmerged,
                format!("存在未合并到 {} 的提交", base.display),
                Some(base.display),
            )
        }
        _ => (
            IntegrationLevel::Unknown,
            "无法确认合并状态（git merge-base 失败）".to_string(),
            Some(base.display),
        ),
    }
}

fn resolve_path(cwd: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    crate::rustmod::canon_path(&joined)
}

/// Resolve the worktree git dir from the `.git` file without spawning git.
fn worktree_git_dir(path: &Path, common_git_dir: &Path, is_main: bool) -> String {
    if is_main {
        return crate::rustmod::display_path(common_git_dir);
    }
    let dot_git = path.join(".git");
    if let Ok(meta) = fs::symlink_metadata(&dot_git) {
        if meta.file_type().is_file() && meta.len() <= 4096 {
            if let Ok(text) = fs::read_to_string(&dot_git) {
                if let Some(rest) = text.lines().find_map(|l| l.trim().strip_prefix("gitdir:")) {
                    return crate::rustmod::display_path(&resolve_path(path, rest.trim()));
                }
            }
        }
    }
    String::new()
}

fn active_task_for(path: &str, tasks: &[(PathBuf, String)]) -> Option<String> {
    let wt = crate::protection::lexical_normalize(Path::new(path));
    for (task_path, label) in tasks {
        let tp = crate::protection::lexical_normalize(task_path);
        let related = crate::rustmod::path_within_roots(&wt, std::slice::from_ref(&tp))
            || crate::rustmod::path_within_roots(&tp, std::slice::from_ref(&wt));
        if related {
            return Some(label.clone());
        }
    }
    None
}

/// Resolve the common git directory statically when possible (no subprocess).
fn static_common_git_dir(dir: &Path) -> Option<PathBuf> {
    let key = static_repo_common_key(dir);
    let path = PathBuf::from(key);
    if path.is_dir() {
        Some(path)
    } else {
        None
    }
}

fn resolve_head_ref(git_dir: &Path, refname: &str) -> Option<String> {
    // Ref file first (loose ref).
    if let Ok(text) = fs::read_to_string(git_dir.join(refname)) {
        let value = text.trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    // Packed refs: `<sha> <refname>` lines.
    let packed = fs::read_to_string(git_dir.join("packed-refs")).ok()?;
    for line in packed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let sha = parts.next()?;
        let name = parts.next().unwrap_or("");
        if name == refname {
            return Some(sha.to_string());
        }
    }
    None
}

/// Fast path for the overwhelmingly common case: a repository whose `.git`
/// is a real directory and has no linked worktree registrations. Returns the
/// same record `git worktree list --porcelain -z` would produce for the main
/// worktree, without spawning git. Any uncertainty returns None so the
/// caller falls back to the authoritative Git query.
fn static_main_only_worktree(
    cwd: &Path,
    common_git_dir: &Path,
) -> Option<ParsedWorktree> {
    let dot = cwd.join(".git");
    let meta = fs::symlink_metadata(&dot).ok()?;
    if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    match fs::read_dir(common_git_dir.join("worktrees")) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return None;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    let head_text = fs::read_to_string(common_git_dir.join("HEAD")).ok()?;
    let head_line = head_text.trim();
    if let Some(refname) = head_line.strip_prefix("ref:") {
        let refname = refname.trim();
        if refname.is_empty() {
            return None;
        }
        let head = resolve_head_ref(common_git_dir, refname)?;
        return Some(ParsedWorktree {
            path: crate::rustmod::display_path(&crate::rustmod::canon_path(cwd)),
            head: Some(head),
            branch: Some(refname.to_string()),
            detached: false,
            locked: None,
            prunable: None,
        });
    }
    // Detached HEAD: a full object id only.
    if head_line.len() >= 40 && head_line.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(ParsedWorktree {
            path: crate::rustmod::display_path(&crate::rustmod::canon_path(cwd)),
            head: Some(head_line.to_string()),
            branch: None,
            detached: true,
            locked: None,
            prunable: None,
        });
    }
    None
}

/// Discover repositories and their worktrees from read-only Git queries.
pub fn discover_worktrees(
    repo_dirs: &[PathBuf],
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
    active_tasks: &[(PathBuf, String)],
    cancel: &dyn Fn() -> bool,
    errors: &mut Vec<String>,
) -> Vec<RawRepo> {
    let Some((major, minor)) = git_version() else {
        errors.push("无法读取 git 版本，Worktree 分析标记为未知".to_string());
        return Vec::new();
    };
    if (major, minor) < (2, 43) {
        errors.push(format!(
            "git 版本 {major}.{minor} 低于已验证的 2.43，Worktree 只读分析已跳过"
        ));
        return Vec::new();
    }
    let mut seen_repos: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<RawRepo> = Vec::new();
    for repo_dir in repo_dirs {
        if cancel() {
            break;
        }
        if cancel() {
            break;
        }
        let cwd = crate::rustmod::canon_path(repo_dir);
        if !cwd.is_dir() {
            continue;
        }
        let common_git_dir = static_common_git_dir(&cwd).unwrap_or_else(|| {
            git_ok_cancel(&["rev-parse", "--git-common-dir"], &cwd, cancel)
                .filter(|s| !s.is_empty())
                .map(|s| resolve_path(&cwd, s.lines().next().unwrap_or("")))
                .unwrap_or_else(|| crate::rustmod::canon_path(&cwd.join(".git")))
        });
        let common_git_str = crate::rustmod::display_path(&common_git_dir);
        let repository_id = stable_id("repo", common_git_str.as_bytes());
        // Fast path: main-only repository, no git subprocess needed.
        let records = if let Some(record) = static_main_only_worktree(&cwd, &common_git_dir) {
            vec![record]
        } else {
        let z_out = run_git_c(
            &["worktree", "list", "--porcelain", "-z"],
            Some(&cwd),
            GIT_TIMEOUT_MS,
            Some(cancel),
        );
        if z_out.ok() {
            parse_worktree_records(&z_out.stdout)
        } else if z_out.truncated {
            errors.push(format!(
                "git worktree list 输出超过上限被截断（{}），无法确认完整工作树列表",
                cwd.display()
            ));
            continue;
        } else if z_out.timed_out || z_out.spawn_error.is_some() {
            errors.push(format!(
                "git worktree list 失败（{}）：{:.200}",
                cwd.display(),
                z_out.stderr_lossy().trim()
            ));
            continue;
        } else {
            let plain = run_git_c(
                &["worktree", "list", "--porcelain"],
                Some(&cwd),
                GIT_TIMEOUT_MS,
                Some(cancel),
            );
            if plain.ok() {
                parse_worktree_records_plain(&plain.stdout_lossy())
            } else if plain.truncated {
                errors.push(format!(
                    "git worktree list 输出超过上限被截断（{}），无法确认完整工作树列表",
                    cwd.display()
                ));
                continue;
            } else {
                errors.push(format!(
                    "git worktree list 失败（{}）：{:.200}",
                    cwd.display(),
                    plain.stderr_lossy().trim()
                ));
                continue;
            }
        }
        };
        if records.is_empty() {
            continue;
        }
        let main_path = crate::rustmod::canon_path(Path::new(&records[0].path));
        let key = main_path.to_string_lossy().to_string();
        if !seen_repos.insert(key) {
            continue;
        }
        let repo_name = main_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| main_path.to_string_lossy().to_string());
        let mut worktrees: Vec<RawWorktree> = Vec::new();
        // Base branch resolution only depends on repository refs; compute once
        // per repository and reuse for every linked worktree.
        let base_choice = if records.len() > 1 {
            pick_base(&main_path, cancel)
        } else {
            None
        };
        for (idx, rec) in records.iter().enumerate() {
            if cancel() {
                break;
            }
            let path = crate::rustmod::canon_path(Path::new(&rec.path));
            let is_main = idx == 0 || path == main_path;
            let outside_roots = !crate::rustmod::path_within_roots(&path, roots);
            let accessible = if outside_roots {
                false
            } else {
                match fs::metadata(&path) {
                    Ok(meta) => meta.is_dir() && fs::read_dir(&path).is_ok(),
                    Err(_) => false,
                }
            };
            let git_dir = if !accessible {
                String::new()
            } else if is_main && !outside_roots {
                common_git_str.clone()
            } else {
                worktree_git_dir(&path, &common_git_dir, false)
            };
            let active_state = if let Some(agent) = active_task_for(&rec.path, active_tasks) {
                ("active".to_string(), format!("active:{}", agent))
            } else {
                // Whether MuxLayer has a known managed task is recorded in attach;
                // external agents remain explicitly unknown.
                ("none_managed".to_string(), "none_managed".to_string())
            };
            let branch_full = rec.branch.clone();
            let branch_short = branch_full
                .as_deref()
                .and_then(|b| b.strip_prefix("refs/heads/"))
                .map(|s| s.to_string());
            let mut protected_reasons: Vec<String> = Vec::new();
            if is_main {
                protected_reasons.push("主工作树，不移除".to_string());
            }
            if rec.locked.is_some() {
                protected_reasons.push("已锁定".to_string());
            }
            if rec.detached || branch_full.is_none() {
                protected_reasons.push("分离 HEAD（detached）".to_string());
            }
            if rec.prunable.is_some() {
                protected_reasons.push("失效的 Worktree 注册记录（不自动 prune）".to_string());
            }
            if let Some(reason) = policy.is_protected(&path) {
                protected_reasons.push(format!("命中保护规则：{reason}"));
            }
            if policy.is_excluded(&path) {
                protected_reasons.push("路径已被排除".to_string());
            }
            if outside_roots {
                protected_reasons.push("工作树路径不在授权扫描范围内，未读取内容".to_string());
            }
            if active_state.0 == "active" {
                protected_reasons.push(format!(
                    "MuxLayer 已知活跃任务正在使用该工作树（{}）",
                    active_state.1
                ));
            }
            let mut has_submodule = false;
            if accessible && !is_main {
                if fs::symlink_metadata(path.join(".gitmodules")).is_ok() {
                    has_submodule = true;
                } else {
                    let ls_out = run_git_c(
                        &["ls-files", "--stage", "-z"],
                        Some(&path),
                        GIT_TIMEOUT_MS,
                        Some(cancel),
                    );
                    if ls_out.ok() {
                        has_submodule = ls_out
                            .stdout
                            .split(|&b| b == 0)
                            .any(|rec| rec.starts_with(b"160000 "));
                    } else if ls_out.truncated || ls_out.timed_out || ls_out.spawn_error.is_some() {
                        protected_reasons.push("无法确认工作树是否包含 Git submodule".to_string());
                        has_submodule = true;
                    }
                }
                if has_submodule {
                    protected_reasons.push(
                        "包含 Git submodule；其内部未跟踪/ignored 内容无法通过顶层状态确认，禁止自动移除"
                            .to_string(),
                    );
                }
            }
            let mut status_unknown = false;
            let mut status = StatusSummary {
                dirty: 0,
                staged: 0,
                untracked: 0,
                conflicted: 0,
                ignored_items: Vec::new(),
                untracked_protected: Vec::new(),
            };
            let (integration, integration_evidence, base_ref) = if accessible && is_main {
                // Main worktrees never take part in removal decisions. Their
                // status/ignored/merge probes are skipped (large speed win and
                // no misleading "unknown merge" classification).
                (
                    IntegrationLevel::NotApplicable,
                    "主工作树（不参与移除判断）".to_string(),
                    None,
                )
            } else if accessible {
                let st_out = run_git_c(
                    &[
                        "status",
                        "--porcelain=v2",
                        "--branch",
                        "--ignored=matching",
                        "--untracked-files=all",
                        "--no-renames",
                        "-z",
                    ],
                    Some(&path),
                    GIT_TIMEOUT_MS,
                    Some(cancel),
                );
                if st_out.ok() {
                    status = parse_status_z(&st_out.stdout, &path, policy);
                } else {
                    status_unknown = true;
                    protected_reasons.push("Git 状态无法确认".to_string());
                    if st_out.truncated {
                        protected_reasons
                            .push("Git 状态输出超过上限被截断，无法确认完整内容".to_string());
                    }
                }
                determine_integration(&path, &branch_full, base_choice.clone(), cancel)
            } else if is_main {
                (
                    IntegrationLevel::NotApplicable,
                    "主工作树（不参与移除判断，目录不可访问）".to_string(),
                    None,
                )
            } else {
                status_unknown = true;
                (
                    IntegrationLevel::Unknown,
                    "工作树不可访问或不在授权扫描范围，状态未知".to_string(),
                    None,
                )
            };
            if status.dirty > 0 {
                protected_reasons.push(format!("未提交修改 {} 处", status.dirty));
            }
            if status.staged > 0 {
                protected_reasons.push(format!("暂存区修改 {} 处", status.staged));
            }
            if status.untracked > 0 {
                protected_reasons.push(format!("未跟踪文件 {} 个", status.untracked));
            }
            if status.conflicted > 0 {
                protected_reasons.push(format!("冲突 {} 处", status.conflicted));
            }
            match integration {
                IntegrationLevel::Suspect => protected_reasons
                    .push("疑似已集成（仅内容证据，需人工审查，不移除）".to_string()),
                IntegrationLevel::Unmerged => {
                    protected_reasons.push("存在未合并提交，不移除".to_string())
                }
                IntegrationLevel::Unknown => protected_reasons.push("合并状态无法确认".to_string()),
                IntegrationLevel::Integrated | IntegrationLevel::NotApplicable => {}
            }
            if !accessible {
                protected_reasons.push("目录不可访问".to_string());
            }
            worktrees.push(RawWorktree {
                path,
                repo_root: main_path.clone(),
                repo_name: repo_name.clone(),
                repository_id: repository_id.clone(),
                common_git_dir: common_git_str.clone(),
                git_dir,
                name: Path::new(&rec.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| rec.path.clone()),
                branch: branch_short,
                branch_full: branch_full.clone(),
                head: rec.head.clone(),
                is_main,
                locked: rec.locked.is_some(),
                locked_reason: rec.locked.clone().filter(|s| !s.is_empty()),
                detached: rec.detached || branch_full.is_none(),
                prunable: rec.prunable.is_some(),
                dirty_count: status.dirty,
                staged_count: status.staged,
                untracked_count: status.untracked,
                conflicted_count: status.conflicted,
                ignored_items: status.ignored_items,
                untracked_protected: status.untracked_protected,
                integration,
                integration_evidence,
                base_ref,
                outside_roots,
                accessible,
                git_status_unknown: status_unknown,
                active_agent: active_state.1.clone(),
                active_state: active_state.0.clone(),
                protected_reasons,
                has_submodule,
            });
        }
        // main worktree first, then deterministic path order
        worktrees.sort_by(|a, b| b.is_main.cmp(&a.is_main).then_with(|| a.path.cmp(&b.path)));
        out.push(RawRepo {
            root: main_path,
            name: repo_name,
            worktrees,
        });
    }
    out.sort_by(|a, b| a.root.cmp(&b.root));
    out
}

/// Parallel worktree discovery: repositories are split round-robin across a
/// bounded worker pool. Results are sorted and deduplicated by main root so
/// the output is deterministic regardless of completion order.
#[allow(clippy::too_many_arguments)]
/// Statically resolve the common git dir key for a repository or linked
/// worktree directory without spawning git. Used only for deduplicating
/// parallel discovery work; actual probing still asks git read-only.
fn static_repo_common_key(dir: &Path) -> String {
    let dot = dir.join(".git");
    if let Ok(meta) = fs::symlink_metadata(&dot) {
        if meta.file_type().is_file() && meta.len() <= 4096 {
            if let Ok(text) = fs::read_to_string(&dot) {
                if let Some(rest) = text.lines().find_map(|l| l.trim().strip_prefix("gitdir:")) {
                    let git_dir = resolve_path(dir, rest.trim());
                    if git_dir
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|n| n == "worktrees")
                        .unwrap_or(false)
                    {
                        if let Some(common) = git_dir.parent().and_then(|p| p.parent()) {
                            return crate::rustmod::display_path(&crate::rustmod::canon_path(
                                common,
                            ));
                        }
                    }
                    return crate::rustmod::display_path(&crate::rustmod::canon_path(&git_dir));
                }
            }
        }
        if meta.file_type().is_dir() || meta.file_type().is_symlink() {
            return crate::rustmod::display_path(&crate::rustmod::canon_path(&dot));
        }
    }
    crate::rustmod::display_path(&crate::rustmod::canon_path(dir))
}

pub fn discover_worktrees_parallel(
    repo_dirs: &[PathBuf],
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
    active_tasks: &[(PathBuf, String)],
    cancel: &(dyn Fn() -> bool + Sync),
    errors: &mut Vec<String>,
    workers: usize,
) -> Vec<RawRepo> {
    if workers <= 1 || repo_dirs.len() <= 1 {
        return discover_worktrees(repo_dirs, roots, policy, active_tasks, cancel, errors);
    }
    // `repo_dirs` contains main worktrees and every linked worktree directory
    // (which also has a `.git`). Deduplicate to one directory per repository
    // BEFORE splitting across workers; otherwise the same repository would be
    // probed once per worker chunk (serial mode dedups via `seen_repos`).
    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut unique_dirs: Vec<PathBuf> = Vec::with_capacity(repo_dirs.len());
    for dir in repo_dirs {
        let key = static_repo_common_key(dir);
        if seen_keys.insert(key) {
            unique_dirs.push(dir.clone());
        }
    }
    let chunks: Vec<Vec<PathBuf>> = (0..workers)
        .map(|w| {
            unique_dirs
                .iter()
                .skip(w)
                .step_by(workers)
                .cloned()
                .collect::<Vec<_>>()
        })
        .filter(|c| !c.is_empty())
        .collect();
    let results: Vec<(Vec<RawRepo>, Vec<String>)> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in &chunks {
            let chunk_ref = chunk;
            handles.push(scope.spawn(move || {
                let mut local_errors = Vec::new();
                let repos = crate::access::with_consumer(
                    crate::access::ScanConsumer::Developer,
                    || {
                        discover_worktrees(
                            chunk_ref,
                            roots,
                            policy,
                            active_tasks,
                            cancel,
                            &mut local_errors,
                        )
                    },
                );
                (repos, local_errors)
            }));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| (Vec::new(), vec!["worktree 分析线程异常".to_string()]))
            })
            .collect()
    });
    let mut repos: Vec<RawRepo> = Vec::new();
    for (mut rs, errs) in results {
        errors.extend(errs);
        repos.append(&mut rs);
    }
    repos.sort_by(|a, b| a.root.cmp(&b.root));
    repos.dedup_by(|a, b| a.root == b.root);
    repos
}

/// Classification of one raw ignored entry against verified regenerable roots.
pub struct ClassifiedIgnored {
    pub entries: Vec<IgnoredEntry>,
    pub regen_count: usize,
    pub protected_count: usize,
    pub unknown_count: usize,
}

/// Classify Git-ignored entries into three classes:
/// - `protected`: protection policy hit (.env/keys/user data) -> permanent block.
/// - `regenerable`: the path equals or lies inside a directory whose full
///   content was verified as regenerable build output (cleanable ecosystem
///   asset target, or fully verified Cargo profile/target tree).
/// - `unknown`: everything else -> blocks removal until the user resolves it.
pub fn classify_ignored(
    worktree: &Path,
    items: &[RawIgnored],
    regen_roots: &[PathBuf],
) -> ClassifiedIgnored {
    let mut entries = Vec::new();
    let mut regen = 0usize;
    let mut protected = 0usize;
    let mut unknown = 0usize;
    for item in items {
        let rel = item.path.trim_end_matches('/');
        if !is_safe_relative(rel) {
            unknown += 1;
            entries.push(IgnoredEntry {
                path: item.path.clone(),
                name: item.path.clone(),
                allocated_bytes: 0,
                size_bytes: 0,
                protected: true,
                reason: Some("ignored 路径无法安全解析，按保护处理".to_string()),
                class: "unknown".to_string(),
            });
            continue;
        }
        let full = crate::protection::lexical_normalize(&worktree.join(rel));
        if let Some(reason) = &item.rule_reason {
            protected += 1;
            let (alloc, size) = protected_entry_size(worktree, rel);
            let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
            entries.push(IgnoredEntry {
                path: rel.to_string(),
                name,
                allocated_bytes: alloc,
                size_bytes: size,
                protected: true,
                reason: Some(format!("命中保护规则：{reason}")),
                class: "protected".to_string(),
            });
        } else if regen_roots
            .iter()
            .any(|root| full == *root || full.starts_with(root))
        {
            regen += 1;
            let (alloc, size) = protected_entry_size(worktree, rel);
            let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
            entries.push(IgnoredEntry {
                path: rel.to_string(),
                name,
                allocated_bytes: alloc,
                size_bytes: size,
                protected: false,
                reason: Some("已验证可再生的构建产物".to_string()),
                class: "regenerable".to_string(),
            });
        } else {
            unknown += 1;
            let (alloc, size) = protected_entry_size(worktree, rel);
            let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
            entries.push(IgnoredEntry {
                path: rel.to_string(),
                name,
                allocated_bytes: alloc,
                size_bytes: size,
                protected: true,
                reason: Some("无法确认是否可再生，按保护处理".to_string()),
                class: "unknown".to_string(),
            });
        }
    }
    ClassifiedIgnored {
        entries,
        regen_count: regen,
        protected_count: protected,
        unknown_count: unknown,
    }
}

/// Compute the fresh set of verified regenerable directories inside one
/// worktree. Used at removal revalidation time so a stale scan cannot authorize
/// removal of ignored content. Returns `None` when analysis was cancelled or
/// could not be trusted (callers must then treat ignored content as unknown).
pub fn regen_roots_for_worktree(
    worktree: &Path,
    policy: &ProtectionPolicy,
    roots: &[PathBuf],
    cancel: &dyn Fn() -> bool,
) -> Option<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = Vec::new();
    if cancel() {
        return None;
    }
    if let Ok(meta) = fs::symlink_metadata(worktree.join("Cargo.toml")) {
        if meta.file_type().is_file() {
            let manifest = worktree.join("Cargo.toml");
            let base = crate::rustmod::probe_project_cancellable(worktree, &manifest, Some(cancel));
            if base.error.is_none() {
                let cargo_version =
                    crate::rustmod::cargo_version_cancellable(Some(cancel)).unwrap_or_default();
                let verified = crate::rustmod::is_verified_cargo_version(&cargo_version);
                let ctx = crate::rustmod::AnalyzeContext {
                    source: None,
                    project_id: "worktree-live",
                    project_name: "worktree",
                    root: roots.first().map(|p| p.as_path()).unwrap_or(worktree),
                    policy,
                    authorized_roots: roots,
                    shared: false,
                    keep_days: 0,
                    now_ms: 0,
                    cargo_version: &cargo_version,
                    cargo_verified: verified,
                    cancel: Some(cancel),
                };
                let (analysis, _c, _a) = crate::rustmod::analyze_rust(&base, &ctx);
                for dir in &analysis.fully_regenerable_dirs {
                    out.push(PathBuf::from(dir));
                }
            }
        }
    }
    if cancel() {
        return None;
    }
    let mut kinds: Vec<crate::types::ProjectKind> = Vec::new();
    if fs::symlink_metadata(worktree.join("package.json")).is_ok() {
        kinds.push(crate::types::ProjectKind::Node);
    }
    if ["pyproject.toml", "requirements.txt", "setup.py"]
        .iter()
        .any(|m| fs::symlink_metadata(worktree.join(m)).is_ok())
    {
        kinds.push(crate::types::ProjectKind::Python);
    }
    for asset in crate::ecosystem::analyze_project_assets(
        "worktree-live",
        "worktree",
        worktree,
        root_or(roots, worktree),
        &kinds,
        &[],
        policy,
        roots,
        0,
        0,
        Some(cancel),
    ) {
        if asset.cleanable
            && !asset.requires_reinstall
            && !asset.requires_network
            && asset.scope == "project"
            && asset.command_action.is_none()
        {
            for t in &asset.targets {
                out.push(PathBuf::from(&t.path));
            }
        }
    }
    if cancel() {
        return None;
    }
    out.sort();
    out.dedup();
    Some(out)
}

fn root_or<'a>(roots: &'a [PathBuf], fallback: &'a Path) -> &'a Path {
    roots.first().map(|p| p.as_path()).unwrap_or(fallback)
}

/// Attach project sizes/cleanable data to raw worktrees and annotate projects
/// with repo/branch/worktree identity. Paths outside authorized roots never get
/// sizes or cleanable candidates.
pub fn attach_worktrees(
    raw_repos: Vec<RawRepo>,
    projects: &mut [Project],
    active_tasks: &[(PathBuf, String)],
    regen_roots_by_project: &std::collections::HashMap<String, Vec<PathBuf>>,
) -> Vec<WorktreeInfo> {
    let mut out = Vec::new();
    for repo in raw_repos {
        for raw in repo.worktrees {
            let path_str = crate::rustmod::display_path(&raw.path);
            let project_idx = projects.iter().position(|p| p.path == path_str);
            let project_id_for_regen = project_idx.map(|i| projects[i].id.clone());
            let empty_regens: Vec<PathBuf> = Vec::new();
            let regen_roots = project_id_for_regen
                .as_ref()
                .and_then(|id| regen_roots_by_project.get(id))
                .unwrap_or(&empty_regens);
            let verified_regen_roots: Vec<String> = regen_roots
                .iter()
                .filter(|r| r.starts_with(&raw.path))
                .map(|r| crate::rustmod::display_path(r))
                .collect();
            let classified = classify_ignored(&raw.path, &raw.ignored_items, regen_roots);
            let mut ignored_entries = classified.entries;
            ignored_entries.extend(raw.untracked_protected.clone());
            let ignored_total = raw.ignored_items.len();
            let ignored_regen_count = classified.regen_count;
            let ignored_unknown_count = classified.unknown_count;
            let ignored_protected_entries: Vec<IgnoredEntry> = ignored_entries
                .iter()
                .filter(|e| e.class != "regenerable")
                .cloned()
                .collect();
            let project = project_idx.map(|i| &mut projects[i]);
            let mut protected_reasons = raw.protected_reasons.clone();
            if classified.protected_count > 0 {
                let names: Vec<String> = ignored_entries
                    .iter()
                    .filter(|e| e.class == "protected")
                    .take(6)
                    .map(|e| e.path.clone())
                    .collect();
                protected_reasons.push(format!(
                    "含受保护的 ignored 本地文件（{}）：{}",
                    classified.protected_count,
                    names.join(", ")
                ));
            }
            if classified.unknown_count > 0 {
                let names: Vec<String> = ignored_entries
                    .iter()
                    .filter(|e| e.class == "unknown")
                    .take(6)
                    .map(|e| e.path.clone())
                    .collect();
                protected_reasons.push(format!(
                    "含无法确认是否可再生的 ignored 内容（{}）：{}",
                    classified.unknown_count,
                    names.join(", ")
                ));
            }
            let (active_agent, active_state) = if raw.active_state == "active" {
                (raw.active_agent.clone(), "active".to_string())
            } else if active_tasks
                .iter()
                .any(|(_, l)| l == "__managed_query_known__")
            {
                ("none_managed".to_string(), "managed_idle".to_string())
            } else {
                ("unknown".to_string(), "unknown".to_string())
            };
            let (
                id,
                project_id,
                total,
                build,
                source,
                other,
                cleanable,
                candidates,
                is_rust,
                build_state,
                building,
            ) = if let Some(p) = project {
                p.repo = Some(raw.repo_name.clone());
                p.branch = raw.branch.clone();
                p.head = raw.head.clone();
                p.is_worktree = true;
                p.main_worktree = raw.is_main;
                p.is_git = true;
                if !p.kinds.contains(&ProjectKind::Git) {
                    p.kinds.push(ProjectKind::Git);
                }
                let is_rust = p.kinds.contains(&ProjectKind::Rust);
                let (build_state, building) = if is_rust && !raw.is_main {
                    let st = p
                        .rust
                        .as_ref()
                        .map(|r| r.build_state)
                        .unwrap_or(BuildState::Unknown);
                    (st, st == BuildState::Building)
                } else {
                    (BuildState::NotApplicable, false)
                };
                if building {
                    protected_reasons.push("正在编译，暂不可清理构建缓存".to_string());
                }
                let (rust_cleanable, rust_candidates) = (p.cleanable_bytes, p.cleanable_count);
                (
                    raw_id(&raw.repository_id, &raw.path),
                    Some(p.id.clone()),
                    p.total_bytes,
                    p.build_bytes,
                    p.source_bytes,
                    p.other_bytes.saturating_add(p.deps_bytes),
                    rust_cleanable,
                    rust_candidates,
                    is_rust,
                    build_state,
                    building,
                )
            } else {
                let is_rust = false;
                (
                    raw_id(&raw.repository_id, &raw.path),
                    None,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    is_rust,
                    BuildState::NotApplicable,
                    false,
                )
            };
            out.push(WorktreeInfo {
                id,
                project_id,
                repo_root: crate::rustmod::display_path(&raw.repo_root),
                repo_name: raw.repo_name,
                repository_id: raw.repository_id,
                common_git_dir: raw.common_git_dir,
                git_dir: raw.git_dir,
                path: path_str,
                name: raw.name,
                branch: raw.branch,
                head: raw.head,
                is_main: raw.is_main,
                locked: raw.locked,
                locked_reason: raw.locked_reason,
                detached: raw.detached,
                prunable: raw.prunable,
                dirty_count: raw.dirty_count,
                staged_count: raw.staged_count,
                untracked_count: raw.untracked_count,
                conflicted_count: raw.conflicted_count,
                ignored_total,
                ignored_protected: ignored_protected_entries,
                ignored_regen_count,
                ignored_unknown_count,
                integration: raw.integration,
                integration_evidence: raw.integration_evidence,
                base_ref: raw.base_ref,
                branch_full: raw.branch_full.clone(),
                git_status_unknown: raw.git_status_unknown,
                active_agent,
                active_state,
                building,
                build_state,
                outside_roots: raw.outside_roots,
                accessible: raw.accessible,
                total_bytes: total,
                build_bytes: build,
                source_bytes: source,
                other_bytes: other,
                build_cleanable_bytes: cleanable,
                build_candidates: candidates,
                protected_reasons,
                is_rust,
                removable_state: String::new(),
                has_submodule: raw.has_submodule,
                verified_regen_roots,
            });
        }
    }
    out.sort_by(|a, b| {
        a.repo_name
            .cmp(&b.repo_name)
            .then_with(|| b.is_main.cmp(&a.is_main))
            .then_with(|| a.path.cmp(&b.path))
    });
    out
}

/// Stable worktree record id scoped to its repository: two repositories (or
/// copied repository fixtures) can register the same absolute worktree path;
/// the repository identity disambiguates them.
pub(crate) fn raw_id(repository_id: &str, path: &Path) -> String {
    let path_bytes = crate::platform::os_bytes(path.as_os_str());
    let mut bytes: Vec<u8> = Vec::with_capacity(repository_id.len() + 1 + path_bytes.len());
    bytes.extend_from_slice(repository_id.as_bytes());
    bytes.push(b'|');
    bytes.extend_from_slice(path_bytes);
    stable_id("d", &bytes)
}
