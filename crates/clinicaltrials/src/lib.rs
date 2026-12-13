//! Typed Rust SDK for the ClinicalTrials.gov v2 API.

pub mod client;
pub mod error;
pub mod format;
pub mod types;

pub use client::ClinicalTrialsClient;
pub use error::{ClinicalTrialsError, Result};
