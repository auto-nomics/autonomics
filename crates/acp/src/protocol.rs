//! Pure ACP v1 JSON-RPC 2.0 wire parsing and serialization helpers.

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::types::{
    AgentCapabilitiesView, AgentInfo, AuthMethodView, AvailableCommand, ConfigOption,
    ConfigOptionChoice, PendingPermission, PermissionDecision, PermissionMode, PermissionOption,
    PlanEntry, SessionModeInfo, SessionModesState, ToolCallLocation, UsageInfo,
};

/// Parsed `initialize` result.
#[derive(Debug, Clone)]
pub struct InitializeOutcome {
    pub protocol_version: u64,
    pub agent_info: Option<AgentInfo>,
    pub capabilities: AgentCapabilitiesView,
    pub auth_methods: Vec<AuthMethodView>,
}

/// Parsed `session/new` / `session/resume` / `session/load` outcome.
#[derive(Debug, Clone, Default)]
pub struct SessionSetupOutcome {
    pub session_id: Option<String>,
    pub config_options: Vec<ConfigOption>,
    pub modes: Option<SessionModesState>,
}

/// Typed representation of ACP v1 `session/update` notifications.
#[derive(Debug, Clone)]
pub enum ParsedSessionUpdate {
    AgentMessageChunk(String),
    AgentThoughtChunk(String),
    ToolCall(Value),
    ToolCallUpdate(Value),
    Plan(Vec<PlanEntry>),
    ConfigOptionUpdate(Vec<ConfigOption>),
    CurrentModeUpdate(String),
    AvailableCommandsUpdate(Vec<AvailableCommand>),
    UsageUpdate(UsageInfo),
    SessionInfoUpdate { title: Option<String> },
    Other { kind: String, raw: Value },
}

pub fn build_initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": {},
        "clientInfo": {
            "name": "autonomics",
            "title": "Autonomics ARE",
            "version": env!("CARGO_PKG_VERSION"),
        }
    })
}

pub fn build_http_mcp_server(url: &str, bearer_token: &str) -> Value {
    json!({
        "type": "http",
        "name": "autonomics",
        "url": url,
        "headers": [
            {
                "name": "Authorization",
                "value": format!("Bearer {bearer_token}")
            }
        ]
    })
}

pub fn parse_initialize_result(value: &Value) -> Option<InitializeOutcome> {
    let protocol_version = value.get("protocolVersion").and_then(Value::as_u64)?;
    let agent_info = value.get("agentInfo").and_then(|info| {
        let name = info.get("name")?.as_str()?.to_string();
        Some(AgentInfo {
            name,
            title: info
                .get("title")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            version: info
                .get("version")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
        })
    });
    let caps_raw = value
        .get("agentCapabilities")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let session_caps = caps_raw.get("sessionCapabilities");
    let prompt_caps = caps_raw.get("promptCapabilities");
    let mcp_caps = caps_raw.get("mcpCapabilities");
    let capabilities = AgentCapabilitiesView {
        load_session: caps_raw
            .get("loadSession")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        resume_session: session_caps.and_then(|s| s.get("resume")).is_some(),
        close_session: session_caps.and_then(|s| s.get("close")).is_some(),
        fork_session: session_caps.and_then(|s| s.get("fork")).is_some(),
        prompt_image: prompt_caps
            .and_then(|p| p.get("image"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        prompt_embedded_context: prompt_caps
            .and_then(|p| p.get("embeddedContext"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        mcp_http: mcp_caps
            .and_then(|m| m.get("http"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        mcp_sse: mcp_caps
            .and_then(|m| m.get("sse"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        raw: caps_raw,
    };
    let auth_methods = value
        .get("authMethods")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(AuthMethodView {
                        id,
                        name,
                        description,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(InitializeOutcome {
        protocol_version,
        agent_info,
        capabilities,
        auth_methods,
    })
}

pub fn parse_session_setup(value: &Value) -> SessionSetupOutcome {
    let session_id = value
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned);
    let config_options = value
        .get("configOptions")
        .map(parse_config_options)
        .unwrap_or_default();
    let modes = value.get("modes").and_then(parse_modes);
    SessionSetupOutcome {
        session_id,
        config_options,
        modes,
    }
}

pub fn parse_config_options(value: &Value) -> Vec<ConfigOption> {
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let current_value = item
                .get("currentValue")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let category = item
                .get("category")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let mut choices = Vec::new();
            if let Some(opts) = item.get("options").and_then(Value::as_array) {
                for opt in opts {
                    if let Some(group_options) = opt.get("options").and_then(Value::as_array) {
                        let group_name = opt
                            .get("name")
                            .and_then(Value::as_str)
                            .or_else(|| opt.get("group").and_then(Value::as_str))
                            .map(ToOwned::to_owned);
                        for inner in group_options {
                            if let Some(choice) = parse_choice(inner, group_name.clone()) {
                                choices.push(choice);
                            }
                        }
                    } else if let Some(choice) = parse_choice(opt, None) {
                        choices.push(choice);
                    }
                }
            }
            Some(ConfigOption {
                id,
                name,
                description,
                category,
                current_value,
                options: choices,
            })
        })
        .collect()
}

fn parse_choice(item: &Value, group: Option<String>) -> Option<ConfigOptionChoice> {
    let value = item.get("value")?.as_str()?.to_string();
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&value)
        .to_string();
    let description = item
        .get("description")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    Some(ConfigOptionChoice {
        value,
        name,
        description,
        group,
    })
}

pub fn parse_modes(value: &Value) -> Option<SessionModesState> {
    let current_mode_id = value.get("currentModeId")?.as_str()?.to_string();
    let available_modes = value
        .get("availableModes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(SessionModeInfo {
                        id,
                        name,
                        description,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(SessionModesState {
        current_mode_id,
        available_modes,
    })
}

pub fn parse_session_update(update: &Value) -> ParsedSessionUpdate {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    match kind {
        "agent_message_chunk" => {
            if let Some(text) = extract_chunk_text(update) {
                ParsedSessionUpdate::AgentMessageChunk(text)
            } else {
                ParsedSessionUpdate::Other {
                    kind: kind.to_string(),
                    raw: update.clone(),
                }
            }
        }
        "agent_thought_chunk" => {
            if let Some(text) = extract_chunk_text(update) {
                ParsedSessionUpdate::AgentThoughtChunk(text)
            } else {
                ParsedSessionUpdate::Other {
                    kind: kind.to_string(),
                    raw: update.clone(),
                }
            }
        }
        "tool_call" => ParsedSessionUpdate::ToolCall(update.clone()),
        "tool_call_update" => ParsedSessionUpdate::ToolCallUpdate(update.clone()),
        "plan" => {
            let entries = update
                .get("entries")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let content = item.get("content")?.as_str()?.to_string();
                            let status = item
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("pending")
                                .to_string();
                            let priority = item
                                .get("priority")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            Some(PlanEntry {
                                content,
                                priority,
                                status,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            ParsedSessionUpdate::Plan(entries)
        }
        "config_option_update" => {
            let options = update
                .get("configOptions")
                .map(parse_config_options)
                .unwrap_or_default();
            ParsedSessionUpdate::ConfigOptionUpdate(options)
        }
        "current_mode_update" => {
            let mode = update
                .get("currentModeId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            ParsedSessionUpdate::CurrentModeUpdate(mode)
        }
        "available_commands_update" => {
            let commands = update
                .get("availableCommands")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let name = item.get("name")?.as_str()?.to_string();
                            let description = item
                                .get("description")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            let input_hint = item
                                .get("input")
                                .and_then(|input| input.get("hint"))
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned);
                            Some(AvailableCommand {
                                name,
                                description,
                                input_hint,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            ParsedSessionUpdate::AvailableCommandsUpdate(commands)
        }
        "usage_update" => {
            let cost = update.get("cost");
            ParsedSessionUpdate::UsageUpdate(UsageInfo {
                used: update.get("used").and_then(Value::as_u64),
                size: update.get("size").and_then(Value::as_u64),
                cost_amount: cost.and_then(|c| c.get("amount")).and_then(Value::as_f64),
                cost_currency: cost
                    .and_then(|c| c.get("currency"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                raw: update.clone(),
            })
        }
        "session_info_update" => ParsedSessionUpdate::SessionInfoUpdate {
            title: update
                .get("title")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        },
        other => ParsedSessionUpdate::Other {
            kind: other.to_string(),
            raw: update.clone(),
        },
    }
}

fn extract_chunk_text(update: &Value) -> Option<String> {
    let content = update.get("content")?;
    if let Some(text) = content.get("text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    if content.get("type").and_then(Value::as_str) == Some("resource_link")
        && let Some(uri) = content.get("uri").and_then(Value::as_str)
    {
        let label = content.get("name").and_then(Value::as_str).unwrap_or(uri);
        return Some(format!("[{label}]({uri})"));
    }
    None
}

pub fn parse_permission_request(
    request_id: String,
    session_id: String,
    params: &Value,
    created_at: i64,
) -> PendingPermission {
    let tool_call = params.get("toolCall");
    let tool_call_id = tool_call
        .and_then(|tc| tc.get("toolCallId"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let title = tool_call
        .and_then(|tc| tc.get("title"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("External harness requests permission")
        .to_string();
    let kind = tool_call
        .and_then(|tc| tc.get("kind"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let locations = tool_call
        .and_then(|tc| tc.get("locations"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|loc| {
                    let path = loc.get("path")?.as_str()?.to_string();
                    let line = loc.get("line").and_then(Value::as_u64);
                    Some(ToolCallLocation { path, line })
                })
                .collect()
        })
        .unwrap_or_default();
    let raw_input = tool_call.and_then(|tc| tc.get("rawInput")).cloned();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|opt| {
                    let option_id = opt.get("optionId")?.as_str()?.to_string();
                    let name = opt
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&option_id)
                        .to_string();
                    let kind = opt
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("allow_once")
                        .to_string();
                    Some(PermissionOption {
                        option_id,
                        name,
                        kind,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    PendingPermission {
        request_id,
        session_id,
        tool_call_id,
        title,
        kind,
        locations,
        raw_input,
        options,
        created_at,
    }
}

pub fn format_permission_result(decision: &PermissionDecision) -> Value {
    match decision {
        PermissionDecision::Selected { option_id } => json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id
            }
        }),
        PermissionDecision::Cancelled => json!({
            "outcome": {
                "outcome": "cancelled"
            }
        }),
    }
}

/// Evaluate whether a permission request can be auto-approved under `mode`.
/// Returns `Some(PermissionDecision::Selected { .. })` if auto-approved, or
/// `None` if it should pause for interactive human approval.
pub fn evaluate_auto_permission(
    mode: PermissionMode,
    cwd: &str,
    permission: &PendingPermission,
) -> Option<PermissionDecision> {
    let pick_allow = || {
        permission
            .options
            .iter()
            .find(|opt| opt.kind == "allow_once")
            .or_else(|| {
                permission
                    .options
                    .iter()
                    .find(|opt| opt.kind == "allow_always")
            })
            .map(|opt| PermissionDecision::Selected {
                option_id: opt.option_id.clone(),
            })
    };

    match mode {
        PermissionMode::Ask => None,
        PermissionMode::AutoAllowAll => pick_allow(),
        PermissionMode::AutoAllowWorkspace => {
            let kind = permission.kind.as_deref().unwrap_or("other");
            match kind {
                "read" | "search" | "think" => pick_allow(),
                "edit" | "move"
                    if !permission.locations.is_empty()
                        && permission
                            .locations
                            .iter()
                            .all(|loc| path_within_workspace(cwd, &loc.path)) =>
                {
                    pick_allow()
                }
                _ => None,
            }
        }
    }
}

/// Check that `target` stays inside `workspace` after lexical normalization.
pub fn path_within_workspace(workspace: &str, target: &str) -> bool {
    let ws = normalize_path(Path::new(workspace));
    let target_path = Path::new(target);
    let resolved = if target_path.is_absolute() {
        normalize_path(target_path)
    } else {
        normalize_path(&ws.join(target_path))
    };
    resolved.starts_with(&ws)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_claude_agent_acp_initialize_payload() {
        let payload = json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "promptCapabilities": {"image": true, "embeddedContext": true},
                "mcpCapabilities": {"http": true, "sse": true, "acp": true},
                "loadSession": true,
                "sessionCapabilities": {"close": {}, "fork": {}, "resume": {}}
            },
            "agentInfo": {
                "name": "@agentclientprotocol/claude-agent-acp",
                "title": "Claude Agent",
                "version": "0.115.1"
            },
            "authMethods": []
        });
        let outcome = parse_initialize_result(&payload).unwrap();
        assert_eq!(outcome.protocol_version, 1);
        assert_eq!(
            outcome.agent_info.as_ref().unwrap().title.as_deref(),
            Some("Claude Agent")
        );
        assert!(outcome.capabilities.load_session);
        assert!(outcome.capabilities.resume_session);
        assert!(outcome.capabilities.close_session);
        assert!(outcome.capabilities.mcp_http);
        assert!(outcome.capabilities.prompt_image);
    }

    #[test]
    fn parses_grouped_and_flat_config_options() {
        let raw = json!([
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "claude-sonnet",
                "options": [
                    {
                        "group": "anthropic",
                        "name": "Anthropic",
                        "options": [
                            {"value": "claude-sonnet", "name": "Claude Sonnet"},
                            {"value": "claude-opus", "name": "Claude Opus"}
                        ]
                    }
                ]
            },
            {
                "id": "mode",
                "name": "Mode",
                "category": "mode",
                "currentValue": "code",
                "options": [
                    {"value": "ask", "name": "Ask"},
                    {"value": "code", "name": "Code"}
                ]
            }
        ]);
        let parsed = parse_config_options(&raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].options.len(), 2);
        assert_eq!(parsed[0].options[0].group.as_deref(), Some("Anthropic"));
        assert_eq!(parsed[1].options[1].value, "code");
    }

    #[test]
    fn auto_allow_workspace_guards_outside_paths_and_shell_execute() {
        let opts = vec![
            PermissionOption {
                option_id: "allow-1".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            },
            PermissionOption {
                option_id: "deny-1".into(),
                name: "Reject".into(),
                kind: "reject_once".into(),
            },
        ];
        let edit_inside = PendingPermission {
            request_id: "r1".into(),
            session_id: "s1".into(),
            tool_call_id: None,
            title: "Edit analysis.py".into(),
            kind: Some("edit".into()),
            locations: vec![ToolCallLocation {
                path: "/work/project/src/analysis.py".into(),
                line: Some(12),
            }],
            raw_input: None,
            options: opts.clone(),
            created_at: 0,
        };
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &edit_inside
            ),
            Some(PermissionDecision::Selected {
                option_id: "allow-1".into()
            })
        );

        let edit_escape = PendingPermission {
            locations: vec![ToolCallLocation {
                path: "/work/project/../../etc/passwd".into(),
                line: None,
            }],
            ..edit_inside.clone()
        };
        assert!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &edit_escape
            )
            .is_none()
        );

        let exec_cmd = PendingPermission {
            kind: Some("execute".into()),
            ..edit_inside
        };
        assert!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &exec_cmd
            )
            .is_none()
        );
        assert_eq!(
            evaluate_auto_permission(PermissionMode::AutoAllowAll, "/work/project", &exec_cmd),
            Some(PermissionDecision::Selected {
                option_id: "allow-1".into()
            })
        );
    }
}
