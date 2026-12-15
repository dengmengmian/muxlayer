//! 改客户端配置的「先算后写」:每次变更先算出一份 [`ChangePlan`](每个文件的前后
//! 内容),预览、指纹校验、备份、写入、失败恢复都基于同一份计划,不会出现预览说一套、
//! 写入做另一套。

use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::errors::{codes, AppError};
use crate::tools::config_diff::{self, ConfigFormat, KeyChange};

#[derive(Debug, Clone)]
pub struct PlannedFile {
    pub name: String,
    pub path: PathBuf,
    /// 计划时磁盘上的内容;`None` = 文件不存在。
    pub before: Option<String>,
    /// 写入后的内容;`None` = 删除文件。
    pub after: Option<String>,
    /// 语义同 [`crate::fsutil::atomic_write`]。
    pub mode: Option<u32>,
    /// 备份时只存文件的这一部分(MCP 配置),而不是整个文件。
    pub backup_section: Option<String>,
}

impl PlannedFile {
    pub fn new(
        name: &str,
        path: PathBuf,
        before: Option<String>,
        after: Option<String>,
        mode: Option<u32>,
    ) -> Self {
        Self {
            name: name.to_string(),
            path,
            before,
            after,
            mode,
            backup_section: None,
        }
    }

    fn is_changed(&self) -> bool {
        self.before != self.after
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChangePlan {
    /// 会改动的用户配置文件。
    pub files: Vec<PlannedFile>,
    /// MuxLayer 自己数据目录里的官方配置备份,先于 `files` 写入。
    pub own_backups: Vec<PlannedFile>,
    pub changed_keys: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum FileOperation {
    Create,
    Modify,
    Delete,
    Unchanged,
}

/// 一个文件的影响预览。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct FileChangePreview {
    pub name: String,
    pub path: String,
    pub operation: FileOperation,
    pub keys: Vec<KeyChange>,
    /// 无法拆成键级差异(纯文本,或现有内容解析不了),整个文件会被替换。
    pub replaces_whole_file: bool,
}

/// 读取计划要用的当前内容:不存在 → `None`;读不出来 → `code` 错误。
pub fn read_current(path: &Path, code: &'static str) -> Result<Option<String>, AppError> {
    crate::tools::client_files::read_optional(path, code)
}

impl ChangePlan {
    pub fn has_changes(&self) -> bool {
        self.files.iter().any(PlannedFile::is_changed)
    }

    /// 去掉只有空行 / 排版差异的改动:所有键值都没变就不必重写用户的文件。
    pub fn without_cosmetic_changes(mut self) -> Self {
        for file in &mut self.files {
            if file.before.is_none() || file.after.is_none() {
                continue;
            }
            let changes = config_diff::key_changes(
                ConfigFormat::from_file_name(&file.name),
                file.before.as_deref(),
                file.after.as_deref(),
            );
            if changes.is_some_and(|changes| changes.is_empty()) {
                file.after = file.before.clone();
            }
        }
        self
    }

    /// 计划指纹:覆盖每个文件的路径、当前内容和将要写入的内容。预览之后文件被别人
    /// 改过、或网关地址 / 令牌变了,重新计算出的指纹都会不同。
    pub fn fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        let mut feed = |content: Option<&str>| match content {
            Some(text) => {
                hasher.update([1]);
                hasher.update((text.len() as u64).to_le_bytes());
                hasher.update(text.as_bytes());
            }
            None => hasher.update([0]),
        };
        for file in &self.files {
            feed(Some(&file.path.to_string_lossy()));
            feed(file.before.as_deref());
            feed(file.after.as_deref());
        }
        format!("{:x}", hasher.finalize())
    }

    pub fn preview_files(&self) -> Vec<FileChangePreview> {
        self.files
            .iter()
            .map(|file| {
                let operation = match (&file.before, &file.after) {
                    (before, after) if before == after => FileOperation::Unchanged,
                    (None, _) => FileOperation::Create,
                    (_, None) => FileOperation::Delete,
                    _ => FileOperation::Modify,
                };
                let keys = if operation == FileOperation::Unchanged {
                    Some(Vec::new())
                } else {
                    config_diff::key_changes(
                        ConfigFormat::from_file_name(&file.name),
                        file.before.as_deref(),
                        file.after.as_deref(),
                    )
                };
                FileChangePreview {
                    name: file.name.clone(),
                    path: file.path.to_string_lossy().to_string(),
                    operation,
                    replaces_whole_file: keys.is_none(),
                    keys: keys.unwrap_or_default(),
                }
            })
            .collect()
    }

    /// 写入全部文件。写之前逐个确认磁盘内容仍是计划时读到的样子;任何一步失败都把
    /// 已写的文件恢复成写入前的内容与权限。
    pub fn commit(&self, code: &'static str) -> Result<(), AppError> {
        let _config_lock = crate::fsutil::lock_client_configs();
        let pending: Vec<&PlannedFile> = self
            .own_backups
            .iter()
            .chain(&self.files)
            .filter(|file| file.is_changed())
            .collect();
        for file in &pending {
            if read_current(&file.path, code)? != file.before {
                return Err(conflict(&file.path));
            }
        }
        let mut done: Vec<(&PlannedFile, Option<std::fs::Permissions>)> = Vec::new();
        for file in pending {
            let permissions = std::fs::metadata(&file.path).ok().map(|m| m.permissions());
            // 先登记再写:写到一半失败(例如写完读回校验不过)也要恢复这个文件。
            done.push((file, permissions));
            if let Err(error) = put(&file.path, file.after.as_deref(), file.mode, code) {
                return Err(undo(&done, error, code));
            }
        }
        Ok(())
    }
}

/// 预览之后文件被改过。
pub fn conflict(path: &Path) -> AppError {
    AppError::new(
        codes::CLIENT_CONFIG_CHANGED,
        format!(
            "{} was changed by another program after it was read",
            path.display()
        ),
    )
    .with_suggestion("Preview the change again and retry")
}

fn put(
    path: &Path,
    content: Option<&str>,
    mode: Option<u32>,
    code: &'static str,
) -> Result<(), AppError> {
    match content {
        Some(text) => crate::tools::client_files::write_verified(path, text.as_bytes(), mode, code),
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::new(
                code,
                format!("Cannot remove {}: {e}", path.display()),
            )),
        },
    }
}

fn undo(
    done: &[(&PlannedFile, Option<std::fs::Permissions>)],
    error: AppError,
    code: &'static str,
) -> AppError {
    let mut failed = Vec::new();
    for (file, permissions) in done.iter().rev() {
        // 没写成功的文件内容没变,不必再写一遍(也可能正是因为它不可写)。
        if read_current(&file.path, code).is_ok_and(|now| now == file.before) {
            continue;
        }
        let restored =
            put(&file.path, file.before.as_deref(), None, code).and_then(|()| match permissions {
                Some(permissions) => std::fs::set_permissions(&file.path, permissions.clone())
                    .map_err(|e| AppError::new(code, e.to_string())),
                None => Ok(()),
            });
        if restored.is_err() {
            failed.push(file.path.display().to_string());
        }
    }
    if failed.is_empty() {
        error.with_detail("All files were restored to their previous content")
    } else {
        AppError::new(
            codes::CLIENT_RESTORE_FAILED,
            format!(
                "{}; could not restore: {}",
                error.message,
                failed.join(", ")
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(files: Vec<PlannedFile>) -> ChangePlan {
        ChangePlan {
            files,
            ..Default::default()
        }
    }

    #[test]
    fn commit_refuses_when_the_file_changed_after_planning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        std::fs::write(&path, "{\"theirs\":1}").unwrap();
        let plan = plan(vec![PlannedFile::new(
            "a.json",
            path.clone(),
            Some("{}".into()),
            Some("{\"ours\":1}".into()),
            None,
        )]);
        let err = plan.commit("X").unwrap_err();
        assert_eq!(err.code, codes::CLIENT_CONFIG_CHANGED);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"theirs\":1}");
    }

    /// 第二个文件写不进去时,第一个已写的文件必须恢复原内容和原权限。
    #[cfg(unix)]
    #[test]
    fn failed_commit_restores_files_already_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.toml");
        std::fs::write(&first, "a = 1\n").unwrap();
        std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0o644)).unwrap();
        // 父路径是普通文件 → 建目录必然失败(root 也一样)。
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "").unwrap();
        let created = dir.path().join("created.env");
        let plan = plan(vec![
            PlannedFile::new(
                "first.toml",
                first.clone(),
                Some("a = 1\n".into()),
                Some("a = 2\n".into()),
                Some(0o600),
            ),
            PlannedFile::new(
                "created.env",
                created.clone(),
                None,
                Some("K=1\n".into()),
                None,
            ),
            PlannedFile::new(
                "second.toml",
                blocker.join("second.toml"),
                None,
                Some("b = 1\n".into()),
                None,
            ),
        ]);
        // 读取阶段:blocker/second.toml 报 NotADirectory,直接失败且什么都没写。
        assert!(plan.commit("X").is_err());
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "a = 1\n");

        // 写入阶段失败:目标是目录。
        let is_dir = dir.path().join("dir.toml");
        let plan = ChangePlan {
            files: vec![
                plan.files[0].clone(),
                plan.files[1].clone(),
                PlannedFile::new("dir.toml", is_dir.join("x"), None, Some("b".into()), None),
            ],
            ..Default::default()
        };
        // 父目录可建但不可写。
        std::fs::create_dir(&is_dir).unwrap();
        std::fs::set_permissions(&is_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = plan.commit("X");
        std::fs::set_permissions(&is_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        if result.is_ok() {
            return; // 以 root 运行时权限位不生效
        }
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "a = 1\n");
        let mode = std::fs::metadata(&first).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        assert!(!created.exists());
    }

    #[test]
    fn fingerprint_covers_current_and_planned_content() {
        let file = |before: &str, after: &str| {
            plan(vec![PlannedFile::new(
                "a",
                "/a".into(),
                Some(before.into()),
                Some(after.into()),
                None,
            )])
            .fingerprint()
        };
        assert_eq!(file("a", "b"), file("a", "b"));
        assert_ne!(file("a", "b"), file("x", "b"));
        assert_ne!(file("a", "b"), file("a", "x"));
    }
}
