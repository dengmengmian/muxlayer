//! Desktop user agent for MeshVia.
//!
//! This crate is the single owner of desktop state: device identity, the
//! versioned local configuration, controller membership operations, the
//! authorized-session supervisor and the TUN broker client. The Tauri process
//! is a typed presentation layer; it never reads private keys, never parses
//! log text into control decisions, and never fabricates a connected state.

mod access;
mod config;
mod discovery;
mod exit_node;
#[cfg(unix)]
#[path = "exit_platform.rs"]
mod exit_platform;
#[cfg(not(unix))]
#[path = "exit_platform_stub.rs"]
mod exit_platform;
mod gateway;
mod identity;
pub mod inspect;
pub mod local_fs;
mod overlay;
mod processes;
mod proxy_watch;
mod remote;
mod service;
mod sftp;
mod ssh;
mod ssh_alias;
mod supervisor;
mod system_proxy;
#[cfg(unix)]
#[path = "tun_broker.rs"]
mod tun_broker;
#[cfg(not(unix))]
#[path = "tun_broker_windows.rs"]
mod tun_broker;

pub use access::AccessPolicy;
pub use config::{
    ControllerConfig, DesktopConfig, InboundRemotePolicy, JoinedNetwork, RemoteGrant,
    RemoteService, SharedAccess, SharedDirection, SshProfile, TrustChange, TrustedDevice,
    CONFIG_VERSION, TRUST_POLICY_VERSION,
};
pub use discovery::{DiscoveredPeer, DiscoveryView};
pub use exit_node::{ExitSessionView, RemoteExitView};
pub use exit_platform::{ActiveExit, ExitPlatformClient, ExitPlatformView};
pub use gateway::{default_probe_target, GatewaySecrets};
pub use identity::IdentityHandle;
pub use inspect::{NetworkInspectorView, ProxyDiscoveryView};
pub use local_fs::{LocalEntry, LocalListing};
pub use meshvia_connect::control::{SharePurpose, ShareService};
pub use meshvia_connect::control_plane::ControlPlaneNetworkPolicy;
pub use meshvia_gateway::connections::ConnectionSnapshot;
pub use meshvia_gateway::policy::{GatewayMode, GatewayRuleConfig, GatewayRuleKind, RuleTarget};
pub use meshvia_gateway::runtime::{
    GatewayConfig, GatewayOutboundConfig, GatewayOutboundKind, GatewayOutboundView, GatewayProbe,
    GatewayRuntime, GatewaySelection, GatewayState, GatewayStatus, GatewayView,
};
pub use overlay::{assign_overlay, OverlayAddress};
pub use processes::{ProcessKillResult, ProcessSnapshot, ProcessView};
pub use proxy_watch::{DiscoveredProxy, GatewayDiscoveryView, ProxyWatcher};
pub use remote::RemoteAccess;
pub use service::{
    ControllerProbe, DesktopService, DesktopSnapshot, DeviceView, ExitReport, InviteView,
    JoinProgress, MembersView, ModuleEntryView, ModulePreviewView, ModuleScriptPreviewView,
    ModuleSetView, ModuleUnsupportedView, NetworkView, OutboundConflict, PendingJoinView,
    PendingShareView, PersonalPairingCodeView, PersonalPairingView, RemoteServiceStatus,
    ShareCodeView, ShareProgressView, ShareStatusView, ShareView, SharedDeviceView,
    SshProfileState, SshProfileView, SshRevokeOutcome, SubscriptionApplyResult,
    SubscriptionNodePreview, SubscriptionPreview,
};
pub use sftp::{RemoteEntry, RemoteListing, SftpManager, Transfer, TransferEvent};
pub use ssh::{
    HostKeyInspection, HostKeyPrompt, ManagedKey, RemoteTerminalSession, SshError, SshErrorKind,
    SshManager, TerminalEvent, TerminalSession,
};
pub use ssh_alias::{SshAliasConfig, SshAliasEntry};
pub use supervisor::{SessionState, SessionView, SharedStatus};
pub use system_proxy::{
    process_start_identity, same_process_alive, AutoProxySetting, NetworkSetup,
    ProcessNetworkSetup, ProxySetting, SystemProxyEndpointView, SystemProxyManager,
    SystemProxyRestoreOutcome, SystemProxySnapshot, SystemProxyState, SystemProxyStatus,
};
pub use tun_broker::{HelperClient, HelperStatus};
