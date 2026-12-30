//! Workspace 身份 / 基线 / Diff 采集 / Git Worktree / 受控 OS 写边界（macOS sandbox-exec）。
//!
//! 所有 git 调用都使用硬化环境：不加载用户/系统 git 配置、不执行 hooks/fsmonitor/
//! 外部 diff、不进行交互认证、不启用本地协议。禁止通过 shell 拼接参数。
use super::protocol::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub const MAX_DIFF_BYTES: usize = 256 * 1024;
const MAX_SNAPSHOT_FILES: usize = 2000;
const MAX_SNAPSHOT_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    ".next",
    "vendor",
];

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn short_id(text: &str, len: usize) -> String {
    sha256_hex(text.as_bytes())[..len].to_string()
}

fn hardened_git(cwd: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd);
    for (key, value) in [
        ("core.hooksPath", "/dev/null"),
        ("core.fsmonitor", "false"),
        ("protocol.file.allow", "never"),
        ("core.quotepath", "false"),
        ("core.autocrlf", "false"),
    ] {
        cmd.arg("-c").arg(format!("{key}={value}"));
    }
    cmd.args(args);
    cmd.env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_ASKPASS", "/usr/bin/true");
    cmd.env("GIT_SSH_COMMAND", "/usr/bin/true");
    cmd.env("GIT_LFS_SKIP_SMUDGE", "1");
    cmd.env_remove("GIT_EXTERNAL_DIFF");
    cmd.env_remove("GIT_PAGER");
    cmd.env("GIT_PAGER", "cat");
    cmd.env("LC_ALL", "C");
    cmd
}

fn git_output(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), AgentError> {
    let output = hardened_git(cwd, args)
        .output()
        .map_err(|e| AgentError::new(ErrorCode::Adapter, format!("git is unavailable: {e}")))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ))
}

/// 运行只读 git 并返回 stdout（失败返回带 stderr 的错误）。
pub fn git_stdout(cwd: &Path, args: &[&str]) -> Result<String, AgentError> {
    let (ok, stdout, stderr) = git_output(cwd, args)?;
    if !ok {
        return Err(AgentError::new(
            ErrorCode::Adapter,
            format!(
                "git {} failed: {}",
                args.join(" "),
                crate::security::redaction::redact_text(stderr.trim())
                    .chars()
                    .take(300)
                    .collect::<String>()
            ),
        ));
    }
    Ok(stdout)
}

fn read_limited(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    std::fs::read(path).ok()
}

fn file_hash(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > 64 * 1024 * 1024 {
        return Some(format!("large:{}", meta.len()));
    }
    std::fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

fn line_stats(path: &Path) -> Option<(u64, bool)> {
    let bytes = read_limited(path, 8 * 1024 * 1024)?;
    if is_binary(&bytes) {
        return Some((0, true));
    }
    let text = String::from_utf8_lossy(&bytes);
    let newlines = text.bytes().filter(|b| *b == b'\n').count() as u64;
    let lines = if text.is_empty() || text.ends_with('\n') {
        newlines
    } else {
        newlines + 1
    };
    Some((lines, false))
}

/// 工作区身份（主工作区 / Linked Worktree / 非 Git 均有明确值）。
pub fn detect_identity(cwd: &Path) -> WorkspaceIdentity {
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let canonical_str = canonical.to_string_lossy().to_string();
    let workspace_id = format!("ws_{}", short_id(&canonical_str, 16));
    let (ok, toplevel, _) = git_output(&canonical, &["rev-parse", "--show-toplevel"]).unwrap_or((
        false,
        String::new(),
        String::new(),
    ));
    let toplevel = toplevel.trim();
    if ok && !toplevel.is_empty() {
        let root = std::fs::canonicalize(toplevel).unwrap_or_else(|_| PathBuf::from(toplevel));
        let git_common_dir = git_output(&canonical, &["rev-parse", "--git-common-dir"])
            .ok()
            .filter(|(ok, _, _)| *ok)
            .map(|(_, out, _)| {
                let raw = PathBuf::from(out.trim());
                let joined = if raw.is_absolute() {
                    raw
                } else {
                    canonical.join(raw)
                };
                std::fs::canonicalize(&joined)
                    .unwrap_or(joined)
                    .to_string_lossy()
                    .to_string()
            });
        let branch = git_output(&canonical, &["rev-parse", "--abbrev-ref", "HEAD"])
            .ok()
            .filter(|(ok, _, _)| *ok)
            .map(|(_, out, _)| out.trim().to_string())
            .filter(|b| !b.is_empty() && b != "HEAD");
        let base_commit = git_output(&canonical, &["rev-parse", "HEAD"])
            .ok()
            .filter(|(ok, _, _)| *ok)
            .map(|(_, out, _)| out.trim().to_string());
        let base_tree = git_output(&canonical, &["rev-parse", "HEAD^{tree}"])
            .ok()
            .filter(|(ok, _, _)| *ok)
            .map(|(_, out, _)| out.trim().to_string());
        let dirty_state = git_output(&canonical, &["status", "--porcelain=v1"])
            .ok()
            .filter(|(ok, _, _)| *ok)
            .map(|(_, out, _)| {
                if out.trim().is_empty() {
                    "clean".to_string()
                } else {
                    "dirty".to_string()
                }
            })
            .unwrap_or_else(|| "unknown".into());
        let repository_id = git_common_dir
            .as_deref()
            .map(|dir| format!("repo_{}", short_id(dir, 16)));
        return WorkspaceIdentity {
            workspace_id,
            canonical_path: root.to_string_lossy().to_string(),
            is_git: true,
            repository_id,
            git_common_dir,
            worktree_id: Some(format!("wt_{}", short_id(&canonical_str, 12))),
            branch,
            base_commit,
            base_tree,
            dirty_state,
        };
    }
    WorkspaceIdentity {
        workspace_id,
        canonical_path: canonical_str,
        is_git: false,
        repository_id: None,
        git_common_dir: None,
        worktree_id: None,
        branch: None,
        base_commit: None,
        base_tree: None,
        dirty_state: "non_git".into(),
    }
}

/// 执行前快照（保存在内存中；重启后不可用的字段会如实标注）。
#[derive(Debug, Clone)]
pub struct WorkspaceBaseline {
    pub identity: WorkspaceIdentity,
    /// git: 执行前所有 dirty/untracked 文件路径 → 内容哈希（None 表示已被删除）。
    pub git_dirty: BTreeMap<String, Option<String>>,
    pub git_untracked: BTreeSet<String>,
    /// 非 git：受限递归文件快照 path → "size:sha256"。
    pub file_snapshot: BTreeMap<String, String>,
    pub snapshot_note: Option<String>,
}

fn parse_porcelain_z(raw: &str) -> Vec<(String, String, Option<String>)> {
    let tokens: Vec<&str> = raw.split('\0').filter(|t| !t.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        i += 1;
        if token.len() < 4 {
            continue;
        }
        let status = token[..2].to_string();
        let path = token[3..].to_string();
        let mut old = None;
        if status.contains('R') || status.contains('C') {
            if let Some(next) = tokens.get(i) {
                old = Some(next.to_string());
                i += 1;
            }
        }
        out.push((status, path, old));
    }
    out
}

fn git_status_map(cwd: &Path) -> Result<Vec<(String, String, Option<String>)>, AgentError> {
    let out = git_stdout(
        cwd,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    Ok(parse_porcelain_z(&out))
}

fn snapshot_non_git(cwd: &Path) -> (BTreeMap<String, String>, Option<String>) {
    let mut total: u64 = 0;
    let mut truncated = false;
    fn walk(
        root: &Path,
        dir: &Path,
        snapshot: &mut BTreeMap<String, String>,
        total: &mut u64,
        truncated: &mut bool,
    ) {
        if snapshot.len() >= MAX_SNAPSHOT_FILES {
            *truncated = true;
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if snapshot.len() >= MAX_SNAPSHOT_FILES {
                *truncated = true;
                return;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(root, &path, snapshot, total, truncated);
            } else if meta.is_file() {
                if *total + meta.len() > MAX_SNAPSHOT_TOTAL_BYTES {
                    *truncated = true;
                    continue;
                }
                let Ok(rel) = path.strip_prefix(root) else {
                    continue;
                };
                if let Some(hash) = file_hash(&path) {
                    let rel = rel.to_string_lossy().to_string();
                    snapshot.insert(rel, format!("{}:{hash}", meta.len()));
                    *total += meta.len();
                }
            }
        }
    }
    let mut snapshot: BTreeMap<String, String> = BTreeMap::new();
    walk(cwd, cwd, &mut snapshot, &mut total, &mut truncated);
    let note = truncated.then(|| {
        format!("workspace snapshot truncated at {MAX_SNAPSHOT_FILES} files / {MAX_SNAPSHOT_TOTAL_BYTES} bytes")
    });
    (snapshot, note)
}

/// 在任务提交时采集执行前基线。
pub fn capture_baseline(cwd: &Path) -> Result<WorkspaceBaseline, AgentError> {
    let identity = detect_identity(cwd);
    if identity.is_git {
        let status = git_status_map(cwd)?;
        let mut git_dirty = BTreeMap::new();
        let mut git_untracked = BTreeSet::new();
        for (code, path, old) in &status {
            if code == "??" {
                git_untracked.insert(path.clone());
                let full = cwd.join(path);
                git_dirty.insert(path.clone(), file_hash(&full));
            } else {
                let full = cwd.join(path);
                git_dirty.insert(path.clone(), file_hash(&full));
                if let Some(old) = old {
                    let full_old = cwd.join(old);
                    if !git_dirty.contains_key(old) {
                        git_dirty.insert(old.clone(), file_hash(&full_old));
                    }
                }
            }
        }
        Ok(WorkspaceBaseline {
            identity,
            git_dirty,
            git_untracked,
            file_snapshot: BTreeMap::new(),
            snapshot_note: None,
        })
    } else {
        let (snapshot, note) = snapshot_non_git(cwd);
        Ok(WorkspaceBaseline {
            identity,
            git_dirty: BTreeMap::new(),
            git_untracked: BTreeSet::new(),
            file_snapshot: snapshot,
            snapshot_note: note,
        })
    }
}

fn truncate_diff(diff: &str) -> (String, bool) {
    if diff.len() <= MAX_DIFF_BYTES {
        return (diff.to_string(), false);
    }
    let mut end = MAX_DIFF_BYTES;
    while end > 0 && !diff.is_char_boundary(end) {
        end -= 1;
    }
    (
        format!(
            "{}\n… (diff truncated at {MAX_DIFF_BYTES} bytes; full changes remain in workspace)",
            &diff[..end]
        ),
        true,
    )
}

fn parse_name_status_z(raw: &str) -> Vec<(String, String, Option<String>)> {
    let tokens: Vec<&str> = raw.split('\0').filter(|t| !t.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let status = tokens[i].to_string();
        i += 1;
        if status.starts_with('R') || status.starts_with('C') {
            if i + 1 < tokens.len() {
                out.push((
                    status[..1].to_string(),
                    tokens[i + 1].to_string(),
                    Some(tokens[i].to_string()),
                ));
                i += 2;
            }
        } else if i < tokens.len() {
            out.push((
                status[..1.min(status.len())].to_string(),
                tokens[i].to_string(),
                None,
            ));
            i += 1;
        }
    }
    out
}

fn parse_numstat_z(raw: &str) -> BTreeMap<String, (u64, u64)> {
    let tokens: Vec<&str> = raw.split('\0').filter(|t| !t.is_empty()).collect();
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < tokens.len() {
        let header = tokens[i];
        i += 1;
        let parts: Vec<&str> = header.splitn(3, '\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let add = parts[0].parse::<u64>().unwrap_or(0);
        let del = parts[1].parse::<u64>().unwrap_or(0);
        let path = if parts[2].is_empty() {
            if i + 1 < tokens.len() {
                let new_path = tokens[i + 1].to_string();
                i += 2;
                new_path
            } else {
                continue;
            }
        } else {
            parts[2].to_string()
        };
        out.insert(path, (add, del));
    }
    out
}

/// 采集任务期间的真实修改（排除执行前已存在且未变化的用户修改）。
pub fn compute_changes(baseline: &WorkspaceBaseline, cwd: &Path) -> ChangesReport {
    let captured_at = chrono::Utc::now().to_rfc3339();
    let identity = baseline.identity.clone();
    if !identity.is_git {
        let (post, post_note) = snapshot_non_git(cwd);
        let mut files = Vec::new();
        let mut additions = 0u64;
        let deletions = 0u64;
        for (path, sha) in &post {
            match baseline.file_snapshot.get(path) {
                None => {
                    let (lines, binary) = line_stats(&cwd.join(path)).unwrap_or((0, false));
                    additions += lines;
                    files.push(ChangedFile {
                        path: path.clone(),
                        old_path: None,
                        status: "added".into(),
                        additions: lines,
                        deletions: 0,
                        binary,
                    });
                }
                Some(old) if old != sha => {
                    let (lines, binary) = line_stats(&cwd.join(path)).unwrap_or((0, false));
                    additions += lines;
                    files.push(ChangedFile {
                        path: path.clone(),
                        old_path: None,
                        status: "modified".into(),
                        additions: lines,
                        deletions: 0,
                        binary,
                    });
                }
                _ => {}
            }
        }
        for path in baseline.file_snapshot.keys() {
            if !post.contains_key(path) {
                files.push(ChangedFile {
                    path: path.clone(),
                    old_path: None,
                    status: "deleted".into(),
                    additions: 0,
                    deletions: 0,
                    binary: false,
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        return ChangesReport {
            workspace: cwd.to_string_lossy().to_string(),
            is_git: false,
            base_commit: None,
            base_tree: None,
            head_commit: None,
            base_dirty: false,
            files,
            additions,
            deletions,
            untracked: vec![],
            diff: String::new(),
            diff_truncated: false,
            note: Some(match post_note {
                Some(note) => format!("non_git_workspace; {note}"),
                None => "non_git_workspace: file snapshot comparison only (no unified diff)".into(),
            }),
            captured_at,
        };
    }
    let base = identity.base_commit.clone();
    let Some(base) = base else {
        return ChangesReport {
            workspace: cwd.to_string_lossy().to_string(),
            is_git: true,
            note: Some("repository has no commits yet".into()),
            captured_at,
            ..Default::default()
        };
    };
    let head_commit = git_stdout(cwd, &["rev-parse", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string());
    let name_status = git_stdout(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-status",
            "-z",
            "-M",
            &base,
        ],
    )
    .map(|raw| parse_name_status_z(&raw))
    .unwrap_or_default();
    let numstat = git_stdout(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "-z",
            "-M",
            &base,
        ],
    )
    .map(|raw| parse_numstat_z(&raw))
    .unwrap_or_default();
    let status = git_status_map(cwd).unwrap_or_default();
    let untracked_now: BTreeSet<String> = status
        .iter()
        .filter(|(code, _, _)| code == "??")
        .map(|(_, path, _)| path.clone())
        .collect();
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut untracked: Vec<String> = Vec::new();
    let mut additions = 0u64;
    let mut deletions = 0u64;
    let mut include_for_diff: Vec<String> = Vec::new();

    for (status_code, path, old) in name_status {
        let current_hash = file_hash(&cwd.join(&path));
        if let Some(before) = baseline.git_dirty.get(&path) {
            if *before == current_hash {
                // 执行前已存在且任务期间未变化：不计为本次产出。
                continue;
            }
        }
        let (add, del) = numstat.get(&path).copied().unwrap_or((0, 0));
        let (status_name, old_path) = match status_code.as_str() {
            "A" => ("added", None),
            "D" => ("deleted", None),
            "R" => ("renamed", old),
            "C" => ("added", old),
            _ => ("modified", None),
        };
        let binary = add == 0 && del == 0 && file_binary_hint(&cwd.join(&path));
        additions += add;
        deletions += del;
        files.push(ChangedFile {
            path: path.clone(),
            old_path,
            status: status_name.into(),
            additions: add,
            deletions: del,
            binary,
        });
        include_for_diff.push(path);
    }
    for path in &untracked_now {
        if baseline.git_untracked.contains(path) {
            let before = baseline.git_dirty.get(path).cloned().flatten();
            if before == file_hash(&cwd.join(path)) {
                continue;
            }
        }
        let (lines, binary) = line_stats(&cwd.join(path)).unwrap_or((0, false));
        additions += lines;
        untracked.push(path.clone());
        files.push(ChangedFile {
            path: path.clone(),
            old_path: None,
            status: "untracked".into(),
            additions: lines,
            deletions: 0,
            binary,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    untracked.sort();

    let mut diff = String::new();
    if !include_for_diff.is_empty() {
        let mut args: Vec<&str> = vec!["diff", "--no-ext-diff", "--no-textconv", "-M", &base, "--"];
        // 限制单次参数规模，路径过多的极端情况只展示前 100 个。
        for path in include_for_diff.iter().take(100) {
            args.push(path.as_str());
        }
        if let Ok(chunk) = git_stdout(cwd, &args) {
            diff.push_str(&chunk);
        }
    }
    if !untracked.is_empty() {
        if !diff.is_empty() && !diff.ends_with('\n') {
            diff.push('\n');
        }
        diff.push_str(
            "# untracked files are listed in `files`/`untracked` but not included in the unified diff\n",
        );
        for path in &untracked {
            diff.push_str(&format!("# untracked: {path}\n"));
        }
    }
    let (diff, diff_truncated) = truncate_diff(&diff);
    let mut note = None;
    if baseline.snapshot_note.is_some() || !baseline.git_dirty.is_empty() {
        note = Some(
            "workspace had pre-existing uncommitted changes; unchanged pre-existing modifications are excluded from `files`"
                .into(),
        );
    }
    ChangesReport {
        workspace: cwd.to_string_lossy().to_string(),
        is_git: true,
        base_commit: Some(base),
        base_tree: identity.base_tree.clone(),
        head_commit,
        base_dirty: !baseline.git_dirty.is_empty(),
        files,
        additions,
        deletions,
        untracked,
        diff,
        diff_truncated,
        note,
        captured_at,
    }
}

fn file_binary_hint(path: &Path) -> bool {
    read_limited(path, 8000)
        .map(|bytes| is_binary(&bytes))
        .unwrap_or(false)
}

// ---------------------------------------------------------------- worktree

pub fn repo_root(cwd: &Path) -> Result<PathBuf, AgentError> {
    let out = git_stdout(cwd, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(out.trim());
    std::fs::canonicalize(&root).map_err(|e| {
        AgentError::new(
            ErrorCode::InvalidRequest,
            format!("invalid repository root: {e}"),
        )
    })
}

/// 创建隔离开发 Worktree（基于当前 HEAD；不复制未提交修改，不触发用户 hooks）。
pub fn create_worktree(
    repo: &Path,
    worktrees_dir: &Path,
    task_id: &str,
) -> Result<(PathBuf, String, String), AgentError> {
    let base_commit = git_stdout(repo, &["rev-parse", "HEAD"])?.trim().to_string();
    if base_commit.is_empty() {
        return Err(AgentError::new(
            ErrorCode::InvalidRequest,
            "cannot create worktree: repository has no commits",
        ));
    }
    let short = task_id.chars().take(8).collect::<String>();
    let branch = format!(
        "muxlayer/r1-{}",
        if short.is_empty() { "task" } else { &short }
    );
    // 分支名唯一：若意外存在（极小概率），附加随机后缀而不是复用。
    let (exists, _, _) = git_output(
        repo,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )?;
    let branch = if exists {
        format!(
            "muxlayer/r1-{}-{}",
            short,
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        )
    } else {
        branch
    };
    std::fs::create_dir_all(worktrees_dir).map_err(|e| {
        AgentError::new(
            ErrorCode::Adapter,
            format!("cannot create worktrees dir: {e}"),
        )
    })?;
    let path = worktrees_dir.join(format!("task-{task_id}"));
    if path.exists() {
        return Err(AgentError::new(
            ErrorCode::WorkspaceDenied,
            format!("worktree path already exists: {}", path.display()),
        ));
    }
    let path_str = path.to_string_lossy().to_string();
    let branch_check = branch.clone();
    let base_ref = base_commit.clone();
    let (ok, stdout, stderr) = git_output(
        repo,
        &["worktree", "add", "-b", &branch_check, &path_str, &base_ref],
    )?;
    if !ok {
        let _ = std::fs::remove_dir_all(&path);
        return Err(AgentError::new(
            ErrorCode::Adapter,
            format!(
                "git worktree add failed: {}",
                crate::security::redaction::redact_text(stderr.trim())
                    .chars()
                    .take(400)
                    .collect::<String>()
            ),
        ));
    }
    let _ = stdout;
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    Ok((path, branch, base_commit))
}

pub fn worktree_dirty(path: &Path) -> bool {
    git_output(path, &["status", "--porcelain=v1"])
        .map(|(ok, out, _)| ok && !out.trim().is_empty())
        .unwrap_or(true)
}

/// 分支是否已合并（是目标分支 HEAD 的祖先）。
pub fn branch_merged(repo: &Path, branch: &str) -> bool {
    git_output(repo, &["merge-base", "--is-ancestor", branch, "HEAD"])
        .map(|(ok, _, _)| ok)
        .unwrap_or(false)
}

/// 清理本应用创建的 Worktree。默认拒绝仍有未提交修改或未合并提交的 Worktree。
pub fn remove_worktree(
    repo: &Path,
    path: &Path,
    branch: &str,
    discard: bool,
) -> Result<(), AgentError> {
    if !path.exists() {
        if discard {
            let _ = git_output(repo, &["branch", "-D", branch]);
            let _ = git_output(repo, &["worktree", "prune"]);
            return Ok(());
        }
        return Err(AgentError::new(
            ErrorCode::NotFound,
            format!("worktree path does not exist: {}", path.display()),
        ));
    }
    if !discard {
        if worktree_dirty(path) {
            return Err(AgentError::new(
                ErrorCode::WorkspaceDenied,
                "refusing to remove worktree with uncommitted changes; commit/stash manually or pass discard=true",
            ));
        }
        if !branch_merged(repo, branch) {
            return Err(AgentError::new(
                ErrorCode::WorkspaceDenied,
                format!(
                    "refusing to remove worktree whose branch `{branch}` is not merged into HEAD; pass discard=true only after explicit confirmation"
                ),
            ));
        }
    }
    let path_str = path.to_string_lossy().to_string();
    let mut args = vec!["worktree", "remove"];
    if discard {
        args.push("--force");
    }
    args.push(&path_str);
    let (ok, _, stderr) = git_output(repo, &args)?;
    if !ok {
        return Err(AgentError::new(
            ErrorCode::Adapter,
            format!(
                "git worktree remove failed: {}",
                crate::security::redaction::redact_text(stderr.trim())
                    .chars()
                    .take(300)
                    .collect::<String>()
            ),
        ));
    }
    let flag = if discard { "-D" } else { "-d" };
    if let Err(error) = git_stdout(repo, &["branch", flag, branch]) {
        if !discard {
            return Err(error);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- OS sandbox

/// 当前平台是否有可用的 OS 写边界（macOS sandbox-exec）。
pub fn sandbox_supported() -> bool {
    cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").exists()
}

fn sb_quote(path: &str) -> String {
    path.replace('\\', "\\\\").replace('"', "\\\"")
}

fn canonical_or_self(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 生成 macOS sandbox profile：默认允许读取/网络/进程，但所有文件写只能落在给定根目录
/// （workspace、session 状态目录、Agent 自身配置目录）与系统临时目录内；并拒绝读取
/// 常见用户密钥目录。
pub fn write_macos_sandbox_profile(
    dir: &Path,
    allowed_writable: &[PathBuf],
) -> Result<PathBuf, AgentError> {
    if !sandbox_supported() {
        return Err(AgentError::new(
            ErrorCode::UnsupportedPlatform,
            "OS write sandbox is not available on this platform",
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| {
        AgentError::new(
            ErrorCode::Adapter,
            format!("cannot create sandbox dir: {e}"),
        )
    })?;
    let mut roots: Vec<PathBuf> = Vec::new();
    for path in allowed_writable {
        if let Some(canon) = std::fs::canonicalize(path).ok() {
            roots.push(canon);
        } else if path.is_absolute() {
            roots.push(path.clone());
        }
    }
    // 临时目录（TMPDIR / 系统 /tmp 仅允许子路径中的临时标记与 Claude 沙箱目录）。
    if let Ok(tmp) = std::env::var("TMPDIR") {
        roots.push(canonical_or_self(Path::new(&tmp)));
    }
    let mut profile = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    profile.push_str("(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\"))\n");
    for root in &roots {
        let root_text = root.to_string_lossy();
        if root_text == "/" {
            continue;
        }
        let is_file =
            root.is_file() || root_text.ends_with(".json") || root_text.ends_with(".toml");
        if is_file {
            profile.push_str(&format!(
                "(allow file-write* (literal \"{}\"))\n",
                sb_quote(&root_text)
            ));
        } else {
            profile.push_str(&format!(
                "(allow file-write* (subpath \"{}\"))\n",
                sb_quote(&root_text)
            ));
        }
    }
    // Agent 沙箱内部/包装器使用的临时标记与目录。
    profile.push_str("(allow file-write* (subpath \"/private/tmp/claude-501\"))\n");
    profile.push_str("(allow file-write* (regex #\"^/private/tmp/claude-[^/]*$\"))\n");
    // 拒绝读取常见用户凭据目录（Agent 自身配置目录仍可读）。
    if let Ok(home) = std::env::var("HOME") {
        for secret in [".ssh", ".aws", ".gnupg", ".kube", ".netrc"] {
            let path = PathBuf::from(&home).join(secret);
            let path = canonical_or_self(&path);
            let text = path.to_string_lossy();
            if text != "/" && !roots.iter().any(|r| r.starts_with(&path)) {
                profile.push_str(&format!(
                    "(deny file-read* (subpath \"{}\"))\n",
                    sb_quote(&text)
                ));
            }
        }
    }
    let path = dir.join(format!("sandbox-{}.sb", uuid::Uuid::new_v4().simple()));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    let mut file = options.open(&path).map_err(|e| {
        AgentError::new(
            ErrorCode::Adapter,
            format!("cannot write sandbox profile: {e}"),
        )
    })?;
    file.write_all(profile.as_bytes()).map_err(|e| {
        AgentError::new(
            ErrorCode::Adapter,
            format!("sandbox profile write failed: {e}"),
        )
    })?;
    Ok(path)
}

/// macOS sandbox-exec 的启动前缀。调用方把 Command 的 program 设为 sandbox-exec，
/// 并在原参数前插入这个前缀。
pub fn sandbox_prefix(profile: &Path) -> Vec<String> {
    vec!["-f".into(), profile.to_string_lossy().to_string()]
}

pub fn default_agent_state_roots(agent_id: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        roots.push(home.join("Library").join("Caches"));
        match agent_id {
            "claude-code" => {
                // Only Claude's runtime state dirs are writable; settings.json,
                // skills/, plugins/ and .env are user configuration and must not
                // be modifiable by a workspace_write task.
                for sub in [
                    "projects",
                    "sessions",
                    "session-env",
                    "shell-snapshots",
                    "statsig",
                    "telemetry",
                    "debug",
                    "plans",
                    "backups",
                    "todos",
                    "rm-guard",
                ] {
                    roots.push(home.join(".claude").join(sub));
                }
                roots.push(home.join(".claude.json"));
            }
            "codex" => {
                roots.push(
                    std::env::var("CODEX_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|_| home.join(".codex")),
                );
            }
            "pi" => {
                // Pi creates lock entries next to its credential/model config
                // files, so its agent config directory must stay writable
                // (disclosed limitation: workspace_write Pi can modify ~/.pi/agent).
                roots.push(
                    std::env::var("PI_CODING_AGENT_DIR")
                        .map(PathBuf::from)
                        .unwrap_or_else(|_| home.join(".pi")),
                );
            }
            "codeleveler" => {
                roots.push(
                    std::env::var("LEVELER_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|_| home.join(".leveler")),
                );
                roots.push(home.join(".leveler"));
            }
            _ => {}
        }
    }
    roots
}

/// 注入给子 Agent 的 scoped caller 环境变量名（MCP/CLI 读取并回传给 Gateway）。
pub const CALLER_TASK_ENV: &str = "MUXLAYER_CALLER_TASK_ID";
pub const CALLER_TOKEN_ENV: &str = "MUXLAYER_CALLER_TOKEN";

/// 读取当前进程（被 Gateway 启动的 Agent 子进程）携带的 caller 凭据。
pub fn current_caller_env() -> (Option<String>, Option<String>) {
    (
        std::env::var(CALLER_TASK_ENV)
            .ok()
            .filter(|v| !v.is_empty()),
        std::env::var(CALLER_TOKEN_ENV)
            .ok()
            .filter(|v| !v.is_empty()),
    )
}

pub fn timeout_duration(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn git(repo: &Path, args: &[&str]) {
        let out = hardened_git(repo, args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        git(path, &["init", "-q"]);
        git(path, &["config", "user.email", "t@example.com"]);
        git(path, &["config", "user.name", "t"]);
        std::fs::write(path.join("a.txt"), "one\n").unwrap();
        std::fs::write(path.join("b.txt"), "two\n").unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "-qm", "init"]);
        dir
    }

    #[test]
    fn identity_detects_git_and_non_git_workspaces() {
        let repo = init_repo();
        let identity = detect_identity(repo.path());
        assert!(identity.is_git);
        assert_eq!(identity.dirty_state, "clean");
        assert!(identity.workspace_id.starts_with("ws_"));
        assert!(identity.repository_id.is_some());
        assert!(identity.base_commit.is_some());
        assert!(identity.base_tree.is_some());

        let plain = tempfile::tempdir().unwrap();
        let identity = detect_identity(plain.path());
        assert!(!identity.is_git);
        assert_eq!(identity.dirty_state, "non_git");
    }

    #[test]
    fn changes_exclude_unchanged_preexisting_user_modifications() {
        let repo = init_repo();
        let path = repo.path();
        // 用户已有未提交修改 + 未跟踪文件。
        std::fs::write(path.join("a.txt"), "user edit\n").unwrap();
        std::fs::write(path.join("user.txt"), "user untracked\n").unwrap();
        let baseline = capture_baseline(path).unwrap();
        assert!(baseline.identity.dirty_state == "dirty");
        // 任务期间：修改 b.txt，新增 new.txt；a.txt 与 user.txt 未变化。
        std::fs::write(path.join("b.txt"), "agent edit\nline2\n").unwrap();
        std::fs::write(path.join("new.txt"), "new file\n").unwrap();
        let report = compute_changes(&baseline, path);
        let paths: Vec<&str> = report.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["b.txt", "new.txt"]);
        assert_eq!(report.files[0].status, "modified");
        assert_eq!(report.files[1].status, "untracked");
        assert!(report.base_dirty);
        assert!(report.diff.contains("b.txt"));
        assert!(!report.diff.contains("a.txt"));
    }

    #[test]
    fn changes_capture_delete_rename_and_add() {
        let repo = init_repo();
        let path = repo.path();
        let baseline = capture_baseline(path).unwrap();
        std::fs::rename(path.join("a.txt"), path.join("renamed.txt")).unwrap();
        std::fs::remove_file(path.join("b.txt")).unwrap();
        std::fs::write(path.join("c.txt"), "three\n").unwrap();
        git(path, &["add", "-A"]);
        let report = compute_changes(&baseline, path);
        let by_path: BTreeMap<&str, &ChangedFile> =
            report.files.iter().map(|f| (f.path.as_str(), f)).collect();
        assert_eq!(by_path["b.txt"].status, "deleted");
        assert_eq!(by_path["c.txt"].status, "added");
        assert_eq!(by_path["renamed.txt"].status, "renamed");
        assert_eq!(by_path["renamed.txt"].old_path.as_deref(), Some("a.txt"));
    }

    #[test]
    fn worktree_create_list_and_safe_remove() {
        let repo = init_repo();
        let data = tempfile::tempdir().unwrap();
        let (wt, branch, base) =
            create_worktree(repo.path(), data.path(), "task-1234abcd").unwrap();
        assert!(wt.is_dir());
        assert_eq!(branch, "muxlayer/r1-task-123");
        assert_eq!(base.len(), 40);
        assert!(branch_merged(repo.path(), &branch));
        // 未合并提交/脏工作区时拒绝删除。
        std::fs::write(wt.join("x.txt"), "x\n").unwrap();
        assert!(remove_worktree(repo.path(), &wt, &branch, false).is_err());
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-qm", "work"]);
        assert!(!branch_merged(repo.path(), &branch));
        assert!(remove_worktree(repo.path(), &wt, &branch, false).is_err());
        // 明确 discard 才清理。
        remove_worktree(repo.path(), &wt, &branch, true).unwrap();
        assert!(!wt.exists());
    }

    #[test]
    fn worktree_starts_from_head_and_does_not_copy_uncommitted_changes() {
        let repo = init_repo();
        let path = repo.path();
        std::fs::write(path.join("a.txt"), "dirty\n").unwrap();
        let data = tempfile::tempdir().unwrap();
        let (wt, _branch, _base) = create_worktree(path, data.path(), "task-dirty").unwrap();
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "one\n");
        assert!(!wt.join("dirty-new.txt").exists());
    }
}
