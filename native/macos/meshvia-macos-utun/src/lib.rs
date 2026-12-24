//! macOS UTUN development Host.
//!
//! This backend owns a real `utun` kernel-control socket and configures the
//! resulting interface with the fixed, validated development ranges only. It
//! exists so the Rust Mesh core can be exercised on a real macOS network stack
//! without an Apple Developer team or a Network Extension entitlement.
//!
//! It is **not** the production macOS Host. `native/apple` remains the formal
//! Network Extension implementation. This crate must never be selected
//! automatically after a Network Extension start failure, and it is not built
//! into the Tauri client.
//!
//! The utun control name (`com.apple.net.utun_control`) is a long-standing
//! macOS mechanism used by many VPN implementations, but it is not covered by
//! an Apple compatibility guarantee. Development use only; see
//! `docs/roadmap/p0-macos-utun-report.md`.

#![cfg(target_os = "macos")]

mod config;
mod host;
mod state;
mod user;
mod utun;

pub use config::{
    default_ranges, DevRanges, MacCommandRunner, MacSystemConfig, RouteLookup, SystemConfig,
};
pub use host::{UtunHost, UtunRouteLease};
pub use state::DevState;
pub use user::{chown_path, invoking_identity, peer_uid, Identity};
pub use utun::{
    decode_header, encode_header, interface_addresses, interface_exists, open_utun, OpenedUtun,
    UtunDevice, UTUN_HEADER_LEN,
};
