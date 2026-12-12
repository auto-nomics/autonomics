//! Structure-aware Wiki writes for Agent callers.

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::{Value, json};

use super::{EditableCells, encode_body, resolve_entry, validation};
use crate::cells::CellInput;
use crate::service::WikiHandle;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Insert,
    Update,
    Move,
    Delete,
}

#[tool(
    name = "wiki_write_cell",
    description = "Insert, replace, move, or delete a single Wiki cell. Read wiki_get first and pass its revision. Plan bodies have notes (string) and steps (array of objects with title and optional targets). A cell or plan step linked to tasks or artifacts cannot be deleted or renamed."
)]
pub struct WikiWriteCellInput {
    #[desc = "Entry UUID as a fallback when the title is not available"]
    id: Option<String>,
    #[desc = "Exact entry title"]
    title: Option<String>,
    #[desc = "The revision returned by wiki_get or the last successful cell write"]
    expected_revision: i64,
    #[desc = "insert, update, move, or delete"]
    operation: Operation,
    #[desc = "Target cell ID for update, move, or delete"]
    cell_id: Option<String>,
    #[desc = "Cell kind for insert: md, plan, image, demo, quiz, or agent"]
    kind: Option<String>,
    #[desc = "Cell body matching kind (string for md; {steps, notes} for plan; {entry_id, attachment_id, filename} for image/demo; MedQuiz JSON for quiz; {agent_id, agent_path} for agent), required for insert and update"]
    body: Option<Value>,
    #[desc = "Zero-based final position for move or insert. Insert defaults to the end"]
    position: Option<usize>,
}

pub struct WikiWriteCellTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiWriteCellTool {
    type Input = WikiWriteCellInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.handle, input.id, input.title).await?;
        let mut document =
            EditableCells::load(&self.handle, entry, Some(input.expected_revision)).await?;
        let len = document.cells.len();
        let index = || {
            let id = input
                .cell_id
                .as_deref()
                .ok_or_else(|| validation("此操作需要 cell_id"))?;
            document.find(id)
        };
        let body = || {
            input
                .body
                .as_ref()
                .ok_or_else(|| validation("此操作需要 body"))
        };
        let cell_id = match input.operation {
            Operation::Insert => {
                if input.cell_id.is_some() {
                    return Err(validation("插入时由系统分配 cell ID"));
                }
                let kind = input.kind.ok_or_else(|| validation("插入时需要 kind"))?;
                let position = input.position.unwrap_or(len);
                if position > len {
                    return Err(validation("插入位置超出 cell 列表"));
                }
                let content = encode_body(&kind, body()?)?;
                let id = uuid::Uuid::new_v4().to_string();
                document.cells.insert(
                    position,
                    CellInput {
                        id: Some(id.clone()),
                        kind,
                        content,
                        stored: false,
                    },
                );
                Some(id)
            }
            Operation::Update => {
                let index = index()?;
                if input.kind.is_some() || input.position.is_some() {
                    return Err(validation("更新正文时请只传入目标 cell 和 body"));
                }
                let cell = &mut document.cells[index];
                let content = encode_body(&cell.kind, body()?)?;
                cell.content = content;
                cell.id.clone()
            }
            Operation::Move => {
                let index = index()?;
                if input.kind.is_some() || input.body.is_some() {
                    return Err(validation("移动时请只传入目标 cell 和 position"));
                }
                let position = input
                    .position
                    .filter(|&position| position < len)
                    .ok_or_else(|| validation("移动需要有效的目标位置"))?;
                let cell = document.cells.remove(index);
                let id = cell.id.clone();
                document.cells.insert(position, cell);
                id
            }
            Operation::Delete => {
                let index = index()?;
                if input.kind.is_some() || input.body.is_some() || input.position.is_some() {
                    return Err(validation("删除时请只传入目标 cell"));
                }
                document.cells.remove(index).id
            }
        };
        let revision = document.save(&self.handle).await?;
        Ok(ToolResult::success_json(
            json!({ "cell_id": cell_id, "revision": revision }),
        ))
    }
}
