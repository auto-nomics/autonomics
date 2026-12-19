//! API for package runtimes used by ACP harness deployments.

use acp::adapter_version::AdapterRunner;
use acp::runners::{RunnerOffer, RunnerStatus};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use utoipa::ToSchema;

use super::acp::map_err;
use super::error::GatewayResult;
use super::state::GatewayState;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InstallRunner {
    revision: u64,
    version: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestoreRunner {
    revision: u64,
}

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route("/acp/runners", get(list_runners))
        .route("/acp/runners/{runner}/check", post(check_runner))
        .route("/acp/runners/{runner}/install", post(install_runner))
        .route("/acp/runners/{runner}/restore", post(restore_runner))
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/runners",
    tag = "acp",
    responses((status = 200, body = Vec<RunnerStatus>))
)]
pub(crate) async fn list_runners(State(state): State<GatewayState>) -> Json<Vec<RunnerStatus>> {
    Json(state.acp.runners().list())
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/runners/{runner}/check",
    tag = "acp",
    params(("runner" = AdapterRunner, Path, description = "Package runner")),
    responses(
        (status = 200, body = RunnerOffer),
        (status = 400, description = "Unsupported host or runner"),
        (status = 502, description = "Upstream release lookup failed")
    )
)]
pub(crate) async fn check_runner(
    State(state): State<GatewayState>,
    Path(runner): Path<AdapterRunner>,
) -> GatewayResult<Json<RunnerOffer>> {
    Ok(Json(
        state.acp.runners().check(runner).await.map_err(map_err)?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/runners/{runner}/install",
    tag = "acp",
    params(("runner" = AdapterRunner, Path, description = "Package runner")),
    request_body = InstallRunner,
    responses(
        (status = 200, body = RunnerStatus),
        (status = 409, description = "Runner revision or offered release changed"),
        (status = 502, description = "Install or runtime verification failed")
    )
)]
pub(crate) async fn install_runner(
    State(state): State<GatewayState>,
    Path(runner): Path<AdapterRunner>,
    Json(input): Json<InstallRunner>,
) -> GatewayResult<Json<RunnerStatus>> {
    let installed = state
        .acp
        .runners()
        .install(runner, input.revision, &input.version)
        .await
        .map_err(map_err)?;
    Ok(Json(installed))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/runners/{runner}/restore",
    tag = "acp",
    params(("runner" = AdapterRunner, Path, description = "Package runner")),
    request_body = RestoreRunner,
    responses(
        (status = 200, body = RunnerStatus),
        (status = 409, description = "Runner revision changed or there is no previous managed release")
    )
)]
pub(crate) async fn restore_runner(
    State(state): State<GatewayState>,
    Path(runner): Path<AdapterRunner>,
    Json(input): Json<RestoreRunner>,
) -> GatewayResult<Json<RunnerStatus>> {
    let restored = state
        .acp
        .runners()
        .restore(runner, input.revision)
        .await
        .map_err(map_err)?;
    Ok(Json(restored))
}
