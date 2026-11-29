//! Lifecycle of a registered plan and its runs.

use uuid::Uuid;

use super::{ArtifactRef, ExecutionSpec, ReviewDecision, RunOutcome};

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ProtocolEvent {
    /// Freeze the plan tree and, when the version is executable, how to run it.
    /// Versions registered without a specification stay read-only.
    Registered {
        version_id: Uuid,
        plan_snapshot: ArtifactRef,
        #[serde(default)]
        execution: Option<ExecutionSpec>,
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
