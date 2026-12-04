use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid research tree: {0}")]
    Tree(#[from] crate::tree::error::Error),
    #[error("storage error: {0}")]
    Storage(#[from] crate::storage::error::Error),
    #[error("Unknown error: {0}")]
    Unknown(String),
}
