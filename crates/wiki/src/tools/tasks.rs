use agentik_core::tools::{ToolError, ToolFunction, ToolRegistration};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use crate::task_board::TaskBoard;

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
        let claim = self
            .board
            .claim(&self.agent)
            .await
            .map_err(super::svc_err)?;
        Ok(ToolResult::success_json(match claim {
            Some((task, token)) => json!({ "task": task, "claim_token": token }),
            None => json!({ "task": null }),
        }))
    }
}

#[tool(
    name = "wiki_task_complete",
    description = "Complete a claimed Wiki task with a result for its author. Include evidence, links and any limitations."
)]
pub struct CompleteInput {
    #[desc = "Task UUID returned by wiki_task_claim"]
    task_id: String,
    #[desc = "Lease token returned by wiki_task_claim"]
    claim_token: String,
    #[desc = "Result to show the task author"]
    result: String,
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
        if !self
            .board
            .complete(&self.agent, id, token, result)
            .await
            .map_err(super::svc_err)?
        {
            return Err(super::svc_err(
                "The claim expired or belongs to another agent",
            ));
        }
        Ok(ToolResult::success_json(json!({ "completed": true })))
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
    ]
}
