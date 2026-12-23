//! Core library for the open-garden email client manager.
#![forbid(unsafe_code)]

pub use rusqlite;
pub mod mirror;
pub mod store;
pub mod theme;
