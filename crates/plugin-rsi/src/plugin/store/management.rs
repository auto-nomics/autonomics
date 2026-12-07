//! Management-only plugin installs.
//!
//! A managed install pins an already-built plugin for the user: either a git
//! commit or a host directory that is frozen into an immutable snapshot. It
//! never creates or edits a development workspace, so it is independent of the
//! agent development loop in the parent module.
//!
//! Admission is a runtime check, not a release review: the manifest must parse
//! under the requested name, every node must compile, and no node kind may be
//! owned by another plugin. The six development gates (README, interpreter
//! allow list, workspace budget, ...) stay with agent-authored releases; a
//! user installing a finished plugin vouches for its content.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{GitInstalledPluginSource, InstalledPluginSource, PluginStore, load_manifest};
use crate::plugin::validation::registry_compile;
use crate::{
    Error, GitRepo, LocalInstalledPluginSource, PluginWorkspace, Result,
    remove_installed_plugin_source, write_local_plugin_source,
};
use ::plugin::manifest::PluginManifest;

/// Where a managed install reads the finished plugin from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum ManagedPluginSource {
    /// Clone `remote` and pin the full 40-hex `commit`.
    Git { remote: String, commit: String },
    /// Freeze a host directory. A git checkout must be clean; its `HEAD` is
    /// recorded as the source commit.
    Directory { path: PathBuf },
}

/// One replacement recorded so [`PluginStore::rollback`] can undo it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistoryEntry {
    replaced_at: i64,
    source: InstalledPluginSource,
}

const STAGING_DIR: &str = ".staging";
const HISTORY_DIR: &str = ".history";
const HISTORY_LIMIT: usize = 20;

/// A candidate that has been fetched and admitted but not yet activated.
pub(crate) struct StagedPlugin {
    pub manifest: PluginManifest,
    activation: StagedActivation,
}

enum StagedActivation {
    Git(GitInstalledPluginSource),
    /// The staged copy becomes the snapshot; its commit and digest are minted
    /// on activation.
    Snapshot,
}

/// The checks a managed install must pass before it is pinned.
pub struct ManagedAdmission {
    /// Node kinds declared by the candidate.
    pub owned_kinds: Vec<String>,
}

impl PluginStore {
    fn staging_path(&self, plugin_name: &str) -> PathBuf {
        self.snapshot_root.join(STAGING_DIR).join(plugin_name)
    }

    fn history_path(&self, plugin_name: &str) -> PathBuf {
        self.snapshot_root
            .join(HISTORY_DIR)
            .join(format!("{plugin_name}.json"))
    }

    /// A snapshot of the registry file, used to undo a failed activation.
    pub(crate) fn registry_snapshot(&self) -> Result<Option<Vec<u8>>> {
        match std::fs::read(&self.registry_path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Put a saved registry snapshot back and re-materialize it.
    pub(crate) fn restore_registry(&self, previous: Option<Vec<u8>>) -> Result<()> {
        match previous {
            Some(bytes) => std::fs::write(&self.registry_path, bytes)?,
            None if self.registry_path.exists() => std::fs::remove_file(&self.registry_path)?,
            None => {}
        }
        self.materialize_registry()?;
        Ok(())
    }

    /// Fetch the source into a staging directory and load its manifest.
    ///
    /// The caller must clear the staging directory with [`Self::clear_staging`]
    /// once the candidate is activated or rejected.
    pub(crate) fn stage_managed(
        &self,
        plugin_name: &str,
        source: &ManagedPluginSource,
    ) -> Result<StagedPlugin> {
        crate::validate_plugin_name(plugin_name)?;
        let staging = self.staging_path(plugin_name);
        self.clear_staging(plugin_name)?;
        std::fs::create_dir_all(&staging)?;

        let activation = match source {
            ManagedPluginSource::Git { remote, commit } => {
                // Refuse mutable refs before any network access.
                if commit.len() != 40 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(Error::Validation(
                        "plugin rev must be a full 40-hex commit SHA".into(),
                    ));
                }
                let source = GitInstalledPluginSource {
                    remote: remote.clone(),
                    commit: commit.clone(),
                };
                GitRepo::clone_at(&staging, &source.remote, &source.commit, "origin")?;
                StagedActivation::Git(source)
            }
            ManagedPluginSource::Directory { path } => {
                // A directory inside the managed roots would copy itself.
                if !path.is_absolute()
                    || !path.is_dir()
                    || path.starts_with(&self.snapshot_root)
                    || path.starts_with(&self.runtime_root)
                {
                    return Err(Error::Validation(format!(
                        "plugin source must be a host directory outside the plugin store: {}",
                        path.display()
                    )));
                }
                if path.join(".git").exists() && !GitRepo::open(path).is_clean()? {
                    return Err(Error::Validation(format!(
                        "plugin source `{}` has uncommitted changes; commit or discard them first",
                        path.display()
                    )));
                }
                copy_managed_tree(path, &staging)?;
                StagedActivation::Snapshot
            }
        };

        let manifest = load_manifest(&PluginWorkspace::new(&staging))?;
        if manifest.plugin_name != plugin_name {
            return Err(Error::Validation(format!(
                "manifest plugin_name `{}` does not match the requested name `{plugin_name}`",
                manifest.plugin_name
            )));
        }
        Ok(StagedPlugin {
            manifest,
            activation,
        })
    }

    /// Runtime admission for a staged candidate.
    ///
    /// `installed_addresses` lists the `plugin/kind` addresses other plugins
    /// contribute to the live engine.
    pub(crate) fn admit_managed(
        &self,
        plugin_name: &str,
        staged: &StagedPlugin,
        installed_addresses: &[String],
    ) -> Result<ManagedAdmission> {
        registry_compile(&staged.manifest)
            .map_err(|error| Error::Validation(format!("nodes do not compile: {error}")))?;
        let collisions: Vec<String> = staged
            .manifest
            .nodes
            .iter()
            .map(|node| format!("{plugin_name}/{}", node.kind))
            .filter(|address| installed_addresses.contains(address))
            .collect();
        if !collisions.is_empty() {
            return Err(Error::Validation(format!(
                "node kinds already registered: {}",
                collisions.join(", ")
            )));
        }
        Ok(ManagedAdmission {
            owned_kinds: staged
                .manifest
                .nodes
                .iter()
                .map(|node| node.kind.clone())
                .collect(),
        })
    }

    /// Pin a staged candidate in the registry and materialize it.
    ///
    /// The source it replaces is appended to the plugin's rollback history.
    pub(crate) fn activate_staged(
        &self,
        plugin_name: &str,
        staged: StagedPlugin,
    ) -> Result<InstalledPluginSource> {
        let staging = self.staging_path(plugin_name);
        let source = match staged.activation {
            StagedActivation::Git(source) => {
                // Replace the declaration outright so a plugin can move
                // between a git pin and a local snapshot.
                remove_installed_plugin_source(&self.registry_path, plugin_name)?;
                self.install_source(plugin_name, &source.remote, &source.commit)?;
                self.materialize_registry()?;
                InstalledPluginSource::Git(source)
            }
            StagedActivation::Snapshot => {
                let repository = GitRepo::init(&staging, &self.default_branch)?;
                repository.snapshot_commit(
                    "plugin: freeze managed install",
                    &self.author_name,
                    &self.author_email,
                )?;
                let commit = repository.head()?;
                let tree = repository.tree_digest()?;
                std::fs::remove_dir_all(staging.join(".git"))?;
                let destination = self.snapshot_root.join(plugin_name).join(&tree);
                std::fs::create_dir_all(self.snapshot_root.join(plugin_name))?;
                if destination.join("manifest.toml").is_file() {
                    self.clear_staging(plugin_name)?;
                } else {
                    if destination.exists() {
                        std::fs::remove_dir_all(&destination)?;
                    }
                    if std::fs::rename(&staging, &destination).is_err() {
                        // Cross-device or busy parent: fall back to a copy.
                        rsi_foundation::workspace::copy_workspace_tree(&staging, &destination)?;
                        self.clear_staging(plugin_name)?;
                    }
                }
                let digest = format!("sha256:{tree}");
                remove_installed_plugin_source(&self.registry_path, plugin_name)?;
                write_local_plugin_source(
                    &self.registry_path,
                    plugin_name,
                    &destination,
                    &commit,
                    &digest,
                )?;
                self.materialize_registry()?;
                InstalledPluginSource::Local(LocalInstalledPluginSource {
                    path: destination,
                    commit,
                    digest,
                })
            }
        };
        Ok(source)
    }

    pub(crate) fn clear_staging(&self, plugin_name: &str) -> Result<()> {
        let staging = self.staging_path(plugin_name);
        if staging.exists() {
            std::fs::remove_dir_all(&staging)?;
        }
        Ok(())
    }

    /// Remember the source a managed install replaced.
    pub(crate) fn record_replaced_source(
        &self,
        plugin_name: &str,
        previous: Option<InstalledPluginSource>,
    ) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(());
        };
        let mut history = self.read_history(plugin_name)?;
        history.push(HistoryEntry {
            replaced_at: crate::foundation::toml::unix_now(),
            source: previous,
        });
        if history.len() > HISTORY_LIMIT {
            history.drain(..history.len() - HISTORY_LIMIT);
        }
        self.write_history(plugin_name, &history)
    }

    /// Drop the newest history entry, returning the source to restore.
    pub(crate) fn pop_replaced_source(
        &self,
        plugin_name: &str,
    ) -> Result<Option<InstalledPluginSource>> {
        let mut history = self.read_history(plugin_name)?;
        let source = history.pop().map(|entry| entry.source);
        if source.is_some() {
            self.write_history(plugin_name, &history)?;
        }
        Ok(source)
    }

    pub(crate) fn clear_history(&self, plugin_name: &str) -> Result<()> {
        let path = self.history_path(plugin_name);
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    fn read_history(&self, plugin_name: &str) -> Result<Vec<HistoryEntry>> {
        let path = self.history_path(plugin_name);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        serde_json::from_str(&text)
            .map_err(|error| Error::Validation(format!("corrupt rollback history: {error}")))
    }

    fn write_history(&self, plugin_name: &str, history: &[HistoryEntry]) -> Result<()> {
        let path = self.history_path(plugin_name);
        std::fs::create_dir_all(path.parent().expect("history path has a parent"))?;
        let text = serde_json::to_string_pretty(history)
            .map_err(|error| Error::Validation(error.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }
}

/// Copy a plugin tree, leaving version control metadata behind.
fn copy_managed_tree(source: &Path, destination: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return Err(Error::UnsafePath {
            path: source.display().to_string(),
        });
    }
    if metadata.is_dir() {
        if source.file_name().is_some_and(|name| name == ".git") {
            return Ok(());
        }
        std::fs::create_dir_all(destination)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_managed_tree(&entry.path(), &destination.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(Error::Validation(format!(
            "unsupported plugin file type: {}",
            source.display()
        )));
    }
    std::fs::copy(source, destination)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_skips_git_metadata() {
        let source = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(source.path().join(".git")).unwrap();
        std::fs::write(source.path().join(".git/HEAD"), "ref").unwrap();
        std::fs::create_dir_all(source.path().join("scripts")).unwrap();
        std::fs::write(source.path().join("scripts/run.sh"), "echo hi").unwrap();

        let destination = tempfile::tempdir().unwrap();
        copy_managed_tree(source.path(), destination.path()).unwrap();

        assert!(!destination.path().join(".git").exists());
        assert_eq!(
            std::fs::read_to_string(destination.path().join("scripts/run.sh")).unwrap(),
            "echo hi"
        );
    }
}
