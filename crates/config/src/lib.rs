//! Unified configuration for Autonomics.
//!
//! One persistent source — `<state_dir>/config.db` — holds the model
//! providers, the strategy groups and every global runtime setting, each
//! setting a typed document under a namespace in `config_sections`.
//! Secrets (provider API keys, OAuth client secrets) are sealed at rest
//! with a key kept beside the database.
//!
//! Every effective value is resolved field by field:
//!
//! ```text
//! explicit CLI / builder parameter > environment variable > config.db > built-in default
//! ```
//!
//! and carries its [`ConfigSource`], so a stored value hidden by an
//! environment variable can be explained rather than guessed at.
//!
//! ```no_run
//! # use autonomics_config::{ConfigStore, Result};
//! # fn main() -> Result<()> {
//! let store = ConfigStore::open(std::path::Path::new("~/.autonomics/config.db"))?;
//! let http = store.section_typed::<autonomics_config::RuntimeHttpConfig>()?;
//! let origin = store.resolve("runtime.http", None)?.origins["proxy_url"].clone();
//! assert_eq!(origin.source, autonomics_config::ConfigSource::Default);
//! # Ok(())
//! # }
//! ```

mod bootstrap;
mod db;
mod export;
mod secret;
mod sections;
mod store;

use serde_json::Value;

pub use bootstrap::{
    CONFIG_DB, ENV_APP_DB, ENV_CONFIG_DB, ENV_STATE_DIR, config_db_path, gateway_bind_addr, open,
    open_existing, state_dir,
};
pub use db::{DbConn, DbHandle};
pub use export::ImportReport;
pub use secret::{REDACTED, SecretBox, is_sealed};
pub use sections::{
    ConfigSource, ExternalResourcesConfig, FieldOrigin, FieldSpec, Kind, Resolved,
    RuntimeAgentConfig, RuntimeDisplayConfig, RuntimeGatewayConfig, RuntimeHttpConfig,
    RuntimeMcpConfig, RuntimeMemoryConfig, RuntimeOAuthConfig, RuntimeTectonicConfig, SECTIONS,
    Section, SectionSpec, WikiPreferencesConfig, resolve, resolve_values, spec, validate,
    validate_values,
};
pub use store::{ConfigStore, DISPLAY_KEYS, ENV_CONFIG_KEY_FILE, KEY_FILE, is_redacted, scope};

/// Errors of the configuration store.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config database: {0}")]
    Db(#[from] turso::Error),
    #[error("cannot read or write the config key {path}: {source}")]
    Key {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error(
        "config database {db_path} holds sealed secrets but the config key {key_path} is \
         missing; restore the key file (it is not derived from anything and cannot be \
         recreated) or remove the sealed values deliberately"
    )]
    KeyMissing {
        key_path: std::path::PathBuf,
        db_path: std::path::PathBuf,
    },
    #[error("{0}")]
    Secret(String),
    #[error("invalid configuration: {0}")]
    Invalid(String),
    #[error("unknown configuration namespace `{0}`")]
    UnknownNamespace(String),
    #[error("unknown configuration key `{0}.{1}`")]
    UnknownField(String, String),
    #[error("cannot access {path}: {source}")]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Format(String),
}

pub type Result<T> = std::result::Result<T, ConfigError>;

/// The text formats an export can be written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Toml,
    Json,
}

impl ExportFormat {
    pub fn parse(name: &str) -> Result<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "toml" => Ok(Self::Toml),
            "json" => Ok(Self::Json),
            other => Err(ConfigError::Format(format!(
                "unknown format {other:?}; expected toml or json"
            ))),
        }
    }
}

/// Render an export document as TOML or JSON.
pub fn render(document: &Value, format: ExportFormat) -> Result<String> {
    match format {
        ExportFormat::Json => {
            serde_json::to_string_pretty(document).map_err(|e| ConfigError::Format(e.to_string()))
        }
        ExportFormat::Toml => {
            toml::to_string_pretty(&document).map_err(|e| ConfigError::Format(e.to_string()))
        }
    }
}

/// Parse an export document from TOML or JSON.
pub fn parse(text: &str, format: ExportFormat) -> Result<Value> {
    let value = match format {
        ExportFormat::Json => {
            serde_json::from_str(text).map_err(|e| ConfigError::Format(e.to_string()))?
        }
        ExportFormat::Toml => {
            toml::from_str(text).map_err(|e: toml::de::Error| ConfigError::Format(e.to_string()))?
        }
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_and_json_round_trip_through_a_document() {
        let document = serde_json::json!({
            "model_groups": [],
            "providers": [{"name": "openai", "api_key": "<redacted>"}],
            "sections": {"runtime.http": {"proxy_url": "http://p:1", "connect_timeout_secs": 3}},
        });
        for format in [ExportFormat::Toml, ExportFormat::Json] {
            let text = render(&document, format).unwrap();
            let back = parse(&text, format).unwrap();
            assert_eq!(back, document, "{format:?}");
        }
        assert!(parse("{", ExportFormat::Json).is_err());
        assert!(parse("[[", ExportFormat::Toml).is_err());
    }
}
