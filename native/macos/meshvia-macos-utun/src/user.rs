//! Invoking-user identity and Unix peer credentials.
//!
//! The development host must run as root to create a utun and change routes,
//! but its control socket belongs to the invoking user. When launched through
//! `sudo`, `SUDO_UID`/`SUDO_GID`/`SUDO_USER` identify that user; otherwise the
//! current effective identity is used.

use libc::{c_char, gid_t, uid_t};
use meshvia_types::{ErrorCode, MeshError};
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

impl Identity {
    pub fn socket_path(&self) -> PathBuf {
        self.home
            .join("Library")
            .join("Application Support")
            .join("MeshVia")
            .join("control.sock")
    }

    pub fn state_path(&self) -> PathBuf {
        self.home
            .join("Library")
            .join("Application Support")
            .join("MeshVia")
            .join("dev-utun-state.json")
    }
}

pub fn invoking_identity() -> Result<Identity, MeshError> {
    let effective_uid = unsafe { libc::geteuid() } as u32;
    let effective_gid = unsafe { libc::getegid() } as u32;
    let uid = std::env::var("SUDO_UID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(effective_uid);
    let gid = std::env::var("SUDO_GID")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(effective_gid);
    let home = if let Some(user) = std::env::var_os("SUDO_USER") {
        home_for_name(&user.to_string_lossy(), uid)?
    } else if uid == effective_uid {
        std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "HOME is not set and no passwd entry was requested",
            )
        })?
    } else {
        home_for_uid(uid)?
    };
    if !home.is_absolute() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("invoking user's home is not absolute: {}", home.display()),
        ));
    }
    Ok(Identity { uid, gid, home })
}

fn home_for_uid(uid: u32) -> Result<PathBuf, MeshError> {
    unsafe {
        let entry = libc::getpwuid(uid as uid_t);
        if entry.is_null() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("no passwd entry for uid {uid}"),
            ));
        }
        Ok(PathBuf::from(
            CStr::from_ptr((*entry).pw_dir)
                .to_string_lossy()
                .into_owned(),
        ))
    }
}

fn home_for_name(name: &str, expected_uid: u32) -> Result<PathBuf, MeshError> {
    let name = CString::new(name).map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "SUDO_USER contains a NUL byte",
        )
    })?;
    unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "no passwd entry for SUDO_USER",
            ));
        }
        if (*entry).pw_uid != expected_uid {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "SUDO_USER uid {} does not match SUDO_UID {expected_uid}",
                    (*entry).pw_uid
                ),
            ));
        }
        Ok(PathBuf::from(
            CStr::from_ptr((*entry).pw_dir)
                .to_string_lossy()
                .into_owned(),
        ))
    }
}

/// UID of the process at the other end of a connected Unix socket.
pub fn peer_uid(fd: RawFd) -> io::Result<u32> {
    let mut uid: uid_t = 0;
    let mut gid: gid_t = 0;
    let result = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid as u32)
}

/// Changes ownership only when running as root. A non-root caller is a test or
/// a deliberately unprivileged Probe host; it must not fail because it cannot
/// chown a file it already owns.
pub fn chown_path(path: &Path, uid: u32, gid: u32) -> Result<(), MeshError> {
    if unsafe { libc::geteuid() } != 0 {
        return Ok(());
    }
    let path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, "path contains a NUL byte")
    })?;
    let result = unsafe { libc::chown(path.as_ptr() as *const c_char, uid, gid) };
    if result != 0 {
        return Err(MeshError::with_context(
            ErrorCode::TunOpenFailed,
            format!(
                "chown({}, {uid}, {gid}) failed: {}",
                String::from_utf8_lossy(path.as_bytes()),
                io::Error::last_os_error()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn current_identity_has_an_absolute_home() {
        let identity = invoking_identity().expect("identity");
        assert!(identity.home.is_absolute());
        assert_eq!(identity.uid, unsafe { libc::geteuid() } as u32);
    }

    #[test]
    fn peer_credentials_match_the_current_user_for_a_socket_pair() {
        let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
        let uid = peer_uid(left.as_raw_fd()).unwrap();
        assert_eq!(uid, unsafe { libc::geteuid() } as u32);
    }
}
