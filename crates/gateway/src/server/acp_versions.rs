//! HTTP API for changing package-distributed ACP adapter versions.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use acp::adapter_version::{AdapterRunner, AdapterVersionState, stable_version};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use utoipa::ToSchema;

use super::acp::map_err;
use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;

const PYPI: &str = "https://pypi.org";
const REGISTRY: &str = "https://registry.npmjs.org";
const CACHE_TTL: Duration = Duration::from_secs(60);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct AdapterReleases {
    registry: Url,
    http: reqwest::Client,
    cached: Mutex<HashMap<(AdapterRunner, String), (Instant, String)>>,
}

impl Default for AdapterReleases {
    fn default() -> Self {
        Self::new(Url::parse(REGISTRY).expect("valid npm registry URL"))
    }
}

impl AdapterReleases {
    pub(crate) fn new(registry: Url) -> Self {
        Self {
            registry,
            http: reqwest::Client::builder()
                .timeout(LOOKUP_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("initialize npm release client"),
            cached: Mutex::default(),
        }
    }

    async fn latest(&self, current: &AdapterVersionState) -> GatewayResult<String> {
        let key = (current.runner, current.package.clone());
        if let Some((fetched, latest)) = self.cached.lock().await.get(&key)
            && fetched.elapsed() < CACHE_TTL
        {
            return Ok(latest.clone());
        }

        let mut url = match current.runner {
            AdapterRunner::Npx => self.registry.clone(),
            AdapterRunner::Uvx => Url::parse(PYPI).expect("valid PyPI URL"),
        };
        let mut path = url
            .path_segments_mut()
            .expect("package registry URL supports paths");
        path.pop_if_empty();
        match current.runner {
            AdapterRunner::Npx => path.extend(["-", "package", &current.package, "dist-tags"]),
            AdapterRunner::Uvx => path.extend(["pypi", &current.package, "json"]),
        };
        drop(path);
        let response = self.http.get(url).send().await.map_err(registry_error)?;
        if !response.status().is_success() {
            return Err(GatewayError::Status(
                StatusCode::BAD_GATEWAY,
                format!(
                    "package registry returned HTTP {}",
                    response.status().as_u16()
                ),
            ));
        }
        let latest = match current.runner {
            AdapterRunner::Npx => {
                response
                    .json::<DistTags>()
                    .await
                    .map_err(registry_error)?
                    .latest
            }
            AdapterRunner::Uvx => {
                response
                    .json::<PythonRelease>()
                    .await
                    .map_err(registry_error)?
                    .info
                    .version
            }
        };
        let mut cached = self.cached.lock().await;
        cached.retain(|_, (fetched, _)| fetched.elapsed() < CACHE_TTL);
        cached.insert(key, (Instant::now(), latest.clone()));
        Ok(latest)
    }
}

fn registry_error(error: reqwest::Error) -> GatewayError {
    let (status, message) = if error.is_timeout() {
        (
            StatusCode::GATEWAY_TIMEOUT,
            "package version lookup timed out",
        )
    } else {
        (
            StatusCode::BAD_GATEWAY,
            "could not read package release metadata",
        )
    };
    GatewayError::Status(status, message.into())
}

#[derive(Deserialize)]
struct DistTags {
    latest: String,
}

#[derive(Deserialize)]
struct PythonRelease {
    info: PythonVersion,
}

#[derive(Deserialize)]
struct PythonVersion {
    version: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApplyAdapterVersion {
    revision: i64,
    version: String,
    /// Verify the package on the gateway host before saving the new version.
    #[serde(default)]
    deploy: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestoreAdapterVersion {
    revision: i64,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AdapterReleaseStatus {
    Available,
    Current,
    Older,
    Prerelease,
    Invalid,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct AdapterReleaseCheck {
    current: AdapterVersionState,
    candidate_version: String,
    status: AdapterReleaseStatus,
    registry: &'static str,
}

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route("/acp/harnesses/{id}/version", get(read).put(apply))
        .route("/acp/harnesses/{id}/version/check", post(check))
        .route("/acp/harnesses/{id}/version/restore", post(restore))
        .route(
            "/acp/harnesses/{id}/deployment/restore",
            post(restore_binary),
        )
}

fn adapter(harness: &acp::HarnessConfig) -> GatewayResult<AdapterVersionState> {
    harness.adapter_version().ok_or_else(|| {
        GatewayError::Status(
            StatusCode::BAD_REQUEST,
            "this harness has no managed package adapter".into(),
        )
    })
}

fn release_status(current: &AdapterVersionState, candidate: &str) -> AdapterReleaseStatus {
    use std::cmp::Ordering;

    let Some(candidate_number) = stable_version(candidate) else {
        return match acp::version::CliVersion::parse(candidate) {
            Some(version) if version.pre.is_some() => AdapterReleaseStatus::Prerelease,
            _ => AdapterReleaseStatus::Invalid,
        };
    };
    match current
        .configured_version
        .as_deref()
        .and_then(stable_version)
        .map(|configured| candidate_number.cmp(&configured))
    {
        None | Some(Ordering::Greater) => AdapterReleaseStatus::Available,
        Some(Ordering::Equal) => AdapterReleaseStatus::Current,
        Some(Ordering::Less) => AdapterReleaseStatus::Older,
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/acp/harnesses/{id}/version",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    responses(
        (status = 200, body = AdapterVersionState),
        (status = 400, description = "Harness has no managed package adapter"),
        (status = 404, description = "Harness not found")
    )
)]
pub(crate) async fn read(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<AdapterVersionState>> {
    let harness = state.acp.get_harness(&id).await.map_err(map_err)?;
    Ok(Json(adapter(&harness)?))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/harnesses/{id}/version/check",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    responses(
        (status = 200, body = AdapterReleaseCheck),
        (status = 400, description = "Harness has no managed package adapter"),
        (status = 404, description = "Harness not found"),
        (status = 502, description = "package release lookup failed"),
        (status = 504, description = "package release lookup timed out")
    )
)]
pub(crate) async fn check(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<AdapterReleaseCheck>> {
    let harness = state.acp.get_harness(&id).await.map_err(map_err)?;
    let current = adapter(&harness)?;
    let candidate_version = state.acp_adapter_releases.latest(&current).await?;
    Ok(Json(AdapterReleaseCheck {
        status: release_status(&current, &candidate_version),
        registry: match current.runner {
            AdapterRunner::Npx => REGISTRY,
            AdapterRunner::Uvx => PYPI,
        },
        current,
        candidate_version,
    }))
}

#[utoipa::path(
    put,
    path = "/api/v1/acp/harnesses/{id}/version",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    request_body = ApplyAdapterVersion,
    responses(
        (status = 200, body = AdapterVersionState),
        (status = 400, description = "Unsupported harness or invalid version"),
        (status = 404, description = "Harness not found"),
        (status = 409, description = "Configuration or candidate changed, or verification is pending"),
        (status = 502, description = "package release lookup failed"),
        (status = 504, description = "package release lookup timed out")
    )
)]
pub(crate) async fn apply(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(input): Json<ApplyAdapterVersion>,
) -> GatewayResult<Json<AdapterVersionState>> {
    let harness = state.acp.get_harness(&id).await.map_err(map_err)?;
    let current = adapter(&harness)?;
    if current.configured_version.as_deref() == Some(input.version.as_str()) {
        return Ok(Json(current));
    }
    if stable_version(&input.version).is_none() {
        return Err(GatewayError::Message(
            "expected an exact stable package version".into(),
        ));
    }
    if current.revision != input.revision {
        return Err(GatewayError::Status(
            StatusCode::CONFLICT,
            "harness launch configuration changed; reload before editing".into(),
        ));
    }
    let latest = state.acp_adapter_releases.latest(&current).await?;
    if latest != input.version
        || !matches!(
            release_status(&current, &latest),
            AdapterReleaseStatus::Available
        )
    {
        return Err(GatewayError::Status(
            StatusCode::CONFLICT,
            "version is no longer an eligible package candidate; check for updates again".into(),
        ));
    }
    let updated = if input.deploy {
        state
            .acp
            .deploy_adapter_version(&id, input.revision, &input.version)
            .await
    } else {
        state
            .acp
            .apply_adapter_version(&id, input.revision, &input.version)
            .await
    }
    .map_err(map_err)?;
    Ok(Json(adapter(&updated)?))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/harnesses/{id}/version/restore",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    request_body = RestoreAdapterVersion,
    responses(
        (status = 200, body = AdapterVersionState),
        (status = 400, description = "Harness has no managed package adapter"),
        (status = 404, description = "Harness not found"),
        (status = 409, description = "Configuration changed or no version is available to restore")
    )
)]
pub(crate) async fn restore(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(input): Json<RestoreAdapterVersion>,
) -> GatewayResult<Json<AdapterVersionState>> {
    let restored = state
        .acp
        .restore_adapter_version(&id, input.revision)
        .await
        .map_err(map_err)?;
    Ok(Json(adapter(&restored)?))
}

#[utoipa::path(
    post,
    path = "/api/v1/acp/harnesses/{id}/deployment/restore",
    tag = "acp",
    params(("id" = String, Path, description = "Harness ID")),
    request_body = RestoreAdapterVersion,
    responses(
        (status = 200, body = acp::HarnessConfig),
        (status = 404, description = "Harness not found"),
        (status = 409, description = "Configuration changed or previous deployment is unavailable"),
        (status = 502, description = "Previous deployment failed ACP verification")
    )
)]
pub(crate) async fn restore_binary(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(input): Json<RestoreAdapterVersion>,
) -> GatewayResult<Json<acp::HarnessConfig>> {
    let restored = state
        .acp
        .restore_binary_deployment(&id, input.revision)
        .await
        .map_err(map_err)?;
    Ok(Json(restored))
}
