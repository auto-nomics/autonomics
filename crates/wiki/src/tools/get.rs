//! `wiki_get`:按 id 或精确标题取单个词条全文。

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{cell_json, parse_entry_id, resolve_entry, tool_err, validation};
use crate::cells::Cell;
use crate::service::WikiHandle;

#[tool(
    name = "wiki_get",
    description = "Fetch one wiki entry by exact title, with UUID as a fallback. \
                   Returns ordered cells (ID, kind, body), revision for writes, full content, metadata, and citations."
)]
pub struct WikiGetInput {
    #[desc = "Fallback entry id (UUID string) when the title is unavailable or does not resolve"]
    pub id: Option<String>,
    #[desc = "Exact entry title (preferred)"]
    pub title: Option<String>,
    #[desc = "Optional cell ID to read just that cell and entry metadata"]
    pub cell_id: Option<String>,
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
                id: String::new(),
                position: 0,
                kind: "md".into(),
                content: e.content.clone(),
                stored: false,
                layout: Default::default(),
            });
        }
        let cells = match input.cell_id.as_deref() {
            Some(id) => vec![cell_json(
                document
                    .cells
                    .iter()
                    .find(|c| !c.id.is_empty() && c.id == id)
                    .ok_or_else(|| validation("找不到该词条中的 cell"))?,
            )?],
            None => document
                .cells
                .iter()
                .map(cell_json)
                .collect::<Result<Vec<_>, _>>()?,
        };
        let citations = self.handle.get_citations(&e.id).await.map_err(tool_err)?;
        let mut result = json!({
            "id": e.id,
            "title": e.title,
            "alias": e.alias,
            "tags": e.tags,
            "cells": cells,
            "edges": document.edges,
            "revision": document.revision,
            "citations": citations,
            "ctime": e.ctime,
            "mtime": e.mtime,
        });
        if input.cell_id.is_none() {
            result["content"] = json!(e.content);
        }
        Ok(ToolResult::success_json(result))
    }
}
