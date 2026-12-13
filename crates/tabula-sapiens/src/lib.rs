//! Typed Rust SDK for Tabula Sapiens releases.

pub mod client;
pub mod error;
pub mod types;

pub use client::{DEFAULT_API_ENDPOINT, DEFAULT_ARTICLE_ID, TabulaSapiensClient};
pub use error::{Result, TabulaSapiensError};
