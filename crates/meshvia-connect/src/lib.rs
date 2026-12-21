//! MeshVia P1 secure peer connectivity.
//!
//! This crate is portable Rust (no Tauri/WebView dependency). Platform-specific
//! secure storage and UTUN bridges live behind narrow interfaces and are
//! integrated by platform hosts.

pub mod identity;
pub mod lease;

pub mod voice;

pub mod wire;

pub mod noise;
pub mod platform;

pub mod trust;

pub mod candidates;

pub mod control;

pub mod control_plane;

pub mod endpoint_resolver;

pub mod relay;

pub mod relay_ticket;

pub mod wss;

pub mod connection;

/// OS-backed CSPRNG adapter shared by identity, Noise and tests.
///
/// rand_core 0.10 removed the old `OsRng` type; `getrandom::SysRng` is the
/// supported replacement. `UnwrapErr` adapts its fallible `TryRng` surface to
/// the infallible RNG traits expected by the dalek crates, preserving the
/// previous "OS randomness failure is fatal" behaviour.
pub fn os_rng() -> getrandom::rand_core::UnwrapErr<getrandom::SysRng> {
    getrandom::rand_core::UnwrapErr(getrandom::SysRng)
}
