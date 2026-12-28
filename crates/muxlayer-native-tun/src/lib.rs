//! Native Darwin utun backend for MuxLayer.
//!
//! This crate contains the platform-independent pieces of the native TUN mode:
//!
//! - [`config`]: the validated configuration the privileged helper accepts;
//! - [`protocol`]: the authenticated control line + framed packet stream used
//!   between the desktop/gateway process and the helper;
//! - [`journal`]: the write-ahead journal that records routes owned by a
//!   native TUN session so an abnormal exit can be recovered conditionally;
//! - [`system`]: the small system-operation boundary (interface addresses,
//!   routes, default route discovery) with a fake implementation for tests;
//! - [`session`]: the single-session lifecycle shared by the real helper and
//!   deterministic tests;
//! - [`client`]: the unprivileged host-side client.
//!
//! The macOS implementations of the utun kernel-control socket, the
//! SystemConfiguration resolver registration and the privileged helper binary
//! live behind `cfg(target_os = "macos")`. They never create a second proxy
//! engine: they only transport raw IP packets to the existing
//! `meshvia-gateway` data plane in the unprivileged MuxLayer process.

#[cfg(unix)]
#[path = "client.rs"]
pub mod client;
#[cfg(not(unix))]
#[path = "client_windows.rs"]
pub mod client;
pub mod config;
pub mod health;
pub mod journal;
pub mod network_monitor;
pub mod protocol;
pub mod session;
pub mod system;
pub mod watchdog;

#[cfg(target_os = "macos")]
pub mod dns;
#[cfg(target_os = "macos")]
pub mod mac;

pub use config::{
    NativeTunAddress, NativeTunConfig, DEFAULT_MTU, NATIVE_TUN_VERSION, TUN_IPV4_ADDRESS,
    TUN_IPV4_PREFIX, TUN_IPV6_ADDRESS, TUN_IPV6_PREFIX,
};
pub use protocol::{HelperReply, HelperRequest, HelperStatus, OpenInfo};
