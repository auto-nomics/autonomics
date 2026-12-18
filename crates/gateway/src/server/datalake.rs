//! Data lake REST API (`/api/v1/datalake/*`).

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch, post};
use data_lake::{
    AssetPatch, LocationInput, LocationPatch, RegisterRequest, SearchQuery, SyncRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::error::{GatewayError, GatewayResult};
use super::state::GatewayState;

pub(super) fn routes() -> Router<GatewayState> {
    Router::new()
        .route(
            "/datalake/locations",
            get(list_locations).post(create_location),
        )
        .route(
            "/datalake/locations/{id}",
            get(get_location)
                .patch(patch_location)
                .delete(delete_location),
        )
        .route("/datalake/locations/{id}/probe", post(probe_location))
        .route(
            "/datalake/warehouses",
            get(list_warehouses).post(create_warehouse),
        )
        .route("/datalake/warehouses/{id}", delete(delete_warehouse))
        .route(
            "/datalake/warehouses/{wid}/namespaces",
            get(list_namespaces).post(create_namespace),
        )
        .route(
            "/datalake/warehouses/{wid}/namespaces/{nid}",
            delete(delete_namespace),
        )
        .route("/datalake/namespaces", get(list_all_namespaces))
        .route("/datalake/assets", get(search_assets).post(register_asset))
        .route(
            "/datalake/assets/{id}",
            get(inspect_asset).patch(patch_asset).delete(delete_asset),
        )
        .route("/datalake/assets/{id}/undrop", post(undrop_asset))
        .route("/datalake/assets/{id}/replicas/sync", post(sync_replica))
        .route("/datalake/replicas/sync", post(sync_replica_body))
        .route("/datalake/replicas/{id}/verify", post(verify_replica))
        .route("/datalake/replicas/{id}/primary", post(set_primary_replica))
        .route("/datalake/assets/{id}/tags", post(set_tag))
        .route("/datalake/assets/{id}/tags/{tag}", delete(remove_tag))
        .route("/datalake/assets/{id}/lineage", get(get_lineage))
        .route("/datalake/assets/{id}/files", get(get_files))
        .route("/datalake/assets/{id}/file", get(get_file))
        .route("/datalake/assets/{id}/replicas", get(get_replicas))
        .route("/datalake/wiki/{entry_id}/assets", get(wiki_assets))
        .route("/datalake/promote", post(promote))
}

fn map_err(err: data_lake::Error) -> GatewayError {
    use data_lake::Error as E;
    match err {
        E::InvalidInput(_) => GatewayError::Status(StatusCode::BAD_REQUEST, err.to_string()),
        E::NotFound(_) => GatewayError::Status(StatusCode::NOT_FOUND, err.to_string()),
        E::Conflict(_) => GatewayError::Status(StatusCode::CONFLICT, err.to_string()),
        _ => GatewayError::Status(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

fn with_datalake(state: &GatewayState) -> GatewayResult<&data_lake::DataLake> {
    Ok(state.infra.datalake.as_ref())
}

// ── locations ────────────────────────────────────────────────────────
pub(crate) async fn list_locations(
    State(state): State<GatewayState>,
) -> GatewayResult<Json<Value>> {
    let locations = state
        .infra
        .datalake
        .list_locations()
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "locations": locations })))
}

pub(crate) async fn get_location(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let location = state
        .infra
        .datalake
        .get_location(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "location": location })))
}

pub(crate) async fn create_location(
    State(state): State<GatewayState>,
    Json(input): Json<LocationInput>,
) -> GatewayResult<(StatusCode, Json<Value>)> {
    let location = state
        .infra
        .datalake
        .register_location(input)
        .await
        .map_err(map_err)?;
    Ok((StatusCode::CREATED, Json(json!({ "location": location }))))
}

pub(crate) async fn patch_location(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(patch): Json<LocationPatch>,
) -> GatewayResult<Json<Value>> {
    let location = state
        .infra
        .datalake
        .update_location(&id, patch)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "location": location })))
}

pub(crate) async fn delete_location(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<StatusCode> {
    state
        .infra
        .datalake
        .delete_location(&id)
        .await
        .map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn probe_location(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let (location, probe) = state
        .infra
        .datalake
        .probe_location(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "location": location, "probe": probe })))
}

// ── warehouses & namespaces ──────────────────────────────────────────
pub(crate) async fn list_warehouses(
    State(state): State<GatewayState>,
) -> GatewayResult<Json<Value>> {
    let warehouses = state
        .infra
        .datalake
        .list_warehouses()
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "warehouses": warehouses })))
}

pub(crate) async fn create_warehouse(
    State(state): State<GatewayState>,
    Json(input): Json<data_lake::WarehouseInput>,
) -> GatewayResult<(StatusCode, Json<Value>)> {
    let warehouse = state
        .infra
        .datalake
        .create_warehouse(input)
        .await
        .map_err(map_err)?;
    Ok((StatusCode::CREATED, Json(json!({ "warehouse": warehouse }))))
}

pub(crate) async fn delete_warehouse(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<StatusCode> {
    state
        .infra
        .datalake
        .delete_warehouse(&id)
        .await
        .map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn list_namespaces(
    State(state): State<GatewayState>,
    Path(wid): Path<String>,
) -> GatewayResult<Json<Value>> {
    let namespaces = state
        .infra
        .datalake
        .list_namespaces(&wid)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "namespaces": namespaces })))
}

pub(crate) async fn list_all_namespaces(
    State(state): State<GatewayState>,
) -> GatewayResult<Json<Value>> {
    let namespaces = state
        .infra
        .datalake
        .search(&SearchQuery {
            limit: Some(200),
            ..Default::default()
        })
        .await
        .map_err(map_err)?;
    let mut pairs: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for asset in namespaces {
        if seen.insert(asset.namespace.clone()) {
            pairs.push(json!({
                "warehouse_id": asset.warehouse_id,
                "namespace_id": asset.namespace_id,
                "full_name": asset.namespace,
            }));
        }
    }
    Ok(Json(json!({ "namespaces": pairs })))
}

pub(crate) async fn create_namespace(
    State(state): State<GatewayState>,
    Path(wid): Path<String>,
    Json(input): Json<data_lake::NamespaceInput>,
) -> GatewayResult<(StatusCode, Json<Value>)> {
    let namespace = state
        .infra
        .datalake
        .create_namespace(&wid, input)
        .await
        .map_err(map_err)?;
    Ok((StatusCode::CREATED, Json(json!({ "namespace": namespace }))))
}

pub(crate) async fn delete_namespace(
    State(state): State<GatewayState>,
    Path((wid, nid)): Path<(String, String)>,
) -> GatewayResult<StatusCode> {
    state
        .infra
        .datalake
        .delete_namespace(&wid, &nid)
        .await
        .map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── assets ───────────────────────────────────────────────────────────
#[derive(Debug, Default, Deserialize)]
pub(crate) struct SearchParams {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub location_id: Option<String>,
    #[serde(default)]
    pub network_zone: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub wiki_entry_id: Option<String>,
    #[serde(default)]
    pub include_deleted: Option<bool>,
    #[serde(default)]
    pub limit: Option<usize>,
}

pub(crate) async fn search_assets(
    State(state): State<GatewayState>,
    Query(params): Query<SearchParams>,
) -> GatewayResult<Json<Value>> {
    let assets = state
        .infra
        .datalake
        .search(&SearchQuery {
            query: params.query.unwrap_or_default(),
            location_id: params.location_id,
            network_zone: params.network_zone,
            namespace: params.namespace,
            kind: params.kind,
            format: params.format,
            tag: params.tag,
            wiki_entry_id: params.wiki_entry_id,
            include_deleted: params.include_deleted.unwrap_or(false),
            limit: params.limit,
        })
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "count": assets.len(), "assets": assets })))
}

pub(crate) async fn register_asset(
    State(state): State<GatewayState>,
    Json(request): Json<RegisterRequest>,
) -> GatewayResult<(StatusCode, Json<Value>)> {
    let result = state
        .infra
        .datalake
        .register(request)
        .await
        .map_err(map_err)?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(result).unwrap_or(Value::Null)),
    ))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct VersionQuery {
    #[serde(default)]
    pub version: Option<String>,
}

pub(crate) async fn inspect_asset(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(q): Query<VersionQuery>,
) -> GatewayResult<Json<Value>> {
    let detail = state
        .infra
        .datalake
        .inspect_asset(&id, q.version.as_deref())
        .await
        .map_err(map_err)?;
    let wiki_entries = state
        .infra
        .wiki
        .id_title_pairs(detail.asset.wiki_entry_ids.clone())
        .await
        .into_iter()
        .map(|(id, title)| json!({ "id": id, "title": title }))
        .collect::<Vec<_>>();
    let mut value = serde_json::to_value(detail).unwrap_or(Value::Null);
    value["wiki_entries"] = json!(wiki_entries);
    Ok(Json(value))
}

pub(crate) async fn patch_asset(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(patch): Json<AssetPatch>,
) -> GatewayResult<Json<Value>> {
    let asset = state
        .infra
        .datalake
        .patch_asset(&id, patch)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "asset": asset })))
}

pub(crate) async fn delete_asset(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let asset = state
        .infra
        .datalake
        .soft_delete_asset(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "asset": asset })))
}

pub(crate) async fn undrop_asset(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let asset = state
        .infra
        .datalake
        .undrop_asset(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "asset": asset })))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct GatewaySyncRequest {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source_replica_id: Option<String>,
    pub target_location_id: String,
    pub target_path: String,
    #[serde(default)]
    pub storage_mode: Option<data_lake::StorageMode>,
}

pub(crate) async fn sync_replica(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<GatewaySyncRequest>,
) -> GatewayResult<Json<Value>> {
    let lake = with_datalake(&state)?;
    let resolved = lake
        .resolve_version_ref(&id, req.version.as_deref())
        .await
        .map_err(map_err)?;
    let version = resolved.version.ok_or_else(|| {
        GatewayError::Status(StatusCode::NOT_FOUND, "asset has no version".into())
    })?;
    let replica = lake
        .sync_replica(
            &version.id,
            SyncRequest {
                source_replica_id: req.source_replica_id,
                target_location_id: req.target_location_id,
                target_path: req.target_path,
                storage_mode: req.storage_mode,
            },
        )
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "replica": replica })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct GatewaySyncBody {
    pub asset_id: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source_replica_id: Option<String>,
    pub target_location_id: String,
    pub target_path: String,
    #[serde(default)]
    pub storage_mode: Option<data_lake::StorageMode>,
}

pub(crate) async fn sync_replica_body(
    State(state): State<GatewayState>,
    Json(req): Json<GatewaySyncBody>,
) -> GatewayResult<Json<Value>> {
    let lake = with_datalake(&state)?;
    let resolved = lake
        .resolve_version_ref(&req.asset_id, req.version.as_deref())
        .await
        .map_err(map_err)?;
    let version = resolved.version.ok_or_else(|| {
        GatewayError::Status(StatusCode::NOT_FOUND, "asset has no version".into())
    })?;
    let replica = lake
        .sync_replica(
            &version.id,
            SyncRequest {
                source_replica_id: req.source_replica_id,
                target_location_id: req.target_location_id,
                target_path: req.target_path,
                storage_mode: req.storage_mode,
            },
        )
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "replica": replica })))
}

pub(crate) async fn verify_replica(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let replica = state
        .infra
        .datalake
        .verify_replica(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "replica": replica })))
}

pub(crate) async fn set_primary_replica(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let replica = state
        .infra
        .datalake
        .set_primary_replica(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "replica": replica })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct SetTagRequest {
    pub tag_name: String,
    #[serde(default)]
    pub version: Option<String>,
}

pub(crate) async fn set_tag(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Json(req): Json<SetTagRequest>,
) -> GatewayResult<Json<Value>> {
    let tag = state
        .infra
        .datalake
        .set_tag(
            &id,
            &req.tag_name,
            req.version.as_deref().unwrap_or("latest"),
        )
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "tag": tag })))
}

pub(crate) async fn remove_tag(
    State(state): State<GatewayState>,
    Path((id, tag)): Path<(String, String)>,
) -> GatewayResult<Json<Value>> {
    let removed = state
        .infra
        .datalake
        .remove_tag(&id, &tag)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "removed": removed })))
}

pub(crate) async fn get_lineage(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(q): Query<VersionQuery>,
) -> GatewayResult<Json<Value>> {
    let graph = state
        .infra
        .datalake
        .lineage(&id, q.version.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(graph).unwrap_or(Value::Null)))
}

pub(crate) async fn get_files(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(q): Query<VersionQuery>,
) -> GatewayResult<Json<Value>> {
    let profile = state
        .infra
        .datalake
        .files(&id, q.version.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(profile))
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct FileQuery {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

pub(crate) async fn get_file(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(q): Query<FileQuery>,
) -> GatewayResult<Json<Value>> {
    let preview = state
        .infra
        .datalake
        .read_file(
            &id,
            q.version.as_deref(),
            &q.path,
            q.max_bytes.unwrap_or(512 * 1024),
        )
        .await
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(preview).unwrap_or(Value::Null)))
}

pub(crate) async fn get_replicas(
    State(state): State<GatewayState>,
    Path(id): Path<String>,
    Query(q): Query<VersionQuery>,
) -> GatewayResult<Json<Value>> {
    let (resolved, replicas) = state
        .infra
        .datalake
        .version_replicas(&id, q.version.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(json!({
        "asset_id": resolved.asset.id,
        "version": resolved.version,
        "replicas": replicas,
    })))
}

pub(crate) async fn wiki_assets(
    State(state): State<GatewayState>,
    Path(entry_id): Path<String>,
) -> GatewayResult<Json<Value>> {
    let assets = state
        .infra
        .datalake
        .assets_for_wiki_entry(&entry_id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "count": assets.len(), "assets": assets })))
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct PromoteRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub wiki_entry_ids: Vec<String>,
    #[serde(default)]
    pub bib_citekeys: Vec<String>,
    #[serde(default)]
    pub location_id: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub storage_mode: Option<String>,
    #[serde(default)]
    pub asset_ref: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

pub(crate) async fn promote(
    State(state): State<GatewayState>,
    Json(req): Json<PromoteRequest>,
) -> GatewayResult<(StatusCode, Json<Value>)> {
    let mut title = req.title.clone().unwrap_or_default();
    let mut slug = req.slug.clone();
    let mut description = req.description.clone().unwrap_or_default();
    let mut tags = req.tags.clone();
    let mut wiki_entry_ids = req.wiki_entry_ids.clone();
    let mut namespace = req.namespace.clone().unwrap_or_else(|| "promoted".into());
    let mut location_id = req.location_id.clone();
    let mut path = req.path.clone();
    let mut storage_mode = match req.storage_mode.as_deref() {
        Some(raw) => Some(
            data_lake::StorageMode::parse(raw)
                .ok_or_else(|| GatewayError::Message(format!("unknown storage_mode `{raw}`")))?,
        ),
        None => None,
    };
    if let Some(workspace_id) = req.workspace_id.as_deref() {
        let workspace = state
            .acp
            .workspaces()
            .get(workspace_id)
            .await
            .map_err(super::acp::map_err)?;
        if workspace.kind != acp::WorkspaceKind::Managed {
            return Err(GatewayError::Message(
                "only a managed workspace has outputs/ to promote".into(),
            ));
        }
        let outputs = std::path::Path::new(&workspace.root_path).join(acp::workspace::OUTPUTS_DIR);
        if !outputs.is_dir() {
            return Err(GatewayError::Message(
                "workspace outputs directory does not exist".into(),
            ));
        }
        if title.trim().is_empty() {
            title = format!("{} outputs", workspace.name);
        }
        if slug.is_none() {
            slug = Some(format!("{}-outputs", workspace.slug));
        }
        if description.trim().is_empty() {
            description = format!("Promoted outputs of workspace `{}`", workspace.name);
        }
        if tags.is_empty() {
            tags = workspace.tags.clone();
        }
        if let Some(entry) = &workspace.wiki_entry_id
            && !wiki_entry_ids.iter().any(|id| id == entry)
        {
            wiki_entry_ids.push(entry.clone());
        }
        path = Some(outputs.display().to_string());
        location_id = Some("local".into());
        storage_mode = Some(data_lake::StorageMode::Managed);
        namespace = if namespace.is_empty() {
            "promoted".into()
        } else {
            namespace
        };
    }
    let path =
        path.ok_or_else(|| GatewayError::Message("`path` or `workspace_id` is required".into()))?;
    if title.trim().is_empty() {
        return Err(GatewayError::Message("`title` is required".into()));
    }
    let result = state
        .infra
        .datalake
        .register(RegisterRequest {
            namespace,
            title,
            slug,
            kind: req.kind.unwrap_or_else(|| "dataset".into()),
            format: req.format.unwrap_or_else(|| "files".into()),
            description,
            tags,
            bib_citekeys: req.bib_citekeys,
            wiki_entry_ids,
            asset_ref: req.asset_ref,
            location_id,
            path,
            storage_mode,
            notes: req.notes,
            ..Default::default()
        })
        .await
        .map_err(map_err)?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(result).unwrap_or(Value::Null)),
    ))
}
