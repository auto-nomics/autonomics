//! Event-backed management of research trees. Every change is one event; the
//! tree's current state is read from the snapshot kept beside the log.

use uuid::Uuid;

use super::error::Result;
use crate::{
    storage::{StorageInterface, error::Error as StorageError},
    tree::{ResearchTree, TreeEvent},
};

pub struct ResearchService {
    storage: Box<dyn StorageInterface>,
}

impl ResearchService {
    pub fn new(storage: Box<dyn StorageInterface>) -> Self {
        Self { storage }
    }

    /// Create a tree holding only an empty root node. Fails when a tree with
    /// the same ID is already stored. Returns the event this creates.
    pub async fn create(&self, research_id: Uuid) -> Result<u64> {
        let root_id = Uuid::new_v4();
        let tree = ResearchTree::with_root(research_id, root_id);
        Ok(self
            .storage
            .append(
                research_id,
                None,
                &TreeEvent::Created { root_id },
                &tree.snapshot(),
            )
            .await?)
    }

    /// The current state of a tree, and the event it stands after.
    pub async fn get(&self, research_id: Uuid) -> Result<Option<(ResearchTree, u64)>> {
        self.storage
            .snapshot(research_id)
            .await?
            .map(|(seq, snapshot)| Ok((ResearchTree::from_snapshot(snapshot)?, seq)))
            .transpose()
    }

    /// Append a change made to the tree as it stood after `expected_seq`.
    /// The change is refused when the tree has moved on since, so two writers
    /// cannot overwrite each other. Returns the event this creates.
    pub async fn add_node(
        &self,
        research_id: Uuid,
        expected_seq: u64,
        event: &TreeEvent,
    ) -> Result<u64> {
        let (mut tree, seq) = self
            .get(research_id)
            .await?
            .ok_or(StorageError::TreeNotFound { research_id })?;
        if seq != expected_seq {
            return Err(StorageError::RevisionConflict {
                research_id,
                expected: Some(expected_seq),
                actual: Some(seq),
            }
            .into());
        }
        tree.apply(event)?;
        Ok(self
            .storage
            .append(research_id, Some(expected_seq), event, &tree.snapshot())
            .await?)
    }

    /// The tree as it stood after event `seq`. `None` when the tree had no
    /// events by then. This is the one place the log is replayed.
    pub async fn get_at(&self, research_id: Uuid, seq: u64) -> Result<Option<ResearchTree>> {
        let events = self.storage.events(research_id, Some(seq)).await?;
        if events.is_empty() {
            return Ok(None);
        }
        let history: Vec<_> = events.into_iter().map(|recorded| recorded.event).collect();
        Some(ResearchTree::replay(research_id, &history).map_err(Into::into)).transpose()
    }

    /// Remove a tree together with its whole history. Returns whether it existed.
    pub async fn delete(&self, research_id: Uuid) -> Result<bool> {
        Ok(self.storage.delete_tree(research_id).await?)
    }

    /// Every stored tree with the event it stands after, in ID order.
    pub async fn list(&self) -> Result<Vec<(Uuid, u64)>> {
        Ok(self.storage.list_trees().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        research::{Error, testing::node},
        storage::SqliteStorage,
    };

    fn added(parent: uuid::Uuid, id: u128) -> TreeEvent {
        TreeEvent::node_added(parent, &node(id, "analysis"))
    }

    #[tokio::test]
    async fn trees_are_created_extended_looked_back_and_deleted() {
        let directory = tempfile::tempdir().unwrap();
        let open = || async {
            ResearchService::new(Box::new(
                SqliteStorage::open(directory.path().join("protocol.db"))
                    .await
                    .unwrap(),
            ))
        };
        let service = open().await;
        let research = Uuid::from_u128(1);
        assert!(service.get(research).await.unwrap().is_none());

        // A new tree is nothing but an empty root.
        let created = service.create(research).await.unwrap();
        let (tree, seq) = service.get(research).await.unwrap().unwrap();
        assert_eq!((seq, tree.graph().node_count()), (created, 1));
        let root = tree.node(tree.root()).unwrap();
        assert_eq!((root.title.as_str(), root.description.as_str()), ("", ""));
        assert!(matches!(
            service.create(research).await,
            Err(Error::Storage(StorageError::TreeExists { .. }))
        ));

        // Each change is one event, and the tree stands after the latest.
        let first = service
            .add_node(research, created, &added(root.node_id, 11))
            .await
            .unwrap();
        let second = service
            .add_node(research, first, &added(root.node_id, 12))
            .await
            .unwrap();
        assert_eq!((first, second), (created + 1, created + 2));
        let (tree, seq) = service.get(research).await.unwrap().unwrap();
        assert_eq!(seq, second);
        assert_eq!(tree.graph().node_count(), 3);
        assert!(tree.index_of(Uuid::from_u128(11)).is_some());

        // Looking back replays the log up to a given event.
        let at_start = service.get_at(research, created).await.unwrap().unwrap();
        assert_eq!(at_start.graph().node_count(), 1);
        let after_first = service.get_at(research, first).await.unwrap().unwrap();
        assert_eq!(after_first.graph().node_count(), 2);
        assert!(after_first.index_of(Uuid::from_u128(12)).is_none());
        assert_eq!(
            service
                .get_at(research, second)
                .await
                .unwrap()
                .unwrap()
                .snapshot(),
            tree.snapshot()
        );
        assert!(
            service
                .get_at(research, created - 1)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            service
                .get_at(Uuid::from_u128(9), second)
                .await
                .unwrap()
                .is_none()
        );

        // Another process sees the same trees.
        let reopened = open().await;
        let listed = reopened.list().await.unwrap();
        assert_eq!(listed, vec![(research, second)]);
        assert_eq!(
            reopened.get(research).await.unwrap().unwrap().0.snapshot(),
            tree.snapshot()
        );

        assert!(!service.delete(Uuid::from_u128(9)).await.unwrap());
        assert!(service.delete(research).await.unwrap());
        assert!(service.get(research).await.unwrap().is_none());
        assert!(service.get_at(research, second).await.unwrap().is_none());
        assert!(service.list().await.unwrap().is_empty());
    }
}
