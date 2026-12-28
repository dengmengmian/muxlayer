//! Backend-authoritative protection and exclusion rules.
//!
//! Protection only ever widens: built-ins cannot be disabled and every user
//! rule adds to the protected set. Matching is component-aware, ASCII
//! case-insensitive (APFS is case-insensitive by default) and never follows a
//! path string for deletion — this module only answers yes/no questions.

use std::path::{Component, Path, PathBuf};

use crate::types::ProtectionRule;

#[derive(Debug, Clone)]
pub struct BuiltinRule {
    pub id: &'static str,
    pub kind: &'static str,
    pub value: &'static str,
    pub note: &'static str,
}

/// Built-in rules shown read-only in Settings. Matching is implemented by
/// `builtin_protection_reason`; the list exists so the UI and audit can show
/// exactly what is always protected.
pub fn builtin_rules() -> Vec<BuiltinRule> {
    vec![
        BuiltinRule {
            id: "builtin:system",
            kind: "path",
            value: "/System, /usr (除 /usr/local), /Library, /private/etc, /bin, /sbin, /dev",
            note: "系统关键路径，永不扫描清理",
        },
        BuiltinRule {
            id: "builtin:secrets",
            kind: "pattern",
            value: "**/.env*, **/*.pem, **/*.key, **/*.p12, **/*.p8, **/*.jks, **/*.keystore, **/id_rsa*, **/id_ed25519*, **/credentials*",
            note: "环境变量、密钥与凭据",
        },
        BuiltinRule {
            id: "builtin:ssh",
            kind: "path",
            value: "**/.ssh/**, **/.gnupg/**",
            note: "SSH / GPG 目录",
        },
        BuiltinRule {
            id: "builtin:git",
            kind: "path",
            value: "**/.git/**",
            note: "Git 管理目录",
        },
        BuiltinRule {
            id: "builtin:agent",
            kind: "path",
            value: "**/.claude/**, **/.codex/**, **/.cursor/**, **/.muxlayer/**, **/CLAUDE.md, **/AGENTS.md, **/MindSpace/**",
            note: "AI Agent 会话、配置与记忆数据（永久保护）",
        },
        BuiltinRule {
            id: "builtin:self",
            kind: "path",
            value: "MuxLayer 应用数据与运行目录",
            note: "不清理 MuxLayer 自身的数据与安装目录",
        },
        BuiltinRule {
            id: "builtin:locked",
            kind: "rule",
            value: "保护规则优先级最高，内置保护不可关闭",
            note: "仅可增加保护，不能关闭或通过批量/全选绕过",
        },
    ]
}

#[derive(Debug, Clone, Default)]
pub struct ProtectionPolicy {
    user_paths: Vec<(String, PathBuf)>,
    user_patterns: Vec<(String, String)>,
    excluded: Vec<(String, PathBuf)>,
    extra_protected: Vec<PathBuf>,
}

impl ProtectionPolicy {
    pub fn new(user_rules: &[ProtectionRule], extra_protected: &[PathBuf]) -> Self {
        let mut policy = ProtectionPolicy::default();
        for rule in user_rules {
            let value = rule.value.trim();
            if value.is_empty() || value.contains('\0') {
                continue;
            }
            match rule.kind.as_str() {
                "path" => {
                    let path = Path::new(value);
                    if !path.is_absolute() || has_parent_or_root_weird(path) {
                        continue;
                    }
                    let normalized = lexical_normalize(path);
                    policy
                        .user_paths
                        .push((format!("user-path:{}", rule.id), normalized));
                }
                "pattern" => {
                    if value.chars().count() > 512 {
                        continue;
                    }
                    policy
                        .user_patterns
                        .push((format!("user-pattern:{}", rule.id), value.to_string()));
                }
                "exclude" => {
                    let path = Path::new(value);
                    if !path.is_absolute() || has_parent_or_root_weird(path) {
                        continue;
                    }
                    let normalized = lexical_normalize(path);
                    policy
                        .excluded
                        .push((format!("user-exclude:{}", rule.id), normalized));
                }
                _ => {}
            }
        }
        for path in extra_protected {
            if path.is_absolute() {
                policy.extra_protected.push(lexical_normalize(path));
            }
        }
        policy
    }

    pub fn builtins() -> Self {
        Self::default()
    }

    /// Returns a human-readable reason when `path` must not be touched by any
    /// cleanup operation.
    pub fn is_protected(&self, path: &Path) -> Option<String> {
        if let Some(reason) = builtin_protection_reason(path) {
            return Some(reason.to_string());
        }
        for protected in &self.extra_protected {
            if path_under_any(path, protected) {
                return Some("MuxLayer 自身或内置保护路径".to_string());
            }
        }
        for (id, protected) in &self.user_paths {
            if path_under_any(path, protected) {
                let _ = id;
                return Some("用户保护目录".to_string());
            }
        }
        for (_id, pattern) in &self.user_patterns {
            if glob_matches(pattern, path) {
                return Some("用户保护规则".to_string());
            }
        }
        None
    }

    /// True when the path is excluded from scanning.
    pub fn is_excluded(&self, path: &Path) -> bool {
        for (_id, excluded) in &self.excluded {
            if path_under_any(path, excluded) {
                return true;
            }
        }
        false
    }

    /// Candidates are blocked when either the profile directory or the unit
    /// itself is protected/excluded.
    pub fn candidate_block_reason(&self, profile_dir: &Path, unit_path: &Path) -> Option<String> {
        if let Some(reason) = self.is_protected(profile_dir) {
            return Some(reason);
        }
        if let Some(reason) = self.is_protected(unit_path) {
            return Some(reason);
        }
        if self.is_excluded(profile_dir) || self.is_excluded(unit_path) {
            return Some("路径已被排除".to_string());
        }
        None
    }

    pub fn has_user_rules(&self) -> bool {
        !self.user_paths.is_empty() || !self.user_patterns.is_empty() || !self.excluded.is_empty()
    }
}

fn has_parent_or_root_weird(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path == Path::new("/") {
        return true;
    }
    path.components()
        .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
}

pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => out.push("/"),
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    out
}

/// Component-wise, ASCII case-insensitive containment (`child` == `parent` or
/// below it). Also tries canonicalized variants when they exist so a symlinked
/// alias cannot bypass a user protection rule.
fn path_under_any(path: &Path, protected: &Path) -> bool {
    let path_norm = lexical_normalize(path);
    if components_under(&path_norm, protected) {
        return true;
    }
    let Ok(canon_path) = std::fs::canonicalize(path) else {
        return false;
    };
    if components_under(&canon_path, protected) {
        return true;
    }
    if let Ok(canon_protected) = std::fs::canonicalize(protected) {
        if components_under(&canon_path, &canon_protected) {
            return true;
        }
        if components_under(&path_norm, &canon_protected) {
            return true;
        }
    }
    false
}

fn components_under(child: &Path, parent: &Path) -> bool {
    let c: Vec<String> = child
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let p: Vec<String> = parent
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    if p.is_empty() || c.len() < p.len() {
        return false;
    }
    c[..p.len()] == p[..]
}

fn builtin_protection_reason(path: &Path) -> Option<&'static str> {
    // System prefixes (with the documented /usr/local exception).
    const SYSTEM_PREFIXES: &[&str] = &[
        "/System",
        "/Library",
        "/private/etc",
        "/etc",
        "/bin",
        "/sbin",
        "/dev",
        "/Applications",
    ];
    if components_under(path, Path::new("/usr")) && !components_under(path, Path::new("/usr/local"))
    {
        return Some("系统关键路径");
    }
    for prefix in SYSTEM_PREFIXES {
        if components_under(path, Path::new(prefix)) {
            return Some("系统关键路径");
        }
    }

    for comp in path.components() {
        if let Component::Normal(os) = comp {
            let name = os.to_string_lossy().to_ascii_lowercase();
            if name == ".git" {
                return Some("Git 管理目录");
            }
            if name == ".ssh" || name == ".gnupg" {
                return Some("SSH/GPG 目录");
            }
            if matches!(
                name.as_str(),
                ".claude" | ".codex" | ".cursor" | ".muxlayer" | "mindspace"
            ) {
                return Some("AI Agent 数据/记忆目录");
            }
        }
    }

    let file_name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if file_name == "claude.md" || file_name == "agents.md" {
        return Some("AI Agent 指令/配置");
    }
    if file_name.starts_with(".env") {
        return Some("环境变量/密钥文件");
    }
    if file_name.starts_with("id_rsa")
        || file_name.starts_with("id_ed25519")
        || file_name.starts_with("id_ecdsa")
        || file_name.starts_with("id_dsa")
        || file_name.starts_with("credentials")
    {
        return Some("密钥/凭据文件");
    }
    if let Some(ext) = Path::new(&file_name).extension().and_then(|e| e.to_str()) {
        if matches!(
            ext,
            "pem" | "key" | "p12" | "p8" | "jks" | "keystore" | "mobileprovision"
        ) {
            return Some("密钥/证书文件");
        }
    }
    None
}

/// ASCII case-insensitive glob matching for protection patterns.
///
/// Supported syntax: `*` (within one path component), `?` (one char), `**`
/// (zero or more path components). A pattern without `/` matches any path
/// component; otherwise it matches a contiguous run of path components that
/// reaches the end of the path (or is anchored at `/` for absolute patterns).
pub fn glob_matches(pattern: &str, path: &Path) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern.contains('\0') {
        return false;
    }
    let normalized_pattern = pattern.replace('\\', "/");
    let anchored = normalized_pattern.starts_with('/');
    let pat_parts: Vec<String> = normalized_pattern
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if pat_parts.is_empty() {
        return false;
    }
    let segs: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    if segs.is_empty() {
        return false;
    }
    let pat_refs: Vec<&str> = pat_parts.iter().map(|s| s.as_str()).collect();
    if pat_refs.len() == 1 && pat_refs[0] != "**" {
        return segs.iter().any(|s| component_glob(pat_refs[0], s));
    }
    if anchored {
        return match_segments_prefix(&pat_refs, &segs, 0, 0);
    }
    // A matched path also protects everything below it: `**/target` must cover
    // `.../target/debug/incremental/...`, not only a path ending at `target`.
    (0..segs.len()).any(|start| match_segments_prefix(&pat_refs, &segs, 0, start))
}

/// Anchored absolute patterns protect the path itself and everything below it
/// (e.g. `/Users/me/work/project/target` also matches `.../target/debug`).
fn match_segments_prefix(pat: &[&str], segs: &[String], pi: usize, si: usize) -> bool {
    if pi == pat.len() {
        return true;
    }
    if pat[pi] == "**" {
        for next in si..=segs.len() {
            if match_segments_prefix(pat, segs, pi + 1, next) {
                return true;
            }
        }
        return false;
    }
    if si >= segs.len() || !component_glob(pat[pi], &segs[si]) {
        return false;
    }
    match_segments_prefix(pat, segs, pi + 1, si + 1)
}

fn component_glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Classic wildcard DP: dp[i][j] = p[..i] matches t[..j].
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 0..p.len() {
        if p[i] == '*' {
            for j in 0..=t.len() {
                if dp[i][j] {
                    dp[i + 1][j] = true;
                    if j < t.len() {
                        dp[i][j + 1] = true;
                    }
                }
            }
        } else {
            for j in 0..t.len() {
                if dp[i][j] && (p[i] == '?' || p[i] == t[j]) {
                    dp[i + 1][j + 1] = true;
                }
            }
        }
    }
    dp[p.len()][t.len()]
}
