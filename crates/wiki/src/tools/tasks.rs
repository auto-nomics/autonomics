use agentik_core::tools::{ToolError, ToolFunction, ToolRegistration};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use crate::task_board::{NewArtifact, TaskBoard};

#[tool(
    name = "wiki_task_claim",
    description = "Pull and claim the oldest available task from the shared Wiki board. Returns its entry ID, quoted passage, and claim token. Claim only one task at a time. A task filed from a plan step also carries its cell_id and step_id, and plan_steps lists that plan so you know which step you serve and what its siblings are."
)]
pub struct ClaimInput {}

struct Claim {
    board: TaskBoard,
    agent: String,
}

#[async_trait]
impl ToolFunction for Claim {
    type Input = ClaimInput;
    async fn run(&self, _: ClaimInput) -> Result<ToolResult, ToolError> {
        let claim = self
            .board
            .claim(&self.agent)
            .await
            .map_err(super::svc_err)?;
        Ok(ToolResult::success_json(match claim {
            Some((task, token)) => {
                // The plan tells the worker which step it is serving.
                let plan = match task.cell_id.as_deref() {
                    Some(cell_id) => {
                        self.board
                            .plan_steps(cell_id.parse().map_err(|_| {
                                super::svc_err("the task names an invalid plan cell")
                            })?)
                            .await
                            .map_err(super::svc_err)?
                    }
                    None => Vec::new(),
                };
                json!({ "task": task, "claim_token": token, "plan_steps": plan })
            }
            None => json!({ "task": null }),
        }))
    }
}

#[tool(
    name = "wiki_task_complete",
    description = "Complete a claimed Wiki task with a result for its author. Include evidence, links and any limitations. \
                  Pass the analysis flow and run ID when you executed one, and list every output file you produced; each is tracked as an artifact of the entry and of its plan step."
)]
pub struct CompleteInput {
    #[desc = "Task UUID returned by wiki_task_claim"]
    task_id: String,
    #[desc = "Lease token returned by wiki_task_claim"]
    claim_token: String,
    #[desc = "Result to show the task author"]
    result: String,
    #[desc = "Run ID from run_flow, when the task executed a flow"]
    run_id: Option<String>,
    #[desc = "The flow graph that was executed (the JSON you passed to run_flow)"]
    flow: Option<serde_json::Value>,
    #[desc = "Mounted URIs of output files you produced, each exactly as reported by run_flow"]
    outputs: Vec<String>,
}

struct Complete {
    board: TaskBoard,
    agent: String,
}

#[async_trait]
impl ToolFunction for Complete {
    type Input = CompleteInput;
    async fn run(&self, input: CompleteInput) -> Result<ToolResult, ToolError> {
        let id = super::parse_entry_id(&input.task_id)?;
        let token = super::parse_entry_id(&input.claim_token)?;
        let result = input.result.trim();
        if result.is_empty() || result.len() > 64_000 {
            return Err(super::svc_err("Result must contain 1–64,000 bytes"));
        }
        let owned = self
            .board
            .complete(&self.agent, id, token, result, input.run_id.as_deref())
            .await
            .map_err(super::svc_err)?;
        let Some(completed) = owned else {
            return Err(super::svc_err(
                "The claim expired or belongs to another agent",
            ));
        };
        let (entry_id, cell_id, step_id) =
            (completed.entry_id, completed.cell_id, completed.step_id);
        let new = |kind: &str, label: String, uri: Option<String>, flow| NewArtifact {
            entry_id,
            cell_id,
            step_id: step_id.clone(),
            task_id: Some(id),
            kind: kind.into(),
            label,
            uri,
            run_id: input.run_id.clone(),
            flow_json: flow,
        };
        let mut artifacts = Vec::new();
        if input.flow.is_some() {
            artifacts.push(new("flow_run", "flow".into(), None, input.flow));
        }
        for uri in input.outputs {
            let label = uri
                .rsplit(['/', ':'])
                .find(|segment| !segment.is_empty())
                .unwrap_or("output")
                .to_string();
            artifacts.push(new("file", label, Some(uri), None));
        }
        for artifact in artifacts {
            self.board
                .add_artifact(&self.agent, artifact)
                .await
                .map_err(super::svc_err)?;
        }
        Ok(ToolResult::success_json(json!({ "completed": true })))
    }
}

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
    #[desc = "Task UUID this was produced for, when claimed through wiki_task_claim"]
    task_id: Option<String>,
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
    board: TaskBoard,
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
        let task_id = input
            .task_id
            .map(|id| super::parse_entry_id(&id))
            .transpose()?;
        let id = self
            .board
            .add_artifact(
                &self.agent,
                NewArtifact {
                    entry_id: id,
                    cell_id,
                    step_id: input.step_id,
                    task_id,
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
/// external ACP MCP server) that may record produced artifacts against a Wiki
/// entry without claiming or completing task-board leases.
pub fn artifact_registration(board: &TaskBoard, agent: &str) -> ToolRegistration {
    Attach {
        board: board.clone(),
        agent: agent.into(),
    }
    .into()
}

pub fn registrations(board: &TaskBoard, agent: &str) -> Vec<ToolRegistration> {
    vec![
        Claim {
            board: board.clone(),
            agent: agent.into(),
        }
        .into(),
        Complete {
            board: board.clone(),
            agent: agent.into(),
        }
        .into(),
        artifact_registration(board, agent),
    ]
}
