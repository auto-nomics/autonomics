use std::sync::Arc;

use agentik_core::tools::ToolFunction;
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use serde_json::json;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ControlAction {
    CancelTurn,
    Stop,
    SetModel,
    SetMode,
    SetConfigOption,
}

#[tool(
    name = "acp_control_session",
    description = "Control an external ACP session's lifecycle or runtime configuration: \
                   `cancel_turn` interrupts the active turn without stopping the harness, \
                   `stop` shuts down the external child process cleanly while keeping history, \
                   and `set_model` / `set_mode` / `set_config_option` adjust live session \
                   options advertised by `acp_get_session`. Permission approval is reserved \
                   for the human user and is not controllable via this tool."
)]
pub(super) struct AcpControlSessionInput {
    /// Target ACP session ID.
    session_id: String,
    /// Action to perform: cancel_turn, stop, set_model, set_mode, or set_config_option.
    action: ControlAction,
    /// Model ID when `action == "set_model"`.
    #[serde(default)]
    model_id: Option<String>,
    /// Mode ID when `action == "set_mode"`.
    #[serde(default)]
    mode_id: Option<String>,
    /// Config option ID when `action == "set_config_option"`.
    #[serde(default)]
    config_id: Option<String>,
    /// Config option value when `action == "set_config_option"`.
    #[serde(default)]
    value: Option<String>,
}

pub(super) struct AcpControlSessionTool {
    pub(super) acp: Arc<acp::AcpManager>,
}

#[async_trait]
impl ToolFunction for AcpControlSessionTool {
    type Input = AcpControlSessionInput;

    async fn run(
        &self,
        input: AcpControlSessionInput,
    ) -> Result<ToolResult, agentik_core::tools::ToolError> {
        let session_id = input.session_id.trim();
        if session_id.is_empty() {
            return Ok(ToolResult::error("`session_id` must not be empty."));
        }

        match input.action {
            ControlAction::CancelTurn => match self.acp.cancel_turn(session_id).await {
                Ok(()) => Ok(ToolResult::success_json(json!({
                    "session_id": session_id,
                    "action": "cancel_turn",
                    "ok": true,
                }))),
                Err(err) => Ok(ToolResult::error(format!(
                    "Failed to cancel ACP turn on `{session_id}`: {err}"
                ))),
            },
            ControlAction::Stop => match self.acp.stop_session(session_id).await {
                Ok(summary) => Ok(ToolResult::success_json(json!({
                    "session_id": session_id,
                    "action": "stop",
                    "summary": summary,
                }))),
                Err(err) => Ok(ToolResult::error(format!(
                    "Failed to stop ACP session `{session_id}`: {err}"
                ))),
            },
            ControlAction::SetModel => {
                let Some(model_id) = input
                    .model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ToolResult::error(
                        "`model_id` is required when `action` is `set_model`.",
                    ));
                };
                match self.acp.set_model(session_id, model_id.to_string()).await {
                    Ok(models) => Ok(ToolResult::success_json(json!({
                        "session_id": session_id,
                        "action": "set_model",
                        "models": models,
                    }))),
                    Err(err) => Ok(ToolResult::error(format!(
                        "Failed to set model on `{session_id}`: {err}"
                    ))),
                }
            }
            ControlAction::SetMode => {
                let Some(mode_id) = input
                    .mode_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ToolResult::error(
                        "`mode_id` is required when `action` is `set_mode`.",
                    ));
                };
                match self.acp.set_mode(session_id, mode_id.to_string()).await {
                    Ok(modes) => Ok(ToolResult::success_json(json!({
                        "session_id": session_id,
                        "action": "set_mode",
                        "modes": modes,
                    }))),
                    Err(err) => Ok(ToolResult::error(format!(
                        "Failed to set mode on `{session_id}`: {err}"
                    ))),
                }
            }
            ControlAction::SetConfigOption => {
                let Some(config_id) = input
                    .config_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ToolResult::error(
                        "`config_id` is required when `action` is `set_config_option`.",
                    ));
                };
                let Some(value) = input
                    .value
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ToolResult::error(
                        "`value` is required when `action` is `set_config_option`.",
                    ));
                };
                match self
                    .acp
                    .set_config_option(session_id, config_id.to_string(), value.to_string())
                    .await
                {
                    Ok(config_options) => Ok(ToolResult::success_json(json!({
                        "session_id": session_id,
                        "action": "set_config_option",
                        "config_options": config_options,
                    }))),
                    Err(err) => Ok(ToolResult::error(format!(
                        "Failed to set config option on `{session_id}`: {err}"
                    ))),
                }
            }
        }
    }
}
