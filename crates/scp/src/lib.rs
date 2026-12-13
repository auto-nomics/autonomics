//! Typed Rust SDK for the Broad Single Cell Portal.

pub mod client;
pub mod error;
pub mod types;

pub use client::{DEFAULT_ENDPOINT, ScpClient};
pub use error::{Result, ScpError};
