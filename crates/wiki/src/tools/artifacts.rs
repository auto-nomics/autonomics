use agentik_core::tools::{ToolError, ToolFunction, ToolRegistration};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use crate::artifacts::{ArtifactStore, NewArtifact};

#[tool(
    name = "wiki_attach_artifact",
    description = "Track something you produced for a Wiki entry or one of its plan steps: a file, a Wiki entry you wrote, a run, or a note. The item stays where it is; this records where to find it."
)]
pub struct AttachInput {
    #[desc = "Entry UUID the artifact belongs to"]
    entry_id: String,
    #[desc = "UUID of the plan cell the step belongs to; required with step_id"]
    cell_id: Option<String>,
    #[desc = "Step title inside the plan cell; omit when the artifact is not from a step"]
    step_id: Option<String>,
    #[desc = "file, entry, flow_run, note or another short kind"]
    kind: String,
    #[desc = "Short name shown in the entry"]
    label: String,
    #[desc = "Where to find it: a mounted URI for a file, a Wiki entry UUID, or a run ID"]
    uri: Option<String>,
    #[desc = "Run ID from run_flow, when the artifact is an execution"]
    run_id: Option<String>,
    #[desc = "The flow graph that was executed (the JSON you passed to run_flow)"]
    flow: Option<serde_json::Value>,
}

struct Attach {
    store: ArtifactStore,
    agent: String,
}

#[async_trait]
impl ToolFunction for Attach {
    type Input = AttachInput;
    async fn run(&self, input: AttachInput) -> Result<ToolResult, ToolError> {
        let label = input.label.trim();
        let kind = input.kind.trim();
        if label.is_empty() || kind.is_empty() {
            return Err(super::svc_err("label and kind must not be empty"));
        }
        let id = super::parse_entry_id(&input.entry_id)?;
        let cell_id = input
            .cell_id
            .map(|id| super::parse_entry_id(&id))
            .transpose()?;
        let id = self
            .store
            .add_artifact(
                &self.agent,
                NewArtifact {
                    entry_id: id,
                    cell_id,
                    step_id: input.step_id,
                    kind: kind.into(),
                    label: label.into(),
                    uri: input.uri,
                    run_id: input.run_id,
                    flow_json: input.flow,
                },
            )
            .await
            .map_err(super::svc_err)?;
        Ok(ToolResult::success_json(json!({ "artifact_id": id })))
    }
}

/// Standalone `wiki_attach_artifact` registration for callers (such as the
/// external ACP MCP server) that record produced artifacts against a Wiki
/// entry.
pub fn artifact_registration(store: &ArtifactStore, agent: &str) -> ToolRegistration {
    Attach {
        store: store.clone(),
        agent: agent.into(),
    }
    .into()
}
