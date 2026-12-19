//! Request state shared by all gateway handlers.

use std::sync::Arc;
use std::time::Instant;

use arc_swap::ArcSwapOption;
use runtime::SharedInfra;
use runtime::control::HostControl;
use tokio_util::sync::CancellationToken;

use crate::driver::ContextCache;
use crate::hub::EventHub;
use crate::server::mcp::McpServer;
use runtime::model_actor::ModelHandle;

/// Shared state for every gateway request handler. Cheap to clone —
/// everything inside is an Arc or a channel sender.
#[derive(Clone)]
pub struct GatewayState {
    #[cfg(unix)]
    pub(crate) remote_hosts: super::remote_hosts::RemoteHosts,
    pub hub: EventHub,
    pub contexts: ContextCache,
    pub control: HostControl,
    pub infra: SharedInfra,
    /// Independent external ACP harness & session manager.
    pub acp: Arc<acp::AcpManager>,
    pub(crate) acp_adapter_releases: Arc<super::acp_versions::AdapterReleases>,
    /// Shared Research Information Layer MCP server (serves `/mcp` and the
    /// loopback ACP relay `/mcp-relay/builtin/autonomics-research/mcp`).
    pub mcp: McpServer,
    /// Handle to the model actor (owns the app DB, the default model
    /// slot, and the ChatGPT OAuth flows).
    pub models: ModelHandle,
    /// The unified configuration database (`config.db`): the typed
    /// `runtime.*` sections behind `/api/v1/config`.
    pub config: Arc<autonomics_config::ConfigStore>,
    /// The daemon-wide default model slot, shared with every agent
    /// spawned without a model-specific override.
    pub model_slot: Arc<ArcSwapOption<agentik_sdk::model::Model>>,
    /// The bound API address, installed by the daemon after
    /// `api_server::server::start` returns — bind resolves only after
    /// the router (and this state) is built (`127.0.0.1:0` in tests
    /// binds an ephemeral port, so the pre-bind string is not the
    /// truth). Same install-later pattern as `model_slot`.
    pub addr: Arc<ArcSwapOption<String>>,
    pub started: Instant,
    pub shutdown: CancellationToken,
    pub version: &'static str,
}
