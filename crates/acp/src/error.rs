//! Error types for the independent ACP harness/session subsystem.

use thiserror::Error;

#[derive(Debug, Clone, Error)]
pub enum AcpError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("session is busy: {0}")]
    Busy(String),

    #[error("process error: {0}")]
    Process(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("timeout: {0}")]
    Timeout(String),

    #[error("cancelled")]
    Cancelled,

    #[error("storage error: {0}")]
    Storage(String),

    /// A host MCP server operation refused with one of the typed codes the
    /// GUI and the `autonomics mcp` CLI act on (Orca's `McpServersError`).
    #[error("{message}")]
    Mcp {
        code: crate::mcp::types::McpErrorCode,
        message: String,
    },
}

pub type Result<T> = std::result::Result<T, AcpError>;
