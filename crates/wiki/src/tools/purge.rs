//! `wiki_purge`:净删(不可逆,释放标题,清空全部衍生数据)。

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{resolve_recycle_id, tool_err};
use crate::service::WikiHandle;

#[tool(
    name = "wiki_purge",
    description = "PERMANENTLY delete a wiki entry: version history, links, and search \
                   index are scrubbed and the title is freed. Irreversible — \
                   prefer wiki_delete unless the caller explicitly asked for purge."
)]
pub struct WikiPurgeInput {
    #[desc = "Fallback entry id (UUID string) when the title is unavailable or does not resolve"]
    pub id: Option<String>,
    #[desc = "Exact entry title (preferred)"]
    pub title: Option<String>,
}

pub struct WikiPurgeTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiPurgeTool {
    type Input = WikiPurgeInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let id = resolve_recycle_id(
            &self.handle,
            input.title.as_deref(),
            input.id.as_deref(),
            true,
        )
        .await?;
        self.handle.purge_entry(id).await.map_err(tool_err)?;
        Ok(ToolResult::success_json(
            json!({ "purged": true, "id": id }),
        ))
    }
}
