//! Display setting handlers.

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;
use crate::proto::*;

// ── settings ─────────────────────────────────────────────────────────

/// The settings `PUT /api/v1/settings` accepts: the display toggles and
/// nothing else. Internal keys (`active_model`, `embedding_config`, …)
/// have their own endpoints and must not be overwritten through this one.
pub(crate) const WRITABLE_SETTINGS: &[&str] = &autonomics_config::DISPLAY_KEYS;

#[utoipa::path(get, path = "/api/v1/settings", tag = "settings", responses((status = 200, body = SettingsMap)))]
pub(crate) async fn get_settings(State(state): State<GatewayState>) -> Json<SettingsMap> {
    let display: crate::proto::DisplaySettings = state.models.display_settings().await.into();
    let flag = |on: bool| if on { "1" } else { "0" }.to_string();
    let settings = HashMap::from([
        (
            "collapse_thinking".to_string(),
            flag(display.collapse_thinking),
        ),
        (
            "collapse_tool_calls".to_string(),
            flag(display.collapse_tool_calls),
        ),
        (
            "collapse_tool_results".to_string(),
            flag(display.collapse_tool_results),
        ),
        (
            "hide_tool_results".to_string(),
            flag(display.hide_tool_results),
        ),
        ("chat_only".to_string(), flag(display.chat_only)),
    ]);
    Json(SettingsMap { settings })
}

#[utoipa::path(put, path = "/api/v1/settings", tag = "settings", request_body = PutSettingRequest, responses((status = 204, description = "Setting saved"), (status = 400, description = "Unknown setting key or value"), (status = 500, description = "Setting save failed")))]
pub(crate) async fn put_setting(
    State(state): State<GatewayState>,
    Json(req): Json<PutSettingRequest>,
) -> GatewayResult<StatusCode> {
    if !WRITABLE_SETTINGS.contains(&req.key.as_str()) {
        return Err(GatewayError::Status(
            StatusCode::BAD_REQUEST,
            format!(
                "`{}` is not a display setting; editable settings are: {}",
                req.key,
                WRITABLE_SETTINGS.join(", ")
            ),
        ));
    }
    if !matches!(req.value.as_str(), "0" | "1") {
        return Err(GatewayError::Status(
            StatusCode::BAD_REQUEST,
            format!("`{}` must be \"0\" or \"1\"", req.key),
        ));
    }
    state
        .models
        .put_setting(&req.key, &req.value)
        .await
        .map_err(|e| GatewayError::Status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}
