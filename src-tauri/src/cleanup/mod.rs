//! Cleanup Center desktop adapter: Tauri commands/events, SQLite persistence,
//! scan/plan lifecycle and platform helpers. Core logic lives in
//! `crates/muxlayer-cleanup`.

pub mod commands;
pub mod events;
pub mod manager;
pub mod platform;
pub mod store;

pub use manager::CleanupManager;
