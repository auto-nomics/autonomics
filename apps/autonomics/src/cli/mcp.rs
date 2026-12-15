//! CLI arguments for `autonomics mcp` bridge subcommands.

use clap::{Args, Subcommand};

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub action: McpAction,
}

#[derive(Debug, Subcommand)]
pub enum McpAction {
    /// Bridge a host-managed MCP server from the running Autonomics daemon to
    /// stdio (used by file-synced CLI harnesses: Grok, Cursor, Droid, Antigravity).
    Connect(McpConnectArgs),

    /// Transparent stdio MCP bridge for wrapped Antigravity stdio servers
    /// (reads target command/args/env from `AUTONOMICS_MCP_STDIO_TARGET[_N]`
    /// or trailing positional arguments, normalizing `tools/list` schemas).
    StdioBridge(McpStdioBridgeArgs),
}

#[derive(Debug, Args)]
pub struct McpConnectArgs {
    /// Host MCP server ID to connect to.
    pub server_id: String,

    /// Calling agent slug (`grok`, `cursor`, `droid`, `antigravity`).
    #[arg(long)]
    pub agent: String,

    /// Optional workspace key override (defaults to current working directory).
    #[arg(long)]
    pub workspace: Option<String>,
}

#[derive(Debug, Args)]
pub struct McpStdioBridgeArgs {
    /// Optional fallback command and arguments when `AUTONOMICS_MCP_STDIO_TARGET`
    /// is not set in the environment.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub command: Vec<String>,
}
