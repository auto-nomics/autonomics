//! Persistence for research protocols: research trees and the append-only
//! history of protocol events. A tree is stored as one whole snapshot under
//! its own ID; later writes replace it and keep no earlier state. The service
//! owns validation and lifecycle rules; storage owns atomicity.

use std::num::NonZeroU32;
use std::time::SystemTime;

use async_trait::async_trait;
use uuid::Uuid;

use super::error::Result;
use crate::service::ProtocolEvent;
use crate::tree::ResearchSnapshot;

/// Identity of the principal submitting an event. Agent IDs use the runtime UUID.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Agent { agent_id: Uuid },
    User { user_id: String },
    System,
}

/// One logical service command. The caller retains its id across retries.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AppendCommand {
    pub command_id: Uuid,
    pub actor: Actor,
    /// Zero for a new stream. This counts events, not protocol versions.
    pub expected_revision: u64,
    pub event: ProtocolEvent,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    /// Starts at one and increases without gaps within this protocol.
    pub revision: u64,
    pub command_id: Uuid,
    pub recorded_at: SystemTime,
    pub actor: Actor,
    pub event: ProtocolEvent,
}

#[async_trait]
pub trait StorageInterface: Send + Sync {
    /// Atomically append one event and assign its revision and timestamp.
    /// Check (protocol_id, command_id) before checking the stream revision:
    /// an identical retry returns the original stored event even if the head
    /// advanced. Reusing the key with different command contents returns
    /// CommandConflict. A fresh key with a stale revision returns
    /// RevisionConflict. Neither conflict changes the stream.
    async fn append(&self, protocol_id: Uuid, command: AppendCommand) -> Result<StoredEvent>;

    /// Read in ascending revision order, strictly after the cursor (zero starts
    /// at the beginning). An absent stream or exhausted cursor yields an empty
    /// page. Resume at the last returned revision; appends never move a cursor.
    async fn read(
        &self,
        protocol_id: Uuid,
        after_revision: u64,
        limit: NonZeroU32,
    ) -> Result<Vec<StoredEvent>>;

    /// Store a tree that is not stored yet.
    async fn insert_tree(&self, snapshot: &ResearchSnapshot) -> Result<()>;

    /// Replace a stored tree with this state.
    async fn update_tree(&self, snapshot: &ResearchSnapshot) -> Result<()>;

    /// The stored snapshot of one tree, if any. It is returned as written;
    /// the service is responsible for restoring a tree from it.
    async fn get_tree(&self, research_id: Uuid) -> Result<Option<ResearchSnapshot>>;

    /// Remove a tree. Returns whether it was stored.
    async fn delete_tree(&self, research_id: Uuid) -> Result<bool>;

    /// Every stored tree, in ID order.
    async fn list_trees(&self) -> Result<Vec<ResearchSnapshot>>;
}
