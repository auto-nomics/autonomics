//! Fixtures shared by the crate's tests.

use std::sync::Arc;

use uuid::Uuid;

use crate::{storage::SqliteStorage, tree::ResearchNode};

use super::ResearchService;

/// A plan node with the given durable ID and title.
pub fn node(id: u128, title: &str) -> ResearchNode {
    ResearchNode {
        node_id: Uuid::from_u128(id),
        title: title.into(),
        description: String::new(),
    }
}

/// A service over a fresh database. The directory must outlive the service.
pub async fn service() -> (tempfile::TempDir, Arc<ResearchService>) {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let storage = SqliteStorage::open(directory.path().join("protocol.db"))
        .await
        .expect("a protocol database");
    (directory, Arc::new(ResearchService::new(Box::new(storage))))
}
