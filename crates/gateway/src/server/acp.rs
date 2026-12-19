//! Independent ACP external harness & session REST API (`/api/v1/acp/*`).

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use serde::{Deserialize, Serialize};

use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route("/acp/presets", get(list_presets))
        .route("/acp/registry", get(list_registry))
        .route("/acp/registry/{id}/deploy", post(deploy_registry_harness))
        .route("/acp/probe", post(probe_draft))
        .route("/acp/harnesses", get(list_harnesses).post(create_harness))
        .route("/acp/harnesses/discover", post(discover_harnesses))
        .route(
            "/acp/harnesses/{id}",
            put(update_harness).delete(delete_harness),
        )
        .route("/acp/harnesses/{id}/probe", post(probe_harness))
        .route("/acp/sessions", get(list_sessions).post(create_session))
        .route("/acp/sessions/selection", post(create_selection_session))
        .route(
            "/acp/sessions/{id}",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route("/acp/sessions/{id}/start", post(start_session))
        .route("/acp/sessions/{id}/fork", post(fork_session))
        .route("/acp/sessions/{id}/handoff", post(handoff_session))
        // Prompt bodies carry base64 attachments.
        .route(
            "/acp/sessions/{id}/prompt",
            post(send_prompt).layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024)),
        )
        .route(
            "/acp/sessions/{id}/events/{seq}/images/{index}",
            get(get_prompt_image),
        )
        .route("/acp/sessions/{id}/cancel", post(cancel_turn))
        .route(
            "/acp/sessions/{id}/turns/{turn_id}/cancel",
            post(cancel_selection_turn),
        )
        .route("/acp/sessions/{id}/stop", post(stop_session))
        .route(
            "/acp/sessions/{id}/permissions/{request_id}",
            post(respond_permission),
        )
        .route("/acp/sessions/{id}/config", put(set_config_option))
        .route("/acp/sessions/{id}/mode", put(set_mode))
        .route("/acp/sessions/{id}/model", put(set_model))
        .merge(super::acp_mcp_skills::routes())
        .merge(super::acp_usage::routes())
        .merge(super::acp_versions::routes())
        .merge(super::acp_runners::routes())
        .merge(super::acp_native::routes())
        .merge(super::acp_workspaces::routes())
        .merge(super::acp_git::routes())
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RegistryQuery {
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct HarnessUpdateQuery {
    revision: Option<i64>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PromptAcceptedResponse {
    pub turn_id: String,
    pub queued: bool,
}

pub(super) fn map_err(err: acp::AcpError) -> GatewayError {
    match err {
        acp::AcpError::Mcp { code, message } => {
            let status = match code {
                acp::mcp::types::McpErrorCode::ServerGone => StatusCode::NOT_FOUND,
                acp::mcp::types::McpErrorCode::ServerNameTaken
                | acp::mcp::types::McpErrorCode::ServerStale => StatusCode::CONFLICT,
                acp::mcp::types::McpErrorCode::ServersNotYet => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_REQUEST,
            };
            GatewayError::Coded(status, code.as_str(), message)
        }
        other => {
            let status = match &other {
                acp::AcpError::InvalidConfig(_) => StatusCode::BAD_REQUEST,
                acp::AcpError::NotFound(_) => StatusCode::NOT_FOUND,
                acp::AcpError::Conflict(_) | acp::AcpError::Busy(_) => StatusCode::CONFLICT,
                acp::AcpError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
                acp::AcpError::Cancelled => StatusCode::CONFLICT,
                acp::AcpError::Process(_) | acp::AcpError::Protocol(_) => StatusCode::BAD_GATEWAY,
                acp::AcpError::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
                acp::AcpError::Mcp { .. } => unreachable!(),
            };
            GatewayError::Status(status, other.to_string())
        }
    }
}

async fn get_prompt_image(
    State(state): State<GatewayState>,
    Path((id, seq, index)): Path<(String, i64, i64)>,
) -> GatewayResult<impl axum::response::IntoResponse> {
    let (mime, bytes) = state
        .acp
        .prompt_image(&id, seq, index)
        .await
        .map_err(map_err)?
        .ok_or_else(|| {
            GatewayError::Status(StatusCode::NOT_FOUND, "Prompt image not found".into())
        })?;
    Ok((
        [
            ("content-type", mime),
            ("cache-control", "private, no-store".into()),
            ("x-content-type-options", "nosniff".into()),
        ],
        bytes,
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/presets",
    tag = "acp",
    responses((status = 200, body = Vec<acp::HarnessPreset>))
)]
pub(crate) async fn list_presets(
    State(state): State<GatewayState>,
) -> Json<Vec<acp::HarnessPreset>> {
    Json(state.acp.list_presets())
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/registry",
    tag = "acp",
    params(("refresh" = Option<bool>, Query, description = "Force bypass the 1-hour registry cache")),
    responses((status = 200, body = Vec<acp::RegistryAgentEntry>))
)]
pub(crate) async fn list_registry(
    State(state): State<GatewayState>,
    Query(query): Query<RegistryQuery>,
) -> GatewayResult<Json<Vec<acp::RegistryAgentEntry>>> {
    let entries = state
        .acp
        .list_registry(query.refresh)
        .await
        .map_err(map_err)?;
    Ok(Json(entries))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeployRegistryHarness {
    version: String,
    harness_id: Option<String>,
    revision: Option<i64>,
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/registry/{id}/deploy",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Registry entry ID")),
    request_body = DeployRegistryHarness,
    responses(
        (status = 200, body = acp::HarnessConfig),
        (status = 400, description = "Unsupported release or invalid request"),
        (status = 404, description = "Registry entry or harness not found"),
        (status = 409, description = "Configuration or selected release changed"),
        (status = 502, description = "Deployment or ACP handshake failed")
    )
)]
pub(crate) async fn deploy_registry_harness(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(input): Json<DeployRegistryHarness>,
) -> GatewayResult<Json<acp::HarnessConfig>> {
    let existing = match (input.harness_id.as_deref(), input.revision) {
        (Some(id), Some(revision)) => Some((id, revision)),
        (None, None) => None,
        _ => {
            return Err(GatewayError::Message(
                "harness_id and revision must be supplied together".into(),
            ));
        }
    };
    let config = state
        .acp
        .deploy_registry_harness(&id, &input.version, existing)
        .await
        .map_err(map_err)?;
    Ok(Json(config))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/harnesses/discover",
    tag = "acp",
    responses((status = 200, body = acp::DiscoverHarnessesResult))
)]
pub(crate) async fn discover_harnesses(
    State(state): State<GatewayState>,
) -> GatewayResult<Json<acp::DiscoverHarnessesResult>> {
    let result = state
        .acp
        .discover_and_import_harnesses()
        .await
        .map_err(map_err)?;
    Ok(Json(result))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/harnesses",
    tag = "acp",
    responses((status = 200, body = Vec<acp::HarnessConfig>))
)]
pub(crate) async fn list_harnesses(
    State(state): State<GatewayState>,
) -> GatewayResult<Json<Vec<acp::HarnessConfig>>> {
    let list = state.acp.list_harnesses().await.map_err(map_err)?;
    Ok(Json(list))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/harnesses",
    tag = "acp",
    request_body = acp::HarnessInput,
    responses((status = 201, body = acp::HarnessConfig))
)]
pub(crate) async fn create_harness(
    State(state): State<GatewayState>,
    Json(input): Json<acp::HarnessInput>,
) -> GatewayResult<(StatusCode, Json<acp::HarnessConfig>)> {
    let created = state.acp.create_harness(&input).await.map_err(map_err)?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(
    put,
    path = "/api/v1/acp/harnesses/{id}",
    tag = "acp",
    params(
        ("id" = String, Path, description = "Harness ID"),
        ("revision" = Option<i64>, Query, description = "Expected managed adapter launch revision")
    ),
    request_body = acp::HarnessInput,
    responses((status = 200, body = acp::HarnessConfig), (status = 409, description = "Launch configuration changed"))
)]
pub(crate) async fn update_harness(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(query): Query<HarnessUpdateQuery>,
    Json(input): Json<acp::HarnessInput>,
) -> GatewayResult<Json<acp::HarnessConfig>> {
    let updated = match query.revision {
        Some(revision) => {
            state
                .acp
                .update_harness_at_revision(&id, &input, revision)
                .await
        }
        None => state.acp.update_harness(&id, &input).await,
    }
    .map_err(map_err)?;
    Ok(Json(updated))
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/harnesses/{id}",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    responses((status = 204, description = "Harness deleted"))
)]
pub(crate) async fn delete_harness(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<StatusCode> {
    state.acp.delete_harness(&id).await.map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/harnesses/{id}/probe",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    responses((status = 200, body = acp::ProbeResult))
)]
pub(crate) async fn probe_harness(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<acp::ProbeResult>> {
    let result = state.acp.probe_harness_id(&id).await.map_err(map_err)?;
    Ok(Json(result))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/probe",
    tag = "acp",
    request_body = acp::HarnessInput,
    responses((status = 200, body = acp::ProbeResult))
)]
pub(crate) async fn probe_draft(
    State(state): State<GatewayState>,
    Json(input): Json<acp::HarnessInput>,
) -> GatewayResult<Json<acp::ProbeResult>> {
    let result = state
        .acp
        .probe_harness_draft(&input)
        .await
        .map_err(map_err)?;
    Ok(Json(result))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/sessions",
    tag = "acp",
    responses((status = 200, body = Vec<acp::SessionSummary>))
)]
pub(crate) async fn list_sessions(
    State(state): State<GatewayState>,
) -> GatewayResult<Json<Vec<acp::SessionSummary>>> {
    let sessions = state.acp.list_sessions().await.map_err(map_err)?;
    Ok(Json(sessions))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(crate) struct CreateAcpSessionRequest {
    #[serde(flatten)]
    session: acp::CreateSessionRequest,
    /// Optional research workflow. Citation verification requires an active managed workspace
    /// with the evidence skill enabled for the selected ACP harness.
    research_task: Option<acp::ResearchTask>,
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions",
    tag = "acp",
    request_body = CreateAcpSessionRequest,
    responses(
        (status = 201, body = acp::SessionDetail),
        (status = 400, description = "Invalid workspace, harness, or Research MCP configuration"),
        (status = 404, description = "Workspace or harness not found"),
        (status = 409, description = "Required system skill is unavailable"),
        (status = 422, description = "Invalid request fields"),
        (status = 503, description = "Required Research MCP tools are unavailable")
    )
)]
pub(crate) async fn create_session(
    State(state): State<GatewayState>,
    Json(req): Json<CreateAcpSessionRequest>,
) -> GatewayResult<(StatusCode, Json<acp::SessionDetail>)> {
    let session = match req.research_task {
        Some(acp::ResearchTask::VerifyCitations) => {
            state
                .mcp
                .preflight_citation_verification()
                .map_err(|reason| GatewayError::Status(StatusCode::SERVICE_UNAVAILABLE, reason))?;
            state
                .acp
                .create_citation_verification_session(req.session)
                .await
        }
        None => state.acp.create_session(req.session).await,
    }
    .map_err(map_err)?;
    Ok((StatusCode::CREATED, Json(session)))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/sessions/{id}",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    responses((status = 200, body = acp::SessionDetail))
)]
pub(crate) async fn get_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<acp::SessionDetail>> {
    let detail = state.acp.get_session(&id).await.map_err(map_err)?;
    Ok(Json(detail))
}

#[utoipa::path(
    patch,
    path = "/api/v1/acp/sessions/{id}",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    request_body = acp::UpdateSessionRequest,
    responses((status = 200, body = acp::SessionSummary))
)]
pub(crate) async fn update_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::UpdateSessionRequest>,
) -> GatewayResult<Json<acp::SessionSummary>> {
    let summary = state.acp.update_session(&id, req).await.map_err(map_err)?;
    Ok(Json(summary))
}

#[utoipa::path(
    delete,
    path = "/api/v1/acp/sessions/{id}",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    responses((status = 204, description = "ACP session deleted"))
)]
pub(crate) async fn delete_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<StatusCode> {
    state.acp.delete_session(&id).await.map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/start",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    responses((status = 200, body = acp::SessionDetail))
)]
pub(crate) async fn start_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<acp::SessionDetail>> {
    let detail = state.acp.start_session(&id).await.map_err(map_err)?;
    Ok(Json(detail))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/fork",
    tag = "acp",
    params(("id" = String, Path, description = "Source ACP Session ID")),
    request_body = acp::ForkSessionRequest,
    responses((status = 200, body = acp::SessionDetail))
)]
pub(crate) async fn fork_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::ForkSessionRequest>,
) -> GatewayResult<Json<acp::SessionDetail>> {
    let detail = state.acp.fork_session(&id, req).await.map_err(map_err)?;
    Ok(Json(detail))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/handoff",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    request_body = acp::HandoffRequest,
    responses((status = 200, body = acp::SessionDetail))
)]
pub(crate) async fn handoff_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::HandoffRequest>,
) -> GatewayResult<Json<acp::SessionDetail>> {
    let detail = state.acp.handoff_session(&id, req).await.map_err(map_err)?;
    Ok(Json(detail))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/prompt",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    request_body = acp::PromptRequest,
    responses((status = 202, body = PromptAcceptedResponse))
)]
pub(crate) async fn send_prompt(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::PromptRequest>,
) -> GatewayResult<(StatusCode, Json<PromptAcceptedResponse>)> {
    let result = match req.selection {
        Some(selection) => {
            // A dropped HTTP connection must not abort a turn between
            // reservation, recording the prompt and starting the harness.
            tokio::spawn(async move {
                state
                    .acp
                    .send_selection_prompt(&id, req.text, req.attachments, selection)
                    .await
            })
            .await
            .map_err(|error| {
                GatewayError::Status(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
            })?
        }
        None => {
            state
                .acp
                .send_prompt_enqueued_with(&id, req.text, req.attachments)
                .await
        }
    };
    let (turn_id, queued) = result.map_err(map_err)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(PromptAcceptedResponse { turn_id, queued }),
    ))
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateAcpSelectionSessionRequest {
    #[serde(flatten)]
    selection: acp::CreateSelectionSessionRequest,
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, serde_json::Value>,
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/selection",
    tag = "acp",
    request_body = acp::CreateSelectionSessionRequest,
    responses(
        (status = 201, body = acp::SessionDetail),
        (status = 400, description = "Research tasks require a standard ACP session")
    )
)]
pub(crate) async fn create_selection_session(
    State(state): State<GatewayState>,
    Json(req): Json<CreateAcpSelectionSessionRequest>,
) -> GatewayResult<(StatusCode, Json<acp::SessionDetail>)> {
    if req.extra.contains_key("research_task") {
        return Err(map_err(acp::AcpError::InvalidConfig(
            "Use /api/v1/acp/sessions for research tasks".into(),
        )));
    }
    let detail = state
        .acp
        .create_selection_session(req.selection)
        .await
        .map_err(map_err)?;
    Ok((StatusCode::CREATED, Json(detail)))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/turns/{turn_id}/cancel",
    tag = "acp",
    params(("id" = String, Path), ("turn_id" = String, Path)),
    responses((status = 204, description = "Cancellation signaled"), (status = 409, description = "Turn is no longer active"))
)]
pub(crate) async fn cancel_selection_turn(
    State(state): State<GatewayState>,
    Path((id, turn_id)): Path<(String, String)>,
) -> GatewayResult<StatusCode> {
    if state.acp.cancel_turn_if_current(&id, &turn_id).await {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(map_err(acp::AcpError::Conflict(
            "the requested ACP turn is no longer active".into(),
        )))
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/cancel",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    responses((status = 204, description = "Cancellation signaled"))
)]
pub(crate) async fn cancel_turn(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<StatusCode> {
    state.acp.cancel_turn(&id).await.map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/stop",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    responses((status = 200, body = acp::SessionSummary))
)]
pub(crate) async fn stop_session(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<acp::SessionSummary>> {
    let summary = state.acp.stop_session(&id).await.map_err(map_err)?;
    Ok(Json(summary))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/sessions/{id}/permissions/{request_id}",
    tag = "acp",
    params(
        ("id" = String, Path, description = "ACP Session ID"),
        ("request_id" = String, Path, description = "Permission request ID")
    ),
    request_body = acp::PermissionDecision,
    responses((status = 204, description = "Permission decision delivered"))
)]
pub(crate) async fn respond_permission(
    State(state): State<GatewayState>,
    Path((id, request_id)): Path<(String, String)>,
    Json(decision): Json<acp::PermissionDecision>,
) -> GatewayResult<StatusCode> {
    state
        .acp
        .respond_permission(&id, &request_id, decision)
        .await
        .map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    put,
    path = "/api/v1/acp/sessions/{id}/config",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    request_body = acp::SetConfigOptionRequest,
    responses((status = 200, body = Vec<acp::ConfigOption>))
)]
pub(crate) async fn set_config_option(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::SetConfigOptionRequest>,
) -> GatewayResult<Json<Vec<acp::ConfigOption>>> {
    let options = state
        .acp
        .set_config_option(&id, req.config_id, req.value)
        .await
        .map_err(map_err)?;
    Ok(Json(options))
}

#[utoipa::path(
    put,
    path = "/api/v1/acp/sessions/{id}/mode",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    request_body = acp::SetModeRequest,
    responses((status = 200, body = acp::SessionModesState))
)]
pub(crate) async fn set_mode(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::SetModeRequest>,
) -> GatewayResult<Json<acp::SessionModesState>> {
    let modes = state
        .acp
        .set_mode(&id, req.mode_id)
        .await
        .map_err(map_err)?;
    Ok(Json(modes))
}

#[utoipa::path(
    put,
    path = "/api/v1/acp/sessions/{id}/model",
    tag = "acp",
    params(("id" = String, Path, description = "ACP Session ID")),
    request_body = acp::SetModelRequest,
    responses((status = 200, body = acp::SessionModelsState))
)]
pub(crate) async fn set_model(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<acp::SetModelRequest>,
) -> GatewayResult<Json<acp::SessionModelsState>> {
    let models = state
        .acp
        .set_model(&id, req.model_id)
        .await
        .map_err(map_err)?;
    Ok(Json(models))
}
