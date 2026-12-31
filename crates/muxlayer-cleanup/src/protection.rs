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
    /// Each rule stores its lexical path and, when resolvable, the canonical
    /// target, so symlinked protection aliases match without canonicalizing
    /// every candidate path on the hot scan path.
    user_paths: Vec<(String, Vec<PathBuf>)>,
    user_patterns: Vec<(String, String)>,
    user_apps: Vec<(String, String)>,
    excluded: Vec<(String, PathBuf)>,
    extra_protected: Vec<Vec<PathBuf>>,
}

fn normalized_variants(path: &Path) -> Vec<PathBuf> {
    let normalized = lexical_normalize(path);
    let mut out = vec![normalized.clone()];
    if let Ok(canon) = std::fs::canonicalize(&normalized) {
        if !out.contains(&canon) {
            out.push(canon);
        }
    }
    out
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
                    policy
                        .user_paths
                        .push((format!("user-path:{}", rule.id), normalized_variants(path)));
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
                    policy
                        .excluded
                        .push((format!("user-exclude:{}", rule.id), lexical_normalize(path)));
                }
                "app" if value.len() <= 200 && !value.chars().any(|c| c.is_control()) => {
                    policy
                        .user_apps
                        .push((format!("user-app:{}", rule.id), value.to_ascii_lowercase()));
                }
                _ => {}
            }
        }
        for path in extra_protected {
            if path.is_absolute() && !has_parent_or_root_weird(path) {
                policy.extra_protected.push(normalized_variants(path));
            }
        }
        policy
    }

    pub fn builtins() -> Self {
        Self::default()
    }

    /// Lexical-only protection check for paths whose every ancestor was
    /// enumerated without following symlinks (TreeSnapshot / O_NOFOLLOW tree
    /// walks). Such a path cannot resolve into a different protected directory
    /// via a symlink component; protected rule paths themselves are still
    /// matched against both their lexical and canonical forms. General paths
    /// must use `is_protected`, which also canonicalizes the query path.
    pub fn is_protected_lexical(&self, path: &Path) -> Option<String> {
        if let Some(reason) = builtin_protection_reason(path) {
            return Some(reason.to_string());
        }
        for variants in &self.extra_protected {
            if path_under_variants(path, variants) {
                return Some("MuxLayer 自身或内置保护路径".to_string());
            }
        }
        for (_id, variants) in &self.user_paths {
            if path_under_variants(path, variants) {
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

    /// Returns a human-readable reason when `path` must not be touched by any
    /// cleanup operation.
    pub fn is_protected(&self, path: &Path) -> Option<String> {
        if let Some(reason) = self.is_protected_lexical(path) {
            return Some(reason);
        }
        // Symlinked query aliases: check the canonical query path too (once).
        if self.extra_protected.is_empty() && self.user_paths.is_empty() {
            return None;
        }
        let Ok(canon_path) = std::fs::canonicalize(path) else {
            return None;
        };
        for variants in &self.extra_protected {
            if path_under_variants(&canon_path, variants) {
                return Some("MuxLayer 自身或内置保护路径".to_string());
            }
        }
        for (_id, variants) in &self.user_paths {
            if path_under_variants(&canon_path, variants) {
                return Some("用户保护目录".to_string());
            }
        }
        None
    }

    /// Protection from user/extra rules only. Built-in system-path rules are
    /// intentionally excluded here so modules that legitimately operate inside
    /// `/Applications` or the user's `~/Library` (applications, smart cleanup,
    /// large files) can still honor explicit user protections.
    pub fn user_protection_reason(&self, path: &Path) -> Option<String> {
        let check = |candidate: &Path| -> Option<String> {
            for variants in &self.extra_protected {
                if path_under_variants(candidate, variants) {
                    return Some("MuxLayer 自身或内置保护路径".to_string());
                }
            }
            for (_id, variants) in &self.user_paths {
                if path_under_variants(candidate, variants) {
                    return Some("用户保护目录".to_string());
                }
            }
            for (_id, pattern) in &self.user_patterns {
                if glob_matches(pattern, candidate) {
                    return Some("用户保护规则".to_string());
                }
            }
            None
        };
        if let Some(reason) = check(path) {
            return Some(reason);
        }
        if self.extra_protected.is_empty()
            && self.user_paths.is_empty()
            && self.user_patterns.is_empty()
        {
            return None;
        }
        if let Ok(canon) = std::fs::canonicalize(path) {
            if canon != path {
                return check(&canon);
            }
        }
        None
    }

    /// User rule protecting an application bundle identifier (kind=app).
    pub fn user_app_protected_reason(&self, bundle_id: Option<&str>) -> Option<String> {
        let bid = bundle_id?.to_ascii_lowercase();
        for (_id, value) in &self.user_apps {
            if *value == bid {
                return Some("用户保护的应用".to_string());
            }
        }
        None
    }

    /// All user exclusion paths (kind `exclude`) for scan scope resolution.
    pub fn excluded_paths(&self) -> Vec<PathBuf> {
        self.excluded.iter().map(|(_, p)| p.clone()).collect()
    }

    /// User rule protecting an application bundle identifier (kind=app).
    pub fn is_excluded(&self, path: &Path) -> bool {
        for (_id, excluded) in &self.excluded {
            if components_under(path, excluded) {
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

    /// Lexical variant of `candidate_block_reason` for paths produced by a
    /// no-follow tree walk (see `is_protected_lexical`).
    pub fn candidate_block_reason_lexical(
        &self,
        profile_dir: &Path,
        unit_path: &Path,
    ) -> Option<String> {
        if let Some(reason) = self.is_protected_lexical(profile_dir) {
            return Some(reason);
        }
        if let Some(reason) = self.is_protected_lexical(unit_path) {
            return Some(reason);
        }
        if self.is_excluded(profile_dir) || self.is_excluded(unit_path) {
            return Some("路径已被排除".to_string());
        }
        None
    }

    pub fn has_user_rules(&self) -> bool {
        !self.user_paths.is_empty()
            || !self.user_patterns.is_empty()
            || !self.excluded.is_empty()
            || !self.user_apps.is_empty()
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
/// below it).
fn components_under(child: &Path, parent: &Path) -> bool {
    let mut c = child.components().filter_map(|c| match c {
        Component::Normal(p) => Some(p),
        _ => None,
    });
    let mut p_len = 0usize;
    for expected in parent.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s),
        _ => None,
    }) {
        p_len += 1;
        let Some(actual) = c.next() else {
            return false;
        };
        if !actual
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
        {
            return false;
        }
    }
    p_len > 0
}

fn path_under_variants(path: &Path, variants: &[PathBuf]) -> bool {
    variants
        .iter()
        .any(|protected| components_under(path, protected))
}

fn components_under_lower(path: &Path, parent: &[&str]) -> bool {
    if parent.is_empty() {
        return false;
    }
    let mut comps = path.components().filter_map(|c| match c {
        Component::Normal(p) => Some(p),
        _ => None,
    });
    for expected in parent {
        let Some(actual) = comps.next() else {
            return false;
        };
        if !actual.to_string_lossy().eq_ignore_ascii_case(expected) {
            return false;
        }
    }
    true
}

fn builtin_protection_reason(path: &Path) -> Option<&'static str> {
    // System prefixes (with the documented /usr/local exception).
    const SYSTEM_PREFIXES: &[&[&str]] = &[
        &["Library"],
        &["private", "etc"],
        &["etc"],
        &["bin"],
        &["sbin"],
        &["dev"],
        &["Applications"],
    ];
    if components_under_lower(path, &["usr"]) && !components_under_lower(path, &["usr", "local"]) {
        return Some("系统关键路径");
    }
    for prefix in SYSTEM_PREFIXES {
        if components_under_lower(path, prefix) {
            return Some("系统关键路径");
        }
    }
    if components_under_lower(path, &["System"]) {
        return Some("系统关键路径");
    }

    for comp in path.components() {
        if let Component::Normal(os) = comp {
            let name = os.to_string_lossy();
            if name.eq_ignore_ascii_case(".git") {
                return Some("Git 管理目录");
            }
            if name.eq_ignore_ascii_case(".ssh") || name.eq_ignore_ascii_case(".gnupg") {
                return Some("SSH/GPG 目录");
            }
            if name.eq_ignore_ascii_case(".claude")
                || name.eq_ignore_ascii_case(".codex")
                || name.eq_ignore_ascii_case(".cursor")
                || name.eq_ignore_ascii_case(".muxlayer")
                || name.eq_ignore_ascii_case("mindspace")
            {
                return Some("AI Agent 数据/记忆目录");
            }
        }
    }

    let file_name = path.file_name()?.to_string_lossy();
    if file_name.eq_ignore_ascii_case("claude.md") || file_name.eq_ignore_ascii_case("agents.md") {
        return Some("AI Agent 指令/配置");
    }
    let bytes = file_name.as_bytes();
    let starts_ci = |prefix: &str| {
        bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
    };
    if starts_ci(".env") {
        return Some("环境变量/密钥文件");
    }
    if starts_ci("id_rsa")
        || starts_ci("id_ed25519")
        || starts_ci("id_ecdsa")
        || starts_ci("id_dsa")
        || starts_ci("credentials")
    {
        return Some("密钥/凭据文件");
    }
    if let Some((_, ext)) = file_name.rsplit_once('.') {
        if [
            "pem",
            "key",
            "p12",
            "p8",
            "jks",
            "keystore",
            "mobileprovision",
        ]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
        {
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
