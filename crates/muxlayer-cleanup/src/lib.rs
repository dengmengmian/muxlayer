//! MuxLayer Cleanup Center core library.
//!
//! Pure safe Rust (`unsafe_code = "forbid"` via the workspace lints). No Tauri,
//! no UI, no database: scanning, protection, planning and the fd-relative
//! executor live here and are tested against real temporary directories.

#![forbid(unsafe_code)]

pub mod accounting;
pub mod ecosystem;
pub mod execute;
pub mod fs_safety;
pub mod plan;
pub mod platform;
pub mod proc;
pub mod protection;
pub mod rustmod;
pub mod rustunits;
pub mod scan;
pub mod tree;
pub mod types;
pub mod worktree;
pub mod worktree_remove;
