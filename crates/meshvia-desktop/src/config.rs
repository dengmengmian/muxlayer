//! Versioned desktop configuration.
//!
//! The file contains public membership metadata and user preferences only.
//! The device private key remains in the platform secure store (Keychain when
//! available, an explicit 0600 development file otherwise). Writes are
//! atomic (temp file + rename) and owner-only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use meshvia_connect::control::ShareService;
use meshvia_connect::control_plane::ControlPlaneNetworkPolicy;
use meshvia_connect::identity::DeviceId;
use meshvia_gateway::runtime::GatewayConfig;
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_STOPPED_EXIT_GRANTS: usize = 4096;

pub(crate) fn valid_stopped_grant_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub const CONFIG_VERSION: u32 = 1;

/// Bump when the meaning or scope of a trust record changes. A record written
/// under an older policy is not silently treated as trusted.
pub const TRUST_POLICY_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ControllerConfig {
    pub url: String,
    /// Hex-encoded Ed25519 public key. Pinned on first use after the user
    /// confirms the fingerprint; a different key is never accepted silently.
    pub pinned_public_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JoinedNetwork {
    pub network_id: NetworkId,
    pub name: String,
    pub role: String,
    pub joined_at_ms: u64,
    /// A personal group is created by the first Mac or joined through the
    /// "connect my other device" pairing code. The controller does not need
    /// this bit: it is a local product boundary used to group the home page
    /// and to auto-approve the owner's own one-time pairing requests. Legacy
    /// networks are left false and keep their existing visibility/permissions.
    #[serde(default)]
    pub personal: bool,
}

/// A short-lived local intent that makes the owner's app approve the pending
/// join created by the personal pairing code it just displayed. The invite
/// token itself is single-use and never stored here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersonalPairing {
    pub network_id: NetworkId,
    pub expires_at_ms: u64,
    /// Short pairing code shown to the other Mac. Kept locally so a restart
    /// during pairing can still cancel or complete the same one-time flow.
    #[serde(default)]
    pub code: Option<String>,
    /// Whether the owner included the internet-exit capability in this
    /// pairing confirmation. It controls the per-device grant list; the
    /// global provider switch is set to the same value.
    #[serde(default)]
    pub allow_exit: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RemoteService {
    Terminal,
    Files,
    Desktop,
}

/// A one-time, persistent trust record. It binds a network, the local device's
/// decision, the peer device id and the peer's long-term identity key. Noise key
/// rotation does not invalidate it; a different identity key does.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedDevice {
    pub network_id: NetworkId,
    pub device_id: DeviceId,
    pub identity_public: String,
    pub display_name: String,
    pub trusted_at_ms: u64,
    pub policy_version: u32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InboundRemotePolicy {
    pub allow_trusted: bool,
    pub terminal: bool,
    pub files: bool,
    pub desktop: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteGrant {
    pub device_id: DeviceId,
    pub service: RemoteService,
    pub granted_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedDirection {
    /// This Mac approved the other device's fixed-code request.
    GrantedByMe,
    /// The other device approved this Mac's fixed-code request.
    GrantedToMe,
}

/// Local metadata for a fixed-code share. The Controller remains the
/// authority for membership and the shared network; this record only keeps the
/// granted service list and direction visible after a restart.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedAccess {
    pub network_id: NetworkId,
    pub device_id: DeviceId,
    pub display_name: String,
    pub direction: SharedDirection,
    pub services: Vec<ShareService>,
    pub granted_at_ms: u64,
}

/// A one-time SSH terminal setup for one peer device.
///
/// The private key itself is never stored here; `key_path` points at a 0600
/// file owned by MeshVia. The authoritative host-key decision remains the
/// MeshVia `ssh_known_hosts` file, keyed by the device id label.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SshProfile {
    pub device_id: DeviceId,
    pub username: String,
    pub key_path: String,
    pub alias: String,
    pub alias_include: bool,
    pub configured_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopConfig {
    pub version: u32,
    pub device_name: String,
    pub controller: Option<ControllerConfig>,
    pub networks: Vec<JoinedNetwork>,
    /// Explicit per-device, per-service remote grants. Empty means every
    /// remote service is denied; joining a network never implies access.
    #[serde(default)]
    pub remote_grants: Vec<RemoteGrant>,
    /// One-time SSH terminal profiles. A profile names the remote macOS user,
    /// the MeshVia-owned identity file and the system `ssh` alias; it does not
    /// grant network access by itself.
    #[serde(default)]
    pub ssh_profiles: Vec<SshProfile>,
    /// One-time pairing decisions, persisted across restarts and network
    /// changes. Empty means nothing is trusted yet.
    #[serde(default)]
    pub trusted_devices: Vec<TrustedDevice>,
    #[serde(default)]
    pub onboarding_complete: bool,
    /// Local policy for services this Mac offers to trusted peers. It never
    /// enables macOS Remote Login or Screen Sharing by itself.
    #[serde(default)]
    pub inbound_remote: InboundRemotePolicy,
    /// True once the user has made an explicit inbound-sharing decision.
    /// A fresh install and a user who deliberately turned everything off both
    /// look like `false` in `inbound_remote`; this bit lets personal pairing
    /// enable the fresh default without overriding a deliberate choice.
    #[serde(default)]
    pub inbound_remote_configured: bool,
    #[serde(default)]
    pub auto_connect: bool,
    /// Optional STUN server override used for server-reflexive discovery.
    /// When absent, the built-in discovery list is used unless discovery was
    /// explicitly disabled.
    #[serde(default)]
    pub stun_server: Option<String>,
    /// Default STUN discovery switch. A missing field (old config) means
    /// enabled; an explicit false disables server-reflexive discovery. Local
    /// host candidates remain available for direct connections.
    #[serde(default)]
    pub stun_enabled: Option<bool>,
    /// Underlay interface policy: absent/"auto" selects the best physical
    /// interface, "system" keeps the system route, or an interface name pins
    /// the underlay socket to that interface.
    #[serde(default)]
    pub underlay_interface: Option<String>,
    /// Optional extra CA bundle for the WSS relay (test/pinned CA).
    #[serde(default)]
    pub relay_wss_ca: Option<String>,
    /// How controller HTTP traffic selects its egress. The default is direct:
    /// a stale `http_proxy` in the user's shell must not be able to break
    /// membership or lease renewal. `environment` and `explicit` are opt-in.
    #[serde(default)]
    pub control_plane_proxy: ControlPlaneNetworkPolicy,
    /// User-owned local gateway intent. The applied listener state is owned by
    /// the GatewayRuntime, not by this file. Disabled by default: an upgrade
    /// must never create a listening proxy without the user enabling it.
    #[serde(default)]
    pub gateway: GatewayConfig,
    /// Opt-in HTTPS debugging intent. Disabled by default and limited to exact
    /// authorized hosts; the debug CA private key itself lives in the platform
    /// secret store, never in this file.
    #[serde(default)]
    pub https_debug: meshvia_gateway::https_debug::HttpsDebugSettings,
    /// Public certificate of the local debug CA. It is not a secret and is kept
    /// here so the UI can show the fingerprint and re-export it after a restart.
    /// The matching private key is only ever in the platform secret store.
    #[serde(default)]
    pub https_debug_ca_cert: Option<String>,
    /// Imported `.sgmodule` definitions. They are stored so a restart can
    /// restore the same set atomically; enabled modules are re-applied on
    /// startup only if their activation still succeeds.
    #[serde(default)]
    pub gateway_modules: Vec<meshvia_gateway::sgmodule::InstalledModule>,
    /// Standing permission for this Mac to offer an Exit Node to the joined
    /// network. It is the one-time user authorization: while enabled, the
    /// Desktop keeps the advertisement fresh and activates the provider data
    /// plane whenever the controller grants access to a member. Disabled by
    /// default; joining a network never opts a device in.
    #[serde(default)]
    pub exit_provider_enabled: bool,
    /// Provider offer mode. False keeps the bounded P1-C test scope; true
    /// advertises an IPv4 full tunnel with the helper's system DNS.
    #[serde(default)]
    pub exit_provider_full_tunnel: bool,
    /// Optional explicit IPv4 resolvers for a full-tunnel offer. Empty uses
    /// the helper's observed system resolvers. This is required for a
    /// version-2 helper that cannot report DHCP DNS.
    #[serde(default)]
    pub exit_provider_dns: Vec<String>,
    /// Explicit management/LAN prefixes that must stay on the physical path
    /// while a full-tunnel Exit is active. The service adds the controller and
    /// current peer endpoints automatically.
    #[serde(default)]
    pub full_tunnel_exclusions: Vec<String>,
    /// Local terminal Grant ids; prevents restart from replaying a failed revoke.
    #[serde(default)]
    pub exit_stopped_grants: BTreeSet<String>,
    /// Owner-side intent while a personal pairing code is on screen. It is
    /// persisted so closing the app during pairing does not lose the pending
    /// request; it never contains the invite token.
    #[serde(default)]
    pub personal_pairing: Option<PersonalPairing>,
    /// Stable device code used by "share this Mac" requests. The code is a
    /// bearer secret; the controller stores only its hash and this 0600 config
    /// is the only place the plaintext is kept.
    #[serde(default)]
    pub share_code: Option<String>,
    #[serde(default)]
    pub share_code_created_at_ms: u64,
    /// One-time personal pairing code, separate from the stable share code.
    #[serde(default)]
    pub personal_pairing_code: Option<String>,
    #[serde(default)]
    pub personal_pairing_code_created_at_ms: u64,
    /// Fixed-code access records, separate from one-time network pairing.
    #[serde(default)]
    pub shared_access: Vec<SharedAccess>,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            device_name: "Mac".to_owned(),
            controller: None,
            networks: Vec::new(),
            remote_grants: Vec::new(),
            ssh_profiles: Vec::new(),
            trusted_devices: Vec::new(),
            onboarding_complete: false,
            inbound_remote: InboundRemotePolicy::default(),
            inbound_remote_configured: false,
            auto_connect: false,
            stun_server: None,
            stun_enabled: Some(true),
            underlay_interface: None,
            relay_wss_ca: None,
            control_plane_proxy: ControlPlaneNetworkPolicy::Direct,
            gateway: GatewayConfig::default(),
            https_debug: meshvia_gateway::https_debug::HttpsDebugSettings::default(),
            https_debug_ca_cert: None,
            gateway_modules: Vec::new(),
            exit_provider_enabled: false,
            exit_provider_full_tunnel: false,
            exit_provider_dns: Vec::new(),
            full_tunnel_exclusions: Vec::new(),
            exit_stopped_grants: BTreeSet::new(),
            personal_pairing: None,
            share_code: None,
            share_code_created_at_ms: 0,
            personal_pairing_code: None,
            personal_pairing_code_created_at_ms: 0,
            shared_access: Vec::new(),
        }
    }
}

impl DesktopConfig {
    pub fn load(path: &Path) -> Result<Self, MeshError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let mut config: Self = serde_json::from_slice(&bytes).map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        format!(
                            "{} is not a valid desktop configuration: {error}",
                            path.display()
                        ),
                    )
                })?;
                if config.version == 0 || config.version > CONFIG_VERSION {
                    return Err(MeshError::with_context(
                        ErrorCode::ProtocolVersionMismatch,
                        format!(
                            "unsupported desktop configuration version {}",
                            config.version
                        ),
                    ));
                }
                // Only version 1 exists today. Normalize so a future migration
                // never runs against a partially-updated file.
                config.version = CONFIG_VERSION;
                config.validate()?;
                Ok(config)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading {} failed: {error}", path.display()),
            )),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), MeshError> {
        self.validate()?;
        let Some(parent) = path.parent() else {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "configuration path has no parent directory",
            ));
        };
        std::fs::create_dir_all(parent).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("creating {} failed: {error}", parent.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let temporary = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?;
        std::fs::write(&temporary, bytes).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing {} failed: {error}", temporary.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600)).map_err(
                |error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("chmod {} failed: {error}", temporary.display()),
                    )
                },
            )?;
        }
        std::fs::rename(&temporary, path).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("replacing {} failed: {error}", path.display()),
            )
        })
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.exit_stopped_grants.len() > MAX_STOPPED_EXIT_GRANTS
            || self
                .exit_stopped_grants
                .iter()
                .any(|id| !valid_stopped_grant_id(id))
        {
            return Err(MeshError::with_context(ErrorCode::InvalidConfiguration, "stopped Exit Grant ids must be bounded public tokens (maximum 4096 ids, 128 bytes each)"));
        }
        if self.device_name.trim().is_empty() || self.device_name.chars().count() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "device name must be 1..=64 characters",
            ));
        }
        self.control_plane_proxy.validate()?;
        self.gateway.validate()?;
        if let Some(controller) = &self.controller {
            if !controller.url.starts_with("https://") && !controller.url.starts_with("http://") {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "controller URL must start with http:// or https://",
                ));
            }
            if hex::decode(&controller.pinned_public_hex)
                .map(|bytes| bytes.len() != 32)
                .unwrap_or(true)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "controller pin must be a 32-byte hex public key",
                ));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for network in &self.networks {
            if !seen.insert(network.network_id.to_hex()) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the same network is joined twice",
                ));
            }
        }
        let mut ssh_devices = std::collections::BTreeSet::new();
        for profile in &self.ssh_profiles {
            if !ssh_devices.insert(profile.device_id) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the same device has more than one SSH profile",
                ));
            }
            if profile.username.trim().is_empty() || profile.username.chars().count() > 64 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the SSH profile username must be 1..=64 characters",
                ));
            }
            if profile.key_path.trim().is_empty() || profile.alias.trim().is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the SSH profile key path and alias must not be empty",
                ));
            }
        }
        Ok(())
    }

    pub fn network(&self, network_id: NetworkId) -> Option<&JoinedNetwork> {
        self.networks
            .iter()
            .find(|network| network.network_id == network_id)
    }

    pub fn personal_network(&self) -> Option<&JoinedNetwork> {
        self.networks.iter().find(|network| network.personal)
    }

    /// Mark a network as the local personal group. Returns true when the
    /// persisted value changed so callers know whether to save.
    pub fn mark_personal(&mut self, network_id: NetworkId) -> bool {
        let Some(network) = self
            .networks
            .iter_mut()
            .find(|network| network.network_id == network_id)
        else {
            return false;
        };
        if network.personal {
            return false;
        }
        network.personal = true;
        true
    }

    pub fn active_personal_pairing(&self, now_ms: u64) -> Option<&PersonalPairing> {
        self.personal_pairing
            .as_ref()
            .filter(|pairing| pairing.expires_at_ms > now_ms)
    }

    pub fn clear_personal_pairing(&mut self) -> bool {
        self.personal_pairing.take().is_some()
    }

    pub fn grant(&self, device_id: DeviceId, service: RemoteService, now_ms: u64) -> bool {
        self.remote_grants.iter().any(|grant| {
            grant.device_id == device_id && grant.service == service && grant.expires_at_ms > now_ms
        })
    }

    pub fn ssh_profile(&self, device_id: DeviceId) -> Option<&SshProfile> {
        self.ssh_profiles
            .iter()
            .find(|profile| profile.device_id == device_id)
    }

    pub fn inbound_remote_configured(&self) -> bool {
        self.inbound_remote_configured
            || self.inbound_remote.allow_trusted
            || self.inbound_remote.terminal
            || self.inbound_remote.files
            || self.inbound_remote.desktop
    }

    pub fn shared_access(&self, device_id: DeviceId) -> Option<&SharedAccess> {
        self.shared_access
            .iter()
            .find(|access| access.device_id == device_id)
    }

    pub fn upsert_shared_access(&mut self, access: SharedAccess) {
        self.shared_access
            .retain(|existing| existing.device_id != access.device_id);
        self.shared_access.push(access);
    }

    pub fn remove_shared_access(&mut self, device_id: DeviceId) -> bool {
        let before = self.shared_access.len();
        self.shared_access
            .retain(|access| access.device_id != device_id);
        self.shared_access.len() != before
    }

    pub fn set_ssh_profile(&mut self, profile: SshProfile) {
        self.ssh_profiles
            .retain(|existing| existing.device_id != profile.device_id);
        self.ssh_profiles.push(profile);
    }

    pub fn remove_ssh_profile(&mut self, device_id: DeviceId) -> Option<SshProfile> {
        let index = self
            .ssh_profiles
            .iter()
            .position(|profile| profile.device_id == device_id)?;
        Some(self.ssh_profiles.remove(index))
    }

    pub fn is_trusted(
        &self,
        network_id: NetworkId,
        device_id: DeviceId,
        identity_public: &str,
    ) -> bool {
        self.trusted_devices.iter().any(|trust| {
            trust.network_id == network_id
                && trust.device_id == device_id
                && trust.identity_public.eq_ignore_ascii_case(identity_public)
                && trust.policy_version == TRUST_POLICY_VERSION
        })
    }

    pub fn trust(
        &mut self,
        network_id: NetworkId,
        member: &meshvia_connect::control::MemberInfo,
    ) -> TrustChange {
        let device = &member.device;
        let existing = self
            .trusted_devices
            .iter()
            .position(|trust| trust.device_id == device.device_id);
        if let Some(index) = existing {
            if !self.trusted_devices[index]
                .identity_public
                .eq_ignore_ascii_case(&device.identity_public)
            {
                // The identity key changed. Never preserve the old decision;
                // the user must pair again.
                self.trusted_devices.remove(index);
                return TrustChange::IdentityChanged;
            }
            self.trusted_devices[index].display_name = device.display_name.clone();
            return TrustChange::Unchanged;
        }
        self.trusted_devices.push(TrustedDevice {
            network_id,
            device_id: device.device_id,
            identity_public: device.identity_public.clone(),
            display_name: device.display_name.clone(),
            trusted_at_ms: crate::config::now_ms(),
            policy_version: TRUST_POLICY_VERSION,
        });
        TrustChange::Added
    }

    pub fn untrust(&mut self, device_id: DeviceId) -> usize {
        let before = self.trusted_devices.len();
        self.trusted_devices
            .retain(|trust| trust.device_id != device_id);
        before - self.trusted_devices.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustChange {
    Added,
    Unchanged,
    IdentityChanged,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The system computer name used only when a fresh configuration is created.
/// It is a display default, not an identity: renaming it never changes the
/// DeviceId or any trust/grant record. `MESHVIA_COMPUTER_NAME` exists for
/// deterministic tests and development harnesses.
pub fn computer_name() -> String {
    if let Ok(value) = std::env::var("MESHVIA_COMPUTER_NAME") {
        if let Some(name) = sanitize_computer_name(&value) {
            return name;
        }
    }
    #[cfg(target_os = "macos")]
    let raw = std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok());
    #[cfg(target_os = "windows")]
    let raw = std::env::var("COMPUTERNAME").ok();
    #[cfg(all(unix, not(target_os = "macos")))]
    let raw = std::fs::read_to_string("/etc/hostname").ok();
    #[cfg(not(any(unix, target_os = "windows")))]
    let raw = None;
    raw.as_deref()
        .and_then(sanitize_computer_name)
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "Mac".to_owned()
            } else if cfg!(target_os = "windows") {
                "PC".to_owned()
            } else {
                "Computer".to_owned()
            }
        })
}

fn sanitize_computer_name(value: &str) -> Option<String> {
    let normalized = value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned();
    if normalized.is_empty() {
        return None;
    }
    let mut chars = normalized.chars();
    let name: String = chars.by_ref().take(64).collect();
    if name.trim().is_empty() {
        return None;
    }
    Some(name)
}

pub fn default_state_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("MESHVIA_DESKTOP_STATE_DIR") {
        return PathBuf::from(value);
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("MeshVia")
            .join("desktop")
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MeshVia")
            .join("desktop")
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MeshVia")
            .join("desktop")
    }
}

pub fn config_path(state_dir: &Path) -> PathBuf {
    state_dir.join("desktop.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "meshvia-desktop-config-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn config_round_trips_atomically_and_keeps_private_permissions() {
        let dir = temp_dir("roundtrip");
        let path = config_path(&dir);
        let config = DesktopConfig {
            device_name: "Mac A".to_owned(),
            controller: Some(ControllerConfig {
                url: "https://controller.example".to_owned(),
                pinned_public_hex: hex::encode([7u8; 32]),
            }),
            networks: vec![JoinedNetwork {
                network_id: NetworkId::from_bytes([1; 16]),
                name: "home".to_owned(),
                role: "admin".to_owned(),
                joined_at_ms: 1,
                personal: true,
            }],
            ..DesktopConfig::default()
        };
        config.save(&path).unwrap();
        let loaded = DesktopConfig::load(&path).unwrap();
        assert_eq!(loaded.device_name, "Mac A");
        assert_eq!(loaded.networks.len(), 1);
        assert!(loaded.controller.is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn old_config_defaults_control_plane_to_direct() {
        let dir = temp_dir("control-plane-default");
        let path = config_path(&dir);
        std::fs::write(
            &path,
            r#"{"version":1,"device_name":"Mac","controller":null,"networks":[]}"#,
        )
        .unwrap();
        let config = DesktopConfig::load(&path).unwrap();
        assert_eq!(
            config.control_plane_proxy,
            ControlPlaneNetworkPolicy::Direct
        );
    }

    #[test]
    fn exit_provider_authorization_is_explicit_and_persisted() {
        let dir = temp_dir("exit-provider");
        let path = config_path(&dir);
        std::fs::write(
            &path,
            r#"{"version":1,"device_name":"Mac","controller":null,"networks":[]}"#,
        )
        .unwrap();
        let config = DesktopConfig::load(&path).unwrap();
        assert!(!config.exit_provider_enabled);

        let enabled = DesktopConfig {
            exit_provider_enabled: true,
            ..config
        };
        enabled.save(&path).unwrap();
        assert!(DesktopConfig::load(&path).unwrap().exit_provider_enabled);
    }

    #[test]
    fn old_config_defaults_the_gateway_to_disabled() {
        let dir = temp_dir("gateway-default");
        let path = config_path(&dir);
        std::fs::write(
            &path,
            r#"{"version":1,"device_name":"Mac","controller":null,"networks":[]}"#,
        )
        .unwrap();
        let config = DesktopConfig::load(&path).unwrap();
        assert!(!config.gateway.enabled);
        assert!(config.gateway.outbounds.is_empty());
        assert_eq!(config.gateway.listen_port, 0);
    }

    #[test]
    fn future_version_and_bad_pin_are_rejected() {
        let dir = temp_dir("reject");
        let path = config_path(&dir);
        std::fs::write(
            &path,
            r#"{"version":99,"device_name":"Mac","controller":null,"networks":[]}"#,
        )
        .unwrap();
        assert_eq!(
            DesktopConfig::load(&path).unwrap_err().code,
            ErrorCode::ProtocolVersionMismatch
        );
        let config = DesktopConfig {
            controller: Some(ControllerConfig {
                url: "https://controller.example".to_owned(),
                pinned_public_hex: "not-hex".to_owned(),
            }),
            ..DesktopConfig::default()
        };
        assert_eq!(
            config.validate().unwrap_err().code,
            ErrorCode::InvalidConfiguration
        );
    }

    #[test]
    fn missing_config_is_default_not_an_error() {
        let dir = temp_dir("missing");
        let loaded = DesktopConfig::load(&config_path(&dir)).unwrap();
        assert_eq!(loaded.version, CONFIG_VERSION);
        assert!(loaded.networks.is_empty());
    }

    #[test]
    fn remote_grants_expire_and_are_service_scoped() {
        let dir = temp_dir("grants");
        let mut config = DesktopConfig::default();
        let device = DeviceIdentity::generate().device_id();
        config.remote_grants.push(RemoteGrant {
            device_id: device,
            service: RemoteService::Terminal,
            granted_at_ms: 10,
            expires_at_ms: 100,
        });
        config.save(&config_path(&dir)).unwrap();
        assert!(config.grant(device, RemoteService::Terminal, 99));
        assert!(!config.grant(device, RemoteService::Terminal, 100));
        assert!(!config.grant(device, RemoteService::Files, 99));
    }

    #[test]
    fn ssh_profile_round_trips_and_replaces_existing_record() {
        let dir = temp_dir("ssh-profile");
        let device = DeviceIdentity::generate().device_id();
        let mut config = DesktopConfig::default();
        config.set_ssh_profile(SshProfile {
            device_id: device,
            username: "alice".to_owned(),
            key_path: "/Users/me/Library/Application Support/MeshVia/ssh/key".to_owned(),
            alias: "home-mac.meshvia".to_owned(),
            alias_include: true,
            configured_at_ms: 7,
        });
        config.save(&config_path(&dir)).unwrap();
        let loaded = DesktopConfig::load(&config_path(&dir)).unwrap();
        let profile = loaded.ssh_profile(device).expect("profile");
        assert_eq!(profile.username, "alice");
        assert_eq!(profile.alias, "home-mac.meshvia");
        assert!(profile.alias_include);

        let mut replaced = loaded.clone();
        replaced.set_ssh_profile(SshProfile {
            device_id: device,
            username: "other".to_owned(),
            key_path: "/tmp/key".to_owned(),
            alias: "other.meshvia".to_owned(),
            alias_include: false,
            configured_at_ms: 8,
        });
        assert_eq!(replaced.ssh_profiles.len(), 1);
        assert_eq!(replaced.ssh_profile(device).unwrap().username, "other");

        let mut duplicate = loaded.clone();
        duplicate
            .ssh_profiles
            .push(loaded.ssh_profile(device).unwrap().clone());
        assert_eq!(
            duplicate.validate().unwrap_err().code,
            ErrorCode::InvalidConfiguration
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stopped_grant_ids_are_bounded_public_tokens() {
        for token in [
            String::new(),
            "x".repeat(129),
            "grant\n1".to_owned(),
            "grant/../../state".to_owned(),
        ] {
            let mut config = DesktopConfig::default();
            config.exit_stopped_grants.insert(token);
            assert!(
                config.validate().is_err(),
                "invalid stopped Grant id was persisted"
            );
        }
        let config = DesktopConfig {
            exit_stopped_grants: (0..4097).map(|id| format!("grant-{id}")).collect(),
            ..Default::default()
        };
        assert!(
            config.validate().is_err(),
            "stopped Grant journal has no size bound"
        );
    }

    use meshvia_connect::identity::DeviceIdentity;

    #[test]
    fn computer_name_is_single_line_and_bounded() {
        assert_eq!(
            sanitize_computer_name("  Studio\nMac  "),
            Some("Studio Mac".to_owned())
        );
        assert_eq!(sanitize_computer_name("   "), None);
        let long = "x".repeat(120);
        assert_eq!(
            sanitize_computer_name(&long).map(|name| name.chars().count()),
            Some(64)
        );
    }

    #[test]
    fn legacy_config_without_personal_fields_still_loads() {
        let dir = temp_dir("legacy-personal-fields");
        let path = config_path(&dir);
        std::fs::write(
            &path,
            serde_json::json!({
                "version": 1,
                "device_name": "Old Mac",
                "controller": null,
                "networks": [{
                    "network_id": "01010101010101010101010101010101",
                    "name": "home",
                    "role": "admin",
                    "joined_at_ms": 1
                }],
                "remote_grants": [],
                "ssh_profiles": [],
                "trusted_devices": [],
                "onboarding_complete": true,
                "inbound_remote": {
                    "allow_trusted": false,
                    "terminal": false,
                    "files": false,
                    "desktop": false
                },
                "auto_connect": false
            })
            .to_string(),
        )
        .unwrap();
        let config = DesktopConfig::load(&path).unwrap();
        assert!(!config.networks[0].personal);
        assert!(config.personal_pairing.is_none());
        assert!(config.shared_access.is_empty());
        assert_eq!(config.device_name, "Old Mac");
    }
}
