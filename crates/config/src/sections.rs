//! The typed configuration sections kept in `config_sections`, their
//! environment-variable overrides, and the
//! `CLI > Env > Db > Default` resolution.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{ConfigError, Result};

/// Where an effective value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSource {
    Default,
    Db,
    Env,
    Cli,
}

/// How a field's string form (env var, `autonomics config set`) is parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Str,
    Path,
    Bool,
    U64,
}

impl Kind {
    /// Parse the textual form of a value.
    pub fn parse(self, raw: &str) -> Result<Value> {
        match self {
            Kind::Str | Kind::Path => Ok(Value::String(raw.to_string())),
            Kind::Bool => match raw.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => Ok(Value::Bool(true)),
                "0" | "false" | "no" | "off" => Ok(Value::Bool(false)),
                _ => Err(ConfigError::Invalid(format!(
                    "expected true or false, found {raw:?}"
                ))),
            },
            Kind::U64 => raw
                .trim()
                .parse::<u64>()
                .map(Value::from)
                .map_err(|_| ConfigError::Invalid(format!("expected a number, found {raw:?}"))),
        }
    }

    /// Check that a stored value has the JSON type this field declares.
    pub(crate) fn accepts(self, value: &Value) -> bool {
        match (self, value) {
            (Kind::Str | Kind::Path, Value::String(_)) | (Kind::Bool, Value::Bool(_)) => true,
            (Kind::U64, Value::Number(n)) => n.as_u64().is_some(),
            _ => false,
        }
    }
}

/// One field of a section: its key, its optional environment override, its
/// type, and whether its value is a secret.
#[derive(Clone, Copy, Debug)]
pub struct FieldSpec {
    pub name: &'static str,
    pub env: Option<&'static str>,
    pub kind: Kind,
    pub secret: bool,
}

const fn field(name: &'static str, env: Option<&'static str>, kind: Kind) -> FieldSpec {
    FieldSpec {
        name,
        env,
        kind,
        secret: false,
    }
}

const fn secret(name: &'static str, env: Option<&'static str>) -> FieldSpec {
    FieldSpec {
        name,
        env,
        kind: Kind::Str,
        secret: true,
    }
}

/// A section: its namespace, its fields, and whether a change needs a
/// daemon restart to take effect.
#[derive(Clone, Copy, Debug)]
pub struct SectionSpec {
    pub namespace: &'static str,
    pub restart_required: bool,
    pub fields: &'static [FieldSpec],
}

impl SectionSpec {
    pub fn field(&self, name: &str) -> Option<&'static FieldSpec> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The environment variable currently overriding `field`, if any.
    pub fn overriding_env(&self, field: &str) -> Option<&'static str> {
        let spec = self.field(field)?;
        spec.env
            .filter(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()))
    }
}

/// A section kept in `config_sections`: a typed document with a spec.
pub trait Section: Serialize + DeserializeOwned + Default {
    const SPEC: SectionSpec;

    /// Section-wide invariants beyond field types.
    fn validate(&self) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

/// `runtime.http` — the shared HTTP client for every literature source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeHttpConfig {
    pub user_agent: String,
    pub connect_timeout_secs: u64,
    pub request_timeout_secs: u64,
    pub proxy_url: Option<String>,
    pub accept_invalid_certs: bool,
}

impl Default for RuntimeHttpConfig {
    fn default() -> Self {
        Self {
            user_agent: "autonomics-bib-base".to_string(),
            connect_timeout_secs: 10,
            request_timeout_secs: 60,
            proxy_url: None,
            accept_invalid_certs: false,
        }
    }
}

impl Section for RuntimeHttpConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.http",
        restart_required: true,
        fields: &[
            field("user_agent", Some("AUTONOMICS_HTTP_USER_AGENT"), Kind::Str),
            field(
                "connect_timeout_secs",
                Some("AUTONOMICS_HTTP_CONNECT_TIMEOUT_SECS"),
                Kind::U64,
            ),
            field(
                "request_timeout_secs",
                Some("AUTONOMICS_HTTP_REQUEST_TIMEOUT_SECS"),
                Kind::U64,
            ),
            field("proxy_url", Some("AUTONOMICS_HTTP_PROXY"), Kind::Str),
            field("accept_invalid_certs", None, Kind::Bool),
        ],
    };

    fn validate(&self) -> Result<()> {
        if self.connect_timeout_secs == 0 || self.request_timeout_secs == 0 {
            return Err(ConfigError::Invalid(
                "http timeouts must be whole seconds greater than zero".into(),
            ));
        }
        Ok(())
    }
}

/// `runtime.memory` — persistent-memory read/injection and generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeMemoryConfig {
    pub use_memory: bool,
    pub generate_memory: bool,
}

impl Default for RuntimeMemoryConfig {
    fn default() -> Self {
        Self {
            use_memory: true,
            generate_memory: true,
        }
    }
}

impl Section for RuntimeMemoryConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.memory",
        // Read when the runtime host opens, not per agent.
        restart_required: true,
        fields: &[
            field("use_memory", Some("AUTONOMICS_USE_MEMORY"), Kind::Bool),
            field(
                "generate_memory",
                Some("AUTONOMICS_GENERATE_MEMORY"),
                Kind::Bool,
            ),
        ],
    };
}

/// `runtime.agent` — agent instance lifecycle and tool behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeAgentConfig {
    /// Idle seconds before a live agent instance is passivated; `0`
    /// disables passivation.
    pub idle_ttl_secs: u64,
    /// `auto` | `always` | `never`: whether tool-returned images reach the
    /// model.
    pub tool_images: String,
    pub browser_headless: bool,
    pub browser_no_sandbox: bool,
    pub browser_download_dir: Option<String>,
}

impl Default for RuntimeAgentConfig {
    fn default() -> Self {
        Self {
            idle_ttl_secs: 15 * 60,
            tool_images: "auto".to_string(),
            browser_headless: true,
            browser_no_sandbox: false,
            browser_download_dir: None,
        }
    }
}

impl Section for RuntimeAgentConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.agent",
        restart_required: true,
        fields: &[
            field("idle_ttl_secs", None, Kind::U64),
            field("tool_images", Some("AGENTIK_TOOL_IMAGES"), Kind::Str),
            field("browser_headless", None, Kind::Bool),
            field("browser_no_sandbox", None, Kind::Bool),
            field(
                "browser_download_dir",
                Some("AUTONOMICS_BROWSER_DOWNLOAD_DIR"),
                Kind::Path,
            ),
        ],
    };

    fn validate(&self) -> Result<()> {
        if !matches!(self.tool_images.as_str(), "auto" | "always" | "never") {
            return Err(ConfigError::Invalid(format!(
                "tool_images must be auto, always or never, found {:?}",
                self.tool_images
            )));
        }
        Ok(())
    }
}

/// `runtime.tectonic` — the embedded manuscript compiler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeTectonicConfig {
    pub worker: Option<String>,
    pub cache_dir: Option<String>,
    pub bundle: Option<String>,
    pub offline: bool,
    /// Clamped to 5..=600 seconds when applied, as before.
    pub timeout_secs: u64,
}

impl Default for RuntimeTectonicConfig {
    fn default() -> Self {
        Self {
            worker: None,
            cache_dir: None,
            bundle: None,
            offline: false,
            timeout_secs: 300,
        }
    }
}

impl Section for RuntimeTectonicConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.tectonic",
        restart_required: false,
        fields: &[
            field("worker", Some("AUTONOMICS_MANUSCRIPT_WORKER"), Kind::Path),
            field("cache_dir", Some("AUTONOMICS_TECTONIC_CACHE"), Kind::Path),
            field("bundle", Some("AUTONOMICS_TECTONIC_BUNDLE"), Kind::Str),
            field("offline", Some("AUTONOMICS_TECTONIC_OFFLINE"), Kind::Bool),
            field(
                "timeout_secs",
                Some("AUTONOMICS_TECTONIC_TIMEOUT_SECS"),
                Kind::U64,
            ),
        ],
    };
}

/// `runtime.gateway` — where the daemon listens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeGatewayConfig {
    pub bind_addr: String,
}

impl Default for RuntimeGatewayConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:8765".to_string(),
        }
    }
}

impl Section for RuntimeGatewayConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.gateway",
        restart_required: true,
        fields: &[field(
            "bind_addr",
            Some("AUTONOMICS_HTTP_API_ADDR"),
            Kind::Str,
        )],
    };

    fn validate(&self) -> Result<()> {
        self.bind_addr
            .parse::<std::net::SocketAddr>()
            .map(|_| ())
            .map_err(|_| {
                ConfigError::Invalid(format!(
                    "bind_addr must be an ip:port address, found {:?}",
                    self.bind_addr
                ))
            })
    }
}

/// `runtime.display` — how transcripts render (was the `settings` KV).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RuntimeDisplayConfig {
    pub collapse_thinking: bool,
    pub collapse_tool_calls: bool,
    pub collapse_tool_results: bool,
    pub hide_tool_results: bool,
    pub chat_only: bool,
}

impl Section for RuntimeDisplayConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.display",
        restart_required: false,
        fields: &[
            field("collapse_thinking", None, Kind::Bool),
            field("collapse_tool_calls", None, Kind::Bool),
            field("collapse_tool_results", None, Kind::Bool),
            field("hide_tool_results", None, Kind::Bool),
            field("chat_only", None, Kind::Bool),
        ],
    };
}

/// `runtime.oauth` — provider sign-in clients. Secrets are sealed at rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeOAuthConfig {
    /// Loopback address of the OpenAI sign-in callback listener.
    pub openai_callback_addr: String,
    pub gemini_client_id: Option<String>,
    pub gemini_client_secret: Option<String>,
    pub gemini_scopes: Option<String>,
    pub gemini_cli_client_secret: Option<String>,
    pub antigravity_client_id: Option<String>,
    pub antigravity_client_secret: Option<String>,
}

impl Default for RuntimeOAuthConfig {
    fn default() -> Self {
        Self {
            openai_callback_addr: "127.0.0.1".to_string(),
            gemini_client_id: None,
            gemini_client_secret: None,
            gemini_scopes: None,
            gemini_cli_client_secret: None,
            antigravity_client_id: None,
            antigravity_client_secret: None,
        }
    }
}

impl Section for RuntimeOAuthConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.oauth",
        restart_required: true,
        fields: &[
            field(
                "openai_callback_addr",
                Some("OPENAI_CALLBACK_ADDR"),
                Kind::Str,
            ),
            field(
                "gemini_client_id",
                Some("GEMINI_OAUTH_CLIENT_ID"),
                Kind::Str,
            ),
            secret("gemini_client_secret", Some("GEMINI_OAUTH_CLIENT_SECRET")),
            field("gemini_scopes", Some("GEMINI_OAUTH_SCOPES"), Kind::Str),
            secret(
                "gemini_cli_client_secret",
                Some("GEMINI_CLI_OAUTH_CLIENT_SECRET"),
            ),
            field(
                "antigravity_client_id",
                Some("ANTIGRAVITY_OAUTH_CLIENT_ID"),
                Kind::Str,
            ),
            secret(
                "antigravity_client_secret",
                Some("ANTIGRAVITY_OAUTH_CLIENT_SECRET"),
            ),
        ],
    };
}

/// `external.resources` — API keys and polite-pool credentials for external
/// scientific databases and tools. Secrets are sealed at
/// rest and every field reloads live when saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ExternalResourcesConfig {
    pub pubmed_api_key: Option<String>,
    pub pubmed_email: Option<String>,
    pub pubmed_tool: Option<String>,
    pub openalex_api_key: Option<String>,
    pub crossref_mailto: Option<String>,
    pub crossref_plus_api_token: Option<String>,
    pub semantic_scholar_api_key: Option<String>,
    pub opengwas_token: Option<String>,
    pub opengwas_cache_dir: Option<String>,
}

impl Section for ExternalResourcesConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "external.resources",
        restart_required: false,
        fields: &[
            secret("pubmed_api_key", Some("EUTILS_API_KEY")),
            field("pubmed_email", Some("EUTILS_EMAIL"), Kind::Str),
            field("pubmed_tool", Some("EUTILS_TOOL"), Kind::Str),
            secret("openalex_api_key", Some("OPENALEX_API_KEY")),
            field("crossref_mailto", Some("CROSSREF_MAILTO"), Kind::Str),
            secret("crossref_plus_api_token", Some("CROSSREF_PLUS_API_TOKEN")),
            secret("semantic_scholar_api_key", Some("S2_API_KEY")),
            secret("opengwas_token", Some("OPENGWAS_TOKEN")),
            field("opengwas_cache_dir", Some("OPENGWAS_CACHE_DIR"), Kind::Path),
        ],
    };

    fn validate(&self) -> Result<()> {
        if let Some(tool) = self.pubmed_tool.as_deref()
            && !tool.is_empty()
            && tool.chars().any(char::is_whitespace)
        {
            return Err(ConfigError::Invalid(format!(
                "pubmed_tool must not contain whitespace, found {tool:?}"
            )));
        }
        Ok(())
    }
}

/// `wiki.preferences` — persistent user preferences for the Wiki canvas,
/// Markdown editor, and reading experience.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WikiPreferencesConfig {
    /// Default entry view mode when an entry has no per-entry layout saved:
    /// `"canvas"` or `"tiling"`.
    pub default_view_mode: String,
    /// Default tiling layout preset: `"bsp"` or `"master-stack"`.
    pub default_tiling_preset: String,
    /// Enable canvas snap-to-grid by default.
    pub snap_to_grid: bool,
    /// Enable canvas object alignment snapping by default.
    pub snap_to_objects: bool,
    /// Open Wiki entries in read-only mode by default.
    pub default_readonly: bool,
    /// Markdown editor mode: `"ir"` (Live Preview) or `"sv"` (Source).
    pub editing_mode: String,
    /// Auto-convert Chinese `【【` into `[[` wikilinks while typing.
    pub chinese_bracket_conversion: bool,
    /// Open the Markdown heading outline panel by default.
    pub show_outline_by_default: bool,
    /// Enable browser spellcheck inside the Markdown editor.
    pub spellcheck: bool,
    /// Show rich hover preview cards over wikilinks.
    pub wikilink_hover_preview: bool,
    /// Expand entry properties (tags and aliases) by default in the info panel.
    pub show_properties_by_default: bool,
}

impl Default for WikiPreferencesConfig {
    fn default() -> Self {
        Self {
            default_view_mode: "canvas".to_string(),
            default_tiling_preset: "bsp".to_string(),
            snap_to_grid: true,
            snap_to_objects: true,
            default_readonly: false,
            editing_mode: "ir".to_string(),
            chinese_bracket_conversion: true,
            show_outline_by_default: false,
            spellcheck: false,
            wikilink_hover_preview: true,
            show_properties_by_default: true,
        }
    }
}

impl Section for WikiPreferencesConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "wiki.preferences",
        restart_required: false,
        fields: &[
            field("default_view_mode", None, Kind::Str),
            field("default_tiling_preset", None, Kind::Str),
            field("snap_to_grid", None, Kind::Bool),
            field("snap_to_objects", None, Kind::Bool),
            field("default_readonly", None, Kind::Bool),
            field("editing_mode", None, Kind::Str),
            field("chinese_bracket_conversion", None, Kind::Bool),
            field("show_outline_by_default", None, Kind::Bool),
            field("spellcheck", None, Kind::Bool),
            field("wikilink_hover_preview", None, Kind::Bool),
            field("show_properties_by_default", None, Kind::Bool),
        ],
    };

    fn validate(&self) -> Result<()> {
        if !matches!(self.default_view_mode.as_str(), "canvas" | "tiling") {
            return Err(ConfigError::Invalid(format!(
                "default_view_mode must be canvas or tiling, found {:?}",
                self.default_view_mode
            )));
        }
        if !matches!(self.default_tiling_preset.as_str(), "bsp" | "master-stack") {
            return Err(ConfigError::Invalid(format!(
                "default_tiling_preset must be bsp or master-stack, found {:?}",
                self.default_tiling_preset
            )));
        }
        if !matches!(self.editing_mode.as_str(), "ir" | "sv") {
            return Err(ConfigError::Invalid(format!(
                "editing_mode must be ir or sv, found {:?}",
                self.editing_mode
            )));
        }
        Ok(())
    }
}

/// `runtime.mcp` — Research Information Layer MCP server access policy.
///
/// Controls direct `/mcp` access tier, per-domain write switches (Wiki &
/// Bibliography), and maximum JSON-RPC request payload size. Every field
/// applies live without restarting the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeMcpConfig {
    /// Access tier for direct `/mcp` callers: `"read_only"` (default),
    /// `"curate"` (reversible/versioned writes + soft delete), or `"full"`
    /// (includes permanent purge / erase).
    pub access_mode: String,
    /// Allow Wiki curation/maintenance write tools when the caller's access
    /// mode permits writes.
    pub enable_wiki_write: bool,
    /// Allow Bibliography discovery/curation/maintenance write tools when the
    /// caller's access mode permits writes.
    pub enable_bib_write: bool,
    /// Maximum JSON-RPC request body size in MiB (1..=128, default 64 to
    /// accommodate base64-encoded Wiki image attachments).
    pub max_body_mb: u64,
}

impl Default for RuntimeMcpConfig {
    fn default() -> Self {
        Self {
            access_mode: "read_only".to_string(),
            enable_wiki_write: true,
            enable_bib_write: true,
            max_body_mb: 64,
        }
    }
}

impl Section for RuntimeMcpConfig {
    const SPEC: SectionSpec = SectionSpec {
        namespace: "runtime.mcp",
        restart_required: false,
        fields: &[
            field("access_mode", Some("AUTONOMICS_MCP_ACCESS_MODE"), Kind::Str),
            field(
                "enable_wiki_write",
                Some("AUTONOMICS_MCP_ENABLE_WIKI_WRITE"),
                Kind::Bool,
            ),
            field(
                "enable_bib_write",
                Some("AUTONOMICS_MCP_ENABLE_BIB_WRITE"),
                Kind::Bool,
            ),
            field("max_body_mb", Some("AUTONOMICS_MCP_MAX_BODY_MB"), Kind::U64),
        ],
    };

    fn validate(&self) -> Result<()> {
        if !matches!(self.access_mode.as_str(), "read_only" | "curate" | "full") {
            return Err(ConfigError::Invalid(format!(
                "access_mode must be read_only, curate or full, found {:?}",
                self.access_mode
            )));
        }
        if !(1..=128).contains(&self.max_body_mb) {
            return Err(ConfigError::Invalid(format!(
                "max_body_mb must be between 1 and 128, found {}",
                self.max_body_mb
            )));
        }
        Ok(())
    }
}

/// Every section kept in `config_sections`.
pub const SECTIONS: &[SectionSpec] = &[
    <RuntimeHttpConfig as Section>::SPEC,
    <RuntimeMemoryConfig as Section>::SPEC,
    <RuntimeAgentConfig as Section>::SPEC,
    <RuntimeTectonicConfig as Section>::SPEC,
    <RuntimeGatewayConfig as Section>::SPEC,
    <RuntimeDisplayConfig as Section>::SPEC,
    <RuntimeOAuthConfig as Section>::SPEC,
    <ExternalResourcesConfig as Section>::SPEC,
    <WikiPreferencesConfig as Section>::SPEC,
    <RuntimeMcpConfig as Section>::SPEC,
];

/// The spec of the section named `namespace`.
pub fn spec(namespace: &str) -> Result<&'static SectionSpec> {
    SECTIONS
        .iter()
        .find(|s| s.namespace == namespace)
        .ok_or_else(|| ConfigError::UnknownNamespace(namespace.to_string()))
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

/// Where one effective value came from, and which variable supplied it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FieldOrigin {
    pub source: ConfigSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

/// A section with every field resolved and traced to its source. Secret
/// fields hold plaintext here; use [`Resolved::redacted`] before showing.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub namespace: &'static str,
    pub values: Map<String, Value>,
    pub origins: BTreeMap<String, FieldOrigin>,
}

impl Resolved {
    /// The resolved values as the section's type.
    pub fn typed<T: Section>(&self) -> Result<T> {
        serde_json::from_value(Value::Object(self.values.clone()))
            .map_err(|e| ConfigError::Invalid(format!("{}: {e}", self.namespace)))
    }

    fn spec(&self) -> &'static SectionSpec {
        spec(self.namespace).expect("resolved section is a known namespace")
    }

    /// Whether `field` holds a secret.
    pub fn is_secret(&self, field: &str) -> bool {
        self.spec().field(field).is_some_and(|f| f.secret)
    }

    /// The values with secrets replaced by [`crate::REDACTED`]. An unset
    /// secret (`null`) stays `null`, so "configured" remains answerable.
    pub fn redacted(&self) -> Map<String, Value> {
        self.values
            .iter()
            .map(|(key, value)| {
                let value = if self.is_secret(key) && !value.is_null() {
                    Value::String(crate::REDACTED.to_string())
                } else {
                    value.clone()
                };
                (key.clone(), value)
            })
            .collect()
    }
}

/// Resolve a section field by field: `cli` beats the environment, which
/// beats `db`, which beats the built-in default. An environment variable
/// that does not parse as its field's type is ignored (the next layer
/// applies) rather than silently becoming a wrong value.
pub fn resolve<T: Section>(
    db: Option<&Map<String, Value>>,
    cli: Option<&Map<String, Value>>,
) -> Resolved {
    let defaults: Map<String, Value> = serde_json::to_value(T::default())
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let mut values = Map::new();
    let mut origins = BTreeMap::new();
    for field in T::SPEC.fields {
        let mut value = defaults.get(field.name).cloned();
        let mut origin = FieldOrigin {
            source: ConfigSource::Default,
            env: None,
        };
        if let Some(stored) = db.and_then(|m| m.get(field.name)) {
            if stored.is_null() || field.kind.accepts(stored) {
                value = Some(stored.clone());
                origin = FieldOrigin {
                    source: ConfigSource::Db,
                    env: None,
                };
            } else {
                tracing::warn!(
                    namespace = T::SPEC.namespace,
                    field = field.name,
                    "stored config value has the wrong type; using the default"
                );
            }
        }
        if let Some(var) = field.env {
            if let Some(raw) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                // The OpenAI callback listener used to treat any set value
                // as its address; keep accepting plain host names.
                if let Ok(parsed) = field.kind.parse(&raw.to_string_lossy()) {
                    value = Some(parsed);
                    origin = FieldOrigin {
                        source: ConfigSource::Env,
                        env: Some(var.to_string()),
                    };
                }
            }
        }
        if let Some(explicit) = cli.and_then(|m| m.get(field.name)) {
            if !explicit.is_null() {
                value = Some(explicit.clone());
                origin = FieldOrigin {
                    source: ConfigSource::Cli,
                    env: None,
                };
            }
        }
        if let Some(value) = value {
            values.insert(field.name.to_string(), value);
            origins.insert(field.name.to_string(), origin);
        }
    }
    Resolved {
        namespace: T::SPEC.namespace,
        values,
        origins,
    }
}

/// Check a whole section object against its type and invariants.
pub fn validate<T: Section>(values: &Map<String, Value>) -> Result<T> {
    let typed: T = serde_json::from_value(Value::Object(values.clone()))
        .map_err(|e| ConfigError::Invalid(format!("{}: {e}", T::SPEC.namespace)))?;
    typed.validate()?;
    Ok(typed)
}

// ── Namespace-keyed entry points (for callers that learned the
//    namespace at run time: the CLI, the HTTP API, import) ─────────────

macro_rules! per_section {
    ($namespace:expr, $t:ident => $body:expr) => {
        match $namespace {
            "runtime.http" => {
                type $t = RuntimeHttpConfig;
                $body
            }
            "runtime.memory" => {
                type $t = RuntimeMemoryConfig;
                $body
            }
            "runtime.agent" => {
                type $t = RuntimeAgentConfig;
                $body
            }
            "runtime.tectonic" => {
                type $t = RuntimeTectonicConfig;
                $body
            }
            "runtime.gateway" => {
                type $t = RuntimeGatewayConfig;
                $body
            }
            "runtime.display" => {
                type $t = RuntimeDisplayConfig;
                $body
            }
            "runtime.oauth" => {
                type $t = RuntimeOAuthConfig;
                $body
            }
            "external.resources" => {
                type $t = ExternalResourcesConfig;
                $body
            }
            "wiki.preferences" => {
                type $t = WikiPreferencesConfig;
                $body
            }
            "runtime.mcp" => {
                type $t = RuntimeMcpConfig;
                $body
            }
            other => return Err(ConfigError::UnknownNamespace(other.to_string())),
        }
    };
}

/// [`resolve`] for a namespace known only at run time. The stored map must
/// already have its secrets opened (see [`crate::ConfigStore::section`]).
pub fn resolve_values(
    namespace: &str,
    db: Option<&Map<String, Value>>,
    cli: Option<&Map<String, Value>>,
) -> Result<Resolved> {
    per_section!(namespace, T => Ok(resolve::<T>(db, cli)))
}

/// [`validate`] for a namespace known only at run time.
pub fn validate_values(namespace: &str, values: &Map<String, Value>) -> Result<()> {
    per_section!(namespace, T => validate::<T>(values).map(|_| ()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn db(values: &[(&str, Value)]) -> Map<String, Value> {
        values
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn defaults_apply_without_db_env_or_cli() {
        let _guard = env_lock();
        let r = resolve::<RuntimeHttpConfig>(None, None);
        assert_eq!(
            r.typed::<RuntimeHttpConfig>().unwrap(),
            RuntimeHttpConfig::default()
        );
        assert_eq!(r.origins["proxy_url"].source, ConfigSource::Default);
    }

    #[test]
    fn db_beats_default_and_cli_beats_db() {
        let _guard = env_lock();
        let stored = db(&[("proxy_url", Value::String("http://db:1".into()))]);
        let cli = db(&[("proxy_url", Value::String("http://cli:2".into()))]);
        let r = resolve::<RuntimeHttpConfig>(Some(&stored), None);
        assert_eq!(r.values["proxy_url"], "http://db:1");
        assert_eq!(r.origins["proxy_url"].source, ConfigSource::Db);
        let r = resolve::<RuntimeHttpConfig>(Some(&stored), Some(&cli));
        assert_eq!(r.values["proxy_url"], "http://cli:2");
        assert_eq!(r.origins["proxy_url"].source, ConfigSource::Cli);
    }

    #[test]
    fn env_beats_db_and_is_traced_to_its_variable() {
        let _guard = env_lock();
        let stored = db(&[("proxy_url", Value::String("http://db:1".into()))]);
        unsafe { std::env::set_var("AUTONOMICS_HTTP_PROXY", "http://env:3") };
        let r = resolve::<RuntimeHttpConfig>(Some(&stored), None);
        unsafe { std::env::remove_var("AUTONOMICS_HTTP_PROXY") };
        assert_eq!(r.values["proxy_url"], "http://env:3");
        assert_eq!(
            r.origins["proxy_url"],
            FieldOrigin {
                source: ConfigSource::Env,
                env: Some("AUTONOMICS_HTTP_PROXY".into())
            }
        );
    }

    #[test]
    fn malformed_env_value_falls_through_to_db() {
        let _guard = env_lock();
        let stored = db(&[("connect_timeout_secs", Value::from(7u64))]);
        unsafe { std::env::set_var("AUTONOMICS_HTTP_CONNECT_TIMEOUT_SECS", "soon") };
        let r = resolve::<RuntimeHttpConfig>(Some(&stored), None);
        unsafe { std::env::remove_var("AUTONOMICS_HTTP_CONNECT_TIMEOUT_SECS") };
        assert_eq!(r.values["connect_timeout_secs"], 7);
        assert_eq!(r.origins["connect_timeout_secs"].source, ConfigSource::Db);
    }

    #[test]
    fn a_stored_value_of_the_wrong_type_is_ignored() {
        let stored = db(&[("offline", Value::String("yes please".into()))]);
        let r = resolve::<RuntimeTectonicConfig>(Some(&stored), None);
        assert_eq!(r.values["offline"], false);
        assert_eq!(r.origins["offline"].source, ConfigSource::Default);
    }

    #[test]
    fn secrets_are_redacted_and_unset_secrets_stay_null() {
        let stored = db(&[
            ("gemini_client_secret", Value::String("s3cr3t".into())),
            ("gemini_client_id", Value::String("id".into())),
        ]);
        let r = resolve::<RuntimeOAuthConfig>(Some(&stored), None);
        assert_eq!(r.values["gemini_client_secret"], "s3cr3t");
        let redacted = r.redacted();
        assert_eq!(redacted["gemini_client_secret"], crate::REDACTED);
        assert_eq!(redacted["gemini_client_id"], "id");
        assert!(redacted["antigravity_client_secret"].is_null());
    }

    #[test]
    fn validation_rejects_bad_enums_and_addresses() {
        let bad = db(&[("tool_images", Value::String("sometimes".into()))]);
        assert!(validate::<RuntimeAgentConfig>(&bad).is_err());
        let bad = db(&[("bind_addr", Value::String("everywhere".into()))]);
        assert!(validate::<RuntimeGatewayConfig>(&bad).is_err());
        let bad = db(&[("offline", Value::from(1u64))]);
        assert!(validate::<RuntimeTectonicConfig>(&bad).is_err());
        let good = db(&[("tool_images", Value::String("never".into()))]);
        assert_eq!(
            validate::<RuntimeAgentConfig>(&good).unwrap().tool_images,
            "never"
        );
    }

    #[test]
    fn every_section_is_reachable_by_namespace() {
        for s in SECTIONS {
            assert_eq!(spec(s.namespace).unwrap().namespace, s.namespace);
        }
        assert!(spec("runtime.nope").is_err());
    }

    #[test]
    fn namespace_keyed_entry_points_cover_every_section() {
        for s in SECTIONS {
            assert!(resolve_values(s.namespace, None, None).is_ok());
            assert!(validate_values(s.namespace, &Map::new()).is_ok());
        }
        assert!(resolve_values("runtime.nope", None, None).is_err());
        assert!(validate_values("runtime.nope", &Map::new()).is_err());
    }

    #[test]
    fn boolean_text_forms_parse() {
        assert_eq!(Kind::Bool.parse("ON").unwrap(), Value::Bool(true));
        assert_eq!(Kind::Bool.parse("0").unwrap(), Value::Bool(false));
        assert!(Kind::Bool.parse("maybe").is_err());
        assert_eq!(Kind::U64.parse(" 12 ").unwrap(), 12);
    }

    #[test]
    fn external_resources_validate_redact_and_honour_env_override() {
        let _guard = env_lock();
        let bad_tool = db(&[("pubmed_tool", Value::String("has space".into()))]);
        assert!(validate::<ExternalResourcesConfig>(&bad_tool).is_err());
        let stored = db(&[
            ("pubmed_api_key", Value::String("ncbi-secret".into())),
            ("pubmed_email", Value::String("lab@example.org".into())),
        ]);
        assert!(validate::<ExternalResourcesConfig>(&stored).is_ok());
        let r = resolve::<ExternalResourcesConfig>(Some(&stored), None);
        assert_eq!(r.values["pubmed_api_key"], "ncbi-secret");
        let redacted = r.redacted();
        assert_eq!(redacted["pubmed_api_key"], crate::REDACTED);
        assert_eq!(redacted["pubmed_email"], "lab@example.org");
        assert!(redacted["openalex_api_key"].is_null());

        unsafe { std::env::set_var("EUTILS_API_KEY", "env-ncbi-key") };
        let overridden = resolve::<ExternalResourcesConfig>(Some(&stored), None);
        unsafe { std::env::remove_var("EUTILS_API_KEY") };
        assert_eq!(overridden.values["pubmed_api_key"], "env-ncbi-key");
        assert_eq!(
            overridden.origins["pubmed_api_key"],
            FieldOrigin {
                source: ConfigSource::Env,
                env: Some("EUTILS_API_KEY".into()),
            }
        );
    }

    #[test]
    fn wiki_preferences_defaults_and_enum_validation() {
        let r = resolve::<WikiPreferencesConfig>(None, None);
        assert_eq!(
            r.typed::<WikiPreferencesConfig>().unwrap(),
            WikiPreferencesConfig::default()
        );
        assert!(
            validate::<WikiPreferencesConfig>(&db(&[(
                "default_view_mode",
                Value::String("list".into()),
            )]))
            .is_err()
        );
        assert!(
            validate::<WikiPreferencesConfig>(&db(&[(
                "default_tiling_preset",
                Value::String("grid".into()),
            )]))
            .is_err()
        );
        assert!(
            validate::<WikiPreferencesConfig>(&db(&[(
                "editing_mode",
                Value::String("wysiwyg".into()),
            )]))
            .is_err()
        );
        let valid = db(&[
            ("default_view_mode", Value::String("tiling".into())),
            (
                "default_tiling_preset",
                Value::String("master-stack".into()),
            ),
            ("editing_mode", Value::String("sv".into())),
            ("snap_to_grid", Value::Bool(false)),
            ("wikilink_hover_preview", Value::Bool(false)),
        ]);
        let parsed = validate::<WikiPreferencesConfig>(&valid).unwrap();
        assert_eq!(parsed.default_view_mode, "tiling");
        assert_eq!(parsed.default_tiling_preset, "master-stack");
        assert_eq!(parsed.editing_mode, "sv");
        assert!(!parsed.snap_to_grid);
        assert!(!parsed.wikilink_hover_preview);
    }

    #[test]
    fn runtime_mcp_defaults_and_validation() {
        let _guard = env_lock();
        let r = resolve::<RuntimeMcpConfig>(None, None);
        assert_eq!(
            r.typed::<RuntimeMcpConfig>().unwrap(),
            RuntimeMcpConfig::default()
        );
        assert!(
            validate::<RuntimeMcpConfig>(&db(&[("access_mode", Value::String("admin".into()))]))
                .is_err()
        );
        assert!(validate::<RuntimeMcpConfig>(&db(&[("max_body_mb", Value::from(0))])).is_err());
        assert!(validate::<RuntimeMcpConfig>(&db(&[("max_body_mb", Value::from(256))])).is_err());

        let valid = db(&[
            ("access_mode", Value::String("curate".into())),
            ("enable_wiki_write", Value::Bool(true)),
            ("enable_bib_write", Value::Bool(false)),
            ("max_body_mb", Value::from(32)),
        ]);
        let parsed = validate::<RuntimeMcpConfig>(&valid).unwrap();
        assert_eq!(parsed.access_mode, "curate");
        assert!(parsed.enable_wiki_write);
        assert!(!parsed.enable_bib_write);
        assert_eq!(parsed.max_body_mb, 32);
    }
}
