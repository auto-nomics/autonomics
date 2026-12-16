mod guard;

pub mod browse;
pub mod mount;
pub mod storage;
pub mod vbash;

pub use local_fs::uri;

pub use mount::{
    BackendConfig, BackendDefinition, MountDefinition, MountHandle, MountedObjectStore, VfsManifest,
};
pub use storage::OpendalFileStorage;
pub use vbash::{AgentMount, agent_mounts, vbash_registrations};

// Re-export so downstream crates can reference opendal error/operator types
// without taking a direct dependency on the opendal crate.
pub use opendal;
