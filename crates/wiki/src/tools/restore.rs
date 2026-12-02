//! `wiki_restore`:从回收站恢复软删除的词条。

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{resolve_recycle_id, tool_err};
use crate::service::WikiHandle;

#[tool(
    name = "wiki_restore",
    description = "Restore a soft-deleted wiki entry from the recycle bin. Its indexes \
                   and links come back intact."
)]
pub struct WikiRestoreInput {
    #[desc = "Fallback entry id (UUID string) when the title is unavailable or does not resolve"]
    pub id: Option<String>,
    #[desc = "Exact entry title (preferred)"]
    pub title: Option<String>,
}

pub struct WikiRestoreTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiRestoreTool {
    type Input = WikiRestoreInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let id = resolve_recycle_id(
            &self.handle,
            input.title.as_deref(),
            input.id.as_deref(),
            false,
        )
        .await?;
        self.handle.restore_entry(id).await.map_err(tool_err)?;
        Ok(ToolResult::success_json(
            json!({ "restored": true, "id": id }),
        ))
    }
}
