//! Check and deploy verified vendor-native ACP releases.

use acp::HarnessConfig;
use acp::vendor_native::NativeCliOffer;
use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use utoipa::ToSchema;

use super::acp::map_err;
use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckNativeCli {
    harness_id: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeployNativeCli {
    version: String,
    digest: String,
    harness_id: Option<String>,
    revision: Option<i64>,
}

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route("/acp/native/{id}/check", post(check_native))
        .route("/acp/native/{id}/deploy", post(deploy_native))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/native/{id}/check",
    tag = "acp",
    params(("id" = String, Path, description = "Built-in preset or ACP Registry ID")),
    request_body = CheckNativeCli,
    responses(
        (status = 200, body = NativeCliOffer),
        (status = 404, description = "No matching native release or configured harness"),
        (status = 502, description = "Vendor release metadata or checksum unavailable")
    )
)]
pub(crate) async fn check_native(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(input): Json<CheckNativeCli>,
) -> GatewayResult<Json<NativeCliOffer>> {
    let result = state
        .acp
        .check_native_cli(&id, input.harness_id.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(result))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/native/{id}/deploy",
    tag = "acp",
    params(("id" = String, Path, description = "Built-in preset or ACP Registry ID")),
    request_body = DeployNativeCli,
    responses(
        (status = 200, body = HarnessConfig),
        (status = 400, description = "Unsupported release or invalid request"),
        (status = 409, description = "Release or harness configuration changed"),
        (status = 502, description = "Artifact verification or ACP startup failed")
    )
)]
pub(crate) async fn deploy_native(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(input): Json<DeployNativeCli>,
) -> GatewayResult<Json<HarnessConfig>> {
    let existing = match (input.harness_id.as_deref(), input.revision) {
        (Some(id), Some(revision)) => Some((id, revision)),
        (None, None) => None,
        _ => {
            return Err(GatewayError::Message(
                "harness_id and revision must be supplied together".into(),
            ));
        }
    };
    if input.digest.len() != 64 || !input.digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GatewayError::Message(
            "expected a SHA-256 release digest".into(),
        ));
    }
    let config = state
        .acp
        .deploy_native_cli(&id, &input.version, &input.digest, existing)
        .await
        .map_err(map_err)?;
    Ok(Json(config))
}
