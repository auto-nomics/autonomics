//! High-level data lake operations: locations, warehouses, assets, versions,
//! replicas, search, lineage, and remote synchronization.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::remote::{
    self, RemoteTools, expand_tilde, profile_to_value, rsync_replica, snapshot_local_managed,
};
use crate::search::{index_text, term_counts, tokenize};
use crate::storage::{DataLakeStorage, now_ms, slugify};
use crate::types::*;

#[derive(Clone)]
pub struct DataLake {
    storage: Arc<DataLakeStorage>,
    tools: RemoteTools,
    default_root: PathBuf,
}

impl DataLake {
    pub async fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        let db_path = db_path.as_ref();
        let root = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join("datalake-files");
        Self::open_with_root(db_path, root).await
    }

    pub async fn open_with_root(
        db_path: impl AsRef<Path>,
        managed_root: impl Into<PathBuf>,
    ) -> Result<Self> {
        let storage = Arc::new(DataLakeStorage::open(db_path).await?);
        let lake = Self {
            storage,
            tools: RemoteTools::default(),
            default_root: managed_root.into(),
        };
        let _ = std::fs::create_dir_all(&lake.default_root);
        lake.ensure_default_warehouse().await?;
        Ok(lake)
    }

    pub async fn open_in_memory() -> Result<Self> {
        let root =
            std::env::temp_dir().join(format!("autonomics-datalake-{}", uuid::Uuid::new_v4()));
        let storage = Arc::new(DataLakeStorage::open_in_memory().await?);
        let lake = Self {
            storage,
            tools: RemoteTools::default(),
            default_root: root,
        };
        let _ = std::fs::create_dir_all(&lake.default_root);
        lake.ensure_default_warehouse().await?;
        Ok(lake)
    }

    pub async fn open_in_memory_with_root(managed_root: impl Into<PathBuf>) -> Result<Self> {
        let storage = Arc::new(DataLakeStorage::open_in_memory().await?);
        let lake = Self {
            storage,
            tools: RemoteTools::default(),
            default_root: managed_root.into(),
        };
        let _ = std::fs::create_dir_all(&lake.default_root);
        lake.ensure_default_warehouse().await?;
        Ok(lake)
    }

    pub fn with_tools(mut self, tools: RemoteTools) -> Self {
        self.tools = tools;
        self
    }

    pub fn tools(&self) -> &RemoteTools {
        &self.tools
    }

    pub async fn ensure_default_warehouse(&self) -> Result<Warehouse> {
        if let Some(existing) = self.storage.get_warehouse("default").await? {
            return Ok(existing);
        }
        let now = now_ms();
        let warehouse = Warehouse {
            id: "default".into(),
            location_id: "local".into(),
            name: "Default Lake".into(),
            slug: "default".into(),
            storage_mode: StorageMode::Managed,
            root_path: self.default_root.display().to_string(),
            retention_secs: 604800,
            created_at: now,
            updated_at: now,
        };
        match self.storage.insert_warehouse(&warehouse).await {
            Ok(()) => Ok(warehouse),
            Err(Error::Conflict(_)) => self
                .storage
                .get_warehouse("default")
                .await?
                .ok_or_else(|| Error::Conflict("default warehouse conflict".into())),
            Err(err) => Err(err),
        }
    }

    // ── locations ────────────────────────────────────────────────────
    pub async fn list_locations(&self) -> Result<Vec<StorageLocation>> {
        self.storage.list_locations().await
    }

    pub async fn get_location(&self, reference: &str) -> Result<StorageLocation> {
        self.storage
            .get_location(reference)
            .await?
            .ok_or_else(|| Error::NotFound(format!("location `{reference}`")))
    }

    pub async fn register_location(&self, input: LocationInput) -> Result<StorageLocation> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(Error::InvalidInput("location name is empty".into()));
        }
        if input.kind != LocationKind::Local {
            let host = input.ssh_host.as_deref().map(str::trim).unwrap_or("");
            if host.is_empty() {
                return Err(Error::InvalidInput(
                    "an ssh_server or hpc_cluster location needs ssh_host".into(),
                ));
            }
        }
        let now = now_ms();
        let location = StorageLocation {
            id: input
                .id
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name: name.to_owned(),
            kind: input.kind,
            ssh_host: clean_opt(input.ssh_host),
            network_zone: clean_opt(input.network_zone),
            scheduler: clean_opt(input.scheduler).map(|s| s.to_ascii_lowercase()),
            default_scratch_root: clean_opt(input.default_scratch_root),
            notes: input.notes,
            last_reachable_at: None,
            created_at: now,
            updated_at: now,
        };
        self.storage.insert_location(&location).await?;
        Ok(location)
    }

    pub async fn update_location(
        &self,
        reference: &str,
        patch: LocationPatch,
    ) -> Result<StorageLocation> {
        let mut location = self.get_location(reference).await?;
        if let Some(name) = patch.name {
            if name.trim().is_empty() {
                return Err(Error::InvalidInput("location name is empty".into()));
            }
            location.name = name.trim().to_owned();
        }
        if let Some(kind) = patch.kind {
            if location.is_local() && kind != LocationKind::Local {
                return Err(Error::Conflict(
                    "the built-in local location cannot change kind".into(),
                ));
            }
            location.kind = kind;
        }
        if let Some(v) = patch.ssh_host {
            location.ssh_host = clean_opt(Some(v));
        }
        if let Some(v) = patch.network_zone {
            location.network_zone = clean_opt(Some(v));
        }
        if let Some(v) = patch.scheduler {
            location.scheduler = clean_opt(Some(v)).map(|s| s.to_ascii_lowercase());
        }
        if let Some(v) = patch.default_scratch_root {
            location.default_scratch_root = clean_opt(Some(v));
        }
        if let Some(v) = patch.notes {
            location.notes = v;
        }
        if !location.is_local()
            && location
                .ssh_host
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
        {
            return Err(Error::InvalidInput(
                "an ssh_server or hpc_cluster location needs ssh_host".into(),
            ));
        }
        location.updated_at = now_ms();
        self.storage.update_location(&location).await?;
        Ok(location)
    }

    pub async fn delete_location(&self, reference: &str) -> Result<()> {
        let location = self.get_location(reference).await?;
        self.storage.delete_location(&location.id).await
    }

    pub async fn probe_location(&self, reference: &str) -> Result<(StorageLocation, ProbeResult)> {
        let location = self.get_location(reference).await?;
        let mut result = remote::probe_location(&self.tools, &location).await;
        if result.reachable {
            let now = result.last_reachable_at.unwrap_or_else(now_ms);
            result.last_reachable_at = Some(now);
            self.storage.touch_location(&location.id, now).await?;
        }
        let updated = self.get_location(reference).await?;
        Ok((updated, result))
    }

    // ── warehouses & namespaces ──────────────────────────────────────
    pub async fn list_warehouses(&self) -> Result<Vec<Warehouse>> {
        self.storage.list_warehouses().await
    }

    pub async fn get_warehouse(&self, reference: &str) -> Result<Warehouse> {
        self.storage
            .get_warehouse(reference)
            .await?
            .ok_or_else(|| Error::NotFound(format!("warehouse `{reference}`")))
    }

    pub async fn create_warehouse(&self, input: WarehouseInput) -> Result<Warehouse> {
        if input.name.trim().is_empty() {
            return Err(Error::InvalidInput("warehouse name is empty".into()));
        }
        if input.root_path.trim().is_empty() {
            return Err(Error::InvalidInput("warehouse root_path is empty".into()));
        }
        if self
            .storage
            .get_location(&input.location_id)
            .await?
            .is_none()
        {
            return Err(Error::NotFound(format!("location `{}`", input.location_id)));
        }
        let warehouse: Warehouse = input.into();
        self.storage.insert_warehouse(&warehouse).await?;
        Ok(warehouse)
    }

    pub async fn delete_warehouse(&self, reference: &str) -> Result<()> {
        let warehouse = self.get_warehouse(reference).await?;
        if warehouse.id == "default" || warehouse.slug == "default" {
            return Err(Error::Conflict(
                "the default warehouse cannot be deleted".into(),
            ));
        }
        self.storage.delete_warehouse(&warehouse.id).await
    }

    pub async fn list_namespaces(&self, warehouse_reference: &str) -> Result<Vec<Namespace>> {
        let warehouse = self.get_warehouse(warehouse_reference).await?;
        self.storage.list_namespaces(&warehouse.id).await
    }

    pub async fn create_namespace(
        &self,
        warehouse_reference: &str,
        input: NamespaceInput,
    ) -> Result<Namespace> {
        let warehouse = self.get_warehouse(warehouse_reference).await?;
        let full_name = input.full_name.trim();
        if full_name.is_empty() || full_name.contains("..") {
            return Err(Error::InvalidInput("namespace full_name is invalid".into()));
        }
        if let Some(existing) = self
            .storage
            .find_namespace(&warehouse.id, full_name)
            .await?
        {
            return Ok(existing);
        }
        let now = now_ms();
        let namespace = Namespace {
            id: input
                .id
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            warehouse_id: warehouse.id,
            full_name: full_name.to_owned(),
            description: input.description,
            created_at: now,
            updated_at: now,
        };
        self.storage.insert_namespace(&namespace).await?;
        Ok(namespace)
    }

    pub async fn delete_namespace(
        &self,
        warehouse_reference: &str,
        namespace_id: &str,
    ) -> Result<()> {
        let warehouse = self.get_warehouse(warehouse_reference).await?;
        let namespace = self
            .storage
            .get_namespace(namespace_id)
            .await?
            .filter(|ns| ns.warehouse_id == warehouse.id)
            .ok_or_else(|| Error::NotFound(format!("namespace `{namespace_id}`")))?;
        self.storage.delete_namespace(&namespace.id).await
    }

    // ── reference resolution ─────────────────────────────────────────
    pub fn logical_uri(&self, asset_id: &str) -> String {
        format!("datalake://{asset_id}")
    }

    pub async fn resolve_ref(&self, reference: &str) -> Result<ResolvedVersion> {
        let raw = reference.trim();
        let stripped = raw.strip_prefix("datalake://").unwrap_or(raw);
        let (path_part, selector) = match stripped.rsplit_once('@') {
            Some((path, sel)) if !path.is_empty() => (path, clean_opt(Some(sel.to_owned()))),
            _ => (stripped, None),
        };
        let path_part = path_part.trim_end_matches('/');
        if path_part.is_empty() {
            return Err(Error::InvalidInput("empty datalake reference".into()));
        }
        // Direct stable asset id.
        let mut asset = self.storage.get_asset(path_part).await?;
        let mut namespace = None;
        if let Some(found) = asset.as_ref() {
            namespace = self.storage.get_namespace(&found.namespace_id).await?;
            let _ = self.storage.get_warehouse(&found.warehouse_id).await?;
        }
        if asset.is_none() && path_part.contains('/') {
            let (ns_name, slug) = path_part.rsplit_once('/').unwrap();
            if let Some((wh, ns)) = self.storage.find_namespace_any(ns_name).await? {
                asset = self.storage.find_asset_by_slug(&ns.id, slug).await?;
                namespace = Some(ns);
                let _ = wh;
            }
        } else if asset.is_none() {
            // Bare slug: resolve when unique across active assets.
            let matches: Vec<DataAsset> = self
                .storage
                .list_assets(false)
                .await?
                .into_iter()
                .filter(|a| a.slug == path_part)
                .collect();
            if matches.len() == 1 {
                asset = Some(matches[0].clone());
                namespace = self.storage.get_namespace(&matches[0].namespace_id).await?;
            }
        }
        let asset =
            asset.ok_or_else(|| Error::NotFound(format!("asset reference `{reference}`")))?;
        if asset.deleted_at.is_some() {
            return Err(Error::NotFound(format!(
                "asset `{}` is in the recycle bin",
                asset.id
            )));
        }
        let namespace = match namespace {
            Some(ns) => ns,
            None => self
                .storage
                .get_namespace(&asset.namespace_id)
                .await?
                .ok_or_else(|| Error::NotFound("asset namespace".into()))?,
        };
        let version = match selector.as_deref() {
            None | Some("latest") => {
                if asset.latest_version <= 0 {
                    None
                } else {
                    self.storage
                        .get_version_by_number(&asset.id, asset.latest_version)
                        .await?
                }
            }
            Some(sel) => resolve_version_selector(&self.storage, &asset, sel).await?,
        };
        let logical_uri = match &selector {
            Some(sel) => format!("datalake://{}@{}", asset.id, sel),
            None => format!("datalake://{}", asset.id),
        };
        Ok(ResolvedVersion {
            asset,
            namespace,
            version,
            tag: selector,
            logical_uri,
        })
    }

    pub async fn resolve_version_ref(
        &self,
        reference: &str,
        version: Option<&str>,
    ) -> Result<ResolvedVersion> {
        let combined = match version.map(str::trim).filter(|s| !s.is_empty()) {
            Some(sel) if !reference.contains('@') => format!("{reference}@{sel}"),
            _ => reference.to_owned(),
        };
        self.resolve_ref(&combined).await
    }

    async fn resolve_asset(&self, reference: &str) -> Result<DataAsset> {
        let resolved = self.resolve_ref(reference).await?;
        Ok(resolved.asset)
    }

    // ── registration ─────────────────────────────────────────────────
    pub async fn register(&self, request: RegisterRequest) -> Result<RegisterResult> {
        // Resolve or create the logical asset/namespace/warehouse.
        let existing_asset = match request.asset_ref.as_deref() {
            Some(reference) if !reference.trim().is_empty() => {
                Some(self.resolve_asset(reference).await?)
            }
            _ => None,
        };
        let (warehouse, namespace, mut asset, created_asset) = if let Some(asset) = existing_asset {
            let warehouse = self
                .storage
                .get_warehouse(&asset.warehouse_id)
                .await?
                .ok_or_else(|| Error::NotFound("asset warehouse".into()))?;
            let namespace = self
                .storage
                .get_namespace(&asset.namespace_id)
                .await?
                .ok_or_else(|| Error::NotFound("asset namespace".into()))?;
            (warehouse, namespace, asset.clone(), false)
        } else {
            let warehouse = match request
                .warehouse_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(request
                    .warehouse
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()))
            {
                Some(reference) => self.get_warehouse(reference).await?,
                None => self.ensure_default_warehouse().await?,
            };
            let ns_name = request.namespace.trim();
            let ns_name = if ns_name.is_empty() {
                "default"
            } else {
                ns_name
            };
            let namespace = match self.storage.find_namespace(&warehouse.id, ns_name).await? {
                Some(ns) => ns,
                None => {
                    self.create_namespace(
                        &warehouse.id,
                        NamespaceInput {
                            id: None,
                            full_name: ns_name.to_owned(),
                            description: request.namespace_description.clone(),
                        },
                    )
                    .await?
                }
            };
            let title = request.title.trim();
            if title.is_empty() {
                return Err(Error::InvalidInput("asset title is empty".into()));
            }
            let slug = request
                .slug
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(slugify)
                .unwrap_or_else(|| slugify(title));
            if let Some(found) = self
                .storage
                .find_asset_by_slug(&namespace.id, &slug)
                .await?
            {
                return Err(Error::Conflict(format!(
                    "asset with slug `{slug}` already exists in namespace `{}` ({})",
                    namespace.full_name, found.id
                )));
            }
            let now = now_ms();
            let asset = DataAsset {
                id: uuid::Uuid::new_v4().to_string(),
                warehouse_id: warehouse.id.clone(),
                namespace_id: namespace.id.clone(),
                slug,
                title: title.to_owned(),
                kind: request.kind.trim().to_owned(),
                format: request.format.trim().to_owned(),
                description: request.description.clone(),
                tags: normalize_tags(&request.tags),
                bib_citekeys: normalize_list(&request.bib_citekeys),
                wiki_entry_ids: normalize_list(&request.wiki_entry_ids),
                latest_version: 0,
                deleted_at: None,
                created_at: now,
                updated_at: now,
            };
            self.storage.insert_asset(&asset, "").await?;
            (warehouse, namespace, asset.clone(), true)
        };

        // Validate source location and probe metadata.
        let location_id = match request
            .location_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(id) => {
                self.get_location(id)
                    .await
                    .map_err(|_| Error::NotFound(format!("location `{id}`")))?
                    .id
            }
            None => "local".to_owned(),
        };
        let location = self.get_location(&location_id).await?;
        let mode = match request.storage_mode {
            Some(mode) => mode,
            None => StorageMode::Linked,
        };
        if mode == StorageMode::Managed && !location.is_local() {
            return Err(Error::InvalidInput(
                "managed snapshots must be created on a local location".into(),
            ));
        }
        if request.path.trim().is_empty() {
            return Err(Error::InvalidInput("source path is empty".into()));
        }
        let raw_path = request.path.trim().to_owned();
        let profile = if location.is_local() {
            let expanded = expand_tilde(&raw_path);
            if !expanded.exists() {
                return Err(Error::NotFound(format!(
                    "local path `{}` does not exist",
                    expanded.display()
                )));
            }
            remote::profile_local_path(expanded).await?
        } else {
            remote::probe_remote_path(&self.tools, &location, &raw_path).await?
        };
        if profile.file_count == 0
            && profile.entry_kind == "directory"
            && mode == StorageMode::Managed
        {
            return Err(Error::InvalidInput(format!(
                "source directory `{raw_path}` is empty"
            )));
        }
        let entry_kind = profile.entry_kind.clone();
        let version_number = asset.latest_version + 1;
        let version_id = uuid::Uuid::new_v4().to_string();

        // Replica path, copying into a managed snapshot when requested.
        let replica_path = if mode == StorageMode::Linked {
            if location.is_local() {
                expand_tilde(&raw_path)
                    .canonicalize()?
                    .display()
                    .to_string()
            } else {
                raw_path.clone()
            }
        } else {
            // Managed local snapshot under warehouse.root_path/namespace/slug/vN.
            let root = PathBuf::from(&warehouse.root_path);
            let sanitized_ns: PathBuf = namespace
                .full_name
                .split('/')
                .filter(|part| !part.is_empty() && *part != "." && *part != "..")
                .collect();
            let destination = root
                .join(sanitized_ns)
                .join(&asset.slug)
                .join(format!("v{version_number}"));
            let source = expand_tilde(&raw_path);
            let source_canonical = source.canonicalize()?;
            let dest_canonical_parent = destination.parent().and_then(|p| p.canonicalize().ok());
            if let Some(parent) = dest_canonical_parent.as_ref()
                && source_canonical.starts_with(parent)
            {
                return Err(Error::InvalidInput(
                    "managed snapshot destination overlaps the source path".into(),
                ));
            }
            snapshot_local_managed(&source, &destination, &entry_kind).await?;
            destination.canonicalize()?.display().to_string()
        };

        let sha256 = match request.sha256 {
            Some(value) if !value.trim().is_empty() => Some(value),
            _ if location.is_local() => {
                remote::sha256_local_path(expand_tilde(&replica_path), entry_kind.clone()).await?
            }
            _ => None,
        };
        let provenance = if request.provenance.is_null() {
            json!({
                "source_path": raw_path,
                "source_location_id": location.id,
                "storage_mode": mode.as_str(),
            })
        } else {
            let mut provenance = request.provenance;
            if let Some(obj) = provenance.as_object_mut() {
                obj.entry("source_path").or_insert_with(|| json!(raw_path));
                obj.entry("source_location_id")
                    .or_insert_with(|| json!(location.id));
                obj.entry("storage_mode")
                    .or_insert_with(|| json!(mode.as_str()));
            }
            provenance
        };
        let now = now_ms();
        let version = AssetVersion {
            id: version_id.clone(),
            asset_id: asset.id.clone(),
            version: version_number,
            entry_kind: entry_kind.clone(),
            file_count: profile.file_count,
            total_bytes: profile.total_bytes,
            sha256,
            profile: profile_to_value(&profile),
            provenance,
            notes: clean_opt(request.notes),
            created_at: now,
        };
        self.storage.insert_version(&version).await?;
        let existing_replicas = self.storage.list_replicas_for_version(&version_id).await?;
        let replica = AssetReplica {
            id: uuid::Uuid::new_v4().to_string(),
            version_id: version_id.clone(),
            location_id: location.id.clone(),
            path: replica_path,
            storage_mode: mode,
            status: ReplicaStatus::Available,
            is_primary: existing_replicas.is_empty(),
            verified_at: Some(now),
            created_at: now,
        };
        self.storage.insert_replica(&replica).await?;

        // Lineage parents (direct ids or datalake refs).
        let mut parent_ids = request.parent_version_ids.clone();
        for parent_ref in &request.parent_refs {
            let resolved = self.resolve_ref(parent_ref).await?;
            if let Some(version) = resolved.version {
                parent_ids.push(version.id);
            }
        }
        for parent_id in &parent_ids {
            let parent_id = parent_id.trim();
            if parent_id.is_empty() {
                continue;
            }
            let parent_version_id = if self.storage.get_version(parent_id).await?.is_some() {
                parent_id.to_owned()
            } else {
                self.resolve_ref(parent_id)
                    .await?
                    .version
                    .map(|v| v.id)
                    .ok_or_else(|| Error::NotFound(format!("parent version `{parent_id}`")))?
            };
            self.storage
                .add_lineage(&version_id, &parent_version_id)
                .await?;
        }

        asset.latest_version = version_number;
        asset.updated_at = now;
        let tokens = self
            .build_search_doc(
                &asset,
                &self.storage.list_versions(&asset.id).await?,
                &self.storage.list_replicas_for_asset(&asset.id).await?,
            )
            .await?;
        self.storage.update_asset(&asset, &tokens).await?;

        let logical_uri = self.logical_uri(&asset.id);
        Ok(RegisterResult {
            asset,
            version,
            replica,
            namespace,
            warehouse,
            logical_uri,
            created_asset,
            created_version: true,
        })
    }

    // ── inspection & search ──────────────────────────────────────────
    pub async fn inspect_asset(
        &self,
        reference: &str,
        version_selector: Option<&str>,
    ) -> Result<AssetDetail> {
        let resolved = match self.resolve_version_ref(reference, version_selector).await {
            Ok(resolved) => resolved,
            Err(err) => {
                // An asset id can point at a soft-deleted row: inspect reports
                // it with its `deleted_at` rather than hiding it, so the GUI
                // can offer undrop.
                let raw = reference
                    .trim()
                    .strip_prefix("datalake://")
                    .unwrap_or(reference.trim());
                let id_part = raw.split('@').next().unwrap_or(raw);
                let Some(asset) = self.storage.get_asset(id_part).await? else {
                    return Err(err);
                };
                if asset.deleted_at.is_none() {
                    return Err(err);
                }
                let namespace = self
                    .storage
                    .get_namespace(&asset.namespace_id)
                    .await?
                    .ok_or_else(|| Error::NotFound("asset namespace".into()))?;
                let version = if asset.latest_version > 0 {
                    self.storage
                        .get_version_by_number(&asset.id, asset.latest_version)
                        .await?
                } else {
                    None
                };
                ResolvedVersion {
                    logical_uri: self.logical_uri(&asset.id),
                    asset,
                    namespace,
                    version,
                    tag: None,
                }
            }
        };
        let asset = resolved.asset;
        let logical_uri = self.logical_uri(&asset.id);
        let warehouse = self
            .storage
            .get_warehouse(&asset.warehouse_id)
            .await?
            .ok_or_else(|| Error::NotFound("asset warehouse".into()))?;
        let versions = self.storage.list_versions(&asset.id).await?;
        let tags = self.storage.list_tags(&asset.id).await?;
        let replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
        let locations = self.storage.list_locations().await?;
        let loc_map: HashMap<String, StorageLocation> =
            locations.into_iter().map(|l| (l.id.clone(), l)).collect();
        let replicas: Vec<ReplicaInfo> = replicas
            .into_iter()
            .map(|replica| {
                let location = loc_map.get(&replica.location_id);
                ReplicaInfo {
                    location_name: location
                        .map(|l| l.name.clone())
                        .unwrap_or_else(|| replica.location_id.clone()),
                    location_kind: location.map(|l| l.kind).unwrap_or(LocationKind::SshServer),
                    ssh_host: location.and_then(|l| l.ssh_host.clone()),
                    network_zone: location.and_then(|l| l.network_zone.clone()),
                    scheduler: location.and_then(|l| l.scheduler.clone()),
                    reachable: location
                        .and_then(|l| l.last_reachable_at)
                        .is_some_and(|t| t > 0)
                        || location.is_some_and(|l| l.is_local()),
                    replica,
                }
            })
            .collect();
        // Lineage summarised over all versions of this asset.
        let mut lineage_parents = Vec::new();
        let mut lineage_children = Vec::new();
        for version in &versions {
            for parent in self.storage.parents_of(&version.id).await? {
                if !lineage_parents.contains(&parent) {
                    lineage_parents.push(parent);
                }
            }
            for child in self.storage.children_of(&version.id).await? {
                if !lineage_children.contains(&child) {
                    lineage_children.push(child);
                }
            }
        }
        Ok(AssetDetail {
            asset,
            namespace: resolved.namespace,
            warehouse,
            logical_uri,
            versions,
            tags,
            replicas,
            lineage_parents,
            lineage_children,
        })
    }

    pub async fn search(&self, query: &SearchQuery) -> Result<Vec<AssetSummary>> {
        let assets = self.storage.list_assets(query.include_deleted).await?;
        let namespaces = self.storage.list_all_namespaces().await?;
        let namespaces_by_id: HashMap<&str, &Namespace> =
            namespaces.iter().map(|n| (n.id.as_str(), n)).collect();
        let locations = self.storage.list_locations().await?;
        let locations_by_id: HashMap<&str, &StorageLocation> =
            locations.iter().map(|l| (l.id.as_str(), l)).collect();
        let query_tokens = crate::search::query_tokens(&query.query);
        let namespace_filter = clean_opt(query.namespace.clone());
        let location_filter = clean_opt(query.location_id.clone());
        let zone_filter = clean_opt(query.network_zone.clone());
        let kind_filter = clean_opt(query.kind.clone());
        let format_filter = clean_opt(query.format.clone());
        let tag_filter = clean_opt(query.tag.clone());
        let wiki_filter = clean_opt(query.wiki_entry_id.clone());
        let limit = query.limit.unwrap_or(50).clamp(1, 200);
        let mut scored: Vec<AssetSummary> = Vec::new();

        for asset in assets {
            let namespace = namespaces_by_id.get(asset.namespace_id.as_str());
            if let Some(filter) = namespace_filter.as_deref() {
                let full = namespace.map(|n| n.full_name.as_str()).unwrap_or("");
                if full != filter && !full.starts_with(&format!("{filter}.")) {
                    continue;
                }
            }
            if let Some(filter) = kind_filter.as_deref()
                && !asset.kind.eq_ignore_ascii_case(filter)
            {
                continue;
            }
            if let Some(filter) = format_filter.as_deref()
                && !asset.format.eq_ignore_ascii_case(filter)
            {
                continue;
            }
            if let Some(filter) = wiki_filter.as_deref()
                && !asset.wiki_entry_ids.iter().any(|id| id == filter)
            {
                continue;
            }
            let asset_tags = self.storage.list_tags(&asset.id).await?;
            if let Some(filter) = tag_filter.as_deref() {
                let tag_match = asset_tags.iter().any(|t| t.tag_name == filter)
                    || asset.tags.iter().any(|t| t == filter);
                if !tag_match {
                    continue;
                }
            }
            let replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
            let mut asset_location_ids = Vec::new();
            let mut asset_zones = Vec::new();
            for replica in &replicas {
                if !asset_location_ids.contains(&replica.location_id) {
                    asset_location_ids.push(replica.location_id.clone());
                }
                if let Some(loc) = locations_by_id.get(replica.location_id.as_str()) {
                    if let Some(zone) = &loc.network_zone
                        && !asset_zones.contains(zone)
                    {
                        asset_zones.push(zone.clone());
                    }
                }
            }
            if let Some(filter) = location_filter.as_deref() {
                let matches = asset_location_ids.iter().any(|id| {
                    id == filter
                        || locations_by_id
                            .get(id.as_str())
                            .is_some_and(|l| l.name.eq_ignore_ascii_case(filter))
                });
                if !matches {
                    continue;
                }
            }
            if let Some(filter) = zone_filter.as_deref()
                && !asset_zones.iter().any(|z| z.eq_ignore_ascii_case(filter))
            {
                continue;
            }
            // Score against all searchable components (metadata + profiles +
            // locations). The stored `search_tokens` column is kept in sync
            // for external inspection.
            let doc = self
                .storage
                .search_tokens(&asset.id)
                .await?
                .unwrap_or_default();
            let doc_tokens = tokenize(&doc);
            let score = if query_tokens.is_empty() {
                1.0
            } else {
                let counts = term_counts(&doc);
                let mut score = 0.0;
                let mut all_present = true;
                for token in &query_tokens {
                    let tf = counts.get(token).copied().unwrap_or(0);
                    if tf == 0 {
                        all_present = false;
                        break;
                    }
                    score += 1.0 + (tf as f64).ln();
                }
                if !all_present {
                    continue;
                }
                let title_lower = asset.title.to_lowercase();
                if title_lower.contains(&query.query.trim().to_lowercase()) {
                    score += 2.0;
                }
                score / (1.0 + (doc_tokens.len() as f64).sqrt() * 0.02)
            };
            scored.push(AssetSummary {
                id: asset.id.clone(),
                warehouse_id: asset.warehouse_id.clone(),
                namespace_id: asset.namespace_id.clone(),
                namespace: namespace.map(|n| n.full_name.clone()).unwrap_or_default(),
                slug: asset.slug.clone(),
                title: asset.title.clone(),
                kind: asset.kind.clone(),
                format: asset.format.clone(),
                description: asset.description.clone(),
                tags: asset.tags.clone(),
                bib_citekeys: asset.bib_citekeys.clone(),
                wiki_entry_ids: asset.wiki_entry_ids.clone(),
                latest_version: asset.latest_version,
                deleted_at: asset.deleted_at,
                logical_uri: self.logical_uri(&asset.id),
                created_at: asset.created_at,
                updated_at: asset.updated_at,
                locations: asset_location_ids,
                network_zones: asset_zones,
                score,
            });
        }
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        scored.truncate(limit);
        Ok(scored)
    }

    pub async fn patch_asset(&self, reference: &str, patch: AssetPatch) -> Result<DataAsset> {
        let mut asset = self.resolve_asset(reference).await?;
        if let Some(title) = patch.title {
            if title.trim().is_empty() {
                return Err(Error::InvalidInput("asset title is empty".into()));
            }
            asset.title = title.trim().to_owned();
        }
        if let Some(kind) = patch.kind {
            asset.kind = kind.trim().to_owned();
        }
        if let Some(format) = patch.format {
            asset.format = format.trim().to_owned();
        }
        if let Some(description) = patch.description {
            asset.description = description;
        }
        if let Some(tags) = patch.tags {
            asset.tags = normalize_tags(&tags);
        }
        if let Some(citekeys) = patch.bib_citekeys {
            asset.bib_citekeys = normalize_list(&citekeys);
        }
        if let Some(entries) = patch.wiki_entry_ids {
            asset.wiki_entry_ids = normalize_list(&entries);
        }
        asset.updated_at = now_ms();
        let versions = self.storage.list_versions(&asset.id).await?;
        let replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
        let tokens = self.build_search_doc(&asset, &versions, &replicas).await?;
        self.storage.update_asset(&asset, &tokens).await?;
        Ok(asset)
    }

    pub async fn bind_wiki_entry(&self, reference: &str, entry_id: &str) -> Result<DataAsset> {
        let entry_id = entry_id.trim();
        if entry_id.is_empty() {
            return Err(Error::InvalidInput("wiki entry id is empty".into()));
        }
        let asset = self.resolve_asset(reference).await?;
        let mut ids = asset.wiki_entry_ids.clone();
        if !ids.iter().any(|id| id == entry_id) {
            ids.push(entry_id.to_owned());
        }
        self.patch_asset(
            &asset.id,
            AssetPatch {
                wiki_entry_ids: Some(ids),
                ..Default::default()
            },
        )
        .await
    }

    pub async fn unbind_wiki_entry(&self, reference: &str, entry_id: &str) -> Result<DataAsset> {
        let asset = self.resolve_asset(reference).await?;
        let ids: Vec<String> = asset
            .wiki_entry_ids
            .iter()
            .filter(|id| *id != entry_id.trim())
            .cloned()
            .collect();
        self.patch_asset(
            &asset.id,
            AssetPatch {
                wiki_entry_ids: Some(ids),
                ..Default::default()
            },
        )
        .await
    }

    pub async fn assets_for_wiki_entry(&self, entry_id: &str) -> Result<Vec<AssetSummary>> {
        self.search(&SearchQuery {
            wiki_entry_id: Some(entry_id.to_owned()),
            limit: Some(200),
            ..Default::default()
        })
        .await
    }

    pub async fn soft_delete_asset(&self, reference: &str) -> Result<DataAsset> {
        let asset = self.resolve_asset(reference).await?;
        let conn = self.storage.get_asset(&asset.id).await?;
        let mut asset = conn.ok_or_else(|| Error::NotFound(format!("asset `{}`", asset.id)))?;
        if asset.deleted_at.is_none() {
            asset.deleted_at = Some(now_ms());
            asset.updated_at = now_ms();
            let versions = self.storage.list_versions(&asset.id).await?;
            let replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
            let tokens = self.build_search_doc(&asset, &versions, &replicas).await?;
            self.storage.update_asset(&asset, &tokens).await?;
        }
        Ok(asset)
    }

    pub async fn undrop_asset(&self, reference: &str) -> Result<DataAsset> {
        let asset = match self.resolve_ref(reference).await {
            Ok(resolved) => resolved.asset,
            Err(_) => self
                .storage
                .get_asset(reference)
                .await?
                .ok_or_else(|| Error::NotFound(format!("asset `{reference}`")))?,
        };
        let mut asset = self
            .storage
            .get_asset(&asset.id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("asset `{}`", asset.id)))?;
        if asset.deleted_at.is_some() {
            asset.deleted_at = None;
            asset.updated_at = now_ms();
            let versions = self.storage.list_versions(&asset.id).await?;
            let replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
            let tokens = self.build_search_doc(&asset, &versions, &replicas).await?;
            self.storage.update_asset(&asset, &tokens).await?;
        }
        Ok(asset)
    }

    async fn build_search_doc(
        &self,
        asset: &DataAsset,
        versions: &[AssetVersion],
        replicas: &[AssetReplica],
    ) -> Result<String> {
        let namespace = self
            .storage
            .get_namespace(&asset.namespace_id)
            .await?
            .map(|ns| ns.full_name)
            .unwrap_or_default();
        let mut parts = vec![
            asset.title.clone(),
            asset.slug.clone(),
            namespace,
            asset.kind.clone(),
            asset.format.clone(),
            asset.description.clone(),
            asset.tags.join(" "),
            asset.bib_citekeys.join(" "),
        ];
        for version in versions {
            parts.push(version.notes.clone().unwrap_or_default());
            if let Some(file) = version.profile.get("header_file").and_then(Value::as_str) {
                parts.push(file.to_owned());
            }
            if let Some(files) = version.profile.get("files").and_then(Value::as_array) {
                for file in files {
                    if let Some(path) = file.get("path").and_then(Value::as_str) {
                        parts.push(path.to_owned());
                    }
                }
            }
            if let Some(headers) = version.profile.get("headers").and_then(Value::as_array) {
                for header in headers {
                    match header.as_str() {
                        Some(name) => parts.push(name.to_owned()),
                        None => parts.push(header.to_string()),
                    }
                }
            }
            if let Some(sample) = version
                .profile
                .get("header_sample")
                .and_then(Value::as_array)
            {
                for line in sample {
                    if let Some(text) = line.as_str() {
                        parts.push(text.to_owned());
                    }
                }
            }
            parts.push(version.provenance.to_string());
        }
        let locations = self.storage.list_locations().await?;
        let map: HashMap<&str, &StorageLocation> =
            locations.iter().map(|l| (l.id.as_str(), l)).collect();
        for replica in replicas {
            if let Some(loc) = map.get(replica.location_id.as_str()) {
                parts.push(loc.name.clone());
                if let Some(zone) = &loc.network_zone {
                    parts.push(zone.clone());
                }
            }
        }
        Ok(index_text(&parts.join("\n")))
    }

    // ── tags ─────────────────────────────────────────────────────────
    pub async fn set_tag(
        &self,
        reference: &str,
        tag_name: &str,
        version_ref: &str,
    ) -> Result<AssetTag> {
        let tag_name = tag_name.trim();
        if tag_name.is_empty() || tag_name.contains(char::is_whitespace) {
            return Err(Error::InvalidInput(
                "tag name is empty or contains whitespace".into(),
            ));
        }
        let resolved = self.resolve_asset(reference).await?;
        let version = self
            .resolve_asset_version(&resolved.id, version_ref)
            .await?;
        let tag = AssetTag {
            asset_id: resolved.id,
            tag_name: tag_name.to_owned(),
            version_id: version.id,
            updated_at: now_ms(),
        };
        self.storage.set_tag(&tag).await?;
        Ok(tag)
    }

    pub async fn remove_tag(&self, reference: &str, tag_name: &str) -> Result<bool> {
        let asset = self.resolve_asset(reference).await?;
        self.storage.delete_tag(&asset.id, tag_name.trim()).await
    }

    async fn resolve_asset_version(
        &self,
        asset_id: &str,
        version_ref: &str,
    ) -> Result<AssetVersion> {
        let selector = version_ref.trim();
        if let Some(version) = self.storage.get_version(selector).await? {
            if version.asset_id == asset_id {
                return Ok(version);
            }
        }
        let asset = self
            .storage
            .get_asset(asset_id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("asset `{asset_id}`")))?;
        let selector = selector.strip_prefix("datalake://").unwrap_or(selector);
        let selector = selector
            .rsplit_once('@')
            .map(|(_, s)| s)
            .unwrap_or(selector);
        resolve_version_selector(&self.storage, &asset, selector)
            .await?
            .ok_or_else(|| Error::NotFound(format!("version `{version_ref}`")))
    }

    // ── replicas & sync ──────────────────────────────────────────────
    pub async fn sync_replica(
        &self,
        version_id: &str,
        request: SyncRequest,
    ) -> Result<AssetReplica> {
        let version = self
            .storage
            .get_version(version_id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("version `{version_id}`")))?;
        let replicas = self.storage.list_replicas_for_version(version_id).await?;
        let source = match request
            .source_replica_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(id) => replicas
                .iter()
                .find(|r| r.id == id)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("source replica `{id}`")))?,
            None => replicas
                .iter()
                .find(|r| r.is_primary && r.status == ReplicaStatus::Available)
                .or_else(|| {
                    replicas
                        .iter()
                        .find(|r| r.status == ReplicaStatus::Available)
                })
                .cloned()
                .ok_or_else(|| Error::Conflict("version has no available source replica".into()))?,
        };
        let source_location = self.get_location(&source.location_id).await?;
        let target_location = self
            .get_location(request.target_location_id.trim())
            .await
            .map_err(|_| Error::NotFound(format!("location `{}`", request.target_location_id)))?;
        let target_path = request.target_path.trim().to_owned();
        if target_path.is_empty() {
            return Err(Error::InvalidInput("target_path is empty".into()));
        }
        let mode = request
            .storage_mode
            .unwrap_or(if target_location.is_local() {
                StorageMode::Managed
            } else {
                StorageMode::Linked
            });
        let entry_kind = version
            .profile
            .get("entry_kind")
            .and_then(Value::as_str)
            .unwrap_or("directory")
            .to_owned();
        // Skip a no-op self copy.
        if source.location_id == target_location.id {
            let source_path = if source_location.is_local() {
                expand_tilde(&source.path)
                    .canonicalize()
                    .unwrap_or_else(|_| expand_tilde(&source.path))
                    .display()
                    .to_string()
            } else {
                source.path.clone()
            };
            if source_path == target_path {
                return self.verify_replica(&source.id).await;
            }
        }
        rsync_replica(
            &self.tools,
            &source_location,
            &source.path,
            &target_location,
            &target_path,
            &entry_kind,
            mode,
        )
        .await?;
        // Refresh profile metadata from the new local/remote path when cheap.
        let now = now_ms();
        let path_for_record = if target_location.is_local() {
            expand_tilde(&target_path)
                .canonicalize()
                .unwrap_or_else(|_| expand_tilde(&target_path))
                .display()
                .to_string()
        } else {
            target_path.clone()
        };
        let replica = if let Some(mut existing) = self
            .storage
            .find_replica(version_id, &target_location.id, &path_for_record)
            .await?
        {
            existing.status = ReplicaStatus::Available;
            existing.verified_at = Some(now);
            existing.storage_mode = mode;
            self.storage.insert_replica(&existing).await?;
            existing
        } else {
            let existing_replicas = self.storage.list_replicas_for_version(version_id).await?;
            let replica = AssetReplica {
                id: uuid::Uuid::new_v4().to_string(),
                version_id: version_id.to_owned(),
                location_id: target_location.id,
                path: path_for_record,
                storage_mode: mode,
                status: ReplicaStatus::Available,
                is_primary: existing_replicas.is_empty(),
                verified_at: Some(now),
                created_at: now,
            };
            self.storage
                .insert_replica(&replica)
                .await
                .map_err(|_| Error::Conflict("replica path already registered".into()))?;
            replica
        };
        let asset = self
            .storage
            .get_asset(&version.asset_id)
            .await?
            .ok_or_else(|| Error::NotFound("asset".into()))?;
        let versions = self.storage.list_versions(&asset.id).await?;
        let all_replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
        let tokens = self
            .build_search_doc(&asset, &versions, &all_replicas)
            .await?;
        self.storage
            .update_asset_search_tokens(&asset.id, &tokens)
            .await?;
        Ok(replica)
    }

    pub async fn verify_replica(&self, replica_id: &str) -> Result<AssetReplica> {
        let mut replica = self
            .storage
            .get_replica(replica_id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("replica `{replica_id}`")))?;
        let location = self.get_location(&replica.location_id).await?;
        let exists = remote::verify_remote_replica_exists(&self.tools, &location, &replica.path)
            .await
            .unwrap_or(false);
        let now = now_ms();
        replica.status = if exists {
            ReplicaStatus::Available
        } else {
            ReplicaStatus::Missing
        };
        replica.verified_at = Some(now);
        self.storage
            .update_replica_status(&replica.id, replica.status, replica.verified_at)
            .await?;
        Ok(replica)
    }

    pub async fn set_primary_replica(&self, replica_id: &str) -> Result<AssetReplica> {
        let replica = self
            .storage
            .get_replica(replica_id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("replica `{replica_id}`")))?;
        self.storage.set_primary(&replica.id).await?;
        Ok(self
            .storage
            .get_replica(&replica.id)
            .await?
            .unwrap_or(replica))
    }

    // ── lineage ──────────────────────────────────────────────────────
    pub async fn lineage(
        &self,
        reference: &str,
        version_selector: Option<&str>,
    ) -> Result<LineageGraph> {
        let resolved = self
            .resolve_version_ref(reference, version_selector)
            .await?;
        let version_id = resolved.version.map(|v| v.id);
        let all_edges = self.storage.all_lineage().await?;
        let mut nodes = Vec::new();
        let mut seen_versions = HashSet::new();
        // Collect versions reachable from this asset and connected edges.
        let mut queue: VecDeque<String> = VecDeque::new();
        if let Some(id) = version_id.clone() {
            queue.push_back(id);
        }
        let mut ancestors = Vec::new();
        let mut descendants = Vec::new();
        let mut visited_anc = HashSet::new();
        let mut visited_desc = HashSet::new();
        if let Some(start) = version_id.as_deref() {
            let mut stack = vec![start.to_owned()];
            while let Some(current) = stack.pop() {
                for parent in self.storage.parents_of(&current).await? {
                    if visited_anc.insert(parent.clone()) {
                        ancestors.push(parent.clone());
                        stack.push(parent);
                    }
                }
            }
            let mut stack = vec![start.to_owned()];
            while let Some(current) = stack.pop() {
                for child in self.storage.children_of(&current).await? {
                    if visited_desc.insert(child.clone()) {
                        descendants.push(child.clone());
                        stack.push(child);
                    }
                }
            }
        }
        while let Some(current) = queue.pop_front() {
            if !seen_versions.insert(current.clone()) {
                continue;
            }
            if let Some(version) = self.storage.get_version(&current).await? {
                if let Some(asset) = self.storage.get_asset(&version.asset_id).await? {
                    nodes.push(json!({
                        "version_id": version.id,
                        "asset_id": asset.id,
                        "asset_title": asset.title,
                        "slug": asset.slug,
                        "version": version.version,
                        "logical_uri": format!("datalake://{}", asset.id),
                        "deleted": asset.deleted_at.is_some(),
                    }));
                }
            }
            for edge in &all_edges {
                if edge.child_version_id == current {
                    queue.push_back(edge.parent_version_id.clone());
                }
                if edge.parent_version_id == current {
                    queue.push_back(edge.child_version_id.clone());
                }
            }
        }
        let relevant_edges: Vec<LineageEdge> = all_edges
            .into_iter()
            .filter(|edge| {
                seen_versions.contains(&edge.child_version_id)
                    || seen_versions.contains(&edge.parent_version_id)
            })
            .collect();
        Ok(LineageGraph {
            asset_id: resolved.asset.id,
            version_id,
            nodes,
            edges: relevant_edges,
            ancestors,
            descendants,
        })
    }

    // ── files & preview ──────────────────────────────────────────────
    pub async fn files(&self, reference: &str, version_selector: Option<&str>) -> Result<Value> {
        let resolved = self
            .resolve_version_ref(reference, version_selector)
            .await?;
        let version = resolved
            .version
            .ok_or_else(|| Error::NotFound("asset has no versions".into()))?;
        Ok(version.profile)
    }

    pub async fn read_file(
        &self,
        reference: &str,
        version_selector: Option<&str>,
        relative_path: &str,
        max_bytes: usize,
    ) -> Result<FilePreview> {
        let resolved = self
            .resolve_version_ref(reference, version_selector)
            .await?;
        let version = resolved
            .version
            .ok_or_else(|| Error::NotFound("asset has no versions".into()))?;
        let replicas = self.storage.list_replicas_for_version(&version.id).await?;
        let locations = self.storage.list_locations().await?;
        let local_ids: HashSet<String> = locations
            .iter()
            .filter(|l| l.is_local())
            .map(|l| l.id.clone())
            .collect();
        let replica = replicas
            .iter()
            .find(|r| local_ids.contains(&r.location_id) && r.status == ReplicaStatus::Available)
            .or_else(|| replicas.iter().find(|r| local_ids.contains(&r.location_id)))
            .ok_or_else(|| {
                Error::NotFound("no local replica is available for preview (use sync first)".into())
            })?;
        let root = expand_tilde(&replica.path);
        let entry_kind = version
            .profile
            .get("entry_kind")
            .and_then(Value::as_str)
            .unwrap_or("directory");
        let full_path = if entry_kind == "file" || root.is_file() {
            if !relative_path.trim().is_empty()
                && relative_path.trim() != root.file_name().and_then(|n| n.to_str()).unwrap_or("")
            {
                return Err(Error::InvalidInput(
                    "a file entry accepts an empty path or its file name".into(),
                ));
            }
            root.clone()
        } else {
            let rel = relative_path.trim().trim_start_matches('/');
            if rel.is_empty() {
                return Err(Error::InvalidInput("relative file path is empty".into()));
            }
            let candidate = root.join(rel);
            let canonical_root = root.canonicalize()?;
            let canonical = candidate
                .canonicalize()
                .map_err(|_| Error::NotFound(format!("file `{rel}` not found in replica")))?;
            if !canonical.starts_with(&canonical_root) {
                return Err(Error::InvalidInput(
                    "path escapes the replica directory".into(),
                ));
            }
            canonical
        };
        let meta = std::fs::metadata(&full_path)?;
        if !meta.is_file() {
            return Err(Error::InvalidInput(format!(
                "`{}` is not a regular file",
                full_path.display()
            )));
        }
        let limit = max_bytes.clamp(1, 4 * 1024 * 1024);
        let truncated = meta.len() as usize > limit;
        use std::io::Read;
        let mut file = std::fs::File::open(&full_path)?;
        let mut buffer = vec![0u8; limit.min(meta.len() as usize)];
        let mut read = 0usize;
        while read < buffer.len() {
            let n = file.read(&mut buffer[read..])?;
            if n == 0 {
                break;
            }
            read += n;
        }
        buffer.truncate(read);
        let content = String::from_utf8_lossy(&buffer).into_owned();
        Ok(FilePreview {
            asset_id: resolved.asset.id,
            version: version.version,
            location_id: replica.location_id.clone(),
            path: full_path.display().to_string(),
            size: meta.len() as i64,
            sha256: None,
            content,
            truncated,
        })
    }

    /// Local absolute path for the preferred local replica of a version, if any.
    pub async fn local_replica_path(
        &self,
        reference: &str,
        version_selector: Option<&str>,
    ) -> Result<Option<(AssetReplica, String)>> {
        let resolved = self
            .resolve_version_ref(reference, version_selector)
            .await?;
        let Some(version) = resolved.version else {
            return Ok(None);
        };
        let replicas = self.storage.list_replicas_for_version(&version.id).await?;
        let local_ids: HashSet<String> = self
            .storage
            .list_locations()
            .await?
            .into_iter()
            .filter(|l| l.is_local())
            .map(|l| l.id)
            .collect();
        Ok(replicas.into_iter().find_map(|replica| {
            if local_ids.contains(&replica.location_id)
                && replica.status == ReplicaStatus::Available
            {
                let path = expand_tilde(&replica.path).display().to_string();
                Some((replica, path))
            } else {
                None
            }
        }))
    }

    /// All replicas of the resolved version, with location metadata.
    pub async fn version_replicas(
        &self,
        reference: &str,
        version_selector: Option<&str>,
    ) -> Result<(ResolvedVersion, Vec<ReplicaInfo>)> {
        let resolved = self
            .resolve_version_ref(reference, version_selector)
            .await?;
        let Some(version) = resolved.version.as_ref() else {
            return Ok((resolved, Vec::new()));
        };
        let locations: HashMap<String, StorageLocation> = self
            .storage
            .list_locations()
            .await?
            .into_iter()
            .map(|l| (l.id.clone(), l))
            .collect();
        let replicas = self
            .storage
            .list_replicas_for_version(&version.id)
            .await?
            .into_iter()
            .map(|replica| {
                let location = locations.get(&replica.location_id);
                ReplicaInfo {
                    location_name: location
                        .map(|l| l.name.clone())
                        .unwrap_or_else(|| replica.location_id.clone()),
                    location_kind: location.map(|l| l.kind).unwrap_or(LocationKind::SshServer),
                    ssh_host: location.and_then(|l| l.ssh_host.clone()),
                    network_zone: location.and_then(|l| l.network_zone.clone()),
                    scheduler: location.and_then(|l| l.scheduler.clone()),
                    reachable: location.is_some_and(|l| l.is_local())
                        || location
                            .and_then(|l| l.last_reachable_at)
                            .is_some_and(|t| t > 0),
                    replica,
                }
            })
            .collect();
        Ok((resolved, replicas))
    }

    pub async fn update_asset_search_index(&self, reference: &str) -> Result<()> {
        let asset = self.resolve_asset(reference).await?;
        let versions = self.storage.list_versions(&asset.id).await?;
        let replicas = self.storage.list_replicas_for_asset(&asset.id).await?;
        let tokens = self.build_search_doc(&asset, &versions, &replicas).await?;
        self.storage
            .update_asset_search_tokens(&asset.id, &tokens)
            .await
    }

    pub async fn version_by_id(&self, version_id: &str) -> Result<AssetVersion> {
        self.storage
            .get_version(version_id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("version `{version_id}`")))
    }

    pub async fn replica_by_id(&self, replica_id: &str) -> Result<AssetReplica> {
        self.storage
            .get_replica(replica_id)
            .await?
            .ok_or_else(|| Error::NotFound(format!("replica `{replica_id}`")))
    }

    pub async fn replica_with_location(&self, replica_id: &str) -> Result<ReplicaInfo> {
        let replica = self.replica_by_id(replica_id).await?;
        let location = self.get_location(&replica.location_id).await?;
        Ok(ReplicaInfo {
            location_name: location.name.clone(),
            location_kind: location.kind,
            ssh_host: location.ssh_host.clone(),
            network_zone: location.network_zone.clone(),
            scheduler: location.scheduler.clone(),
            reachable: location.is_local() || location.last_reachable_at.is_some_and(|t| t > 0),
            replica,
        })
    }
}

async fn resolve_version_selector(
    storage: &DataLakeStorage,
    asset: &DataAsset,
    selector: &str,
) -> Result<Option<AssetVersion>> {
    let selector = selector.trim();
    if selector.is_empty() || selector == "latest" {
        return if asset.latest_version <= 0 {
            Ok(None)
        } else {
            storage
                .get_version_by_number(&asset.id, asset.latest_version)
                .await
        };
    }
    if let Some(rest) = selector.strip_prefix('v')
        && !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_digit())
    {
        let number: i64 = rest
            .parse()
            .map_err(|_| Error::InvalidInput(format!("invalid version selector `{selector}`")))?;
        return storage
            .get_version_by_number(&asset.id, number)
            .await?
            .map(Some)
            .ok_or_else(|| {
                Error::NotFound(format!("asset `{}` has no version v{number}", asset.id))
            });
    }
    if let Some(tag) = storage.get_tag(&asset.id, selector).await? {
        return storage
            .get_version(&tag.version_id)
            .await?
            .map(Some)
            .ok_or_else(|| {
                Error::NotFound(format!("tag `{selector}` points to a missing version"))
            });
    }
    if let Some(version) = storage.get_version(selector).await?
        && version.asset_id == asset.id
    {
        return Ok(Some(version));
    }
    Err(Error::NotFound(format!(
        "version or tag `{selector}` not found on asset `{}`",
        asset.id
    )))
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for tag in tags {
        let tag = tag.trim();
        if !tag.is_empty() && !out.iter().any(|existing: &String| existing == tag) {
            out.push(tag.to_owned());
        }
    }
    out
}

fn normalize_list(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if !value.is_empty() && !out.iter().any(|existing: &String| existing == value) {
            out.push(value.to_owned());
        }
    }
    out
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

// Silence unused import (Sha256 is exposed for consumers computing digests).
#[allow(dead_code)]
fn _sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}
