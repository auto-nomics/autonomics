//! Lifecycle of a registered plan and its runs.

use uuid::Uuid;

use super::{ArtifactRef, ReviewDecision, RunOutcome};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ProtocolEvent {
    /// Freeze the complete plan tree for this version.
    Registered {
        version_id: Uuid,
        plan_snapshot: ArtifactRef,
    },
    /// Append before invoking the executor. Each attempt has its own run ID.
    RunRequested {
        run_id: Uuid,
        version_id: Uuid,
    },
    RunFinished {
        run_id: Uuid,
        outcome: RunOutcome,
    },
    /// Review the immutable output manifest of the successful run.
    Reviewed {
        run_id: Uuid,
        decision: ReviewDecision,
        rationale: String,
    },
}
