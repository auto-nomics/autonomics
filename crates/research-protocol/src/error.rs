pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid protocol transition: {0}")]
    InvalidTransition(String),
    #[error("artifact `{location}` does not match its recorded digest")]
    ArtifactTampered { location: String },
    #[error("protocol {0} has no registered version {1}")]
    VersionNotFound(uuid::Uuid, uuid::Uuid),
    #[error("no executor is registered for the backend of version {0}")]
    ExecutorUnavailable(uuid::Uuid),
    #[error("invalid research tree: {0}")]
    Tree(#[from] crate::tree::error::Error),
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),
    #[error("artifact I/O error: {0}")]
    ArtifactIo(#[from] std::io::Error),
    #[error("Unknown error: {0}")]
    Unknown(String),
    #[error("Storage error: {0}")]
    Storage(#[from] crate::storage::error::Error),
}
