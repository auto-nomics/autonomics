use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::json;

#[tool(
    name = "acp_list_harnesses",
    description = "List external ACP harnesses configured in Autonomics (e.g. Claude Code, \
                   Codex, Antigravity, Gemini CLI, OpenCode) along with their id, name, \
                   preset, description, tags, default_cwd, permission_mode, and attach_mcp \
                   settings. Call this first before `acp_dispatch` so you can choose the \
                   most suitable external execution harness for a coding, bioinformatics, \
                   or statistical analysis task."
)]
pub(super) struct AcpListHarnessesInput {
    /// Include disabled harnesses as well (default: false).
    #[serde(default)]
    include_disabled: Option<bool>,
}

pub(super) struct AcpListHarnessesTool {
    pub(super) acp: Arc<acp::AcpManager>,
}

#[async_trait]
impl ToolFunction for AcpListHarnessesTool {
    type Input = AcpListHarnessesInput;

    async fn run(
        &self,
        input: AcpListHarnessesInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let include_disabled = input.include_disabled.unwrap_or(false);
        let harnesses = match self.acp.list_harnesses().await {
            Ok(list) => list,
            Err(err) => {
                return Ok(ToolResult::error(format!(
                    "Failed to list ACP harnesses: {err}"
                )));
            }
        };
        let filtered: Vec<_> = harnesses
            .into_iter()
            .filter(|h| include_disabled || h.enabled)
            .map(|h| {
                // Intentionally omit raw `env` so secrets are never leaked into LLM context.
                json!({
                    "id": h.id,
                    "name": h.name,
                    "preset": h.preset,
                    "description": h.description,
                    "tags": h.tags,
                    "default_cwd": h.default_cwd,
                    "permission_mode": h.permission_mode,
                    "attach_mcp": h.attach_mcp,
                    "enabled": h.enabled,
                })
            })
            .collect();
        Ok(ToolResult::success_json(json!({
            "count": filtered.len(),
            "harnesses": filtered,
        })))
    }
}
