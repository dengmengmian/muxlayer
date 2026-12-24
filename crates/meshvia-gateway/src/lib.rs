//! MeshVia Unified Gateway foundation.
//!
//! This crate is the shared policy layer between platform observation and the
//! existing Mesh data plane. It deliberately does **not**:
//!
//! - implement another VPN or another Noise session;
//! - install default routes or change DNS by itself;
//! - treat a discovered listener/process as a working proxy;
//! - fall back to direct egress when an outbound lacks a capability.
//!
//! Production platform adapters (macOS helper, Windows service) consume these
//! typed contracts. The inspector is read-only. Everything that mutates the
//! system is behind an explicit transaction and a platform trait.

pub mod access_key;
pub mod anytls;
pub mod conflict;
pub mod connections;
pub mod dns;
pub mod dns_ingress;
pub mod dns_wire;
pub mod domain;
pub mod exit_control;
pub mod exit_node;
pub mod exit_platform;
pub mod https_debug;
pub mod https_intercept;
pub mod inbound;
pub mod loops;
pub mod macos;
pub mod mode;
pub mod outbound;
pub mod policy;
pub mod process_lookup;
pub mod proxy;
pub mod route;
pub mod runtime;
pub mod script;
pub mod sgmodule;
pub mod shadowsocks;
pub mod snapshot;
pub mod subscription;
pub mod trace;
pub mod transparent;
pub mod tun;

pub use outbound::{
    Outbound, OutboundAuthorization, OutboundCapabilities, OutboundEvent, OutboundId, OutboundKind,
    OutboundRegistry, OutboundState, ProviderId,
};
pub use snapshot::{NetworkSnapshot, SnapshotGeneration};
