//! Errors raised while building a research tree or restoring one from a
//! snapshot. Each variant names the offending element.

use petgraph::graph::NodeIndex;
use thiserror::Error;
use uuid::Uuid;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("parent node {parent:?} does not exist in this research tree")]
    ParentNotFound { parent: NodeIndex },

    #[error("node ID {node_id} already exists in this research tree")]
    DuplicateNodeId { node_id: Uuid },

    #[error("invalid research snapshot: {reason}")]
    InvalidSnapshot { reason: String },
}
