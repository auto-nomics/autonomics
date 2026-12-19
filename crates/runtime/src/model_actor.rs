//! Model-management actor: the daemon-side owner of the app database,
//! the default model slot, and the ChatGPT OAuth flows.
//!
//! One dedicated worker task owns the [`ModelStorage`] handle (turso
//! today — the trait keeps the backend swappable); every consumer talks
//! to it through [`ModelHandle`], a cheap clonable command sender, built
//! by [`start`] on the worker side (`start` → worker task → handle).
//!
//! Consequences of the mailbox:
//!
//! - each storage call runs on the configuration store's database thread
//!   and this actor owns the single task that issues them — no shared
//!   mutex, no `block_in_place` at call sites;
//! - multi-step operations (resolve → persist → swap slot → publish)
//!   are atomic per mailbox turn, so `set_active_model` can no longer
//!   interleave with itself;
//! - ChatGPT token writes all funnel back through the mailbox
//!   (`PersistChatgptBlob`), including the SDK's 401-self-heal callback,
//!   so the worker remains the single writer;
//! - network I/O (OAuth login wait, token refresh, remote catalogue
//!   fetch) never blocks the loop: the worker spawns a task and the task
//!   reports back as a command.
//!
//! Outbound [`ModelEvent`]s (model changed, login finished, catalogue
//! fetched) flow through the unbounded channel the caller hands to
//! [`start`] — this module stays hub-agnostic; the daemon bridges them
//! onto its event hub.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use agentik_core::model_router::set_router;

use crate::model_bootstrap::{GroupMemberRow, GroupRow, ModelSelection, parse_selection};
use crate::model_pool::{Cooldowns, PoolRouter};

use agentik_sdk::model::{Model, ModelInfo, ProviderType};
use agentik_sdk::provider::gemini::oauth::{
    self as gemini_oauth, AuthUrlRequest as GeminiAuthUrlRequest,
    AuthUrlResponse as GeminiAuthUrlResponse, ExchangeCodeRequest as GeminiExchangeCodeRequest,
    GeminiOAuthCapabilities, GeminiOAuthClientConfig, GeminiSessionStore, GeminiTokenBlob,
};
use agentik_sdk::provider::ollama::OllamaProvider;
use agentik_sdk::provider::openai::OpenaiProvider;
use agentik_sdk::provider::openai::oauth::{self, TokenBlob};
use agentik_sdk::provider::openrouter::OpenrouterProvider;
use arc_swap::ArcSwapOption;
use tokio::sync::{mpsc, oneshot};

use crate::model_bootstrap::{
    DeleteModelParams, ModelStorage, ModelStorageError, SaveModelParams, SaveProviderParams,
    StorageResult, resolve_from_parts,
};

// ─────────────────────────────────────────────────────────────────────
// Events (outbound)
// ─────────────────────────────────────────────────────────────────────

/// Daemon-side model events. The embedder bridges these onto its own
/// notification surface (the gateway maps them 1:1 onto `GatewayNotice`).
#[derive(Debug, Clone)]
pub enum ModelEvent {
    /// The default model changed (activated, re-set, or token-refreshed).
    ModelChanged {
        spec: Option<String>,
        reason: String,
    },
    /// A ChatGPT OAuth login flow finished.
    ChatgptLogin {
        result: std::result::Result<LoginSuccess, String>,
    },
    /// A Gemini OAuth login flow finished.
    GeminiLogin {
        result: std::result::Result<GeminiLoginSuccess, String>,
    },
    /// A remote catalogue fetch + persist finished.
    CatalogFetched {
        provider: String,
        result: std::result::Result<usize, String>,
    },
}

/// Successful ChatGPT login details (email/plan for the UI).
#[derive(Debug, Clone)]
pub struct LoginSuccess {
    pub email: Option<String>,
    pub plan_type: Option<String>,
}

/// Successful Gemini OAuth login details (oauth_type/project/tier/email for the UI).
#[derive(Debug, Clone)]
pub struct GeminiLoginSuccess {
    pub oauth_type: String,
    pub project_id: Option<String>,
    pub tier_id: Option<String>,
    pub email: Option<String>,
}

/// Daemon-side view types (the wire mirrors live in the gateway's proto).
#[derive(Debug, Clone, Default)]
pub struct ModelCatalogData {
    pub providers: Vec<crate::model_bootstrap::ProviderRow>,
    pub models: Vec<crate::model_bootstrap::ModelRow>,
    /// Active default model as `provider_name:model_name`.
    pub active_model: Option<String>,
    /// Health of the openai ChatGPT subscription token, when present.
    pub openai_token: Option<OpenaiTokenHealth>,
    /// Health of the Gemini OAuth token, when present.
    pub gemini_token: Option<GeminiTokenHealth>,
    /// Strategy groups, each member annotated with whether it resolves
    /// against the current catalogue.
    pub groups: Vec<GroupData>,
}

/// A strategy group as the catalogue shows it.
#[derive(Debug, Clone, Default)]
pub struct GroupData {
    pub row: GroupRow,
    /// Per member, same order as `row.members`.
    pub health: Vec<MemberHealth>,
}

/// Whether a stored member still resolves to a usable model.
#[derive(Debug, Clone, Default)]
pub struct MemberHealth {
    pub resolvable: bool,
    /// Why not, when `resolvable` is `false`.
    pub reason: Option<String>,
}

/// A group with every member resolved to a concrete [`Model`]. Built on
/// demand by the worker — a turn's snapshot, never cached, so group edits
/// and catalogue refreshes apply on the next turn.
#[derive(Clone)]
pub struct GroupRuntime {
    pub id: String,
    pub name: String,
    pub strategy: crate::model_bootstrap::GroupStrategy,
    /// Resolvable members in failover order. Unresolvable ones are skipped.
    pub members: Vec<ResolvedMember>,
}

#[derive(Clone)]
pub struct ResolvedMember {
    pub provider_name: String,
    pub model_name: String,
    pub weight: u32,
    pub model: Model,
}

impl ResolvedMember {
    pub fn spec(&self) -> String {
        format!("{}:{}", self.provider_name, self.model_name)
    }
}

/// What a model-selection string resolves to for an agent: one concrete
/// model, or a strategy group (router plus a stand-in model that fills
/// the agent's model slot for non-turn consumers such as compaction).
#[derive(Clone)]
pub enum ModelBinding {
    Model(Model),
    Group {
        group_id: String,
        group_name: String,
        placeholder: Model,
        router: Arc<dyn agentik_core::model_router::ModelRouter>,
    },
}

impl ModelBinding {
    /// The concrete model for the agent's model slot.
    pub fn placeholder(&self) -> Model {
        match self {
            Self::Model(model) => model.clone(),
            Self::Group { placeholder, .. } => placeholder.clone(),
        }
    }

    /// The group's name, when this binding is a strategy group.
    pub fn group_name(&self) -> Option<&str> {
        match self {
            Self::Model(_) => None,
            Self::Group { group_name, .. } => Some(group_name),
        }
    }

    /// The router, when this binding is a strategy group.
    pub fn router(&self) -> Option<Arc<dyn agentik_core::model_router::ModelRouter>> {
        match self {
            Self::Model(_) => None,
            Self::Group { router, .. } => Some(Arc::clone(router)),
        }
    }
}

/// Application-owned Ollama embedding settings. The persisted JSON is
/// opaque to the settings table; this is its typed read/write view.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingConfigData(pub text_embedding::EmbeddingConfig);

/// Health of the stored ChatGPT token.
#[derive(Debug, Clone)]
pub struct OpenaiTokenHealth {
    pub present: bool,
    pub expired: bool,
    pub email: Option<String>,
    pub plan_type: Option<String>,
    pub last_refresh: chrono::DateTime<chrono::Utc>,
}

/// Health and metadata of the stored Gemini OAuth token.
#[derive(Debug, Clone)]
pub struct GeminiTokenHealth {
    pub present: bool,
    pub expired: bool,
    pub oauth_type: Option<String>,
    pub project_id: Option<String>,
    pub tier_id: Option<String>,
    pub email: Option<String>,
}

/// Display toggle snapshot read from the `settings` table.
#[derive(Debug, Clone, Copy, Default)]
pub struct DisplaySettings {
    pub collapse_thinking: bool,
    pub collapse_tool_calls: bool,
    pub collapse_tool_results: bool,
    pub hide_tool_results: bool,
    /// Chat-only transcript view: non-dialogue lines are dropped entirely.
    pub chat_only: bool,
}

/// Settings-table key for the Ollama embedding JSON document.
pub const EMBEDDING_CONFIG_KEY: &str = "embedding_config";

fn validate_embedding_config(config: &text_embedding::EmbeddingConfig) -> Result<(), String> {
    if config.enabled && (config.base_url.trim().is_empty() || config.model.trim().is_empty()) {
        return Err("Ollama base URL and model must not be empty".into());
    }
    if config.batch_size == 0 {
        return Err("Ollama batch size must be greater than zero".into());
    }
    if config.timeout_secs == 0 {
        return Err("Ollama timeout must be greater than zero".into());
    }
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────
// Commands (inbound, private)
// ─────────────────────────────────────────────────────────────────────

/// One mailbox message. Storage-touching requests carry a oneshot reply;
/// background completions (refresh, login, catalogue fetch, OAuth
/// callback) are reply-less.
enum ModelCommand {
    Catalog {
        reply: oneshot::Sender<StorageResult<ModelCatalogData>>,
    },
    Resolve {
        provider: String,
        model: String,
        reply: oneshot::Sender<std::result::Result<Model, String>>,
    },
    SetActiveModel {
        spec: String,
        reply: oneshot::Sender<std::result::Result<Model, String>>,
    },
    ActivateDefault {
        reply: oneshot::Sender<Option<Model>>,
    },
    SaveProvider {
        params: SaveProviderParams,
        reply: oneshot::Sender<StorageResult<()>>,
    },
    SaveModel {
        params: SaveModelParams,
        reply: oneshot::Sender<StorageResult<()>>,
    },
    DeleteModel {
        params: DeleteModelParams,
        reply: oneshot::Sender<StorageResult<()>>,
    },
    SaveGroup {
        group: GroupRow,
        reply: oneshot::Sender<std::result::Result<GroupData, String>>,
    },
    DeleteGroup {
        id: String,
        reply: oneshot::Sender<StorageResult<()>>,
    },
    LoadGroup {
        id: String,
        reply: oneshot::Sender<std::result::Result<GroupRuntime, String>>,
    },
    PutSetting {
        key: String,
        value: String,
        reply: oneshot::Sender<StorageResult<()>>,
    },
    DisplaySettings {
        reply: oneshot::Sender<DisplaySettings>,
    },
    EmbeddingConfig {
        reply: oneshot::Sender<std::result::Result<EmbeddingConfigData, String>>,
    },
    SaveEmbeddingConfig {
        config: EmbeddingConfigData,
        reply: oneshot::Sender<std::result::Result<EmbeddingConfigData, String>>,
    },
    StartLogin {
        reply: oneshot::Sender<std::result::Result<String, String>>,
    },
    RefreshNow {
        reply: oneshot::Sender<std::result::Result<bool, String>>,
    },
    EnsureFresh,
    FetchRemoteCatalog {
        provider: String,
        base_url: String,
    },
    /// From the SDK's 401-self-heal callback: persist a refreshed blob.
    PersistChatgptBlob {
        json: String,
        reason: &'static str,
    },
    /// Background OAuth login waiter finished.
    LoginCompleted {
        result: std::result::Result<TokenBlob, String>,
    },
    /// Background token refresh finished.
    RefreshCompleted {
        result: std::result::Result<TokenBlob, String>,
        reply: Option<oneshot::Sender<std::result::Result<bool, String>>>,
    },
    /// Generate a Gemini OAuth authorization URL and register its PKCE session.
    GeminiAuthUrl {
        req: GeminiAuthUrlRequest,
        reply: oneshot::Sender<std::result::Result<GeminiAuthUrlResponse, String>>,
    },
    /// Exchange a Gemini OAuth authorization code / callback URL for tokens.
    GeminiExchangeCode {
        req: GeminiExchangeCodeRequest,
        reply: oneshot::Sender<std::result::Result<GeminiLoginSuccess, String>>,
    },
    /// Background Gemini OAuth exchange finished.
    GeminiExchangeCompleted {
        result: std::result::Result<GeminiTokenBlob, String>,
        reply: oneshot::Sender<std::result::Result<GeminiLoginSuccess, String>>,
    },
    /// Manual Gemini token refresh.
    GeminiRefreshNow {
        reply: oneshot::Sender<std::result::Result<bool, String>>,
    },
    /// Background Gemini token refresh finished.
    GeminiRefreshCompleted {
        result: std::result::Result<GeminiTokenBlob, String>,
        reply: Option<oneshot::Sender<std::result::Result<bool, String>>>,
    },
    /// From the SDK's 401-self-heal callback: persist a refreshed Gemini blob.
    PersistGeminiBlob {
        json: String,
        reason: &'static str,
    },
    /// Background remote-catalogue fetch finished.
    RemoteCatalogFetched {
        provider: String,
        result: std::result::Result<Vec<ModelInfo>, String>,
    },
}

// ─────────────────────────────────────────────────────────────────────
// Handle
// ─────────────────────────────────────────────────────────────────────

/// Cheap, cloneable handle for every model-management operation in the
/// daemon. Built by [`start`] — the worker side owns the state; the
/// handle is a typed sender plus the default-model slot for lock-free
/// reads.
#[derive(Clone)]
pub struct ModelHandle {
    tx: mpsc::Sender<ModelCommand>,
    dropped: Arc<AtomicU64>,
    /// The daemon-wide default model slot. The worker is the sole
    /// writer; everyone else reads it lock-free (every LLM request
    /// snapshots it).
    slot: Arc<ArcSwapOption<Model>>,
    /// Router of the daemon-wide default, when the default is a strategy
    /// group. Shared with every agent spawned without its own selection,
    /// like `slot`.
    router_slot: Arc<agentik_core::model_router::RouterSlot>,
    /// Per-(provider, model) cooldowns shared by every router in the
    /// process: a rate-limited model is avoided by all agents.
    cooldowns: Arc<Cooldowns>,
}

impl ModelHandle {
    fn new(
        tx: mpsc::Sender<ModelCommand>,
        dropped: Arc<AtomicU64>,
        slot: Arc<ArcSwapOption<Model>>,
        router_slot: Arc<agentik_core::model_router::RouterSlot>,
        cooldowns: Arc<Cooldowns>,
    ) -> Self {
        Self {
            tx,
            dropped,
            slot,
            router_slot,
            cooldowns,
        }
    }

    /// The default-selection router slot (empty while the default is a
    /// single model).
    pub fn router_slot(&self) -> Arc<agentik_core::model_router::RouterSlot> {
        Arc::clone(&self.router_slot)
    }

    /// The default model slot shared with every agent spawned without a
    /// model-specific override. For a group default it holds the group's
    /// first member as a stand-in.
    pub fn model_slot(&self) -> Arc<ArcSwapOption<Model>> {
        Arc::clone(&self.slot)
    }

    /// Fire-and-forget commands dropped so far because the channel was
    /// full or the worker had exited — an observability signal, not an
    /// error.
    pub fn dropped_commands(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Full catalogue view for `GET /model-config` / hydration.
    pub async fn catalog(&self) -> StorageResult<ModelCatalogData> {
        self.call(|reply| ModelCommand::Catalog { reply })
            .await
            .ok_or_else(|| ModelStorageError::Message(WORKER_GONE.to_string()))?
    }

    /// Resolve `provider:model` against the storage. `Err` carries a
    /// human-readable reason for the HTTP layer. The returned model has
    /// the ChatGPT token-rotation callback attached when applicable.
    pub async fn resolve(&self, spec: &str) -> std::result::Result<Model, String> {
        let (provider, model) = spec
            .rsplit_once(':')
            .ok_or_else(|| format!("Model `{spec}` is unavailable"))?;
        self.resolve_named(provider, model).await
    }

    /// Resolve provider and model names without interpreting model-name colons.
    pub async fn resolve_named(
        &self,
        provider: &str,
        model: &str,
    ) -> std::result::Result<Model, String> {
        self.call(|reply| ModelCommand::Resolve {
            provider: provider.to_string(),
            model: model.to_string(),
            reply,
        })
        .await
        .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Validate, persist, and activate the default model for newly
    /// spawned agents — atomically in one mailbox turn. Publishes a
    /// `ModelChanged` event on success. Returns the model installed in
    /// the slot (a group's stand-in member).
    pub async fn set_active_model(&self, spec: &str) -> std::result::Result<Model, String> {
        self.call(|reply| ModelCommand::SetActiveModel {
            spec: spec.to_string(),
            reply,
        })
        .await
        .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Resolve and install the daemon-startup default model from the
    /// settings table. Returns the model installed in the slot, or `None`
    /// when no model is configured / resolvable (callers treat that as
    /// "run without a model"). No event is published — this runs before
    /// the HTTP server exists.
    pub async fn activate_default(&self) -> Option<Model> {
        self.call(|reply| ModelCommand::ActivateDefault { reply })
            .await
            .flatten()
    }

    /// Resolve a selection string — `provider:model` or `group:<id>` —
    /// into what an agent runs on.
    pub async fn bind(&self, selection: &str) -> std::result::Result<ModelBinding, String> {
        match parse_selection(selection) {
            ModelSelection::Group(id) => {
                let group = self.load_group(&id).await?;
                bind_group(self, group, &self.cooldowns)
            }
            ModelSelection::Model(_) => self.resolve(selection).await.map(ModelBinding::Model),
        }
    }

    /// The strategy groups in the catalogue.
    pub async fn groups(&self) -> StorageResult<Vec<GroupData>> {
        Ok(self.catalog().await?.groups)
    }

    /// Validate, persist, and return a strategy group. Members must each
    /// resolve against the current catalogue; positions follow list order.
    pub async fn save_group(&self, group: GroupRow) -> std::result::Result<GroupData, String> {
        self.call(|reply| ModelCommand::SaveGroup { group, reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Delete a strategy group (no-op with `Ok(())` when it does not exist).
    pub async fn delete_group(&self, id: &str) -> StorageResult<()> {
        self.call(|reply| ModelCommand::DeleteGroup {
            id: id.to_string(),
            reply,
        })
        .await
        .ok_or_else(|| ModelStorageError::Message(WORKER_GONE.to_string()))?
    }

    /// The group's turn snapshot: members resolved to concrete models.
    pub async fn load_group(&self, id: &str) -> std::result::Result<GroupRuntime, String> {
        self.call(|reply| ModelCommand::LoadGroup {
            id: id.to_string(),
            reply,
        })
        .await
        .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Insert or update a provider row (credentials + base URL).
    pub async fn save_provider(&self, params: &SaveProviderParams) -> StorageResult<()> {
        self.call(|reply| ModelCommand::SaveProvider {
            params: params.clone(),
            reply,
        })
        .await
        .ok_or_else(|| ModelStorageError::Message(WORKER_GONE.to_string()))?
    }

    /// Insert or update a custom model row. Built-in SDK presets are never
    /// accepted here: edits must address an existing storage row.
    pub async fn save_model(&self, params: &SaveModelParams) -> StorageResult<()> {
        self.call(|reply| ModelCommand::SaveModel {
            params: params.clone(),
            reply,
        })
        .await
        .ok_or_else(|| ModelStorageError::Message(WORKER_GONE.to_string()))?
    }

    /// Remove a custom model row. The storage layer refuses built-in
    /// presets (`is_custom = 0`) so this method is safe to expose to any
    /// caller; the frontend still gates by `model.custom` to avoid an
    /// extra round trip.
    pub async fn delete_model(&self, params: &DeleteModelParams) -> StorageResult<()> {
        self.call(|reply| ModelCommand::DeleteModel {
            params: params.clone(),
            reply,
        })
        .await
        .ok_or_else(|| ModelStorageError::Message(WORKER_GONE.to_string()))?
    }

    pub async fn put_setting(&self, key: &str, value: &str) -> StorageResult<()> {
        self.call(|reply| ModelCommand::PutSetting {
            key: key.to_string(),
            value: value.to_string(),
            reply,
        })
        .await
        .ok_or_else(|| ModelStorageError::Message(WORKER_GONE.to_string()))?
    }

    /// Display settings (`settings` table) for hydration.
    pub async fn display_settings(&self) -> DisplaySettings {
        self.call(|reply| ModelCommand::DisplaySettings { reply })
            .await
            .unwrap_or_default()
    }

    /// Typed Ollama embedding configuration from `settings`.
    pub async fn embedding_config(&self) -> std::result::Result<EmbeddingConfigData, String> {
        self.call(|reply| ModelCommand::EmbeddingConfig { reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Persist and return Ollama embedding configuration.
    pub async fn save_embedding_config(
        &self,
        config: text_embedding::EmbeddingConfig,
    ) -> std::result::Result<EmbeddingConfigData, String> {
        self.call(|reply| ModelCommand::SaveEmbeddingConfig {
            config: EmbeddingConfigData(config),
            reply,
        })
        .await
        .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Start a ChatGPT OAuth login: binds the local callback listener and
    /// returns the authorize URL immediately; the flow completes in the
    /// background (persist + event). One flow at a time — the mailbox
    /// serializes this against `login_in_flight`.
    pub async fn start_chatgpt_login(&self) -> std::result::Result<String, String> {
        self.call(|reply| ModelCommand::StartLogin { reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Manual refresh (`POST chatgpt/refresh`): refresh now if a blob
    /// exists, regardless of the should_refresh heuristic.
    pub async fn refresh_chatgpt_now(&self) -> std::result::Result<bool, String> {
        self.call(|reply| ModelCommand::RefreshNow { reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Inspect Gemini OAuth capabilities (whether custom AI Studio OAuth client
    /// is configured via environment variables).
    #[must_use]
    pub fn gemini_oauth_capabilities(&self) -> GeminiOAuthCapabilities {
        gemini_oauth::capabilities_from_env()
    }

    /// Generate a Gemini OAuth authorization URL and store the PKCE session.
    pub async fn gemini_oauth_auth_url(
        &self,
        req: GeminiAuthUrlRequest,
    ) -> std::result::Result<GeminiAuthUrlResponse, String> {
        self.call(|reply| ModelCommand::GeminiAuthUrl { req, reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Exchange a Gemini OAuth callback URL or authorization code for tokens,
    /// run Code Assist project discovery if applicable, and persist credentials.
    pub async fn gemini_oauth_exchange_code(
        &self,
        req: GeminiExchangeCodeRequest,
    ) -> std::result::Result<GeminiLoginSuccess, String> {
        self.call(|reply| ModelCommand::GeminiExchangeCode { req, reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Manual refresh (`POST gemini/refresh`): refresh now if a Gemini OAuth
    /// blob exists.
    pub async fn refresh_gemini_now(&self) -> std::result::Result<bool, String> {
        self.call(|reply| ModelCommand::GeminiRefreshNow { reply })
            .await
            .ok_or_else(|| WORKER_GONE.to_string())?
    }

    /// Startup proactive refresh (8-day/24h rule). Fire-and-forget —
    /// returns false when the command was dropped (worker busy/gone;
    /// counted in [`Self::dropped_commands`]).
    pub fn ensure_fresh(&self) -> bool {
        self.fire(ModelCommand::EnsureFresh)
    }

    /// Fetch a provider's remote catalogue and persist it — fire-and-
    /// forget (the HTTP handler answers 202); completion arrives as a
    /// `CatalogFetched` event. Returns false when the command was
    /// dropped.
    pub fn fetch_remote_catalog(&self, provider: String, base_url: String) -> bool {
        self.fire(ModelCommand::FetchRemoteCatalog { provider, base_url })
    }

    async fn call<R>(&self, build: impl FnOnce(oneshot::Sender<R>) -> ModelCommand) -> Option<R> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx.send(build(reply_tx)).await.ok()?;
        reply_rx.await.ok()
    }

    fn fire(&self, cmd: ModelCommand) -> bool {
        match self.tx.try_send(cmd) {
            Ok(()) => true,
            Err(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }
}

/// Turn a resolved group into the binding an agent runs on: a router over
/// its members, plus the first member as the slot's stand-in model.
fn bind_group(
    handle: &ModelHandle,
    group: GroupRuntime,
    cooldowns: &Arc<Cooldowns>,
) -> std::result::Result<ModelBinding, String> {
    let placeholder = group
        .members
        .first()
        .map(|member| member.model.clone())
        .ok_or_else(|| format!("group `{}` has no usable member", group.name))?;
    Ok(ModelBinding::Group {
        group_id: group.id.clone(),
        group_name: group.name.clone(),
        placeholder,
        router: Arc::new(PoolRouter::new(
            handle.clone(),
            group.id,
            Arc::clone(cooldowns),
        )),
    })
}

/// Reply-carrying call failed because the worker task is gone.
const WORKER_GONE: &str = "model worker is not running";

// ─────────────────────────────────────────────────────────────────────
// Worker
// ─────────────────────────────────────────────────────────────────────

/// Start the model worker over `storage`: builds the mailbox, spawns the
/// worker task, and returns the control handle. `ModelEvent`s flow
/// out through `events`.
///
/// The startup default model is NOT loaded here — call
/// [`ModelHandle::activate_default`] once, before any consumer observes
/// the slot.
pub fn start(
    storage: Arc<dyn ModelStorage>,
    events: mpsc::UnboundedSender<ModelEvent>,
) -> ModelHandle {
    // Capacity 64: model-config traffic is human-paced; a bounded
    // channel surfaces a stuck worker as dropped commands instead of
    // unbounded memory.
    let (tx, rx) = mpsc::channel::<ModelCommand>(64);
    let slot = Arc::new(ArcSwapOption::empty());
    let router_slot: Arc<agentik_core::model_router::RouterSlot> = Arc::new(ArcSwapOption::empty());
    let cooldowns = Arc::new(Cooldowns::default());
    let handle = ModelHandle::new(
        tx.clone(),
        Arc::new(AtomicU64::new(0)),
        Arc::clone(&slot),
        Arc::clone(&router_slot),
        Arc::clone(&cooldowns),
    );
    let worker = ModelWorker {
        tx,
        handle: handle.clone(),
        storage,
        events,
        slot,
        router_slot,
        cooldowns,
        login_in_flight: false,
        gemini_sessions: Arc::new(GeminiSessionStore::new()),
    };
    tokio::spawn(worker.run(rx));
    handle
}

/// The worker itself. All fields are owned by the worker task.
struct ModelWorker {
    tx: mpsc::Sender<ModelCommand>,
    /// A handle back into this worker, for routers the worker creates.
    handle: ModelHandle,
    storage: Arc<dyn ModelStorage>,
    events: mpsc::UnboundedSender<ModelEvent>,
    slot: Arc<ArcSwapOption<Model>>,
    router_slot: Arc<agentik_core::model_router::RouterSlot>,
    cooldowns: Arc<Cooldowns>,
    login_in_flight: bool,
    gemini_sessions: Arc<GeminiSessionStore>,
}

impl ModelWorker {
    async fn run(mut self, mut rx: mpsc::Receiver<ModelCommand>) {
        while let Some(cmd) = rx.recv().await {
            self.handle(cmd).await;
        }
        tracing::debug!("model worker stopped: last handle dropped");
    }

    async fn handle(&mut self, cmd: ModelCommand) {
        match cmd {
            ModelCommand::Catalog { reply } => {
                let _ = reply.send(self.catalog().await);
            }
            ModelCommand::Resolve {
                provider,
                model,
                reply,
            } => {
                let _ = reply.send(self.resolve_parts(&provider, &model).await);
            }
            ModelCommand::SetActiveModel { spec, reply } => {
                let _ = reply.send(self.set_active_model(&spec).await);
            }
            ModelCommand::ActivateDefault { reply } => {
                let _ = reply.send(self.activate_default().await);
            }
            ModelCommand::SaveProvider { params, reply } => {
                let _ = reply.send(self.storage.save_provider(&params).await);
            }
            ModelCommand::SaveModel { params, reply } => {
                let _ = reply.send(self.storage.save_model(&params).await);
            }
            ModelCommand::DeleteModel { params, reply } => {
                let _ = reply.send(self.storage.delete_model(&params).await);
            }
            ModelCommand::SaveGroup { group, reply } => {
                let _ = reply.send(self.save_group(group).await);
            }
            ModelCommand::DeleteGroup { id, reply } => {
                let _ = reply.send(self.storage.delete_group(&id).await.map(|_| ()));
            }
            ModelCommand::LoadGroup { id, reply } => {
                let _ = reply.send(self.load_group(&id).await);
            }
            ModelCommand::PutSetting { key, value, reply } => {
                let _ = reply.send(self.storage.put_setting(&key, &value).await);
            }
            ModelCommand::DisplaySettings { reply } => {
                let _ = reply.send(self.display_settings().await);
            }
            ModelCommand::EmbeddingConfig { reply } => {
                let _ = reply.send(self.embedding_config().await);
            }
            ModelCommand::SaveEmbeddingConfig { config, reply } => {
                let _ = reply.send(self.save_embedding_config(config.0).await);
            }
            ModelCommand::StartLogin { reply } => {
                let _ = reply.send(self.start_login().await);
            }
            ModelCommand::RefreshNow { reply } => {
                self.refresh_now(reply).await;
            }
            ModelCommand::EnsureFresh => self.ensure_fresh().await,
            ModelCommand::FetchRemoteCatalog { provider, base_url } => {
                self.fetch_remote_catalog(provider, base_url).await;
            }
            ModelCommand::PersistChatgptBlob { json, reason } => {
                self.persist_chatgpt_blob(&json, reason).await;
            }
            ModelCommand::LoginCompleted { result } => {
                self.login_completed(result).await;
            }
            ModelCommand::RefreshCompleted { result, reply } => {
                self.refresh_completed(result, reply).await;
            }
            ModelCommand::GeminiAuthUrl { req, reply } => {
                let _ = reply.send(self.gemini_auth_url(req));
            }
            ModelCommand::GeminiExchangeCode { req, reply } => {
                self.gemini_exchange_code(req, reply);
            }
            ModelCommand::GeminiExchangeCompleted { result, reply } => {
                self.gemini_exchange_completed(result, reply).await;
            }
            ModelCommand::GeminiRefreshNow { reply } => {
                self.gemini_refresh_now(reply).await;
            }
            ModelCommand::GeminiRefreshCompleted { result, reply } => {
                self.gemini_refresh_completed(result, reply).await;
            }
            ModelCommand::PersistGeminiBlob { json, reason } => {
                self.persist_gemini_blob(&json, reason).await;
            }
            ModelCommand::RemoteCatalogFetched { provider, result } => {
                self.remote_catalog_fetched(provider, result).await;
            }
        }
    }

    fn publish(&self, event: ModelEvent) {
        // Unbounded: the embedder's bridge is a cheap re-map onto its
        // own hub; never block the worker on observability fan-out.
        let _ = self.events.send(event);
    }

    // ── resolution ──────────────────────────────────────────────────

    fn unavailable(spec: &str) -> String {
        format!("model `{spec}` unavailable (unknown provider/model or missing API key)")
    }

    /// Resolve a spec against storage and attach the token-rotation
    /// callback. Uniform across every path (startup default, spawn
    /// override, per-agent hot-swap) so OAuth-backed models always
    /// persist refreshed tokens.
    async fn resolve(&self, spec: &str) -> std::result::Result<Model, String> {
        // Model names may contain colons; the provider name must not, so
        // split on the LAST colon.
        let Some((provider_name, model_name)) = spec.rsplit_once(':') else {
            return Err(Self::unavailable(spec));
        };
        self.resolve_parts(provider_name, model_name).await
    }

    /// Resolve one `(provider, model)` pair — the form group members are
    /// stored in, which needs no colon splitting.
    async fn resolve_parts(
        &self,
        provider_name: &str,
        model_name: &str,
    ) -> std::result::Result<Model, String> {
        let spec = format!("{provider_name}:{model_name}");
        let auth = self
            .storage
            .provider_auth(provider_name)
            .await
            .map_err(|e: ModelStorageError| e.to_string())?
            .ok_or_else(|| Self::unavailable(&spec))?;
        let db_model = self
            .storage
            .find_model(provider_name, model_name)
            .await
            .map_err(|e: ModelStorageError| e.to_string())?;
        resolve_from_parts(provider_name, model_name, &auth, db_model)
            .map(|model| self.attach_refresh_callback(model))
            .ok_or_else(|| Self::unavailable(&spec))
    }

    // ── strategy groups ────────────────────────────────────────────

    /// Resolve every member of a group, skipping the ones that no longer
    /// resolve (a preset removed by a catalogue refresh, a deleted row).
    async fn load_group(&self, id: &str) -> std::result::Result<GroupRuntime, String> {
        let row = self
            .storage
            .groups()
            .await
            .map_err(|e: ModelStorageError| e.to_string())?
            .into_iter()
            .find(|group| group.id == id)
            .ok_or_else(|| format!("model group `{id}` does not exist"))?;
        let mut members = Vec::new();
        for member in &row.members {
            match self
                .resolve_parts(&member.provider_name, &member.model_name)
                .await
            {
                Ok(model) => members.push(ResolvedMember {
                    provider_name: member.provider_name.clone(),
                    model_name: member.model_name.clone(),
                    weight: member.weight,
                    model,
                }),
                Err(reason) => tracing::warn!(
                    group = %row.name,
                    member = %member.spec(),
                    %reason,
                    "strategy group member is not resolvable; skipping it"
                ),
            }
        }
        Ok(GroupRuntime {
            id: row.id,
            name: row.name,
            strategy: row.strategy,
            members,
        })
    }

    /// The catalogue view of one group: the stored row plus each member's
    /// resolution status.
    async fn group_data(&self, row: GroupRow) -> GroupData {
        let mut health = Vec::with_capacity(row.members.len());
        for member in &row.members {
            health.push(
                match self
                    .resolve_parts(&member.provider_name, &member.model_name)
                    .await
                {
                    Ok(_) => MemberHealth {
                        resolvable: true,
                        reason: None,
                    },
                    Err(reason) => MemberHealth {
                        resolvable: false,
                        reason: Some(reason),
                    },
                },
            );
        }
        GroupData { row, health }
    }

    /// Persist a group after checking it against the live catalogue: every
    /// member must resolve, so a group is never saved in a state where a
    /// turn would skip a member the user just picked.
    async fn save_group(&self, mut group: GroupRow) -> std::result::Result<GroupData, String> {
        group.name = group.name.trim().to_string();
        for (position, member) in group.members.iter_mut().enumerate() {
            member.position = position as u32;
            member.provider_name = member.provider_name.trim().to_string();
            member.model_name = member.model_name.trim().to_string();
        }
        for member in &group.members {
            if let Err(reason) = self
                .resolve_parts(&member.provider_name, &member.model_name)
                .await
            {
                return Err(format!("member `{}`: {reason}", member.spec()));
            }
        }
        let existing = self
            .storage
            .groups()
            .await
            .map_err(|e: ModelStorageError| e.to_string())?;
        if group.id.trim().is_empty() {
            group.id = uuid::Uuid::new_v4().to_string();
            group.created_at = chrono::Utc::now().timestamp_millis();
        }
        if let Some(other) = existing
            .iter()
            .find(|other| other.name == group.name && other.id != group.id)
        {
            return Err(format!("a group named `{}` already exists", other.name));
        }
        self.storage
            .save_group(&group)
            .await
            .map_err(|e: ModelStorageError| match e {
                ModelStorageError::Message(message) => message,
                other => other.to_string(),
            })?;
        Ok(self.group_data(group).await)
    }

    /// Attach the OAuth token-rotation callback: a refreshed blob JSON
    /// is routed back through the mailbox for persistence + event (a
    /// no-op on non-OAuth models).
    fn attach_refresh_callback(&self, model: Model) -> Model {
        let tx = self.tx.clone();
        let is_gemini = model.is_gemini_oauth();
        model.with_token_refreshed(move |blob_json| {
            let cmd = if is_gemini {
                ModelCommand::PersistGeminiBlob {
                    json: blob_json,
                    reason: "gemini_token_refresh",
                }
            } else {
                ModelCommand::PersistChatgptBlob {
                    json: blob_json,
                    reason: "token_refresh",
                }
            };
            if let Err(tokio::sync::mpsc::error::TrySendError::Full(cmd)) = tx.try_send(cmd) {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(cmd).await;
                });
            }
        })
    }

    /// See [`ModelHandle::bind`]; the worker binds inside its own turn so
    /// `set_active_selection` stays atomic.
    async fn bind(&self, selection: &str) -> std::result::Result<ModelBinding, String> {
        match parse_selection(selection) {
            ModelSelection::Group(id) => {
                let group = self.load_group(&id).await?;
                bind_group(&self.handle, group, &self.cooldowns)
            }
            ModelSelection::Model(_) => self.resolve(selection).await.map(ModelBinding::Model),
        }
    }

    /// Make `selection` (a model spec or `group:<id>`) the daemon default:
    /// persist it, install the model slot (a group's first member stands
    /// in) and the default router slot, then publish the change.
    async fn set_active_selection(
        &self,
        selection: &str,
    ) -> std::result::Result<ModelBinding, String> {
        let binding = self.bind(selection).await?;
        self.storage
            .set_active_model(selection)
            .await
            .map_err(|e: ModelStorageError| e.to_string())?;
        // Slots first, event second: a frontend reloading on the event
        // always observes the new default already installed.
        self.slot.store(Some(Arc::new(binding.placeholder())));
        set_router(&self.router_slot, binding.router());
        self.publish(ModelEvent::ModelChanged {
            spec: Some(selection.to_string()),
            reason: "set_default".to_string(),
        });
        Ok(binding)
    }

    async fn set_active_model(&self, spec: &str) -> std::result::Result<Model, String> {
        self.set_active_selection(spec)
            .await
            .map(|binding| binding.placeholder())
    }

    async fn activate_default(&self) -> Option<Model> {
        let selection = self.storage.active_model_spec().await.ok()??;
        match self.bind(&selection).await {
            Ok(binding) => {
                self.slot.store(Some(Arc::new(binding.placeholder())));
                set_router(&self.router_slot, binding.router());
                Some(binding.placeholder())
            }
            // Unresolvable startup model: run without a model, as before.
            Err(e) => {
                tracing::warn!(spec = %selection, error = %e, "startup default model unresolvable");
                None
            }
        }
    }

    // ── catalogue + settings ────────────────────────────────────────

    async fn catalog(&self) -> StorageResult<ModelCatalogData> {
        let providers = self.storage.providers().await?;
        let models = self.storage.models().await?;
        // Thin clients (GUI) have no SDK registry; fold the built-in preset
        // catalogues in here so every consumer sees them. DB rows win.
        let (providers, models) =
            crate::model_bootstrap::catalog_with_sdk_presets(providers, models);
        let active_model = self.storage.active_model_spec().await?;
        let openai_token = match self.storage.chatgpt_blob_json().await? {
            Some(json) => TokenBlob::from_json(&json)
                .ok()
                .map(|blob| OpenaiTokenHealth {
                    present: true,
                    expired: blob.access_token_expired(),
                    email: blob.email,
                    plan_type: blob.plan_type,
                    last_refresh: blob.last_refresh,
                }),
            None => None,
        };
        let gemini_token = match self.storage.gemini_blob_json().await? {
            Some(json) => GeminiTokenBlob::from_json(&json)
                .ok()
                .map(|blob| GeminiTokenHealth {
                    present: true,
                    expired: blob.access_token_expired(),
                    oauth_type: Some(blob.oauth_type.as_str().to_string()),
                    project_id: blob.project_id.clone(),
                    tier_id: blob.tier_id.clone(),
                    email: blob.email.clone(),
                }),
            None => None,
        };
        let mut groups = Vec::new();
        for row in self.storage.groups().await? {
            groups.push(self.group_data(row).await);
        }
        Ok(ModelCatalogData {
            providers,
            models,
            active_model,
            openai_token,
            gemini_token,
            groups,
        })
    }

    async fn display_settings(&self) -> DisplaySettings {
        let get = |key: &str| {
            let key = key.to_string();
            async move {
                matches!(
                    self.storage.get_setting(&key).await,
                    Ok(Some(value)) if value == "1"
                )
            }
        };
        DisplaySettings {
            collapse_thinking: get("collapse_thinking").await,
            collapse_tool_calls: get("collapse_tool_calls").await,
            collapse_tool_results: get("collapse_tool_results").await,
            hide_tool_results: get("hide_tool_results").await,
            chat_only: get("chat_only").await,
        }
    }

    async fn embedding_config(&self) -> std::result::Result<EmbeddingConfigData, String> {
        match self.storage.get_setting(EMBEDDING_CONFIG_KEY).await {
            Ok(Some(json)) => serde_json::from_str(&json)
                .map(EmbeddingConfigData)
                .map_err(|e| format!("invalid embedding settings: {e}")),
            Ok(None) => Ok(EmbeddingConfigData(
                text_embedding::EmbeddingConfig::default(),
            )),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn save_embedding_config(
        &self,
        config: text_embedding::EmbeddingConfig,
    ) -> std::result::Result<EmbeddingConfigData, String> {
        validate_embedding_config(&config)?;
        let json = serde_json::to_string(&config).map_err(|e| e.to_string())?;
        self.storage
            .put_setting(EMBEDDING_CONFIG_KEY, &json)
            .await
            .map_err(|e| e.to_string())?;
        Ok(EmbeddingConfigData(config))
    }

    // ── ChatGPT OAuth ───────────────────────────────────────────────

    /// The stored ChatGPT token blob, if any.
    async fn chatgpt_blob(&self) -> Option<TokenBlob> {
        let json = self.storage.chatgpt_blob_json().await.ok()??;
        TokenBlob::from_json(&json).ok()
    }

    async fn start_login(&mut self) -> std::result::Result<String, String> {
        if self.login_in_flight {
            return Err(
                "a ChatGPT login flow is already in progress (one callback listener at a time)"
                    .to_string(),
            );
        }
        const HOST_ID_KEY: &str = "runtime.oauth.chatgpt_host_id";
        let host_id = match self
            .storage
            .get_setting(HOST_ID_KEY)
            .await
            .map_err(|e| e.to_string())?
        {
            Some(host_id) => host_id,
            None => {
                let host_id = format!("urn:uuid:{}", uuid::Uuid::new_v4());
                self.storage
                    .put_setting(HOST_ID_KEY, &host_id)
                    .await
                    .map_err(|e| e.to_string())?;
                host_id
            }
        };
        let previous = self.chatgpt_blob().await.and_then(|blob| blob.registration);
        let (url, waiter) = agentik_sdk::provider::openai::siwc::Login::start(&host_id, previous)?;
        self.login_in_flight = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = waiter.wait().await;
            let _ = tx.send(ModelCommand::LoginCompleted { result }).await;
        });
        Ok(url)
    }

    async fn login_completed(&mut self, result: std::result::Result<TokenBlob, String>) {
        self.login_in_flight = false;
        let event = match result {
            Ok(blob) => {
                let success = LoginSuccess {
                    email: blob.email.clone(),
                    plan_type: blob.plan_type.clone(),
                };
                match blob.to_json() {
                    Ok(json) => match self.storage.save_chatgpt_blob_json(&json).await {
                        Ok(()) => {
                            self.publish(ModelEvent::ModelChanged {
                                spec: None,
                                reason: "chatgpt_login".to_string(),
                            });
                            self.fetch_remote_catalog("openai".to_string(), String::new())
                                .await;
                            ModelEvent::ChatgptLogin {
                                result: Ok(success),
                            }
                        }
                        Err(e) => ModelEvent::ChatgptLogin {
                            result: Err(e.to_string()),
                        },
                    },
                    Err(e) => ModelEvent::ChatgptLogin { result: Err(e) },
                }
            }
            Err(e) => ModelEvent::ChatgptLogin { result: Err(e) },
        };
        self.publish(event);
    }

    async fn refresh_now(&self, reply: oneshot::Sender<std::result::Result<bool, String>>) {
        let Some(blob) = self.chatgpt_blob().await else {
            let _ = reply.send(Ok(false));
            return;
        };
        self.spawn_refresh(blob, Some(reply));
    }

    async fn ensure_fresh(&self) {
        if let Some(blob) = self.chatgpt_blob().await
            && blob.should_refresh()
        {
            self.spawn_refresh(blob, None);
        }
        if let Some(blob) = self.gemini_blob().await
            && blob.should_refresh()
        {
            self.spawn_gemini_refresh(blob, None);
        }
    }

    /// Network work happens off the mailbox; the result reports back as
    /// a [`ModelCommand::RefreshCompleted`].
    fn spawn_refresh(
        &self,
        blob: TokenBlob,
        reply: Option<oneshot::Sender<std::result::Result<bool, String>>>,
    ) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = oauth::refresh_blob(&blob).await;
            let _ = tx
                .send(ModelCommand::RefreshCompleted { result, reply })
                .await;
        });
    }

    async fn refresh_completed(
        &self,
        result: std::result::Result<TokenBlob, String>,
        reply: Option<oneshot::Sender<std::result::Result<bool, String>>>,
    ) {
        let outcome: std::result::Result<(), String> = async {
            let blob = result?;
            if !self.accept_chatgpt_refresh(&blob).await {
                return Ok(());
            }
            let json = blob.to_json()?;
            self.storage
                .save_chatgpt_blob_json(&json)
                .await
                .map_err(|e: ModelStorageError| e.to_string())
        }
        .await;
        match outcome {
            Ok(()) => {
                self.publish(ModelEvent::ModelChanged {
                    spec: None,
                    reason: "token_refresh".to_string(),
                });
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(true));
                }
            }
            Err(e) => {
                if let Some(reply) = reply {
                    let _ = reply.send(Err(e));
                } else {
                    // Non-fatal: 401 self-healing retries on next startup.
                    tracing::warn!(error = %e, "chatgpt ensure-fresh refresh failed");
                }
            }
        }
    }

    async fn accept_chatgpt_refresh(&self, updated: &TokenBlob) -> bool {
        let Some(current) = self.chatgpt_blob().await else {
            return false;
        };
        match (&current.registration, &updated.registration) {
            (Some(current_reg), Some(updated_reg)) => {
                current_reg.session_id == updated_reg.session_id
                    && updated.last_refresh > current.last_refresh
            }
            (None, None) => true,
            _ => false,
        }
    }

    async fn persist_chatgpt_blob(&self, json: &str, reason: &'static str) {
        let Ok(updated) = TokenBlob::from_json(json) else {
            return;
        };
        if !self.accept_chatgpt_refresh(&updated).await {
            return;
        }
        match self.storage.save_chatgpt_blob_json(json).await {
            Ok(()) => {
                tracing::info!("chatgpt token refreshed and persisted by daemon");
                self.publish(ModelEvent::ModelChanged {
                    spec: None,
                    reason: reason.to_string(),
                });
            }
            Err(e) => {
                tracing::error!(error = %e, "chatgpt token refresh persist failed");
            }
        }
    }

    // ── Gemini OAuth ────────────────────────────────────────────────

    async fn gemini_blob(&self) -> Option<GeminiTokenBlob> {
        let json = self.storage.gemini_blob_json().await.ok()??;
        GeminiTokenBlob::from_json(&json).ok()
    }

    fn gemini_auth_url(
        &self,
        req: GeminiAuthUrlRequest,
    ) -> std::result::Result<GeminiAuthUrlResponse, String> {
        let cfg = GeminiOAuthClientConfig::from_env();
        gemini_oauth::generate_auth_url(&self.gemini_sessions, &cfg, req)
    }

    fn gemini_exchange_code(
        &self,
        req: GeminiExchangeCodeRequest,
        reply: oneshot::Sender<std::result::Result<GeminiLoginSuccess, String>>,
    ) {
        let sessions = Arc::clone(&self.gemini_sessions);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let cfg = GeminiOAuthClientConfig::from_env();
            let result = gemini_oauth::exchange_code(&sessions, &cfg, req).await;
            let _ = tx.try_send(ModelCommand::GeminiExchangeCompleted { result, reply });
        });
    }

    async fn gemini_exchange_completed(
        &self,
        result: std::result::Result<GeminiTokenBlob, String>,
        reply: oneshot::Sender<std::result::Result<GeminiLoginSuccess, String>>,
    ) {
        let outcome: std::result::Result<GeminiLoginSuccess, String> = async {
            let blob = result?;
            let success = GeminiLoginSuccess {
                oauth_type: blob.oauth_type.as_str().to_string(),
                project_id: blob.project_id.clone(),
                tier_id: blob.tier_id.clone(),
                email: blob.email.clone(),
            };
            let json = blob.to_json()?;
            let base_url = blob.effective_base_url();
            self.storage
                .save_gemini_blob_json(&json, base_url)
                .await
                .map_err(|e: ModelStorageError| e.to_string())?;
            Ok(success)
        }
        .await;

        match &outcome {
            Ok(success) => {
                self.publish(ModelEvent::ModelChanged {
                    spec: None,
                    reason: "gemini_login".to_string(),
                });
                self.publish(ModelEvent::GeminiLogin {
                    result: Ok(success.clone()),
                });
            }
            Err(err) => {
                self.publish(ModelEvent::GeminiLogin {
                    result: Err(err.clone()),
                });
            }
        }
        let _ = reply.send(outcome);
    }

    async fn gemini_refresh_now(&self, reply: oneshot::Sender<std::result::Result<bool, String>>) {
        let Some(blob) = self.gemini_blob().await else {
            let _ = reply.send(Ok(false));
            return;
        };
        self.spawn_gemini_refresh(blob, Some(reply));
    }

    fn spawn_gemini_refresh(
        &self,
        blob: GeminiTokenBlob,
        reply: Option<oneshot::Sender<std::result::Result<bool, String>>>,
    ) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = gemini_oauth::refresh_blob(&blob).await;
            let _ = tx.try_send(ModelCommand::GeminiRefreshCompleted { result, reply });
        });
    }

    async fn gemini_refresh_completed(
        &self,
        result: std::result::Result<GeminiTokenBlob, String>,
        reply: Option<oneshot::Sender<std::result::Result<bool, String>>>,
    ) {
        let outcome: std::result::Result<(), String> = async {
            let blob = result?;
            let json = blob.to_json()?;
            let base_url = blob.effective_base_url();
            self.storage
                .save_gemini_blob_json(&json, base_url)
                .await
                .map_err(|e: ModelStorageError| e.to_string())
        }
        .await;
        match outcome {
            Ok(()) => {
                self.publish(ModelEvent::ModelChanged {
                    spec: None,
                    reason: "gemini_token_refresh".to_string(),
                });
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(true));
                }
            }
            Err(e) => {
                if let Some(reply) = reply {
                    let _ = reply.send(Err(e));
                } else {
                    tracing::warn!(error = %e, "gemini ensure-fresh refresh failed");
                }
            }
        }
    }

    async fn persist_gemini_blob(&self, json: &str, reason: &'static str) {
        let base_url = GeminiTokenBlob::from_json(json)
            .map(|b| b.effective_base_url())
            .unwrap_or(gemini_oauth::GEMINI_CLI_BASE_URL);
        match self.storage.save_gemini_blob_json(json, base_url).await {
            Ok(()) => {
                tracing::info!("gemini token refreshed and persisted by daemon");
                self.publish(ModelEvent::ModelChanged {
                    spec: None,
                    reason: reason.to_string(),
                });
            }
            Err(e) => {
                tracing::error!(error = %e, "gemini token refresh persist failed");
            }
        }
    }

    // ── remote catalogue ────────────────────────────────────────────

    async fn fetch_remote_catalog(&self, provider: String, base_url: String) {
        let provider_type = ProviderType::from(provider.as_str());
        // The openai catalogue authenticates with the stored ChatGPT
        // login — read it here (inside the worker) and hand the snapshot
        // to the network task.
        let openai_blob = if matches!(provider_type, ProviderType::Openai) {
            self.chatgpt_blob().await
        } else {
            None
        };
        let ollama_key = if matches!(provider_type, ProviderType::Ollama) {
            self.storage
                .provider_auth(&provider)
                .await
                .ok()
                .flatten()
                .map(|auth| auth.api_key)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = if matches!(provider_type, ProviderType::Openai) {
                match openai_blob {
                    Some(blob) if blob.registration.is_some() => {
                        OpenaiProvider::fetch_plan_catalog(&blob.access_token).await
                    }
                    Some(blob) => {
                        OpenaiProvider::fetch_remote_catalog(
                            &base_url,
                            &blob.access_token,
                            &blob.account_id,
                        )
                        .await
                    }
                    None => Err("openai model catalogue requires a ChatGPT login".to_string()),
                }
            } else if matches!(provider_type, ProviderType::Ollama) {
                OllamaProvider::fetch_remote_catalog_with_auth(&base_url, &ollama_key).await
            } else {
                OpenrouterProvider::fetch_remote_catalog(&base_url).await
            };
            let _ = tx.try_send(ModelCommand::RemoteCatalogFetched { provider, result });
        });
    }

    async fn remote_catalog_fetched(
        &self,
        provider: String,
        result: std::result::Result<Vec<ModelInfo>, String>,
    ) {
        let event = match result {
            Ok(models_info) => match self
                .storage
                .replace_provider_models(&provider, &models_info)
                .await
            {
                Ok(count) => ModelEvent::CatalogFetched {
                    provider: provider.clone(),
                    result: Ok(count),
                },
                Err(e) => ModelEvent::CatalogFetched {
                    provider: provider.clone(),
                    result: Err(e.to_string()),
                },
            },
            Err(e) => ModelEvent::CatalogFetched {
                provider,
                result: Err(e),
            },
        };
        self.publish(event);
    }
}
