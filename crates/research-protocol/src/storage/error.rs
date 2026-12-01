pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),
    #[error("protocol stream revision conflict: expected {expected}, found {actual}")]
    RevisionConflict { expected: u64, actual: u64 },
    #[error("command {command_id} already exists with different contents")]
    CommandConflict { command_id: uuid::Uuid },
    #[error("research tree {research_id} is already stored")]
    TreeExists { research_id: uuid::Uuid },
    #[error("research tree {research_id} is not stored")]
    TreeNotFound { research_id: uuid::Uuid },
    #[error("Unknown error: {0}")]
    Unknown(String),
}
