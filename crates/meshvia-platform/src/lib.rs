//! Host capability contract between the portable Mesh core and the operating
//! system adapters (Network Extension, Wintun service, VpnService, test host).
//!
//! The core never links Swift, Kotlin or Windows APIs. Hosts never own peer or
//! route policy; they provide bounded, cancellable system resources and report
//! only facts.

mod config;
mod host;
mod secret;
mod socket;
pub mod utun_frame;

pub use config::{Capabilities, Route, TunAddress, TunConfig, VpnPermissionStatus};
pub use host::{
    NetworkChange, NetworkChangeMonitor, NetworkHost, PlatformLease, PlatformResult, TunDevice,
    TunnelSettingsLease,
};
pub use meshvia_types::NetworkChangeKind;
pub use secret::{SecretKey, SecretStore, SecretValue};
pub use socket::{RawSocketHandle, SocketFactory, SocketProtector, TokioSocketFactory};
