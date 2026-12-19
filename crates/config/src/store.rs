//! [`ConfigStore`] — the single persistent configuration source
//! (`<state_dir>/config.db`, a turso database in WAL mode).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use turso::{Connection, IntoParams, Row};

use crate::db::{Db, DbHandle};
use crate::secret::{SecretBox, is_sealed};
use crate::sections::{self, Resolved, Section, SectionSpec, spec};
use crate::{ConfigError, REDACTED, Result};

/// Env var naming the sealing key file (Bootstrap layer; never stored).
pub const ENV_CONFIG_KEY_FILE: &str = "AUTONOMICS_CONFIG_KEY_FILE";
/// File name of the sealing key beside the database.
pub const KEY_FILE: &str = "config.key";
/// Marker written once every stored provider key has been sealed.
pub(crate) const PROVIDERS_ENCRYPTED_META: &str = "providers_encrypted_v1";

/// Display keys stored in the `runtime.display` section.
pub const DISPLAY_KEYS: [&str; 5] = [
    "collapse_thinking",
    "collapse_tool_calls",
    "collapse_tool_results",
    "hide_tool_results",
    "chat_only",
];

/// A scope for sealing: `namespace:entity:field`.
pub fn scope(namespace: &str, entity: &str, field: &str) -> String {
    if entity.is_empty() {
        format!("{namespace}:{field}")
    } else {
        format!("{namespace}:{entity}:{field}")
    }
}

/// The unified configuration store. Cheap to share behind an `Arc`; a
/// background thread owns the database and serializes all access, with
/// WAL + `busy_timeout` so the gateway daemon and the `autonomics config`
/// CLI write the same file safely.
pub struct ConfigStore {
    db: Db,
    pub(crate) secrets: Arc<SecretBox>,
}

impl std::fmt::Debug for ConfigStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigStore").finish_non_exhaustive()
    }
}

impl ConfigStore {
    /// Where the sealing key for the database at `db_path` lives:
    /// `AUTONOMICS_CONFIG_KEY_FILE`, else `config.key` beside the database.
    pub fn key_path_for(db_path: &Path) -> PathBuf {
        std::env::var_os(ENV_CONFIG_KEY_FILE)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                db_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(KEY_FILE)
            })
    }

    /// Open (creating if needed) the database at `db_path`. This is the
    /// writing owner's entry point: it creates the sealing key when the
    /// database has none and completes the pending migrations.
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| ConfigError::Io {
                    path: parent.to_path_buf(),
                    source: e,
                })?;
            }
        }
        let key_path = Self::key_path_for(db_path);
        let store = Self::open_inner(db_path, Some(key_path))?;
        store.migrate_plaintext_provider_keys()?;
        store.migrate_legacy_display_settings()?;
        Ok(store)
    }

    /// Open an existing database to read it. Never creates the database,
    /// its key file, or a migration: a reader that finds no key seals
    /// nothing, so opening a database from a test or a front-end cannot
    /// change what is stored in it. `None` when the file does not exist.
    pub fn open_existing_readonly(db_path: &Path) -> Result<Option<Self>> {
        if !db_path.exists() {
            return Ok(None);
        }
        let key_path = Self::key_path_for(db_path);
        // A missing key with nothing sealed needs no key: legacy plaintext
        // is read as it is until the writing owner migrates it.
        let key_path = key_path.exists().then_some(key_path);
        Ok(Some(Self::open_inner(db_path, key_path)?))
    }

    /// An in-memory store with an in-memory key (tests, throwaway runs).
    pub fn open_in_memory() -> Result<Self> {
        Self::open_inner(Path::new(":memory:"), None)
    }

    /// A handle over a connection opened elsewhere. `key_path` is `None`
    /// for an in-memory key.
    pub fn open_inner(db_path: &Path, key_path: Option<PathBuf>) -> Result<Self> {
        let db = Db::spawn(db_path)?;
        db.run(|handle| async move {
            let conn = handle.connect().await?;
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS config_meta (
                    key             TEXT PRIMARY KEY,
                    value           TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS config_sections (
                    namespace       TEXT PRIMARY KEY,
                    schema_version  INTEGER NOT NULL,
                    payload_json    TEXT NOT NULL,
                    revision        INTEGER NOT NULL DEFAULT 1,
                    updated_at      INTEGER NOT NULL
                );",
            )
            .await?;
            Ok::<(), ConfigError>(())
        })?;

        // A sealed value with no key to open it is a hard stop: quietly
        // minting a new key would make every stored secret unreadable.
        let secrets = match key_path {
            Some(path) if !path.exists() => {
                let has_sealed = db.run(|handle| async move {
                    let conn = handle.connect().await?;
                    has_sealed_values(&conn).await
                })?;
                if has_sealed {
                    return Err(ConfigError::KeyMissing {
                        key_path: path,
                        db_path: db_path.to_path_buf(),
                    });
                }
                Arc::new(SecretBox::load_or_create(&path)?)
            }
            Some(path) => Arc::new(SecretBox::load_or_create(&path)?),
            None => Arc::new(SecretBox::ephemeral()),
        };
        Ok(Self { db, secrets })
    }

    pub fn secrets(&self) -> &SecretBox {
        &self.secrets
    }

    /// Run `f` on the database thread; `f` opens a connection for the job
    /// and reports a raw turso error.
    pub fn with_conn<T, F, Fut>(&self, f: F) -> Result<T>
    where
        F: FnOnce(DbHandle) -> Fut + Send + 'static,
        Fut: Future<Output = std::result::Result<T, turso::Error>> + Send + 'static,
        T: Send + 'static,
    {
        self.db
            .run(|handle| async move { f(handle).await.map_err(ConfigError::Db) })
    }

    /// Run `f` on the database thread, where `f` itself reports a
    /// [`ConfigError`]. `f` must not call back into this store.
    pub fn with_conn_cfg<T, F, Fut>(&self, f: F) -> Result<T>
    where
        F: FnOnce(DbHandle) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        self.db.run(f)
    }

    /// Run `f` on the database thread where `f` has its own error type that
    /// a [`ConfigError`] converts into.
    pub fn with_conn_res<T, E, F, Fut>(&self, f: F) -> std::result::Result<T, E>
    where
        E: Send + 'static,
        ConfigError: Into<E>,
        F: FnOnce(DbHandle) -> Fut + Send + 'static,
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Send + 'static,
    {
        self.db.run(f)
    }

    /// Seal a plaintext for storage under `scope`.
    pub fn seal(&self, scope: &str, plaintext: &str) -> String {
        self.secrets.protect(scope, plaintext)
    }

    /// Open a stored value under `scope`; legacy plaintext passes through.
    pub fn reveal(&self, scope: &str, stored: &str) -> Result<String> {
        self.secrets.reveal(scope, stored)
    }

    /// The `config_meta` value under `key`.
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        let key = key.to_string();
        self.with_conn(move |handle| async move {
            let conn = handle.connect().await?;
            let row = query_one(
                &conn,
                "SELECT value FROM config_meta WHERE key = ?1",
                (key,),
            )
            .await?;
            Ok(row.and_then(|row| row.get::<String>(0).ok()))
        })
    }

    async fn set_meta(conn: &Connection, key: &str, value: &str) -> turso::Result<()> {
        conn.execute(
            "INSERT OR REPLACE INTO config_meta (key, value) VALUES (?1, ?2)",
            turso::params![key, value],
        )
        .await?;
        Ok(())
    }

    /// Seal every provider `api_key` that is still stored as plaintext, in
    /// one transaction. Idempotent; empty keys stay empty.
    pub fn migrate_plaintext_provider_keys(&self) -> Result<usize> {
        let secrets = Arc::clone(&self.secrets);
        self.with_conn_cfg(move |handle| async move {
            let mut conn = handle.connect().await?;
            if !table_exists(&conn, "providers").await? {
                return Ok(0);
            }
            let rows = query_rows(
                &conn,
                "SELECT name, api_key FROM providers
                 WHERE api_key <> '' AND api_key NOT LIKE 'enc:v1:%'",
                (),
            )
            .await?;
            let mut plaintext = Vec::with_capacity(rows.len());
            for row in rows {
                plaintext.push((row.get::<String>(0)?, row.get::<String>(1)?));
            }
            if plaintext.is_empty() {
                Self::set_meta(&conn, PROVIDERS_ENCRYPTED_META, "1").await?;
                return Ok(0);
            }
            let tx = conn.transaction().await?;
            for (name, key) in &plaintext {
                let sealed = secrets.protect(&scope("providers", name, "api_key"), key);
                tx.execute(
                    "UPDATE providers SET api_key = ?1 WHERE name = ?2",
                    turso::params![sealed, name.as_str()],
                )
                .await?;
            }
            Self::set_meta(&tx, PROVIDERS_ENCRYPTED_META, "1").await?;
            tx.commit().await?;
            Ok(plaintext.len())
        })
    }

    /// Move existing display values from the legacy `settings` table into
    /// `runtime.display`, without overwriting a value already there.
    pub fn migrate_legacy_display_settings(&self) -> Result<usize> {
        self.with_conn_cfg(|handle| async move {
            let conn = handle.connect().await?;
            if !table_exists(&conn, "settings").await? {
                return Ok(0);
            }
            let mut section = read_section(&conn, "runtime.display").await?;
            let mut moved = 0;
            for key in DISPLAY_KEYS {
                if section.contains_key(key) {
                    continue;
                }
                let legacy = query_one(&conn, "SELECT value FROM settings WHERE key = ?1", (key,))
                    .await?
                    .and_then(|row| row.get::<String>(0).ok());
                if let Some(value) = legacy {
                    section.insert(
                        key.to_string(),
                        serde_json::Value::Bool(matches!(value.as_str(), "1" | "true")),
                    );
                    moved += 1;
                }
            }
            if moved > 0 {
                write_section(&conn, "runtime.display", &section).await?;
            }
            Ok(moved)
        })
    }

    // ── Sections ─────────────────────────────────────────────────────

    /// The fields explicitly stored for `namespace`, secrets opened.
    /// Empty when the section was never written.
    pub fn section(&self, namespace: &str) -> Result<serde_json::Map<String, serde_json::Value>> {
        let s = spec(namespace)?;
        let namespace = namespace.to_string();
        let raw = self.with_conn(move |handle| async move {
            let conn = handle.connect().await?;
            read_section(&conn, &namespace).await
        })?;
        open_section(self.secrets(), s, raw)
    }

    /// Resolve `namespace` against the database, the environment and `cli`.
    pub fn resolve(
        &self,
        namespace: &str,
        cli: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> Result<Resolved> {
        resolve_namespace(namespace, Some(&self.section(namespace)?), cli)
    }

    /// Resolve the typed section `T` from this store.
    pub fn section_typed<T: Section>(&self) -> Result<T> {
        self.resolve(T::SPEC.namespace, None)?.typed::<T>()
    }

    /// Resolve every known section.
    pub fn resolve_all(&self) -> Result<Vec<Resolved>> {
        sections::SECTIONS
            .iter()
            .map(|s| self.resolve(s.namespace, None))
            .collect()
    }

    /// Store one field of a section, validating the whole section first.
    /// Returns the environment variable that currently hides the stored
    /// value, when one does.
    pub fn set_field(
        &self,
        namespace: &str,
        field: &str,
        value: serde_json::Value,
    ) -> Result<Option<&'static str>> {
        let s = spec(namespace)?;
        let f = s
            .field(field)
            .ok_or_else(|| ConfigError::UnknownField(namespace.to_string(), field.to_string()))?;
        if value.is_null() {
            return self.unset_field(namespace, field).map(|_| None);
        }
        if !f.kind.accepts(&value) {
            return Err(ConfigError::Invalid(format!(
                "{namespace}.{field} expects {}",
                match f.kind {
                    sections::Kind::Str | sections::Kind::Path => "a string".to_string(),
                    sections::Kind::Bool => "true or false".to_string(),
                    sections::Kind::U64 => "a whole number".to_string(),
                }
            )));
        }
        let override_env = s.overriding_env(field);
        let namespace = namespace.to_string();
        let field = field.to_string();
        let secrets = Arc::clone(&self.secrets);
        self.with_conn_cfg(move |handle| async move {
            let conn = handle.connect().await?;
            let mut section = read_section(&conn, &namespace).await?;
            section.insert(field, value);
            validate_namespace(&namespace, &section)?;
            let sealed = seal_section(&secrets, s, &section);
            write_section(&conn, &namespace, &sealed).await?;
            Ok(())
        })?;
        Ok(override_env)
    }

    /// Remove a stored field so the environment or the default applies.
    pub fn unset_field(&self, namespace: &str, field: &str) -> Result<bool> {
        let s = spec(namespace)?;
        if s.field(field).is_none() {
            return Err(ConfigError::UnknownField(
                namespace.to_string(),
                field.to_string(),
            ));
        }
        let namespace = namespace.to_string();
        let field = field.to_string();
        self.with_conn_cfg(move |handle| async move {
            let conn = handle.connect().await?;
            let mut section = read_section(&conn, &namespace).await?;
            let removed = section.remove(&field).is_some();
            if removed {
                write_section(&conn, &namespace, &section).await?;
            }
            Ok(removed)
        })
    }

    /// Replace a whole section after validating it.
    pub fn put_section(
        &self,
        namespace: &str,
        values: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        validate_namespace(namespace, values)?;
        let s = spec(namespace)?;
        let sealed = seal_section(self.secrets(), s, values);
        let namespace = namespace.to_string();
        self.with_conn_cfg(move |handle| async move {
            let conn = handle.connect().await?;
            write_section(&conn, &namespace, &sealed).await?;
            Ok(())
        })
    }
}

/// The first row of `sql`, after stepping the whole result set to
/// completion (a turso cursor holds the connection until it is finished).
pub(crate) async fn query_rows(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
) -> turso::Result<Vec<Row>> {
    let mut rows = conn.query(sql, params).await?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().await? {
        out.push(row);
    }
    Ok(out)
}

pub(crate) async fn query_one(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
) -> turso::Result<Option<Row>> {
    Ok(query_rows(conn, sql, params).await?.into_iter().next())
}

pub(crate) async fn table_exists(conn: &Connection, name: &str) -> turso::Result<bool> {
    let count: i64 = query_one(
        conn,
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        (name,),
    )
    .await?
    .map(|row| row.get::<i64>(0))
    .transpose()?
    .unwrap_or(0);
    Ok(count != 0)
}

async fn has_sealed_values(conn: &Connection) -> Result<bool> {
    let providers = table_exists(conn, "providers").await?
        && count_where(
            conn,
            "SELECT COUNT(*) FROM providers WHERE api_key LIKE 'enc:v1:%'",
        )
        .await?
            > 0;
    if providers {
        return Ok(true);
    }
    Ok(table_exists(conn, "config_sections").await?
        && count_where(
            conn,
            "SELECT COUNT(*) FROM config_sections WHERE payload_json LIKE '%enc:v1:%'",
        )
        .await?
            > 0)
}

async fn count_where(conn: &Connection, sql: &str) -> turso::Result<i64> {
    Ok(query_one(conn, sql, ())
        .await?
        .map(|row| row.get::<i64>(0))
        .transpose()?
        .unwrap_or(0))
}

pub(crate) async fn read_section(
    conn: &Connection,
    namespace: &str,
) -> turso::Result<serde_json::Map<String, serde_json::Value>> {
    let raw: Option<String> = query_one(
        conn,
        "SELECT payload_json FROM config_sections WHERE namespace = ?1",
        (namespace,),
    )
    .await
    .ok()
    .flatten()
    .and_then(|row| row.get::<String>(0).ok());
    Ok(raw
        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default())
}

pub(crate) async fn write_section(
    conn: &Connection,
    namespace: &str,
    values: &serde_json::Map<String, serde_json::Value>,
) -> turso::Result<()> {
    conn.execute(
        "INSERT INTO config_sections (namespace, schema_version, payload_json, revision, updated_at)
         VALUES (?1, 1, ?2, 1, ?3)
         ON CONFLICT(namespace) DO UPDATE SET
            schema_version  = excluded.schema_version,
            payload_json    = excluded.payload_json,
            revision        = config_sections.revision + 1,
            updated_at      = excluded.updated_at",
        turso::params![
            namespace,
            serde_json::Value::Object(values.clone()).to_string(),
            chrono_now_secs(),
        ],
    )
    .await?;
    Ok(())
}

fn chrono_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Open the secret fields of a stored section and drop unknown keys.
fn open_section(
    secrets: &SecretBox,
    spec: &SectionSpec,
    mut raw: serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let known: Vec<&str> = spec.fields.iter().map(|f| f.name).collect();
    raw.retain(|key, _| known.contains(&key.as_str()));
    for field in spec.fields.iter().filter(|f| f.secret) {
        if let Some(serde_json::Value::String(stored)) = raw.get(field.name).cloned() {
            raw.insert(
                field.name.to_string(),
                serde_json::Value::String(
                    secrets.reveal(&scope(spec.namespace, "", field.name), &stored)?,
                ),
            );
        }
    }
    Ok(raw)
}

fn seal_section(
    secrets: &SecretBox,
    spec: &SectionSpec,
    values: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    values
        .iter()
        .map(|(key, value)| {
            let sealed = match (spec.field(key), value) {
                (Some(f), serde_json::Value::String(text)) if f.secret && !is_sealed(text) => {
                    serde_json::Value::String(
                        secrets.protect(&scope(spec.namespace, "", key), text),
                    )
                }
                _ => value.clone(),
            };
            (key.clone(), sealed)
        })
        .collect()
}

/// Validate a section given by namespace rather than type.
fn validate_namespace(
    namespace: &str,
    values: &serde_json::Map<String, serde_json::Value>,
) -> Result<()> {
    sections::validate_values(namespace, values)
}

fn resolve_namespace(
    namespace: &str,
    db: Option<&serde_json::Map<String, serde_json::Value>>,
    cli: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Result<Resolved> {
    sections::resolve_values(namespace, db, cli)
}

/// Whether a value is the redaction placeholder written by an export.
pub fn is_redacted(value: &serde_json::Value) -> bool {
    matches!(value, serde_json::Value::String(s) if s == REDACTED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConfigSource;
    use serde_json::Value;

    fn store() -> ConfigStore {
        ConfigStore::open_in_memory().unwrap()
    }

    fn run_sql(store: &ConfigStore, sql: &'static str) {
        store
            .with_conn(move |handle| async move {
                let conn = handle.connect().await?;
                conn.execute(sql, ()).await?;
                Ok(())
            })
            .unwrap();
    }

    fn query_text(store: &ConfigStore, sql: &'static str) -> String {
        store
            .with_conn(move |handle| async move {
                let conn = handle.connect().await?;
                let row = query_one(&conn, sql, ()).await?.expect("a row");
                row.get::<String>(0)
            })
            .unwrap()
    }

    fn query_i64(store: &ConfigStore, sql: &'static str) -> i64 {
        store
            .with_conn(move |handle| async move {
                let conn = handle.connect().await?;
                let row = query_one(&conn, sql, ()).await?.expect("a row");
                row.get::<i64>(0)
            })
            .unwrap()
    }

    fn provider_table(store: &ConfigStore) {
        run_sql(
            store,
            "CREATE TABLE providers (
                name TEXT PRIMARY KEY, provider_type TEXT, base_url TEXT,
                api_key TEXT NOT NULL, auth_method TEXT)",
        );
    }

    #[test]
    fn set_get_and_unset_a_field() {
        let store = store();
        let r = store.resolve("runtime.http", None).unwrap();
        assert_eq!(r.origins["proxy_url"].source, ConfigSource::Default);
        store
            .set_field(
                "runtime.http",
                "proxy_url",
                Value::String("http://p:1".into()),
            )
            .unwrap();
        let r = store.resolve("runtime.http", None).unwrap();
        assert_eq!(r.values["proxy_url"], "http://p:1");
        assert_eq!(r.origins["proxy_url"].source, ConfigSource::Db);
        assert!(store.unset_field("runtime.http", "proxy_url").unwrap());
        assert!(!store.unset_field("runtime.http", "proxy_url").unwrap());
        assert_eq!(
            store.resolve("runtime.http", None).unwrap().origins["proxy_url"].source,
            ConfigSource::Default
        );
    }

    #[test]
    fn a_field_outside_the_section_is_refused() {
        let store = store();
        assert!(matches!(
            store.set_field("runtime.http", "not_a_field", Value::from(1)),
            Err(ConfigError::UnknownField(_, _))
        ));
        assert!(matches!(
            store.set_field("runtime.nope", "x", Value::from(1)),
            Err(ConfigError::UnknownNamespace(_))
        ));
        assert!(
            store
                .set_field(
                    "runtime.agent",
                    "tool_images",
                    Value::String("maybe".into())
                )
                .is_err()
        );
        // A rejected write leaves the stored section untouched.
        assert!(store.section("runtime.agent").unwrap().is_empty());
    }

    #[test]
    fn wrong_json_types_are_refused_before_they_are_stored() {
        let store = store();
        assert!(
            store
                .set_field("runtime.tectonic", "offline", Value::String("yes".into()))
                .is_err()
        );
        assert!(store.section("runtime.tectonic").unwrap().is_empty());
    }

    #[test]
    fn section_secrets_are_sealed_on_disk_and_opened_on_read() {
        let store = store();
        store
            .set_field(
                "runtime.oauth",
                "gemini_client_secret",
                Value::String("s3cr3t".into()),
            )
            .unwrap();
        let on_disk = query_text(
            &store,
            "SELECT payload_json FROM config_sections WHERE namespace = 'runtime.oauth'",
        );
        assert!(on_disk.contains("enc:v1:"), "{on_disk}");
        assert!(!on_disk.contains("s3cr3t"));
        assert_eq!(
            store.section("runtime.oauth").unwrap()["gemini_client_secret"],
            "s3cr3t"
        );
    }

    #[test]
    fn plaintext_provider_keys_are_sealed_once_and_idempotently() {
        let store = store();
        provider_table(&store);
        run_sql(
            &store,
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('openai', 'openai', 'u', 'sk-plain', 'api_key')",
        );
        run_sql(
            &store,
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('ollama', 'ollama', 'u', '', 'none')",
        );
        assert_eq!(store.migrate_plaintext_provider_keys().unwrap(), 1);
        assert_eq!(store.migrate_plaintext_provider_keys().unwrap(), 0);
        assert_eq!(
            store.meta(PROVIDERS_ENCRYPTED_META).unwrap().as_deref(),
            Some("1")
        );
        let (sealed, empty) = store
            .with_conn(|handle| async move {
                let conn = handle.connect().await?;
                let row = query_one(
                    &conn,
                    "SELECT (SELECT api_key FROM providers WHERE name = 'openai'),
                              (SELECT api_key FROM providers WHERE name = 'ollama')",
                    (),
                )
                .await?
                .expect("a row");
                Ok((row.get::<String>(0)?, row.get::<String>(1)?))
            })
            .unwrap();
        assert!(is_sealed(&sealed));
        assert_eq!(
            store
                .reveal(&scope("providers", "openai", "api_key"), &sealed)
                .unwrap(),
            "sk-plain"
        );
        assert!(
            store
                .reveal(&scope("providers", "gemini", "api_key"), &sealed)
                .is_err()
        );
        assert_eq!(empty, "");
    }

    #[test]
    fn missing_table_means_nothing_to_migrate() {
        assert_eq!(store().migrate_plaintext_provider_keys().unwrap(), 0);
    }

    #[test]
    fn legacy_display_settings_move_into_the_section() {
        let store = store();
        run_sql(
            &store,
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        );
        run_sql(&store, "INSERT INTO settings VALUES ('chat_only', '1')");
        run_sql(
            &store,
            "INSERT INTO settings VALUES ('collapse_thinking', '0')",
        );
        run_sql(
            &store,
            "INSERT INTO settings VALUES ('active_model', 'x:y')",
        );
        assert_eq!(store.migrate_legacy_display_settings().unwrap(), 2);
        assert_eq!(store.migrate_legacy_display_settings().unwrap(), 0);
        let display = store.section("runtime.display").unwrap();
        assert_eq!(display["chat_only"], true);
        assert_eq!(display["collapse_thinking"], false);
        assert!(display.get("active_model").is_none());
    }

    #[test]
    fn revision_increments_on_every_write() {
        let store = store();
        store
            .set_field("runtime.display", "chat_only", Value::Bool(true))
            .unwrap();
        store
            .set_field("runtime.display", "chat_only", Value::Bool(false))
            .unwrap();
        let revision = query_i64(
            &store,
            "SELECT revision FROM config_sections WHERE namespace = 'runtime.display'",
        );
        assert_eq!(revision, 2);
    }

    #[test]
    fn a_sealed_database_without_its_key_refuses_to_open() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("config.db");
        {
            let store = ConfigStore::open(&db).unwrap();
            store
                .set_field(
                    "runtime.oauth",
                    "gemini_client_secret",
                    Value::String("s".into()),
                )
                .unwrap();
        }
        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        let error = ConfigStore::open(&db).unwrap_err();
        assert!(matches!(error, ConfigError::KeyMissing { .. }), "{error}");
        // Nothing minted a replacement key behind the error.
        assert!(!dir.path().join(KEY_FILE).exists());
    }

    #[test]
    fn a_fresh_database_gets_an_owner_only_key() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("nested").join("config.db");
        ConfigStore::open(&db).unwrap();
        let key = dir.path().join("nested").join(KEY_FILE);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(std::fs::metadata(&key).unwrap().len(), 32);
        assert_eq!(ConfigStore::key_path_for(&db), key);
    }

    #[test]
    fn reopening_a_store_opens_what_the_last_one_sealed() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("config.db");
        ConfigStore::open(&db)
            .unwrap()
            .set_field(
                "runtime.oauth",
                "gemini_client_secret",
                Value::String("s".into()),
            )
            .unwrap();
        let reopened = ConfigStore::open(&db).unwrap();
        assert_eq!(
            reopened.section("runtime.oauth").unwrap()["gemini_client_secret"],
            "s"
        );
    }

    #[test]
    fn a_read_only_open_never_creates_a_key_or_seals_anything() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("config.db");
        {
            let writer = ConfigStore::open(&db).unwrap();
            provider_table(&writer);
            // A legacy row written by something other than this store.
            run_sql(
                &writer,
                "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
                 VALUES ('openai', 'openai', 'u', 'sk-legacy', 'api_key')",
            );
        }
        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        let key_path = dir.path().join(KEY_FILE);

        let reader = ConfigStore::open_existing_readonly(&db).unwrap().unwrap();
        assert!(!key_path.exists(), "a reader must not create the key");
        let stored = stored_api_key(&reader, "openai");
        assert_eq!(stored, "sk-legacy", "a reader must not migrate");
        // Legacy plaintext still reads.
        assert_eq!(
            reader
                .reveal(&scope("providers", "openai", "api_key"), &stored)
                .unwrap(),
            "sk-legacy"
        );
        // A missing database is `None`, and nothing is created.
        assert!(
            ConfigStore::open_existing_readonly(&dir.path().join("nope.db"))
                .unwrap()
                .is_none()
        );
        assert!(!dir.path().join("nope.db").exists());

        // The writing owner does migrate and seal.
        let owner = ConfigStore::open(&db).unwrap();
        assert!(key_path.exists());
        assert!(is_sealed(&stored_api_key(&owner, "openai")));
    }

    #[test]
    fn external_resource_keys_are_sealed_on_disk_and_opened_on_read() {
        let store = store();
        store
            .set_field(
                "external.resources",
                "pubmed_api_key",
                Value::String("ncbi-123".into()),
            )
            .unwrap();
        store
            .set_field(
                "external.resources",
                "pubmed_email",
                Value::String("user@lab.edu".into()),
            )
            .unwrap();

        let raw = query_text(
            &store,
            "SELECT payload_json FROM config_sections WHERE namespace = 'external.resources'",
        );
        assert!(!raw.contains("ncbi-123"), "secret must be sealed: {raw}");
        assert!(raw.contains("enc:v1:"), "expected sealed payload: {raw}");

        let typed: crate::ExternalResourcesConfig = store.section_typed().unwrap();
        assert_eq!(typed.pubmed_api_key.as_deref(), Some("ncbi-123"));
        assert_eq!(typed.pubmed_email.as_deref(), Some("user@lab.edu"));
    }

    fn stored_api_key(store: &ConfigStore, provider: &str) -> String {
        let provider = provider.to_string();
        store
            .with_conn(move |handle| async move {
                let conn = handle.connect().await?;
                let row = query_one(
                    &conn,
                    "SELECT api_key FROM providers WHERE name = ?1",
                    (provider,),
                )
                .await?
                .expect("a row");
                row.get::<String>(0)
            })
            .unwrap()
    }
}
