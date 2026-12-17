//! Built-in agent tools for orchestrating external ACP harnesses.
//!
//! Exposes a concise, async-native control surface backed directly by the
//! process-wide [`acp::AcpManager`] installed in [`crate::SharedInfra`].
//! Sessions created or driven through these tools share the exact same
//! persistence (`acp.db`), live child processes, permission gates, SSE event
//! stream, and Wiki `acp` cell sync as the REST/GUI/TUI workspace.

use std::sync::Arc;

use agentik_core::tools::ToolRegistration;

mod context_pack;
mod control_session;
mod dispatch;
mod get_session;
mod list_harnesses;
mod list_sessions;
mod list_workspaces;
mod manage_workspace;

pub use context_pack::{AcpContextSources, DispatchContextRefs};

use control_session::AcpControlSessionTool;
use dispatch::AcpDispatchTool;
use get_session::AcpGetSessionTool;
use list_harnesses::AcpListHarnessesTool;
use list_sessions::AcpListSessionsTool;
use list_workspaces::AcpListWorkspacesTool;
use manage_workspace::AcpManageWorkspaceTool;

/// Assemble the ACP orchestration toolset for an agent when an [`acp::AcpManager`]
/// is installed on [`crate::SharedInfra`].
pub fn acp_tools(
    acp: Option<Arc<acp::AcpManager>>,
    caller_path: &agentik_types::AgentPath,
) -> Vec<ToolRegistration> {
    acp_tools_with_context(acp, caller_path, AcpContextSources::default())
}

/// Assemble the ACP orchestration toolset wired to Autonomics's information
/// layer (Wiki, Bibliography, VFS) so `acp_dispatch` can package research
/// context briefs and automatically mount `acp` cells onto Wiki 2D canvases.
pub fn acp_tools_with_context(
    acp: Option<Arc<acp::AcpManager>>,
    caller_path: &agentik_types::AgentPath,
    sources: AcpContextSources,
) -> Vec<ToolRegistration> {
    let Some(acp) = acp else {
        return vec![];
    };
    let caller = caller_path.as_str().to_string();
    vec![
        ToolRegistration::from(AcpListHarnessesTool { acp: acp.clone() }),
        ToolRegistration::from(AcpListSessionsTool {
            acp: acp.clone(),
            caller_path: caller.clone(),
        }),
        ToolRegistration::from(AcpDispatchTool {
            acp: acp.clone(),
            caller_path: caller.clone(),
            sources,
        }),
        ToolRegistration::from(AcpListWorkspacesTool { acp: acp.clone() }),
        ToolRegistration::from(AcpManageWorkspaceTool {
            acp: acp.clone(),
            caller_path: caller.clone(),
        }),
        ToolRegistration::from(AcpGetSessionTool { acp: acp.clone() }),
        ToolRegistration::from(AcpControlSessionTool { acp }),
    ]
}

/// Truncate UTF-8 text cleanly at a character boundary.
pub(super) fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    if max_chars == 0 {
        return (String::new(), !text.is_empty());
    }
    let mut iter = text.char_indices();
    match iter.nth(max_chars) {
        Some((byte_idx, _)) => (text[..byte_idx].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// Sanitize a workspace folder name to a single safe relative path segment.
pub(super) fn sanitize_workspace_name(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        None
    } else {
        Some(trimmed.chars().take(64).collect())
    }
}

#[cfg(test)]
mod tests;
