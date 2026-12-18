//! Turso-backed persistence for the data lake (`datalake.db`).

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::Mutex;
use turso::{Connection, Value as SqlValue};

use crate::error::{Error, Result};
use crate::types::{
    AssetReplica, AssetTag, AssetVersion, DataAsset, LineageEdge, LocationKind, Namespace,
    ReplicaStatus, StorageLocation, StorageMode, Warehouse, WarehouseInput,
};

const SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS dl_locations (
    id                   TEXT PRIMARY KEY NOT NULL,
    name                 TEXT NOT NULL UNIQUE,
    kind                 TEXT NOT NULL,
    ssh_host             TEXT,
    network_zone         TEXT,
    scheduler            TEXT,
    default_scratch_root TEXT,
    notes                TEXT NOT NULL DEFAULT '',
    last_reachable_at    INTEGER,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS dl_warehouses (
    id              TEXT PRIMARY KEY NOT NULL,
    location_id     TEXT NOT NULL,
    name            TEXT NOT NULL UNIQUE,
    slug            TEXT NOT NULL UNIQUE,
    storage_mode    TEXT NOT NULL,
    root_path       TEXT NOT NULL,
    retention_secs  INTEGER NOT NULL DEFAULT 604800,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE(location_id, root_path)
);

CREATE TABLE IF NOT EXISTS dl_namespaces (
    id              TEXT PRIMARY KEY NOT NULL,
    warehouse_id    TEXT NOT NULL,
    full_name       TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE(warehouse_id, full_name)
);

CREATE TABLE IF NOT EXISTS dl_assets (
    id                  TEXT PRIMARY KEY NOT NULL,
    warehouse_id        TEXT NOT NULL,
    namespace_id        TEXT NOT NULL,
    slug                TEXT NOT NULL,
    title               TEXT NOT NULL,
    kind                TEXT NOT NULL,
    format              TEXT NOT NULL,
    description         TEXT NOT NULL DEFAULT '',
    tags_json           TEXT NOT NULL DEFAULT '[]',
    bib_citekeys_json   TEXT NOT NULL DEFAULT '[]',
    wiki_entry_ids_json TEXT NOT NULL DEFAULT '[]',
    search_tokens       TEXT NOT NULL DEFAULT '',
    latest_version      INTEGER NOT NULL DEFAULT 0,
    deleted_at          INTEGER,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    UNIQUE(namespace_id, slug)
);
CREATE INDEX IF NOT EXISTS idx_dl_assets_namespace ON dl_assets(namespace_id);
CREATE INDEX IF NOT EXISTS idx_dl_assets_warehouse ON dl_assets(warehouse_id);
CREATE INDEX IF NOT EXISTS idx_dl_assets_deleted ON dl_assets(deleted_at);

CREATE TABLE IF NOT EXISTS dl_versions (
    id              TEXT PRIMARY KEY NOT NULL,
    asset_id        TEXT NOT NULL,
    version         INTEGER NOT NULL,
    entry_kind      TEXT NOT NULL,
    file_count      INTEGER NOT NULL DEFAULT 0,
    total_bytes     INTEGER NOT NULL DEFAULT 0,
    sha256          TEXT,
    profile_json    TEXT NOT NULL DEFAULT '{}',
    provenance_json TEXT NOT NULL DEFAULT '{}',
    notes           TEXT,
    created_at      INTEGER NOT NULL,
    UNIQUE(asset_id, version)
);
CREATE INDEX IF NOT EXISTS idx_dl_versions_asset ON dl_versions(asset_id);

CREATE TABLE IF NOT EXISTS dl_replicas (
    id              TEXT PRIMARY KEY NOT NULL,
    version_id      TEXT NOT NULL,
    location_id     TEXT NOT NULL,
    path            TEXT NOT NULL,
    storage_mode    TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'available',
    is_primary      INTEGER NOT NULL DEFAULT 0,
    verified_at     INTEGER,
    created_at      INTEGER NOT NULL,
    UNIQUE(version_id, location_id, path)
);
CREATE INDEX IF NOT EXISTS idx_dl_replicas_version ON dl_replicas(version_id);
CREATE INDEX IF NOT EXISTS idx_dl_replicas_location ON dl_replicas(location_id);

CREATE TABLE IF NOT EXISTS dl_tags (
    asset_id        TEXT NOT NULL,
    tag_name        TEXT NOT NULL,
    version_id      TEXT NOT NULL,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (asset_id, tag_name)
);

CREATE TABLE IF NOT EXISTS dl_lineage (
    child_version_id  TEXT NOT NULL,
    parent_version_id TEXT NOT NULL,
    PRIMARY KEY (child_version_id, parent_version_id)
);
";

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn sql_text(value: Option<&str>) -> SqlValue {
    match value {
        Some(text) => SqlValue::Text(text.to_owned()),
        None => SqlValue::Null,
    }
}

fn text(row: &turso::Row, index: usize) -> Result<String> {
    match row.get_value(index)? {
        SqlValue::Text(v) => Ok(v),
        SqlValue::Null => Ok(String::new()),
        other => Err(Error::Database(turso::Error::ConversionFailure(format!(
            "expected text at column {index}, got {other:?}"
        )))),
    }
}

fn opt_text(row: &turso::Row, index: usize) -> Result<Option<String>> {
    match row.get_value(index)? {
        SqlValue::Text(v) => Ok(Some(v)),
        SqlValue::Null => Ok(None),
        other => Err(Error::Database(turso::Error::ConversionFailure(format!(
            "expected text at column {index}, got {other:?}"
        )))),
    }
}

fn integer(row: &turso::Row, index: usize) -> Result<i64> {
    match row.get_value(index)? {
        SqlValue::Integer(v) => Ok(v),
        SqlValue::Null => Ok(0),
        other => Err(Error::Database(turso::Error::ConversionFailure(format!(
            "expected integer at column {index}, got {other:?}"
        )))),
    }
}

fn opt_integer(row: &turso::Row, index: usize) -> Result<Option<i64>> {
    match row.get_value(index)? {
        SqlValue::Integer(v) => Ok(Some(v)),
        SqlValue::Null => Ok(None),
        other => Err(Error::Database(turso::Error::ConversionFailure(format!(
            "expected integer at column {index}, got {other:?}"
        )))),
    }
}

fn parse_json_array(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn parse_json_value(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| serde_json::json!({}))
}

fn decode_location(row: &turso::Row) -> Result<StorageLocation> {
    let kind_raw = text(row, 2)?;
    Ok(StorageLocation {
        id: text(row, 0)?,
        name: text(row, 1)?,
        kind: LocationKind::parse(&kind_raw).unwrap_or(LocationKind::SshServer),
        ssh_host: opt_text(row, 3)?,
        network_zone: opt_text(row, 4)?,
        scheduler: opt_text(row, 5)?,
        default_scratch_root: opt_text(row, 6)?,
        notes: text(row, 7)?,
        last_reachable_at: opt_integer(row, 8)?,
        created_at: integer(row, 9)?,
        updated_at: integer(row, 10)?,
    })
}

const LOCATION_COLS: &str = "id, name, kind, ssh_host, network_zone, scheduler, default_scratch_root, notes, last_reachable_at, created_at, updated_at";

fn decode_warehouse(row: &turso::Row) -> Result<Warehouse> {
    let mode = text(row, 4)?;
    Ok(Warehouse {
        id: text(row, 0)?,
        location_id: text(row, 1)?,
        name: text(row, 2)?,
        slug: text(row, 3)?,
        storage_mode: StorageMode::parse(&mode).unwrap_or(StorageMode::Managed),
        root_path: text(row, 5)?,
        retention_secs: integer(row, 6)?,
        created_at: integer(row, 7)?,
        updated_at: integer(row, 8)?,
    })
}

const WAREHOUSE_COLS: &str =
    "id, location_id, name, slug, storage_mode, root_path, retention_secs, created_at, updated_at";

fn decode_namespace(row: &turso::Row) -> Result<Namespace> {
    Ok(Namespace {
        id: text(row, 0)?,
        warehouse_id: text(row, 1)?,
        full_name: text(row, 2)?,
        description: text(row, 3)?,
        created_at: integer(row, 4)?,
        updated_at: integer(row, 5)?,
    })
}

const NAMESPACE_COLS: &str = "id, warehouse_id, full_name, description, created_at, updated_at";

fn decode_asset(row: &turso::Row) -> Result<DataAsset> {
    Ok(DataAsset {
        id: text(row, 0)?,
        warehouse_id: text(row, 1)?,
        namespace_id: text(row, 2)?,
        slug: text(row, 3)?,
        title: text(row, 4)?,
        kind: text(row, 5)?,
        format: text(row, 6)?,
        description: text(row, 7)?,
        tags: parse_json_array(&text(row, 8)?),
        bib_citekeys: parse_json_array(&text(row, 9)?),
        wiki_entry_ids: parse_json_array(&text(row, 10)?),
        latest_version: integer(row, 11)?,
        deleted_at: opt_integer(row, 12)?,
        created_at: integer(row, 13)?,
        updated_at: integer(row, 14)?,
    })
}

const ASSET_COLS: &str = "id, warehouse_id, namespace_id, slug, title, kind, format, description, tags_json, bib_citekeys_json, wiki_entry_ids_json, latest_version, deleted_at, created_at, updated_at";

fn decode_version(row: &turso::Row) -> Result<AssetVersion> {
    Ok(AssetVersion {
        id: text(row, 0)?,
        asset_id: text(row, 1)?,
        version: integer(row, 2)?,
        entry_kind: text(row, 3)?,
        file_count: integer(row, 4)?,
        total_bytes: integer(row, 5)?,
        sha256: opt_text(row, 6)?,
        profile: parse_json_value(&text(row, 7)?),
        provenance: parse_json_value(&text(row, 8)?),
        notes: opt_text(row, 9)?,
        created_at: integer(row, 10)?,
    })
}

const VERSION_COLS: &str = "id, asset_id, version, entry_kind, file_count, total_bytes, sha256, profile_json, provenance_json, notes, created_at";

fn decode_replica(row: &turso::Row) -> Result<AssetReplica> {
    let mode = text(row, 4)?;
    let status = text(row, 5)?;
    Ok(AssetReplica {
        id: text(row, 0)?,
        version_id: text(row, 1)?,
        location_id: text(row, 2)?,
        path: text(row, 3)?,
        storage_mode: StorageMode::parse(&mode).unwrap_or(StorageMode::Linked),
        status: ReplicaStatus::parse(&status).unwrap_or(ReplicaStatus::Available),
        is_primary: integer(row, 6)? != 0,
        verified_at: opt_integer(row, 7)?,
        created_at: integer(row, 8)?,
    })
}

const REPLICA_COLS: &str =
    "id, version_id, location_id, path, storage_mode, status, is_primary, verified_at, created_at";

fn decode_tag(row: &turso::Row) -> Result<AssetTag> {
    Ok(AssetTag {
        asset_id: text(row, 0)?,
        tag_name: text(row, 1)?,
        version_id: text(row, 2)?,
        updated_at: integer(row, 3)?,
    })
}

pub struct DataLakeStorage {
    conn: Arc<Mutex<Connection>>,
}

impl DataLakeStorage {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let path_str = path.to_string_lossy().to_string();
        if path_str != ":memory:" {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
        }
        let mut builder = turso::Builder::new_local(&path_str);
        if path_str != ":memory:" {
            builder = builder.experimental_multiprocess_wal(true);
        }
        let db = builder.build().await?;
        {
            let init = db.connect()?;
            if path_str != ":memory:" {
                init.pragma_update("busy_timeout", 5000).await?;
            }
            init.execute_batch(SCHEMA_SQL).await?;
        }
        let conn = db.connect()?;
        if path_str != ":memory:" {
            conn.pragma_update("busy_timeout", 5000).await?;
        }
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.ensure_local_location().await?;
        Ok(store)
    }

    pub async fn open_in_memory() -> Result<Self> {
        Self::open(":memory:").await
    }

    async fn ensure_local_location(&self) -> Result<()> {
        if self.get_location("local").await?.is_none() {
            let now = now_ms();
            let conn = self.conn.lock().await;
            conn.execute(
                &format!(
                    "INSERT OR IGNORE INTO dl_locations ({LOCATION_COLS}) VALUES (?1, ?2, ?3, NULL, NULL, NULL, NULL, '', ?4, ?5, ?5)"
                ),
                turso::params!["local", "This machine", "local", now, now],
            )
            .await?;
        }
        Ok(())
    }

    // ── locations ────────────────────────────────────────────────────
    pub async fn list_locations(&self) -> Result<Vec<StorageLocation>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(&format!("SELECT {LOCATION_COLS} FROM dl_locations ORDER BY id = 'local' DESC, name COLLATE NOCASE"), ())
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_location(&row)?);
        }
        Ok(out)
    }

    pub async fn get_location(&self, id: &str) -> Result<Option<StorageLocation>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {LOCATION_COLS} FROM dl_locations WHERE id = ?1 OR name = ?1"),
                [id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_location(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn get_location_by_id(&self, id: &str) -> Result<Option<StorageLocation>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {LOCATION_COLS} FROM dl_locations WHERE id = ?1"),
                [id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_location(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn insert_location(&self, location: &StorageLocation) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            &format!(
                "INSERT INTO dl_locations ({LOCATION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
            ),
            turso::params![
                location.id.clone(),
                location.name.clone(),
                location.kind.as_str(),
                sql_text(location.ssh_host.as_deref()),
                sql_text(location.network_zone.as_deref()),
                sql_text(location.scheduler.as_deref()),
                sql_text(location.default_scratch_root.as_deref()),
                location.notes.clone(),
                location.last_reachable_at.map(SqlValue::Integer).unwrap_or(SqlValue::Null),
                location.created_at,
                location.updated_at,
            ],
        )
        .await
        .map_err(map_conflict("location"))?;
        Ok(())
    }

    pub async fn update_location(&self, location: &StorageLocation) -> Result<()> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "UPDATE dl_locations SET name = ?2, kind = ?3, ssh_host = ?4, network_zone = ?5, scheduler = ?6, default_scratch_root = ?7, notes = ?8, last_reachable_at = ?9, updated_at = ?10 WHERE id = ?1",
                turso::params![
                    location.id.clone(),
                    location.name.clone(),
                    location.kind.as_str(),
                    sql_text(location.ssh_host.as_deref()),
                    sql_text(location.network_zone.as_deref()),
                    sql_text(location.scheduler.as_deref()),
                    sql_text(location.default_scratch_root.as_deref()),
                    location.notes.clone(),
                    location.last_reachable_at.map(SqlValue::Integer).unwrap_or(SqlValue::Null),
                    location.updated_at,
                ],
            )
            .await
            .map_err(map_conflict("location"))?;
        if changed == 0 {
            return Err(Error::NotFound(format!("location `{}`", location.id)));
        }
        Ok(())
    }

    pub async fn touch_location(&self, id: &str, reachable_at: i64) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE dl_locations SET last_reachable_at = ?2, updated_at = ?2 WHERE id = ?1",
            turso::params![id, reachable_at],
        )
        .await?;
        Ok(())
    }

    pub async fn delete_location(&self, id: &str) -> Result<()> {
        if id == "local" {
            return Err(Error::Conflict(
                "the built-in local location cannot be deleted".into(),
            ));
        }
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM dl_warehouses WHERE location_id = ?1",
                [id],
            )
            .await?;
        let count = match rows.next().await? {
            Some(row) => integer(&row, 0)?,
            None => 0,
        };
        if count > 0 {
            return Err(Error::Conflict(
                "location is still used by a warehouse".into(),
            ));
        }
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM dl_replicas WHERE location_id = ?1",
                [id],
            )
            .await?;
        let count = match rows.next().await? {
            Some(row) => integer(&row, 0)?,
            None => 0,
        };
        if count > 0 {
            return Err(Error::Conflict(
                "location is still referenced by a replica".into(),
            ));
        }
        let changed = conn
            .execute("DELETE FROM dl_locations WHERE id = ?1", [id])
            .await?;
        if changed == 0 {
            return Err(Error::NotFound(format!("location `{id}`")));
        }
        Ok(())
    }

    // ── warehouses ───────────────────────────────────────────────────
    pub async fn list_warehouses(&self) -> Result<Vec<Warehouse>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {WAREHOUSE_COLS} FROM dl_warehouses ORDER BY name COLLATE NOCASE"),
                (),
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_warehouse(&row)?);
        }
        Ok(out)
    }

    pub async fn get_warehouse(&self, reference: &str) -> Result<Option<Warehouse>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {WAREHOUSE_COLS} FROM dl_warehouses WHERE id = ?1 OR slug = ?1 OR name = ?1"),
                [reference],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_warehouse(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn insert_warehouse(&self, warehouse: &Warehouse) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            &format!(
                "INSERT INTO dl_warehouses ({WAREHOUSE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
            ),
            turso::params![
                warehouse.id.clone(),
                warehouse.location_id.clone(),
                warehouse.name.clone(),
                warehouse.slug.clone(),
                warehouse.storage_mode.as_str(),
                warehouse.root_path.clone(),
                warehouse.retention_secs,
                warehouse.created_at,
                warehouse.updated_at,
            ],
        )
        .await
        .map_err(map_conflict("warehouse"))?;
        Ok(())
    }

    pub async fn delete_warehouse(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM dl_assets WHERE warehouse_id = ?1",
                [id],
            )
            .await?;
        let assets = match rows.next().await? {
            Some(row) => integer(&row, 0)?,
            None => 0,
        };
        if assets > 0 {
            return Err(Error::Conflict("warehouse still contains assets".into()));
        }
        conn.execute("DELETE FROM dl_namespaces WHERE warehouse_id = ?1", [id])
            .await?;
        let changed = conn
            .execute("DELETE FROM dl_warehouses WHERE id = ?1", [id])
            .await?;
        if changed == 0 {
            return Err(Error::NotFound(format!("warehouse `{id}`")));
        }
        Ok(())
    }

    // ── namespaces ───────────────────────────────────────────────────
    pub async fn list_namespaces(&self, warehouse_id: &str) -> Result<Vec<Namespace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {NAMESPACE_COLS} FROM dl_namespaces WHERE warehouse_id = ?1 ORDER BY full_name COLLATE NOCASE"),
                [warehouse_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_namespace(&row)?);
        }
        Ok(out)
    }

    pub async fn list_all_namespaces(&self) -> Result<Vec<Namespace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {NAMESPACE_COLS} FROM dl_namespaces ORDER BY full_name COLLATE NOCASE"
                ),
                (),
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_namespace(&row)?);
        }
        Ok(out)
    }

    pub async fn get_namespace(&self, id: &str) -> Result<Option<Namespace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {NAMESPACE_COLS} FROM dl_namespaces WHERE id = ?1"),
                [id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_namespace(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn find_namespace(
        &self,
        warehouse_id: &str,
        full_name: &str,
    ) -> Result<Option<Namespace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {NAMESPACE_COLS} FROM dl_namespaces WHERE warehouse_id = ?1 AND full_name = ?2"),
                [warehouse_id, full_name],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_namespace(&row)?)),
            None => Ok(None),
        }
    }

    /// Find a namespace by full name across warehouses, preferring the
    /// default warehouse when ambiguous.
    pub async fn find_namespace_any(
        &self,
        full_name: &str,
    ) -> Result<Option<(Warehouse, Namespace)>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT n.id, n.warehouse_id, n.full_name, n.description, n.created_at, n.updated_at, \
                        w.id, w.location_id, w.name, w.slug, w.storage_mode, w.root_path, w.retention_secs, w.created_at, w.updated_at \
                 FROM dl_namespaces n JOIN dl_warehouses w ON w.id = n.warehouse_id \
                 WHERE n.full_name = ?1 ORDER BY w.slug = 'default' DESC, w.name COLLATE NOCASE LIMIT 1",
                [full_name],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        let ns = Namespace {
            id: text(&row, 0)?,
            warehouse_id: text(&row, 1)?,
            full_name: text(&row, 2)?,
            description: text(&row, 3)?,
            created_at: integer(&row, 4)?,
            updated_at: integer(&row, 5)?,
        };
        let mode = text(&row, 10)?;
        let wh = Warehouse {
            id: text(&row, 6)?,
            location_id: text(&row, 7)?,
            name: text(&row, 8)?,
            slug: text(&row, 9)?,
            storage_mode: StorageMode::parse(&mode).unwrap_or(StorageMode::Managed),
            root_path: text(&row, 11)?,
            retention_secs: integer(&row, 12)?,
            created_at: integer(&row, 13)?,
            updated_at: integer(&row, 14)?,
        };
        Ok(Some((wh, ns)))
    }

    pub async fn insert_namespace(&self, namespace: &Namespace) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            &format!(
                "INSERT INTO dl_namespaces ({NAMESPACE_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
            ),
            turso::params![
                namespace.id.clone(),
                namespace.warehouse_id.clone(),
                namespace.full_name.clone(),
                namespace.description.clone(),
                namespace.created_at,
                namespace.updated_at,
            ],
        )
        .await
        .map_err(map_conflict("namespace"))?;
        Ok(())
    }

    pub async fn delete_namespace(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM dl_assets WHERE namespace_id = ?1",
                [id],
            )
            .await?;
        let assets = match rows.next().await? {
            Some(row) => integer(&row, 0)?,
            None => 0,
        };
        if assets > 0 {
            return Err(Error::Conflict("namespace still contains assets".into()));
        }
        let changed = conn
            .execute("DELETE FROM dl_namespaces WHERE id = ?1", [id])
            .await?;
        if changed == 0 {
            return Err(Error::NotFound(format!("namespace `{id}`")));
        }
        Ok(())
    }

    // ── assets ───────────────────────────────────────────────────────
    pub async fn insert_asset(&self, asset: &DataAsset, search_tokens: &str) -> Result<()> {
        let tags = serde_json::to_string(&asset.tags)?;
        let bib = serde_json::to_string(&asset.bib_citekeys)?;
        let wiki = serde_json::to_string(&asset.wiki_entry_ids)?;
        let conn = self.conn.lock().await;
        conn.execute(
            &format!(
                "INSERT INTO dl_assets ({ASSET_COLS}, search_tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
            ),
            turso::params![
                asset.id.clone(),
                asset.warehouse_id.clone(),
                asset.namespace_id.clone(),
                asset.slug.clone(),
                asset.title.clone(),
                asset.kind.clone(),
                asset.format.clone(),
                asset.description.clone(),
                tags,
                bib,
                wiki,
                asset.latest_version,
                asset.deleted_at.map(SqlValue::Integer).unwrap_or(SqlValue::Null),
                asset.created_at,
                asset.updated_at,
                search_tokens.to_owned(),
            ],
        )
        .await
        .map_err(map_conflict("asset"))?;
        Ok(())
    }

    pub async fn update_asset(&self, asset: &DataAsset, search_tokens: &str) -> Result<()> {
        let tags = serde_json::to_string(&asset.tags)?;
        let bib = serde_json::to_string(&asset.bib_citekeys)?;
        let wiki = serde_json::to_string(&asset.wiki_entry_ids)?;
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "UPDATE dl_assets SET title = ?2, kind = ?3, format = ?4, description = ?5, tags_json = ?6, bib_citekeys_json = ?7, wiki_entry_ids_json = ?8, search_tokens = ?9, latest_version = ?10, deleted_at = ?11, updated_at = ?12 WHERE id = ?1",
                turso::params![
                    asset.id.clone(),
                    asset.title.clone(),
                    asset.kind.clone(),
                    asset.format.clone(),
                    asset.description.clone(),
                    tags,
                    bib,
                    wiki,
                    search_tokens.to_owned(),
                    asset.latest_version,
                    asset.deleted_at.map(SqlValue::Integer).unwrap_or(SqlValue::Null),
                    asset.updated_at,
                ],
            )
            .await
            .map_err(map_conflict("asset"))?;
        if changed == 0 {
            return Err(Error::NotFound(format!("asset `{}`", asset.id)));
        }
        Ok(())
    }

    pub async fn get_asset(&self, id: &str) -> Result<Option<DataAsset>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {ASSET_COLS} FROM dl_assets WHERE id = ?1"),
                [id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_asset(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn find_asset_by_slug(
        &self,
        namespace_id: &str,
        slug: &str,
    ) -> Result<Option<DataAsset>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {ASSET_COLS} FROM dl_assets WHERE namespace_id = ?1 AND slug = ?2"
                ),
                [namespace_id, slug],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_asset(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn list_assets(&self, include_deleted: bool) -> Result<Vec<DataAsset>> {
        let conn = self.conn.lock().await;
        let sql = if include_deleted {
            format!("SELECT {ASSET_COLS} FROM dl_assets ORDER BY updated_at DESC, id")
        } else {
            format!(
                "SELECT {ASSET_COLS} FROM dl_assets WHERE deleted_at IS NULL ORDER BY updated_at DESC, id"
            )
        };
        let mut rows = conn.query(&sql, ()).await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_asset(&row)?);
        }
        Ok(out)
    }

    pub async fn search_tokens(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query("SELECT search_tokens FROM dl_assets WHERE id = ?1", [id])
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(text(&row, 0)?)),
            None => Ok(None),
        }
    }

    pub async fn update_asset_search_tokens(&self, id: &str, tokens: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE dl_assets SET search_tokens = ?2 WHERE id = ?1",
            [id, tokens],
        )
        .await?;
        Ok(())
    }

    // ── versions ─────────────────────────────────────────────────────
    pub async fn insert_version(&self, version: &AssetVersion) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            &format!(
                "INSERT INTO dl_versions ({VERSION_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
            ),
            turso::params![
                version.id.clone(),
                version.asset_id.clone(),
                version.version,
                version.entry_kind.clone(),
                version.file_count,
                version.total_bytes,
                sql_text(version.sha256.as_deref()),
                serde_json::to_string(&version.profile)?,
                serde_json::to_string(&version.provenance)?,
                sql_text(version.notes.as_deref()),
                version.created_at,
            ],
        )
        .await
        .map_err(map_conflict("version"))?;
        Ok(())
    }

    pub async fn get_version(&self, id: &str) -> Result<Option<AssetVersion>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {VERSION_COLS} FROM dl_versions WHERE id = ?1"),
                [id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_version(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn get_version_by_number(
        &self,
        asset_id: &str,
        version: i64,
    ) -> Result<Option<AssetVersion>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {VERSION_COLS} FROM dl_versions WHERE asset_id = ?1 AND version = ?2"
                ),
                turso::params![asset_id, version],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_version(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn list_versions(&self, asset_id: &str) -> Result<Vec<AssetVersion>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {VERSION_COLS} FROM dl_versions WHERE asset_id = ?1 ORDER BY version DESC"),
                [asset_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_version(&row)?);
        }
        Ok(out)
    }

    // ── replicas ─────────────────────────────────────────────────────
    pub async fn insert_replica(&self, replica: &AssetReplica) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO dl_replicas ({REPLICA_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
            ),
            turso::params![
                replica.id.clone(),
                replica.version_id.clone(),
                replica.location_id.clone(),
                replica.path.clone(),
                replica.storage_mode.as_str(),
                replica.status.as_str(),
                if replica.is_primary { 1 } else { 0 },
                replica.verified_at.map(SqlValue::Integer).unwrap_or(SqlValue::Null),
                replica.created_at,
            ],
        )
        .await
        .map_err(map_conflict("replica"))?;
        Ok(())
    }

    pub async fn get_replica(&self, id: &str) -> Result<Option<AssetReplica>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {REPLICA_COLS} FROM dl_replicas WHERE id = ?1"),
                [id],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_replica(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn find_replica(
        &self,
        version_id: &str,
        location_id: &str,
        path: &str,
    ) -> Result<Option<AssetReplica>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!("SELECT {REPLICA_COLS} FROM dl_replicas WHERE version_id = ?1 AND location_id = ?2 AND path = ?3"),
                [version_id, location_id, path],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_replica(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn list_replicas_for_version(&self, version_id: &str) -> Result<Vec<AssetReplica>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                &format!(
                    "SELECT {REPLICA_COLS} FROM dl_replicas WHERE version_id = ?1 ORDER BY is_primary DESC, created_at ASC"
                ),
                [version_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_replica(&row)?);
        }
        Ok(out)
    }

    pub async fn list_replicas_for_asset(&self, asset_id: &str) -> Result<Vec<AssetReplica>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT r.id, r.version_id, r.location_id, r.path, r.storage_mode, r.status, r.is_primary, r.verified_at, r.created_at \
                 FROM dl_replicas r JOIN dl_versions v ON v.id = r.version_id \
                 WHERE v.asset_id = ?1 ORDER BY v.version DESC, r.is_primary DESC, r.created_at ASC",
                [asset_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_replica(&row)?);
        }
        Ok(out)
    }

    pub async fn update_replica_status(
        &self,
        id: &str,
        status: ReplicaStatus,
        verified_at: Option<i64>,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "UPDATE dl_replicas SET status = ?2, verified_at = ?3 WHERE id = ?1",
                turso::params![
                    id,
                    status.as_str(),
                    verified_at.map(SqlValue::Integer).unwrap_or(SqlValue::Null)
                ],
            )
            .await?;
        if changed == 0 {
            return Err(Error::NotFound(format!("replica `{id}`")));
        }
        Ok(())
    }

    pub async fn clear_primary(&self, version_id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE dl_replicas SET is_primary = 0 WHERE version_id = ?1",
            [version_id],
        )
        .await?;
        Ok(())
    }

    pub async fn set_primary(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE dl_replicas SET is_primary = CASE WHEN id = ?1 THEN 1 ELSE 0 END WHERE version_id = (SELECT version_id FROM dl_replicas WHERE id = ?1)",
            [id],
        )
        .await?;
        Ok(())
    }

    // ── tags ─────────────────────────────────────────────────────────
    pub async fn set_tag(&self, tag: &AssetTag) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT OR REPLACE INTO dl_tags (asset_id, tag_name, version_id, updated_at) VALUES (?1, ?2, ?3, ?4)",
            turso::params![
                tag.asset_id.clone(),
                tag.tag_name.clone(),
                tag.version_id.clone(),
                tag.updated_at
            ],
        )
        .await?;
        Ok(())
    }

    pub async fn get_tag(&self, asset_id: &str, tag_name: &str) -> Result<Option<AssetTag>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT asset_id, tag_name, version_id, updated_at FROM dl_tags WHERE asset_id = ?1 AND tag_name = ?2",
                [asset_id, tag_name],
            )
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(decode_tag(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn list_tags(&self, asset_id: &str) -> Result<Vec<AssetTag>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT asset_id, tag_name, version_id, updated_at FROM dl_tags WHERE asset_id = ?1 ORDER BY tag_name",
                [asset_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(decode_tag(&row)?);
        }
        Ok(out)
    }

    pub async fn delete_tag(&self, asset_id: &str, tag_name: &str) -> Result<bool> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "DELETE FROM dl_tags WHERE asset_id = ?1 AND tag_name = ?2",
                [asset_id, tag_name],
            )
            .await?;
        Ok(changed > 0)
    }

    // ── lineage ──────────────────────────────────────────────────────
    pub async fn add_lineage(&self, child_version_id: &str, parent_version_id: &str) -> Result<()> {
        if child_version_id == parent_version_id {
            return Err(Error::InvalidInput(
                "a version cannot descend from itself".into(),
            ));
        }
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT OR IGNORE INTO dl_lineage (child_version_id, parent_version_id) VALUES (?1, ?2)",
            [child_version_id, parent_version_id],
        )
        .await?;
        Ok(())
    }

    pub async fn parents_of(&self, version_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT parent_version_id FROM dl_lineage WHERE child_version_id = ?1",
                [version_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(text(&row, 0)?);
        }
        Ok(out)
    }

    pub async fn children_of(&self, version_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT child_version_id FROM dl_lineage WHERE parent_version_id = ?1",
                [version_id],
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(text(&row, 0)?);
        }
        Ok(out)
    }

    pub async fn all_lineage(&self) -> Result<Vec<LineageEdge>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT l.child_version_id, l.parent_version_id, cv.asset_id, pv.asset_id \
                 FROM dl_lineage l \
                 LEFT JOIN dl_versions cv ON cv.id = l.child_version_id \
                 LEFT JOIN dl_versions pv ON pv.id = l.parent_version_id \
                 ORDER BY l.child_version_id, l.parent_version_id",
                (),
            )
            .await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(LineageEdge {
                child_version_id: text(&row, 0)?,
                parent_version_id: text(&row, 1)?,
                child_asset_id: opt_text(&row, 2)?,
                parent_asset_id: opt_text(&row, 3)?,
            });
        }
        Ok(out)
    }
}

fn map_conflict(entity: &'static str) -> impl FnOnce(turso::Error) -> Error {
    move |err| {
        let message = err.to_string().to_lowercase();
        if message.contains("unique") || message.contains("constraint") {
            Error::Conflict(format!(
                "{entity} already exists or conflicts with an existing row: {err}"
            ))
        } else {
            Error::Database(err)
        }
    }
}

impl From<WarehouseInput> for Warehouse {
    fn from(input: WarehouseInput) -> Self {
        let now = now_ms();
        let slug = input.slug.unwrap_or_else(|| slugify(&input.name));
        Self {
            id: input.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            location_id: input.location_id,
            name: input.name,
            slug,
            storage_mode: input.storage_mode,
            root_path: input.root_path,
            retention_secs: input.retention_secs,
            created_at: now,
            updated_at: now,
        }
    }
}

pub fn slugify(raw: &str) -> String {
    let mut slug = String::new();
    for c in raw.trim().chars() {
        let c = if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
            c
        } else {
            '-'
        };
        if c == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(c);
    }
    let edge = |c: char| c == '-' || c == '.';
    let slug = slug.trim_matches(edge);
    if slug.is_empty() {
        "asset".to_owned()
    } else {
        slug.to_owned()
    }
}
