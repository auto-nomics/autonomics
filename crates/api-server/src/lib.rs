//! Local HTTP API server for the Autonomics gateway daemon.
//!
//! The server is a small composable Axum host. Feature modules provide route
//! tables, while this crate owns aggregation and the daemon process lifecycle.
//! Bibliography management is the first module; future REST modules can be
//! mounted without changing startup behavior.

pub mod bib;
pub mod bib_openapi;
mod cache_control;
pub mod deck;
mod discovery;
mod rss;
pub mod server;
pub mod wiki;
pub mod wiki_openapi;

pub use server::{
    DEFAULT_HTTP_API_ADDR, HttpServerHandle, api_router, api_router_with_auth, start,
};

pub mod visualization;

mod bioart;
mod bioicons;
mod visualization_assets;

mod bib_transfer;
mod bib_transfer_parser;

mod manuscripts;
