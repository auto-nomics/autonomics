//! Locating the configuration database itself.
//!
//! These are Bootstrap settings: they say where `config.db` is, so they
//! cannot be stored inside it. They are read from the environment only.

use std::path::PathBuf;

use crate::sections::Section;
use crate::{ConfigStore, Result};

/// Env var naming the internal-state directory (default `~/.autonomics`).
pub const ENV_STATE_DIR: &str = "AUTONOMICS_STATE_DIR";
/// Env var naming the configuration database.
pub const ENV_CONFIG_DB: &str = "AUTONOMICS_CONFIG_DB";
/// Compatible alias of [`ENV_CONFIG_DB`].
pub const ENV_APP_DB: &str = "AUTONOMICS_APP_DB";
/// File name of the database inside the state directory.
pub const CONFIG_DB: &str = "config.db";

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Where the configuration database lives: `AUTONOMICS_CONFIG_DB` (or its
/// alias `AUTONOMICS_APP_DB`), else `config.db` under `AUTONOMICS_STATE_DIR`
/// or `~/.autonomics`. The file need not exist yet.
pub fn config_db_path() -> PathBuf {
    env_path(ENV_CONFIG_DB)
        .or_else(|| env_path(ENV_APP_DB))
        .unwrap_or_else(|| state_dir().join(CONFIG_DB))
}

/// The state directory: `AUTONOMICS_STATE_DIR`, else `~/.autonomics`.
pub fn state_dir() -> PathBuf {
    env_path(ENV_STATE_DIR).unwrap_or_else(|| {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".autonomics")
    })
}

/// Open the default configuration database, creating it if needed.
pub fn open() -> Result<ConfigStore> {
    ConfigStore::open(&config_db_path())
}

/// Open the default configuration database only if it already exists.
pub fn open_existing() -> Result<Option<ConfigStore>> {
    let path = config_db_path();
    if path.exists() {
        Ok(Some(ConfigStore::open(&path)?))
    } else {
        Ok(None)
    }
}

/// Resolve the `runtime.gateway` section from the default database.
pub fn gateway_bind_addr() -> Result<String> {
    Ok(open_existing()?
        .map(|store| store.section_typed::<crate::RuntimeGatewayConfig>())
        .transpose()?
        .unwrap_or_default()
        .bind_addr)
}
