//! The fully resolved [`RuntimeConfig`](super::RuntimeConfig) and its
//! env/default resolution logic.

use std::path::PathBuf;

use autonomics_config::{
    ExternalResourcesConfig, RuntimeGatewayConfig, RuntimeHttpConfig, RuntimeOAuthConfig,
    RuntimeTectonicConfig,
};
use bib_base::BibHttpOptions;

use super::builder::RuntimeConfigBuilder;
use super::defaults::*;
use super::prompt::system_prompt;

// ---------------------------------------------------------------------------
// RuntimeConfig
// ---------------------------------------------------------------------------

/// Fully resolved configuration for a single agent runtime.
///
/// Built via [`RuntimeConfig::builder()`] (or [`RuntimeConfig::default()`]
/// for the current hard-coded defaults) and consumed by
/// [`RuntimeHost::open`](crate::RuntimeHost::open).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RuntimeConfig {
    /// Human-readable name for this runtime instance (useful in multi-agent
    /// setups and log messages).
    pub name: String,

    // ── Storage ───────────────────────────────────────────────────────
    /// Root directory for the virtual file system exposed to agent tools
    /// (downloads, scratch files, artifacts).
    pub data_dir: PathBuf,

    /// Directory for agent-internal state.
    pub state_dir: PathBuf,

    /// Path to the bibliography SQLite database.
    pub bib_db_path: PathBuf,

    /// Path to the TUI / application SQLite database (model config, settings).
    pub app_db_path: PathBuf,

    /// Path to the agent persistence database (Turso/SQLite). Stores agent
    /// registry, session logs (WAL), and memory snapshots for cross-process
    /// recovery.
    pub agent_db: PathBuf,

    /// Path to the persistent-memory knowledge database (Turso/SQLite).
    #[serde(default = "default_knowledge_db_path")]
    pub knowledge_db_path: PathBuf,

    /// Path to the wiki knowledge database (Turso/SQLite).
    #[serde(default = "default_wiki_db_path")]
    pub wiki_db_path: PathBuf,

    /// Path to the independent ACP harness/session database (Turso/SQLite).
    #[serde(default = "default_acp_db_path")]
    pub acp_db_path: PathBuf,

    // ── External service credentials ──────────────────────────────────
    /// OpenGWAS API token. If `None`, the runtime attempts to read it from
    /// the [`ENV_OPENGWAS_TOKEN`] env var at construction time.
    pub opengwas_token: Option<String>,

    /// OpenGWAS on-disk cache directory override. If `None`, the opengwas
    /// crate's own resolution logic is used (env → `$HOME/.cache/opengwas`
    /// → temp dir).
    pub opengwas_cache_dir: Option<PathBuf>,

    // ── Prompts ───────────────────────────────────────────────────────
    /// Short identity string prepended to the system prompt.
    pub agent_identity: String,

    /// Long-form system prompt section describing the agent's competencies
    /// and behavioral guidelines. If `None`, the built-in default
    /// ([`system_prompt`]) is used.
    pub system_prompt: Option<String>,

    // ── Feature flags ─────────────────────────────────────────────────
    /// Whether to enable bibliography tools (lit_search, bib_*, etc.).
    pub enable_bibliography: bool,

    /// Whether to enable manuscript tools (manuscript_list/read/create/edit/write/compile, etc.).
    pub enable_writing: bool,

    /// Whether to enable OpenGWAS tools. Requires a valid token.
    pub enable_opengwas: bool,

    /// Whether to enable Open Targets Platform tools.
    pub enable_opentargets: bool,

    /// Whether to enable GWAS Catalog tools.
    #[serde(default = "default_true")]
    pub enable_gwascatalog: bool,

    /// Whether to enable ChEMBL tools.
    #[serde(default = "default_true")]
    pub enable_chembl: bool,

    /// Whether to enable RCSB PDB structure tools.
    #[serde(default = "default_true")]
    pub enable_rcsb: bool,

    /// Whether to enable STRING protein-association tools.
    #[serde(default = "default_true")]
    pub enable_string: bool,

    /// Whether to enable KEGG tools.
    #[serde(default = "default_true")]
    /// Whether to enable KEGG tools.
    pub enable_kegg: bool,

    /// Whether agent browser sessions should run their Chromium process with
    /// `--no-sandbox` (needed inside most containers).
    #[serde(default)]
    pub browser_no_sandbox: bool,

    /// Whether agent browser sessions run headless (default `true`); pass
    /// `false` to `RuntimeConfig::builder` for local debugging sessions.
    #[serde(default = "default_true")]
    pub browser_headless: bool,

    /// Directory used by agent browser sessions for Chromium downloads.
    ///
    /// `None` resolves to `<state_dir>/browser-downloads`; the directory is
    /// mounted in the agent VFS at `/browser-downloads`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_download_dir: Option<PathBuf>,

    /// Inject persistent memory and expose memory read/search tools.
    #[serde(default = "default_true")]
    pub use_memory: bool,
    /// Generate and consolidate persistent memory for root-level agents.
    #[serde(default = "default_true")]
    pub generate_memory: bool,
    /// Default text-embedding provider configuration, persisted via
    /// the gateway's embedding-config endpoints; per-feature consumers
    /// (bibliography semantic search) construct their own embedders
    /// from it.
    #[serde(default)]
    pub embedding: text_embedding::EmbeddingConfig,

    // ── Agent instance lifecycle (virtual actor) ─────────────────────
    /// Idle duration after which the host passivates a live agent
    /// instance (graceful persist + registry eviction). The identity and
    /// history stay in storage; the next message re-activates the agent.
    /// `None` disables passivation — instances live until explicitly shut
    /// down. Passivation only fires on idle-compatible statuses with no
    /// in-flight background work.
    #[serde(default = "default_agent_idle_ttl")]
    pub agent_idle_ttl: Option<std::time::Duration>,

    /// Whether tool-returned images are re-attached for the model:
    /// `auto` (only for vision models), `always` or `never`.
    #[serde(default = "default_tool_images")]
    pub tool_images: String,

    // ── HTTP client (shared via `BibShared`) ─────────────────────────
    /// Configuration for the process-wide `reqwest::Client` used by
    /// every literature source (PubMed / arXiv / bioRxiv) and by the
    /// Europe PMC full-text fetcher. Touched fields flow through env
    /// vars [`ENV_HTTP_USER_AGENT`], [`ENV_HTTP_CONNECT_TIMEOUT_SECS`],
    /// [`ENV_HTTP_REQUEST_TIMEOUT_SECS`], and [`ENV_HTTP_PROXY`].
    #[serde(default)]
    pub bib_http: BibHttpOptions,
    /// Embedded manuscript compiler settings (`runtime.tectonic`).
    #[serde(default)]
    pub tectonic: RuntimeTectonicConfig,
    /// Daemon listen address (`runtime.gateway`).
    #[serde(default)]
    pub gateway: RuntimeGatewayConfig,
    /// Provider sign-in client settings (`runtime.oauth`). Secrets are
    /// opened; never log or serialize this field to an untrusted sink.
    #[serde(default)]
    pub oauth: RuntimeOAuthConfig,
    /// External scientific database and PDF extraction credentials
    /// (`external.resources`). Secrets are opened; never log or serialize
    /// this field to an untrusted sink.
    #[serde(default)]
    pub external_resources: ExternalResourcesConfig,
    /// Central resource downloader policy, transport limits, and object-store
    /// profiles. Defaults to deny-all network sources.
    #[serde(default)]
    pub downloader: resource_downloader::DownloaderConfig,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self::resolve(None)
    }
}

fn default_true() -> bool {
    true
}

fn default_tool_images() -> String {
    "auto".to_string()
}

/// Serde default for [`RuntimeConfig::agent_idle_ttl`]: 15 minutes.
fn default_agent_idle_ttl() -> Option<std::time::Duration> {
    Some(std::time::Duration::from_secs(15 * 60))
}

fn default_wiki_db_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| {
            PathBuf::from(h)
                .join(DEFAULT_STATE_DIR)
                .join(DEFAULT_WIKI_DB)
        })
        .unwrap_or_else(|| PathBuf::from(DEFAULT_WIKI_DB))
}

fn default_acp_db_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| {
            PathBuf::from(h)
                .join(DEFAULT_STATE_DIR)
                .join(DEFAULT_ACP_DB)
        })
        .unwrap_or_else(|| PathBuf::from(DEFAULT_ACP_DB))
}

fn default_knowledge_db_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| {
            PathBuf::from(h)
                .join(DEFAULT_STATE_DIR)
                .join(DEFAULT_KNOWLEDGE_DB)
        })
        .unwrap_or_else(|| PathBuf::from(DEFAULT_KNOWLEDGE_DB))
}

impl RuntimeConfig {
    /// Create a new [`RuntimeConfigBuilder`].
    pub fn builder() -> RuntimeConfigBuilder {
        RuntimeConfigBuilder::new()
    }

    /// Resolve all fields from environment variables + defaults.
    ///
    /// Pass `base` to overlay explicit values from a partially-filled
    /// builder; pass `None` for the pure env+default resolution.
    pub(crate) fn resolve(base: Option<&RuntimeConfigBuilder>) -> Self {
        let data_dir = base
            .and_then(|b| b.data_dir.clone())
            .or_else(|| env_path(ENV_DATA_DIR))
            .unwrap_or_else(|| {
                // Default: $HOME/.autonomics/data (absolute, independent of CWD).
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(DEFAULT_DATA_DIR))
                    .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR))
            });

        let state_dir = base
            .and_then(|b| b.state_dir.clone())
            .or_else(|| env_path(ENV_STATE_DIR))
            .unwrap_or_else(|| {
                // Default: ~/.autonomics (absolute, independent of CWD).
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(DEFAULT_STATE_DIR))
                    .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR))
            });

        let bib_db_path = base
            .and_then(|b| b.bib_db_path.clone())
            .or_else(|| env_path(ENV_BIB_DB))
            .unwrap_or_else(|| state_dir.join(DEFAULT_BIB_DB));

        let app_db_path = base
            .and_then(|b| b.app_db_path.clone())
            .or_else(|| env_path(ENV_CONFIG_DB))
            .or_else(|| env_path(ENV_APP_DB))
            .unwrap_or_else(|| state_dir.join(DEFAULT_APP_DB));

        // The unified configuration database, when it exists. It is opened
        // read-mostly here (opening it also completes any pending
        // migration); a database that cannot be opened is reported and
        // skipped so a broken one degrades to env + defaults for the
        // non-secret settings rather than blocking every front-end.
        // The daemon and the model store still fail hard on it.
        let config_db = open_config_db(&app_db_path);
        let section = |namespace: &str| -> Option<autonomics_config::Resolved> {
            config_db
                .as_ref()
                .and_then(|store| store.resolve(namespace, None).ok())
        };
        let http = section("runtime.http");
        let memory = section("runtime.memory");
        let agent = section("runtime.agent");
        let tectonic = section("runtime.tectonic");
        let gateway = section("runtime.gateway");
        let oauth = section("runtime.oauth");
        let external_resources: ExternalResourcesConfig = section("external.resources")
            .unwrap_or_else(|| autonomics_config::resolve::<ExternalResourcesConfig>(None, None))
            .typed()
            .unwrap_or_default();
        let agent_field = |name: &str| agent.as_ref().and_then(|r| r.values.get(name).cloned());

        let agent_db = base
            .and_then(|b| b.agent_db.clone())
            .unwrap_or_else(|| state_dir.join(DEFAULT_AGENT_DB));

        let knowledge_db_path = base
            .and_then(|b| b.knowledge_db_path.clone())
            .or_else(|| env_path(ENV_KNOWLEDGE_DB))
            .unwrap_or_else(|| state_dir.join(DEFAULT_KNOWLEDGE_DB));

        let wiki_db_path = base
            .and_then(|b| b.wiki_db_path.clone())
            .or_else(|| env_path(ENV_WIKI_DB))
            .unwrap_or_else(|| state_dir.join(DEFAULT_WIKI_DB));

        let acp_db_path = base
            .and_then(|b| b.acp_db_path.clone())
            .or_else(|| env_path(ENV_ACP_DB))
            .unwrap_or_else(|| state_dir.join(DEFAULT_ACP_DB));

        let browser_download_dir = base
            .and_then(|b| b.browser_download_dir.clone())
            .or_else(|| env_path(ENV_BROWSER_DOWNLOAD_DIR))
            .or_else(|| {
                agent_field("browser_download_dir").and_then(|v| v.as_str().map(PathBuf::from))
            });
        let name = base
            .and_then(|b| b.name.clone())
            .unwrap_or_else(|| "default".to_string());

        let opengwas_token = base
            .and_then(|b| b.opengwas_token.clone())
            .or_else(|| external_resources.opengwas_token.clone());

        let opengwas_cache_dir = base.and_then(|b| b.opengwas_cache_dir.clone()).or_else(|| {
            external_resources
                .opengwas_cache_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });

        let agent_identity = base
            .and_then(|b| b.agent_identity.clone())
            .unwrap_or_else(|| DEFAULT_AGENT_IDENTITY.to_string());

        let system_prompt = base.and_then(|b| b.system_prompt.clone());

        let resolve_flag =
            |b: Option<&RuntimeConfigBuilder>,
             getter: fn(&RuntimeConfigBuilder) -> Option<bool>,
             default: bool| { b.and_then(getter).unwrap_or(default) };
        let resolve_env_flag = |explicit: Option<bool>, env: &'static str| {
            explicit.or_else(|| {
                std::env::var(env)
                    .ok()
                    .and_then(|value| match value.as_str() {
                        "1" | "true" | "yes" | "on" => Some(true),
                        "0" | "false" | "no" | "off" => Some(false),
                        _ => None,
                    })
            })
        };

        Self {
            name,
            data_dir,
            state_dir,
            bib_db_path,
            app_db_path,
            agent_db,
            knowledge_db_path,
            wiki_db_path,
            acp_db_path,
            opengwas_token,
            opengwas_cache_dir,
            agent_identity,
            system_prompt,
            enable_bibliography: resolve_flag(base, |b| b.enable_bibliography, true),
            enable_writing: resolve_flag(base, |b| b.enable_writing, true),
            enable_opengwas: resolve_flag(base, |b| b.enable_opengwas, true),
            enable_opentargets: resolve_flag(base, |b| b.enable_opentargets, true),
            enable_gwascatalog: resolve_flag(base, |b| b.enable_gwascatalog, true),
            enable_chembl: resolve_flag(base, |b| b.enable_chembl, true),
            enable_rcsb: resolve_flag(base, |b| b.enable_rcsb, true),
            enable_string: resolve_flag(base, |b| b.enable_string, true),
            enable_kegg: resolve_flag(base, |b| b.enable_kegg, true),
            browser_no_sandbox: resolve_flag(
                base,
                |b| b.browser_no_sandbox,
                agent_bool(&agent_field, "browser_no_sandbox").unwrap_or(false),
            ),
            browser_headless: resolve_flag(
                base,
                |b| b.browser_headless,
                agent_bool(&agent_field, "browser_headless").unwrap_or(true),
            ),
            browser_download_dir,
            use_memory: resolve_env_flag(base.and_then(|b| b.use_memory), ENV_USE_MEMORY)
                .or(section_bool(&memory, "use_memory"))
                .unwrap_or(true),
            generate_memory: resolve_env_flag(
                base.and_then(|b| b.generate_memory),
                ENV_GENERATE_MEMORY,
            )
            .or(section_bool(&memory, "generate_memory"))
            .unwrap_or(true),
            embedding: base.and_then(|b| b.embedding.clone()).unwrap_or_default(),
            agent_idle_ttl: base.and_then(|b| b.agent_idle_ttl).or_else(|| {
                match agent_field("idle_ttl_secs").and_then(|v| v.as_u64()) {
                    // `0` stored means "never passivate".
                    Some(0) => None,
                    Some(secs) => Some(std::time::Duration::from_secs(secs)),
                    None => default_agent_idle_ttl(),
                }
            }),
            tool_images: agent_field("tool_images")
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(default_tool_images),
            bib_http: resolve_bib_http(base, http.as_ref()),
            tectonic: tectonic
                .as_ref()
                .and_then(|r| r.typed().ok())
                .unwrap_or_default(),
            gateway: gateway
                .as_ref()
                .and_then(|r| r.typed().ok())
                .unwrap_or_default(),
            oauth: oauth
                .as_ref()
                .and_then(|r| r.typed().ok())
                .unwrap_or_default(),
            external_resources,
            downloader: base.and_then(|b| b.downloader.clone()).unwrap_or_default(),
        }
    }
}
impl RuntimeConfig {
    /// Return the system prompt, falling back to the built-in default.
    pub fn system_prompt_or_default(&self) -> String {
        self.system_prompt.clone().unwrap_or_else(system_prompt)
    }

    /// Return a display-friendly summary for logging.
    pub fn summary(&self) -> String {
        format!(
            "RuntimeConfig {{ name: {:?}, data_dir: {}, state_dir: {}, \
             bib_db: {}, app_db: {}, knowledge_db: {}, \
             bib: {}, opengwas: {}, \
             opentargets: {}, gwascatalog: {}, chembl: {}, rcsb: {}, string: {}, kegg: {}, \
             browser_headless: {}, browser_no_sandbox: {}, \
             browser_download_dir: {}, tool_images: {} }}",
            self.name,
            self.data_dir.display(),
            self.state_dir.display(),
            self.bib_db_path.display(),
            self.app_db_path.display(),
            self.knowledge_db_path.display(),
            self.enable_bibliography,
            self.enable_opengwas,
            self.enable_opentargets,
            self.enable_gwascatalog,
            self.enable_chembl,
            self.enable_rcsb,
            self.enable_string,
            self.enable_kegg,
            self.browser_headless,
            self.browser_no_sandbox,
            self.browser_download_dir
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "<state_dir>/browser-downloads".to_string()),
            self.tool_images,
        )
    }
}
fn section_bool(section: &Option<autonomics_config::Resolved>, field: &str) -> Option<bool> {
    section
        .as_ref()
        .and_then(|r| r.values.get(field))
        .and_then(serde_json::Value::as_bool)
}

fn agent_bool(field: &dyn Fn(&str) -> Option<serde_json::Value>, name: &str) -> Option<bool> {
    field(name).as_ref().and_then(serde_json::Value::as_bool)
}

/// Open the configuration database if it exists, to read it only: no
/// key is created and no migration is run here, so resolving settings
/// never alters what the database holds (the daemon and `autonomics
/// config` writes own that). A database holding sealed secrets without
/// its key is reported and treated as absent here; the model store
/// refuses it outright when the daemon starts.
fn open_config_db(app_db_path: &std::path::Path) -> Option<autonomics_config::ConfigStore> {
    if !app_db_path.exists() {
        return None;
    }
    match autonomics_config::ConfigStore::open_existing_readonly(app_db_path) {
        Ok(Some(store)) => Some(store),
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(
                db = %app_db_path.display(),
                %error,
                "configuration database unavailable; using environment variables and defaults"
            );
            None
        }
    }
}

/// Resolve [`BibHttpOptions`] from the builder overlay and the
/// `runtime.http` section (environment variable over the stored value).
/// Builder-explicit fields win; a field the builder leaves unset takes the
/// section's value when the environment or the database sets one, and
/// stays `None` otherwise (i.e. the default applied by
/// [`BibHttpOptions::apply_to`]).
fn resolve_bib_http(
    base: Option<&RuntimeConfigBuilder>,
    http: Option<&autonomics_config::Resolved>,
) -> BibHttpOptions {
    let overlay = base.and_then(|b| b.bib_http.clone());
    // Only a field the environment or the database actually sets is
    // carried over, so the client builder keeps applying its own defaults.
    let set = |name: &str| -> Option<serde_json::Value> {
        http.filter(|r| {
            r.origins
                .get(name)
                .is_some_and(|o| o.source != autonomics_config::ConfigSource::Default)
        })
        .and_then(|r| r.values.get(name).cloned())
    };
    let text = |name: &str| set(name).and_then(|v| v.as_str().map(str::to_string));
    let secs = |name: &str| {
        set(name)
            .and_then(|v| v.as_u64())
            .map(std::time::Duration::from_secs)
    };
    BibHttpOptions {
        user_agent: overlay
            .as_ref()
            .and_then(|o| o.user_agent.clone())
            .or_else(|| text("user_agent")),
        connect_timeout: overlay
            .as_ref()
            .and_then(|o| o.connect_timeout)
            .or_else(|| secs("connect_timeout_secs")),
        request_timeout: overlay
            .as_ref()
            .and_then(|o| o.request_timeout)
            .or_else(|| secs("request_timeout_secs")),
        proxy_url: overlay
            .as_ref()
            .and_then(|o| o.proxy_url.clone())
            .or_else(|| text("proxy_url")),
        accept_invalid_certs: overlay
            .as_ref()
            .and_then(|o| o.accept_invalid_certs)
            .or_else(|| set("accept_invalid_certs").and_then(|v| v.as_bool())),
    }
}

/// Hand the resolved provider sign-in settings to the agent SDK, ahead of
/// the environment variables they were read from. Called once by the host
/// that owns the configuration.
pub fn install_oauth_settings(oauth: &RuntimeOAuthConfig) {
    let settings = [
        (
            "OPENAI_CALLBACK_ADDR",
            Some(oauth.openai_callback_addr.clone()),
        ),
        ("GEMINI_OAUTH_CLIENT_ID", oauth.gemini_client_id.clone()),
        (
            "GEMINI_OAUTH_CLIENT_SECRET",
            oauth.gemini_client_secret.clone(),
        ),
        ("GEMINI_OAUTH_SCOPES", oauth.gemini_scopes.clone()),
        (
            "GEMINI_CLI_OAUTH_CLIENT_SECRET",
            oauth.gemini_cli_client_secret.clone(),
        ),
        (
            "ANTIGRAVITY_OAUTH_CLIENT_ID",
            oauth.antigravity_client_id.clone(),
        ),
        (
            "ANTIGRAVITY_OAUTH_CLIENT_SECRET",
            oauth.antigravity_client_secret.clone(),
        ),
    ]
    .into_iter()
    .filter_map(|(var, value)| value.map(|value| (var.to_string(), value)));
    agentik_sdk::oauth_settings::set(settings.collect());
}
