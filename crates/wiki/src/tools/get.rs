//! `wiki_get`:按 id 或精确标题取单个词条全文、2D 画布布局与连线。

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{cell_json, cell_summary_json, parse_entry_id, resolve_entry, tool_err, validation};
use crate::cells::Cell;
use crate::service::WikiHandle;

#[tool(
    name = "wiki_get",
    description = "Fetch one wiki entry by exact title, with UUID as a fallback. \
                   Returns its 2D canvas cells (ID, kind, body, stored flag, and layout x/y/width/height/color/z_index/collapsed), \
                   canvas edges (with relationship labels and anchors), revision for writes, full projected content, metadata, and citations. \
                   Pass summary_only=true to cheaply inspect large canvases (cell previews, layouts, and edges without full bodies), or cell_id to inspect a single cell and its connected edges."
)]
pub struct WikiGetInput {
    #[desc = "Fallback entry id (UUID string) when the title is unavailable or does not resolve"]
    pub id: Option<String>,
    #[desc = "Exact entry title (preferred)"]
    pub title: Option<String>,
    #[desc = "Optional cell ID to read just that cell, its connected edges, and entry metadata"]
    pub cell_id: Option<String>,
    #[desc = "When true, omit full cell bodies and projected content, returning compact cell previews, layouts, stored flags, and edges (default false)"]
    pub summary_only: Option<bool>,
}

pub struct WikiGetTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiGetTool {
    type Input = WikiGetInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.handle, input.id, input.title).await?;
        let mut document = self
            .handle
            .get_cell_document(parse_entry_id(&entry.id)?)
            .await
            .map_err(tool_err)?;
        let e = document.entry;
        if document.cells.is_empty() && !e.content.trim().is_empty() {
            document.cells.push(Cell {
                title: String::new(),
                id: String::new(),
                position: 0,
                kind: "md".into(),
                content: e.content.clone(),
                stored: false,
                layout: Default::default(),
            });
        }
        let summary_only = input.summary_only.unwrap_or(false);
        let serialize_cell = |c: &Cell| {
            if summary_only {
                cell_summary_json(c)
            } else {
                cell_json(c)
            }
        };
        let (cells, edges) = match input.cell_id.as_deref() {
            Some(id) => {
                let target = document
                    .cells
                    .iter()
                    .find(|c| !c.id.is_empty() && c.id == id)
                    .ok_or_else(|| validation("找不到该词条中的 cell"))?;
                let connected_edges: Vec<_> = document
                    .edges
                    .into_iter()
                    .filter(|edge| edge.from_cell_id == id || edge.to_cell_id == id)
                    .collect();
                (vec![serialize_cell(target)?], connected_edges)
            }
            None => (
                document
                    .cells
                    .iter()
                    .map(serialize_cell)
                    .collect::<Result<Vec<_>, _>>()?,
                document.edges,
            ),
        };
        let citations = self.handle.get_citations(&e.id).await.map_err(tool_err)?;
        let mut result = json!({
            "id": e.id,
            "title": e.title,
            "alias": e.alias,
            "tags": e.tags,
            "cells": cells,
            "edges": edges,
            "revision": document.revision,
            "citations": citations,
            "ctime": e.ctime,
            "mtime": e.mtime,
        });
        if input.cell_id.is_none() && !summary_only {
            result["content"] = json!(e.content);
        }
        Ok(ToolResult::success_json(result))
    }
}
