//! Execution backends and how a run ends.

use std::collections::BTreeMap;

use async_trait::async_trait;

use crate::error::Result;

use super::artifact::ArtifactRef;

#[derive(
    serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
pub enum ExecutionBackend {
    Script,
    Dag,
}

/// Everything a backend needs to reproduce one registered version.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ExecutionSpec {
    pub backend: ExecutionBackend,
    /// Backend-specific definition, opaque to the protocol.
    pub definition: serde_json::Value,
    /// Frozen inputs by name.
    pub inputs: BTreeMap<String, ArtifactRef>,
    /// Plugins, images and reference data by name, each pinned to a version or digest.
    pub software: BTreeMap<String, String>,
}

/// A trusted execution backend. It verifies the frozen references, archives
/// its own complete evidence and reports exactly one terminal outcome.
#[async_trait]
pub trait Executor: Send + Sync {
    async fn execute(&self, run_id: uuid::Uuid, spec: &ExecutionSpec) -> Result<RunOutcome>;
}

/// A successful completion seals the output manifest (including actual inputs,
/// environment and outputs). Failed or cancelled attempts retain diagnostics.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Succeeded { manifest: ArtifactRef },
    Failed { diagnostics: ArtifactRef },
    Cancelled { diagnostics: Option<ArtifactRef> },
}
