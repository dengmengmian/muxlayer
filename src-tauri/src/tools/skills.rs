//! 本地 Skills 管理（`~/.claude/skills/` 与 `~/.codex/skills/`）。
//!
//! 设计要点：
//! - **两个来源**：Claude Code 和 Codex 用完全相同的结构——`skills/<dir>/`
//!   下含 `SKILL.md`，frontmatter 里有 `name` / `description`。所有操作都带
//!   一个 `source`（`"claude"` / `"codex"`）来定位是哪一边。
//! - **以文件系统为真相源**，不建 DB 表。
//! - **启用/禁用靠重命名 manifest**：禁用时把 `SKILL.md` 改名为
//!   `SKILL.md.disabled`，客户端按 `skills/*/SKILL.md` 扫描就找不到它，等于禁用；
//!   启用时改回来。可逆、无 sidecar 状态文件。
//!   （注意：给**目录**加 `.disabled` 后缀不行——`foo.disabled/SKILL.md` 仍会被
//!   扫到，所以后缀必须落在 manifest 文件上。）
//! - **跳过隐藏目录**（`.system` 等以 `.` 开头的）：那是客户端内部目录，不是用户
//!   skill。
//! - **ZIP 导入只接受本地字节**：前端把用户选的 .zip 读成字节传进来，后端在内存
//!   里解压，做 zip-slip 防护，不碰网络下载。

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::tools::client_registry::ClientId;

const MANIFEST: &str = "SKILL.md";
const MANIFEST_DISABLED: &str = "SKILL.md.disabled";

/// 支持的来源客户端。新增来源在这里加一条 + `skills_dir_for` 加分支即可。
const SOURCES: &[&str] = &["claude", "codex", "opencode", "gemini", "pi"];

/// 一个本地 skill（归一后的展示形态）。
#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
pub struct Skill {
    /// 来源客户端：`"claude"` / `"codex"`。和 `id` 一起唯一定位一个 skill。
    pub source: String,
    /// 目录名，作为来源内的稳定标识（启用/禁用/删除都用它）。
    pub id: String,
    /// frontmatter 的 name，缺失时回退到目录名。
    pub name: String,
    /// frontmatter 的 description，缺失为空串。
    pub description: String,
    pub enabled: bool,
    /// 安装位置。
    pub path: String,
    /// 安装位置是符号链接时指向的真实目录(多个客户端共用一份时常见)。
    pub link_target: Option<String>,
    /// 会加载这个目录的客户端。
    pub applicable_clients: Vec<ClientId>,
    /// SKILL.md 读不出来的原因;此时名称只能退回目录名,描述为空。
    pub read_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SkillSourceState {
    Readable,
    /// 目录不存在:这个客户端还没装过 skill。
    Missing,
    Unreadable,
}

/// 备份里的一个 skill 为什么没导入。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SkillSkipReason {
    /// 同名 skill 已经在那里,不覆盖。
    AlreadyExists,
    UnknownSource,
    InvalidName,
    /// 备份里这个 skill 没有 SKILL.md。
    NoManifest,
    WriteFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct SkippedSkill {
    pub source: String,
    pub name: String,
    pub reason: SkillSkipReason,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct SkillsImportResult {
    pub imported: Vec<Skill>,
    pub skipped: Vec<SkippedSkill>,
}

/// 一个 skills 根目录的读取结果。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SkillSource {
    pub source: String,
    pub path: String,
    pub state: SkillSourceState,
    pub error: Option<String>,
    pub applicable_clients: Vec<ClientId>,
}

/// 全部来源的状态与 skill;某个目录读不出来不影响其它来源。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SkillsOverview {
    pub sources: Vec<SkillSource>,
    pub skills: Vec<Skill>,
}

/// 导出/备份用结构（6.5）。文本文件内容内联，二进制文件跳过并上报。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SkillsExport {
    pub version: u32,
    pub skills: Vec<SkillExportItem>,
    /// 导出时因非 UTF-8 被跳过的文件相对路径，不静默丢弃。
    #[serde(default)]
    pub skipped_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SkillExportItem {
    /// 来源客户端。导入时按它写回对应目录；缺省回退 claude。
    #[serde(default = "default_source")]
    pub source: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub enabled: bool,
    pub files: Vec<SkillFile>,
}

fn default_source() -> String {
    "claude".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SkillFile {
    pub rel_path: String,
    pub content: String,
}

/// 某来源的 skills 根目录。未知来源 / 家目录不可用返回 `None`
/// (写操作经 `require_dir` 会先报出家目录错误)。
fn skills_dir_for(source: &str) -> Option<PathBuf> {
    let home = crate::fsutil::home_dir().ok()?;
    skills_root(&home, source)
}

/// 某来源在指定 home 下的 skills 根目录（显式 home 便于隔离测试与宿主接入）。
pub(crate) fn skills_root(home: &Path, source: &str) -> Option<PathBuf> {
    match source {
        "claude" => Some(home.join(".claude").join("skills")),
        "codex" => Some(home.join(".codex").join("skills")),
        "opencode" => Some(home.join(".config").join("opencode").join("skills")),
        "gemini" => Some(home.join(".gemini").join("skills")),
        "pi" => Some(home.join(".pi").join("agent").join("skills")),
        _ => None,
    }
}

/// 哪些客户端会加载该来源的目录。OpenCode 兼容读取 `~/.claude/skills`。
fn applicable_clients(source: &str) -> Vec<ClientId> {
    match source {
        "claude" => vec![ClientId::ClaudeCode, ClientId::OpenCode],
        "codex" => vec![ClientId::Codex],
        "opencode" => vec![ClientId::OpenCode],
        "gemini" => vec![ClientId::Gemini],
        "pi" => Vec::new(),
        _ => Vec::new(),
    }
}

/// 校验来源合法并返回其根目录。
fn require_dir(source: &str) -> Result<PathBuf, AppError> {
    crate::fsutil::home_dir()?;
    skills_dir_for(source).ok_or_else(|| {
        AppError::new(
            crate::errors::codes::SKILL_BAD_SOURCE,
            format!("unknown source: {source}"),
        )
    })
}

/// 校验 skill id（目录名）：非空、无路径分隔符、无 `..`，防越权操作。
fn validate_id(id: &str) -> Result<(), AppError> {
    if id.is_empty()
        || id.contains('/')
        || id.contains('\\')
        || id == ".."
        || id == "."
        || id.contains("..")
    {
        return Err(AppError::new(
            crate::errors::codes::SKILL_BAD_ID,
            format!("invalid skill id: {id}"),
        ));
    }
    Ok(())
}

/// 从 SKILL.md 内容解析 frontmatter 的 name / description。
/// 只做最小行解析，不引 YAML 库——frontmatter 字段都是单行标量。
fn parse_frontmatter(content: &str) -> (Option<String>, Option<String>) {
    let trimmed = content.trim_start();
    if !trimmed.starts_with("---") {
        return (None, None);
    }
    let mut name = None;
    let mut description = None;
    for line in trimmed.lines().skip(1) {
        let line = line.trim_end();
        if line.trim() == "---" {
            break;
        }
        if let Some(rest) = line.strip_prefix("name:") {
            name = Some(unquote(rest.trim()));
        } else if let Some(rest) = line.strip_prefix("description:") {
            description = Some(unquote(rest.trim()));
        }
    }
    (name, description)
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// 读出一个 skill 目录的展示形态。`None` 表示该目录不是合法 skill（无 manifest）。
fn read_skill(source: &str, dir: &Path) -> Option<Skill> {
    let id = dir.file_name()?.to_string_lossy().to_string();
    let enabled_manifest = dir.join(MANIFEST);
    let disabled_manifest = dir.join(MANIFEST_DISABLED);
    let (enabled, manifest_path) = if enabled_manifest.is_file() {
        (true, enabled_manifest)
    } else if disabled_manifest.is_file() {
        (false, disabled_manifest)
    } else {
        return None;
    };
    let (content, read_error) = match fs::read_to_string(&manifest_path) {
        Ok(content) => (content, None),
        Err(e) => (String::new(), Some(e.to_string())),
    };
    let (fm_name, fm_desc) = parse_frontmatter(&content);
    Some(Skill {
        source: source.to_string(),
        name: fm_name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone()),
        description: fm_desc.unwrap_or_default(),
        enabled,
        path: dir.to_string_lossy().to_string(),
        link_target: fs::symlink_metadata(dir)
            .ok()
            .filter(|meta| meta.file_type().is_symlink())
            .and_then(|_| fs::canonicalize(dir).ok())
            .map(|target| target.to_string_lossy().to_string()),
        applicable_clients: applicable_clients(source),
        read_error,
        id,
    })
}

/// 读一个来源目录下的全部 skill。
fn read_source(source: &str, dir: &Path) -> std::io::Result<Vec<Skill>> {
    let mut skills = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // 跳过 .system 等客户端内部隐藏目录。
        if entry.file_name().to_string_lossy().starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        skills.extend(read_skill(source, &entry.path()));
    }
    Ok(skills)
}

/// 列出所有来源及其 skill。目录不存在是正常的空结果,读不出来则带上原因。
pub fn overview() -> Result<SkillsOverview, AppError> {
    let mut sources = Vec::new();
    let mut skills = Vec::new();
    for source in SOURCES {
        let dir = require_dir(source)?;
        let (state, error) = match read_source(source, &dir) {
            Ok(found) => {
                skills.extend(found);
                (SkillSourceState::Readable, None)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (SkillSourceState::Missing, None),
            Err(e) => (SkillSourceState::Unreadable, Some(e.to_string())),
        };
        sources.push(SkillSource {
            source: source.to_string(),
            path: dir.to_string_lossy().to_string(),
            state,
            error,
            applicable_clients: applicable_clients(source),
        });
    }
    skills.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.source.cmp(&b.source))
    });
    Ok(SkillsOverview { sources, skills })
}

/// 只要列表的调用方:任何一个来源读不出来就报错,不能把它显示成「没有 skill」。
pub fn list_skills() -> Result<Vec<Skill>, AppError> {
    let overview = overview()?;
    let unreadable = overview
        .sources
        .iter()
        .find(|source| source.state == SkillSourceState::Unreadable);
    if let Some(source) = unreadable {
        return Err(AppError::new(
            crate::errors::codes::SKILLS_READ_FAILED,
            format!(
                "Cannot read {}: {}",
                source.path,
                source.error.as_deref().unwrap_or("unknown error")
            ),
        ));
    }
    Ok(overview.skills)
}

/// 启用/禁用：重命名 manifest 文件。已是目标状态则幂等返回。
pub fn set_skill_enabled(source: &str, id: &str, enabled: bool) -> Result<Skill, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    validate_id(id)?;
    let dir = require_dir(source)?.join(id);
    if !dir.is_dir() {
        return Err(AppError::new(
            crate::errors::codes::SKILL_NOT_FOUND,
            format!("skill not found: {source}/{id}"),
        ));
    }
    let active = dir.join(MANIFEST);
    let disabled = dir.join(MANIFEST_DISABLED);
    match (enabled, active.is_file(), disabled.is_file()) {
        (true, false, true) => rename(&disabled, &active)?,
        (false, true, false) => rename(&active, &disabled)?,
        // 两个 manifest 都在:直接返回会谎称已禁用,改名会覆盖掉另一份。内容相同才能删。
        (false, true, true) => remove_duplicate_manifest(&active, &disabled)?,
        (true, true, _) | (false, false, true) => {}
        _ => {
            return Err(AppError::new(
                crate::errors::codes::SKILL_NO_MANIFEST,
                format!("skill {source}/{id} has no SKILL.md"),
            ))
        }
    }
    read_skill(source, &dir).ok_or_else(|| {
        AppError::new(
            crate::errors::codes::SKILL_NOT_FOUND,
            format!("skill not found after toggle: {source}/{id}"),
        )
    })
}

fn remove_duplicate_manifest(active: &Path, disabled: &Path) -> Result<(), AppError> {
    let failed =
        |message: String| AppError::new(crate::errors::codes::SKILL_TOGGLE_FAILED, message);
    let read = |path: &Path| {
        fs::read(path).map_err(|e| failed(format!("cannot read {}: {e}", path.display())))
    };
    if read(active)? != read(disabled)? {
        return Err(failed(format!(
            "{} and {} both exist with different content; remove one of them first",
            active.display(),
            disabled.display()
        )));
    }
    fs::remove_file(active).map_err(|e| failed(format!("cannot remove {}: {e}", active.display())))
}

fn rename(from: &Path, to: &Path) -> Result<(), AppError> {
    fs::rename(from, to).map_err(|e| {
        AppError::new(
            crate::errors::codes::SKILL_TOGGLE_FAILED,
            format!("cannot rename {}: {e}", from.display()),
        )
    })
}

/// 删除一个 skill 目录。强二次确认在前端。
pub fn delete_skill(source: &str, id: &str) -> Result<bool, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    validate_id(id)?;
    let dir = require_dir(source)?.join(id);
    if !dir.is_dir() {
        return Ok(false);
    }
    fs::remove_dir_all(&dir).map_err(|e| {
        AppError::new(
            crate::errors::codes::SKILL_DELETE_FAILED,
            format!("cannot delete {}: {e}", dir.display()),
        )
    })?;
    Ok(true)
}

/// 从本地 ZIP 字节安装一个 skill 到指定来源客户端。
/// - 在内存解压，逐条做 zip-slip 防护（拒绝绝对路径 / `..`）。
/// - ZIP 里必须能找到 `SKILL.md`（根目录或单层子目录），否则拒绝。
/// - 目标目录已存在则拒绝，避免静默覆盖用户现有 skill。
pub fn import_skill_from_zip(source: &str, bytes: &[u8]) -> Result<Skill, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    let root = require_dir(source)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| {
        AppError::new(
            crate::errors::codes::SKILL_ZIP_INVALID,
            format!("cannot read zip: {e}"),
        )
    })?;

    // 1) 先把所有文件读进内存（rel_path -> bytes），同时做 zip-slip 防护。
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| {
            AppError::new(
                crate::errors::codes::SKILL_ZIP_INVALID,
                format!("bad entry: {e}"),
            )
        })?;
        if file.is_dir() {
            continue;
        }
        let name = file
            .name()
            .map(|name| name.into_owned())
            .unwrap_or_else(|_| "<invalid>".to_string());
        let safe = file.enclosed_name().ok_or_else(|| {
            AppError::new(
                crate::errors::codes::SKILL_ZIP_UNSAFE,
                format!("unsafe path in zip: {name}"),
            )
        })?;
        let rel = safe.to_string_lossy().replace('\\', "/");
        if safe_rel_path(&rel).is_none() {
            return Err(AppError::new(
                crate::errors::codes::SKILL_ZIP_UNSAFE,
                format!("unsafe path in zip: {name}"),
            ));
        }
        let mut buf = Vec::new();
        file.read_to_end(&mut buf).map_err(|e| {
            AppError::new(
                crate::errors::codes::SKILL_ZIP_INVALID,
                format!("read entry failed: {e}"),
            )
        })?;
        files.push((rel, buf));
    }

    // 2) 找 SKILL.md，确定要剥离的前缀（根 or 单层目录）。
    let manifest_rel = files
        .iter()
        .map(|(p, _)| p.as_str())
        .find(|p| *p == MANIFEST || p.ends_with(&format!("/{MANIFEST}")))
        .ok_or_else(|| {
            AppError::new(
                crate::errors::codes::SKILL_ZIP_NO_MANIFEST,
                "zip 内没有 SKILL.md".to_string(),
            )
        })?;
    let prefix = manifest_rel
        .strip_suffix(MANIFEST)
        .unwrap_or("")
        .to_string();

    // 3) 解析 frontmatter 拿 skill 名；回退到 zip 内目录名。
    let manifest_bytes = files
        .iter()
        .find(|(p, _)| p == manifest_rel)
        .map(|(_, b)| b.clone())
        .unwrap_or_default();
    let manifest_text = String::from_utf8_lossy(&manifest_bytes);
    let (fm_name, _) = parse_frontmatter(&manifest_text);
    let dir_name = fm_name
        .filter(|s| !s.is_empty())
        .or_else(|| {
            prefix
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        })
        .ok_or_else(|| {
            AppError::new(
                crate::errors::codes::SKILL_ZIP_NO_NAME,
                "无法确定 skill 名（缺 frontmatter name 且 zip 无目录名）".to_string(),
            )
        })?;
    let dir_name = sanitize_dir_name(&dir_name);
    validate_id(&dir_name)?;

    let target = root.join(&dir_name);
    if target.exists() {
        return Err(AppError::new(
            crate::errors::codes::SKILL_EXISTS,
            format!("skill 已存在：{source}/{dir_name}，请先删除再导入"),
        ));
    }

    // 4) 写盘：剥前缀后落到 target 下；只写 prefix 内的文件。
    for (rel, data) in &files {
        let Some(stripped) = rel.strip_prefix(&prefix) else {
            continue;
        };
        if stripped.is_empty() {
            continue;
        }
        let dest = target.join(stripped);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                AppError::new(
                    crate::errors::codes::SKILL_WRITE_FAILED,
                    format!("mkdir failed: {e}"),
                )
            })?;
        }
        fs::write(&dest, data).map_err(|e| {
            AppError::new(
                crate::errors::codes::SKILL_WRITE_FAILED,
                format!("write failed: {e}"),
            )
        })?;
    }

    read_skill(source, &target).ok_or_else(|| {
        AppError::new(
            crate::errors::codes::SKILL_WRITE_FAILED,
            "导入后读取 skill 失败".to_string(),
        )
    })
}

/// frontmatter name 可能含空格/大写，转成安全目录名（kebab）。
fn sanitize_dir_name(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

/// 导出所有 skill 为可备份的 JSON 结构（6.5）。
/// 文本文件内联；非 UTF-8 文件跳过并记进 `skipped_files`，不静默丢。
pub fn export_skills() -> Result<SkillsExport, AppError> {
    let mut skills = Vec::new();
    let mut skipped = Vec::new();
    for skill in list_skills()? {
        let dir = PathBuf::from(&skill.path);
        let mut files = Vec::new();
        collect_files(&dir, &dir, &mut files, &mut skipped);
        skills.push(SkillExportItem {
            source: skill.source,
            name: skill.name,
            description: skill.description,
            enabled: skill.enabled,
            files,
        });
    }
    Ok(SkillsExport {
        version: 1,
        skills,
        skipped_files: skipped,
    })
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<SkillFile>, skipped: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out, skipped);
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            match fs::read(&path) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(content) => out.push(SkillFile {
                        rel_path: rel,
                        content,
                    }),
                    Err(_) => skipped.push(rel),
                },
                Err(_) => skipped.push(rel),
            }
        }
    }
}

/// 校验导入文件的相对路径,返回可安全 join 到 skill 目录下的路径。
///
/// 所有平台统一拒绝:绝对路径(`/x`、`\x`)、盘符(`C:\x`、`c:x`)、UNC(`\\server\share`)、
/// `..` 以及含 `:` 的分量(Windows ADS)。反斜杠先规范成 `/` 再按分量检查,最后再用
/// `Path::components` 兜一遍只允许 `Normal`。ZIP 导入在 `enclosed_name` 之后也走这里。
fn safe_rel_path(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let normalized = rel.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            p if p.contains(':') => return None,
            p => out.push(p),
        }
    }
    let only_normal = out
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !only_normal || out.as_os_str().is_empty() {
        return None;
    }
    Some(out)
}

/// 从备份 JSON 恢复 skill。每条按自身 `source` 写回 `skills/<name>/`；已存在的目录
/// 不覆盖。没导入的每一条都带原因返回。
pub fn import_skills(payload: &str) -> Result<SkillsImportResult, AppError> {
    // 整个读 → 改 → 写期间持有客户端配置锁,防止并发命令互相覆盖(见 fsutil)。
    let _config_lock = crate::fsutil::lock_client_configs();
    let export: SkillsExport = serde_json::from_str(payload).map_err(|e| {
        AppError::new(
            crate::errors::codes::SKILL_IMPORT_BAD_JSON,
            format!("invalid json: {e}"),
        )
    })?;
    // 先把整份备份检查完再落盘:任一路径不安全就整体拒绝,一个都不写。
    let mut checked = Vec::with_capacity(export.skills.len());
    for item in export.skills {
        let plan = plan_import(&item)?;
        checked.push((item, plan));
    }
    let mut result = SkillsImportResult {
        imported: Vec::new(),
        skipped: Vec::new(),
    };
    for (item, plan) in checked {
        match plan.and_then(|plan| write_import(&item, &plan)) {
            Ok(skill) => result.imported.push(skill),
            Err(skip) => result.skipped.push(SkippedSkill {
                source: item.source,
                name: item.name,
                reason: skip.reason,
                error: skip.error,
            }),
        }
    }
    Ok(result)
}

struct ImportPlan {
    target: PathBuf,
    files: Vec<(PathBuf, String)>,
}

struct ImportSkip {
    reason: SkillSkipReason,
    error: Option<String>,
}

impl From<SkillSkipReason> for ImportSkip {
    fn from(reason: SkillSkipReason) -> Self {
        Self {
            reason,
            error: None,
        }
    }
}

/// 外层错误 = 整份备份不可信;内层错误 = 只跳过这一个。
fn plan_import(item: &SkillExportItem) -> Result<Result<ImportPlan, ImportSkip>, AppError> {
    let mut files = Vec::with_capacity(item.files.len());
    for file in &item.files {
        let rel = if !item.enabled && file.rel_path == MANIFEST {
            MANIFEST_DISABLED
        } else {
            &file.rel_path
        };
        let safe = safe_rel_path(rel).ok_or_else(|| {
            AppError::new(
                crate::errors::codes::SKILL_ZIP_UNSAFE,
                format!("unsafe path in import: {rel}"),
            )
        })?;
        files.push((safe, file.content.clone()));
    }
    let Some(root) = skills_dir_for(&item.source) else {
        return Ok(Err(SkillSkipReason::UnknownSource.into()));
    };
    let dir_name = sanitize_dir_name(&item.name);
    if validate_id(&dir_name).is_err() {
        return Ok(Err(SkillSkipReason::InvalidName.into()));
    }
    let has_manifest = files
        .iter()
        .any(|(rel, _)| rel == Path::new(MANIFEST) || rel == Path::new(MANIFEST_DISABLED));
    if !has_manifest {
        return Ok(Err(SkillSkipReason::NoManifest.into()));
    }
    Ok(Ok(ImportPlan {
        target: root.join(dir_name),
        files,
    }))
}

fn write_import(item: &SkillExportItem, plan: &ImportPlan) -> Result<Skill, ImportSkip> {
    // 断开的符号链接 `exists()` 为假,但位置已经被占了。
    if plan.target.symlink_metadata().is_ok() {
        return Err(SkillSkipReason::AlreadyExists.into());
    }
    let write = || -> std::io::Result<()> {
        for (rel, content) in &plan.files {
            let path = plan.target.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&path, content)?;
        }
        Ok(())
    };
    write().map_err(|e| {
        // 写了一半的 skill 不能留下:它会被客户端当成完整的加载。
        let _ = fs::remove_dir_all(&plan.target);
        ImportSkip {
            reason: SkillSkipReason::WriteFailed,
            error: Some(e.to_string()),
        }
    })?;
    read_skill(&item.source, &plan.target).ok_or_else(|| SkillSkipReason::NoManifest.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};

    fn with_temp_home<F: FnOnce()>(f: F) {
        let _guard = FS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let temp = setup_temp_home();
        f();
        cleanup(&temp);
    }

    fn make_skill(source: &str, id: &str, name: &str, desc: &str, enabled: bool) {
        let dir = skills_dir_for(source).unwrap().join(id);
        fs::create_dir_all(&dir).unwrap();
        let manifest = if enabled { MANIFEST } else { MANIFEST_DISABLED };
        let body = format!("---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\n");
        fs::write(dir.join(manifest), body).unwrap();
    }

    #[test]
    fn list_empty_when_no_dir() {
        with_temp_home(|| {
            assert!(list_skills().unwrap().is_empty());
        });
    }

    #[test]
    fn list_merges_claude_and_codex() {
        with_temp_home(|| {
            make_skill("claude", "alpha", "Alpha", "a", true);
            make_skill("codex", "beta", "Beta", "b", true);
            let skills = list_skills().unwrap();
            assert_eq!(skills.len(), 2);
            assert!(skills
                .iter()
                .any(|s| s.source == "claude" && s.id == "alpha"));
            assert!(skills.iter().any(|s| s.source == "codex" && s.id == "beta"));
        });
    }

    #[test]
    fn same_name_in_both_sources_kept_separate() {
        with_temp_home(|| {
            make_skill("claude", "pdf", "Pdf", "", true);
            make_skill("codex", "pdf", "Pdf", "", true);
            let skills = list_skills().unwrap();
            assert_eq!(skills.len(), 2);
            assert_eq!(skills.iter().filter(|s| s.id == "pdf").count(), 2);
        });
    }

    #[test]
    fn hidden_dirs_skipped() {
        with_temp_home(|| {
            let dir = skills_dir_for("codex").unwrap().join(".system");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(MANIFEST), "---\nname: hidden\n---\n").unwrap();
            assert!(list_skills().unwrap().is_empty());
        });
    }

    #[test]
    fn list_reads_frontmatter_and_enabled_state() {
        with_temp_home(|| {
            make_skill("claude", "alpha", "Alpha Skill", "does alpha", true);
            make_skill("claude", "beta", "Beta Skill", "does beta", false);
            let skills = list_skills().unwrap();
            let alpha = skills.iter().find(|s| s.id == "alpha").unwrap();
            assert_eq!(alpha.name, "Alpha Skill");
            assert_eq!(alpha.description, "does alpha");
            assert!(alpha.enabled);
            assert!(!skills.iter().find(|s| s.id == "beta").unwrap().enabled);
        });
    }

    #[test]
    fn name_falls_back_to_dir_when_no_frontmatter() {
        with_temp_home(|| {
            let dir = skills_dir_for("claude").unwrap().join("plain");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(MANIFEST), "no frontmatter here").unwrap();
            let skills = list_skills().unwrap();
            assert_eq!(skills[0].name, "plain");
            assert_eq!(skills[0].description, "");
        });
    }

    #[test]
    fn disable_then_enable_renames_manifest() {
        with_temp_home(|| {
            make_skill("codex", "alpha", "Alpha", "x", true);
            let dir = skills_dir_for("codex").unwrap().join("alpha");

            let s = set_skill_enabled("codex", "alpha", false).unwrap();
            assert!(!s.enabled);
            assert!(!dir.join(MANIFEST).exists());
            assert!(dir.join(MANIFEST_DISABLED).exists());

            let s = set_skill_enabled("codex", "alpha", true).unwrap();
            assert!(s.enabled);
            assert!(dir.join(MANIFEST).exists());
            assert!(!dir.join(MANIFEST_DISABLED).exists());
        });
    }

    #[test]
    fn toggle_is_idempotent() {
        with_temp_home(|| {
            make_skill("claude", "alpha", "Alpha", "x", true);
            assert!(set_skill_enabled("claude", "alpha", true).unwrap().enabled);
        });
    }

    #[test]
    fn toggle_unknown_skill_errors() {
        with_temp_home(|| {
            assert_eq!(
                set_skill_enabled("claude", "nope", false).unwrap_err().code,
                "SKILL_NOT_FOUND"
            );
        });
    }

    #[test]
    fn bad_source_rejected() {
        with_temp_home(|| {
            assert_eq!(
                set_skill_enabled("not-a-client", "x", false)
                    .unwrap_err()
                    .code,
                "SKILL_BAD_SOURCE"
            );
        });
    }

    #[test]
    fn bad_id_rejected() {
        with_temp_home(|| {
            assert_eq!(
                set_skill_enabled("claude", "../etc", false)
                    .unwrap_err()
                    .code,
                "SKILL_BAD_ID"
            );
            assert_eq!(
                delete_skill("claude", "a/b").unwrap_err().code,
                "SKILL_BAD_ID"
            );
        });
    }

    #[test]
    fn delete_removes_dir() {
        with_temp_home(|| {
            make_skill("claude", "alpha", "Alpha", "x", true);
            assert!(delete_skill("claude", "alpha").unwrap());
            assert!(list_skills().unwrap().is_empty());
            assert!(!delete_skill("claude", "alpha").unwrap());
        });
    }

    #[test]
    fn parse_frontmatter_handles_quotes() {
        let (name, desc) =
            parse_frontmatter("---\nname: \"My Skill\"\ndescription: 'hi: there'\n---\n");
        assert_eq!(name.unwrap(), "My Skill");
        assert_eq!(desc.unwrap(), "hi: there");
    }

    #[test]
    fn sanitize_dir_name_kebabs() {
        assert_eq!(sanitize_dir_name("My Cool Skill"), "my-cool-skill");
        assert_eq!(sanitize_dir_name("  edge--case  "), "edge--case");
    }

    #[test]
    fn export_then_import_round_trips_with_source() {
        with_temp_home(|| {
            make_skill("codex", "alpha", "Alpha", "does alpha", true);
            let dir = skills_dir_for("codex").unwrap().join("alpha");
            fs::write(dir.join("helper.py"), "print('hi')").unwrap();

            let export = export_skills().unwrap();
            assert_eq!(export.skills.len(), 1);
            assert_eq!(export.skills[0].source, "codex");
            let json = serde_json::to_string(&export).unwrap();

            delete_skill("codex", "alpha").unwrap();
            assert!(list_skills().unwrap().is_empty());

            let result = import_skills(&json).unwrap();
            let imported = result.imported;
            assert!(result.skipped.is_empty());
            assert_eq!(imported.len(), 1);
            assert_eq!(imported[0].source, "codex");
            assert!(dir.join("helper.py").exists());
        });
    }

    /// 回归:JSON 导入只拦 `..` 和前导 `/`;Windows 上 `C:\\x`、`\\\\server\\share`
    /// 传给 Path::join 会直接替换目标目录 → 任意写。现在任何平台都整体拒绝。
    #[test]
    fn import_rejects_absolute_and_prefixed_rel_paths() {
        with_temp_home(|| {
            for bad in [
                r"C:\evil.txt",
                r"c:evil.txt",
                r"\\server\share\evil.txt",
                r"\evil.txt",
                "/etc/evil",
                r"..\evil.txt",
                "a/../../evil.txt",
                "notes.txt:stream",
            ] {
                let payload = serde_json::json!({
                    "version": 1,
                    "skills": [{
                        "source": "claude",
                        "name": "gamma",
                        "enabled": true,
                        "files": [
                            {"rel_path": "SKILL.md", "content": "---\nname: gamma\n---\n"},
                            {"rel_path": bad, "content": "pwned"}
                        ]
                    }]
                });
                let err = import_skills(&payload.to_string()).unwrap_err();
                assert_eq!(err.code, crate::errors::codes::SKILL_ZIP_UNSAFE, "{bad}");
                let dir = skills_dir_for("claude").unwrap().join("gamma");
                assert!(!dir.exists(), "{bad}: nothing may be written");
            }
        });
    }

    #[test]
    fn safe_rel_path_accepts_nested_relative_paths() {
        assert_eq!(
            safe_rel_path("scripts/helper.py"),
            Some(PathBuf::from("scripts").join("helper.py"))
        );
        assert_eq!(
            safe_rel_path(r"scripts\helper.py"),
            Some(PathBuf::from("scripts").join("helper.py"))
        );
        assert_eq!(safe_rel_path("./SKILL.md"), Some(PathBuf::from("SKILL.md")));
        assert_eq!(safe_rel_path(""), None);
    }

    #[test]
    fn import_reports_existing_skills_instead_of_dropping_them() {
        with_temp_home(|| {
            make_skill("claude", "alpha", "Alpha", "x", true);
            let json = serde_json::to_string(&export_skills().unwrap()).unwrap();
            let result = import_skills(&json).unwrap();
            assert!(result.imported.is_empty());
            assert_eq!(
                result.skipped,
                vec![SkippedSkill {
                    source: "claude".into(),
                    name: "Alpha".into(),
                    reason: SkillSkipReason::AlreadyExists,
                    error: None,
                }]
            );
        });
    }

    fn import_item(source: &str, name: &str, file: &str) -> serde_json::Value {
        serde_json::json!({
            "source": source,
            "name": name,
            "enabled": true,
            "files": [{"rel_path": file, "content": "---\nname: x\n---\n"}]
        })
    }

    #[test]
    fn import_says_why_each_skill_was_skipped() {
        with_temp_home(|| {
            let payload = serde_json::json!({
                "version": 1,
                "skills": [
                    import_item("claude", "good", "SKILL.md"),
                    import_item("someday", "future", "SKILL.md"),
                    import_item("claude", "///", "SKILL.md"),
                    import_item("claude", "bare", "notes.txt"),
                ]
            });
            let result = import_skills(&payload.to_string()).unwrap();
            assert_eq!(result.imported.len(), 1);
            let reasons: Vec<_> = result
                .skipped
                .iter()
                .map(|s| (s.name.as_str(), s.reason))
                .collect();
            assert_eq!(
                reasons,
                vec![
                    ("future", SkillSkipReason::UnknownSource),
                    ("///", SkillSkipReason::InvalidName),
                    ("bare", SkillSkipReason::NoManifest),
                ]
            );
            assert!(!skills_dir_for("claude").unwrap().join("bare").exists());
        });
    }

    /// 备份里后面一条不安全时,前面的也不能已经写下去。
    #[test]
    fn import_writes_nothing_when_any_skill_is_unsafe() {
        with_temp_home(|| {
            let payload = serde_json::json!({
                "version": 1,
                "skills": [
                    import_item("claude", "good", "SKILL.md"),
                    import_item("claude", "evil", "../../evil.txt"),
                ]
            });
            let error = import_skills(&payload.to_string()).unwrap_err();
            assert_eq!(error.code, crate::errors::codes::SKILL_ZIP_UNSAFE);
            assert!(!skills_dir_for("claude").unwrap().join("good").exists());
        });
    }

    #[cfg(unix)]
    #[test]
    fn import_keeps_going_when_one_skill_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;
        with_temp_home(|| {
            let root = skills_dir_for("codex").unwrap();
            fs::create_dir_all(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();
            let payload = serde_json::json!({
                "version": 1,
                "skills": [
                    import_item("codex", "blocked", "SKILL.md"),
                    import_item("claude", "good", "SKILL.md"),
                ]
            });
            let result = import_skills(&payload.to_string());
            fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
            let result = result.unwrap();
            assert_eq!(result.imported.len(), 1);
            assert_eq!(result.skipped[0].reason, SkillSkipReason::WriteFailed);
            assert!(result.skipped[0].error.is_some());
        });
    }

    #[test]
    fn import_disabled_skill_writes_disabled_manifest() {
        with_temp_home(|| {
            make_skill("claude", "beta", "Beta", "x", false);
            let json = serde_json::to_string(&export_skills().unwrap()).unwrap();
            delete_skill("claude", "beta").unwrap();
            import_skills(&json).unwrap();
            let dir = skills_dir_for("claude").unwrap().join("beta");
            assert!(dir.join(MANIFEST_DISABLED).exists());
            assert!(!dir.join(MANIFEST).exists());
        });
    }

    fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(Cursor::new(&mut buf));
            let opts: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (path, content) in entries {
                use std::io::Write as _;
                writer.start_file(*path, opts).unwrap();
                writer.write_all(content.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }
        buf
    }

    #[test]
    fn import_zip_into_codex() {
        with_temp_home(|| {
            let zip = build_zip(&[
                (
                    "SKILL.md",
                    "---\nname: Zipped Skill\ndescription: from zip\n---\n",
                ),
                ("run.sh", "echo hi"),
            ]);
            let skill = import_skill_from_zip("codex", &zip).unwrap();
            assert_eq!(skill.source, "codex");
            assert_eq!(skill.id, "zipped-skill");
            let dir = skills_dir_for("codex").unwrap().join("zipped-skill");
            assert!(dir.join("SKILL.md").exists());
            assert!(dir.join("run.sh").exists());
        });
    }

    #[test]
    fn import_zip_with_top_dir_strips_prefix() {
        with_temp_home(|| {
            let zip = build_zip(&[
                ("my-skill/SKILL.md", "---\nname: My Skill\n---\n"),
                ("my-skill/data.txt", "x"),
            ]);
            let skill = import_skill_from_zip("claude", &zip).unwrap();
            assert_eq!(skill.id, "my-skill");
            let dir = skills_dir_for("claude").unwrap().join("my-skill");
            assert!(dir.join("SKILL.md").exists());
            assert!(dir.join("data.txt").exists());
        });
    }

    #[test]
    fn import_zip_without_manifest_errors() {
        with_temp_home(|| {
            let zip = build_zip(&[("readme.txt", "no manifest")]);
            assert_eq!(
                import_skill_from_zip("claude", &zip).unwrap_err().code,
                "SKILL_ZIP_NO_MANIFEST"
            );
        });
    }

    #[test]
    fn import_zip_bad_source_errors() {
        with_temp_home(|| {
            let zip = build_zip(&[("SKILL.md", "---\nname: X\n---\n")]);
            assert_eq!(
                import_skill_from_zip("not-a-client", &zip)
                    .unwrap_err()
                    .code,
                "SKILL_BAD_SOURCE"
            );
        });
    }

    #[test]
    fn import_zip_rejects_existing() {
        with_temp_home(|| {
            make_skill("claude", "zipped-skill", "Zipped Skill", "x", true);
            let zip = build_zip(&[("SKILL.md", "---\nname: Zipped Skill\n---\n")]);
            assert_eq!(
                import_skill_from_zip("claude", &zip).unwrap_err().code,
                "SKILL_EXISTS"
            );
        });
    }

    #[test]
    fn unreadable_source_is_an_error_not_an_empty_list() {
        with_temp_home(|| {
            make_skill("claude", "ok", "ok", "", true);
            let codex = skills_dir_for("codex").unwrap();
            fs::create_dir_all(codex.parent().unwrap()).unwrap();
            fs::write(&codex, "not a directory").unwrap();
            assert_eq!(
                list_skills().unwrap_err().code,
                crate::errors::codes::SKILLS_READ_FAILED
            );
            let overview = overview().unwrap();
            assert_eq!(overview.skills.len(), 1, "其它来源不受影响");
            let state = |name: &str| {
                let source = overview.sources.iter().find(|s| s.source == name);
                source.unwrap().state
            };
            assert_eq!(state("codex"), SkillSourceState::Unreadable);
            assert_eq!(state("claude"), SkillSourceState::Readable);
            assert_eq!(state("gemini"), SkillSourceState::Missing);
        });
    }

    #[test]
    fn unreadable_manifest_is_reported_on_the_skill() {
        with_temp_home(|| {
            make_skill("claude", "bad", "bad", "", true);
            let dir = skills_dir_for("claude").unwrap().join("bad");
            fs::write(dir.join(MANIFEST), b"---\nname: x\n\xff").unwrap();
            let skill = list_skills().unwrap().remove(0);
            assert!(skill.read_error.is_some());
            assert_eq!(
                skill.applicable_clients,
                vec![ClientId::ClaudeCode, ClientId::OpenCode]
            );
        });
    }

    #[test]
    fn disabling_with_both_manifests_never_reports_false_success() {
        with_temp_home(|| {
            make_skill("claude", "s", "s", "", true);
            let dir = skills_dir_for("claude").unwrap().join("s");
            fs::write(dir.join(MANIFEST_DISABLED), "different").unwrap();
            assert!(set_skill_enabled("claude", "s", false).is_err());
            fs::copy(dir.join(MANIFEST), dir.join(MANIFEST_DISABLED)).unwrap();
            assert!(!set_skill_enabled("claude", "s", false).unwrap().enabled);
            assert!(!dir.join(MANIFEST).exists());
        });
    }
}
