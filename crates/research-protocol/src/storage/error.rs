pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),
    #[error("research tree {research_id} already exists")]
    TreeExists { research_id: uuid::Uuid },
    #[error("research tree {research_id} is not stored")]
    TreeNotFound { research_id: uuid::Uuid },
    #[error("stored data is not valid: {0}")]
    InvalidData(String),
    #[error(
        "research tree {research_id} moved on: the change was based on event {expected:?} but it stands after {actual:?}"
    )]
    RevisionConflict {
        research_id: uuid::Uuid,
        expected: Option<u64>,
        actual: Option<u64>,
    },
}
