//! Research: a plan tree, the service that stores it, and its errors.

mod core;
mod error;
mod service;
#[cfg(test)]
pub(crate) mod testing;

pub use core::Research;
pub use error::Error;
pub use service::ResearchService;
