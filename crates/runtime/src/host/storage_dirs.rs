//! Local directory layout for runtime-managed data.
//!
//! Each subsystem owns a dedicated local directory instead of a shared virtual
//! mount table:
//! - Workspace (downloads, manuscripts, ACP `workspaces/<name>`): `workspace_root(config)`
//! - Bibliography originals & extracted artifacts: `state_dir/literature`
//! - Wiki attachment blobs: `state_dir/wiki-attachments`
//! - Browser downloads: `config.browser_download_dir` or `state_dir/browser-downloads`

use std::path::PathBuf;
use std::sync::Arc;

use crate::config::RuntimeConfig;
use crate::error::{Error, Result};

/// Workspace-relative prefix exposed by `fs` tools for browser downloads.
pub(super) const BROWSER_DOWNLOAD_WORKSPACE_PATH: &str = "browser-downloads";

pub(super) fn browser_download_root(config: &RuntimeConfig) -> PathBuf {
    config
        .browser_download_dir
        .clone()
        .unwrap_or_else(|| config.state_dir.join("browser-downloads"))
}

pub(super) fn wiki_attachments_root(config: &RuntimeConfig) -> PathBuf {
    config.state_dir.join("wiki-attachments")
}

pub(super) fn literature_root(config: &RuntimeConfig) -> PathBuf {
    config.state_dir.join("literature")
}

/// The agent workspace directory: where downloads, manuscripts, and ACP
/// `workspaces/<name>` folders live.
///
/// A `storage-layout-v1` marker in `state_dir` selects `state_dir/data`;
/// without it (legacy installations), `config.data_dir` is used as is.
pub fn workspace_root(config: &RuntimeConfig) -> PathBuf {
    if config.state_dir.join("storage-layout-v1").is_file() {
        config.state_dir.join("data")
    } else {
        config.data_dir.clone()
    }
}

/// Ensure all runtime-managed local directories exist while preserving the
/// `storage-layout-v1` directory selection contract and leaving any legacy
/// `state_dir/vfs.toml` untouched.
pub(super) fn ensure_runtime_dirs(config: &RuntimeConfig) -> Result<()> {
    let state_dir = &config.state_dir;
    std::fs::create_dir_all(state_dir).map_err(|e| Error::Other(e.to_string()))?;

    let legacy_vfs_toml = state_dir.join("vfs.toml");
    if legacy_vfs_toml.exists() {
        tracing::debug!(
            path = %legacy_vfs_toml.display(),
            "ignoring legacy vfs.toml; Autonomics now uses direct local directories"
        );
    } else {
        let marker = state_dir.join("storage-layout-v1");
        if !marker.exists() {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&marker)
                .map_err(|e| Error::Other(e.to_string()))?;
        }
    }

    for dir in [
        workspace_root(config),
        literature_root(config),
        wiki_attachments_root(config),
        browser_download_root(config),
    ] {
        std::fs::create_dir_all(&dir).map_err(|e| Error::Other(e.to_string()))?;
    }

    Ok(())
}

/// Open the bibliography's stored files without opening agent or
/// writing-system storage. CLI commands use this, so they see exactly the
/// same files as [`crate::host::SharedInfra`].
pub fn bibliography_file_storage(config: &RuntimeConfig) -> Result<Arc<bib_base::LiteratureFiles>> {
    Ok(Arc::new(
        bib_base::LiteratureFiles::new(literature_root(config))
            .with_workspace(workspace_root(config)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(dir: &std::path::Path) -> RuntimeConfig {
        RuntimeConfig::builder()
            .state_dir(dir.join("state"))
            .data_dir(dir.join("custom-data"))
            .build()
    }

    #[test]
    fn fresh_install_writes_layout_marker_and_creates_all_local_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        ensure_runtime_dirs(&config).unwrap();

        assert!(config.state_dir.join("storage-layout-v1").is_file());
        assert_eq!(workspace_root(&config), config.state_dir.join("data"));
        assert!(workspace_root(&config).is_dir());
        assert!(literature_root(&config).is_dir());
        assert!(wiki_attachments_root(&config).is_dir());
        assert!(browser_download_root(&config).is_dir());
    }

    #[test]
    fn legacy_install_with_vfs_toml_keeps_data_dir_and_leaves_vfs_toml_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        std::fs::create_dir_all(&config.state_dir).unwrap();
        let legacy = config.state_dir.join("vfs.toml");
        std::fs::write(&legacy, "# legacy manifest\n").unwrap();

        ensure_runtime_dirs(&config).unwrap();

        assert!(!config.state_dir.join("storage-layout-v1").exists());
        assert_eq!(workspace_root(&config), config.data_dir);
        assert!(config.data_dir.is_dir());
        assert_eq!(
            std::fs::read_to_string(&legacy).unwrap(),
            "# legacy manifest\n"
        );
    }

    #[test]
    fn custom_browser_download_dir_is_honored() {
        let dir = tempfile::tempdir().unwrap();
        let custom_bd = dir.path().join("my-downloads");
        let config = RuntimeConfig::builder()
            .state_dir(dir.path().join("state"))
            .data_dir(dir.path().join("data"))
            .browser_download_dir(&custom_bd)
            .build();
        ensure_runtime_dirs(&config).unwrap();
        assert_eq!(browser_download_root(&config), custom_bd);
        assert!(custom_bd.is_dir());
    }
}
