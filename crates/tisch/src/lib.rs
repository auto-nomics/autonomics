//! Rust SDK for TISCH2.

pub mod client;
pub mod error;
pub mod types;

pub use client::{DEFAULT_ENDPOINT, TischClient};
pub use error::{Result, TischError};
