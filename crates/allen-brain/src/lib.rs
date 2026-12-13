//! Typed Rust SDK for Allen Brain cell type resources.

pub mod client;
pub mod error;
pub mod types;

pub use client::{
    AllenBrainClient, DEFAULT_API_ENDPOINT, DEFAULT_TAXONOMY_INDEX_URL, parse_taxonomy_references,
};
pub use error::{AllenBrainError, Result};
