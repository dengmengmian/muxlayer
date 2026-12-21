//! Windows Wintun/Service host for MeshVia P0.
//!
//! This crate only contains real OS integration under `cfg(windows)`. The
//! Wintun driver DLL is not vendored; distribution is gated on the licence
//! review recorded in ADR-0004.

#[cfg(windows)]
mod host;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
pub use host::WintunHost;

#[cfg(not(windows))]
/// The Windows host is a Windows-only component.
pub fn unsupported() -> &'static str {
    "meshvia-windows-host is only available on Windows"
}
