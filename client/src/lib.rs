//! Core library for the open-garden email client manager.
#![forbid(unsafe_code)]

pub use rusqlite;
pub mod accounts;
pub mod adblock;
pub mod brands;
pub mod draftsync;
pub mod trust;
pub mod compose;
pub mod dates;
pub mod eject;
pub mod limits;
pub mod mirror;
pub mod paths;
pub mod prefs;
pub mod quotes;
pub mod reader;
pub mod store;
pub mod text;
pub mod theme;
