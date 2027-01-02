//! MuxLayer Cleanup Center core library.
//!
//! Pure safe Rust (`unsafe_code = "forbid"` via the workspace lints). No Tauri,
//! no UI, no database: scanning, protection, planning and the fd-relative
//! executor live here and are tested against real temporary directories.

// FFI (macOS getattrlistbulk) is isolated in `inventory::macos`.
#![deny(unsafe_code)]

pub mod access;
pub mod accounting;
pub mod candidates;
pub mod app;
pub mod disk;
pub mod dupes;
pub mod ecosystem;
pub mod execute;
pub mod fileops;
pub mod fs_safety;
pub mod fsmeta;
pub mod inventory;
pub mod inventory_source;
pub mod large;
pub mod plan;
pub mod platform;
pub mod plist_min;
pub mod proc;
pub mod protection;
pub mod rules;
pub mod rustmod;
pub mod rustunits;
pub mod scan;
pub mod scope;
pub mod snapshot;
pub mod startup;
pub mod tree;
pub mod types;
pub mod util;
pub mod worktree;
pub mod worktree_remove;
