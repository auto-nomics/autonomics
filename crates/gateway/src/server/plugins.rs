//! Plugin management handlers.
//!
//! The user-facing surface is management only — list, install a finished
//! plugin, roll back, uninstall. Developing a plugin is the agent's job
//! (`plugin_create`, `plugin_fork`, node editing, `plugin_install`), so no
//! route here creates, edits, validates or test-runs a development workspace.

use std::collections::HashSet;

use axum::{Json, extract::State};

use super::state::GatewayState;
use crate::proto::*;

/// Plugin families from the daemon-owned PluginStore: lifecycle state,
/// persistent source declaration, and live registry registration.
#[utoipa::path(
    get,
    path = "/api/v1/plugins",
    tag = "plugins",
    responses((status = 200, body = PluginListView))
)]
pub(crate) async fn list_plugins(State(state): State<GatewayState>) -> Json<PluginListView> {
    let store = &state.infra.rsi.store();
    let declared = store.registry_sources().unwrap_or_default();
    let registered: HashSet<String> = state
        .infra
        .engine_manager
        .list_nodes()
        .into_iter()
        .map(|node| node.kind)
        .collect();

    let plugins = match store.list() {
        Ok(manifests) => manifests
            .into_iter()
            .map(|manifest| {
                let kinds: Vec<String> = manifest
                    .nodes
                    .iter()
                    .map(|node| node.kind.clone())
                    .collect();
                let is_registered =
                    !kinds.is_empty() && kinds.iter().all(|kind| registered.contains(kind));
                PluginView {
                    name: manifest.plugin_name.clone(),
                    status: status_text(&manifest),
                    image: Some(manifest.image.reference.to_string()),
                    kinds,
                    panels: manifest
                        .panels
                        .iter()
                        .map(|panel| PluginPanelView {
                            binding: panel.binding.clone(),
                            mount: panel.mount.clone(),
                            bundle: panel.bundle.to_string(),
                        })
                        .collect(),
                    source: declared.get(&manifest.plugin_name).map(plugin_source_view),
                    registered: is_registered,
                }
            })
            .collect(),
        Err(error) => {
            tracing::warn!(error = %error, "cannot list plugin store for /plugins");
            Vec::new()
        }
    };

    Json(PluginListView {
        root: store.root().display().to_string(),
        plugins,
    })
}

fn status_label<T: serde::Serialize + std::fmt::Debug>(status: T) -> String {
    serde_json::to_value(&status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{status:?}").to_lowercase())
}

fn status_text(manifest: &plugin::manifest::PluginManifest) -> String {
    if let Some(status) = manifest.installation.status {
        return status_label(status);
    }
    status_label(manifest.status)
}

fn plugin_source_view(source: &plugin::sync::PluginSource) -> PluginSourceView {
    PluginSourceView {
        git: source.git.clone(),
        rev: source.rev.clone(),
        path: source.path.as_ref().map(|path| path.display().to_string()),
        local_commit: source.local_commit.clone(),
        local_digest: source.local_digest.clone(),
    }
}

fn install_source(
    request: InstallPluginRequest,
) -> super::error::GatewayResult<plugin_rsi::ManagedPluginSource> {
    use super::error::GatewayError;
    match (request.git, request.directory) {
        (Some(git), None) => Ok(plugin_rsi::ManagedPluginSource::Git {
            remote: git.remote,
            commit: git.commit,
        }),
        (None, Some(path)) => Ok(plugin_rsi::ManagedPluginSource::Directory {
            path: std::path::PathBuf::from(path),
        }),
        _ => Err(GatewayError::Message(
            "exactly one of `git` or `directory` is required".into(),
        )),
    }
}

/// Map a plugin-rsi error onto HTTP semantics: an unknown plugin is 404,
/// everything else is a client-visible message (400).
fn rsi_error(error: plugin_rsi::Error) -> super::error::GatewayError {
    use super::error::GatewayError;
    let message = error.to_string();
    if message.contains("is not installed") || message.contains("unknown plugin") {
        GatewayError::Status(axum::http::StatusCode::NOT_FOUND, message)
    } else {
        GatewayError::Message(message)
    }
}

fn source_view(source: &plugin_rsi::InstalledPluginSource) -> PluginSourceView {
    match source {
        plugin_rsi::InstalledPluginSource::Git(source) => PluginSourceView {
            git: Some(source.remote.clone()),
            rev: Some(source.commit.clone()),
            path: None,
            local_commit: None,
            local_digest: None,
        },
        plugin_rsi::InstalledPluginSource::Local(source) => PluginSourceView {
            git: None,
            rev: None,
            path: Some(source.path.display().to_string()),
            local_commit: Some(source.commit.clone()),
            local_digest: Some(source.digest.clone()),
        },
    }
}

/// `POST /plugins/{name}/install` — pin a finished plugin from a git commit
/// or a host directory and register its nodes. Replaces the plugin's current
/// source; the replaced one becomes the rollback target.
#[utoipa::path(post, path = "/api/v1/plugins/{name}/install", tag = "plugins",
    params(("name" = String, Path)),
    request_body = InstallPluginRequest,
    responses(
        (status = 200, description = "Installed: the pinned source and the node kinds it owns"),
        (status = 400, description = "Bad request, inadmissible plugin, or failed install"),
    ))]
pub(crate) async fn install_plugin(
    State(state): State<GatewayState>,
    axum::extract::Path(name): axum::extract::Path<String>,
    Json(request): Json<InstallPluginRequest>,
) -> super::error::GatewayResult<Json<serde_json::Value>> {
    use super::error::GatewayError;
    let source = install_source(request)?;
    plugin_rsi::validate_plugin_name(&name)
        .map_err(|error| GatewayError::Message(error.to_string()))?;
    let infra = state.infra.rsi.clone();
    // Cloning and materializing are blocking git work.
    let installed_name = name.clone();
    let outcome =
        tokio::task::spawn_blocking(move || infra.install_managed(&installed_name, &source))
            .await
            .map_err(|join| GatewayError::Message(format!("plugin install task failed: {join}")))?
            .map_err(rsi_error)?;
    Ok(Json(serde_json::json!({
        "name": name,
        "source": source_view(&outcome.source),
        "kinds": outcome.owned_kinds,
    })))
}

/// `POST /plugins/{name}/uninstall` — remove the plugin from the registry and
/// the live node registry. Any development workspace and immutable snapshots
/// are retained.
#[utoipa::path(post, path = "/api/v1/plugins/{name}/uninstall", tag = "plugins",
    params(("name" = String, Path)),
    responses((status = 200, description = "Uninstalled"), (status = 404, description = "Not installed")))]
pub(crate) async fn uninstall_plugin(
    State(state): State<GatewayState>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> super::error::GatewayResult<Json<serde_json::Value>> {
    let infra = state.infra.rsi.clone();
    let target = name.clone();
    let source = tokio::task::spawn_blocking(move || infra.uninstall(&target))
        .await
        .map_err(|join| {
            super::error::GatewayError::Message(format!("plugin uninstall task failed: {join}"))
        })?
        .map_err(rsi_error)?;
    Ok(Json(serde_json::json!({
        "name": name,
        "uninstalled": true,
        "source": source_view(&source),
    })))
}

/// `POST /plugins/{name}/rollback` — restore the source the most recent
/// install replaced and refresh registration.
#[utoipa::path(post, path = "/api/v1/plugins/{name}/rollback", tag = "plugins",
    params(("name" = String, Path)),
    responses((status = 200, description = "Rolled back"), (status = 404, description = "Not installed")))]
pub(crate) async fn rollback_plugin(
    State(state): State<GatewayState>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> super::error::GatewayResult<Json<serde_json::Value>> {
    let infra = state.infra.rsi.clone();
    let target = name.clone();
    let source = tokio::task::spawn_blocking(move || infra.rollback(&target))
        .await
        .map_err(|join| {
            super::error::GatewayError::Message(format!("plugin rollback task failed: {join}"))
        })?
        .map_err(rsi_error)?;
    Ok(Json(serde_json::json!({
        "name": name,
        "rolled_back": true,
        "source": source_view(&source),
    })))
}
