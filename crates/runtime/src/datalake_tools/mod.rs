//! Built-in data lake tools for local agents and the read-only MCP surface.

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction, ToolRegistration};
use agentik_proc::tool;
use agentik_sdk::types::ToolResult;
use async_trait::async_trait;
use data_lake::{
    AssetPatch, DataLake, LocationInput, LocationKind, LocationPatch, RegisterRequest, SearchQuery,
    StorageMode, SyncRequest,
};
use serde_json::{Value, json};

fn tool_error(err: impl std::fmt::Display) -> ToolResult {
    ToolResult::error(err.to_string())
}

fn ok_json(value: Value) -> Result<ToolResult, ToolError> {
    Ok(ToolResult::success_json(value))
}

fn clean(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

// ── datalake_locations ───────────────────────────────────────────────

#[tool(
    name = "datalake_locations",
    description = "List, register, update, probe or delete data lake storage locations \
                   (local machine, SSH lab server, HPC cluster). Locations carry ssh_host, \
                   network_zone, scheduler and default_scratch_root metadata."
)]
pub(super) struct DataLakeLocationsInput {
    /// `list` (default), `register`, `update`, `probe`, `delete`.
    #[serde(default)]
    action: Option<String>,
    /// Location id or name for update/probe/delete.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    /// `local`, `ssh_server` or `hpc_cluster`.
    #[serde(default)]
    kind: Option<String>,
    /// `~/.ssh/config` Host alias or `user@host`.
    #[serde(default)]
    ssh_host: Option<String>,
    #[serde(default)]
    network_zone: Option<String>,
    /// `slurm`, `pbs`, `lsf` or free-form.
    #[serde(default)]
    scheduler: Option<String>,
    #[serde(default)]
    default_scratch_root: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

pub(super) struct DataLakeLocationsTool {
    pub(super) datalake: Arc<DataLake>,
    pub(super) allow_mutations: bool,
}

#[async_trait]
impl ToolFunction for DataLakeLocationsTool {
    type Input = DataLakeLocationsInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let action = input
            .action
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("list")
            .to_ascii_lowercase();
        let result: data_lake::Result<Value> = async {
            if !self.allow_mutations && action != "list" {
                return Err(data_lake::Error::InvalidInput(format!(
                    "action `{action}` is not available on the read-only surface (use `list`)"
                )));
            }
            match action.as_str() {
                "list" => {
                    let locations = self.datalake.list_locations().await?;
                    Ok(json!({ "count": locations.len(), "locations": locations }))
                }
                "register" => {
                    let name = clean(&input.name).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`name` is required".into())
                    })?;
                    let kind_raw = clean(&input.kind).unwrap_or_else(|| "ssh_server".into());
                    let kind = LocationKind::parse(&kind_raw).ok_or_else(|| {
                        data_lake::Error::InvalidInput(format!(
                            "unknown location kind `{kind_raw}`"
                        ))
                    })?;
                    let location = self
                        .datalake
                        .register_location(LocationInput {
                            id: clean(&input.id),
                            name,
                            kind,
                            ssh_host: clean(&input.ssh_host),
                            network_zone: clean(&input.network_zone),
                            scheduler: clean(&input.scheduler),
                            default_scratch_root: clean(&input.default_scratch_root),
                            notes: input.notes.unwrap_or_default(),
                        })
                        .await?;
                    Ok(json!({ "location": location }))
                }
                "update" => {
                    let id = clean(&input.id)
                        .ok_or_else(|| data_lake::Error::InvalidInput("`id` is required".into()))?;
                    let patch = LocationPatch {
                        name: clean(&input.name),
                        kind: match clean(&input.kind) {
                            Some(raw) => Some(LocationKind::parse(&raw).ok_or_else(|| {
                                data_lake::Error::InvalidInput(format!(
                                    "unknown location kind `{raw}`"
                                ))
                            })?),
                            None => None,
                        },
                        ssh_host: clean(&input.ssh_host),
                        network_zone: clean(&input.network_zone),
                        scheduler: clean(&input.scheduler),
                        default_scratch_root: clean(&input.default_scratch_root),
                        notes: input.notes,
                    };
                    let location = self.datalake.update_location(&id, patch).await?;
                    Ok(json!({ "location": location }))
                }
                "probe" => {
                    let id = clean(&input.id)
                        .or_else(|| clean(&input.name))
                        .ok_or_else(|| data_lake::Error::InvalidInput("`id` is required".into()))?;
                    let (location, probe) = self.datalake.probe_location(&id).await?;
                    Ok(json!({ "location": location, "probe": probe }))
                }
                "delete" => {
                    let id = clean(&input.id)
                        .or_else(|| clean(&input.name))
                        .ok_or_else(|| data_lake::Error::InvalidInput("`id` is required".into()))?;
                    self.datalake.delete_location(&id).await?;
                    Ok(json!({ "deleted": id }))
                }
                other => Err(data_lake::Error::InvalidInput(format!(
                    "unknown action `{other}` (expected list, register, update, probe, delete)"
                ))),
            }
        }
        .await;
        match result {
            Ok(value) => ok_json(value),
            Err(err) => Ok(tool_error(err)),
        }
    }
}

// ── datalake_search ──────────────────────────────────────────────────

#[tool(
    name = "datalake_search",
    description = "Search data lake assets by mixed Chinese/English keywords and filters \
                   (location_id, network_zone, namespace, kind, format, tag, wiki_entry_id). \
                   Matches titles, descriptions, tags, filenames, CSV/TSV headers, paper \
                   citekeys and host/network-zone names."
)]
pub(super) struct DataLakeSearchInput {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    location_id: Option<String>,
    #[serde(default)]
    network_zone: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    wiki_entry_id: Option<String>,
    #[serde(default)]
    include_deleted: Option<bool>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) struct DataLakeSearchTool {
    pub(super) datalake: Arc<DataLake>,
}

#[async_trait]
impl ToolFunction for DataLakeSearchTool {
    type Input = DataLakeSearchInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let query = SearchQuery {
            query: input.query.unwrap_or_default(),
            location_id: clean(&input.location_id),
            network_zone: clean(&input.network_zone),
            namespace: clean(&input.namespace),
            kind: clean(&input.kind),
            format: clean(&input.format),
            tag: clean(&input.tag),
            wiki_entry_id: clean(&input.wiki_entry_id),
            include_deleted: input.include_deleted.unwrap_or(false),
            limit: input.limit,
        };
        match self.datalake.search(&query).await {
            Ok(assets) => ok_json(json!({ "count": assets.len(), "assets": assets })),
            Err(err) => Ok(tool_error(err)),
        }
    }
}

// ── datalake_inspect ─────────────────────────────────────────────────

#[tool(
    name = "datalake_inspect",
    description = "Inspect one data lake asset (by stable id, datalake:// URI, or \
                   namespace/slug[@tag|vN]): versions, tags, all physical replicas with \
                   machine/network-zone metadata, file profile and CSV/TSV headers, lineage \
                   DAG, and associated Wiki entries."
)]
pub(super) struct DataLakeInspectInput {
    /// Stable asset id, `datalake://...` URI, or `namespace/slug[@tag|vN]`.
    #[serde(default)]
    reference: Option<String>,
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

pub(super) struct DataLakeInspectTool {
    pub(super) datalake: Arc<DataLake>,
    pub(super) wiki: Option<Arc<wiki::service::WikiHandle>>,
}

#[async_trait]
impl ToolFunction for DataLakeInspectTool {
    type Input = DataLakeInspectInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let reference = clean(&input.reference)
            .or_else(|| clean(&input.asset))
            .or_else(|| clean(&input.id));
        let Some(reference) = reference else {
            return ok_json(json!({ "error": "`reference` (or `asset`/`id`) is required" }));
        };
        let detail = match self
            .datalake
            .inspect_asset(&reference, clean(&input.version).as_deref())
            .await
        {
            Ok(detail) => detail,
            Err(err) => return Ok(tool_error(err)),
        };
        let wiki_entries: Vec<Value> = match &self.wiki {
            Some(wiki) if !detail.asset.wiki_entry_ids.is_empty() => wiki
                .id_title_pairs(detail.asset.wiki_entry_ids.clone())
                .await
                .into_iter()
                .map(|(id, title)| json!({ "id": id, "title": title }))
                .collect(),
            _ => detail
                .asset
                .wiki_entry_ids
                .iter()
                .map(|id| json!({ "id": id, "title": Value::Null }))
                .collect(),
        };
        let lineage = self
            .datalake
            .lineage(&detail.asset.id, clean(&input.version).as_deref())
            .await
            .ok();
        ok_json(json!({
            "asset": detail.asset,
            "namespace": detail.namespace,
            "warehouse": detail.warehouse,
            "logical_uri": detail.logical_uri,
            "versions": detail.versions,
            "tags": detail.tags,
            "replicas": detail.replicas,
            "lineage_parents": detail.lineage_parents,
            "lineage_children": detail.lineage_children,
            "lineage": lineage,
            "wiki_entries": wiki_entries,
        }))
    }
}

// ── datalake_register ────────────────────────────────────────────────

#[tool(
    name = "datalake_register",
    description = "Register a local or remote (SSH/HPC) file or directory as a data lake \
                   asset version. `linked` records the path in place with zero copying; \
                   `managed` creates a local read-only snapshot (hardlink when possible). \
                   Use `promote_outputs` to promote a managed ACP workspace's outputs/."
)]
pub(super) struct DataLakeRegisterInput {
    /// `register` (default), `linked_local`, `managed_local`, `remote_linked`, `promote_outputs`.
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    bib_citekeys: Option<Vec<String>>,
    #[serde(default)]
    wiki_entry_ids: Option<Vec<String>>,
    #[serde(default)]
    namespace: Option<String>,
    #[serde(default)]
    namespace_description: Option<String>,
    #[serde(default)]
    warehouse_id: Option<String>,
    #[serde(default)]
    warehouse: Option<String>,
    #[serde(default)]
    location_id: Option<String>,
    #[serde(default)]
    path: Option<String>,
    /// `linked` or `managed`.
    #[serde(default)]
    storage_mode: Option<String>,
    /// Existing asset id or reference to append a new version to.
    #[serde(default)]
    asset_ref: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    provenance: Option<Value>,
    #[serde(default)]
    parent_version_ids: Option<Vec<String>>,
    #[serde(default)]
    parent_refs: Option<Vec<String>>,
    /// Managed ACP workspace id (or root path) for `promote_outputs`.
    #[serde(default)]
    workspace_id: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
}

pub(super) struct DataLakeRegisterTool {
    pub(super) datalake: Arc<DataLake>,
    pub(super) acp: Option<Arc<acp::AcpManager>>,
}

#[async_trait]
impl ToolFunction for DataLakeRegisterTool {
    type Input = DataLakeRegisterInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let action = input
            .action
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("register")
            .to_ascii_lowercase();
        let mut storage_mode = match clean(&input.storage_mode) {
            Some(raw) => match StorageMode::parse(&raw) {
                Some(mode) => Some(mode),
                None => {
                    return ok_json(json!({ "error": format!("unknown storage_mode `{raw}`") }));
                }
            },
            None => None,
        };
        let mut location_id = clean(&input.location_id);
        let mut path = clean(&input.path);
        let mut title = clean(&input.title);
        let mut slug = clean(&input.slug);
        let mut description = input.description.clone().unwrap_or_default();
        let mut tags = input.tags.clone().unwrap_or_default();
        let mut wiki_entry_ids = input.wiki_entry_ids.clone().unwrap_or_default();
        let mut provenance = input.provenance.clone().unwrap_or(Value::Null);

        match action.as_str() {
            "register" => {}
            "linked_local" => {
                storage_mode = Some(StorageMode::Linked);
                location_id = Some("local".into());
            }
            "managed_local" => {
                storage_mode = Some(StorageMode::Managed);
                location_id = Some("local".into());
            }
            "remote_linked" => {
                storage_mode = Some(StorageMode::Linked);
            }
            "promote_outputs" => {
                let Some(acp) = self.acp.as_ref() else {
                    return ok_json(json!({ "error": "ACP workspace service is not available" }));
                };
                let workspace_ref = clean(&input.workspace_id).or_else(|| clean(&input.workspace));
                let Some(workspace_ref) = workspace_ref else {
                    return ok_json(
                        json!({ "error": "`workspace_id` is required for promote_outputs" }),
                    );
                };
                let workspace = match acp.workspaces().get(&workspace_ref).await {
                    Ok(ws) => ws,
                    Err(_) => match acp.workspaces().list(true).await {
                        Ok(list) => match list
                            .into_iter()
                            .find(|ws| ws.root_path == workspace_ref || ws.name == workspace_ref)
                        {
                            Some(ws) => ws,
                            None => {
                                return ok_json(
                                    json!({ "error": format!("workspace `{workspace_ref}` not found") }),
                                );
                            }
                        },
                        Err(err) => return Ok(tool_error(err)),
                    },
                };
                if workspace.kind != acp::WorkspaceKind::Managed {
                    return ok_json(
                        json!({ "error": "only a managed workspace has outputs/ to promote" }),
                    );
                }
                let outputs = std::path::Path::new(&workspace.root_path).join("outputs");
                path = Some(outputs.display().to_string());
                location_id = Some("local".into());
                storage_mode = Some(StorageMode::Managed);
                title.get_or_insert_with(|| format!("{} outputs", workspace.name));
                slug.get_or_insert_with(|| format!("{}-outputs", workspace.slug));
                if description.is_empty() {
                    description = format!("Promoted outputs of workspace `{}`", workspace.name);
                }
                if tags.is_empty() {
                    tags = workspace.tags.clone();
                }
                if let Some(entry_id) = &workspace.wiki_entry_id
                    && !wiki_entry_ids.iter().any(|id| id == entry_id)
                {
                    wiki_entry_ids.push(entry_id.clone());
                }
                if provenance.is_null() {
                    provenance = json!({
                        "workspace_id": workspace.id,
                        "workspace_slug": workspace.slug,
                        "outputs_dir": "outputs",
                    });
                }
            }
            other => {
                return ok_json(json!({ "error": format!("unknown action `{other}`") }));
            }
        }
        let Some(path) = path else {
            return ok_json(json!({ "error": "`path` is required" }));
        };
        let Some(title) = title else {
            return ok_json(
                json!({ "error": "`title` is required (or provide `workspace` for promote_outputs)" }),
            );
        };
        let request = RegisterRequest {
            warehouse_id: clean(&input.warehouse_id),
            warehouse: clean(&input.warehouse),
            namespace: input.namespace.unwrap_or_default(),
            namespace_description: input.namespace_description.unwrap_or_default(),
            slug,
            title,
            kind: clean(&input.kind).unwrap_or_else(|| "dataset".into()),
            format: clean(&input.format).unwrap_or_else(|| "files".into()),
            description,
            tags,
            bib_citekeys: input.bib_citekeys.unwrap_or_default(),
            wiki_entry_ids,
            asset_ref: clean(&input.asset_ref),
            location_id,
            path,
            storage_mode,
            notes: clean(&input.notes),
            provenance,
            parent_version_ids: input.parent_version_ids.unwrap_or_default(),
            parent_refs: input.parent_refs.unwrap_or_default(),
            sha256: None,
        };
        match self.datalake.register(request).await {
            Ok(result) => ok_json(json!({
                "action": action,
                "asset": result.asset,
                "version": result.version,
                "replica": result.replica,
                "namespace": result.namespace,
                "warehouse": result.warehouse,
                "logical_uri": result.logical_uri,
                "created_asset": result.created_asset,
            })),
            Err(err) => Ok(tool_error(err)),
        }
    }
}

// ── datalake_sync_and_manage ─────────────────────────────────────────

#[tool(
    name = "datalake_sync_and_manage",
    description = "Manage a data lake asset or replica: trigger rsync replica sync between \
                   locations, verify replica availability, set the primary replica, tag/untag \
                   immutable versions, bind/unbind Wiki entries, update metadata, soft-delete \
                   or undrop an asset."
)]
pub(super) struct DataLakeSyncAndManageInput {
    /// `sync`, `verify`, `set_primary`, `tag`, `untag`, `bind_wiki`, `unbind_wiki`,
    /// `update`, `delete`, `undrop`.
    action: String,
    /// Asset id / URI / namespace/slug reference.
    #[serde(default)]
    reference: Option<String>,
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    replica_id: Option<String>,
    #[serde(default)]
    source_replica_id: Option<String>,
    #[serde(default)]
    location_id: Option<String>,
    #[serde(default)]
    target_path: Option<String>,
    #[serde(default)]
    storage_mode: Option<String>,
    #[serde(default)]
    tag_name: Option<String>,
    #[serde(default)]
    wiki_entry_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    bib_citekeys: Option<Vec<String>>,
    #[serde(default)]
    wiki_entry_ids: Option<Vec<String>>,
}

pub(super) struct DataLakeSyncAndManageTool {
    pub(super) datalake: Arc<DataLake>,
}

#[async_trait]
impl ToolFunction for DataLakeSyncAndManageTool {
    type Input = DataLakeSyncAndManageInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let action = input.action.trim().to_ascii_lowercase();
        let reference = clean(&input.reference).or_else(|| clean(&input.asset));
        let result: data_lake::Result<Value> = async {
            match action.as_str() {
                "sync" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let resolved = self
                        .datalake
                        .resolve_version_ref(reference, clean(&input.version).as_deref())
                        .await?;
                    let version = resolved.version.ok_or_else(|| {
                        data_lake::Error::NotFound("asset has no version to sync".into())
                    })?;
                    let mode = match clean(&input.storage_mode) {
                        Some(raw) => Some(StorageMode::parse(&raw).ok_or_else(|| {
                            data_lake::Error::InvalidInput(format!("unknown storage_mode `{raw}`"))
                        })?),
                        None => None,
                    };
                    let replica = self
                        .datalake
                        .sync_replica(
                            &version.id,
                            SyncRequest {
                                source_replica_id: clean(&input.source_replica_id),
                                target_location_id: clean(&input.location_id).ok_or_else(|| {
                                    data_lake::Error::InvalidInput(
                                        "`location_id` is required".into(),
                                    )
                                })?,
                                target_path: clean(&input.target_path).ok_or_else(|| {
                                    data_lake::Error::InvalidInput(
                                        "`target_path` is required".into(),
                                    )
                                })?,
                                storage_mode: mode,
                            },
                        )
                        .await?;
                    Ok(json!({ "action": action, "version_id": version.id, "replica": replica }))
                }
                "verify" => {
                    let id = clean(&input.replica_id).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`replica_id` is required".into())
                    })?;
                    let replica = self.datalake.verify_replica(&id).await?;
                    Ok(json!({ "action": action, "replica": replica }))
                }
                "set_primary" => {
                    let id = clean(&input.replica_id).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`replica_id` is required".into())
                    })?;
                    let replica = self.datalake.set_primary_replica(&id).await?;
                    Ok(json!({ "action": action, "replica": replica }))
                }
                "tag" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let tag_name = clean(&input.tag_name).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`tag_name` is required".into())
                    })?;
                    let version_ref = clean(&input.version).unwrap_or_else(|| "latest".into());
                    let tag = self
                        .datalake
                        .set_tag(reference, &tag_name, &version_ref)
                        .await?;
                    Ok(json!({ "action": action, "tag": tag }))
                }
                "untag" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let tag_name = clean(&input.tag_name).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`tag_name` is required".into())
                    })?;
                    let removed = self.datalake.remove_tag(reference, &tag_name).await?;
                    Ok(json!({ "action": action, "removed": removed, "tag_name": tag_name }))
                }
                "bind_wiki" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let entry_id = clean(&input.wiki_entry_id).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`wiki_entry_id` is required".into())
                    })?;
                    let asset = self.datalake.bind_wiki_entry(reference, &entry_id).await?;
                    Ok(json!({ "action": action, "asset": asset }))
                }
                "unbind_wiki" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let entry_id = clean(&input.wiki_entry_id).ok_or_else(|| {
                        data_lake::Error::InvalidInput("`wiki_entry_id` is required".into())
                    })?;
                    let asset = self
                        .datalake
                        .unbind_wiki_entry(reference, &entry_id)
                        .await?;
                    Ok(json!({ "action": action, "asset": asset }))
                }
                "update" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let asset = self
                        .datalake
                        .patch_asset(
                            reference,
                            AssetPatch {
                                title: clean(&input.title),
                                kind: clean(&input.kind),
                                format: clean(&input.format),
                                description: clean(&input.description),
                                tags: input.tags.clone(),
                                bib_citekeys: input.bib_citekeys.clone(),
                                wiki_entry_ids: input.wiki_entry_ids.clone(),
                            },
                        )
                        .await?;
                    Ok(json!({ "action": action, "asset": asset }))
                }
                "delete" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let asset = self.datalake.soft_delete_asset(reference).await?;
                    Ok(json!({ "action": action, "asset": asset }))
                }
                "undrop" => {
                    let reference = reference.as_deref().ok_or_else(|| {
                        data_lake::Error::InvalidInput("`reference` is required".into())
                    })?;
                    let asset = self.datalake.undrop_asset(reference).await?;
                    Ok(json!({ "action": action, "asset": asset }))
                }
                other => Err(data_lake::Error::InvalidInput(format!(
                    "unknown action `{other}`"
                ))),
            }
        }
        .await;
        match result {
            Ok(value) => ok_json(value),
            Err(err) => Ok(tool_error(err)),
        }
    }
}

/// The complete five-tool surface for built-in local agents.
pub fn datalake_tool_registrations(
    datalake: Arc<DataLake>,
    wiki: Option<Arc<wiki::service::WikiHandle>>,
    acp: Option<Arc<acp::AcpManager>>,
) -> Vec<ToolRegistration> {
    vec![
        ToolRegistration::from(DataLakeLocationsTool {
            datalake: datalake.clone(),
            allow_mutations: true,
        }),
        ToolRegistration::from(DataLakeSearchTool {
            datalake: datalake.clone(),
        }),
        ToolRegistration::from(DataLakeInspectTool {
            datalake: datalake.clone(),
            wiki,
        }),
        ToolRegistration::from(DataLakeRegisterTool {
            datalake: datalake.clone(),
            acp,
        }),
        ToolRegistration::from(DataLakeSyncAndManageTool { datalake }),
    ]
}

/// Read-only tools exposed on the external `/mcp` surface.
pub fn datalake_read_registrations(
    datalake: Arc<DataLake>,
    wiki: Option<Arc<wiki::service::WikiHandle>>,
) -> Vec<ToolRegistration> {
    vec![
        ToolRegistration::from(DataLakeLocationsTool {
            datalake: datalake.clone(),
            allow_mutations: false,
        }),
        ToolRegistration::from(DataLakeSearchTool {
            datalake: datalake.clone(),
        }),
        ToolRegistration::from(DataLakeInspectTool { datalake, wiki }),
    ]
}

#[cfg(test)]
mod tests;
