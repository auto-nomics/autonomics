use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use reqwest::{Client, header, multipart};
use serde_json::Value;
use turso::{Connection, IntoParams, Row};

use local_fs::LocalStore;

use crate::error::{OpengwasError, Result};
use crate::types::*;

const BASE_URL: &str = "https://api.opengwas.io/api";

/// Default file name for the persistent gwasinfo turso cache.
const CACHE_FILE_NAME: &str = "gwasinfo.sqlite";

/// Environment variable overriding the on-disk cache directory.
const CACHE_DIR_ENV: &str = "OPENGWAS_CACHE_DIR";

/// Resolve the default on-disk cache directory.
///
/// Priority:
/// 1. `OPENGWAS_CACHE_DIR` environment variable (if set and non-empty).
/// 2. `$HOME/.cache/opengwas` (XDG-style).
/// 3. `std::env::temp_dir()/opengwas` (last-resort fallback).
fn default_cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var(CACHE_DIR_ENV) {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache").join("opengwas");
    }
    std::env::temp_dir().join("opengwas")
}

// ---------------------------------------------------------------------------
// turso helper: Row → GwasInfo
// ---------------------------------------------------------------------------

fn row_to_gwasinfo(row: &Row) -> turso::Result<GwasInfo> {
    Ok(GwasInfo {
        id: row.get(0)?,
        trait_: row.get(1)?,
        build: row.get(2)?,
        group_name: row.get(3)?,
        category: row.get(4)?,
        subcategory: row.get(5)?,
        population: row.get(6)?,
        sex: row.get(7)?,
        author: row.get(8)?,
        nsnp: row.get(9)?,
        sample_size: row.get(10)?,
        year: row.get(11)?,
        ontology: row.get(12)?,
        unit: row.get(13)?,
        ncase: row.get(14)?,
        ncontrol: row.get(15)?,
        study_design: row.get(16)?,
        covariates: row.get(17)?,
        coverage: row.get(18)?,
        qc_prior_to_upload: row.get(19)?,
        imputation_panel: row.get(20)?,
        beta_transformation: row.get(21)?,
        doi: row.get(22)?,
        consortium: row.get(23)?,
        pmid: row.get(24)?,
        sd: row.get(25)?,
        mr: row.get(26)?,
        priority: row.get(27)?,
        note: row.get(28)?,
        is_nc: row.get(29)?,
    })
}

/// Every row of `sql`, read to completion before the connection is reused.
async fn query_gwasinfo(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
) -> turso::Result<Vec<GwasInfo>> {
    let mut rows = conn.query(sql, params).await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(row_to_gwasinfo(&row)?);
    }
    Ok(out)
}

/// A shared turso connection to the cache file, serialized by an async
/// mutex because a `turso::Connection` forbids concurrent use.
type SharedConn = Arc<tokio::sync::Mutex<Connection>>;

const SELECT_COLUMNS: &str = "
    id, trait_, build, group_name, category, subcategory,
    population, sex, author, nsnp, sample_size, year,
    ontology, unit, ncase, ncontrol, study_design,
    covariates, coverage, qc_prior_to_upload,
    imputation_panel, beta_transformation, doi,
    consortium, pmid, sd, mr, priority, note, is_nc
";

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

fn auth_header_value(token: Option<&str>) -> Result<Option<header::HeaderValue>> {
    let Some(raw) = token.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    let full = format!("Bearer {raw}");
    let mut auth = header::HeaderValue::from_str(&full)
        .map_err(|e| OpengwasError::InvalidToken(format!("invalid token: {e}")))?;
    auth.set_sensitive(true);
    Ok(Some(auth))
}

pub struct OpengwasClient {
    client: Client,
    auth: std::sync::RwLock<Option<header::HeaderValue>>,
    /// Directory used to persist the gwasinfo turso cache.
    cache_dir: std::sync::RwLock<PathBuf>,
    /// On-disk turso cache handle for gwasinfo metadata. Initialised lazily
    /// on first access via [`ensure_db_loaded`](Self::ensure_db_loaded).
    /// Wrapped in a `Mutex<Option<…>>` so [`clear_disk_cache`](Self::clear_disk_cache)
    /// can drop the cached handle and force a refetch in this process too.
    db: Mutex<Option<SharedConn>>,
}

impl OpengwasClient {
    /// Create a new client, reading the token from:
    /// 1. the provided `token` argument (if `Some`);
    /// 2. the `OPENGWAS_TOKEN` environment variable (if set).
    ///
    /// The token should **not** include the `Bearer` prefix — it is
    /// automatically prepended.
    ///
    /// The on-disk gwasinfo cache is stored under the directory chosen by
    /// [`default_cache_dir`] (typically `$HOME/.cache/opengwas`).
    /// Pass an explicit directory via [`with_cache_dir`](Self::with_cache_dir)
    /// if you want a different location.
    ///
    /// Returns [`OpengwasError::InvalidToken`] if no token can be resolved.
    pub fn new(token: Option<&str>) -> Result<Self> {
        Self::with_cache_dir(token, default_cache_dir())
    }

    /// Create a client without any authentication header.
    ///
    /// Only public endpoints (`/status`, `/batches`) will work. Uses the
    /// default on-disk cache directory — see [`with_cache_dir`](Self::with_cache_dir)
    /// to override.
    pub fn new_no_auth() -> Result<Self> {
        Self::with_cache_dir_no_auth(default_cache_dir())
    }

    /// Create a new client that persists the gwasinfo cache to `cache_dir`.
    ///
    /// The cache file lives at `<cache_dir>/gwasinfo.sqlite` and is reused
    /// across process restarts. The directory is created lazily on first
    /// access if it does not yet exist.
    ///
    /// See [`new`](Self::new) for token-resolution rules. Returns
    /// [`OpengwasError::InvalidToken`] if no token can be resolved.
    pub fn with_cache_dir(token: Option<&str>, cache_dir: impl Into<PathBuf>) -> Result<Self> {
        let token = match token {
            Some(t) => Some(t.to_string()),
            None => std::env::var("OPENGWAS_TOKEN").ok(),
        };
        let token = token.filter(|t| !t.trim().is_empty()).ok_or_else(|| {
            OpengwasError::InvalidToken(
                "no token provided and OPENGWAS_TOKEN env var not set".into(),
            )
        })?;
        let auth = auth_header_value(Some(&token))?;
        let client = Client::builder().build()?;
        Ok(Self {
            client,
            auth: std::sync::RwLock::new(auth),
            cache_dir: std::sync::RwLock::new(cache_dir.into()),
            db: Mutex::new(None),
        })
    }

    /// Create a client whose Bearer token and cache directory can be updated
    /// live without restarting. Unlike [`with_cache_dir`](Self::with_cache_dir),
    /// an absent token is allowed at construction time so callers can install a
    /// token later via [`update_credentials`](Self::update_credentials).
    pub fn with_dynamic_auth(token: Option<&str>, cache_dir: Option<PathBuf>) -> Result<Self> {
        let auth = auth_header_value(token)?;
        let client = Client::builder().build()?;
        Ok(Self {
            client,
            auth: std::sync::RwLock::new(auth),
            cache_dir: std::sync::RwLock::new(cache_dir.unwrap_or_else(default_cache_dir)),
            db: Mutex::new(None),
        })
    }

    /// Update the OpenGWAS Bearer token and optional cache directory live.
    pub fn update_credentials(
        &self,
        token: Option<&str>,
        cache_dir: Option<PathBuf>,
    ) -> Result<()> {
        let next_auth = auth_header_value(token)?;
        *self.auth.write().expect("opengwas auth lock poisoned") = next_auth;
        let next_dir = cache_dir.unwrap_or_else(default_cache_dir);
        let mut dir_guard = self
            .cache_dir
            .write()
            .expect("opengwas cache_dir lock poisoned");
        if *dir_guard != next_dir {
            *dir_guard = next_dir;
            *self.db.lock().unwrap() = None;
        }
        Ok(())
    }

    /// Whether a Bearer token is currently installed on this client.
    pub fn has_token(&self) -> bool {
        self.auth
            .read()
            .expect("opengwas auth lock poisoned")
            .is_some()
    }

    /// Create a client without authentication that persists the gwasinfo
    /// cache to `cache_dir`. See [`with_cache_dir`](Self::with_cache_dir).
    pub fn with_cache_dir_no_auth(cache_dir: impl Into<PathBuf>) -> Result<Self> {
        let client = Client::builder().build()?;
        Ok(Self {
            client,
            auth: std::sync::RwLock::new(None),
            cache_dir: std::sync::RwLock::new(cache_dir.into()),
            db: Mutex::new(None),
        })
    }

    /// Return the directory used for the persistent gwasinfo cache.
    pub fn cache_dir(&self) -> PathBuf {
        self.cache_dir
            .read()
            .expect("opengwas cache_dir lock poisoned")
            .clone()
    }

    /// Return the full path of the on-disk gwasinfo cache file.
    pub fn cache_file_path(&self) -> PathBuf {
        self.cache_dir().join(CACHE_FILE_NAME)
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let auth = self
            .auth
            .read()
            .expect("opengwas auth lock poisoned")
            .clone();
        match auth {
            Some(header) => req.header(header::AUTHORIZATION, header),
            None => req,
        }
    }

    // =======================================================================
    // Cache database helpers (private)
    // =======================================================================

    /// Open (or create) the on-disk cache at [`Self::cache_file_path`] and
    /// ensure the `gwasinfo` table and its indexes exist.
    async fn init_db(&self) -> Result<SharedConn> {
        std::fs::create_dir_all(self.cache_dir())?;
        let path = self.cache_file_path();
        let db = turso::Builder::new_local(&path.to_string_lossy())
            .experimental_multiprocess_wal(true)
            .build()
            .await?;
        let conn = db.connect()?;
        conn.pragma_update("busy_timeout", 5000).await?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS gwasinfo (
                id                  TEXT PRIMARY KEY,
                trait_              TEXT,
                build               TEXT,
                group_name          TEXT,
                category            TEXT,
                subcategory         TEXT,
                population          TEXT,
                sex                 TEXT,
                author              TEXT,
                nsnp                INTEGER,
                sample_size         INTEGER,
                year                INTEGER,
                ontology            TEXT,
                unit                TEXT,
                ncase               INTEGER,
                ncontrol            INTEGER,
                study_design        TEXT,
                covariates          TEXT,
                coverage            TEXT,
                qc_prior_to_upload  TEXT,
                imputation_panel    TEXT,
                beta_transformation TEXT,
                doi                 TEXT,
                consortium          TEXT,
                pmid                INTEGER,
                sd                  REAL,
                mr                  INTEGER,
                priority            INTEGER,
                note                TEXT,
                is_nc               INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_gwasinfo_trait
                ON gwasinfo(trait_);
            CREATE INDEX IF NOT EXISTS idx_gwasinfo_author
                ON gwasinfo(author);
            CREATE INDEX IF NOT EXISTS idx_gwasinfo_population
                ON gwasinfo(population);",
        )
        .await?;
        Ok(Arc::new(tokio::sync::Mutex::new(conn)))
    }

    /// Insert a batch of [`GwasInfo`] rows into the on-disk cache.
    async fn bulk_insert(conn: &mut Connection, infos: &[GwasInfo]) -> Result<()> {
        let tx = conn.transaction().await?;
        tx.execute("DELETE FROM gwasinfo", ()).await?;
        for info in infos {
            tx.execute(
                "INSERT OR REPLACE INTO gwasinfo (
                    id, trait_, build, group_name, category, subcategory,
                    population, sex, author, nsnp, sample_size, year,
                    ontology, unit, ncase, ncontrol, study_design,
                    covariates, coverage, qc_prior_to_upload,
                    imputation_panel, beta_transformation, doi,
                    consortium, pmid, sd, mr, priority, note, is_nc
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                    ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22,
                    ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30
                 )",
                turso::params![
                    info.id.as_deref(),
                    info.trait_.as_deref(),
                    info.build.as_deref(),
                    info.group_name.as_deref(),
                    info.category.as_deref(),
                    info.subcategory.as_deref(),
                    info.population.as_deref(),
                    info.sex.as_deref(),
                    info.author.as_deref(),
                    info.nsnp,
                    info.sample_size,
                    info.year,
                    info.ontology.as_deref(),
                    info.unit.as_deref(),
                    info.ncase,
                    info.ncontrol,
                    info.study_design.as_deref(),
                    info.covariates.as_deref(),
                    info.coverage.as_deref(),
                    info.qc_prior_to_upload.as_deref(),
                    info.imputation_panel.as_deref(),
                    info.beta_transformation.as_deref(),
                    info.doi.as_deref(),
                    info.consortium.as_deref(),
                    info.pmid,
                    info.sd,
                    info.mr,
                    info.priority,
                    info.note.as_deref(),
                    info.is_nc,
                ],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Ensure the on-disk cache is populated.
    ///
    /// On the first call this fetches all gwasinfo metadata from the remote
    /// API and inserts it into the cache file at
    /// [`Self::cache_file_path`]. Subsequent calls return immediately.
    /// On future process restarts the cache is reused from disk so no
    /// network round-trip is needed until [`refresh_disk_cache`](Self::refresh_disk_cache)
    /// is called.
    async fn ensure_db_loaded(&self) -> Result<()> {
        // Fast path: already initialised in this process.
        if self.db.lock().unwrap().is_some() {
            return Ok(());
        }

        let path = self.cache_file_path();
        let cache_already_present = path.exists();

        // Open the on-disk DB up front. If the cache file is empty (or
        // missing), we have to fetch from the remote API.
        let db = self.init_db().await?;

        if cache_already_present && Self::is_populated(&db).await? {
            // Already populated from a previous run — reuse as-is.
            *self.db.lock().unwrap() = Some(db);
            return Ok(());
        }

        // Fetch from remote API.
        let raw: Value = self.get("/gwasinfo").await?;
        // API returns a map keyed by GWAS ID: { "ieu-a-2": { ... }, ... }
        let infos: Vec<GwasInfo> = raw
            .as_object()
            .map(|m| {
                m.values()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect()
            })
            .ok_or_else(|| {
                OpengwasError::UnexpectedResponse(
                    "failed to deserialize gwasinfo response: expected a map".into(),
                )
            })?;

        {
            let mut conn = db.lock().await;
            Self::bulk_insert(&mut conn, &infos).await?;
        }

        // Cache the open handle. Another concurrent caller may have raced
        // us and stored its own copy — that's fine, both point to
        // equivalent on-disk state.
        *self.db.lock().unwrap() = Some(db);
        Ok(())
    }

    /// Returns `true` if the gwasinfo table has at least one row.
    async fn is_populated(db: &SharedConn) -> Result<bool> {
        let conn = db.lock().await;
        let mut rows = conn.query("SELECT COUNT(*) FROM gwasinfo", ()).await?;
        let n: i64 = match rows.next().await? {
            Some(row) => row.get(0)?,
            None => 0,
        };
        while rows.next().await?.is_some() {}
        Ok(n > 0)
    }

    // =======================================================================
    // HTTP helpers (private)
    // =======================================================================

    async fn get(&self, path: &str) -> Result<Value> {
        let url = format!("{BASE_URL}{path}");
        let resp = self.apply_auth(self.client.get(&url)).send().await?;
        resp.error_for_status_ref()?;
        Ok(resp.json().await?)
    }

    async fn get_raw(&self, path: &str) -> Result<String> {
        let url = format!("{BASE_URL}{path}");
        let resp = self.apply_auth(self.client.get(&url)).send().await?;
        resp.error_for_status_ref()?;
        Ok(resp.text().await?)
    }

    async fn post_json<T: serde::Serialize + ?Sized>(&self, path: &str, body: &T) -> Result<Value> {
        let url = format!("{BASE_URL}{path}");
        let resp = self
            .apply_auth(self.client.post(&url))
            .json(body)
            .send()
            .await?;
        resp.error_for_status_ref()?;
        Ok(resp.json().await?)
    }

    async fn delete(&self, path: &str) -> Result<Value> {
        let url = format!("{BASE_URL}{path}");
        let resp = self.apply_auth(self.client.delete(&url)).send().await?;
        resp.error_for_status_ref()?;
        Ok(resp.json().await?)
    }

    // =======================================================================
    // Status
    // =======================================================================

    /// `GET /status` — check that API services are running (no auth required).
    pub async fn status(&self) -> Result<Value> {
        self.get("/status").await
    }

    // =======================================================================
    // Batches
    // =======================================================================

    /// `GET /batches` — list existing data batches (no auth required).
    pub async fn batches(&self) -> Result<Value> {
        self.get("/batches").await
    }

    // =======================================================================
    // User
    // =======================================================================

    /// `GET /user` — get information about the authenticated user.
    pub async fn user(&self) -> Result<Value> {
        self.get("/user").await
    }

    // =======================================================================
    // GwasInfo (cache-backed)
    // =======================================================================

    /// Get metadata for **all** GWAS datasets accessible to you.
    ///
    /// Results are cached in an on-disk turso database. On the first call
    /// the catalog is fetched from the remote API and persisted to
    /// [`Self::cache_file_path`]. Subsequent calls — including those from
    /// future process invocations — read from the local cache without
    /// hitting the network.
    pub async fn gwasinfo_all(&self) -> Result<Vec<GwasInfo>> {
        self.ensure_db_loaded().await?;

        let db = Arc::clone(
            self.db
                .lock()
                .unwrap()
                .as_ref()
                .expect("db initialised by ensure_db_loaded"),
        );
        let conn = db.lock().await;
        let sql = format!("SELECT {SELECT_COLUMNS} FROM gwasinfo");
        query_gwasinfo(&conn, &sql, ())
            .await
            .map_err(OpengwasError::from)
    }

    /// Get metadata for specific GWAS datasets by ID.
    ///
    /// Results are served from the on-disk cache (populated on first use).
    /// If any requested IDs are not in the cache, they are simply absent
    /// from the returned vector.
    pub async fn gwasinfo(&self, req: &GwasInfoRequest) -> Result<Vec<GwasInfo>> {
        if req.id.is_empty() {
            return Ok(vec![]);
        }

        self.ensure_db_loaded().await?;

        let db = Arc::clone(
            self.db
                .lock()
                .unwrap()
                .as_ref()
                .expect("db initialised by ensure_db_loaded"),
        );
        let placeholders: String = req.id.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!("SELECT {SELECT_COLUMNS} FROM gwasinfo WHERE id IN ({placeholders})");
        let conn = db.lock().await;
        query_gwasinfo(
            &conn,
            &sql,
            turso::params_from_iter(req.id.iter().map(String::as_str)),
        )
        .await
        .map_err(OpengwasError::from)
    }

    /// Force a refresh of the gwasinfo cache by re-fetching all metadata
    /// from the remote API. The fresh data replaces the contents of the
    /// on-disk cache at [`Self::cache_file_path`] so the new
    /// snapshot survives process restarts.
    ///
    /// Equivalent to [`refresh_disk_cache`](Self::refresh_disk_cache); that
    /// name documents the disk persistence semantics more explicitly.
    pub async fn gwasinfo_refresh(&self) -> Result<Vec<GwasInfo>> {
        self.refresh_disk_cache().await
    }

    /// Force a refresh of the **on-disk** gwasinfo cache by re-fetching
    /// all metadata from the remote API. The new snapshot replaces the
    /// contents of the cache file at [`Self::cache_file_path`] so future
    /// process restarts pick it up without re-fetching.
    pub async fn refresh_disk_cache(&self) -> Result<Vec<GwasInfo>> {
        self.ensure_db_loaded().await?;

        let db = Arc::clone(
            self.db
                .lock()
                .unwrap()
                .as_ref()
                .expect("db initialised by ensure_db_loaded"),
        );

        // Fetch fresh data from remote.
        let raw: Value = self.get("/gwasinfo").await?;
        let infos: Vec<GwasInfo> = raw
            .as_object()
            .map(|m| {
                m.values()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect()
            })
            .ok_or_else(|| {
                OpengwasError::UnexpectedResponse(
                    "failed to deserialize gwasinfo response: expected a map".into(),
                )
            })?;

        // Replace table contents in one transaction so the new snapshot is
        // durable across restarts.
        {
            let mut conn = db.lock().await;
            Self::bulk_insert(&mut conn, &infos).await?;
        }
        Ok(infos)
    }

    /// Delete the on-disk gwasinfo cache file at
    /// [`Self::cache_file_path`]. The cache directory itself is preserved.
    ///
    /// The in-process cached connection handle is also dropped, so the
    /// next query will trigger a fresh fetch from the remote API even
    /// within the same process.
    ///
    /// Returns `Ok` even if the cache file does not exist — this is
    /// treated as an idempotent "ensure no stale cache is on disk".
    pub async fn clear_disk_cache(&self) -> Result<()> {
        // Drop the cached connection handle first so any subsequent
        // `ensure_db_loaded` re-opens from a clean slate.
        *self.db.lock().unwrap() = None;

        let path = self.cache_file_path();
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Return the number of cached GWAS datasets.
    pub async fn gwasinfo_count(&self) -> Result<i64> {
        self.ensure_db_loaded().await?;

        let db = Arc::clone(
            self.db
                .lock()
                .unwrap()
                .as_ref()
                .expect("db initialised by ensure_db_loaded"),
        );
        let conn = db.lock().await;
        let mut rows = conn.query("SELECT COUNT(*) FROM gwasinfo", ()).await?;
        let n: i64 = match rows.next().await? {
            Some(row) => row.get(0)?,
            None => 0,
        };
        while rows.next().await?.is_some() {}
        Ok(n)
    }

    /// Search cached GWAS datasets by keyword using a SQL LIKE query on the
    /// given indexed column (`trait_`, `author`, or `population`).
    ///
    /// Returns at most `limit` results.
    pub async fn gwasinfo_search(
        &self,
        keyword: &str,
        field: &str,
        limit: i64,
        sort_by: Option<&str>,
        sort_order: Option<&str>,
    ) -> Result<Vec<GwasInfo>> {
        const ALLOWED: &[&str] = &["trait_", "author", "population"];
        const ALLOWED_SORT: &[&str] = &[
            "nsnp",
            "sample_size",
            "year",
            "ncase",
            "ncontrol",
            "pmid",
            "mr",
            "priority",
            "sd",
            "author",
            "trait_",
        ];
        const ALLOWED_ORDER: &[&str] = &["asc", "desc"];

        if !ALLOWED.contains(&field) {
            return Err(OpengwasError::Param(format!(
                "invalid search field: {field} (allowed: trait, author, population)"
            )));
        }

        // Validate sort parameters if provided.
        if let Some(col) = sort_by {
            if !ALLOWED_SORT.contains(&col) {
                return Err(OpengwasError::Param(format!(
                    "invalid sort column: {col} (allowed: nsnp, sample_size, year, ncase, ncontrol, pmid, mr, priority, sd, author, trait)"
                )));
            }
        }
        if let Some(order) = sort_order {
            if !ALLOWED_ORDER.contains(&order) {
                return Err(OpengwasError::Param(format!(
                    "invalid sort order: {order} (allowed: asc, desc)"
                )));
            }
        }

        self.ensure_db_loaded().await?;

        let db = Arc::clone(
            self.db
                .lock()
                .unwrap()
                .as_ref()
                .expect("db initialised by ensure_db_loaded"),
        );
        let pattern = format!("%{}%", keyword.to_lowercase());
        let field = field.to_string();
        let sort_by = sort_by.map(|s| s.to_string());
        let sort_order = sort_order.map(|s| s.to_string());
        let conn = db.lock().await;
        let sql = match (&sort_by, &sort_order) {
            (Some(col), Some(order)) => format!(
                "SELECT {SELECT_COLUMNS} FROM gwasinfo WHERE LOWER(\"{field}\") LIKE ?1 \
                 ORDER BY CASE WHEN \"{col}\" IS NULL THEN 1 ELSE 0 END, \"{col}\" {order} LIMIT ?2"
            ),
            (Some(col), None) => format!(
                "SELECT {SELECT_COLUMNS} FROM gwasinfo WHERE LOWER(\"{field}\") LIKE ?1 \
                 ORDER BY CASE WHEN \"{col}\" IS NULL THEN 1 ELSE 0 END, \"{col}\" DESC LIMIT ?2"
            ),
            _ => format!(
                "SELECT {SELECT_COLUMNS} FROM gwasinfo WHERE LOWER(\"{field}\") LIKE ?1 LIMIT ?2"
            ),
        };
        query_gwasinfo(&conn, &sql, turso::params![pattern, limit])
            .await
            .map_err(OpengwasError::from)
    }

    /// `POST /gwasinfo/files` — get download URLs for dataset files
    /// (`.vcf.gz`, `.vcf.gz.tbi`, `_report.html`). URLs expire in 2 hours.
    ///
    /// This method always hits the remote API; it is **not** cached.
    pub async fn gwasinfo_files(&self, req: &GwasInfoFilesRequest) -> Result<Value> {
        self.post_json("/gwasinfo/files", req).await
    }

    // =======================================================================
    // Associations
    // =======================================================================

    /// `POST /associations` — get specific variant associations from specific
    /// GWAS datasets.
    pub async fn associations(&self, req: &AssociationsRequest) -> Result<Value> {
        self.post_json("/associations", req).await
    }

    // =======================================================================
    // Tophits
    // =======================================================================

    /// `POST /tophits` — extract top hits based on a p-value threshold
    /// from a GWAS dataset.
    pub async fn tophits(&self, req: &TophitsRequest) -> Result<Value> {
        self.post_json("/tophits", req).await
    }

    // =======================================================================
    // PheWAS
    // =======================================================================

    /// `POST /phewas` — perform PheWAS of specified variants across all
    /// available GWAS datasets (only p ≤ 0.01).
    pub async fn phewas(&self, req: &PhewasRequest) -> Result<Value> {
        self.post_json("/phewas", req).await
    }

    // =======================================================================
    // Variants
    // =======================================================================

    /// `POST /variants/rsid` — obtain variant information by rs IDs.
    pub async fn variants_rsid(&self, req: &VariantsRsidRequest) -> Result<Value> {
        self.post_json("/variants/rsid", req).await
    }

    /// `POST /variants/chrpos` — obtain variant information by chr:pos.
    pub async fn variants_chrpos(&self, req: &VariantsChrposRequest) -> Result<Value> {
        self.post_json("/variants/chrpos", req).await
    }

    /// `GET /variants/gene/{gene}` — obtain variant information for a gene
    /// (Ensembl or Entrez ID).
    pub async fn variants_gene(&self, gene: &str, radius: Option<i32>) -> Result<Value> {
        let mut path = format!("/variants/gene/{gene}");
        if let Some(r) = radius {
            path = format!("{path}?radius={r}");
        }
        self.get(&path).await
    }

    /// `POST /variants/afl2` — obtain allele frequency and LD scores for
    /// variants.
    pub async fn variants_afl2(&self, req: &VariantsAfl2Request) -> Result<Value> {
        self.post_json("/variants/afl2", req).await
    }

    /// `GET /variants/afl2/snplist` — get list of rsids variable across
    /// populations for ancestry analyses.
    pub async fn variants_afl2_snplist(&self) -> Result<Value> {
        self.get("/variants/afl2/snplist").await
    }

    // =======================================================================
    // LD
    // =======================================================================

    /// `POST /ld/clump` — perform LD clumping on a set of rs IDs using 1000
    /// Genomes reference data.
    pub async fn ld_clump(&self, req: &LdClumpRequest) -> Result<Value> {
        self.post_json("/ld/clump", req).await
    }

    /// `POST /ld/matrix` — for a list of SNPs get the LD R values.
    pub async fn ld_matrix(&self, req: &LdMatrixRequest) -> Result<Value> {
        self.post_json("/ld/matrix", req).await
    }

    /// `POST /ld/reflookup` — lookup whether rsids are present in the LD
    /// reference panel.
    pub async fn ld_reflookup(&self, req: &LdReflookupRequest) -> Result<Value> {
        self.post_json("/ld/reflookup", req).await
    }

    // =======================================================================
    // Edit — metadata
    // =======================================================================

    /// `POST /edit/add` — add new GWAS metadata.
    pub async fn edit_add(&self, req: &EditAddRequest) -> Result<Value> {
        self.post_json("/edit/add", req).await
    }

    /// `POST /edit/edit` — edit existing GWAS metadata.
    pub async fn edit_edit(&self, req: &EditEditRequest) -> Result<Value> {
        self.post_json("/edit/edit", req).await
    }

    /// `GET /edit/list` — list datasets added by the user. Supports filtering
    /// by state (`draft` / `released`) and pagination for released datasets.
    pub async fn edit_list(&self, query: &EditListQuery) -> Result<Value> {
        let q = serde_urlencoded::to_string(query)?;
        self.get(&format!("/edit/list?{q}")).await
    }

    /// `GET /edit/check/{gwas_id}` — get metadata about a specific GWAS
    /// dataset.
    pub async fn edit_check(&self, gwas_id: &str) -> Result<Value> {
        self.get(&format!("/edit/check/{gwas_id}")).await
    }

    /// `GET /edit/state/{gwas_id}` — check DAG runs and task instances
    /// related to the dataset.
    pub async fn edit_state(&self, gwas_id: &str) -> Result<Value> {
        self.get(&format!("/edit/state/{gwas_id}")).await
    }

    /// `DELETE /edit/delete/draft/{gwas_id}` — force the QC pipeline to
    /// fail, delete uploaded files and QC products, and optionally delete
    /// metadata. Available until the dataset is submitted for approval.
    pub async fn edit_delete_draft(&self, gwas_id: &str) -> Result<Value> {
        self.delete(&format!("/edit/delete/draft/{gwas_id}")).await
    }

    // =======================================================================
    // Edit — upload
    // =======================================================================

    /// `POST /edit/upload` — upload a GWAS summary stats file.
    ///
    /// `file_path` is the local path to the text file (can be gzipped).
    /// The `id` must be the identifier the summary stats belong to.
    pub async fn edit_upload(
        &self,
        id: &str,
        file_path: &Path,
        opts: &EditUploadOptions,
    ) -> Result<Value> {
        let file_name = file_path
            .file_name()
            .expect("file has no name")
            .to_string_lossy()
            .to_string();

        let path = file_path.to_owned();
        let file_bytes = tokio::task::spawn_blocking(move || std::fs::read(path)).await??;
        let file_part = multipart::Part::bytes(file_bytes)
            .file_name(file_name)
            .mime_str("application/octet-stream")?;

        let mut form = multipart::Form::new()
            .text("id", id.to_string())
            .text("delimiter", opts.delimiter.clone())
            .text("header", opts.header.clone())
            .text("gzipped", opts.gzipped.clone())
            .text("chr_col", opts.chr_col.to_string())
            .text("pos_col", opts.pos_col.to_string())
            .text("ea_col", opts.ea_col.to_string())
            .text("oa_col", opts.oa_col.to_string())
            .text("beta_col", opts.beta_col.to_string())
            .text("se_col", opts.se_col.to_string())
            .text("pval_col", opts.pval_col.to_string())
            .part("gwas_file", file_part);

        if let Some(v) = opts.snp_col {
            form = form.text("snp_col", v.to_string());
        }
        if let Some(v) = opts.eaf_col {
            form = form.text("eaf_col", v.to_string());
        }
        if let Some(v) = opts.oaf_col {
            form = form.text("oaf_col", v.to_string());
        }
        if let Some(v) = opts.imp_z_col {
            form = form.text("imp_z_col", v.to_string());
        }
        if let Some(v) = opts.imp_info_col {
            form = form.text("imp_info_col", v.to_string());
        }
        if let Some(v) = opts.ncase_col {
            form = form.text("ncase_col", v.to_string());
        }
        if let Some(v) = opts.ncontrol_col {
            form = form.text("ncontrol_col", v.to_string());
        }
        if let Some(ref v) = opts.md5 {
            form = form.text("md5", v.clone());
        }
        if let Some(v) = opts.nsnp {
            form = form.text("nsnp", v.to_string());
        }

        let url = format!("{BASE_URL}/edit/upload");
        let resp = self
            .apply_auth(self.client.post(&url))
            .multipart(form)
            .send()
            .await?;
        resp.error_for_status_ref()?;
        Ok(resp.json().await?)
    }

    // =======================================================================
    // Quality Control
    // =======================================================================

    /// `GET /quality_control/list` — return all GWAS datasets requiring QC.
    pub async fn qc_list(&self) -> Result<Value> {
        self.get("/quality_control/list").await
    }

    /// `GET /quality_control/check/{id}` — view files generated for a dataset.
    pub async fn qc_check(&self, id: &str) -> Result<Value> {
        self.get(&format!("/quality_control/check/{id}")).await
    }

    /// `GET /quality_control/report/{gwas_id}` — view the HTML QC report.
    pub async fn qc_report(&self, gwas_id: &str) -> Result<String> {
        self.get_raw(&format!("/quality_control/report/{gwas_id}"))
            .await
    }

    /// `GET /quality_control/submit/{gwas_id}` — submit a dataset for
    /// approval.
    pub async fn qc_submit(&self, gwas_id: &str) -> Result<Value> {
        self.get(&format!("/quality_control/submit/{gwas_id}"))
            .await
    }

    /// `POST /quality_control/release` — release data from the QC process.
    pub async fn qc_release(&self, req: &QcReleaseRequest) -> Result<Value> {
        self.post_json("/quality_control/release", req).await
    }

    /// `DELETE /quality_control/delete/{id}` — delete a QC relationship
    /// (does not delete metadata or data files).
    pub async fn qc_delete(&self, id: &str) -> Result<Value> {
        self.delete(&format!("/quality_control/delete/{id}")).await
    }

    // =======================================================================
    // Download
    // =======================================================================

    /// Return a reference to the inner reqwest [`Client`] (carrying auth
    /// headers), so callers can issue streaming requests without exposing
    /// other internals.
    pub fn http_client(&self) -> &Client {
        &self.client
    }

    /// Download a file from a URL and store it in [`LocalStore`].
    ///
    /// Uses the existing `Client` (with auth headers) to fetch the file,
    /// then writes the entire body to OpenDAL at the given path.
    pub async fn download_file_to_storage(
        &self,
        url: &str,
        storage: &LocalStore,
        path: &str,
    ) -> Result<u64> {
        let resp = self.apply_auth(self.client.get(url)).send().await?;
        resp.error_for_status_ref()?;

        let bytes = resp.bytes().await?;
        let size = bytes.len() as u64;

        storage.write_bytes(path, bytes.to_vec()).await?;

        Ok(size)
    }

    /// Stream-download a file, calling `on_progress` after every chunk with
    /// `(bytes_downloaded, total_bytes)`.
    ///
    /// Unlike [`download_file_to_storage`](Self::download_file_to_storage),
    /// which buffers the entire body in memory, this method streams chunks
    /// through a bounded `Vec` so the peak memory is the chunk size (≈64 KiB)
    /// rather than the full file. `on_progress` is invoked on every chunk,
    /// giving the caller real-time download progress.
    ///
    /// `total_bytes` is `Some` when the server sends a `Content-Length` header;
    /// `None` for chunked-transfer or compressed responses without it.
    pub async fn download_stream_to_storage<F>(
        &self,
        url: &str,
        storage: &LocalStore,
        path: &str,
        mut on_progress: F,
    ) -> Result<u64>
    where
        F: FnMut(u64, Option<u64>),
    {
        use futures::StreamExt;

        let resp = self.apply_auth(self.client.get(url)).send().await?;
        resp.error_for_status_ref()?;

        let total = resp.content_length();
        let mut stream = resp.bytes_stream();

        // Accumulate chunks into a buffer that grows by the real total (when
        // known) so we avoid reallocations. When the size is unknown we start
        // small and let Vec amortize.
        let mut buf: Vec<u8> = Vec::with_capacity(total.unwrap_or(0) as usize);
        let mut downloaded: u64 = 0;

        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            buf.extend_from_slice(&bytes);
            downloaded += bytes.len() as u64;
            on_progress(downloaded, total);
        }

        storage.write_bytes(path, buf).await?;

        Ok(downloaded)
    }
}

// ---------------------------------------------------------------------------
// Upload options
// ---------------------------------------------------------------------------

/// Options for [`OpengwasClient::edit_upload`].
#[derive(Debug, Clone)]
pub struct EditUploadOptions {
    pub chr_col: i32,
    pub pos_col: i32,
    pub ea_col: i32,
    pub oa_col: i32,
    pub beta_col: i32,
    pub se_col: i32,
    pub pval_col: i32,
    pub delimiter: String,
    pub header: String,
    pub gzipped: String,
    pub snp_col: Option<i32>,
    pub eaf_col: Option<i32>,
    pub oaf_col: Option<i32>,
    pub imp_z_col: Option<i32>,
    pub imp_info_col: Option<i32>,
    pub ncase_col: Option<i32>,
    pub ncontrol_col: Option<i32>,
    pub md5: Option<String>,
    pub nsnp: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn get_client() -> OpengwasClient {
        OpengwasClient::new(None).expect("opengwas client")
    }

    /// Build a client pointing at a temporary cache directory so tests
    /// never touch the real `$HOME/.cache/opengwas` file.
    fn client_with_temp_cache() -> (TempDir, OpengwasClient) {
        let tmp = TempDir::new().expect("tempdir");
        let client = OpengwasClient::with_cache_dir_no_auth(tmp.path().to_path_buf())
            .expect("opengwas client");
        (tmp, client)
    }

    fn sample_gwasinfo(id: &str) -> GwasInfo {
        GwasInfo {
            id: Some(id.to_string()),
            trait_: Some(format!("trait-{id}")),
            ..Default::default()
        }
    }

    async fn scalar_i64(conn: &Connection, sql: &str) -> i64 {
        let mut rows = conn.query(sql, ()).await.unwrap();
        let n: i64 = rows.next().await.unwrap().unwrap().get(0).unwrap();
        while rows.next().await.unwrap().is_some() {}
        n
    }

    #[tokio::test]
    async fn init_db_creates_file_and_schema_on_disk() {
        let (tmp, client) = client_with_temp_cache();
        let path = client.cache_file_path();
        assert!(!path.exists(), "cache file should not exist before init");

        let _db = client.init_db().await.expect("init_db");

        assert!(path.exists(), "cache file must be created on disk");
        // Open with a fresh connection to verify schema persistence.
        let verify_db = turso::Builder::new_local(&path.to_string_lossy())
            .experimental_multiprocess_wal(true)
            .build()
            .await
            .expect("reopen cache");
        let verify = verify_db.connect().expect("connect verify");
        let n = scalar_i64(&verify, "SELECT COUNT(*) FROM gwasinfo").await;
        assert_eq!(n, 0, "fresh cache must be empty");
        drop(verify);
        drop(verify_db);
        drop(_db);
        drop(client);
        drop(tmp);
    }

    #[tokio::test]
    async fn gwasinfo_persists_across_clients() {
        let (tmp, client) = client_with_temp_cache();

        // First "session": initialise schema and insert rows.
        {
            let db = client.init_db().await.expect("init_db");
            let infos = vec![
                sample_gwasinfo("ieu-a-2"),
                sample_gwasinfo("ieu-b-3"),
                sample_gwasinfo("ieu-c-9"),
            ];
            let mut conn = db.lock().await;
            OpengwasClient::bulk_insert(&mut conn, &infos)
                .await
                .expect("bulk_insert");
            drop(conn);
            // Drop the in-process handle before "restart".
            *client.db.lock().unwrap() = None;
        }

        // Second "session": brand-new client instance, same cache dir.
        let client2 = OpengwasClient::with_cache_dir_no_auth(tmp.path().to_path_buf())
            .expect("opengwas client");
        let db = client2.init_db().await.expect("init_db second session");
        let conn = db.lock().await;
        let count = scalar_i64(&conn, "SELECT COUNT(*) FROM gwasinfo").await;
        assert_eq!(count, 3, "rows must persist across process restarts");
        let mut rows = conn
            .query("SELECT trait_ FROM gwasinfo ORDER BY id", ())
            .await
            .unwrap();
        let mut trait_values = vec![];
        while let Some(row) = rows.next().await.unwrap() {
            trait_values.push(row.get::<String>(0).unwrap());
        }
        assert_eq!(
            trait_values,
            vec![
                "trait-ieu-a-2".to_string(),
                "trait-ieu-b-3".to_string(),
                "trait-ieu-c-9".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn bulk_insert_round_trips_metadata_and_queries() {
        let (_tmp, client) = client_with_temp_cache();
        let db = client.init_db().await.expect("init_db");
        let infos = vec![GwasInfo {
            id: Some("ieu-a-2".into()),
            trait_: Some("Height".into()),
            author: Some("Smith".into()),
            nsnp: Some(123),
            sample_size: Some(456),
            year: Some(2020),
            sd: Some(1.5),
            is_nc: Some(0),
            ..Default::default()
        }];
        {
            let mut conn = db.lock().await;
            OpengwasClient::bulk_insert(&mut conn, &infos)
                .await
                .expect("bulk_insert");
            let rows = query_gwasinfo(
                &conn,
                &format!("SELECT {SELECT_COLUMNS} FROM gwasinfo WHERE id = ?1"),
                turso::params!["ieu-a-2"],
            )
            .await
            .expect("query");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].trait_.as_deref(), Some("Height"));
            assert_eq!(rows[0].nsnp, Some(123));
            assert_eq!(rows[0].sd, Some(1.5));
            assert_eq!(rows[0].build, None);
        }
        *client.db.lock().unwrap() = Some(db);

        let found = client
            .gwasinfo(&GwasInfoRequest {
                id: vec!["ieu-a-2".into()],
            })
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].sample_size, Some(456));
        let search = client
            .gwasinfo_search("hei", "trait_", 10, Some("nsnp"), Some("desc"))
            .await
            .unwrap();
        assert_eq!(search.len(), 1);
        assert_eq!(search[0].year, Some(2020));
        assert_eq!(client.gwasinfo_count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn clear_disk_cache_removes_file_and_drops_handle() {
        let (tmp, client) = client_with_temp_cache();
        let path = client.cache_file_path();

        // Populate cache. We mirror what `ensure_db_loaded` does: open
        // the on-disk DB and cache the handle inside the client.
        let db = client.init_db().await.expect("init_db");
        let infos = vec![sample_gwasinfo("ieu-a-2")];
        {
            let mut conn = db.lock().await;
            OpengwasClient::bulk_insert(&mut conn, &infos)
                .await
                .expect("bulk_insert");
        }
        *client.db.lock().unwrap() = Some(db);
        assert!(path.exists(), "cache file must exist after population");
        assert!(
            client.db.lock().unwrap().is_some(),
            "in-process handle must be present"
        );

        client.clear_disk_cache().await.expect("clear_disk_cache");
        assert!(!path.exists(), "cache file must be deleted by clear");
        assert!(
            client.db.lock().unwrap().is_none(),
            "in-process handle must be dropped by clear"
        );

        // Re-opening the client should still work and see an empty cache.
        let client2 = OpengwasClient::with_cache_dir_no_auth(tmp.path().to_path_buf())
            .expect("opengwas client");
        let db2 = client2.init_db().await.expect("init_db after clear");
        let conn2 = db2.lock().await;
        let n = scalar_i64(&conn2, "SELECT COUNT(*) FROM gwasinfo").await;
        assert_eq!(n, 0, "post-clear cache must be empty");
    }

    #[tokio::test]
    async fn clear_disk_cache_is_idempotent_on_missing_file() {
        let (tmp, client) = client_with_temp_cache();
        let path = client.cache_file_path();
        assert!(!path.exists());
        // First call removes a non-existent file — must succeed.
        client.clear_disk_cache().await.expect("first clear");
        // Second call also must succeed (idempotent).
        client.clear_disk_cache().await.expect("second clear");
        drop(tmp);
    }

    #[test]
    fn cache_file_path_lives_under_cache_dir() {
        let (tmp, client) = client_with_temp_cache();
        let path = client.cache_file_path();
        assert!(path.starts_with(tmp.path()));
        assert_eq!(path.file_name().unwrap(), "gwasinfo.sqlite");
    }

    #[test]
    fn dynamic_auth_updates_token_and_cache_dir_live() {
        let tmp1 = TempDir::new().unwrap();
        let tmp2 = TempDir::new().unwrap();
        let client = OpengwasClient::with_dynamic_auth(None, Some(tmp1.path().to_path_buf()))
            .expect("client without token");
        assert!(!client.has_token());
        assert_eq!(client.cache_dir(), tmp1.path());

        client
            .update_credentials(Some("jwt-token"), Some(tmp2.path().to_path_buf()))
            .expect("install token");
        assert!(client.has_token());
        assert_eq!(client.cache_dir(), tmp2.path());

        client
            .update_credentials(None, Some(tmp2.path().to_path_buf()))
            .expect("clear token");
        assert!(!client.has_token());
    }

    #[ignore]
    #[tokio::test]
    async fn test_search_by_trait() {
        let client = get_client();

        let result = client
            .gwasinfo_search("tension", "trait_", 10, None, None)
            .await
            .unwrap();

        dbg!(result);
    }

    #[tokio::test]
    #[ignore]
    async fn test_gwasinfo_files_response() {
        let client = get_client();

        let result = client
            .gwasinfo_files(&GwasInfoFilesRequest {
                id: vec!["ieu-a-2".to_string()],
                commercial_approval_received: None,
            })
            .await
            .unwrap();

        dbg!(&result);
    }
}
