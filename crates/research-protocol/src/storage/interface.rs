//! Persistence for research trees as an event log with a snapshot per tree.
//!
//! A tree is the sum of its events. Every append also refreshes the tree's
//! snapshot in the same transaction, so loading reads the snapshot and never
//! replays; replaying is only needed to look back in time. Creating a tree
//! adds its row; events and snapshots reference that row with a cascade. The service owns
//! validation; storage owns atomicity and ordering.

use async_trait::async_trait;
use uuid::Uuid;

use super::error::Result;
use crate::tree::{ResearchSnapshot, TreeEvent};

/// One stored event and the position it holds in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedEvent {
    /// Starts at one and increases without gaps across all trees.
    pub seq: u64,
    pub event: TreeEvent,
}

#[async_trait]
pub trait StorageInterface: Send + Sync {
    /// Append one event and make `snapshot` the tree's current snapshot, in a
    /// single transaction. `expected_seq` is the event the caller based its
    /// change on, or `None` for a tree that does not exist yet; a log that
    /// moved on since is refused. Returns the new event's position.
    async fn append(
        &self,
        research_id: Uuid,
        expected_seq: Option<u64>,
        event: &TreeEvent,
        snapshot: &ResearchSnapshot,
    ) -> Result<u64>;

    /// The current snapshot of a tree and the event it stands after.
    async fn snapshot(&self, research_id: Uuid) -> Result<Option<(u64, ResearchSnapshot)>>;

    /// A tree's events in order, up to `up_to_seq` when given.
    async fn events(&self, research_id: Uuid, up_to_seq: Option<u64>)
    -> Result<Vec<RecordedEvent>>;

    /// Remove a tree's events and snapshot. Returns whether it existed.
    async fn delete_tree(&self, research_id: Uuid) -> Result<bool>;

    /// Every tree with the event it currently stands after, in ID order.
    async fn list_trees(&self) -> Result<Vec<(Uuid, u64)>>;
}
