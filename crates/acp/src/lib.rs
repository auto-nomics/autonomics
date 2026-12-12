//! Independent ACP (Agent Client Protocol v1) subsystem for Autonomics ARE.
//!
//! Manages external agent harnesses (`claude-agent-acp`, `codex-acp`, `dsh`,
//! `opencode`, `gemini`, custom/SSH commands), independent Turso persistence
//! (`acp.db`), full-duplex stdio JSON-RPC sessions, permission Decision Gates,
//! live config/mode switching, and local HTTP MCP injection.

pub mod client;
pub mod error;
pub mod manager;
pub mod presets;
pub mod protocol;
pub mod storage;
pub mod types;

pub use error::{AcpError, Result};
pub use manager::{AcpManager, McpEndpointConfig};
pub use storage::AcpStorage;
pub use types::*;
