use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationKind {
    Local,
    SshServer,
    HpcCluster,
}

impl LocationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::SshServer => "ssh_server",
            Self::HpcCluster => "hpc_cluster",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "local" => Some(Self::Local),
            "ssh_server" | "ssh" => Some(Self::SshServer),
            "hpc_cluster" | "hpc" => Some(Self::HpcCluster),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageLocation {
    pub id: String,
    pub name: String,
    pub kind: LocationKind,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub network_zone: Option<String>,
    #[serde(default)]
    pub scheduler: Option<String>,
    #[serde(default)]
    pub default_scratch_root: Option<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub last_reachable_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl StorageLocation {
    pub fn is_local(&self) -> bool {
        self.id == "local" || self.kind == LocationKind::Local
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_location_kind")]
    pub kind: LocationKind,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub network_zone: Option<String>,
    #[serde(default)]
    pub scheduler: Option<String>,
    #[serde(default)]
    pub default_scratch_root: Option<String>,
    #[serde(default)]
    pub notes: String,
}

fn default_location_kind() -> LocationKind {
    LocationKind::SshServer
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocationPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<LocationKind>,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub network_zone: Option<String>,
    #[serde(default)]
    pub scheduler: Option<String>,
    #[serde(default)]
    pub default_scratch_root: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageMode {
    Managed,
    Linked,
}

impl StorageMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::Linked => "linked",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "managed" => Some(Self::Managed),
            "linked" => Some(Self::Linked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warehouse {
    pub id: String,
    pub location_id: String,
    pub name: String,
    pub slug: String,
    pub storage_mode: StorageMode,
    pub root_path: String,
    pub retention_secs: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarehouseInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default = "default_local_location")]
    pub location_id: String,
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default = "default_managed_mode")]
    pub storage_mode: StorageMode,
    pub root_path: String,
    #[serde(default = "default_retention")]
    pub retention_secs: i64,
}

fn default_local_location() -> String {
    "local".to_owned()
}
fn default_managed_mode() -> StorageMode {
    StorageMode::Managed
}
fn default_retention() -> i64 {
    604800
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Namespace {
    pub id: String,
    pub warehouse_id: String,
    pub full_name: String,
    #[serde(default)]
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamespaceInput {
    #[serde(default)]
    pub id: Option<String>,
    pub full_name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAsset {
    pub id: String,
    pub warehouse_id: String,
    pub namespace_id: String,
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub format: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub bib_citekeys: Vec<String>,
    #[serde(default)]
    pub wiki_entry_ids: Vec<String>,
    pub latest_version: i64,
    #[serde(default)]
    pub deleted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetVersion {
    pub id: String,
    pub asset_id: String,
    pub version: i64,
    pub entry_kind: String,
    pub file_count: i64,
    pub total_bytes: i64,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub profile: Value,
    #[serde(default)]
    pub provenance: Value,
    #[serde(default)]
    pub notes: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplicaStatus {
    Available,
    Syncing,
    Stale,
    Missing,
}

impl ReplicaStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Syncing => "syncing",
            Self::Stale => "stale",
            Self::Missing => "missing",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "available" => Some(Self::Available),
            "syncing" => Some(Self::Syncing),
            "stale" => Some(Self::Stale),
            "missing" => Some(Self::Missing),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetReplica {
    pub id: String,
    pub version_id: String,
    pub location_id: String,
    pub path: String,
    pub storage_mode: StorageMode,
    pub status: ReplicaStatus,
    pub is_primary: bool,
    #[serde(default)]
    pub verified_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetTag {
    pub asset_id: String,
    pub tag_name: String,
    pub version_id: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplicaInfo {
    #[serde(flatten)]
    pub replica: AssetReplica,
    pub location_name: String,
    pub location_kind: LocationKind,
    pub ssh_host: Option<String>,
    pub network_zone: Option<String>,
    pub scheduler: Option<String>,
    pub reachable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetSummary {
    pub id: String,
    pub warehouse_id: String,
    pub namespace_id: String,
    pub namespace: String,
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub format: String,
    pub description: String,
    pub tags: Vec<String>,
    pub bib_citekeys: Vec<String>,
    pub wiki_entry_ids: Vec<String>,
    pub latest_version: i64,
    pub deleted_at: Option<i64>,
    pub logical_uri: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub locations: Vec<String>,
    #[serde(default)]
    pub network_zones: Vec<String>,
    #[serde(default)]
    pub score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub query: String,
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
    pub include_deleted: bool,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetDetail {
    pub asset: DataAsset,
    pub namespace: Namespace,
    pub warehouse: Warehouse,
    pub logical_uri: String,
    pub versions: Vec<AssetVersion>,
    pub tags: Vec<AssetTag>,
    pub replicas: Vec<ReplicaInfo>,
    #[serde(default)]
    pub lineage_parents: Vec<String>,
    #[serde(default)]
    pub lineage_children: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineageGraph {
    pub asset_id: String,
    pub version_id: Option<String>,
    pub nodes: Vec<Value>,
    pub edges: Vec<LineageEdge>,
    #[serde(default)]
    pub ancestors: Vec<String>,
    #[serde(default)]
    pub descendants: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineageEdge {
    pub child_version_id: String,
    pub parent_version_id: String,
    pub child_asset_id: Option<String>,
    pub parent_asset_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedVersion {
    pub asset: DataAsset,
    pub namespace: Namespace,
    pub version: Option<AssetVersion>,
    pub tag: Option<String>,
    pub logical_uri: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RegisterRequest {
    #[serde(default)]
    pub warehouse_id: Option<String>,
    #[serde(default)]
    pub warehouse: Option<String>,
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub namespace_description: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_asset_kind")]
    pub kind: String,
    #[serde(default = "default_asset_format")]
    pub format: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub bib_citekeys: Vec<String>,
    #[serde(default)]
    pub wiki_entry_ids: Vec<String>,
    /// Existing asset id/slug/URI to add a new version to.
    #[serde(default)]
    pub asset_ref: Option<String>,
    /// `local` / `ssh_server` / `hpc_cluster` location id. Defaults to `local`.
    #[serde(default)]
    pub location_id: Option<String>,
    /// Path on the selected location. Local paths are expanded relative to `~`.
    pub path: String,
    #[serde(default)]
    pub storage_mode: Option<StorageMode>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub provenance: Value,
    #[serde(default)]
    pub parent_version_ids: Vec<String>,
    #[serde(default)]
    pub parent_refs: Vec<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

fn default_asset_kind() -> String {
    "dataset".to_owned()
}
fn default_asset_format() -> String {
    "files".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterResult {
    pub asset: DataAsset,
    pub version: AssetVersion,
    pub replica: AssetReplica,
    pub namespace: Namespace,
    pub warehouse: Warehouse,
    pub logical_uri: String,
    pub created_asset: bool,
    pub created_version: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncRequest {
    /// Source replica id. When omitted the version's primary / available replica is used.
    #[serde(default)]
    pub source_replica_id: Option<String>,
    pub target_location_id: String,
    pub target_path: String,
    /// Defaults to `linked` for remote targets and `managed` for local targets.
    #[serde(default)]
    pub storage_mode: Option<StorageMode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProbeResult {
    pub reachable: bool,
    pub last_reachable_at: Option<i64>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub profile: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteFileEntry {
    pub path: String,
    pub bytes: i64,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PathProfile {
    pub entry_kind: String,
    pub exists: bool,
    pub file_count: i64,
    pub total_bytes: i64,
    pub files: Vec<RemoteFileEntry>,
    #[serde(default)]
    pub headers: Option<Vec<String>>,
    #[serde(default)]
    pub header_sample: Option<Vec<String>>,
    #[serde(default)]
    pub header_file: Option<String>,
    #[serde(default)]
    pub truncated: bool,
}

impl PathProfile {
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub bib_citekeys: Option<Vec<String>>,
    #[serde(default)]
    pub wiki_entry_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreview {
    pub asset_id: String,
    pub version: i64,
    pub location_id: String,
    pub path: String,
    pub size: i64,
    pub sha256: Option<String>,
    pub content: String,
    pub truncated: bool,
}
