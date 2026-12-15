//! Host-managed MCP servers for external ACP harnesses (a port of Orca's
//! `mcp-servers`).
//!
//! One list per host says which MCP servers a session gets, for which
//! harnesses and workspaces. A server with saved headers, or one Autonomics
//! signs in to itself, and a command server Autonomics runs once for every
//! session, reach a harness only through Autonomics's loopback relay with a
//! grant token: no saved value ever reaches the harness's argv, environment
//! or config files. A harness's own MCP config files are read so a server of
//! Autonomics's never shadows one the user already has, and — for the four
//! harnesses whose CLI reads only its own file — kept in that file under the
//! user's consent.

pub mod agent_configs;
pub mod antigravity;
pub mod config_file;
pub mod credentials;
pub mod delivery;
pub mod file_entry;
pub mod file_sync;
pub mod host_list;
pub mod json_edit;
pub mod normalize;
pub mod oauth;
pub mod own_servers;
pub mod paste;
pub mod relay;
pub mod shared_process;
pub mod types;
pub mod yaml_lite;

pub use credentials::CredentialVault;
pub use types::*;
