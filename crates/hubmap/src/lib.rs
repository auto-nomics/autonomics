//! Typed Rust SDK for HuBMAP.

pub mod client;
pub mod error;
pub mod types;

pub use client::{DEFAULT_ENTITY_ENDPOINT, DEFAULT_SEARCH_ENDPOINT, HubmapClient};
pub use error::{HubmapError, Result};
