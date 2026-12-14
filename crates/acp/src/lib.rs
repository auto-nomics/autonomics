//! Independent ACP (Agent Client Protocol v1) subsystem for Autonomics ARE.
//!
//! Manages all Orca-supported external ACP harnesses (36 built-in presets +
//! live Official ACP Registry import), independent Turso persistence (`acp.db`),
//! full-duplex stdio JSON-RPC sessions, `authenticate` handshake, per-harness
//! wire permission-mode sync, interactive Decision Gates, live config/mode/model
//! switching, and local HTTP MCP injection.

pub mod client;
pub mod error;
pub mod manager;
pub mod presets;
pub mod protocol;
pub mod registry;
pub mod storage;
pub mod types;

pub use error::{AcpError, Result};
pub use manager::{AcpManager, McpEndpointConfig, TrackedTurn};
pub use storage::AcpStorage;
pub use types::*;
