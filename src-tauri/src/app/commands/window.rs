use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, State};

use crate::app::quit::{self, QuitGuard};
use crate::errors::{codes, AppError};

/// 界面上有没有没保存的修改。退出应用时据此决定要不要先问。
#[tauri::command]
#[specta::specta]
pub fn set_unsaved_changes(guard: State<'_, QuitGuard>, has_unsaved_changes: bool) {
    guard.set_unsaved_changes(has_unsaved_changes);
}

/// 用户选择放弃修改并退出。
#[tauri::command]
#[specta::specta]
pub fn confirm_quit(app_handle: AppHandle) {
    quit::quit_now(&app_handle);
}

/// 用户选择留下继续编辑。
#[tauri::command]
#[specta::specta]
pub fn cancel_quit(guard: State<'_, QuitGuard>) {
    guard.cancel();
}

/// 把导出内容存进系统的「下载」文件夹,返回实际路径。
///
/// 应用内网页自带的下载在 macOS 上会被系统直接取消,而且不报错,所以由后端写。
#[tauri::command]
#[specta::specta]
pub async fn save_export_file(
    app_handle: AppHandle,
    file_name: String,
    content: String,
) -> Result<String, AppError> {
    let dir = app_handle
        .path()
        .download_dir()
        .map_err(|e| write_failed(format!("no downloads folder: {e}")))?;
    super::run_blocking(move || {
        write_export(&dir, &file_name, content.as_bytes())
            .map(|path| path.to_string_lossy().to_string())
    })
    .await
}

fn write_failed(message: String) -> AppError {
    AppError::new(codes::EXPORT_WRITE_FAILED, message)
}

const MAX_SAME_NAME: usize = 1000;

/// 同名文件已存在时在名字后加序号,不覆盖用户的旧文件。
fn write_export(dir: &Path, file_name: &str, content: &[u8]) -> Result<PathBuf, AppError> {
    if !is_plain_file_name(file_name) {
        return Err(write_failed(format!("invalid file name: {file_name}")));
    }
    std::fs::create_dir_all(dir).map_err(|e| write_failed(format!("{}: {e}", dir.display())))?;
    let (stem, extension) = file_name.rsplit_once('.').unwrap_or((file_name, ""));
    for number in 1..=MAX_SAME_NAME {
        let candidate = match (number, extension) {
            (1, _) => file_name.to_string(),
            (_, "") => format!("{stem}-{number}"),
            _ => format!("{stem}-{number}.{extension}"),
        };
        let path = dir.join(candidate);
        let mut file = match create_private(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(write_failed(format!("{}: {e}", path.display()))),
        };
        if let Err(e) = file.write_all(content).and_then(|()| file.sync_all()) {
            // 写了一半的导出不能留给用户当成完整的。
            let _ = std::fs::remove_file(&path);
            return Err(write_failed(format!("{}: {e}", path.display())));
        }
        return Ok(path);
    }
    Err(write_failed(format!("too many files named {file_name}")))
}

fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_is_written_and_never_replaces_an_older_file() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_export(dir.path(), "muxlayer-config.json", b"one").unwrap();
        let second = write_export(dir.path(), "muxlayer-config.json", b"two").unwrap();
        assert_eq!(first, dir.path().join("muxlayer-config.json"));
        assert_eq!(second, dir.path().join("muxlayer-config-2.json"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
    }

    #[test]
    fn export_creates_a_missing_downloads_folder() {
        let home = tempfile::tempdir().unwrap();
        let path = write_export(&home.path().join("Downloads"), "a.json", b"x").unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"x");
    }

    #[test]
    fn export_rejects_names_that_leave_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["", "../x.json", "a/b.json", r"a\b.json", ".zshrc", "c:x"] {
            let error = write_export(dir.path(), bad, b"x").unwrap_err();
            assert_eq!(error.code, codes::EXPORT_WRITE_FAILED, "{bad}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// 导出里可能有密钥,别的系统用户不该读得到。
    #[cfg(unix)]
    #[test]
    fn export_is_readable_only_by_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = write_export(dir.path(), "a.json", b"x").unwrap();
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
