pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid research tree: {0}")]
    Tree(#[from] crate::tree::error::Error),
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),
    #[error("Unknown error: {0}")]
    Unknown(String),
    #[error("Storage error: {0}")]
    Storage(#[from] crate::storage::error::Error),
}
