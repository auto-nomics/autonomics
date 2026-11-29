pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid protocol transition: {0}")]
    InvalidTransition(String),
    #[error("Unknown error: {0}")]
    Unknown(String),
    #[error("Storage error: {0}")]
    Storage(#[from] crate::storage::error::Error),
}
