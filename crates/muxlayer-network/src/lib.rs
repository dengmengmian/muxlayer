//! MuxLayer Network Center core.
//!
//! This crate owns the native network configuration, its validation and
//! compilation onto the MeshVia gateway runtime, Clash / subscription import,
//! per-application policy and identity, platform observation, safe process
//! management and traffic accounting. The proxy data plane itself stays in
//! `meshvia-gateway`; this crate never opens a competing rule engine.

pub mod ai;
pub mod apps;
pub mod builtin;
pub mod clash;
pub mod coexistence;
pub mod compile;
pub mod config;
pub mod diagnosis;
pub mod dns;
pub mod error;
pub mod import;
pub mod native_tun;
pub mod network_inventory;
pub mod observer;
pub mod outline;
mod probe;
pub mod processes;
pub mod route_coordinator;
pub mod secret;
pub mod service;
pub mod store;
pub mod subscription;
#[cfg(unix)]
#[path = "transparent.rs"]
pub mod transparent;
#[cfg(not(unix))]
#[path = "transparent_stub.rs"]
pub mod transparent;
pub mod util;

pub use config::*;
pub use error::{NetworkError, NetworkResult};
pub use meshvia_gateway::runtime::GatewayState;
