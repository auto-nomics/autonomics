use agentik_core::tools::{ToolError, ToolFunction, ToolRegistration};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use crate::task_board::{NewArtifact, TaskBoard};

#[tool(
    name = "wiki_task_claim",
    description = "Pull and claim the oldest available task from the shared Wiki board. Returns its entry ID, quoted passage, and claim token. Claim only one task at a time."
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
        let svc = |message: &str| super::svc_err(message.to_string());
        let claim = self
            .board
            .claim(&self.agent)
            .await
            .map_err(super::svc_err)?;
        Ok(ToolResult::success_json(match claim {
            Some((task, token)) => {
                // A task filed from a plan step returns that plan's steps, so
                // the worker knows which step it serves and what comes around it.
                let plan = match task.plan_id.as_deref() {
                    Some(plan_id) => self
                        .board
                        .plan_steps(plan_id.parse().map_err(|_| svc("invalid plan id"))?)
                        .await
                        .map_err(super::svc_err)?,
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
                  Pass the analysis flow and run ID when you executed one, and list every output file you produced, so each is tracked as artifacts of the entry (and of its plan step, when it came from one)."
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
        let (entry_id, step_id, plan_id) =
            (completed.entry_id, completed.step_id, completed.plan_id);
        if input.flow.is_some() {
            let new = NewArtifact {
                entry_id,
                step_id: step_id.clone(),
                plan_id,
                task_id: Some(id),
                kind: "flow_run".into(),
                label: "flow".into(),
                uri: None,
                run_id: input.run_id.clone(),
                flow_json: input.flow,
            };
            self.board
                .add_artifact(&self.agent, new)
                .await
                .map_err(super::svc_err)?;
        }
        for uri in input.outputs {
            let label = uri
                .rsplit(['/', ':'])
                .find(|segment| !segment.is_empty())
                .unwrap_or("output")
                .to_string();
            let new = NewArtifact {
                entry_id,
                step_id: step_id.clone(),
                plan_id,
                task_id: Some(id),
                kind: "file".into(),
                label,
                uri: Some(uri),
                run_id: input.run_id.clone(),
                flow_json: None,
            };
            self.board
                .add_artifact(&self.agent, new)
                .await
                .map_err(super::svc_err)?;
        }
        Ok(ToolResult::success_json(json!({ "completed": true })))
    }
}

#[tool(
    name = "wiki_attach_artifact",
    description = "Track something you produced under a Wiki entry's plan step: a file, a Wiki entry you wrote, a run, or a note. The item stays where it is; this records where to find it."
)]
pub struct AttachInput {
    #[desc = "Entry UUID the artifact belongs to"]
    entry_id: String,
    #[desc = "Step title inside the plan entry; omit when the artifact is not from a step"]
    step_id: Option<String>,
    #[desc = "UUID of the plan entry the step belongs to; required with step_id"]
    plan_id: Option<String>,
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
        let new = NewArtifact {
            entry_id: super::parse_entry_id(&input.entry_id)?,
            step_id: input.step_id,
            plan_id: input
                .plan_id
                .map(|id| super::parse_entry_id(&id))
                .transpose()?,
            task_id: input
                .task_id
                .map(|id| super::parse_entry_id(&id))
                .transpose()?,
            kind: kind.into(),
            label: label.into(),
            uri: input.uri,
            run_id: input.run_id,
            flow_json: input.flow,
        };
        let id = self
            .board
            .add_artifact(&self.agent, new)
            .await
            .map_err(super::svc_err)?;
        Ok(ToolResult::success_json(json!({ "artifact_id": id })))
    }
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
        Attach {
            board: board.clone(),
            agent: agent.into(),
        }
        .into(),
    ]
}
