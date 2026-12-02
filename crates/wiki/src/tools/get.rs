//! `wiki_get`:按 id 或精确标题取单个词条全文。

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{resolve_entry, tool_err};
use crate::service::WikiHandle;

#[tool(
    name = "wiki_get",
    description = "Fetch one wiki entry by exact title, with UUID as a fallback. \
                   Returns full content, alias, tags, and timestamps."
)]
pub struct WikiGetInput {
    #[desc = "Fallback entry id (UUID string) when the title is unavailable or does not resolve"]
    pub id: Option<String>,
    #[desc = "Exact entry title (preferred)"]
    pub title: Option<String>,
}

pub struct WikiGetTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiGetTool {
    type Input = WikiGetInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let e = resolve_entry(&self.handle, input.id, input.title).await?;
        let citations = self.handle.get_citations(&e.id).await.map_err(tool_err)?;
        Ok(ToolResult::success_json(json!({
            "id": e.id,
            "title": e.title,
            "alias": e.alias,
            "tags": e.tags,
            "content": e.content,
            "citations": citations,
            "ctime": e.ctime,
            "mtime": e.mtime,
        })))
    }
}
