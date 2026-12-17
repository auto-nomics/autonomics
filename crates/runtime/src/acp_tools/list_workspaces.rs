use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::json;

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;

#[tool(
    name = "acp_list_workspaces",
    description = "List ACP workspaces: the host directories external harness sessions run in, \
                   with the mounts, Git branch and session count of each. Use it to reuse an \
                   existing workspace with `acp_dispatch` (`workspace_id`) instead of creating \
                   another, or to find a workspace before changing it with `acp_manage_workspace`."
)]
pub(super) struct AcpListWorkspacesInput {
    /// Include archived workspaces (default: false).
    #[serde(default)]
    include_archived: Option<bool>,
    /// Only workspaces of this kind: managed, local, or worktree.
    #[serde(default)]
    kind: Option<String>,
    /// Maximum number of workspaces to return (default: 50, max: 200).
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) struct AcpListWorkspacesTool {
    pub(super) acp: Arc<acp::AcpManager>,
}

#[async_trait]
impl ToolFunction for AcpListWorkspacesTool {
    type Input = AcpListWorkspacesInput;

    async fn run(
        &self,
        input: AcpListWorkspacesInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let service = self.acp.workspaces();
        let (workspaces, counts) = match tokio::try_join!(
            service.list(input.include_archived.unwrap_or(false)),
            service.session_counts()
        ) {
            Ok(found) => found,
            Err(err) => {
                return Ok(ToolResult::error(format!(
                    "Failed to list ACP workspaces: {err}"
                )));
            }
        };
        let kind_filter = input
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(acp::WorkspaceKind::parse);
        let limit = input.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

        let mut items: Vec<_> = workspaces
            .into_iter()
            .filter(|ws| kind_filter.is_none_or(|kind| ws.kind == kind))
            .collect();
        let total_matched = items.len();
        let truncated = total_matched > limit;
        items.truncate(limit);
        let items: Vec<_> = items
            .into_iter()
            .map(|ws| {
                // Where a harness in this workspace is told to put deliverables.
                let outputs_dir = (ws.kind == acp::WorkspaceKind::Managed)
                    .then(|| format!("{}/outputs", ws.root_path));
                json!({
                    "id": ws.id,
                    "name": ws.name,
                    "kind": ws.kind,
                    "root_path": ws.root_path,
                    "parent_workspace_id": ws.parent_workspace_id,
                    "git_branch": ws.git_branch,
                    "mounts": ws.mounts,
                    "default_harness_id": ws.default_harness_id,
                    "session_count": counts.get(&ws.id).copied().unwrap_or(0),
                    "wiki_entry_id": ws.wiki_entry_id,
                    "pinned": ws.pinned,
                    "archived": ws.archived,
                    "outputs_dir": outputs_dir,
                })
            })
            .collect();

        Ok(ToolResult::success_json(json!({
            "total_matched": total_matched,
            "truncated": truncated,
            "workspaces": items,
        })))
    }
}
