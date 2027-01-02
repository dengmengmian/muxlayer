//! Cleanup Center desktop adapter: Tauri commands/events, SQLite persistence,
//! scan/plan lifecycle and platform helpers. Core logic lives in
//! `crates/muxlayer-cleanup`.

pub mod apps_api;
pub mod commands;
pub mod diskj;
pub mod dupesj;
pub mod events;
pub mod fileplans;
pub mod global_candidates;
pub mod largej;
pub mod manager;
pub mod overview;
pub mod platform;
pub mod scope_api;
pub mod shared;
pub mod unified;
pub mod smart_api;
pub mod startupj;
pub mod store;

pub use manager::CleanupManager;
