//! Typed Rust SDK for CZ CELLxGENE Discover.

pub mod client;
pub mod error;
pub mod types;

pub use client::{CellxgeneClient, DEFAULT_ENDPOINT};
pub use error::{CellxgeneError, Result};
pub use types::{Collection, CollectionDetail, Dataset, DatasetAsset, DatasetFilter};
