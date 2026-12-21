//! Shared P1 session lifecycle: membership authorization monitoring and the
//! IP packet bridge over an established encrypted session.
//!
//! This crate is the single implementation used by both the `meshvia-p1-node`
//! dogfood harness and the desktop runtime. It never opens a TUN by itself:
//! the caller supplies the platform host, so the desktop can use the managed
//! UTUN broker while the CLI uses its direct development host.

pub mod authorization;
pub mod bridge;

pub use authorization::{AuthorizationMonitor, AuthorizationStatus};
pub use bridge::{
    filter_underlay_candidates, run_bridge, BridgeEvent, BridgeSettings, BridgeStatus,
    BridgeUpdate, InterfaceName,
};
