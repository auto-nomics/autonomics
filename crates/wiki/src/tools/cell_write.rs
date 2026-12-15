//! Structure-aware Wiki writes for Agent callers.

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::{Value, json};

use super::{EditableCells, encode_body, resolve_entry, validation};
use crate::cells::{CellInput, CellLayout, auto_place_layout};
use crate::service::WikiHandle;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Insert,
    Update,
    Move,
    Delete,
}

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema, Default)]
struct CellLayoutInput {
    x: Option<f64>,
    y: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
    color: Option<String>,
    z_index: Option<i64>,
    collapsed: Option<bool>,
}

#[tool(
    name = "wiki_write_cell",
    description = "Insert, replace, move, or delete a single Wiki canvas cell. Read wiki_get first and pass its revision. Supports md, note (annotation card), group ({label}), plan ({steps, notes}), image, demo, excalidraw ({entry_id, attachment_id, filename} drawing), quiz, and agent cells. When inserting without explicit layout x/y, the server automatically places the cell without overlapping existing cells (optionally relative to near_cell_id). A cell or plan step linked to tasks or artifacts cannot be deleted or renamed."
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
    #[desc = "Cell kind for insert: md, note, group, plan, image, demo, excalidraw, quiz, or agent"]
    kind: Option<String>,
    #[desc = "Cell body matching kind (string for md/note; {label} for group; {steps, notes} for plan; {entry_id, attachment_id, filename} for image/demo/excalidraw; MedQuiz JSON for quiz; {agent_id, agent_path} for agent), required for insert and update"]
    body: Option<Value>,
    #[desc = "Zero-based final logical order position for move or insert. Insert defaults to the end"]
    position: Option<usize>,
    #[desc = "Optional 2D canvas layout overrides (x, y, width, height, color, z_index, collapsed)"]
    layout: Option<CellLayoutInput>,
    #[desc = "Optional anchor cell ID when inserting so the new cell is auto-placed adjacent to it"]
    near_cell_id: Option<String>,
    #[desc = "Relative placement when near_cell_id is set: right, below, left, or above (default: right)"]
    placement: Option<String>,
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
                let mut layout = auto_place_layout(
                    &document.cells,
                    &kind,
                    input.near_cell_id.as_deref(),
                    input.placement.as_deref(),
                );
                if let Some(ov) = input.layout {
                    if let Some(x) = ov.x {
                        layout.x = Some(x);
                    }
                    if let Some(y) = ov.y {
                        layout.y = Some(y);
                    }
                    if let Some(w) = ov.width {
                        layout.width = Some(w);
                    }
                    if let Some(h) = ov.height {
                        layout.height = Some(h);
                    }
                    if let Some(color) = ov.color {
                        layout.color = color.trim().to_string();
                    }
                    if let Some(z) = ov.z_index {
                        layout.z_index = z;
                    }
                    if let Some(collapsed) = ov.collapsed {
                        layout.collapsed = collapsed;
                    }
                }
                document.cells.insert(
                    position,
                    CellInput {
                        id: Some(id.clone()),
                        kind,
                        content,
                        stored: false,
                        layout,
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
                if let Some(ov) = input.layout {
                    apply_layout_override(&mut cell.layout, ov);
                }
                cell.id.clone()
            }
            Operation::Move => {
                let index = index()?;
                if input.kind.is_some() || input.body.is_some() {
                    return Err(validation("移动时请只传入目标 cell 和 position 或 layout"));
                }
                if let Some(ov) = input.layout {
                    apply_layout_override(&mut document.cells[index].layout, ov);
                }
                if let Some(position) = input.position {
                    if position >= len {
                        return Err(validation("移动需要有效的目标位置"));
                    }
                    let cell = document.cells.remove(index);
                    let id = cell.id.clone();
                    document.cells.insert(position, cell);
                    id
                } else {
                    document.cells[index].id.clone()
                }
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

fn apply_layout_override(target: &mut CellLayout, ov: CellLayoutInput) {
    if let Some(x) = ov.x {
        target.x = Some(x);
    }
    if let Some(y) = ov.y {
        target.y = Some(y);
    }
    if let Some(w) = ov.width {
        target.width = Some(w);
    }
    if let Some(h) = ov.height {
        target.height = Some(h);
    }
    if let Some(color) = ov.color {
        target.color = color.trim().to_string();
    }
    if let Some(z) = ov.z_index {
        target.z_index = z;
    }
    if let Some(collapsed) = ov.collapsed {
        target.collapsed = collapsed;
    }
}
