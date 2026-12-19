//! Pure ACP v1 JSON-RPC 2.0 wire parsing and serialization helpers.

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::error::AcpError;
use crate::mcp::types::McpServerSpec;
use crate::presets::permission_wire_map_for;
use crate::types::{
    AgentCapabilitiesView, AgentInfo, AuthMethodView, ConfigOption, ConfigOptionChoice,
    PendingPermission, PermissionDecision, PermissionMode, PermissionOption, PlanEntry,
    SessionModeInfo, SessionModelInfo, SessionModelsState, SessionModesState, ToolCallLocation,
    UsageInfo,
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
    pub models: Option<SessionModelsState>,
}

/// Wire write required to keep a harness's server-enforced permission selector
/// aligned with Autonomics's [`PermissionMode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionWireWrite {
    ConfigOption { config_id: String, value: String },
    Mode { mode_id: String },
}

/// Parsed ACP `compaction_update` notification (or dialect-translated marker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionUpdate {
    pub compaction_id: Option<String>,
    /// Normalized status: `"in_progress"`, `"completed"`, `"cancelled"`, or `"failed"`.
    pub status: String,
    pub error: Option<String>,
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
    /// `availableCommands` as the harness wrote them. ACP flattens commands
    /// and skills into one list and each harness marks skills its own way
    /// (`_meta`, a `skill:` name prefix, an input hint), so the raw items are
    /// kept for [`crate::dialect`] to classify with the harness known.
    AvailableCommandsUpdate(Vec<Value>),
    UsageUpdate(UsageInfo),
    PromptSuggestionsUpdate(Option<String>),
    CompactionUpdate(CompactionUpdate),
    CompactionSummaryChunk(String),
    SessionInfoUpdate {
        title: Option<String>,
        meta: Option<Value>,
    },
    Other {
        kind: String,
        raw: Value,
    },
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

pub fn build_interactive_initialize_params() -> Value {
    let mut params = build_initialize_params();
    params["clientCapabilities"] = json!({
        "elicitation": { "form": {} },
        "subagents": {},
        "_meta": { "opencode/child-session-updates": true },
        "session": { "promptSuggestions": {} },
    });
    params
}

/// Select the first text-only draft from either the ACP update or its legacy metadata form.
pub fn parse_prompt_suggestions(suggestions: &Value) -> Option<String> {
    suggestions.as_array()?.iter().find_map(|suggestion| {
        let text = if let Some(blocks) = suggestion.get("prompt").and_then(Value::as_array) {
            blocks
                .iter()
                .map(|block| {
                    if block["type"] == "text" {
                        block["text"].as_str()
                    } else {
                        None
                    }
                })
                .collect::<Option<Vec<_>>>()?
                .join("\n")
        } else {
            suggestion.get("text")?.as_str()?.to_owned()
        };
        let text = text.trim();
        if text.is_empty()
            || text.encode_utf16().count() > 1000
            || (text.starts_with(['{', '[']) && serde_json::from_str::<Value>(text).is_ok())
        {
            return None;
        }
        Some(text.to_owned())
    })
}

pub(crate) fn session_prompt_suggestion(update: &Value) -> Option<Option<String>> {
    let suggestions = match update["sessionUpdate"].as_str()? {
        "prompt_suggestions_update" => &update["suggestions"],
        "session_info_update" => update.pointer("/_meta/promptSuggestions/suggestions")?,
        _ => return None,
    };
    Some(parse_prompt_suggestions(suggestions))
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

/// Filter and serialize MCP server specs according to `agentCapabilities.mcpCapabilities`
/// (Orca `filterMcpServersForCapabilities`).
///
/// Stdio servers are always passed through. HTTP and SSE servers are allowed
/// whenever `mcpCapabilities` was omitted (e.g. Hermes, Droid) or the matching
/// transport flag is explicitly `true`; only an explicit `false` suppresses them.
pub fn filter_mcp_servers_for_capabilities(
    servers: &[McpServerSpec],
    caps: &AgentCapabilitiesView,
) -> Vec<Value> {
    servers
        .iter()
        .filter(|server| match server {
            McpServerSpec::Stdio { .. } => true,
            McpServerSpec::Url { transport, .. } => {
                if !caps.mcp_capabilities_declared {
                    true
                } else if transport.eq_ignore_ascii_case("sse") {
                    caps.mcp_sse
                } else {
                    caps.mcp_http
                }
            }
        })
        .filter_map(|server| serde_json::to_value(server).ok())
        .collect()
}

/// Whether an ACP RPC failure looks like an authentication-required error
/// (JSON-RPC `-32000` or explicit auth error wording).
pub fn is_auth_required_error(err: &AcpError) -> bool {
    let AcpError::Protocol(msg) = err else {
        return false;
    };
    let lower = msg.to_lowercase();
    lower.contains("code -32000")
        || lower.contains("authentication required")
        || lower.contains("auth required")
        || lower.contains("not authenticated")
        || lower.contains("unauthenticated")
}

pub fn parse_initialize_result(value: &Value) -> Option<InitializeOutcome> {
    let protocol_version = value
        .get("protocolVersion")
        .or_else(|| value.get("protocol_version"))
        .and_then(Value::as_u64)?;
    let agent_info = value
        .get("agentInfo")
        .or_else(|| value.get("agent_info"))
        .and_then(|info| {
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
        .or_else(|| value.get("agent_capabilities"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let session_caps = caps_raw
        .get("sessionCapabilities")
        .or_else(|| caps_raw.get("session_capabilities"));
    let prompt_caps = caps_raw
        .get("promptCapabilities")
        .or_else(|| caps_raw.get("prompt_capabilities"));
    let mcp_caps = caps_raw
        .get("mcpCapabilities")
        .or_else(|| caps_raw.get("mcp_capabilities"));
    let capabilities = AgentCapabilitiesView {
        load_session: caps_raw
            .get("loadSession")
            .or_else(|| caps_raw.get("load_session"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || session_caps.and_then(|s| s.get("load")).is_some(),
        resume_session: session_caps.and_then(|s| s.get("resume")).is_some(),
        close_session: session_caps.and_then(|s| s.get("close")).is_some(),
        fork_session: session_caps.and_then(|s| s.get("fork")).is_some(),
        additional_directories: session_caps
            .and_then(|s| {
                s.get("additionalDirectories")
                    .or_else(|| s.get("additional_directories"))
            })
            .is_some(),
        prompt_image: prompt_caps
            .and_then(|p| p.get("image"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        prompt_embedded_context: prompt_caps
            .and_then(|p| {
                p.get("embeddedContext")
                    .or_else(|| p.get("embedded_context"))
            })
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
        mcp_capabilities_declared: mcp_caps.is_some(),
        antigravity_system_prompt_append: caps_raw
            .get("_meta")
            .and_then(|meta| meta.get("antigravity"))
            .and_then(|agy| agy.get("systemPrompt"))
            .and_then(|prompt| prompt.get("append"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        raw: caps_raw,
    };
    let auth_methods = value
        .get("authMethods")
        .or_else(|| value.get("auth_methods"))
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
        .or_else(|| value.get("session_id"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned);
    let config_options = value
        .get("configOptions")
        .or_else(|| value.get("config_options"))
        .map(parse_config_options)
        .unwrap_or_default();
    let modes = value.get("modes").and_then(parse_modes);
    let models = value.get("models").and_then(parse_models);
    SessionSetupOutcome {
        session_id,
        config_options,
        modes,
        models,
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
                .or_else(|| item.get("current_value"))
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
    let current_mode_id = value
        .get("currentModeId")
        .or_else(|| value.get("current_mode_id"))?
        .as_str()?
        .to_string();
    let available_modes = value
        .get("availableModes")
        .or_else(|| value.get("available_modes"))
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

pub fn parse_models(value: &Value) -> Option<SessionModelsState> {
    let current_model_id = value
        .get("currentModelId")
        .or_else(|| value.get("current_model_id"))?
        .as_str()?
        .to_string();
    let available_models = value
        .get("availableModels")
        .or_else(|| value.get("available_models"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let model_id = item
                        .get("modelId")
                        .or_else(|| item.get("model_id"))
                        .or_else(|| item.get("id"))?
                        .as_str()?
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&model_id)
                        .to_string();
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(SessionModelInfo {
                        model_id,
                        name,
                        description,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(SessionModelsState {
        current_model_id,
        available_models,
    })
}

/// Resolve whether the harness advertises a wire-level config option or mode
/// corresponding to Autonomics's `permission_mode` for `preset`.
pub fn resolve_permission_wire_write(
    preset: Option<&str>,
    mode: PermissionMode,
    config_options: &[ConfigOption],
    modes: Option<&SessionModesState>,
) -> Option<PermissionWireWrite> {
    let map = permission_wire_map_for(preset)?;
    let target = map.value_for(mode);

    // 1. Prefer ACP v1 `configOptions` matching explicit config_id or category.
    let candidate = config_options.iter().find(|opt| {
        if let Some(cid) = map.config_id
            && opt.id == cid
        {
            return true;
        }
        opt.category.as_deref() == Some(map.category) || opt.id == map.category
    });
    if let Some(opt) = candidate
        && opt.options.iter().any(|choice| choice.value == target)
    {
        if opt.current_value == target {
            return None;
        }
        return Some(PermissionWireWrite::ConfigOption {
            config_id: opt.id.clone(),
            value: target.to_string(),
        });
    }

    // 2. Fall back to legacy `modes` if the harness uses `mode` category.
    if map.category == "mode"
        && let Some(modes_state) = modes
        && modes_state.available_modes.iter().any(|m| m.id == target)
    {
        if modes_state.current_mode_id == target {
            return None;
        }
        return Some(PermissionWireWrite::Mode {
            mode_id: target.to_string(),
        });
    }

    None
}

pub fn parse_session_update(update: &Value) -> ParsedSessionUpdate {
    let kind = update
        .get("sessionUpdate")
        .or_else(|| update.get("session_update"))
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
                .or_else(|| update.get("config_options"))
                .map(parse_config_options)
                .unwrap_or_default();
            ParsedSessionUpdate::ConfigOptionUpdate(options)
        }
        "current_mode_update" => {
            let mode = update
                .get("currentModeId")
                .or_else(|| update.get("current_mode_id"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            ParsedSessionUpdate::CurrentModeUpdate(mode)
        }
        "prompt_suggestions_update" => ParsedSessionUpdate::PromptSuggestionsUpdate(
            parse_prompt_suggestions(&update["suggestions"]),
        ),
        "available_commands_update" => {
            let commands = update
                .get("availableCommands")
                .or_else(|| update.get("available_commands"))
                .and_then(Value::as_array)
                .cloned()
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
        "compaction_update" => {
            let status_raw = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("in_progress");
            let status = match status_raw.to_ascii_lowercase().as_str() {
                "started" | "running" | "in_progress" => "in_progress",
                "completed" | "done" | "finished" => "completed",
                "cancelled" | "canceled" | "aborted" => "cancelled",
                "failed" | "error" => "failed",
                other => other,
            }
            .to_string();
            let compaction_id = update
                .get("compactionId")
                .or_else(|| update.get("compaction_id"))
                .or_else(|| update.get("id"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let error = update
                .get("error")
                .and_then(|err| {
                    err.as_str()
                        .or_else(|| err.get("message").and_then(Value::as_str))
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            ParsedSessionUpdate::CompactionUpdate(CompactionUpdate {
                compaction_id,
                status,
                error,
            })
        }
        "compaction_summary_chunk" => {
            let text = extract_chunk_text(update).or_else(|| {
                update
                    .get("text")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            });
            if let Some(text) = text {
                ParsedSessionUpdate::CompactionSummaryChunk(text)
            } else {
                ParsedSessionUpdate::Other {
                    kind: kind.to_string(),
                    raw: update.clone(),
                }
            }
        }
        "session_info_update" => ParsedSessionUpdate::SessionInfoUpdate {
            title: update
                .get("title")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            meta: update.get("_meta").cloned(),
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
    let tool_call = params.get("toolCall").or_else(|| params.get("tool_call"));
    let tool_call_id = tool_call
        .and_then(|tc| tc.get("toolCallId").or_else(|| tc.get("tool_call_id")))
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
    let raw_input = tool_call
        .and_then(|tc| tc.get("rawInput").or_else(|| tc.get("raw_input")))
        .cloned();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|opt| {
                    let option_id = opt
                        .get("optionId")
                        .or_else(|| opt.get("option_id"))?
                        .as_str()?
                        .to_string();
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
        question: None,
        question_source: None,
        request_id,
        session_id,
        turn_id: None,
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
        PermissionDecision::Answered { .. } | PermissionDecision::Cancelled => json!({
            "outcome": {
                "outcome": "cancelled"
            }
        }),
    }
}

/// Evaluate whether a permission request can be auto-approved under `mode`.
///
/// `additional_dirs` are the directories a session may change alongside its
/// working directory; `read_only_dirs` the ones it may only read, such as a
/// managed workspace's `inputs/` or a read-only mount.
///
/// Every location is checked as the path it leads to, with symlinks
/// followed. A request that would change something under a read-only
/// directory is never auto-approved, whatever the mode: it returns `None`
/// and waits for a person.
pub fn evaluate_auto_permission(
    mode: PermissionMode,
    cwd: &str,
    additional_dirs: &[String],
    read_only_dirs: &[String],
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
    let touches_read_only = permission
        .locations
        .iter()
        .any(|loc| path_within_any(read_only_dirs, cwd, &loc.path));

    match mode {
        PermissionMode::Ask => None,
        PermissionMode::AutoAllowAll => {
            if touches_read_only {
                None
            } else {
                pick_allow()
            }
        }
        PermissionMode::AutoAllowWorkspace => {
            let kind = permission.kind.as_deref().unwrap_or("other");
            match kind {
                "read" | "search" | "think" => pick_allow(),
                "edit" | "move"
                    if !permission.locations.is_empty()
                        && !touches_read_only
                        && permission.locations.iter().all(|loc| {
                            path_within_workspace(cwd, &loc.path)
                                || path_within_any(additional_dirs, cwd, &loc.path)
                        }) =>
                {
                    pick_allow()
                }
                _ => None,
            }
        }
    }
}

/// Whether `target`, taken from a request made in `cwd`, lies inside one of
/// `roots`.
fn path_within_any(roots: &[String], cwd: &str, target: &str) -> bool {
    let absolute = target_relative_to(cwd, target);
    roots
        .iter()
        .any(|root| path_within_workspace(root, &absolute))
}

/// `target` as an absolute path: a relative one is taken from `base`, the
/// directory the request was made in.
fn target_relative_to(cwd: &str, target: &str) -> String {
    let path = Path::new(target);
    if path.is_absolute() {
        target.to_owned()
    } else {
        normalize_path(&Path::new(cwd).join(path))
            .display()
            .to_string()
    }
}

/// Check that `target`, as a request made in `workspace` names it, stays
/// inside `workspace` once `..` is folded and symlinks are followed.
pub fn path_within_workspace(workspace: &str, target: &str) -> bool {
    let ws = resolve_symlinks(&normalize_path(Path::new(workspace)));
    let resolved = normalize_path(Path::new(&target_relative_to(workspace, target)));
    resolve_symlinks(&resolved).starts_with(&ws)
}

/// Fold `.` and `..` out of `path` lexically, without touching the filesystem.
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

/// `path` once symlinks are followed. The part of it nearest the root that
/// exists is canonicalized; a dangling link is followed by reading its
/// target, so a link into a protected directory is still seen to lead there.
fn resolve_symlinks(path: &Path) -> PathBuf {
    let mut followed = path.to_path_buf();
    for _ in 0..40 {
        if std::fs::canonicalize(&followed).is_ok() || !followed.is_symlink() {
            break;
        }
        match (std::fs::read_link(&followed), followed.parent()) {
            (Ok(target), Some(parent)) => {
                followed = if target.is_absolute() {
                    target
                } else {
                    parent.join(target)
                }
            }
            _ => break,
        }
    }
    let mut existing = followed.as_path();
    let mut tail = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                existing = parent;
            }
            _ => break,
        }
    }
    let mut resolved = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    for name in tail.into_iter().rev() {
        resolved.push(name);
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_suggestion_selects_text_and_empty_list_clears() {
        assert_eq!(
            parse_prompt_suggestions(&json!([
                { "text": " {\"suggestion\":null} " },
                { "prompt": [{ "type": "image", "data": "base64" }] },
                { "prompt": [{ "type": "text", "text": " Run tests " }] },
            ])),
            Some("Run tests".into()),
        );
        assert_eq!(
            parse_prompt_suggestions(&json!([{ "text": "Review changes" }])),
            Some("Review changes".into())
        );
        assert_eq!(parse_prompt_suggestions(&json!([])), None);
    }

    #[test]
    fn parses_real_claude_and_antigravity_initialize_payloads() {
        let agy_payload = json!({
            "protocolVersion": 1,
            "agentCapabilities": {
                "load_session": true,
                "promptCapabilities": {"image": true, "embeddedContext": true},
                "session_capabilities": {"resume": {}, "close": {}, "additionalDirectories": {}, "fork": {}},
                "mcp_capabilities": {"http": true}
            },
            "agentInfo": {
                "name": "Antigravity ACP Server",
                "version": "1.5.30"
            },
            "authMethods": [
                {"id": "oauth-personal", "name": "Continue with Google"},
                {"id": "gemini-api-key", "name": "Gemini API key"}
            ]
        });
        let outcome = parse_initialize_result(&agy_payload).unwrap();
        assert_eq!(outcome.protocol_version, 1);
        assert!(outcome.capabilities.load_session);
        assert!(outcome.capabilities.resume_session);
        assert!(outcome.capabilities.additional_directories);
        assert!(outcome.capabilities.mcp_http);
        assert_eq!(outcome.auth_methods.len(), 2);
        assert_eq!(outcome.auth_methods[0].id, "oauth-personal");
    }

    #[test]
    fn parses_legacy_models_and_grouped_config_options() {
        let setup = parse_session_setup(&json!({
            "sessionId": "s-1",
            "models": {
                "currentModelId": "grok-4",
                "availableModels": [
                    {"modelId": "grok-4", "name": "Grok 4"},
                    {"modelId": "grok-4-mini", "name": "Grok 4 Mini"}
                ]
            },
            "configOptions": [
                {
                    "id": "allow_all",
                    "name": "Permissions",
                    "category": "permissions",
                    "currentValue": "off",
                    "options": [
                        {"value": "off", "name": "Manual"},
                        {"value": "auto", "name": "Assisted"},
                        {"value": "on", "name": "Allow all"}
                    ]
                }
            ]
        }));
        let models = setup.models.unwrap();
        assert_eq!(models.current_model_id, "grok-4");
        assert_eq!(models.available_models.len(), 2);

        let write = resolve_permission_wire_write(
            Some("copilot"),
            PermissionMode::AutoAllowAll,
            &setup.config_options,
            None,
        );
        assert_eq!(
            write,
            Some(PermissionWireWrite::ConfigOption {
                config_id: "allow_all".into(),
                value: "on".into()
            })
        );
    }

    #[test]
    fn auto_allow_workspace_guards_outside_paths_and_allows_additional_dirs() {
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
            turn_id: None,
            question: None,
            question_source: None,
            request_id: "r1".into(),
            session_id: "s1".into(),
            tool_call_id: None,
            title: "Edit analysis.py".into(),
            kind: Some("edit".into()),
            locations: vec![ToolCallLocation {
                path: "/extra/data/analysis.py".into(),
                line: Some(12),
            }],
            raw_input: None,
            options: opts.clone(),
            created_at: 0,
        };
        assert!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &[],
                &[],
                &edit_inside
            )
            .is_none()
        );
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &["/extra/data".into()],
                &[],
                &edit_inside
            ),
            Some(PermissionDecision::Selected {
                option_id: "allow-1".into()
            })
        );
    }

    #[test]
    fn read_only_roots_are_never_auto_approved_even_under_allow_all() {
        let opts = vec![PermissionOption {
            option_id: "allow-1".into(),
            name: "Allow once".into(),
            kind: "allow_once".into(),
        }];
        let edit = |paths: &[&str]| PendingPermission {
            turn_id: None,
            question: None,
            question_source: None,
            request_id: "r".into(),
            session_id: "s".into(),
            tool_call_id: None,
            title: "Edit".into(),
            kind: Some("edit".into()),
            locations: paths
                .iter()
                .map(|path| ToolCallLocation {
                    path: (*path).into(),
                    line: None,
                })
                .collect(),
            raw_input: None,
            options: opts.clone(),
            created_at: 0,
        };
        let extra = ["/extra/data".into()];
        let read_only = ["/extra/readonly".into()];
        let allowed = || {
            Some(PermissionDecision::Selected {
                option_id: "allow-1".into(),
            })
        };

        // A read-only mount is refused before the writable directories are
        // consulted, even when the same directory is listed as writable.
        for dirs in [&read_only[..], &extra[..]] {
            assert_eq!(
                evaluate_auto_permission(
                    PermissionMode::AutoAllowWorkspace,
                    "/work/project",
                    dirs,
                    &read_only,
                    &edit(&["/extra/readonly/raw.tsv", "notes.md"])
                ),
                None
            );
            assert_eq!(
                evaluate_auto_permission(
                    PermissionMode::AutoAllowAll,
                    "/work/project",
                    dirs,
                    &read_only,
                    &edit(&["/extra/readonly/raw.tsv"])
                ),
                None
            );
        }
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &extra,
                &read_only,
                &edit(&[
                    "/work/project/notes.md",
                    "scripts/run.sh",
                    "/extra/data/x.tsv"
                ])
            ),
            allowed()
        );
        // A sibling inside the working directory whose name merely starts
        // like a read-only root is not in it.
        let own_read_only = ["/work/project/inputs".to_owned()];
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &[],
                &own_read_only,
                &edit(&["/work/project/inputs-2/x.tsv", "inputs/x.tsv"])
            ),
            None
        );
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &[],
                &own_read_only,
                &edit(&["/work/project/inputs-2/x.tsv"])
            ),
            allowed()
        );
        // Reads are not edits.
        let mut read = edit(&["/extra/readonly/raw.tsv"]);
        read.kind = Some("read".into());
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                "/work/project",
                &[],
                &read_only,
                &read
            ),
            allowed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_a_read_only_directory_is_caught_by_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("inputs")).unwrap();
        let raw = dir.path().join("raw");
        std::fs::create_dir_all(&raw).unwrap();
        std::fs::write(raw.join("raw.tsv"), "x\n").unwrap();
        std::os::unix::fs::symlink(&raw, project.join("inputs/raw")).unwrap();
        // A link whose target does not exist yet still leads into the area.
        std::os::unix::fs::symlink("../raw/later.tsv", project.join("later.tsv")).unwrap();
        let project = project.canonicalize().unwrap().display().to_string();
        let raw = raw.canonicalize().unwrap().display().to_string();
        let edit = |path: &str| PendingPermission {
            turn_id: None,
            question: None,
            question_source: None,
            request_id: "r".into(),
            session_id: "s".into(),
            tool_call_id: None,
            title: "Edit".into(),
            kind: Some("edit".into()),
            locations: vec![ToolCallLocation {
                path: path.into(),
                line: None,
            }],
            raw_input: None,
            options: vec![PermissionOption {
                option_id: "allow-1".into(),
                name: "Allow once".into(),
                kind: "allow_once".into(),
            }],
            created_at: 0,
        };
        let allowed = || {
            Some(PermissionDecision::Selected {
                option_id: "allow-1".into(),
            })
        };
        for path in [
            format!("{project}/inputs/raw/raw.tsv"),
            "inputs/raw/raw.tsv".to_owned(),
            format!("{project}/later.tsv"),
        ] {
            assert_eq!(
                evaluate_auto_permission(
                    PermissionMode::AutoAllowWorkspace,
                    &project,
                    &[],
                    std::slice::from_ref(&raw),
                    &edit(&path)
                ),
                None,
                "{path}"
            );
        }
        assert_eq!(
            evaluate_auto_permission(
                PermissionMode::AutoAllowWorkspace,
                &project,
                &[],
                std::slice::from_ref(&raw),
                &edit("outputs/result.tsv")
            ),
            allowed()
        );
    }

    #[test]
    fn parses_compaction_updates_and_summary_chunks() {
        let started = parse_session_update(&json!({
            "sessionUpdate": "compaction_update",
            "compactionId": "cmp-1",
            "status": "in_progress"
        }));
        match started {
            ParsedSessionUpdate::CompactionUpdate(upd) => {
                assert_eq!(upd.compaction_id.as_deref(), Some("cmp-1"));
                assert_eq!(upd.status, "in_progress");
                assert!(upd.error.is_none());
            }
            other => panic!("expected CompactionUpdate, got {other:?}"),
        }

        let failed = parse_session_update(&json!({
            "sessionUpdate": "compaction_update",
            "compactionId": "cmp-1",
            "status": "failed",
            "error": { "message": "context too small" }
        }));
        match failed {
            ParsedSessionUpdate::CompactionUpdate(upd) => {
                assert_eq!(upd.status, "failed");
                assert_eq!(upd.error.as_deref(), Some("context too small"));
            }
            other => panic!("expected failed CompactionUpdate, got {other:?}"),
        }

        let chunk = parse_session_update(&json!({
            "sessionUpdate": "compaction_summary_chunk",
            "content": { "type": "text", "text": "Summary part 1" }
        }));
        match chunk {
            ParsedSessionUpdate::CompactionSummaryChunk(text) => {
                assert_eq!(text, "Summary part 1");
            }
            other => panic!("expected CompactionSummaryChunk, got {other:?}"),
        }
    }
}
