//! Append-only history shared by script and DAG executions.
//!
//! One protocol UUID identifies one ordered stream, including its registered
//! revisions, runs and reviews. A service reads the stream, validates its
//! command against that history, and appends with the revision it observed.
//! Authorization and lifecycle rules belong to the service. Storage owns
//! atomicity, ordering and retry semantics. Large files live in artifact
//! storage and must be durable before an event referencing them is committed.

use std::num::NonZeroU32;
use std::time::SystemTime;

use async_trait::async_trait;
use uuid::Uuid;

use super::error::Result;
use crate::service::ProtocolEvent;

/// A run whose request is committed but whose terminal outcome is not.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PendingDispatch {
    pub protocol_id: Uuid,
    pub run_id: Uuid,
    pub version_id: Uuid,
}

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

    /// Atomically append a run request and queue its dispatch. A retry of an
    /// already stored command does not queue a second dispatch.
    async fn enqueue(&self, protocol_id: Uuid, command: AppendCommand) -> Result<StoredEvent>;

    /// Dispatches still awaiting a recorded terminal outcome, so a restarted
    /// process finds them without replaying every protocol stream.
    async fn pending_dispatches(&self) -> Result<Vec<PendingDispatch>>;

    /// Drop the dispatch queue entry of a run whose outcome is recorded.
    async fn release_dispatch(&self, run_id: Uuid) -> Result<()>;
}
