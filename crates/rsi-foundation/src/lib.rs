//! Shared persistence and workspace primitives for plugins and environments.

mod error;
mod gitrepo;
mod names;
pub mod report;
pub mod toml;
pub mod workspace;

pub use error::{Error, Result};
pub use gitrepo::GitRepo;
pub use names::validate_plugin_name;
