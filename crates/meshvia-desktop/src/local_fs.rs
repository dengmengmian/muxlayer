//! Local filesystem browsing for the dual-pane transfer window.
//!
//! The local pane runs with the desktop user's own permissions: MeshVia never
//! elevates, and it never treats Mesh membership as a filesystem permission.
//! Destructive UI actions move items to `~/.Trash` instead of unlinking them so
//! a mistaken click remains recoverable.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct LocalEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_seconds: Option<u64>,
    pub permissions: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalListing {
    pub path: String,
    pub home: String,
    pub entries: Vec<LocalEntry>,
}

pub fn home_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "HOME is not set; the local pane is unavailable".to_owned())
}

fn absolute(path: &str) -> Result<PathBuf, String> {
    if path.contains('\0') {
        return Err("the path contains a NUL byte".to_owned());
    }
    let path = PathBuf::from(path.trim());
    if !path.is_absolute() {
        return Err("the path must be absolute".to_owned());
    }
    Ok(path)
}

fn protected_root(path: &Path) -> bool {
    path.parent().is_none()
}

pub fn list(path: Option<&str>) -> Result<LocalListing, String> {
    let home = home_dir()?;
    let dir = match path {
        Some(path) if !path.trim().is_empty() => absolute(path)?,
        _ => home.clone(),
    };
    let mut entries = Vec::new();
    let read = std::fs::read_dir(&dir)
        .map_err(|error| format!("reading {} failed: {error}", dir.display()))?;
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.contains('/') || name.contains('\0') {
            continue;
        }
        let entry_path = entry.path();
        let metadata = match std::fs::symlink_metadata(&entry_path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let file_type = metadata.file_type();
        entries.push(LocalEntry {
            name,
            path: entry_path.display().to_string(),
            is_dir: file_type.is_dir(),
            is_symlink: file_type.is_symlink(),
            size: if file_type.is_file() {
                metadata.len()
            } else {
                0
            },
            modified_seconds: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs()),
            permissions: permissions(&metadata),
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(LocalListing {
        path: dir.display().to_string(),
        home: home.display().to_string(),
        entries,
    })
}

pub fn mkdir(path: &str) -> Result<(), String> {
    let path = absolute(path)?;
    std::fs::create_dir(&path)
        .map_err(|error| format!("creating {} failed: {error}", path.display()))
}

pub fn rename(from: &str, to: &str) -> Result<(), String> {
    let from = absolute(from)?;
    let to = absolute(to)?;
    if protected_root(&from) || protected_root(&to) {
        return Err("refusing to rename the filesystem root".to_owned());
    }
    std::fs::rename(&from, &to)
        .map_err(|error| format!("renaming {} failed: {error}", from.display()))
}

/// Move a local item to `~/.Trash` with a collision-safe name. Failure to move
/// is returned as an error; the file is never unlinked as a fallback.
pub fn trash(path: &str) -> Result<String, String> {
    let path = absolute(path)?;
    trash_into(&path, &home_dir()?.join(".Trash"))
}

fn trash_into(path: &Path, trash_dir: &Path) -> Result<String, String> {
    if protected_root(path) {
        return Err("refusing to trash the filesystem root".to_owned());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "the path has no file name".to_owned())?;
    std::fs::create_dir_all(trash_dir)
        .map_err(|error| format!("creating {} failed: {error}", trash_dir.display()))?;
    let mut target = trash_dir.join(name);
    let mut counter = 2;
    while target.exists() {
        target = trash_dir.join(format!("{name} {counter}"));
        counter += 1;
        if counter > 10_000 {
            return Err("too many items with the same name in Trash".to_owned());
        }
    }
    std::fs::rename(path, &target)
        .map_err(|error| format!("moving {} to Trash failed: {error}", path.display()))?;
    Ok(target.display().to_string())
}

#[cfg(unix)]
fn permissions(metadata: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn permissions(_metadata: &std::fs::Metadata) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "meshvia-local-fs-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("scratch dir");
        base
    }

    #[test]
    fn list_mkdir_rename_trash_round_trip() {
        let base = scratch("round-trip");
        let dir = base.join("work");
        std::fs::create_dir(&dir).expect("work dir");
        std::fs::write(dir.join("note.txt"), b"hello").expect("file");

        let listing = list(Some(dir.to_str().unwrap())).expect("list");
        assert!(listing.entries.iter().any(|entry| entry.name == "note.txt"));

        let created = dir.join("new");
        mkdir(created.to_str().unwrap()).expect("mkdir");
        assert!(created.is_dir());

        let renamed = dir.join("renamed");
        rename(created.to_str().unwrap(), renamed.to_str().unwrap()).expect("rename");
        assert!(renamed.is_dir());

        let trash_dir = base.join(".Trash");
        let trashed = trash_into(&renamed, &trash_dir).expect("trash");
        assert!(!renamed.exists());
        assert!(Path::new(&trashed).exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn relative_paths_and_root_are_rejected() {
        assert!(list(Some("relative")).is_err());
        assert!(mkdir("/").is_err());
        assert!(trash("/").is_err());
    }
}
