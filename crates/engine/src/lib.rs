//! Local-first engine for MeirAI Lens.
//!
//! The engine has no Tauri or UI dependencies: scanning, metadata adapters,
//! the SQLite catalog, search, and thumbnail generation can all be tested and
//! benchmarked headlessly.

pub use rusqlite;

pub mod db;
pub mod generator;
pub mod index;
pub mod metadata;
pub mod model;
pub mod search;
pub mod sys;
pub mod thumbs;
pub mod watcher;
