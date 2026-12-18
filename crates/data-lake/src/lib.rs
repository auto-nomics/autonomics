//! Lightweight cross-machine research data lake.
//!
//! Logical assets and versions are separate from their physical replicas on
//! local disks, lab servers and HPC clusters. Remote operations rely only on
//! the host's OpenSSH and rsync CLIs.

pub mod error;
pub mod remote;
pub mod search;
pub mod service;
pub mod storage;
pub mod types;

pub use error::{Error, Result};
pub use remote::RemoteTools;
pub use service::DataLake;
pub use types::*;
