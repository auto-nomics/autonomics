//! Storage-backed management of research trees.

mod event;

use std::sync::Arc;

use uuid::Uuid;

use crate::{error::Result, storage::StorageInterface, tree::ResearchTree};
pub use event::ProtocolEvent;

pub struct ResearchService {
    storage: Box<dyn StorageInterface>,
}

pub struct Research {
    tree: crate::tree::ResearchTree,
    service: Arc<ResearchService>,
}

impl ResearchService {
    pub fn new(storage: Box<dyn StorageInterface>) -> Self {
        Self { storage }
    }

    /// Store a new tree. Fails when a tree with the same ID is already stored.
    pub async fn create(&self, tree: ResearchTree) -> Result<()> {
        self.storage.insert_tree(&tree.snapshot()).await?;
        Ok(())
    }

    /// Load a tree by ID. A stored snapshot that is not a valid tree is an
    /// error rather than a partially restored one.
    pub async fn get(&self, research_id: Uuid) -> Result<Option<ResearchTree>> {
        self.storage
            .get_tree(research_id)
            .await?
            .map(|snapshot| ResearchTree::from_snapshot(snapshot).map_err(Into::into))
            .transpose()
    }

    /// Replace a stored tree with this state. Fails when it is not stored,
    /// so a typo in the ID cannot silently create a new tree.
    pub async fn update(&self, tree: &ResearchTree) -> Result<()> {
        self.storage.update_tree(&tree.snapshot()).await?;
        Ok(())
    }

    /// Remove a tree. Returns whether it was stored.
    pub async fn delete(&self, research_id: Uuid) -> Result<bool> {
        Ok(self.storage.delete_tree(research_id).await?)
    }

    /// Every stored tree, in ID order.
    pub async fn list(&self) -> Result<Vec<ResearchTree>> {
        let snapshots = self.storage.list_trees().await?;
        snapshots
            .into_iter()
            .map(|snapshot| ResearchTree::from_snapshot(snapshot).map_err(Into::into))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::SqliteStorage;

    fn node(id: u128, title: &str) -> crate::tree::ResearchNode {
        crate::tree::ResearchNode {
            node_id: Uuid::from_u128(id),
            title: title.into(),
            description: String::new(),
        }
    }

    fn tree(research: u128) -> ResearchTree {
        ResearchTree::new(Uuid::from_u128(research), node(research * 10, "question"))
    }

    #[tokio::test]
    async fn trees_are_created_read_updated_deleted_and_listed() {
        let directory = tempfile::tempdir().unwrap();
        let open = || async {
            ResearchService::new(Box::new(
                SqliteStorage::open(directory.path().join("protocol.db"))
                    .await
                    .unwrap(),
            ))
        };
        let service = open().await;
        assert!(service.get(Uuid::from_u128(1)).await.unwrap().is_none());

        service.create(tree(1)).await.unwrap();
        // The same ID cannot be created twice; another tree can.
        assert!(matches!(
            service.create(tree(1)).await,
            Err(crate::error::Error::Storage(
                crate::storage::error::Error::TreeExists { .. }
            ))
        ));
        service.create(tree(2)).await.unwrap();

        // Edits are not visible until the tree is updated, and only then.
        let mut edited = service.get(Uuid::from_u128(1)).await.unwrap().unwrap();
        let child = edited
            .add_child(edited.root(), node(11, "analysis"))
            .unwrap();
        assert_eq!(
            service
                .get(Uuid::from_u128(1))
                .await
                .unwrap()
                .unwrap()
                .graph()
                .node_count(),
            1
        );
        service.update(&edited).await.unwrap();
        let reloaded = service.get(Uuid::from_u128(1)).await.unwrap().unwrap();
        assert_eq!(reloaded.snapshot(), edited.snapshot());
        assert_eq!(
            reloaded.children(reloaded.root()).collect::<Vec<_>>(),
            vec![child]
        );
        // Updating a tree that was never created fails instead of creating it.
        assert!(matches!(
            service.update(&tree(3)).await,
            Err(crate::error::Error::Storage(
                crate::storage::error::Error::TreeNotFound { .. }
            ))
        ));

        // Another process sees the same trees.
        let reopened = open().await;
        let listed = reopened.list().await.unwrap();
        assert_eq!(
            listed.iter().map(|t| t.research_id()).collect::<Vec<_>>(),
            vec![Uuid::from_u128(1), Uuid::from_u128(2)]
        );
        assert_eq!(listed[0].snapshot(), edited.snapshot());

        assert!(!service.delete(Uuid::from_u128(3)).await.unwrap());
        assert!(service.delete(Uuid::from_u128(1)).await.unwrap());
        assert!(service.get(Uuid::from_u128(1)).await.unwrap().is_none());
        assert_eq!(service.list().await.unwrap().len(), 1);
    }
}
