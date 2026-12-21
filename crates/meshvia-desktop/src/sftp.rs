//! SFTP file operations over the verified SSH connection.
//!
//! File access uses the remote account's OS permissions. Mesh membership is not
//! a filesystem permission and never widens them. Paths are lexically
//! normalized and NUL/control characters are rejected; the remote server
//! remains the authority for symlinks and access control.
//!
//! Downloads resume from a local `.meshvia-part` file when the remote file is
//! larger, and only replace the destination after a size check. Uploads use a
//! remote temporary name and rename after a size check; upload resume is not
//! implemented and is documented as restart-from-zero.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use meshvia_connect::identity::DeviceId;
use russh_sftp::client::fs::File as SftpFile;
use russh_sftp::client::{Config as SftpConfig, SftpSession};
use russh_sftp::protocol::OpenFlags;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::ssh::{SshError, SshErrorKind, SshManager};

#[derive(Debug, Clone, Serialize)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_seconds: Option<u32>,
    pub permissions: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteListing {
    pub path: String,
    pub entries: Vec<RemoteEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransferEvent {
    Progress {
        transferred: u64,
        total: Option<u64>,
    },
    Completed {
        transfer_id: String,
        sha256: String,
        size: u64,
        local_path: String,
        remote_path: String,
    },
    Failed {
        transfer_id: String,
        message: String,
    },
    Cancelled {
        transfer_id: String,
    },
}

pub struct Transfer {
    pub id: String,
    pub events: tokio::sync::mpsc::UnboundedReceiver<TransferEvent>,
}

struct SftpHandle {
    sftp: Arc<SftpSession>,
    _connection: russh::client::Handle<crate::ssh::ClientHandler>,
    home: String,
}

pub struct SftpManager {
    ssh: Arc<SshManager>,
    sessions: Mutex<HashMap<String, Arc<SftpHandle>>>,
    transfers: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl SftpManager {
    pub fn new(ssh: Arc<SshManager>) -> Self {
        Self {
            ssh,
            sessions: Mutex::new(HashMap::new()),
            transfers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn open(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        password: Option<String>,
    ) -> Result<(String, String), SshError> {
        let connection = self
            .ssh
            .open_connection(device, address, username, password)
            .await?;
        self.open_handle(connection).await
    }

    /// Open SFTP with the persisted SshProfile identity. This is the daily
    /// path after one-time terminal setup: no username or password prompt.
    pub async fn open_profile(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
    ) -> Result<(String, String), SshError> {
        let connection = self
            .ssh
            .connect_with_identity(device, address, username, key_path)
            .await?;
        self.open_handle(connection).await
    }

    async fn open_handle(
        &self,
        connection: russh::client::Handle<crate::ssh::ClientHandler>,
    ) -> Result<(String, String), SshError> {
        let channel = connection.channel_open_session().await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("opening SFTP channel failed: {error}"),
            )
        })?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|error| {
                SshError::new(
                    SshErrorKind::Protocol,
                    format!("requesting the SFTP subsystem failed: {error}"),
                )
            })?;
        // A 4 MiB read-ahead (16 x 256 KiB) outlives the default 10 s request
        // timeout on a high-RTT Direct path: the oldest request waits for the
        // whole window to drain. Bound the window to the path's bandwidth-delay
        // product and keep a 30 s safety timeout for a genuinely stalled peer.
        let config = SftpConfig {
            request_timeout_secs: 30,
            max_concurrent_reads: 4,
            max_packet_len: 64 * 1024,
            max_concurrent_writes: 8,
            ..SftpConfig::default()
        };
        let sftp = SftpSession::new_with_config(channel.into_stream(), config)
            .await
            .map_err(|error| {
                SshError::new(
                    SshErrorKind::Protocol,
                    format!("starting SFTP failed: {error}"),
                )
            })?;
        let home = sftp
            .canonicalize(".")
            .await
            .map(|path| path.to_string())
            .unwrap_or_else(|_| "/".to_owned());
        let id = transfer_id();
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                id.clone(),
                Arc::new(SftpHandle {
                    sftp: Arc::new(sftp),
                    _connection: connection,
                    home: home.clone(),
                }),
            );
        Ok((id, home))
    }

    pub async fn close(&self, session: &str) {
        let handle = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session);
        if let Some(handle) = handle {
            let _ = handle.sftp.close().await;
        }
    }

    fn handle(&self, session: &str) -> Result<Arc<SftpHandle>, SshError> {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session)
            .cloned()
            .ok_or_else(|| SshError::new(SshErrorKind::Protocol, "the SFTP session is not open"))
    }

    pub async fn list(&self, session: &str, path: &str) -> Result<RemoteListing, SshError> {
        let handle = self.handle(session)?;
        let path = normalize(&handle.home, path)?;
        let resolved = handle
            .sftp
            .canonicalize(&path)
            .await
            .map(|value| value.to_string())
            .unwrap_or_else(|_| path.clone());
        let mut entries = Vec::new();
        let listing = handle.sftp.read_dir(&resolved).await.map_err(sftp_error)?;
        for entry in listing {
            let name = entry.file_name();
            if name.is_empty() || name.contains('/') || name.contains('\0') {
                continue;
            }
            let metadata = entry.metadata();
            let file_type = entry.file_type();
            let entry_path = join_posix(&resolved, &name);
            entries.push(RemoteEntry {
                name,
                path: entry_path,
                is_dir: file_type.is_dir(),
                is_symlink: file_type.is_symlink(),
                size: metadata.size.unwrap_or(0),
                modified_seconds: metadata.mtime,
                permissions: metadata.permissions,
            });
        }
        entries.sort_by(|left, right| {
            right
                .is_dir
                .cmp(&left.is_dir)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        Ok(RemoteListing {
            path: resolved,
            entries,
        })
    }

    pub async fn mkdir(&self, session: &str, path: &str) -> Result<(), SshError> {
        let handle = self.handle(session)?;
        let path = normalize(&handle.home, path)?;
        handle.sftp.create_dir(path).await.map_err(sftp_error)
    }

    pub async fn remove(&self, session: &str, path: &str, is_dir: bool) -> Result<(), SshError> {
        let handle = self.handle(session)?;
        let path = normalize(&handle.home, path)?;
        if path == "/" {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "refusing to delete the filesystem root",
            ));
        }
        if is_dir {
            handle.sftp.remove_dir(path).await.map_err(sftp_error)
        } else {
            handle.sftp.remove_file(path).await.map_err(sftp_error)
        }
    }

    pub async fn rename(&self, session: &str, from: &str, to: &str) -> Result<(), SshError> {
        let handle = self.handle(session)?;
        let from = normalize(&handle.home, from)?;
        let to = normalize(&handle.home, to)?;
        handle.sftp.rename(from, to).await.map_err(sftp_error)
    }

    /// Start a resumable download. The returned transfer id can be cancelled;
    /// progress and completion arrive on the returned channel.
    pub async fn start_download(
        &self,
        session: &str,
        remote: &str,
        local: &Path,
        overwrite: bool,
    ) -> Result<Transfer, SshError> {
        let handle = self.handle(session)?;
        let remote = normalize(&handle.home, remote)?;
        let metadata = handle.sftp.metadata(&remote).await.map_err(sftp_error)?;
        if metadata.file_type().is_dir() {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "select a file, not a directory",
            ));
        }
        let total = metadata.size;
        if !overwrite && local.exists() {
            return Err(SshError::new(
                SshErrorKind::Conflict,
                "the destination already exists; confirm overwrite",
            ));
        }
        if let Some(parent) = local.parent() {
            if !parent.is_dir() {
                return Err(SshError::new(
                    SshErrorKind::Io,
                    "the destination directory does not exist",
                ));
            }
        }
        let part = part_path(local);
        let id = transfer_id();
        let cancel = CancellationToken::new();
        self.transfers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.clone(), cancel.clone());
        let (events, receiver) = tokio::sync::mpsc::unbounded_channel();
        let transfers = self.transfers.clone();
        let task_id = id.clone();
        let local = local.to_path_buf();
        tokio::spawn(async move {
            let result = download_task(
                handle.sftp.clone(),
                &remote,
                &local,
                &part,
                total,
                cancel.clone(),
                &task_id,
                &events,
            )
            .await;
            transfers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&task_id);
            match result {
                Ok(Some((sha256, size))) => {
                    let _ = events.send(TransferEvent::Completed {
                        transfer_id: task_id,
                        sha256,
                        size,
                        local_path: local.display().to_string(),
                        remote_path: remote,
                    });
                }
                Ok(None) => {
                    let _ = events.send(TransferEvent::Cancelled {
                        transfer_id: task_id,
                    });
                }
                Err(message) => {
                    let _ = events.send(TransferEvent::Failed {
                        transfer_id: task_id,
                        message,
                    });
                }
            }
        });
        Ok(Transfer {
            id,
            events: receiver,
        })
    }

    pub async fn start_upload(
        &self,
        session: &str,
        local: &Path,
        remote: &str,
        overwrite: bool,
    ) -> Result<Transfer, SshError> {
        let handle = self.handle(session)?;
        let remote = normalize(&handle.home, remote)?;
        let metadata = tokio::fs::metadata(local).await.map_err(|error| {
            SshError::new(
                SshErrorKind::Io,
                format!("reading the local file failed: {error}"),
            )
        })?;
        if !metadata.is_file() {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "select a regular file to upload",
            ));
        }
        if !overwrite && handle.sftp.metadata(&remote).await.is_ok() {
            return Err(SshError::new(
                SshErrorKind::Conflict,
                "the remote file already exists; confirm overwrite",
            ));
        }
        let total = metadata.len();
        let id = transfer_id();
        let cancel = CancellationToken::new();
        self.transfers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.clone(), cancel.clone());
        let (events, receiver) = tokio::sync::mpsc::unbounded_channel();
        let transfers = self.transfers.clone();
        let task_id = id.clone();
        let local = local.to_path_buf();
        tokio::spawn(async move {
            let result = upload_task(
                handle.sftp.clone(),
                &local,
                &remote,
                total,
                cancel.clone(),
                &task_id,
                &events,
            )
            .await;
            transfers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&task_id);
            match result {
                Ok(Some((sha256, size))) => {
                    let _ = events.send(TransferEvent::Completed {
                        transfer_id: task_id,
                        sha256,
                        size,
                        local_path: local.display().to_string(),
                        remote_path: remote,
                    });
                }
                Ok(None) => {
                    let _ = events.send(TransferEvent::Cancelled {
                        transfer_id: task_id,
                    });
                }
                Err(message) => {
                    let _ = events.send(TransferEvent::Failed {
                        transfer_id: task_id,
                        message,
                    });
                }
            }
        });
        Ok(Transfer {
            id,
            events: receiver,
        })
    }

    pub fn cancel(&self, transfer_id: &str) -> bool {
        self.transfers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(transfer_id)
            .map(|token| {
                token.cancel();
                true
            })
            .unwrap_or(false)
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_task(
    sftp: Arc<SftpSession>,
    remote: &str,
    local: &Path,
    part: &Path,
    total: Option<u64>,
    cancel: CancellationToken,
    transfer_id: &str,
    events: &tokio::sync::mpsc::UnboundedSender<TransferEvent>,
) -> Result<Option<(String, u64)>, String> {
    let resume = tokio::fs::metadata(part)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let offset = if let Some(total) = total {
        if resume > 0 && resume < total {
            resume
        } else {
            0
        }
    } else {
        0
    };
    let mut remote_file = sftp
        .open_with_flags(remote, OpenFlags::READ)
        .await
        .map_err(|error| format!("opening the remote file failed: {error}"))?;
    if offset > 0 {
        remote_file
            .seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(|error| format!("seeking the remote file failed: {error}"))?;
    }
    let opened = match offset {
        0 => tokio::fs::File::create(part).await,
        _ => tokio::fs::OpenOptions::new().append(true).open(part).await,
    };
    let mut local_file =
        opened.map_err(|error| format!("opening the partial download failed: {error}"))?;
    let mut transferred = offset;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut last_report = Instant::now();
    loop {
        if cancel.is_cancelled() {
            local_file
                .flush()
                .await
                .map_err(|error| error.to_string())?;
            return Ok(None);
        }
        let read = remote_file
            .read(&mut buffer)
            .await
            .map_err(|error| format!("reading the remote file failed: {error}"))?;
        if read == 0 {
            break;
        }
        local_file
            .write_all(&buffer[..read])
            .await
            .map_err(|error| format!("writing the local file failed: {error}"))?;
        transferred += read as u64;
        if last_report.elapsed() >= Duration::from_millis(200) {
            last_report = Instant::now();
            let _ = events.send(TransferEvent::Progress { transferred, total });
        }
    }
    local_file
        .flush()
        .await
        .map_err(|error| error.to_string())?;
    drop(local_file);
    let downloaded = tokio::fs::metadata(part)
        .await
        .map_err(|error| error.to_string())?
        .len();
    if let Some(total) = total {
        if downloaded != total {
            return Err(format!(
                "size mismatch after download: expected {total}, got {downloaded}"
            ));
        }
    }
    let sha256 = hash_file(part).await?;
    tokio::fs::rename(part, local)
        .await
        .map_err(|error| format!("replacing the destination failed: {error}"))?;
    let _ = events.send(TransferEvent::Progress {
        transferred: downloaded,
        total,
    });
    let _ = transfer_id;
    Ok(Some((sha256, downloaded)))
}

async fn upload_task(
    sftp: Arc<SftpSession>,
    local: &Path,
    remote: &str,
    total: u64,
    cancel: CancellationToken,
    transfer_id: &str,
    events: &tokio::sync::mpsc::UnboundedSender<TransferEvent>,
) -> Result<Option<(String, u64)>, String> {
    let part = format!(
        "{remote}.meshvia-part-{}",
        &transfer_id[..8.min(transfer_id.len())]
    );
    let mut local_file = tokio::fs::File::open(local)
        .await
        .map_err(|error| format!("opening the local file failed: {error}"))?;
    let mut remote_file: SftpFile = sftp
        .create(&part)
        .await
        .map_err(|error| format!("creating the remote temporary file failed: {error}"))?;
    let mut hasher = Sha256::new();
    let mut transferred = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut last_report = Instant::now();
    let result: Result<Option<()>, String> = loop {
        if cancel.is_cancelled() {
            break Ok(None);
        }
        let read = match local_file.read(&mut buffer).await {
            Ok(read) => read,
            Err(error) => break Err(format!("reading the local file failed: {error}")),
        };
        if read == 0 {
            break Ok(Some(()));
        }
        hasher.update(&buffer[..read]);
        if let Err(error) = remote_file.write_all(&buffer[..read]).await {
            break Err(format!("writing the remote file failed: {error}"));
        }
        transferred += read as u64;
        if last_report.elapsed() >= Duration::from_millis(200) {
            last_report = Instant::now();
            let _ = events.send(TransferEvent::Progress {
                transferred,
                total: Some(total),
            });
        }
    };
    let finish = remote_file.close().await;
    match result {
        Ok(None) => {
            let _ = sftp.remove_file(&part).await;
            return Ok(None);
        }
        Ok(Some(())) => {
            finish.map_err(|error| format!("closing the remote file failed: {error}"))?
        }
        Err(error) => {
            let _ = sftp.remove_file(&part).await;
            return Err(error);
        }
    }
    let metadata = sftp
        .metadata(&part)
        .await
        .map_err(|error| format!("verifying the remote file failed: {error}"))?;
    if metadata.size.unwrap_or(0) != total || transferred != total {
        let _ = sftp.remove_file(&part).await;
        return Err(format!(
            "size mismatch after upload: expected {total}, got {}",
            metadata.size.unwrap_or(0)
        ));
    }
    sftp.rename(&part, remote)
        .await
        .map_err(|error| format!("finalizing the remote file failed: {error}"))?;
    let digest = hasher.finalize();
    let _ = events.send(TransferEvent::Progress {
        transferred,
        total: Some(total),
    });
    Ok(Some((hex::encode(digest), transferred)))
}

async fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .await
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn part_path(local: &Path) -> PathBuf {
    let name = local
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_owned());
    local.with_file_name(format!(".{name}.meshvia-part"))
}

fn join_posix(parent: &str, name: &str) -> String {
    if parent.ends_with('/') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// Lexically normalize an absolute POSIX path. Relative input is resolved
/// against the remote home directory. `..` above `/` is rejected.
pub fn normalize(home: &str, path: &str) -> Result<String, SshError> {
    if path.contains('\0') || path.chars().any(|character| character.is_control()) {
        return Err(SshError::new(
            SshErrorKind::PermissionDenied,
            "the path contains control characters",
        ));
    }
    let combined = if path.starts_with('/') {
        path.to_owned()
    } else {
        join_posix(home, path)
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in combined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(SshError::new(
                        SshErrorKind::PermissionDenied,
                        "the path escapes the filesystem root",
                    ));
                }
            }
            other => parts.push(other),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

fn sftp_error(error: impl std::fmt::Display) -> SshError {
    SshError::new(SshErrorKind::Protocol, format!("SFTP: {error}"))
}

fn transfer_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!(
        "{:x}{:x}{:x}",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_lexically_normalized_and_cannot_escape_root() {
        assert_eq!(normalize("/Users/me", "docs").unwrap(), "/Users/me/docs");
        assert_eq!(normalize("/Users/me", "/tmp/./a/../b").unwrap(), "/tmp/b");
        assert!(normalize("/Users/me", "../../etc/passwd").is_ok());
        assert_eq!(
            normalize("/", "../../etc/passwd").unwrap_err().kind,
            SshErrorKind::PermissionDenied
        );
        assert_eq!(
            normalize("/Users/me", "/tmp/\u{7}bad").unwrap_err().kind,
            SshErrorKind::PermissionDenied
        );
    }

    #[test]
    fn part_path_is_hidden_next_to_the_destination() {
        assert_eq!(
            part_path(Path::new("/Users/me/file.bin")),
            PathBuf::from("/Users/me/.file.bin.meshvia-part")
        );
    }
}
