//! On-disk record of the one utun unit owned by this development host.
//!
//! The record contains no secrets. It exists so an abnormal exit can be
//! diagnosed without guessing which `utunN` belonged to MeshVia. A stale record
//! is cleared only when the recorded interface and its exact addresses are no
//! longer present; if they are still present, the host fails closed instead of
//! touching an interface that may belong to another VPN.

use crate::user::chown_path;
use crate::utun::{interface_addresses, interface_exists};
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevState {
    pub backend: String,
    pub pid: u32,
    pub uid: u32,
    pub interface: String,
    pub addresses: Vec<String>,
    pub routes: Vec<String>,
    pub started_at_unix: u64,
}

impl DevState {
    pub fn new(
        pid: u32,
        uid: u32,
        interface: impl Into<String>,
        addresses: Vec<String>,
        routes: Vec<String>,
    ) -> Self {
        Self {
            backend: "utun".to_owned(),
            pid,
            uid,
            interface: interface.into(),
            addresses,
            routes,
            started_at_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0),
        }
    }

    /// True only when the recorded interface still exists AND still owns every
    /// recorded address. A reused interface number with different addresses is
    /// not treated as ours.
    pub fn interface_still_owns_addresses(&self) -> Result<bool, MeshError> {
        if !interface_exists(&self.interface) {
            return Ok(false);
        }
        let addresses = interface_addresses()?;
        Ok(self.addresses.iter().all(|recorded| {
            recorded
                .parse::<IpAddr>()
                .map(|address| {
                    addresses
                        .iter()
                        .any(|(name, current)| name == &self.interface && *current == address)
                })
                .unwrap_or(false)
        }))
    }
}

pub fn read_state(path: &Path) -> Result<Option<DevState>, MeshError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("reading {} failed: {error}", path.display()),
            ));
        }
    };
    let state = serde_json::from_slice(&bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!(
                "state file {} is not valid JSON; refusing to guess: {error}",
                path.display()
            ),
        )
    })?;
    Ok(Some(state))
}

pub fn write_state(
    path: &Path,
    state: &DevState,
    owner: Option<(u32, u32)>,
) -> Result<(), MeshError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("creating {} failed: {error}", parent.display()),
            )
        })?;
        if let Some((uid, gid)) = owner {
            chown_path(parent, uid, gid)?;
        }
    }
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    std::fs::write(&temporary, bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::TunOpenFailed,
            format!("writing {} failed: {error}", temporary.display()),
        )
    })?;
    if let Some((uid, gid)) = owner {
        chown_path(&temporary, uid, gid)?;
    }
    std::fs::rename(&temporary, path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::TunOpenFailed,
            format!("renaming {} failed: {error}", path.display()),
        )
    })
}

pub fn remove_state(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Clears a record whose interface is gone. Returns the record when it was
/// stale and removed. Fails closed if the recorded interface and addresses are
/// still present.
pub fn clear_if_stale(path: &Path) -> Result<Option<DevState>, MeshError> {
    let Some(state) = read_state(path)? else {
        return Ok(None);
    };
    if state.interface_still_owns_addresses()? {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!(
                "stale MeshVia utun state found: {} still owns {} (pid {}); refusing to modify it",
                state.interface,
                state.addresses.join(","),
                state.pid
            ),
        ));
    }
    remove_state(path);
    Ok(Some(state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("meshvia-utun-state-{tag}-{}", std::process::id()))
            .join("state.json")
    }

    #[test]
    fn state_round_trips_without_secrets() {
        let path = temp_path("roundtrip");
        let state = DevState::new(
            42,
            501,
            "utun99",
            vec!["10.88.0.1".to_owned()],
            vec!["10.88.99.0/24".to_owned()],
        );
        write_state(&path, &state, None).unwrap();
        let read = read_state(&path).unwrap().unwrap();
        assert_eq!(read, state);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("secret"));
        remove_state(&path);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stale_record_is_cleared_when_interface_is_gone() {
        let path = temp_path("stale-gone");
        let state = DevState::new(
            42,
            501,
            "utun9999",
            vec!["10.88.0.1".to_owned()],
            Vec::new(),
        );
        write_state(&path, &state, None).unwrap();
        let removed = clear_if_stale(&path).unwrap();
        assert!(removed.is_some());
        assert!(read_state(&path).unwrap().is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn existing_interface_with_the_recorded_address_fails_closed() {
        let path = temp_path("stale-live");
        let state = DevState::new(42, 501, "lo0", vec!["127.0.0.1".to_owned()], Vec::new());
        write_state(&path, &state, None).unwrap();
        let error = clear_if_stale(&path).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
        assert!(error.context.unwrap_or_default().contains("refusing"));
        remove_state(&path);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
