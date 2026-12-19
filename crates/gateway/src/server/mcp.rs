//! Research Information Layer MCP (Model Context Protocol) server surface at
//! `/mcp` and `/mcp-relay/builtin/autonomics-research/mcp`.
//!
//! Exposes a policy-gated Knowledge System tool surface (Wiki + Bibliography)
//! over Streamable HTTP JSON-RPC 2.0 with standard MCP `2025-03-26`
//! `ToolAnnotations` so external clients and ACP harnesses can apply their own
//! read vs. write/destructive permission prompts:
//!
//! - **`read_only` (default)**: Read-only Wiki & Bibliography queries plus
//!   append-only `wiki_attach_artifact`. `literature_search` also sits here:
//!   it reaches external databases but never writes to the library.
//! - **`curate`**: Adds reversible/versioned Wiki curation (`wiki_create`,
//!   `wiki_update`, `wiki_edit`, `wiki_patch`, `wiki_delete`/`wiki_restore`,
//!   `wiki_restore_version`, 2D canvas cell/edge/layout tools, image/demo/
//!   excalidraw attachments) and Bibliography curation
//!   (`literature_import`, `literature_import_manual`,
//!   collections without `erase`, notes, full-text requests, soft-delete
//!   `bib_delete`, and inline-only `bib_export`).
//! - **`full`**: Adds irreversible cleanup (`wiki_detach`, `wiki_purge`,
//!   `bib_empty_trash`, and `bib_manage_collection(action="erase")`).
//!

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use acp::McpAccessMode;
use agentik_core::tools::{
    ProgressBuffer, ProgressLog, ToolContext, ToolRegistration, ToolRegistry,
};
use agentik_types::tools::{ToolInputSchema, ToolResult, ToolResultBlock, ToolResultContent};
use arc_swap::ArcSwap;
use autonomics_config::RuntimeMcpConfig;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use runtime::SharedInfra;
use serde_json::{Value, json};
use wiki::artifacts::ArtifactStore;

/// Default agent attribution recorded when direct `/mcp` callers attach artifacts.
pub const MCP_AGENT_ID: &str = "acp-mcp";

/// Latest MCP protocol version advertised by this server.
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Older MCP protocol versions accepted transparently during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];

/// Hard upper bound enforced by Axum before the live `runtime.mcp.max_body_mb`
/// check runs in the handler.
pub const MCP_MAX_BODY_HARD_LIMIT_BYTES: usize = 128 * 1024 * 1024;

/// Knowledge subsystem domain owning a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpDomain {
    Wiki,
    Bibliography,
    DataLake,
    Browser,
}

/// Minimum access tier required to list and invoke a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpTier {
    ReadOnly,
    Curate,
    Full,
}

/// MCP `2025-03-26` `ToolAnnotations` hints surfaced in `tools/list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpToolAnnotations {
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

impl McpToolAnnotations {
    const fn read_only() -> Self {
        Self {
            read_only_hint: true,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        }
    }

    const fn new(
        read_only_hint: bool,
        destructive_hint: bool,
        idempotent_hint: bool,
        open_world_hint: bool,
    ) -> Self {
        Self {
            read_only_hint,
            destructive_hint,
            idempotent_hint,
            open_world_hint,
        }
    }

    fn to_json(self) -> Value {
        json!({
            "readOnlyHint": self.read_only_hint,
            "destructiveHint": self.destructive_hint,
            "idempotentHint": self.idempotent_hint,
            "openWorldHint": self.open_world_hint,
        })
    }
}

/// Policy and annotation metadata attached to every registered MCP tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpToolMeta {
    pub domain: McpDomain,
    pub tier: McpTier,
    pub annotations: McpToolAnnotations,
}

/// Resolved per-request authorization policy governing `tools/list`,
/// `tools/call`, and `initialize.instructions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveMcpPolicy {
    pub mode: McpAccessMode,
    pub enable_wiki_write: bool,
    pub enable_bib_write: bool,
    citation_verification: bool,
}

impl EffectiveMcpPolicy {
    pub fn from_config(cfg: &RuntimeMcpConfig) -> Self {
        Self {
            mode: McpAccessMode::parse(&cfg.access_mode),
            enable_wiki_write: cfg.enable_wiki_write,
            enable_bib_write: cfg.enable_bib_write,
            citation_verification: false,
        }
    }

    pub fn for_session(session_mode: McpAccessMode, cfg: &RuntimeMcpConfig) -> Self {
        Self {
            mode: session_mode,
            enable_wiki_write: cfg.enable_wiki_write,
            enable_bib_write: cfg.enable_bib_write,
            citation_verification: false,
        }
    }

    /// Limit an ACP citation-verification session to local evidence reads.
    pub fn restrict_to_citation_verification(mut self) -> Self {
        self.citation_verification = true;
        self
    }

    pub fn domain_write_enabled(self, domain: McpDomain) -> bool {
        if self.citation_verification {
            return false;
        }
        match domain {
            McpDomain::Wiki => self.enable_wiki_write,
            McpDomain::Bibliography => self.enable_bib_write,
            McpDomain::DataLake => false,
            McpDomain::Browser => false,
        }
    }

    pub fn allows_tool(self, name: &str, meta: McpToolMeta) -> bool {
        if self.citation_verification {
            return meta.tier == McpTier::ReadOnly
                && meta.annotations.read_only_hint
                && !meta.annotations.open_world_hint
                && matches!(
                    name,
                    "wiki_search"
                        | "wiki_get"
                        | "bib_resolve_citekeys"
                        | "bib_get_article"
                        | "bib_search_library"
                );
        }
        match meta.tier {
            McpTier::ReadOnly => true,
            McpTier::Curate => {
                self.mode.rank() >= McpAccessMode::Curate.rank()
                    && self.domain_write_enabled(meta.domain)
            }
            McpTier::Full => {
                self.mode == McpAccessMode::Full && self.domain_write_enabled(meta.domain)
            }
        }
    }

    pub fn allows_destructive(self, domain: McpDomain) -> bool {
        self.mode == McpAccessMode::Full && self.domain_write_enabled(domain)
    }

    pub fn any_write_enabled(self) -> bool {
        !self.citation_verification
            && self.mode.rank() >= McpAccessMode::Curate.rank()
            && (self.enable_wiki_write || self.enable_bib_write)
    }
}

const DESKTOP_BROWSER_META: McpToolMeta = McpToolMeta {
    domain: McpDomain::Browser,
    tier: McpTier::ReadOnly,
    annotations: McpToolAnnotations::new(false, false, false, true),
};

/// Shared MCP handler state built once at gateway startup from [`SharedInfra`].
#[derive(Clone)]
pub struct McpServer {
    registry: Arc<ToolRegistry>,
    meta: Arc<HashMap<String, McpToolMeta>>,
    artifact_store: Option<ArtifactStore>,
    config: Arc<ArcSwap<RuntimeMcpConfig>>,
    state_dir: std::path::PathBuf,
    version: &'static str,
}

impl McpServer {
    /// Assemble the Knowledge System MCP surface from daemon-wide shared
    /// infrastructure and initial `runtime.mcp` configuration.
    pub fn from_infra(
        infra: &SharedInfra,
        initial_config: RuntimeMcpConfig,
        version: &'static str,
    ) -> Self {
        let mut registrations: Vec<ToolRegistration> = Vec::new();
        let mut meta: HashMap<String, McpToolMeta> = HashMap::new();

        let mut push_group = |tools: Vec<ToolRegistration>, domain: McpDomain, tier: McpTier| {
            for tool in tools {
                let name = tool.definition.name.clone();
                let annotations = annotations_for_tool(&name, tier);
                meta.insert(
                    name,
                    McpToolMeta {
                        domain,
                        tier,
                        annotations,
                    },
                );
                registrations.push(tool);
            }
        };

        // Wiki read-only + append-only artifact provenance.
        push_group(
            wiki::tools::wiki_read_registrations(Arc::clone(&infra.wiki)),
            McpDomain::Wiki,
            McpTier::ReadOnly,
        );
        let artifact_store = infra.wiki.artifact_store().cloned();
        if let Some(store) = artifact_store.as_ref() {
            push_group(
                vec![wiki::tools::artifact_registration(store, MCP_AGENT_ID)],
                McpDomain::Wiki,
                McpTier::ReadOnly,
            );
        }
        // Wiki curation & irreversible cleanup.
        push_group(
            wiki::tools::wiki_curate_registrations(Arc::clone(&infra.wiki)),
            McpDomain::Wiki,
            McpTier::Curate,
        );
        push_group(
            wiki::tools::wiki_destructive_registrations(Arc::clone(&infra.wiki)),
            McpDomain::Wiki,
            McpTier::Full,
        );

        // Bibliography read-only, curation, & irreversible cleanup.
        push_group(
            bib_base::bib_read_registrations(Arc::clone(&infra.bib)),
            McpDomain::Bibliography,
            McpTier::ReadOnly,
        );
        push_group(
            bib_base::bib_curate_registrations(Arc::clone(&infra.bib)),
            McpDomain::Bibliography,
            McpTier::Curate,
        );
        push_group(
            bib_base::bib_destructive_registrations(Arc::clone(&infra.bib)),
            McpDomain::Bibliography,
            McpTier::Full,
        );

        // Data lake read-only discovery: locations, search, inspect.
        push_group(
            runtime::datalake_tools::datalake_read_registrations(
                Arc::clone(&infra.datalake),
                Some(Arc::clone(&infra.wiki)),
            ),
            McpDomain::DataLake,
            McpTier::ReadOnly,
        );

        let mut registry = ToolRegistry::new();
        registry
            .register_all(registrations)
            .expect("MCP research information-layer tool names must be unique");

        debug_assert!(
            registry
                .definitions()
                .iter()
                .all(|def| meta.contains_key(&def.name)),
            "every MCP tool must have policy & annotation metadata"
        );

        Self {
            registry: Arc::new(registry),
            meta: Arc::new(meta),
            artifact_store,
            config: Arc::new(ArcSwap::from_pointee(initial_config)),
            state_dir: infra.state_dir.clone(),
            version,
        }
    }

    /// Hot-reload the live `runtime.mcp` policy without restarting the daemon.
    pub fn apply_config(&self, next: RuntimeMcpConfig) {
        self.config.store(Arc::new(next));
    }

    /// Snapshot of the current live `runtime.mcp` configuration.
    pub fn config_snapshot(&self) -> Arc<RuntimeMcpConfig> {
        self.config.load_full()
    }

    /// Current effective payload limit in bytes.
    pub fn max_body_bytes(&self) -> usize {
        let mb = self.config.load().max_body_mb.clamp(1, 128) as usize;
        mb * 1024 * 1024
    }

    /// Effective policy for direct `/mcp` callers.
    pub fn direct_policy(&self) -> EffectiveMcpPolicy {
        EffectiveMcpPolicy::from_config(&self.config.load())
    }

    /// Verify that the installed evidence workflow's required tools are registered and allowed.
    pub(crate) fn preflight_citation_verification(&self) -> Result<(), String> {
        use acp::skills::system::{EVIDENCE_SKILL_ID, SYSTEM_SKILLS};

        let evidence = SYSTEM_SKILLS
            .iter()
            .find(|skill| skill.id == EVIDENCE_SKILL_ID)
            .ok_or_else(|| "Autonomics evidence skill is missing from the catalog".to_string())?;
        let config = self.config_snapshot();
        let policy = EffectiveMcpPolicy::for_session(McpAccessMode::ReadOnly, &config)
            .restrict_to_citation_verification();
        let missing: Vec<_> = evidence
            .required_tools
            .iter()
            .copied()
            .filter(|&name| {
                self.registry.get(name).is_none()
                    || !self
                        .meta
                        .get(name)
                        .is_some_and(|&meta| policy.allows_tool(name, meta))
            })
            .collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Citation verification requires these unavailable Research MCP tools: {}",
                missing.join(", ")
            ))
        }
    }

    /// Build the axum router mounted at `/mcp`.
    ///
    /// Per the MCP Streamable HTTP specification, `POST /mcp` serves JSON-RPC
    /// requests/notifications, `DELETE /mcp` acknowledges session teardown, and
    /// `GET /mcp` returns `405 Method Not Allowed` because this server does not
    /// open unsolicited server-to-client SSE streams.
    pub fn router(self) -> Router {
        Router::new()
            .route(
                "/mcp",
                post(handle_post)
                    .delete(handle_delete)
                    .get(handle_get_unsupported),
            )
            .layer(DefaultBodyLimit::max(MCP_MAX_BODY_HARD_LIMIT_BYTES))
            .with_state(self)
    }

    /// Dispatch a single JSON-RPC message for in-process callers (such as the
    /// loopback MCP relay serving `builtin/autonomics-research`) under an
    /// explicit per-session policy.
    pub async fn dispatch_rpc_with_policy(
        &self,
        msg: Value,
        policy: EffectiveMcpPolicy,
        caller_session_id: Option<&str>,
    ) -> Option<Value> {
        self.dispatch_single(msg, policy, caller_session_id)
            .await
            .map(|(resp, _)| resp)
    }

    /// Dispatch a single JSON-RPC message with the current direct `/mcp` policy.
    pub async fn dispatch_rpc(&self, msg: Value) -> Option<Value> {
        self.dispatch_rpc_with_policy(msg, self.direct_policy(), None)
            .await
    }

    async fn dispatch_single(
        &self,
        msg: Value,
        policy: EffectiveMcpPolicy,
        caller_session_id: Option<&str>,
    ) -> Option<(Value, Option<String>)> {
        let browser = caller_session_id
            .filter(|sid| !sid.is_empty() && !sid.starts_with("probe:"))
            .map(|sid| {
                ToolRegistration::from(runtime::host::desktop_browser::DesktopBrowserTool {
                    state_dir: self.state_dir.clone(),
                    agent: format!("acp:{sid}"),
                })
            });
        let Some(obj) = msg.as_object() else {
            return Some((
                rpc_error(Value::Null, -32600, "Invalid Request: expected JSON object"),
                None,
            ));
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return id.map(|req_id| {
                (
                    rpc_error(req_id, -32600, "Invalid Request: missing `method`"),
                    None,
                )
            });
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        // JSON-RPC notifications carry no `id` and receive no response body.
        let req_id = id?;

        match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(MCP_PROTOCOL_VERSION);
                let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                    requested
                } else {
                    MCP_PROTOCOL_VERSION
                };
                let session_id = uuid::Uuid::new_v4().to_string();
                let result = json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                    },
                    "serverInfo": {
                        "name": "autonomics-research-mcp",
                        "version": self.version,
                    },
                    "instructions": instructions_for_policy(policy),
                });
                Some((rpc_ok(req_id, result), Some(session_id)))
            }
            "ping" => Some((rpc_ok(req_id, json!({})), None)),
            "tools/list" => {
                let registry_tools = self.registry.definitions().into_iter().filter_map(|def| {
                    let tool_meta = self.meta.get(&def.name).copied()?;
                    policy
                        .allows_tool(&def.name, tool_meta)
                        .then_some((def, tool_meta))
                });
                let browser_tools = browser
                    .iter()
                    .filter(|tool| policy.allows_tool(&tool.definition.name, DESKTOP_BROWSER_META))
                    .map(|tool| (tool.definition.clone(), DESKTOP_BROWSER_META));
                let tools: Vec<Value> = registry_tools
                    .chain(browser_tools)
                    .map(|(def, tool_meta)| {
                        json!({
                            "name": def.name,
                            "description": def.description,
                            "inputSchema": tool_input_schema_to_json(&def.input_schema),
                            "annotations": tool_meta.annotations.to_json(),
                        })
                    })
                    .collect();
                Some((rpc_ok(req_id, json!({ "tools": tools })), None))
            }
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Some((
                        rpc_error(req_id, -32602, "Invalid params: missing tool `name`"),
                        None,
                    ));
                };
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| json!({}));
                let call_result = self
                    .call_tool(name, arguments, policy, caller_session_id, browser.as_ref())
                    .await;
                Some((rpc_ok(req_id, call_result), None))
            }
            other => Some((
                rpc_error(req_id, -32601, &format!("Method not found: `{other}`")),
                None,
            )),
        }
    }

    async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        policy: EffectiveMcpPolicy,
        caller_session_id: Option<&str>,
        browser: Option<&ToolRegistration>,
    ) -> Value {
        let browser_registration = browser.filter(|tool| tool.definition.name == name);
        let Some(registration) = browser_registration.or_else(|| self.registry.get(name)) else {
            let mut available = self.allowed_tool_names(policy);
            if let Some(tool) = browser
                && policy.allows_tool(&tool.definition.name, DESKTOP_BROWSER_META)
            {
                available.push(tool.definition.name.clone());
            }
            return mcp_tool_error(format!(
                "Unknown tool '{name}'. Available tools: {}",
                available.join(", ")
            ));
        };

        let tool_meta = if browser_registration.is_some() {
            Some(DESKTOP_BROWSER_META)
        } else {
            self.meta.get(name).copied()
        };
        let Some(tool_meta) = tool_meta else {
            return mcp_tool_error(format!(
                "Tool '{name}' is not authorized on this MCP surface."
            ));
        };

        if !policy.allows_tool(name, tool_meta) {
            return mcp_tool_error(denial_message(name, tool_meta, policy));
        }

        // Guard irreversible `bib_manage_collection(action="erase")` in curate mode.
        if name == "bib_manage_collection"
            && arguments
                .get("action")
                .and_then(Value::as_str)
                .is_some_and(|a| a.trim().eq_ignore_ascii_case("erase"))
            && !policy.allows_destructive(McpDomain::Bibliography)
        {
            return mcp_tool_error(
                "bib_manage_collection(action=\"erase\") permanently erases collections and \
                 requires MCP access mode `full`. Use action=\"trash\" for reversible soft-delete \
                 in `curate` mode."
                    .to_string(),
            );
        }

        // Attribute `wiki_attach_artifact` to the calling ACP session when known.
        let implementation = if name == "wiki_attach_artifact"
            && let Some(sid) =
                caller_session_id.filter(|s| !s.is_empty() && !s.starts_with("probe:"))
            && let Some(store) = self.artifact_store.as_ref()
        {
            wiki::tools::artifact_registration(store, &format!("acp:{sid}")).implementation
        } else {
            Arc::clone(&registration.implementation)
        };

        if let Err(error) = implementation.validate_input(&arguments) {
            return mcp_tool_error(format!("validation failed: {error}"));
        }

        let output: ProgressBuffer = Arc::new(std::sync::Mutex::new(ProgressLog::new()));
        let ctx = ToolContext {
            output: Some(output),
            metadata: Arc::new(std::sync::Mutex::new(Value::Null)),
            session: None,
            invoker: None,
        };

        let timeout = Duration::from_secs(implementation.timeout_seconds().clamp(5, 300));
        let outcome = match tokio::time::timeout(
            timeout,
            implementation.execute_with_context(arguments, &ctx),
        )
        .await
        {
            Ok(Ok(result)) => {
                let is_err = result.is_error.unwrap_or(false);
                (tool_result_to_mcp(result), !is_err)
            }
            Ok(Err(error)) => (
                mcp_tool_error(format!("tool '{name}' failed: {error}")),
                false,
            ),
            Err(_) => (
                mcp_tool_error(format!(
                    "tool '{name}' timed out after {}s",
                    timeout.as_secs()
                )),
                false,
            ),
        };

        if !tool_meta.annotations.read_only_hint {
            tracing::info!(
                tool = name,
                domain = ?tool_meta.domain,
                tier = ?tool_meta.tier,
                session = caller_session_id.unwrap_or("direct"),
                ok = outcome.1,
                "mcp knowledge write tool executed"
            );
        }

        outcome.0
    }

    fn allowed_tool_names(&self, policy: EffectiveMcpPolicy) -> Vec<String> {
        self.registry
            .definitions()
            .into_iter()
            .filter(|def| {
                self.meta
                    .get(&def.name)
                    .copied()
                    .is_some_and(|m| policy.allows_tool(&def.name, m))
            })
            .map(|d| d.name)
            .collect()
    }
}

fn annotations_for_tool(name: &str, tier: McpTier) -> McpToolAnnotations {
    match name {
        // Wiki append-only provenance
        "wiki_attach_artifact" => McpToolAnnotations::new(false, false, false, false),
        // Wiki curation
        "wiki_create"
        | "wiki_restore_version"
        | "wiki_edit"
        | "wiki_patch"
        | "wiki_attach_image"
        | "wiki_attach_demo"
        | "wiki_patch_demo"
        | "wiki_attach_excalidraw"
        | "wiki_patch_excalidraw" => McpToolAnnotations::new(false, false, false, false),
        "wiki_update" | "wiki_restore" | "wiki_write_edge" | "wiki_layout_canvas" => {
            McpToolAnnotations::new(false, false, true, false)
        }
        "wiki_delete" => McpToolAnnotations::new(false, true, true, false),
        "wiki_write_cell" => McpToolAnnotations::new(false, true, false, false),
        // Wiki destructive
        "wiki_detach" | "wiki_purge" => McpToolAnnotations::new(false, true, true, false),
        // Bibliography read tier: external lookup, no library writes.
        "literature_search" => McpToolAnnotations::new(true, false, true, true),
        "literature_import" => McpToolAnnotations::new(false, false, true, true),
        "literature_import_manual"
        | "bib_add_to_collection"
        | "bib_remove_from_collection"
        | "bib_request_fulltext" => McpToolAnnotations::new(false, false, true, false),
        "bib_create_collection" | "bib_add_note" => {
            McpToolAnnotations::new(false, false, false, false)
        }
        "bib_manage_collection" => McpToolAnnotations::new(false, true, false, false),
        "bib_delete" => McpToolAnnotations::new(false, true, true, false),
        "bib_export" => McpToolAnnotations::new(true, false, true, false),
        // Bibliography destructive
        "bib_empty_trash" => McpToolAnnotations::new(false, true, true, false),
        // Default for all ReadOnly tools
        _ if tier == McpTier::ReadOnly => McpToolAnnotations::read_only(),
        _ if tier == McpTier::Full => McpToolAnnotations::new(false, true, true, false),
        _ => McpToolAnnotations::new(false, false, false, false),
    }
}

fn denial_message(name: &str, meta: McpToolMeta, policy: EffectiveMcpPolicy) -> String {
    if policy.citation_verification {
        return format!("Tool '{name}' is unavailable during citation verification.");
    }
    let required_tier = match meta.tier {
        McpTier::ReadOnly => "read_only",
        McpTier::Curate => "curate",
        McpTier::Full => "full",
    };
    let domain_label = match meta.domain {
        McpDomain::Wiki => ("Wiki", "runtime.mcp.enable_wiki_write"),
        McpDomain::Bibliography => ("Bibliography", "runtime.mcp.enable_bib_write"),
        McpDomain::DataLake => ("Data Lake", "runtime.mcp"),
        McpDomain::Browser => ("Desktop browser", "runtime.mcp"),
    };
    if !policy.domain_write_enabled(meta.domain) && meta.tier != McpTier::ReadOnly {
        format!(
            "Tool '{name}' is disabled because {} MCP writes are turned off ({}).",
            domain_label.0, domain_label.1
        )
    } else {
        format!(
            "Tool '{name}' requires MCP access mode `{required_tier}` (current mode: `{}`). \
             Enable `{required_tier}` in MCP Settings (runtime.mcp.access_mode) or on the ACP \
             session/harness to allow knowledge writes.",
            policy.mode.as_str()
        )
    }
}

fn instructions_for_policy(policy: EffectiveMcpPolicy) -> String {
    if policy.citation_verification {
        return concat!(
            "Verify citations using local Autonomics evidence. Use wiki_search and wiki_get ",
            "to find the Wiki claim, bib_resolve_citekeys to resolve citations, and ",
            "bib_get_article or bib_search_library to review the local bibliography. ",
            "Identify unresolved references and report which evidence you inspected."
        )
        .to_string();
    }
    if !policy.any_write_enabled() {
        return "Autonomics Research Information Layer MCP server (read-only mode). \
                Use wiki_* tools to search and read curated Wiki entries/canvases, \
                bib_* tools to search local literature and resolve citekeys, \
                literature_search to query external databases (PubMed, OpenAlex, \
                arXiv, Crossref, Semantic Scholar; results are not saved to the \
                library), and wiki_attach_artifact to register generated figures, tables, \
                or scripts back into a Wiki entry. \
                Local PDFs are text-extracted automatically: bib_search_library and \
                bib_get_article return the host file paths (`pdf_path`, \
                `extracted_text_path`) — read them with your own file tools \
                instead of re-extracting."
            .to_string();
    }

    let mut parts = vec![format!(
        "Autonomics Research Information Layer MCP server ({} mode).",
        policy.mode.as_str()
    )];
    if policy.enable_wiki_write {
        parts.push(
            "Wiki curation is enabled: read entries with wiki_get first, pass expected_revision \
             when editing (wiki_edit/wiki_patch/wiki_write_cell), and prefer reversible \
             wiki_delete over permanent purge."
                .to_string(),
        );
    }
    if policy.enable_bib_write {
        parts.push(
            "Bibliography curation is enabled: use literature_search + literature_import (or \
             literature_import_manual) to add articles and obtain stable [@citekey] handles, \
             organize via bib_*_collection/bib_add_note, and omit output_path on bib_export for \
             inline citation output."
                .to_string(),
        );
    }
    if policy.mode == McpAccessMode::Full {
        parts.push(
            "Full maintenance mode is active: destructive cleanup tools (wiki_purge, wiki_detach, \
             bib_empty_trash, bib_manage_collection erase) are unlocked — double-check scope \
             before invoking them."
                .to_string(),
        );
    }
    parts.join(" ")
}

async fn handle_post(
    State(server): State<McpServer>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let limit = server.max_body_bytes();
    if body.len() > limit {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            axum::Json(rpc_error(
                Value::Null,
                -32600,
                &format!(
                    "Request payload ({} bytes) exceeds runtime.mcp.max_body_mb limit ({limit} bytes)",
                    body.len()
                ),
            )),
        )
            .into_response();
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(val) => val,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(rpc_error(
                    Value::Null,
                    -32700,
                    &format!("Parse error: {err}"),
                )),
            )
                .into_response();
        }
    };

    let policy = server.direct_policy();
    let mut session_header = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    match payload {
        Value::Array(items) => {
            if items.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(rpc_error(
                        Value::Null,
                        -32600,
                        "Invalid Request: empty JSON-RPC batch",
                    )),
                )
                    .into_response();
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some((resp, new_sid)) = server.dispatch_single(item, policy, None).await {
                    if let Some(sid) = new_sid {
                        session_header = Some(sid);
                    }
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                return StatusCode::ACCEPTED.into_response();
            }
            build_json_response(Value::Array(responses), session_header)
        }
        single => match server.dispatch_single(single, policy, None).await {
            Some((resp, new_sid)) => {
                if let Some(sid) = new_sid {
                    session_header = Some(sid);
                }
                build_json_response(resp, session_header)
            }
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

async fn handle_delete() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn handle_get_unsupported() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

fn build_json_response(body: Value, session_id: Option<String>) -> Response {
    let mut response = (StatusCode::OK, axum::Json(body)).into_response();
    if let Some(sid) = session_id
        && let Ok(val) = HeaderValue::from_str(&sid)
    {
        response.headers_mut().insert("mcp-session-id", val);
    }
    response
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

fn tool_input_schema_to_json(schema: &ToolInputSchema) -> Value {
    serde_json::to_value(schema).unwrap_or_else(|_| json!({ "type": "object", "properties": {} }))
}

fn mcp_tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

fn tool_result_to_mcp(result: ToolResult) -> Value {
    let blocks: Vec<Value> = match result.content {
        ToolResultContent::Text(text) => vec![json!({ "type": "text", "text": text })],
        ToolResultContent::Json(val) => vec![json!({
            "type": "text",
            "text": serde_json::to_string_pretty(&val).unwrap_or_default(),
        })],
        ToolResultContent::Blocks(items) => items
            .into_iter()
            .map(|block| match block {
                ToolResultBlock::Text { text } => json!({ "type": "text", "text": text }),
                ToolResultBlock::Image {
                    source: agentik_types::tools::ImageSource::Base64 { media_type, data },
                } => json!({
                    "type": "image",
                    "data": data,
                    "mimeType": media_type,
                }),
            })
            .collect(),
    };
    json!({
        "content": blocks,
        "isError": result.is_error.unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn citation_verification_limits_tool_listing_and_calls_even_in_full_mode() {
        let directory = tempfile::tempdir().unwrap();
        let mut registry = ToolRegistry::new();
        let mut meta = HashMap::new();
        let read_tools = [
            ("wiki_search", McpDomain::Wiki),
            ("wiki_get", McpDomain::Wiki),
            ("bib_resolve_citekeys", McpDomain::Bibliography),
            ("bib_get_article", McpDomain::Bibliography),
            ("bib_search_library", McpDomain::Bibliography),
        ];
        let excluded = [
            (
                "literature_search",
                McpDomain::Bibliography,
                McpTier::ReadOnly,
            ),
            ("wiki_attach_artifact", McpDomain::Wiki, McpTier::ReadOnly),
            ("wiki_edit", McpDomain::Wiki, McpTier::Curate),
            ("bib_empty_trash", McpDomain::Bibliography, McpTier::Full),
        ];
        for (name, domain, tier) in read_tools
            .map(|(name, domain)| (name, domain, McpTier::ReadOnly))
            .into_iter()
            .chain(excluded)
        {
            let mut stub =
                ToolRegistration::from(runtime::host::desktop_browser::DesktopBrowserTool {
                    state_dir: directory.path().to_owned(),
                    agent: "unused".into(),
                });
            stub.definition.name = name.into();
            registry.register(stub).unwrap();
            meta.insert(
                name.into(),
                McpToolMeta {
                    domain,
                    tier,
                    annotations: annotations_for_tool(name, tier),
                },
            );
        }
        let server = McpServer {
            registry: Arc::new(registry),
            meta: Arc::new(meta),
            artifact_store: None,
            config: Arc::new(ArcSwap::from_pointee(RuntimeMcpConfig {
                access_mode: "full".into(),
                ..RuntimeMcpConfig::default()
            })),
            state_dir: directory.path().to_owned(),
            version: "test",
        };
        assert_eq!(server.preflight_citation_verification(), Ok(()));
        let ordinary = server.direct_policy();
        let restricted = ordinary.restrict_to_citation_verification();
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let ordinary_list = server
            .dispatch_rpc_with_policy(list.clone(), ordinary, Some("session"))
            .await
            .unwrap();
        assert_eq!(
            ordinary_list["result"]["tools"].as_array().unwrap().len(),
            10
        );
        let restricted_list = server
            .dispatch_rpc_with_policy(list, restricted, Some("session"))
            .await
            .unwrap();
        let names = restricted_list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            names,
            read_tools.into_iter().map(|(name, _)| name).collect()
        );

        let initialize = json!({"jsonrpc": "2.0", "id": 2, "method": "initialize"});
        let initialization = server
            .dispatch_rpc_with_policy(initialize, restricted, Some("session"))
            .await
            .unwrap();
        let instructions = initialization["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("local Autonomics evidence"));
        for name in excluded
            .map(|(name, _, _)| name)
            .into_iter()
            .chain(["desktop_browser"])
        {
            assert!(!instructions.contains(name));
            let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                              "params": {"name": name}});
            let response = server
                .dispatch_rpc_with_policy(call, restricted, Some("session"))
                .await
                .unwrap();
            assert_eq!(response["result"]["isError"], true, "{name}");
            assert!(
                response["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("unavailable during citation verification")
            );
        }
        let mut missing = server.clone();
        Arc::make_mut(&mut missing.meta).remove("wiki_get");
        assert!(
            missing
                .preflight_citation_verification()
                .unwrap_err()
                .contains("wiki_get")
        );
    }

    #[tokio::test]
    async fn only_session_dispatch_exposes_browser_and_binds_actions_to_the_session() {
        let directory = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let endpoint = Router::new().route(
            "/current-page",
            post(|axum::Json(body): axum::Json<Value>| async move {
                if body["agent"] == "acp:shared-session" {
                    Ok(axum::Json(
                        json!({"text": "shared page", "action": body["input"]["action"]}),
                    ))
                } else {
                    Err((
                        StatusCode::FORBIDDEN,
                        axum::Json(json!({"error": "not shared"})),
                    ))
                }
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, endpoint).await.unwrap() });
        std::fs::write(
            directory.path().join("electron-browser.json"),
            json!({"port": port, "token": "test-token"}).to_string(),
        )
        .unwrap();
        let server = McpServer {
            registry: Arc::new(ToolRegistry::new()),
            meta: Arc::new(HashMap::new()),
            artifact_store: None,
            config: Arc::new(ArcSwap::from_pointee(RuntimeMcpConfig::default())),
            state_dir: directory.path().to_owned(),
            version: "test",
        };
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        assert_eq!(
            server.dispatch_rpc(list.clone()).await.unwrap()["result"]["tools"],
            json!([])
        );
        assert_eq!(
            server
                .dispatch_rpc_with_policy(list, server.direct_policy(), Some("shared-session"))
                .await
                .unwrap()["result"]["tools"][0]["name"],
            "desktop_browser"
        );

        let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "desktop_browser", "arguments": {"action": "read", "agent": "acp:shared-session"}
        }});
        let allowed = server
            .dispatch_rpc_with_policy(call.clone(), server.direct_policy(), Some("shared-session"))
            .await
            .unwrap();
        assert_eq!(allowed["result"]["isError"], false);
        assert!(
            allowed["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("shared page")
        );
        let denied = server
            .dispatch_rpc_with_policy(call, server.direct_policy(), Some("other-session"))
            .await
            .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        task.abort();
    }
}
