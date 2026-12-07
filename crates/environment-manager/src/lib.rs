//! Catalog, development, validation, and publication of managed container images.

mod catalog;
mod development;
mod distiller;
mod image_registry;
mod manifest;
mod registry;
mod store;
mod validation;

pub use catalog::{Environment, EnvironmentCatalog};
pub use development::{
    EnvironmentDevInfra, EnvironmentLocalActivationOutcome, EnvironmentValidationOutcome,
};
pub use distiller::{
    EnvironmentDistillFailure, EnvironmentDistillReport, EnvironmentDistillationCandidate,
    EnvironmentDistiller,
};
pub use image_registry::{
    ImagePublisher, ImageRegistryConfig, PodmanImagePublisher, PublishedImageReference,
    SharedImagePublisher,
};
pub use manifest::{
    EnvironmentBase, EnvironmentLifecycleMetadata, EnvironmentManifest, EnvironmentSmokeTest,
    EnvironmentStatus,
};
pub use registry::EnvironmentRegistry;
pub use rsi_foundation::{Error, Result};
pub use store::{
    DEFAULT_LOCAL_NAMESPACE, ENVIRONMENT_DEVELOPMENT_VFS_ROOT, EnvironmentOperator,
    EnvironmentStore, InstalledEnvironment, apply_manifest_edit,
    load_manifest as load_environment_manifest,
};
pub use validation::{EnvironmentValidationReport, ValidationDepth, validate_environment};
