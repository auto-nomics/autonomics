use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::truncate_chars;

const DEFAULT_EVENT_LIMIT: usize = 40;
const MAX_EVENT_LIMIT: usize = 200;
const MAX_EVENT_PAYLOAD_CHARS: usize = 4000;

#[tool(
    name = "acp_get_session",
    description = "Inspect an external ACP session's current status, live config options / \
                   modes / models, plan, pending permission requests, and paginated timeline \
                   events. Use this to drill into full tool outputs or diagnose errors without \
                   flooding your context."
)]
pub(super) struct AcpGetSessionInput {
    /// ACP session ID.
    session_id: String,
    /// Return only events with `seq > after_seq` (default: 0).
    #[serde(default)]
    after_seq: Option<i64>,
    /// Maximum number of events to return from the matching tail (default: 40, max: 200).
    #[serde(default)]
    limit: Option<usize>,
    /// Optional event kind filter (e.g. `["user_prompt", "assistant_message", "tool_call", "error"]`).
    #[serde(default)]
    kinds: Option<Vec<String>>,
    /// Include recent stderr diagnostic lines from the harness process (default: false).
    #[serde(default)]
    include_stderr: Option<bool>,
}

pub(super) struct AcpGetSessionTool {
    pub(super) acp: Arc<acp::AcpManager>,
}

fn bound_event_payload(val: serde_json::Value) -> serde_json::Value {
    let serialized = serde_json::to_string(&val).unwrap_or_default();
    if serialized.len() <= MAX_EVENT_PAYLOAD_CHARS {
        return val;
    }
    let (preview, _) = truncate_chars(&serialized, MAX_EVENT_PAYLOAD_CHARS);
    json!({
        "_truncated": true,
        "preview": preview,
    })
}

#[async_trait]
impl ToolFunction for AcpGetSessionTool {
    type Input = AcpGetSessionInput;

    async fn run(
        &self,
        input: AcpGetSessionInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let detail = match self.acp.get_session(input.session_id.trim()).await {
            Ok(d) => d,
            Err(err) => {
                return Ok(ToolResult::error(format!(
                    "Failed to inspect ACP session `{}`: {err}",
                    input.session_id
                )));
            }
        };

        let after_seq = input.after_seq.unwrap_or(0);
        let limit = input
            .limit
            .unwrap_or(DEFAULT_EVENT_LIMIT)
            .clamp(1, MAX_EVENT_LIMIT);
        let kinds = input.kinds.unwrap_or_default();
        let include_stderr = input.include_stderr.unwrap_or(false);

        let filtered: Vec<_> = detail
            .events
            .into_iter()
            .filter(|ev| ev.seq > after_seq)
            .filter(|ev| kinds.is_empty() || kinds.iter().any(|k| k.eq_ignore_ascii_case(&ev.kind)))
            .collect();

        let total_matching_events = filtered.len();
        let skipped_older = total_matching_events.saturating_sub(limit);
        let events: Vec<_> = filtered
            .into_iter()
            .skip(skipped_older)
            .map(|mut ev| {
                ev.payload = bound_event_payload(ev.payload);
                ev
            })
            .collect();

        let mut payload = json!({
            "summary": detail.summary,
            "agent_info": detail.agent_info,
            "capabilities": detail.capabilities,
            "config_options": detail.config_options,
            "modes": detail.modes,
            "models": detail.models,
            "plan": detail.plan,
            "usage": detail.usage,
            "pending_permissions": detail.pending_permissions,
            "total_matching_events": total_matching_events,
            "skipped_older_events": skipped_older,
            "events": events,
        });

        if include_stderr {
            let tail: Vec<_> = detail.stderr.iter().rev().take(40).rev().cloned().collect();
            payload["stderr_tail"] = json!(tail);
        }

        Ok(ToolResult::success_json(payload))
    }
}
