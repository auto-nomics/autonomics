//! Wire protocol types shared by the gateway server and its clients.
//!
//! Design rule: wherever a runtime type is already serde-complete
//! (`AgentEvent`, `AgentInfo`, `AgentKind`, …) it crosses the wire
//! as-is, so frontends reuse their existing typed event handlers verbatim.
//! Types that are *not* serde-complete get a `…View` mirror here
//! (`HostEvent` → [`HostEventView`]).

use std::collections::HashMap;

use agentik_core::{AgentRuntimeConfig, AgentRuntimeOverrides};
use agentik_types::AgentLifecycleStatus;
use agentik_types::ContextInfo;
use runtime::control::AgentInfo;
use runtime::model_actor::{DisplaySettings as DisplaySettingsData, ModelCatalogData};
use runtime::model_bootstrap::{ModelRow, ProviderRow};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

fn opaque_object() -> utoipa::openapi::Object {
    utoipa::openapi::Object::new()
}

/// serde mirror of [`runtime::HostEvent`] (which is not serde — it carries
/// an `AgentPath` and is only consumed in-process today).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostEventView {
    AgentRegistered {
        path: String,
        info: AgentInfo,
        /// Who asked for the instance: `user_initiated` (frontend spawn /
        /// resume — may steal focus), `tool_child` (agent-tool spawn —
        /// registry-only), or `wake_up` (host materialized a dormant
        /// identity for a buffered delivery).
        #[serde(default)]
        cause: ActivationCauseView,
    },
    AgentUnregistered {
        path: String,
        /// Why the instance left the registry. The identity survives
        /// storage in every case; `idle_passivation` is normal
        /// virtual-actor recycling, `evicted` follows an identity
        /// delete/rename.
        #[serde(default)]
        cause: RemovalCauseView,
    },
    AgentStatusChanged {
        path: String,
        /// The agent's unified [`AgentLifecycleStatus`], serialized as an
        /// UPPERCASE tag string (`"IDLE"`, `"TOOLRUNNING"`, …). Tool names
        /// and error messages ride in `last_event`.
        status: AgentLifecycleStatus,
        last_event: Option<String>,
    },
    AgentModelChanged {
        path: String,
        spec: String,
        context_length: u64,
    },
    /// An identity was renamed in storage. Rebind views from `old_path`
    /// to `new_path`. Preceded by an `agent_unregistered` with cause
    /// `evicted` when a live instance existed.
    IdentityRenamed {
        agent_id: uuid::Uuid,
        old_path: String,
        new_path: String,
    },
    /// An identity was deleted from storage. Views over it have nothing
    /// left to show.
    IdentityDeleted { agent_id: uuid::Uuid, path: String },
}

/// Wire mirror of [`runtime::host::ActivationCause`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationCauseView {
    #[default]
    UserInitiated,
    ToolChild,
    WakeUp,
}

/// Wire mirror of [`runtime::host::RemovalCause`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalCauseView {
    IdlePassivation,
    #[default]
    Explicit,
    Evicted,
    DaemonShutdown,
}

impl From<runtime::host::ActivationCause> for ActivationCauseView {
    fn from(cause: runtime::host::ActivationCause) -> Self {
        match cause {
            runtime::host::ActivationCause::UserInitiated => Self::UserInitiated,
            runtime::host::ActivationCause::ToolChild => Self::ToolChild,
            runtime::host::ActivationCause::WakeUp => Self::WakeUp,
        }
    }
}

impl From<runtime::host::RemovalCause> for RemovalCauseView {
    fn from(cause: runtime::host::RemovalCause) -> Self {
        match cause {
            runtime::host::RemovalCause::IdlePassivation => Self::IdlePassivation,
            runtime::host::RemovalCause::Explicit => Self::Explicit,
            runtime::host::RemovalCause::Evicted => Self::Evicted,
            runtime::host::RemovalCause::DaemonShutdown => Self::DaemonShutdown,
        }
    }
}

impl From<runtime::HostEvent> for HostEventView {
    fn from(event: runtime::HostEvent) -> Self {
        match event {
            runtime::HostEvent::AgentRegistered { path, info, cause } => {
                HostEventView::AgentRegistered {
                    path: path.as_str().to_string(),
                    info,
                    cause: cause.into(),
                }
            }
            runtime::HostEvent::AgentUnregistered { path, cause } => {
                HostEventView::AgentUnregistered {
                    path,
                    cause: cause.into(),
                }
            }
            runtime::HostEvent::AgentStatusChanged {
                path,
                status,
                last_event,
            } => HostEventView::AgentStatusChanged {
                path,
                status,
                last_event,
            },
            runtime::HostEvent::AgentModelChanged {
                path,
                spec,
                context_length,
            } => HostEventView::AgentModelChanged {
                path,
                spec,
                context_length,
            },
            runtime::HostEvent::IdentityRenamed {
                agent_id,
                old_path,
                new_path,
            } => HostEventView::IdentityRenamed {
                agent_id,
                old_path,
                new_path,
            },
            runtime::HostEvent::IdentityDeleted { agent_id, path } => {
                HostEventView::IdentityDeleted { agent_id, path }
            }
        }
    }
}

/// Daemon-side lifecycle notices that are neither agent events nor host
/// events — e.g. "the active model changed", "the ChatGPT login finished".
/// Delivered as `event: notice` SSE frames.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GatewayNotice {
    /// The operator changed the ordinary compute registry — a target/data
    /// source was saved or the selection policy moved. Live agents receive
    /// the refreshed policy through the compute context provider; runs in
    /// flight keep their original pinned target.
    ComputeChanged { target_id: String },
    /// The daemon-wide default model slot changed (set-default, ChatGPT
    /// login/refresh rebuilding an openai model). `spec` is the new
    /// `provider:model` string; `reason` names the trigger.
    ModelChanged {
        spec: Option<String>,
        reason: String,
    },
    /// A ChatGPT OAuth login flow started via the daemon completed.
    ChatgptLogin {
        result: Result<ChatgptLoginInfo, String>,
    },
    /// A Gemini OAuth login flow completed via the daemon.
    GeminiLogin {
        result: Result<GeminiLoginInfo, String>,
    },
    /// A provider's remote model catalogue fetch finished (models
    /// persisted daemon-side; the result carries the persisted count).
    CatalogFetched {
        provider: String,
        result: Result<usize, String>,
    },
}

/// User-visible outcome of a ChatGPT login.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChatgptLoginInfo {
    pub email: Option<String>,
    pub plan_type: Option<String>,
}

/// User-visible outcome of a Gemini OAuth login.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiLoginInfo {
    pub oauth_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

// ── Bibliography ────────────────────────────────────────────────────────

/// Bounded library snapshot for the TUI bibliography popup: collections plus
/// the articles matching the current search query. The endpoint remains the
/// source of truth for ranking/FTS; the TUI only refines locally while typing.
#[derive(Debug, Clone, Deserialize)]
pub struct BibliographySnapshot {
    pub collections: Vec<bib_types::Collection>,
    pub articles: Vec<bib_types::Article>,
}

/// Article details shown in the popup's right pane.
#[derive(Debug, Clone, Deserialize)]
pub struct BibliographyArticleDetail {
    pub article: bib_types::Article,
    pub fulltext: Option<bib_types::FullText>,
    pub annotations: Vec<bib_types::Annotation>,
}

// ── Wiki ────────────────────────────────────────────────────────────────

/// Summary row for one live wiki entry returned by `GET /wiki/entries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiEntrySummary {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub alias: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub ctime: i64,
    #[serde(default)]
    pub mtime: i64,
}

/// Full wiki entry returned by `GET /wiki/entries/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiEntryDetail {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub alias: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub ctime: i64,
    #[serde(default)]
    pub mtime: i64,
}

/// Reference to a linked wiki entry (`{ id, title }`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiLinkRef {
    pub id: String,
    pub title: String,
}

/// Outgoing and incoming wiki links returned by `GET /wiki/entries/{id}/links`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiEntryLinks {
    #[serde(default)]
    pub out_links: Vec<WikiLinkRef>,
    #[serde(default)]
    pub in_links: Vec<WikiLinkRef>,
}

/// One BM25 search hit returned by `GET /wiki/search`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WikiSearchHit {
    pub entry_id: String,
    pub score: f64,
}

// ── Hydration ─────────────────────────────────────────────────────────

/// Identity and authoritative sole context for live and dormant agent views.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentContextResponse {
    pub agent_id: Uuid,
    pub context: Option<ContextInfo>,
}

/// One frame of a `Lagged` notification: the subscriber fell behind the
/// broadcast buffer and must re-hydrate from `GET /state`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LagFrame {
    pub missed: u64,
    pub resume_seq: u64,
}

/// Cold-start snapshot for a freshly connected frontend. `last_seq` is read
/// from the hub *after* the rest of the snapshot is serialized, so applying
/// the snapshot and then all live frames with `seq > last_seq` (dedup by
/// seq) yields a consistent state with no gaps and no duplicates.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StateSnapshot {
    pub last_seq: u64,
    pub active_model_spec: Option<String>,
    #[schema(schema_with = opaque_object)]
    pub profiles: Vec<agentik_core::AgentKind>,
    /// Live registered agents (from `HostControl::get_status`).
    #[schema(schema_with = opaque_object)]
    pub agents: Vec<AgentInfo>,
    /// Known per-agent sole contexts, folded by the driver from
    /// `AgentEvent::ContextList`. Absent until an agent has been asked
    /// (`GET /agents/{name}/context`) or emitted a list.
    #[schema(schema_with = opaque_object)]
    pub contexts: HashMap<String, ContextInfo>,
    pub display_settings: DisplaySettings,
    /// Daemon-wide defaults resolved from the runtime configuration.
    #[schema(schema_with = opaque_object)]
    pub runtime_defaults: AgentRuntimeConfig,
    pub model_catalog: ModelCatalog,
}

/// Display toggles persisted in the daemon's `settings` table.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DisplaySettings {
    pub collapse_thinking: bool,
    pub collapse_tool_calls: bool,
    pub collapse_tool_results: bool,
    /// Chat-only transcript view: non-dialogue lines dropped entirely.
    pub chat_only: bool,
}

impl From<DisplaySettingsData> for DisplaySettings {
    fn from(data: DisplaySettingsData) -> Self {
        Self {
            collapse_thinking: data.collapse_thinking,
            collapse_tool_calls: data.collapse_tool_calls,
            collapse_tool_results: data.collapse_tool_results,
            chat_only: data.chat_only,
        }
    }
}

/// Model catalogue + credentials view over the daemon-owned app DB.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelCatalog {
    #[schema(schema_with = opaque_object)]
    pub providers: Vec<ProviderRow>,
    #[schema(schema_with = opaque_object)]
    pub models: Vec<ModelRow>,
    /// Active default selection: `provider_name:model_name`, or
    /// `group:<id>` when a strategy group is the default.
    pub active_model: Option<String>,
    /// Health of the openai ChatGPT subscription token, when present.
    pub openai_token: Option<OpenaiTokenState>,
    /// Health of the Gemini OAuth token, when present.
    #[serde(default)]
    pub gemini_token: Option<GeminiTokenState>,
    /// Strategy groups, empty on a freshly upgraded database.
    #[serde(default)]
    pub groups: Vec<ModelGroupView>,
}

impl From<ModelCatalogData> for ModelCatalog {
    fn from(data: ModelCatalogData) -> Self {
        Self {
            providers: data.providers,
            models: data.models,
            active_model: data.active_model,
            openai_token: data.openai_token.map(|t| OpenaiTokenState {
                present: t.present,
                expired: t.expired,
            }),
            gemini_token: data.gemini_token.map(|t| GeminiTokenState {
                present: t.present,
                expired: t.expired,
                oauth_type: t.oauth_type,
                project_id: t.project_id,
                tier_id: t.tier_id,
                email: t.email,
            }),
            groups: data.groups.into_iter().map(ModelGroupView::from).collect(),
        }
    }
}

/// A named strategy group: several models routed as one selection.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelGroupView {
    /// Stable id; selections reference the group as `group:<id>`.
    pub id: String,
    pub name: String,
    /// `failover` (ordered primary/backup) or `weighted`.
    pub strategy: String,
    /// Members in failover order.
    pub members: Vec<ModelGroupMemberView>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<runtime::model_actor::GroupData> for ModelGroupView {
    fn from(data: runtime::model_actor::GroupData) -> Self {
        Self {
            id: data.row.id.clone(),
            name: data.row.name.clone(),
            strategy: data.row.strategy.as_str().to_string(),
            members: data
                .row
                .members
                .iter()
                .cloned()
                .zip(data.health.iter().cloned())
                .map(|(member, health)| ModelGroupMemberView {
                    position: member.position,
                    provider_name: member.provider_name,
                    model_name: member.model_name,
                    weight: member.weight,
                    resolvable: health.resolvable,
                    reason: health.reason,
                })
                .collect(),
            created_at: data.row.created_at,
            updated_at: data.row.updated_at,
        }
    }
}

/// One model in a strategy group.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelGroupMemberView {
    /// Zero-based; the failover order.
    pub position: u32,
    pub provider_name: String,
    pub model_name: String,
    /// Relative weight for the `weighted` strategy.
    pub weight: u32,
    /// Whether the member still resolves against the current catalogue.
    /// `false` after a catalogue refresh or a deletion removed its model;
    /// the runtime skips such members.
    pub resolvable: bool,
    /// Why the member does not resolve, when it does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ModelGroupMemberView {
    /// The `provider_name:model_name` selection string of this member.
    pub fn spec(&self) -> String {
        format!("{}:{}", self.provider_name, self.model_name)
    }
}

/// `POST /api/v1/model-config/groups` and
/// `PUT /api/v1/model-config/groups/{id}` — create or replace a group.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SaveModelGroupRequest {
    pub name: String,
    /// `failover` or `weighted`.
    pub strategy: String,
    pub members: Vec<SaveModelGroupMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SaveModelGroupMember {
    pub provider_name: String,
    pub model_name: String,
    /// Defaults to 1; must be positive.
    #[serde(default = "default_member_weight")]
    pub weight: u32,
}

fn default_member_weight() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, utoipa::ToSchema)]
pub struct OpenaiTokenState {
    pub present: bool,
    pub expired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiTokenState {
    pub present: bool,
    pub expired: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// `GET /api/v1/gateway/status` — liveness probe for `manager::probe`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GatewayStatus {
    pub pid: u32,
    pub addr: String,
    pub version: String,
    pub uptime_secs: u64,
    pub last_seq: u64,
    pub agent_count: usize,
}

// ── Requests / responses ──────────────────────────────────────────────

/// `POST /api/v1/agents` — spawn from an agent kind (covers both the
/// profile picker and the resume-from-storage flow).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SpawnAgentRequest {
    /// Agent name segment (joined onto `parent_path`).
    pub name: String,
    /// Parent path as a string, e.g. `/root`.
    pub parent_path: String,
    /// Agent kind to instantiate: `researcher`, `developer`, `browser`,
    /// `curator`, or `hpc-ops`.
    pub profile: String,
    /// Optional per-agent runtime overrides (used by the resume flow to
    /// restore the persisted settings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(schema_with = opaque_object)]
    pub runtime: Option<AgentRuntimeOverrides>,
    /// Optional `provider:model` override; unresolvable specs fall back to
    /// the daemon's default model (same semantics as the TUI today).
    pub model_spec: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SpawnAgentResponse {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DeliverMessageRequest {
    pub text: String,
}

/// Branch an agent's conversation at one of its messages.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BranchAgentRequest {
    /// The stored id of the message to branch at, when the client knows it.
    pub message_id: Option<String>,
    /// `user` or `assistant`: which messages `ordinal` counts. Defaults to `user`.
    pub role: Option<String>,
    /// 1-based position among the messages of that role. Defaults to 1.
    pub ordinal: Option<usize>,
    /// Name of the new agent. Defaults to `branch`.
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BranchAgentResponse {
    /// Path of the new agent, which continues the conversation.
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SetAgentModelRequest {
    /// `provider:model`, or `group:<id>` to run the agent on a strategy group.
    pub spec: String,
}

/// One open tab in an agent's browser session.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BrowserTabView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// `GET /agents/{name}/browser` — live monitoring snapshot of the agent's
/// browser session. `live` is false (and everything else empty) when the
/// agent has no live session, e.g. it is not a browser-kind agent or its
/// previous session has shut down.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BrowserMonitorView {
    pub live: bool,
    pub active_index: usize,
    pub tabs: Vec<BrowserTabView>,
    /// PNG screenshot of the active tab's viewport, standard base64.
    /// Absent when `live` is false or the capture failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AgentModelInfoView {
    /// The `provider:model` serving the agent's requests. For an agent on
    /// a strategy group this is the member its current turn runs on.
    pub model: String,
    pub context_length: u64,
    /// Name of the strategy group the agent is configured with, when it
    /// runs on one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// For a group: why the current member replaced the previous one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch_reason: Option<String>,
    /// The reasoning effort this agent's next request would send
    /// (`low | medium | high | …`), absent when the model has no
    /// thinking support.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

/// Effective per-agent runtime settings plus the persisted override layer.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AgentRuntimeConfigView {
    #[schema(schema_with = opaque_object)]
    pub runtime: AgentRuntimeOverrides,
    #[schema(schema_with = opaque_object)]
    pub effective: AgentRuntimeConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SetAgentRuntimeConfigRequest {
    #[schema(schema_with = opaque_object)]
    pub runtime: AgentRuntimeOverrides,
}

/// `GET /storage/agents/{id}/sessions` — persisted session metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct StoredSession {
    pub id: Uuid,
    pub title: Option<String>,
    /// Unix epoch milliseconds.
    pub created_at: i64,
    /// Unix epoch milliseconds; equals `created_at` while still active.
    pub last_active: i64,
    pub active: bool,
    #[serde(default)]
    pub telemetry: agentik_types::ContextTelemetry,
    #[serde(default)]
    pub parent_session_id: Option<Uuid>,
    #[serde(default)]
    pub fork_point_message_id: Option<String>,
}

/// `PATCH /api/v1/storage/agents/{uuid}` — rename (new full path).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RenameAgentRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SaveProviderRequest {
    pub name: String,
    pub provider_type: String,
    /// Empty → registry default for the provider type.
    pub base_url: String,
    pub api_key: String,
}

/// `PUT /api/v1/model-config/model` — add or update a custom model.
/// `original_model_name` identifies the storage row being renamed.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SaveModelRequest {
    pub provider_name: String,
    #[serde(default)]
    pub original_model_name: Option<String>,
    pub model_name: String,
    pub context_length: u64,
    pub max_output_tokens: u64,
    pub vision_ability: bool,
    pub supports_function_calling: bool,
    pub supports_streaming: bool,
    pub supports_thinking: bool,
    pub thinking_enabled: bool,
    pub input_token_price: f64,
    pub output_token_price: f64,
}

/// `DELETE /api/v1/model-config/model?provider_name=...&model_name=...` —
/// remove a custom model row from storage. Built-in SDK presets are
/// protected and rejected by the storage layer with an HTTP 400.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DeleteModelRequest {
    pub provider_name: String,
    pub model_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SetActiveModelRequest {
    pub spec: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FetchCatalogRequest {
    /// Empty → registry default base URL.
    pub base_url: String,
}

/// Ollama embedding configuration exposed by `/embedding-config`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct EmbeddingConfigView {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub batch_size: usize,
    pub timeout_secs: u64,
}

impl From<text_embedding::EmbeddingConfig> for EmbeddingConfigView {
    fn from(config: text_embedding::EmbeddingConfig) -> Self {
        Self {
            enabled: config.enabled,
            base_url: config.base_url,
            model: config.model,
            batch_size: config.batch_size,
            timeout_secs: config.timeout_secs,
        }
    }
}

impl From<EmbeddingConfigView> for text_embedding::EmbeddingConfig {
    fn from(view: EmbeddingConfigView) -> Self {
        Self {
            enabled: view.enabled,
            base_url: view.base_url,
            model: view.model,
            batch_size: view.batch_size,
            timeout_secs: view.timeout_secs,
        }
    }
}

/// `PUT /api/v1/embedding-config` body.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SaveEmbeddingConfigRequest {
    pub config: EmbeddingConfigView,
}

/// `POST /api/v1/model-config/chatgpt/login` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChatgptLoginStart {
    pub url: String,
}

/// `POST /api/v1/model-config/chatgpt/refresh` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChatgptRefreshResponse {
    pub refreshed: bool,
}

/// `GET /api/v1/model-config/gemini/oauth/capabilities` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiOAuthCapabilitiesView {
    pub ai_studio_oauth_enabled: bool,
    pub required_redirect_uris: Vec<String>,
}

/// `POST /api/v1/model-config/gemini/oauth/auth-url` body.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiAuthUrlRequest {
    /// `google_one` (default), `code_assist`, `ai_studio`, or `antigravity`.
    #[serde(default)]
    pub oauth_type: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub tier_id: Option<String>,
}

/// `POST /api/v1/model-config/gemini/oauth/auth-url` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiAuthUrlResponse {
    pub auth_url: String,
    pub session_id: String,
    pub state: String,
    pub redirect_uri: String,
    pub oauth_type: String,
}

/// `POST /api/v1/model-config/gemini/oauth/exchange-code` body.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiExchangeCodeRequest {
    pub session_id: String,
    /// Full callback URL or bare authorization code.
    pub code: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub oauth_type: Option<String>,
    #[serde(default)]
    pub tier_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
}

/// `POST /api/v1/model-config/gemini/refresh` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GeminiRefreshResponse {
    pub refreshed: bool,
}

/// `GET /api/v1/settings` / `PUT /api/v1/settings` body.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SettingsMap {
    pub settings: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PutSettingRequest {
    pub key: String,
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wire contract for `AgentEvent` is "serde default externally
    /// tagged enum" — pin the JSON shape so frontends can rely on it.
    /// The status itself is the unified `AgentLifecycleStatus`, serialized
    /// as an UPPERCASE tag string.
    #[test]
    fn host_event_view_round_trips() {
        let view = HostEventView::AgentStatusChanged {
            path: "/root/worker".into(),
            status: AgentLifecycleStatus::ToolRunning,
            last_event: Some("run_bash".into()),
        };
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains(r#""kind":"agent_status_changed""#), "{json}");
        assert!(json.contains(r#""status":"TOOLRUNNING""#), "{json}");
        let back: HostEventView = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, HostEventView::AgentStatusChanged { .. }));
    }

    #[test]
    fn notice_round_trips() {
        let notice = GatewayNotice::ModelChanged {
            spec: Some("openai:gpt-5".into()),
            reason: "set_default".into(),
        };
        let json = serde_json::to_string(&notice).unwrap();
        let back: GatewayNotice = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, GatewayNotice::ModelChanged { .. }));
    }
}

// ── Plugins ──────────────────────────────────────────────────────────

/// `GET /api/v1/plugins` — the manifest plugin families installed under
/// the daemon's plugins root. Built-in node bundles are compiled into the
/// binary and are not plugin families; a dedicated node-listing endpoint
/// covers them.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PluginListView {
    /// The plugins root the daemon's node registry actually scanned at
    /// startup (env-pinned by the startup sync, else the loader default).
    pub root: String,
    pub plugins: Vec<PluginView>,
}

/// One installed plugin family.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PluginView {
    /// Family name from the manifest (the directory name while the
    /// manifest is unparseable).
    pub name: String,
    /// Daemon-owned lifecycle state from the plugin manifest.
    pub status: String,
    /// Image reference `host/path@sha256:…` (absent when the manifest
    /// failed to parse).
    pub image: Option<String>,
    /// Node kinds this family declares.
    pub kinds: Vec<String>,
    /// Catalog panel bindings shared by the family's nodes.
    pub panels: Vec<PluginPanelView>,
    /// Installation source declared in `plugins.toml` — the declaration
    /// the startup sync re-materializes from, so it survives restarts
    /// (absent for families materialized without a declaration).
    pub source: Option<PluginSourceView>,
    /// Whether every declared kind is present in the live node registry
    /// (the daemon registered the family at startup). False after
    /// on-disk drift until the next restart.
    pub registered: bool,
}

/// One catalog panel binding: mount contract plus the dataset repo that
/// satisfies it.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PluginPanelView {
    pub binding: String,
    pub mount: String,
    /// Hugging Face dataset repository `owner/name`.
    pub bundle: String,
}

/// Installation source from `plugins.toml` — exactly one of git(+rev) or
/// path per entry.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PluginSourceView {
    pub git: Option<String>,
    /// Pinned commit SHA for git sources (tags/branches are rejected by
    /// the sync layer).
    pub rev: Option<String>,
    /// Local directory installed as a symlink: an immutable snapshot for a
    /// managed install, a development workspace otherwise.
    pub path: Option<String>,
    /// Content commit for a daemon-owned local snapshot.
    pub local_commit: Option<String>,
    /// Immutable tree digest for a daemon-owned local snapshot.
    pub local_digest: Option<String>,
}

/// `GET /api/v1/plugins/environments` — the host-approved, digest-pinned
/// base images available to plugin RSI.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PluginEnvironmentListView {
    pub environments: Vec<PluginEnvironmentView>,
}

/// One approved plugin environment.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PluginEnvironmentView {
    /// Stable environment id selected by the approving user.
    pub id: String,
    /// Digest-pinned image reference.
    pub reference: String,
    /// Interpreters the environment guarantees, such as `sh` or `Rscript`.
    pub interpreters: Vec<String>,
}

/// Docker Hub repository search results.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DockerHubSearchView {
    pub repositories: Vec<DockerHubRepositoryView>,
}

/// One Docker Hub repository discovered by a read-only search.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DockerHubRepositoryView {
    pub repository: String,
    pub description: String,
    pub official: bool,
    pub stars: i64,
    pub pulls: i64,
}

/// A Docker Hub tag resolved to an immutable manifest digest.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DockerHubTagView {
    pub repository: String,
    pub tag: String,
    pub digest: String,
    pub size_bytes: i64,
    pub last_pushed: String,
    /// Digest-pinned reference suitable for environment approval.
    pub reference: String,
}

/// User-approved addition to the plugin environment allow list.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ApprovePluginEnvironmentRequest {
    pub repository: String,
    pub tag: String,
    pub environment_id: String,
    pub interpreters: Vec<String>,
    /// Frontend consent marker. The current approval stub allows every image
    /// request; the next PR will enforce this field and persist an audit record.
    #[serde(default = "default_true")]
    pub approved: bool,
}

fn default_true() -> bool {
    true
}

/// `POST /api/v1/plugins/{name}/install` — pin a finished plugin from
/// exactly one of a git commit or a host directory.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct InstallPluginRequest {
    /// Pin a git commit.
    pub git: Option<GitPluginSourceRequest>,
    /// Freeze a host directory into an immutable snapshot. A git checkout
    /// must be clean.
    pub directory: Option<String>,
}

/// A git remote pinned to one commit.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct GitPluginSourceRequest {
    /// Git remote: `https://`, `ssh://`, `git@host:` or `file://`.
    pub remote: String,
    /// Full 40-hex commit SHA to pin. Tags and branches are refused.
    pub commit: String,
}

/// `/vfs/mounts` reply: the declarative mount table.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct VfsMountsReply {
    pub mounts: Vec<VfsMountEntry>,
    pub count: u32,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct VfsMountEntry {
    pub path: String,
    pub backend: String,
    pub source: String,
    pub read_only: bool,
}
