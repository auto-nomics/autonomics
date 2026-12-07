//! Daemon-owned plugin and runtime-environment lifecycle infrastructure.
//!
//! The crate is organized as a set of daemon-owned domains behind a stable
//! root facade. Agent tools and runtime integrations consume the re-exported
//! API rather than reaching into storage, git, registries, or validators.
//!
//! * [`foundation`] primitives: errors, names, reports, safe workspaces, and atomic TOML.
//! * [`intake`] agent profile inputs.
//! * [`plugin`] plugin stores, lifecycle, validation, and source registry.
//! Reusable runtime environments are provided by [`environment_manager`].
//! * [`publication`] trusted external publication adapters.
//! * [`runtime`] daemon layout and subsystem orchestration.
//! * [`tools`] narrow agent-facing tool surface.

pub mod tools;

pub(crate) mod foundation;
pub(crate) mod intake;
pub(crate) mod plugin;
pub(crate) mod publication;
pub(crate) mod runtime;

pub use crate::plugin::distiller::{
    DistillFailure, DistillationCandidate, PluginDistillReport, PluginDistiller,
};
pub use crate::plugin::lifecycle::{LocalActivationOutcome, PluginLifecycle, ValidationOutcome};
pub use crate::plugin::source_registry::{
    GitInstalledPluginSource, InstalledPluginSource, LocalInstalledPluginSource,
    read_git_plugin_source, read_installed_plugin_source, remove_installed_plugin_source,
    write_git_plugin_source, write_local_plugin_source,
};
pub use crate::plugin::store::{
    GitPluginSourceFetcher, ManagedAdmission, ManagedPluginSource, PLUGIN_DEVELOPMENT_VFS_ROOT,
    PluginCacheActiveSource, PluginCacheReport, PluginOperator, PluginProjectEntry,
    PluginScriptCache, PluginSourceFetcher, PluginStore,
};
pub use crate::plugin::validation::workspace_validator::validate_workspace;
pub use ::plugin::manifest::PluginStatus;
pub use environment_manager::{
    DEFAULT_LOCAL_NAMESPACE, ENVIRONMENT_DEVELOPMENT_VFS_ROOT, Environment, EnvironmentBase,
    EnvironmentCatalog, EnvironmentDevInfra, EnvironmentDistillFailure, EnvironmentDistillReport,
    EnvironmentDistillationCandidate, EnvironmentDistiller, EnvironmentLifecycleMetadata,
    EnvironmentLocalActivationOutcome, EnvironmentManifest, EnvironmentOperator,
    EnvironmentRegistry, EnvironmentSmokeTest, EnvironmentStatus, EnvironmentStore,
    EnvironmentValidationOutcome, EnvironmentValidationReport, ImagePublisher, ImageRegistryConfig,
    InstalledEnvironment, PodmanImagePublisher, PublishedImageReference, SharedImagePublisher,
    validate_environment,
};
pub use foundation::report::{GateResult, GateStatus, ValidationReport};
pub use foundation::workspace::PluginWorkspace;
pub use intake::profile::AgentProfile;
pub use publication::github::{
    GhPublisher, GhPublisherConfig, GhStatus, MergeOutcome, PluginPublisher,
    PluginPullRequestPublisher, PublishOutcome, PullRequestOutcome,
};
pub use rsi_foundation::{Error, GitRepo, Result, validate_plugin_name};
pub use runtime::dev_session::{
    DEV_SESSION_MEMORY, DEV_SESSION_PIDS_LIMIT, DevSessionManager, DevSessionView,
};
pub use runtime::infra::{
    ManagedInstallOutcome, PluginInfra, PluginRegistryControl, SharedPluginPublisher,
    SharedPullRequestPublisher,
};
pub use runtime::layout::{PluginLayoutVersion, PluginStateLayout};
pub use runtime::node_test_run::{
    TEST_RUN_DEFAULT_TIMEOUT_SECS, TestRunOutput, TestRunRequest, TestRunResult,
};
pub use tools::{
    PluginDevelopmentToolsetRegistry, environment_development_tool_registrations,
    plugin_development_tool_registrations,
};

pub use runtime::behavior::{BehaviorCase, BehaviorSuite, OutputCheck};
pub use runtime::identity::content_fingerprint;
