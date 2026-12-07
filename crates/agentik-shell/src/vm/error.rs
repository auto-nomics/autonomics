use std::time::Duration;

pub type Result<T> = std::result::Result<T, Error>;

/// Why a script run ended without completing normally.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("script was cancelled")]
    Cancelled,
    #[error("script exceeded its time budget of {0:?}")]
    Timeout(Duration),
    #[error("script output exceeded {0} bytes")]
    OutputOverflow(usize),
    #[error("{0}")]
    Script(String),
    #[error("script engine failure: {0}")]
    Engine(String),
}
