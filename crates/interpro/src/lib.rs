//! Typed Rust SDK for the InterPro REST API.

pub mod client;
pub mod error;
pub mod format;
pub mod types;

pub use client::InterProClient;
pub use error::{InterProError, Result};
