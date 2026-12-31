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
/// 单个未跟踪文件的真实内容 Diff 上限；超过时展示前 N 字节并标注截断。
pub const MAX_UNTRACKED_DIFF_BYTES: usize = 64 * 1024;
const MAX_UNTRACKED_TOTAL_DIFF_BYTES: usize = 256 * 1024;
const MAX_UNTRACKED_BASELINE_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_UNTRACKED_BASELINE_FILES: usize = 512;
/// Bound the work `compute_changes` performs on untracked files. A workspace
/// with tens of thousands of generated files must not make terminal capture
/// read/hash every one of them.
const MAX_CHANGED_UNTRACKED_FILES: usize = 256;
const MAX_CHANGED_UNTRACKED_SCAN_BYTES: u64 = 8 * 1024 * 1024;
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

/// 文件内容的 SHA-256（十六进制）。优先使用系统自带 hasher（性能稳定），
/// 不可用时退回内置实现。
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    #[cfg(target_os = "macos")]
    if Path::new("/usr/bin/shasum").exists() {
        let output = Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(path)
            .env("LC_ALL", "C")
            .output()?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(hash) = text.split_whitespace().next() {
                if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok(hash.to_ascii_lowercase());
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    if Path::new("/usr/bin/sha256sum").exists() {
        let output = Command::new("/usr/bin/sha256sum")
            .arg(path)
            .env("LC_ALL", "C")
            .output()?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(hash) = text.split_whitespace().next() {
                if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok(hash.to_ascii_lowercase());
                }
            }
        }
    }
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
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
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn file_hash(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        // 符号链接本身不可跟随读取，但目标变化必须改变哈希，否则 tracked /
        // 既有 untracked 符号链接被改指他处时 diff 完全看不到变化。
        let target = std::fs::read_link(path).ok()?;
        return Some(sha256_hex(
            format!("symlink:{}", target.to_string_lossy()).as_bytes(),
        ));
    }
    if !meta.is_file() {
        return None;
    }
    if meta.len() > 64 * 1024 * 1024 {
        return Some(format!("large:{}", meta.len()));
    }
    read_limited(path, 64 * 1024 * 1024).map(|bytes| sha256_hex(&bytes))
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

fn binary_kind(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(b"%PDF-") {
        "application/pdf"
    } else if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        "application/zip"
    } else if bytes.starts_with(b"\x1f\x8b") {
        "application/gzip"
    } else if bytes.starts_with(b"\x7fELF") {
        "application/x-elf"
    } else if bytes[..bytes.len().min(4)]
        .iter()
        .enumerate()
        .any(|(i, b)| matches!((i, b), (0, 0xfe) | (0, 0xcf) | (0, 0xca) | (0, 0xce)))
    {
        "application/x-macho"
    } else {
        "binary"
    }
}

/// 受控读取工作区内的普通文件：拒绝绝对路径/`..`、拒绝符号链接（不跟随到
/// 工作区外），并再次校验规范化路径仍位于工作区内。
fn safe_workspace_file(cwd: &Path, rel: &str) -> Result<(PathBuf, u64), &'static str> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("path escapes workspace");
    }
    let full = cwd.join(rel_path);
    let meta = std::fs::symlink_metadata(&full).map_err(|_| "unreadable")?;
    if meta.file_type().is_symlink() {
        return Err("symlink is not followed");
    }
    if !meta.is_file() {
        return Err("not a regular file");
    }
    let canon_root = std::fs::canonicalize(cwd).map_err(|_| "workspace unreadable")?;
    let canon = std::fs::canonicalize(&full).map_err(|_| "unreadable")?;
    if !canon.starts_with(&canon_root) {
        return Err("outside workspace");
    }
    Ok((full, meta.len()))
}

/// 读取最多 `limit + 1` 字节，返回 (前 limit 字节, 文件总大小)。
fn read_bounded(path: &Path, limit: usize) -> Result<(Vec<u8>, u64), &'static str> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|_| "unreadable")?;
    let meta = file.metadata().map_err(|_| "unreadable")?;
    if !meta.is_file() {
        return Err("not a regular file");
    }
    let size = meta.len();
    let mut bytes = Vec::with_capacity(limit.min(size as usize));
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| "unreadable")?;
    Ok((bytes, size))
}

fn line_stats(path: &Path) -> Option<(u64, bool)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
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
    let (ok, toplevel, _) = git_output(&canonical, &["rev-parse", "--show-toplevel"]).unwrap_or((
        false,
        String::new(),
        String::new(),
    ));
    let toplevel = toplevel.trim();
    if ok && !toplevel.is_empty() {
        let root = std::fs::canonicalize(toplevel).unwrap_or_else(|_| PathBuf::from(toplevel));
        let root_str = root.to_string_lossy().to_string();
        let workspace_id = format!("ws_{}", short_id(&root_str, 16));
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
            canonical_path: root_str.clone(),
            is_git: true,
            repository_id,
            git_common_dir,
            worktree_id: Some(format!("wt_{}", short_id(&root_str, 12))),
            branch,
            base_commit,
            base_tree,
            dirty_state,
        };
    }
    WorkspaceIdentity {
        workspace_id: format!("ws_{}", short_id(&canonical_str, 16)),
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
    /// 执行前已存在的未跟踪文件内容快照（仅普通文件且不超过上限）；用于区分
    /// Agent 新建文件与用户原有未跟踪文件被修改，并生成真实差异。
    pub untracked_baseline: BTreeMap<String, Vec<u8>>,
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
        let mut untracked_baseline = BTreeMap::new();
        let mut baseline_bytes = 0usize;
        for (code, path, old) in &status {
            if code == "??" {
                git_untracked.insert(path.clone());
                let full = cwd.join(path);
                git_dirty.insert(path.clone(), file_hash(&full));
                if untracked_baseline.len() < MAX_UNTRACKED_BASELINE_FILES {
                    if let Ok((safe, size)) = safe_workspace_file(cwd, path) {
                        if size <= MAX_UNTRACKED_DIFF_BYTES as u64
                            && baseline_bytes.saturating_add(size as usize)
                                <= MAX_UNTRACKED_BASELINE_TOTAL_BYTES
                        {
                            if let Ok((bytes, _)) = read_bounded(&safe, MAX_UNTRACKED_DIFF_BYTES) {
                                baseline_bytes += bytes.len();
                                untracked_baseline.insert(path.clone(), bytes);
                            }
                        }
                    }
                }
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
            untracked_baseline,
            file_snapshot: BTreeMap::new(),
            snapshot_note: None,
        })
    } else {
        let (snapshot, note) = snapshot_non_git(cwd);
        Ok(WorkspaceBaseline {
            identity,
            git_dirty: BTreeMap::new(),
            git_untracked: BTreeSet::new(),
            untracked_baseline: BTreeMap::new(),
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
                        size_bytes: if binary {
                            std::fs::metadata(cwd.join(path)).ok().map(|m| m.len())
                        } else {
                            None
                        },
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
                        size_bytes: if binary {
                            std::fs::metadata(cwd.join(path)).ok().map(|m| m.len())
                        } else {
                            None
                        },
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
                    size_bytes: None,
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
    // Unstaged renames/moves (`mv` without `git add`) appear as a tracked
    // deletion plus an untracked file. Pair exact-content pairs without
    // touching the index so the report shows renamed/moved instead of
    // deleted+untracked.
    let mut paired_new: BTreeSet<String> = BTreeSet::new();
    let mut renamed_old: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut rename_diffs = String::new();
    {
        let mut new_by_hash: BTreeMap<String, std::collections::VecDeque<String>> = BTreeMap::new();
        for path in &untracked_now {
            if baseline.git_untracked.contains(path) {
                continue;
            }
            if let Ok((full, _)) = safe_workspace_file(cwd, path) {
                if let Some(hash) = file_hash(&full) {
                    new_by_hash.entry(hash).or_default().push_back(path.clone());
                }
            }
        }
        for (code, path, _) in &name_status {
            if code != "D" {
                continue;
            }
            let spec = format!("{base}:{path}");
            let Ok(output) = hardened_git(cwd, &["show", &spec]).output() else {
                continue;
            };
            if !output.status.success() || output.stdout.len() > 8 * 1024 * 1024 {
                continue;
            }
            let hash = sha256_hex(&output.stdout);
            let Some(queue) = new_by_hash.get_mut(&hash) else {
                continue;
            };
            let Some(new_path) = queue.pop_front() else {
                continue;
            };
            let moved = Path::new(path).parent() != Path::new(&new_path).parent();
            let status_name = if moved { "moved" } else { "renamed" };
            renamed_old.insert(path.clone(), (new_path.clone(), status_name.to_string()));
            paired_new.insert(new_path.clone());
            push_diff_line(
                &mut rename_diffs,
                &format!(
                    "diff --git a/{path} b/{new_path}\nsimilarity index 100%\nrename from {path}\nrename to {new_path}\n"
                ),
            );
        }
    }
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut untracked: Vec<String> = Vec::new();
    let mut additions = 0u64;
    let mut deletions = 0u64;
    let mut include_for_diff: Vec<String> = Vec::new();

    for (status_code, path, old) in name_status {
        if let Some((new_path, status_name)) = renamed_old.get(&path) {
            files.push(ChangedFile {
                path: new_path.clone(),
                old_path: Some(path.clone()),
                status: status_name.clone(),
                additions: 0,
                deletions: 0,
                binary: false,
                size_bytes: None,
            });
            continue;
        }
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
            "R" => {
                let moved = old
                    .as_deref()
                    .is_some_and(|old| Path::new(old).parent() != Path::new(&path).parent());
                (if moved { "moved" } else { "renamed" }, old)
            }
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
            size_bytes: if binary {
                std::fs::metadata(cwd.join(&path)).ok().map(|m| m.len())
            } else {
                None
            },
        });
        include_for_diff.push(path);
    }
    let mut untracked_diff = rename_diffs;
    let mut content_truncated = false;
    let mut untracked_processed = 0usize;
    let mut untracked_scanned_bytes = 0u64;
    for path in &untracked_now {
        if paired_new.contains(path) {
            continue;
        }
        if untracked_processed >= MAX_CHANGED_UNTRACKED_FILES
            || untracked_scanned_bytes >= MAX_CHANGED_UNTRACKED_SCAN_BYTES
        {
            content_truncated = true;
            push_diff_line(
                &mut untracked_diff,
                &format!(
                    "# truncated: untracked scan stopped after {MAX_CHANGED_UNTRACKED_FILES} files / {MAX_CHANGED_UNTRACKED_SCAN_BYTES} bytes\n"
                ),
            );
            break;
        }
        untracked_processed += 1;
        let preexisting = baseline.git_untracked.contains(path);
        if preexisting {
            let before = baseline.git_dirty.get(path).cloned().flatten();
            if before == file_hash(&cwd.join(path)) {
                continue;
            }
        }
        match safe_workspace_file(cwd, path) {
            Err(reason) => {
                if !preexisting {
                    untracked.push(path.clone());
                }
                files.push(ChangedFile {
                    path: path.clone(),
                    old_path: None,
                    status: if preexisting {
                        "modified"
                    } else {
                        "unavailable"
                    }
                    .into(),
                    additions: 0,
                    deletions: 0,
                    binary: false,
                    size_bytes: None,
                });
                if untracked_diff.len() < MAX_UNTRACKED_TOTAL_DIFF_BYTES {
                    push_diff_line(
                        &mut untracked_diff,
                        &format!(
                            "diff --git a/{path} b/{path}\n# unavailable: {path} ({reason})\n"
                        ),
                    );
                } else {
                    content_truncated = true;
                }
            }
            Ok((full, size)) => {
                let (bytes, total) = read_bounded(&full, MAX_UNTRACKED_DIFF_BYTES)
                    .unwrap_or_else(|_| (Vec::new(), size));
                untracked_scanned_bytes = untracked_scanned_bytes.saturating_add(total);
                let truncated = total > MAX_UNTRACKED_DIFF_BYTES as u64;
                if truncated {
                    content_truncated = true;
                }
                let binary =
                    is_binary(&bytes) || (!truncated && std::str::from_utf8(&bytes).is_err());
                if binary {
                    let kind = binary_kind(&bytes);
                    let status = if preexisting { "modified" } else { "untracked" };
                    if !preexisting {
                        untracked.push(path.clone());
                    }
                    files.push(ChangedFile {
                        path: path.clone(),
                        old_path: None,
                        status: status.into(),
                        additions: 0,
                        deletions: 0,
                        binary: true,
                        size_bytes: Some(total),
                    });
                    if untracked_diff.len() < MAX_UNTRACKED_TOTAL_DIFF_BYTES {
                        push_diff_line(
                            &mut untracked_diff,
                            &format!(
                                "diff --git a/{path} b/{path}\n{}# binary: {kind}, {total} bytes\nBinary files {} and b/{path} differ\n",
                                if preexisting { "" } else { "new file mode 100644\n" },
                                if preexisting { format!("a/{path}") } else { "/dev/null".into() },
                            ),
                        );
                    } else {
                        content_truncated = true;
                    }
                    continue;
                }
                let mut text = String::from_utf8_lossy(&bytes).to_string();
                if truncated {
                    // 截断时保留完整行边界（若无换行则保留合法 UTF-8 边界）。
                    if let Some(cut) = text.rfind('\n') {
                        text.truncate(cut + 1);
                    } else if text.len() > 4096 {
                        let mut cut = text.len().min(4096);
                        while cut > 0 && !text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        text.truncate(cut);
                    }
                }
                let new_lines = text_lines(&text);
                let new_line_count = if truncated {
                    count_file_lines_streaming(&full).unwrap_or(new_lines.len() as u64)
                } else {
                    new_lines.len() as u64
                };
                let emit_diff = untracked_diff.len() < MAX_UNTRACKED_TOTAL_DIFF_BYTES;
                if !emit_diff {
                    content_truncated = true;
                }
                if preexisting {
                    let old = baseline.untracked_baseline.get(path);
                    let old_text = old.map(|bytes| String::from_utf8_lossy(bytes).to_string());
                    let old_lines = old_text
                        .as_deref()
                        .map(text_lines)
                        .map(|lines| lines.len() as u64)
                        .unwrap_or(0);
                    additions += new_line_count;
                    deletions += old_lines;
                    files.push(ChangedFile {
                        path: path.clone(),
                        old_path: None,
                        status: "modified".into(),
                        additions: new_line_count,
                        deletions: old_lines,
                        binary: false,
                        size_bytes: None,
                    });
                    if emit_diff {
                        push_modified_text_diff(
                            &mut untracked_diff,
                            path,
                            old_text.as_deref(),
                            &text,
                        );
                    }
                } else {
                    untracked.push(path.clone());
                    additions += new_line_count;
                    files.push(ChangedFile {
                        path: path.clone(),
                        old_path: None,
                        status: "untracked".into(),
                        additions: new_line_count,
                        deletions: 0,
                        binary: false,
                        size_bytes: None,
                    });
                    if emit_diff {
                        push_new_text_diff(&mut untracked_diff, path, &text);
                    }
                }
                if truncated {
                    if emit_diff {
                        push_diff_line(
                            &mut untracked_diff,
                            &format!(
                                "# truncated: {path} is {total} bytes; showing first {} bytes\n",
                                bytes.len()
                            ),
                        );
                    } else {
                        push_diff_line(
                            &mut untracked_diff,
                            &format!("# truncated: {path} omitted from diff (untracked diff limit reached)\n"),
                        );
                    }
                } else if !emit_diff {
                    push_diff_line(
                        &mut untracked_diff,
                        &format!("# truncated: {path} omitted from diff (untracked diff limit reached)\n"),
                    );
                }
            }
        }
    }
    // 用户原有的未跟踪文件在任务期间被删除（且未被加入索引）。
    for path in &baseline.git_untracked {
        if untracked_now.contains(path) {
            continue;
        }
        let tracked_now = status
            .iter()
            .any(|(code, status_path, _)| status_path == path && code != "??");
        if tracked_now {
            continue;
        }
        let old = baseline.untracked_baseline.get(path);
        let old_text = old.map(|bytes| String::from_utf8_lossy(bytes).to_string());
        let old_lines = old_text
            .as_deref()
            .map(text_lines)
            .map(|lines| lines.len() as u64)
            .unwrap_or(0);
        let binary =
            old.is_some_and(|bytes| is_binary(bytes) || std::str::from_utf8(bytes).is_err());
        deletions += old_lines;
        files.push(ChangedFile {
            path: path.clone(),
            old_path: None,
            status: "deleted".into(),
            additions: 0,
            deletions: old_lines,
            binary,
            size_bytes: if binary {
                std::fs::metadata(cwd.join(path)).ok().map(|m| m.len())
            } else {
                None
            },
        });
        match old_text.as_deref() {
            Some(text) => push_deleted_text_diff(&mut untracked_diff, path, text),
            None => push_diff_line(
                &mut untracked_diff,
                &format!(
                    "diff --git a/{path} b/{path}\ndeleted file mode 100644\n# deleted: {path} (previous content unavailable)\n"
                ),
            ),
        }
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
    if !untracked_diff.is_empty() {
        if !diff.is_empty() && !diff.ends_with('\n') {
            diff.push('\n');
        }
        diff.push_str(&untracked_diff);
    }
    let (diff, diff_truncated) = truncate_diff(&diff);
    let diff_truncated = diff_truncated || content_truncated;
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

fn push_diff_line(diff: &mut String, chunk: &str) {
    diff.push_str(chunk);
    if !diff.ends_with('\n') {
        diff.push('\n');
    }
}

/// Bound on how many bytes are streamed to estimate line counts for a
/// truncated untracked text file. Keeps change capture O(1) for huge files and
/// prevents holding the service state lock during an unbounded read.
const MAX_LINE_COUNT_STREAM_BYTES: u64 = 8 * 1024 * 1024;

fn count_file_lines_streaming(path: &Path) -> Option<u64> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = [0u8; 64 * 1024];
    let mut newlines = 0u64;
    let mut total = 0u64;
    let mut last = 0u8;
    let mut capped = false;
    loop {
        if total >= MAX_LINE_COUNT_STREAM_BYTES {
            capped = true;
            break;
        }
        let want = (MAX_LINE_COUNT_STREAM_BYTES - total).min(buf.len() as u64) as usize;
        let n = file.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        newlines += buf[..n].iter().filter(|b| **b == b'\n').count() as u64;
        total += n as u64;
        last = buf[n - 1];
        if total >= MAX_LINE_COUNT_STREAM_BYTES {
            capped = true;
            break;
        }
    }
    let trailing = if total == 0 || last == b'\n' || capped {
        0
    } else {
        1
    };
    Some(newlines + trailing)
}

fn text_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn push_text_lines(diff: &mut String, prefix: char, text: &str) {
    for line in text_lines(text) {
        diff.push(prefix);
        diff.push_str(line);
        diff.push('\n');
    }
    if !text.is_empty() && !text.ends_with('\n') {
        diff.push_str("\\ No newline at end of file\n");
    }
}

fn push_new_text_diff(diff: &mut String, path: &str, text: &str) {
    let count = text_lines(text).len();
    push_diff_line(
        diff,
        &format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n"
        ),
    );
    if count == 0 {
        push_diff_line(diff, &format!("# empty file (0 bytes): {path}"));
        return;
    }
    push_diff_line(diff, &format!("@@ -0,0 +1,{count} @@"));
    push_text_lines(diff, '+', text);
}

fn push_modified_text_diff(diff: &mut String, path: &str, old: Option<&str>, new: &str) {
    let new_count = text_lines(new).len();
    push_diff_line(diff, &format!("diff --git a/{path} b/{path}"));
    match old {
        Some(old) => {
            let old_count = text_lines(old).len();
            push_diff_line(diff, &format!("--- a/{path}\n+++ b/{path}"));
            push_diff_line(diff, &format!("@@ -1,{old_count} +1,{new_count} @@"));
            push_text_lines(diff, '-', old);
            push_text_lines(diff, '+', new);
        }
        None => {
            push_diff_line(diff, &format!("--- a/{path}\n+++ b/{path}"));
            push_diff_line(
                diff,
                &format!("# previous content unavailable; showing current content ({new_count} lines)\n@@ -0,0 +1,{new_count} @@"),
            );
            push_text_lines(diff, '+', new);
        }
    }
}

fn push_deleted_text_diff(diff: &mut String, path: &str, old: &str) {
    let old_count = text_lines(old).len();
    push_diff_line(
        diff,
        &format!(
            "diff --git a/{path} b/{path}\ndeleted file mode 100644\n--- a/{path}\n+++ /dev/null"
        ),
    );
    if old_count == 0 {
        push_diff_line(diff, &format!("# empty file deleted: {path}"));
        return;
    }
    push_diff_line(diff, &format!("@@ -1,{old_count} +0,0 @@"));
    push_text_lines(diff, '-', old);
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
    write_macos_sandbox_profile_with(dir, allowed_writable, &[], &[])
}

/// 与 `write_macos_sandbox_profile` 相同，并允许调用方追加精确的读取边界：
/// 先拒绝 `deny_read_subpaths` 下的读取，再放行 `allow_read_literals` 中的单个文件
/// （用于只读挂载用户的 Agent 配置，而不暴露同目录下的会话历史）。
pub fn write_macos_sandbox_profile_with(
    dir: &Path,
    allowed_writable: &[PathBuf],
    deny_read_subpaths: &[PathBuf],
    allow_read_literals: &[PathBuf],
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
        if let Ok(canon) = std::fs::canonicalize(path) {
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
    for path in deny_read_subpaths {
        let path = canonical_or_self(path);
        let text = path.to_string_lossy();
        if text != "/" {
            profile.push_str(&format!(
                "(deny file-read* (subpath \"{}\"))\n",
                sb_quote(&text)
            ));
        }
    }
    for path in allow_read_literals {
        let path = canonical_or_self(path);
        let text = path.to_string_lossy();
        if text != "/" {
            profile.push_str(&format!(
                "(allow file-read* (literal \"{}\"))\n",
                sb_quote(&text)
            ));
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
                // Claude Code runs with CLAUDE_CONFIG_DIR pointing at an isolated
                // per-session copy (see claude::prepare_claude_config); all runtime
                // state (shell-snapshots, rm-guard, session-env, projects, .claude.json)
                // is written inside that session dir, never to the user's ~/.claude
                // or ~/.claude.json. Keep the user configuration read-only.
            }
            "codex" => {
                roots.push(
                    std::env::var("CODEX_HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|_| home.join(".codex")),
                );
            }
            "pi" => {
                // Pi 只写通过 PI_CODING_AGENT_DIR 传入的隔离运行目录（内含指向
                // 用户配置的只读链接与独立锁文件）；用户真实的 ~/.pi/agent 不再
                // 可写，会话历史目录也不会暴露给任务。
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

/// Gateway 服务 token/锁文件路径：由 session_dir（data_dir/agent-sessions/<agent>/<session>）
/// 反推 data_dir。沙箱中的 Agent 不需要读取这些文件——MCP/CLI 使用自身 scoped
/// caller token 建立 caller-bound IPC 连接。
pub fn gateway_token_files(session_dir: &Path) -> Vec<PathBuf> {
    let mut data_dir = session_dir;
    for _ in 0..3 {
        match data_dir.parent() {
            Some(parent) => data_dir = parent,
            None => break,
        }
    }
    let service = data_dir.join("agent-service");
    vec![
        service.join("token"),
        service.join("service.lock"),
        service.join("service.log"),
    ]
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

    #[test]
    fn untracked_files_render_real_content_diff_without_touching_the_index() {
        let repo = init_repo();
        let path = repo.path();
        let baseline = capture_baseline(path).unwrap();
        std::fs::create_dir_all(path.join("nested dir")).unwrap();
        std::fs::write(
            path.join("nested dir/新增 文件.txt"),
            "中文第一行\nsecond line\n",
        )
        .unwrap();
        std::fs::write(path.join("multi.txt"), "alpha\nbeta\n").unwrap();
        std::fs::write(path.join("empty.txt"), "").unwrap();
        std::fs::write(path.join("blob.bin"), b"\x89PNG\r\n\x1a\n\x00\x01\x02").unwrap();
        let report = compute_changes(&baseline, path);
        let by_path: BTreeMap<&str, &ChangedFile> =
            report.files.iter().map(|f| (f.path.as_str(), f)).collect();
        assert_eq!(by_path["multi.txt"].status, "untracked");
        assert_eq!(by_path["multi.txt"].additions, 2);
        assert_eq!(by_path["empty.txt"].additions, 0);
        assert!(by_path["blob.bin"].binary);
        assert_eq!(by_path["nested dir/新增 文件.txt"].additions, 2);
        assert!(report.diff.contains("+alpha\n+beta\n"));
        assert!(report.diff.contains("+中文第一行\n+second line\n"));
        assert!(report.diff.contains("diff --git a/multi.txt b/multi.txt"));
        assert!(report.diff.contains("new file mode 100644"));
        assert!(report.diff.contains("image/png, 11 bytes"));
        assert!(report
            .diff
            .contains("Binary files /dev/null and b/blob.bin differ"));
        assert!(report.diff.contains("empty file (0 bytes): empty.txt"));
        assert!(report.diff.contains("nested dir/新增 文件.txt"));
        assert!(!report.diff_truncated);
        // 不执行 git add：索引与暂存区保持不变。
        let staged = git_stdout(path, &["diff", "--cached", "--name-only"]).unwrap();
        assert!(staged.trim().is_empty(), "index must stay clean: {staged}");
        let status = git_stdout(path, &["status", "--porcelain=v1"]).unwrap();
        assert!(
            status.lines().all(|line| line.starts_with("?? ")),
            "{status}"
        );
    }

    #[test]
    fn large_untracked_file_is_truncated_with_explanation() {
        let repo = init_repo();
        let path = repo.path();
        let baseline = capture_baseline(path).unwrap();
        let big = "line-0123456789\n".repeat(MAX_UNTRACKED_DIFF_BYTES / 8);
        assert!(big.len() > MAX_UNTRACKED_DIFF_BYTES);
        std::fs::write(path.join("big.txt"), &big).unwrap();
        let report = compute_changes(&baseline, path);
        assert!(report.diff_truncated);
        assert!(report.diff.contains("# truncated: big.txt is"));
        assert!(report.diff.contains("+line-0123456789"));
        assert!(report
            .files
            .iter()
            .any(|f| f.path == "big.txt" && f.status == "untracked"));
    }

    #[test]
    fn untracked_symlink_is_not_followed_outside_the_workspace() {
        let repo = init_repo();
        let path = repo.path();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "TOP-SECRET-OUTSIDE\n").unwrap();
        let baseline = capture_baseline(path).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, path.join("link.txt")).unwrap();
        let report = compute_changes(&baseline, path);
        assert!(!report.diff.contains("TOP-SECRET-OUTSIDE"));
        let entry = report
            .files
            .iter()
            .find(|f| f.path == "link.txt")
            .expect("symlink should be listed as unavailable");
        assert_eq!(entry.status, "unavailable");
        assert!(report.diff.contains("symlink is not followed"));
        assert!(report.diff.contains("unavailable: link.txt"));
    }

    #[test]
    fn preexisting_untracked_modification_is_not_mislabeled_as_agent_new_file() {
        let repo = init_repo();
        let path = repo.path();
        std::fs::write(path.join("user.txt"), "user line one\n").unwrap();
        let baseline = capture_baseline(path).unwrap();
        std::fs::write(path.join("user.txt"), "user line one\nagent appended\n").unwrap();
        let report = compute_changes(&baseline, path);
        let entry = report
            .files
            .iter()
            .find(|f| f.path == "user.txt")
            .expect("changed pre-existing untracked file is reported");
        assert_eq!(entry.status, "modified");
        assert!(!report.untracked.contains(&"user.txt".to_string()));
        assert!(report.diff.contains("-user line one"));
        assert!(report.diff.contains("+user line one"));
        assert!(report.diff.contains("+agent appended"));
        assert!(report.base_dirty);
    }

    #[test]
    fn workspace_identity_uses_git_toplevel_for_subdirectories() {
        let repo = init_repo();
        let sub = repo.path().join("nested").join("dir");
        std::fs::create_dir_all(&sub).unwrap();
        let root = detect_identity(repo.path());
        let nested = detect_identity(&sub);
        assert_eq!(
            root.workspace_id, nested.workspace_id,
            "subdirectory must share the repository workspace lease id"
        );
        assert_eq!(root.worktree_id, nested.worktree_id);
        assert_eq!(root.repository_id, nested.repository_id);
    }

    #[test]
    fn untracked_scan_is_bounded_after_the_file_count_limit() {
        let repo = init_repo();
        let path = repo.path();
        let baseline = capture_baseline(path).unwrap();
        for index in 0..(MAX_CHANGED_UNTRACKED_FILES + 5) {
            std::fs::write(path.join(format!("new-{index:03}.txt")), "x\n").unwrap();
        }
        let report = compute_changes(&baseline, path);
        assert!(
            report.files.len() <= MAX_CHANGED_UNTRACKED_FILES,
            "untracked scan returned {} files",
            report.files.len()
        );
        assert!(
            report.diff.contains("untracked scan stopped after"),
            "truncated scan must be called out in the diff"
        );
    }

    #[test]
    fn deleted_preexisting_untracked_file_is_reported_with_old_content() {
        let repo = init_repo();
        let path = repo.path();
        std::fs::write(path.join("user.txt"), "keep me\nsecond\n").unwrap();
        let baseline = capture_baseline(path).unwrap();
        std::fs::remove_file(path.join("user.txt")).unwrap();
        let report = compute_changes(&baseline, path);
        let entry = report
            .files
            .iter()
            .find(|f| f.path == "user.txt")
            .expect("deleted pre-existing untracked file is reported");
        assert_eq!(entry.status, "deleted");
        assert_eq!(entry.deletions, 2);
        assert!(report.diff.contains("-keep me"));
        assert!(report.diff.contains("-second"));
    }

    #[test]
    fn unstaged_rename_and_move_are_paired_without_touching_the_index() {
        let repo = init_repo();
        let path = repo.path();
        let baseline = capture_baseline(path).unwrap();
        std::fs::create_dir_all(path.join("sub")).unwrap();
        std::fs::rename(path.join("a.txt"), path.join("sub/a.txt")).unwrap();
        let report = compute_changes(&baseline, path);
        let entry = report.files.iter().find(|f| f.path == "sub/a.txt").unwrap();
        assert_eq!(entry.status, "moved");
        assert_eq!(entry.old_path.as_deref(), Some("a.txt"));
        assert!(!report.files.iter().any(|f| f.path == "a.txt"));
        assert!(report.untracked.is_empty(), "{:?}", report.untracked);
        assert!(report.diff.contains("rename from a.txt"));
        let cached = git_stdout(path, &["diff", "--cached", "--name-only"]).unwrap();
        assert!(
            cached.trim().is_empty(),
            "test/acceptance must not stage: {cached}"
        );
    }

    #[test]
    fn moved_file_uses_moved_status_when_directory_changes() {
        let repo = init_repo();
        let path = repo.path();
        let baseline = capture_baseline(path).unwrap();
        std::fs::create_dir_all(path.join("sub")).unwrap();
        std::fs::rename(path.join("a.txt"), path.join("sub/a.txt")).unwrap();
        git(path, &["add", "-A"]);
        let report = compute_changes(&baseline, path);
        let entry = report.files.iter().find(|f| f.path == "sub/a.txt").unwrap();
        assert_eq!(entry.status, "moved");
        assert_eq!(entry.old_path.as_deref(), Some("a.txt"));
    }
}
