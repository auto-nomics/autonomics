//! Canvas edge (connection & annotation) writes for Agent callers.

use std::collections::HashSet;
use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{
    parse_entry_id, resolve_entry, tool_err, validate_edge_end, validate_edge_side,
    validate_edge_style, validation,
};
use crate::cells::{CanvasEdgeInput, CanvasPatch};
use crate::service::WikiHandle;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum EdgeOperation {
    Upsert,
    Delete,
}

#[tool(
    name = "wiki_write_edge",
    description = "Create, partially update, or delete a directed/undirected connection edge (with optional midpoint annotation label) between two visible cells on a Wiki entry's 2D canvas. When `edge_id` matches an existing edge on `upsert`, omitted fields preserve their existing values. Lightweight write: does not create a redundant version snapshot."
)]
pub struct WikiWriteEdgeInput {
    #[desc = "Entry UUID as a fallback when the title is not available"]
    id: Option<String>,
    #[desc = "Exact entry title"]
    title: Option<String>,
    #[desc = "upsert or delete"]
    operation: EdgeOperation,
    #[desc = "Existing edge ID when updating or deleting; omitted to generate a new ID on upsert"]
    edge_id: Option<String>,
    #[desc = "Source cell ID (required when creating a new edge; optional when updating an existing edge_id)"]
    from_cell_id: Option<String>,
    #[desc = "Target cell ID (required when creating a new edge; optional when updating an existing edge_id)"]
    to_cell_id: Option<String>,
    #[desc = "Anchor side on source cell: auto, top, right, bottom, or left (default: auto)"]
    from_side: Option<String>,
    #[desc = "Anchor side on target cell: auto, top, right, bottom, or left (default: auto)"]
    to_side: Option<String>,
    #[desc = "Marker on source end: none or arrow (default: none)"]
    from_end: Option<String>,
    #[desc = "Marker on target end: none or arrow (default: arrow)"]
    to_end: Option<String>,
    #[desc = "Short relationship annotation rendered on the midpoint of the edge"]
    label: Option<String>,
    #[desc = "Optional color preset (1..6) or CSS hex color"]
    color: Option<String>,
    #[desc = "Curve style: bezier, straight, or step (default: bezier)"]
    style: Option<String>,
}

pub struct WikiWriteEdgeTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiWriteEdgeTool {
    type Input = WikiWriteEdgeInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.handle, input.id, input.title).await?;
        let entry_id = parse_entry_id(&entry.id)?;
        let document = self
            .handle
            .get_cell_document(entry_id)
            .await
            .map_err(tool_err)?;
        let visible_ids: HashSet<&str> = document
            .cells
            .iter()
            .filter(|c| !c.stored && !c.id.is_empty())
            .map(|c| c.id.as_str())
            .collect();

        let (patch, target_id, is_upsert) = match input.operation {
            EdgeOperation::Upsert => {
                let existing = input
                    .edge_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .and_then(|eid| document.edges.iter().find(|e| e.id == eid));

                let from_cell_id = input
                    .from_cell_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| existing.map(|e| e.from_cell_id.clone()))
                    .ok_or_else(|| validation("新建连线需要 from_cell_id"))?;
                let to_cell_id = input
                    .to_cell_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| existing.map(|e| e.to_cell_id.clone()))
                    .ok_or_else(|| validation("新建连线需要 to_cell_id"))?;

                if from_cell_id == to_cell_id {
                    return Err(validation("不允许卡片连接自身"));
                }
                if !visible_ids.contains(from_cell_id.as_str()) {
                    return Err(validation(format!(
                        "from_cell_id 不存在或处于收纳状态: {from_cell_id}"
                    )));
                }
                if !visible_ids.contains(to_cell_id.as_str()) {
                    return Err(validation(format!(
                        "to_cell_id 不存在或处于收纳状态: {to_cell_id}"
                    )));
                }

                let edge_id = input
                    .edge_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

                let from_side = match input.from_side.as_deref() {
                    Some(s) => validate_edge_side(s)?,
                    None => existing
                        .map(|e| e.from_side.clone())
                        .unwrap_or_else(|| "auto".into()),
                };
                let to_side = match input.to_side.as_deref() {
                    Some(s) => validate_edge_side(s)?,
                    None => existing
                        .map(|e| e.to_side.clone())
                        .unwrap_or_else(|| "auto".into()),
                };
                let from_end = match input.from_end.as_deref() {
                    Some(s) => validate_edge_end(s, "none")?,
                    None => existing
                        .map(|e| e.from_end.clone())
                        .unwrap_or_else(|| "none".into()),
                };
                let to_end = match input.to_end.as_deref() {
                    Some(s) => validate_edge_end(s, "arrow")?,
                    None => existing
                        .map(|e| e.to_end.clone())
                        .unwrap_or_else(|| "arrow".into()),
                };
                let style = match input.style.as_deref() {
                    Some(s) => validate_edge_style(s)?,
                    None => existing
                        .map(|e| e.style.clone())
                        .unwrap_or_else(|| "bezier".into()),
                };
                let label = match input.label {
                    Some(s) => s.trim().to_string(),
                    None => existing.map(|e| e.label.clone()).unwrap_or_default(),
                };
                let color = match input.color {
                    Some(s) => s.trim().to_string(),
                    None => existing.map(|e| e.color.clone()).unwrap_or_default(),
                };

                let patch = CanvasPatch {
                    cell_layouts: Vec::new(),
                    edges_upsert: vec![CanvasEdgeInput {
                        id: Some(edge_id.clone()),
                        from_cell_id,
                        from_side,
                        from_end,
                        to_cell_id,
                        to_side,
                        to_end,
                        label,
                        color,
                        style,
                    }],
                    edge_ids_delete: Vec::new(),
                };
                (patch, edge_id, true)
            }
            EdgeOperation::Delete => {
                let edge_id = input
                    .edge_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| validation("删除连线需要 edge_id"))?;
                if !document.edges.iter().any(|e| e.id == edge_id) {
                    return Err(validation(format!("找不到要删除的连线 edge_id: {edge_id}")));
                }
                let patch = CanvasPatch {
                    cell_layouts: Vec::new(),
                    edges_upsert: Vec::new(),
                    edge_ids_delete: vec![edge_id.clone()],
                };
                (patch, edge_id, false)
            }
        };

        let (mtime, edges) = self
            .handle
            .patch_canvas(entry_id, None, patch)
            .await
            .map_err(tool_err)?;
        let mut payload = json!({
            "edge_id": target_id,
            "mtime": mtime,
            "edges": edges,
        });
        if is_upsert && let Some(edge) = edges.iter().find(|e| e.id == target_id) {
            payload["edge"] = json!(edge);
        }
        Ok(ToolResult::success_json(payload))
    }
}
