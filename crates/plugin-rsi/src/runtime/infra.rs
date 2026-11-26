//! High-level facade for daemon-owned plugin lifecycle management.
//!
//! `PluginInfra` is the system-facing authority. It owns the durable stores and
//! routes trusted publishers and runtime registration behind host-only
//! adapters, so callers never reassemble the lifecycle from its pieces.

use std::{
    path::Path,
    sync::{Arc, Mutex, RwLock},
};

use crate::{
    EnvironmentCatalog, EnvironmentRegistry, Error, InstalledPluginSource, LocalActivationOutcome,
    ManagedPluginSource, PluginCacheReport, PluginLifecycle, PluginPublisher,
    PluginPullRequestPublisher, PluginStatus, PluginStore, Result, ValidationOutcome,
    plugin::distiller::DistillationCandidate,
};

/// Trusted publisher used for plugin releases and installs.
pub type SharedPluginPublisher = Arc<dyn PluginPublisher + Send + Sync>;
/// Trusted publisher used for plugin update pull requests.
pub type SharedPullRequestPublisher = Arc<dyn PluginPullRequestPublisher + Send + Sync>;

/// Runtime-side bridge for rebuilding or hot-swapping node registration.
pub trait PluginRegistryControl: Send + Sync {
    /// Return node kinds currently visible to the live engine.
    fn installed_node_addresses(&self) -> Result<Vec<String>>;

    /// Replace the live implementation of one plugin's registered kinds.
    fn reload_plugin(&self, plugin_name: &str) -> Result<()>;

    /// Remove the live factories contributed by one plugin.
    fn uninstall_plugin(&self, plugin_name: &str) -> Result<()>;
}

/// The result of a managed install: what is pinned now and what it owns.
#[derive(Debug, Clone)]
pub struct ManagedInstallOutcome {
    pub source: InstalledPluginSource,
    pub owned_kinds: Vec<String>,
}

/// One trusted plugin subsystem.
#[derive(Clone)]
pub struct PluginInfra {
    pub(crate) activation_lock: Arc<Mutex<()>>,
    store: Arc<PluginStore>,
    environments: EnvironmentRegistry,
    publisher: SharedPluginPublisher,
    pull_request_publisher: SharedPullRequestPublisher,
    registry: Arc<RwLock<Option<Arc<dyn PluginRegistryControl>>>>,
    dev_execution: Arc<RwLock<Option<Arc<container_runtime::ContainerExecutionInfra>>>>,
}

impl PluginInfra {
    /// Open RSI with a persistent, daemon-owned environment registry.
    #[allow(clippy::too_many_arguments)]
    pub fn open_with_environments(
        state_dir: &std::path::Path,
        default_branch: &str,
        author_name: &str,
        author_email: &str,
        environments: EnvironmentRegistry,
        publisher: SharedPluginPublisher,
        pull_request_publisher: SharedPullRequestPublisher,
    ) -> Result<Self> {
        let store = Arc::new(PluginStore::open(
            state_dir,
            default_branch,
            author_name,
            author_email,
        ));
        Ok(Self {
            activation_lock: Arc::new(Mutex::new(())),
            store: Arc::clone(&store),
            environments,
            publisher,
            pull_request_publisher,
            registry: Arc::new(RwLock::new(None)),
            dev_execution: Arc::new(RwLock::new(None)),
        })
    }

    pub fn configure_registry(&self, control: Arc<dyn PluginRegistryControl>) {
        *self
            .registry
            .write()
            .expect("registry control lock poisoned") = Some(control);
    }

    /// Attach the container execution infra used by development
    /// sessions (same install-later pattern as [`Self::configure_registry`]).
    pub fn configure_dev_execution(
        &self,
        execution: Arc<container_runtime::ContainerExecutionInfra>,
    ) {
        *self
            .dev_execution
            .write()
            .expect("dev execution lock poisoned") = Some(execution);
    }

    /// Development-session manager for plugin workspaces.
    pub fn dev_sessions(&self) -> Result<crate::runtime::dev_session::DevSessionManager> {
        let execution = self
            .dev_execution
            .read()
            .expect("dev execution lock poisoned")
            .clone()
            .ok_or_else(|| {
                Error::Validation("plugin development containers are not configured".into())
            })?;
        Ok(crate::runtime::dev_session::DevSessionManager::new(
            execution,
            Arc::clone(&self.store),
        ))
    }

    pub fn store(&self) -> Arc<PluginStore> {
        Arc::clone(&self.store)
    }

    /// Inspect the immutable runtime source and compare it with development.
    ///
    /// The returned report is deliberately file-based rather than inferred
    /// from in-memory factory state: callers see exactly what the plugin
    /// loader reads from the active materialization.
    pub fn inspect_plugin_cache(&self, plugin_name: &str) -> Result<PluginCacheReport> {
        self.store.inspect_plugin_cache(plugin_name)
    }

    /// Return the host-owned mutable environment allow list.
    pub fn environment_registry(&self) -> EnvironmentRegistry {
        self.environments.clone()
    }

    /// Return local-active plugins waiting for background publication.
    pub fn pending_distillation(&self) -> Result<Vec<DistillationCandidate>> {
        crate::plugin::distiller::PluginDistiller::new(self.clone()).pending()
    }

    /// Create an empty Draft plugin workspace bound to an approved environment.
    pub fn create_plugin(
        &self,
        plugin_name: &str,
        environment_id: &str,
        purpose: &str,
    ) -> Result<crate::PluginOperator<'_>> {
        self.store
            .create(plugin_name, environment_id, purpose, &self.catalog())
    }

    /// Create a Draft plugin workspace with the runnable scaffold — the
    /// human entry point (GUI plugin manager).
    pub fn create_plugin_scaffolded(
        &self,
        plugin_name: &str,
        environment_id: &str,
        purpose: &str,
    ) -> Result<crate::PluginOperator<'_>> {
        self.store
            .create_scaffolded(plugin_name, environment_id, purpose, &self.catalog())
    }

    /// Fork an installed reference plugin into a new development workspace.
    ///
    /// This is the fast path for agents: the fork is already runnable in the
    /// reference environment and can be activated locally after validation.
    /// Publication and upstream merge remain background distiller work.
    pub fn fork_plugin(
        &self,
        reference_plugin_name: &str,
        plugin_name: &str,
        purpose: &str,
    ) -> Result<crate::PluginOperator<'_>> {
        self.store
            .fork(reference_plugin_name, plugin_name, purpose, &self.catalog())
    }

    /// Install a finished plugin for the user from a git commit or a host
    /// directory, replacing whatever the plugin name currently pins.
    ///
    /// The candidate is fetched and admitted before the registry changes. If
    /// pinning or the registry reload fails, the previous declaration and its
    /// runtime registration are restored.
    pub fn install_managed(
        &self,
        plugin_name: &str,
        source: &ManagedPluginSource,
    ) -> Result<ManagedInstallOutcome> {
        let _guard = self
            .activation_lock
            .lock()
            .map_err(|_| Error::Validation("activation lock poisoned".into()))?;
        self.install_managed_locked(plugin_name, source)
    }

    /// Body of [`Self::install_managed`]; the caller holds the activation lock.
    fn install_managed_locked(
        &self,
        plugin_name: &str,
        source: &ManagedPluginSource,
    ) -> Result<ManagedInstallOutcome> {
        let previous = self.store.registry_snapshot()?;
        let installed = self.store.installed_source(plugin_name).ok();
        // The plugin's own current kinds are replaced, not collided with.
        let prefix = format!("{plugin_name}/");
        let others: Vec<String> = self
            .installed_node_addresses()?
            .into_iter()
            .filter(|address| !address.starts_with(&prefix))
            .collect();

        let staged = match self.store.stage_managed(plugin_name, source) {
            Ok(staged) => staged,
            Err(error) => {
                let _ = self.store.clear_staging(plugin_name);
                return Err(error);
            }
        };
        let admitted = self.store.admit_managed(plugin_name, &staged, &others);
        if let Err(error) = admitted {
            let _ = self.store.clear_staging(plugin_name);
            return Err(error);
        }
        let owned_kinds = admitted?.owned_kinds;

        let activated = self
            .store
            .activate_staged(plugin_name, staged)
            .and_then(|source| {
                self.reload_plugin(plugin_name)?;
                self.store.record_replaced_source(plugin_name, installed)?;
                Ok(source)
            });
        match activated {
            Ok(source) => Ok(ManagedInstallOutcome {
                source,
                owned_kinds,
            }),
            Err(error) => {
                let _ = self.store.clear_staging(plugin_name);
                Err(self.restore_failed(plugin_name, previous, error))
            }
        }
    }

    /// Undo the most recent managed install of a plugin that has no
    /// development workspace, restoring the source it replaced.
    ///
    /// The caller holds the activation lock, so this must not call
    /// [`Self::install_managed`].
    fn rollback_managed(&self, plugin_name: &str) -> Result<InstalledPluginSource> {
        let previous = self
            .store
            .pop_replaced_source(plugin_name)?
            .ok_or_else(|| {
                Error::Validation(format!("plugin `{plugin_name}` has no rollback base"))
            })?;
        let current = self.store.installed_source(plugin_name).ok();

        let outcome = match &previous {
            // A git pin is fetched and admitted again.
            InstalledPluginSource::Git(source) => self
                .install_managed_locked(
                    plugin_name,
                    &ManagedPluginSource::Git {
                        remote: source.remote.clone(),
                        commit: source.commit.clone(),
                    },
                )
                .map(|outcome| outcome.source),
            // An immutable snapshot is still on disk: point back at it.
            InstalledPluginSource::Local(source) => {
                let before = self.store.registry_snapshot()?;
                let repin = || -> Result<()> {
                    crate::remove_installed_plugin_source(
                        &self.store.registry_path(),
                        plugin_name,
                    )?;
                    crate::write_local_plugin_source(
                        &self.store.registry_path(),
                        plugin_name,
                        &source.path,
                        &source.commit,
                        &source.digest,
                    )?;
                    self.store.materialize_registry()?;
                    self.reload_plugin(plugin_name)
                };
                repin()
                    .map(|()| InstalledPluginSource::Local(source.clone()))
                    .map_err(|error| self.restore_failed(plugin_name, before, error))
            }
        };

        match outcome {
            // The source rolled back from becomes the next rollback target.
            Ok(source) => {
                self.store.record_replaced_source(plugin_name, current)?;
                Ok(source)
            }
            Err(error) => {
                let _ = self
                    .store
                    .record_replaced_source(plugin_name, Some(previous));
                Err(error)
            }
        }
    }

    /// Put the registry and the live registration back after a failed change.
    fn restore_failed(&self, plugin_name: &str, previous: Option<Vec<u8>>, error: Error) -> Error {
        let restore = (|| -> Result<()> {
            self.store.restore_registry(previous)?;
            if self.store.registry_sources()?.contains_key(plugin_name) {
                self.reload_plugin(plugin_name)?;
            } else {
                self.unload_plugin(plugin_name)?;
            }
            Ok(())
        })();
        match restore {
            Ok(()) => error,
            Err(recovery) => Error::Validation(format!(
                "ACTIVATION_INCONSISTENT: {error}; restoration failed: {recovery}"
            )),
        }
    }

    /// Validate a workspace, append evidence, and submit it for review.
    pub fn validate_and_submit(&self, plugin_name: &str) -> Result<ValidationOutcome> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let outcome = {
            let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
            lifecycle.validate_and_submit()?
        };
        Ok(outcome)
    }

    /// Validate a workspace while leaving it editable for local development.
    pub fn validate_local(&self, plugin_name: &str) -> Result<ValidationOutcome> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
        lifecycle.validate_local()
    }

    pub fn review(&self, plugin_name: &str) -> Result<PluginStatus> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let status = {
            let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
            lifecycle.review()?
        };
        Ok(status)
    }

    pub fn publish_reviewed(&self, plugin_name: &str) -> Result<PluginStatus> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
        lifecycle.publish_reviewed(self.publisher.as_ref())
    }

    pub fn open_update_pull_request(&self, plugin_name: &str) -> Result<PluginStatus> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
        lifecycle.open_update_pull_request(self.pull_request_publisher.as_ref())
    }

    pub fn merge_update_pull_request(&self, plugin_name: &str) -> Result<PluginStatus> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
        lifecycle.merge_update_pull_request(self.pull_request_publisher.as_ref())
    }

    /// Install the reviewed result and ask the runtime to refresh its registry.
    pub fn install(&self, plugin_name: &str) -> Result<PluginStatus> {
        let installed_kinds = self.installed_node_addresses()?;
        let mut operator = self
            .store
            .develop(plugin_name)?
            .ok_or_else(|| Error::Validation(format!("unknown plugin `{plugin_name}`")))?;
        let catalog = self.catalog();
        let status = {
            let mut lifecycle = PluginLifecycle::new(&mut operator, &catalog, &installed_kinds);
            lifecycle.install(self.publisher.as_ref())?
        };
        self.reload_plugin(plugin_name)?;
        Ok(status)
    }

    /// Install the clean, validated workspace as a local runtime snapshot.
    ///
    /// This integrates the plugin with the DAG before GitHub publication.
    /// The development workspace stays independent of the immutable snapshot.
    pub fn install_local(&self, plugin_name: &str) -> Result<crate::LocalInstalledPluginSource> {
        let _guard = self
            .activation_lock
            .lock()
            .map_err(|_| Error::Validation("activation lock poisoned".into()))?;
        let expected = crate::content_fingerprint(&self.store.root().join(plugin_name))?;
        self.activate_candidate(plugin_name, &expected)
    }

    fn activate_candidate(
        &self,
        plugin_name: &str,
        expected: &str,
    ) -> Result<crate::LocalInstalledPluginSource> {
        let registry_path = self.store.registry_path();
        let previous = match std::fs::read(registry_path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        self.bind_author_suite_if_present(plugin_name)?;
        let suite = self.behavior_suite(plugin_name)?;
        let result = self
            .store
            .install_local_checked(plugin_name, |candidate| {
                if crate::content_fingerprint(candidate)? != expected
                    || crate::content_fingerprint(&self.store.root().join(plugin_name))? != expected
                {
                    return Err(Error::Validation(
                        "workspace changed during validation; revalidate before activation".into(),
                    ));
                }
                let workspace = crate::PluginWorkspace::new(candidate);
                let manifest: ::plugin::manifest::PluginManifest =
                    toml::from_str(&workspace.read_text("manifest.toml")?)
                        .map_err(|e| Error::Validation(e.to_string()))?;
                let owned: Vec<_> = manifest.nodes.iter().map(|n| n.kind.clone()).collect();
                let report = crate::validate_workspace(
                    plugin_name,
                    &workspace,
                    &self.catalog(),
                    &self.installed_node_addresses()?,
                    &owned,
                    1,
                );
                if !report.passed() {
                    return Err(Error::Validation(format!(
                        "frozen candidate engineering validation failed: {:?}",
                        report
                    )));
                }
                self.validate_behavior_candidate(plugin_name, candidate, suite.as_ref())?;
                if crate::content_fingerprint(candidate)? != expected
                    || crate::content_fingerprint(&self.store.root().join(plugin_name))? != expected
                {
                    return Err(Error::Validation(
                        "content changed while behavior tests ran".into(),
                    ));
                }
                Ok(())
            })
            .and_then(|source| {
                self.reload_plugin(plugin_name)?;
                Ok(source)
            });
        if let Err(error) = result {
            let restore = (|| -> Result<()> {
                if let Some(bytes) = previous {
                    std::fs::write(registry_path, bytes)?;
                } else if registry_path.exists() {
                    std::fs::remove_file(registry_path)?;
                }
                self.store.materialize_registry()?;
                if self.store.registry_sources()?.contains_key(plugin_name) {
                    self.reload_plugin(plugin_name)?;
                } else {
                    self.unload_plugin(plugin_name)?;
                }
                Ok(())
            })();
            return match restore {
                Ok(()) => Err(error),
                Err(recovery) => Err(Error::Validation(format!(
                    "ACTIVATION_INCONSISTENT: {error}; restoration failed: {recovery}"
                ))),
            };
        }
        result
    }

    pub fn validate_and_activate_local(&self, plugin_name: &str) -> Result<LocalActivationOutcome> {
        self.validate_and_activate_local_expected(plugin_name, None)
    }

    pub fn validate_and_activate_local_expected(
        &self,
        plugin_name: &str,
        expected: Option<&str>,
    ) -> Result<LocalActivationOutcome> {
        let _guard = self
            .activation_lock
            .lock()
            .map_err(|_| Error::Validation("activation lock poisoned".into()))?;
        let fingerprint = crate::content_fingerprint(&self.store.root().join(plugin_name))?;
        if expected.is_some_and(|e| e != fingerprint) {
            return Err(Error::Validation(
                "development fingerprint mismatch; query plugin_status and revalidate".into(),
            ));
        }
        match self.validate_local(plugin_name)? {
            ValidationOutcome::Passed(report) => {
                let source = self.activate_candidate(plugin_name, &fingerprint)?;
                Ok(LocalActivationOutcome::Activated(report, source))
            }
            ValidationOutcome::NeedsFix(report) => Ok(LocalActivationOutcome::NeedsFix(report)),
            ValidationOutcome::Submitted(_) => {
                Err(Error::Validation("unexpected review submission".into()))
            }
        }
    }

    /// Roll back to the previous immutable source and refresh registration.
    ///
    /// A plugin with a development workspace rolls back through its lifecycle
    /// record; a managed install through the install history.
    pub fn rollback(&self, plugin_name: &str) -> Result<InstalledPluginSource> {
        let _guard = self
            .activation_lock
            .lock()
            .map_err(|_| Error::Validation("activation lock poisoned".into()))?;
        if self.store.develop(plugin_name)?.is_some() {
            let source = self.store.rollback(plugin_name)?;
            self.reload_plugin(plugin_name)?;
            return Ok(source);
        }
        self.rollback_managed(plugin_name)
    }

    /// Uninstall a plugin from the live registry and persistent runtime source.
    ///
    /// Development and snapshot history are retained for audit and later
    /// reinstallation.
    pub fn uninstall(&self, plugin_name: &str) -> Result<crate::InstalledPluginSource> {
        let source = self.store.uninstall(plugin_name)?;
        self.unload_plugin(plugin_name)?;
        Ok(source)
    }

    pub fn installed_node_addresses(&self) -> Result<Vec<String>> {
        if let Some(control) = self
            .registry
            .read()
            .expect("registry control lock poisoned")
            .as_ref()
        {
            return control.installed_node_addresses();
        }
        Ok(self
            .store
            .list()?
            .into_iter()
            .filter(|manifest| manifest.installation.is_runtime_active())
            .flat_map(|manifest| {
                let plugin = manifest.plugin_name;
                manifest
                    .nodes
                    .into_iter()
                    .map(move |node| format!("{plugin}/{}", node.kind))
            })
            .collect())
    }

    fn reload_plugin(&self, plugin_name: &str) -> Result<()> {
        self.registry
            .read()
            .expect("registry control lock poisoned")
            .as_ref()
            .ok_or_else(|| {
                Error::Validation("runtime plugin registry control is not configured".into())
            })?
            .reload_plugin(plugin_name)
    }

    fn unload_plugin(&self, plugin_name: &str) -> Result<()> {
        self.registry
            .read()
            .expect("registry control lock poisoned")
            .as_ref()
            .ok_or_else(|| {
                Error::Validation("runtime plugin registry control is not configured".into())
            })?
            .uninstall_plugin(plugin_name)
    }

    fn catalog(&self) -> Arc<EnvironmentCatalog> {
        Arc::new(self.environments.snapshot())
    }
}
