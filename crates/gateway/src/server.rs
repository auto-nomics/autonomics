//! The gateway's axum server: agent control surface, hydration queries,
//! storage access, model-config API, and the SSE event stream.

mod acp;
mod acp_git;
mod acp_mcp_skills;
mod acp_native;
mod acp_runners;
mod acp_usage;
pub(crate) mod acp_versions;
mod acp_workspaces;
mod agents;
mod auth;
mod config;
mod context;
mod datalake;
mod docs;
mod error;
mod events;
mod gui;
mod hydration;
mod lifecycle;
pub(crate) mod mcp;
pub(crate) mod mcp_relay;
mod model_config;
#[cfg(unix)]
pub(crate) mod remote_hosts;
mod router;
mod settings;
mod state;
mod storage;

pub use error::GatewayError;
pub use router::{api_router, router_with_bib};
pub use state::GatewayState;
