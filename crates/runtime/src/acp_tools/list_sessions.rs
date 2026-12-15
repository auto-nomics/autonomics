use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::json;

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;

#[tool(
    name = "acp_list_sessions",
    description = "List persisted and live external ACP sessions so you can reuse an existing \
                   warm session for follow-up analysis instead of starting from scratch, or \
                   check which sessions are currently running or waiting for user permission."
)]
pub(super) struct AcpListSessionsInput {
    /// Optional harness ID or display name filter.
    #[serde(default)]
    harness: Option<String>,
    /// Optional status filter: stopped, starting, idle, running, waiting_permission, error.
    #[serde(default)]
    status: Option<String>,
    /// Optional Wiki entry UUID filter.
    #[serde(default)]
    wiki_entry_id: Option<String>,
    /// When true, return only sessions created by this built-in agent.
    #[serde(default)]
    only_mine: Option<bool>,
    /// Maximum number of sessions to return (default: 20, max: 100).
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) struct AcpListSessionsTool {
    pub(super) acp: Arc<acp::AcpManager>,
    pub(super) caller_path: String,
}

#[async_trait]
impl ToolFunction for AcpListSessionsTool {
    type Input = AcpListSessionsInput;

    async fn run(
        &self,
        input: AcpListSessionsInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let sessions = match self.acp.list_sessions().await {
            Ok(list) => list,
            Err(err) => {
                return Ok(ToolResult::error(format!(
                    "Failed to list ACP sessions: {err}"
                )));
            }
        };
        let harness_filter = input
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let status_filter = input
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let wiki_filter = input
            .wiki_entry_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let only_mine = input.only_mine.unwrap_or(false);
        let limit = input.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

        let matched: Vec<_> = sessions
            .into_iter()
            .filter(|s| {
                if let Some(hf) = harness_filter
                    && s.harness_id != hf
                    && !s.harness_name.eq_ignore_ascii_case(hf)
                {
                    return false;
                }
                if let Some(sf) = status_filter
                    && !s.status.as_str().eq_ignore_ascii_case(sf)
                {
                    return false;
                }
                if let Some(wf) = wiki_filter
                    && s.wiki_entry_id.as_deref() != Some(wf)
                {
                    return false;
                }
                if only_mine && s.created_by_agent.as_deref() != Some(self.caller_path.as_str()) {
                    return false;
                }
                true
            })
            .collect();

        let total_matched = matched.len();
        let truncated = total_matched > limit;
        let items: Vec<_> = matched.into_iter().take(limit).collect();

        Ok(ToolResult::success_json(json!({
            "total_matched": total_matched,
            "truncated": truncated,
            "sessions": items,
        })))
    }
}
