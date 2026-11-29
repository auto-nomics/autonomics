//! Execution backends and how a run ends.

use crate::service::artifact::ArtifactRef;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionBackend {
    Script,
    Dag,
}

/// A successful completion seals the output manifest (including actual inputs,
/// environment and outputs). Failed or cancelled attempts retain diagnostics.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Succeeded { manifest: ArtifactRef },
    Failed { diagnostics: ArtifactRef },
    Cancelled { diagnostics: Option<ArtifactRef> },
}
