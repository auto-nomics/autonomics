//! Canvas edge (connection & annotation) writes for Agent callers.

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{parse_entry_id, resolve_entry, tool_err, validation};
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
    description = "Create, update, or delete a directed/undirected connection edge (with optional annotation label) between two visible cells on a Wiki entry's canvas."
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
    #[desc = "Source cell ID (required for upsert)"]
    from_cell_id: Option<String>,
    #[desc = "Target cell ID (required for upsert)"]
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
        let (patch, target_id) = match input.operation {
            EdgeOperation::Upsert => {
                let from_cell_id = input
                    .from_cell_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| validation("连线需要 from_cell_id"))?;
                let to_cell_id = input
                    .to_cell_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| validation("连线需要 to_cell_id"))?;
                let edge_id = input
                    .edge_id
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                let patch = CanvasPatch {
                    cell_layouts: Vec::new(),
                    edges_upsert: vec![CanvasEdgeInput {
                        id: Some(edge_id.clone()),
                        from_cell_id,
                        from_side: input.from_side.unwrap_or_else(|| "auto".into()),
                        from_end: input.from_end.unwrap_or_else(|| "none".into()),
                        to_cell_id,
                        to_side: input.to_side.unwrap_or_else(|| "auto".into()),
                        to_end: input.to_end.unwrap_or_else(|| "arrow".into()),
                        label: input.label.unwrap_or_default(),
                        color: input.color.unwrap_or_default(),
                        style: input.style.unwrap_or_else(|| "bezier".into()),
                    }],
                    edge_ids_delete: Vec::new(),
                };
                (patch, edge_id)
            }
            EdgeOperation::Delete => {
                let edge_id = input
                    .edge_id
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| validation("删除连线需要 edge_id"))?;
                let patch = CanvasPatch {
                    cell_layouts: Vec::new(),
                    edges_upsert: Vec::new(),
                    edge_ids_delete: vec![edge_id.clone()],
                };
                (patch, edge_id)
            }
        };
        let (mtime, edges) = self
            .handle
            .patch_canvas(entry_id, None, patch)
            .await
            .map_err(tool_err)?;
        Ok(ToolResult::success_json(json!({
            "edge_id": target_id,
            "mtime": mtime,
            "edges": edges,
        })))
    }
}
