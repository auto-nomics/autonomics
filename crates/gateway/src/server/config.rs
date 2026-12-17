//! Unified configuration handlers: the typed `runtime.*` sections of the
//! configuration database, with the source of every effective value.
//!
//! Secrets are never returned: a configured one shows as `<redacted>`, an
//! unset one as `null`.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde_json::{Map, Value};
use std::collections::HashMap;

use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;
use crate::proto::*;

/// Build the response for one section: effective values (secrets
/// redacted) and where each came from.
fn section(state: &GatewayState, namespace: &str) -> GatewayResult<ConfigSection> {
    let spec = autonomics_config::spec(namespace).map_err(invalid)?;
    let resolved = state.config.resolve(namespace, None).map_err(internal)?;
    Ok(ConfigSection {
        namespace: spec.namespace.to_string(),
        restart_required: spec.restart_required,
        values: resolved.redacted().into_iter().collect(),
        sources: resolved
            .origins
            .iter()
            .map(|(field, origin)| {
                (
                    field.clone(),
                    ConfigFieldOrigin {
                        source: origin.source,
                        env: origin.env.clone(),
                    },
                )
            })
            .collect(),
    })
}

fn internal(error: autonomics_config::ConfigError) -> GatewayError {
    GatewayError::Status(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

fn invalid(error: autonomics_config::ConfigError) -> GatewayError {
    use autonomics_config::ConfigError as E;
    match error {
        E::UnknownNamespace(_) => GatewayError::Status(StatusCode::NOT_FOUND, error.to_string()),
        E::Db(_) | E::Key { .. } | E::KeyMissing { .. } | E::Io { .. } => internal(error),
        _ => GatewayError::Status(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

#[utoipa::path(get, path = "/api/v1/config", tag = "config", responses((status = 200, body = ConfigOverview)))]
pub(crate) async fn get_config(State(state): State<GatewayState>) -> Json<ConfigOverview> {
    let sections = autonomics_config::SECTIONS
        .iter()
        .filter_map(|spec| section(&state, spec.namespace).ok())
        .collect();
    Json(ConfigOverview { sections })
}

#[utoipa::path(get, path = "/api/v1/config/{namespace}", tag = "config", params(("namespace" = String, Path, description = "Section namespace, e.g. `runtime.http`")), responses((status = 200, body = ConfigSection), (status = 404, description = "Unknown namespace")))]
pub(crate) async fn get_config_section(
    State(state): State<GatewayState>,
    Path(namespace): Path<String>,
) -> GatewayResult<Json<ConfigSection>> {
    Ok(Json(section(&state, &namespace)?))
}

/// Replace a section with the fields of the request body. A field set to
/// `null` is forgotten (the environment or the default applies again); a
/// `<redacted>` secret leaves the stored one in place. Fields the body
/// omits keep their stored value.
#[utoipa::path(put, path = "/api/v1/config/{namespace}", tag = "config", params(("namespace" = String, Path, description = "Section namespace, e.g. `runtime.http`")), request_body = Object, responses((status = 200, body = ConfigUpdateResult, description = "Section saved"), (status = 400, description = "Invalid value"), (status = 404, description = "Unknown namespace")))]
pub(crate) async fn put_config_section(
    State(state): State<GatewayState>,
    Path(namespace): Path<String>,
    Json(body): Json<Value>,
) -> GatewayResult<Json<ConfigUpdateResult>> {
    let fields = body.as_object().cloned().ok_or_else(|| {
        GatewayError::Message("body must be a table of field names to values".into())
    })?;
    let spec = autonomics_config::spec(&namespace).map_err(invalid)?;
    let stored = state.config.section(&namespace).map_err(internal)?;
    let mut values = stored;
    let mut applied = HashMap::new();
    let mut overridden = HashMap::new();
    for (field, value) in &fields {
        let field_spec = spec.field(field).ok_or_else(|| {
            GatewayError::Message(format!("unknown setting `{namespace}.{field}`"))
        })?;
        // A placeholder never replaces the secret already stored.
        let value = if field_spec.secret && autonomics_config::is_redacted(value) {
            values.get(field).cloned().unwrap_or(Value::Null)
        } else {
            value.clone()
        };
        if value.is_null() {
            values.remove(field);
        } else {
            values.insert(field.clone(), value.clone());
        }
        // The response never carries a secret back out.
        let echoed = if field_spec.secret && !value.is_null() {
            Value::String(autonomics_config::REDACTED.to_string())
        } else {
            value
        };
        applied.insert(field.clone(), echoed);
        if let Some(var) = spec.overriding_env(field) {
            overridden.insert(field.clone(), var.to_string());
        }
    }
    state
        .config
        .put_section(&namespace, &values)
        .map_err(invalid)?;
    apply_live(&state, &namespace).map_err(internal)?;

    Ok(Json(ConfigUpdateResult {
        namespace: namespace.clone(),
        restart_required: spec.restart_required,
        applied: applied.into_iter().collect(),
        overridden,
    }))
}

/// Apply what can take effect without a restart.
fn apply_live(state: &GatewayState, namespace: &str) -> Result<(), autonomics_config::ConfigError> {
    match namespace {
        "runtime.display" => {}
        "runtime.tectonic" => runtime::manuscript_tools::set_engine_config(
            &state
                .config
                .section_typed::<autonomics_config::RuntimeTectonicConfig>()?,
        ),
        "runtime.agent" => agentik_core::context::tool_images::set_tool_images_policy(
            &state
                .config
                .section_typed::<autonomics_config::RuntimeAgentConfig>()?
                .tool_images,
        ),
        "runtime.oauth" => runtime::config::install_oauth_settings(
            &state
                .config
                .section_typed::<autonomics_config::RuntimeOAuthConfig>()?,
        ),
        "external.resources" => {
            let ext = state
                .config
                .section_typed::<autonomics_config::ExternalResourcesConfig>()?;
            state.infra.apply_external_resources(&ext);
        }
        "runtime.mcp" => {
            let mcp = state
                .config
                .section_typed::<autonomics_config::RuntimeMcpConfig>()?;
            state.mcp.apply_config(mcp);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn redacted_placeholders_are_recognised() {
        assert!(autonomics_config::is_redacted(&json!("<redacted>")));
        assert!(!autonomics_config::is_redacted(&json!("s3cr3t")));
    }
}
