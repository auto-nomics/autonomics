//! Model bootstrap — persistence and resolution for the app database
//! (`app.db`: `providers` / `models` / `settings`).
//!
//! This module is the single source of truth for "which model does this
//! installation run" and for the schema of the three app tables. It is
//! split into three layers:
//!
//! 1. **Free functions over [`turso::Connection`]** — the SQL and row
//!    mappings. Asynchronous; the storage impl below is their only
//!    production caller, tests call them directly.
//! 2. **[`ModelStorage`]** — the async storage abstraction the daemon's
//!    model actor depends on. Swapping the engine (e.g. to a remote
//!    backend) means adding an impl, not touching consumers.
//! 3. **Resolution** — [`resolve_from_parts`] builds a [`Model`] from
//!    storage-independent parts (credentials + optional catalogue row),
//!    so both the sync helper and remote callers share one construction
//!    path. Model metadata comes from the SDK's built-in catalogue,
//!    falling back to the `models` table for entries imported from a
//!    remote catalogue.
//!
//! Production wiring (the gateway's model actor) serializes all access on
//! one task anyway; each call runs on the configuration store's database
//! thread, one connection per call.

use agentik_sdk::model::{Model, ModelInfo, ProviderConfig, ProviderType};
use async_trait::async_trait;
use turso::{Connection, IntoParams, Row};
use uuid::Uuid;

/// Every row of `sql`, read to completion (a turso cursor keeps the
/// connection busy until its last row has been stepped).
async fn query_rows(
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

async fn query_one(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
) -> turso::Result<Option<Row>> {
    Ok(query_rows(conn, sql, params).await?.into_iter().next())
}

/// Query a single INTEGER expression; `None` when the query failed or
/// returned no row.
async fn query_i64(conn: &Connection, sql: &str, params: impl IntoParams) -> Option<i64> {
    query_one(conn, sql, params)
        .await
        .ok()
        .flatten()
        .and_then(|row| row.get::<i64>(0).ok())
}

// ─────────────────────────────────────────────────────────────────────
// Schema
// ─────────────────────────────────────────────────────────────────────

/// The row name of the ChatGPT subscription provider.
pub const OPENAI_PROVIDER_ROW: &str = "openai";
/// The row name of the Gemini provider.
pub const GEMINI_PROVIDER_ROW: &str = "gemini";

/// Create the `providers` / `models` / `settings` tables if they don't
/// exist yet, and run the light column migrations for pre-existing
/// databases. Idempotent — safe to call on every startup.
pub async fn ensure_app_schema(conn: &Connection) -> turso::Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS providers (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            name            TEXT    NOT NULL UNIQUE,
            provider_type   TEXT    NOT NULL,
            base_url        TEXT    NOT NULL,
            api_key         TEXT    NOT NULL,
            auth_method     TEXT    NOT NULL DEFAULT 'Anthropic'
        )",
        (),
    )
    .await?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS models (
            id                          INTEGER PRIMARY KEY AUTOINCREMENT,
            model_name                  TEXT    NOT NULL,
            provider_id                 INTEGER NOT NULL,
            context_length              INTEGER NOT NULL DEFAULT 0,
            max_output_tokens           INTEGER NOT NULL DEFAULT 0,
            vision_ability              INTEGER NOT NULL DEFAULT 0,
            supports_function_calling   INTEGER NOT NULL DEFAULT 1,
            supports_streaming          INTEGER NOT NULL DEFAULT 1,
            supports_thinking           INTEGER NOT NULL DEFAULT 0,
            thinking_enabled            INTEGER NOT NULL DEFAULT 0,
            input_token_price           REAL    NOT NULL DEFAULT 0,
            output_token_price          REAL    NOT NULL DEFAULT 0,
            is_custom                   INTEGER NOT NULL DEFAULT 1,
            UNIQUE(provider_id, model_name),
            FOREIGN KEY (provider_id) REFERENCES providers(id) ON DELETE CASCADE
        )",
        (),
    )
    .await?;

    // Migration: add `thinking_enabled` to pre-existing databases where
    // the column doesn't exist yet. SQLite doesn't support ADD COLUMN IF
    // NOT EXISTS, so we probe PRAGMA table_info and ignore "duplicate
    // column" errors.
    let has_thinking_enabled: bool = {
        let cols = query_rows(conn, "PRAGMA table_info(models)", ()).await?;
        let mut found = false;
        for row in cols {
            if row.get::<String>(1)? == "thinking_enabled" {
                found = true;
                break;
            }
        }
        found
    };
    if !has_thinking_enabled {
        let _ = conn
            .execute(
                "ALTER TABLE models ADD COLUMN thinking_enabled INTEGER NOT NULL DEFAULT 0",
                (),
            )
            .await;
    }

    // Strategy groups (multi-model routing). Two tables: the group itself
    // and its ordered members. `CREATE IF NOT EXISTS` is the whole
    // migration — an upgraded database simply starts with zero groups.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS model_groups (
            id              TEXT    PRIMARY KEY,
            name            TEXT    NOT NULL UNIQUE,
            strategy        TEXT    NOT NULL,
            created_at      INTEGER NOT NULL,
            updated_at      INTEGER NOT NULL
        )",
        (),
    )
    .await?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS model_group_members (
            group_id        TEXT    NOT NULL,
            position        INTEGER NOT NULL,
            provider_name   TEXT    NOT NULL,
            model_name      TEXT    NOT NULL,
            weight          INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY (group_id, position),
            UNIQUE (group_id, provider_name, model_name),
            FOREIGN KEY (group_id) REFERENCES model_groups(id) ON DELETE CASCADE
        )",
        (),
    )
    .await?;

    migrate_models_unique_to_provider(conn).await?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS settings (
            key             TEXT PRIMARY KEY,
            value           TEXT NOT NULL
        )",
        (),
    )
    .await?;

    // Migration: switch persisted Gemini Code Assist base URL from the legacy host
    // to the current default (`daily-cloudcode-pa.googleapis.com`).
    conn.execute(
        "UPDATE providers
         SET base_url = ?1
         WHERE provider_type = 'gemini'
           AND RTRIM(base_url, '/') = ?2",
        turso::params![
            agentik_sdk::provider::gemini::oauth::GEMINI_CLI_BASE_URL,
            agentik_sdk::provider::gemini::oauth::LEGACY_GEMINI_CLI_BASE_URL,
        ],
    )
    .await?;

    Ok(())
}

/// Upgrade legacy model storage: add the built-in/custom origin and replace
/// the old globally-unique model name with a per-provider identity.
async fn migrate_models_unique_to_provider(conn: &Connection) -> turso::Result<()> {
    let cols = query_rows(conn, "PRAGMA table_info(models)", ()).await?;
    let mut has_is_custom = false;
    for row in cols {
        if row.get::<String>(1)? == "is_custom" {
            has_is_custom = true;
            break;
        }
    }
    if !has_is_custom {
        rebuild_models_table(conn, false).await?;
        return Ok(());
    }
    if models_unique_by_provider(conn).await? {
        return Ok(());
    }
    rebuild_models_table(conn, true).await?;
    Ok(())
}

async fn models_unique_by_provider(conn: &Connection) -> turso::Result<bool> {
    // Statement-form PRAGMAs: turso 0.7.2's table-valued `pragma_*`
    // functions leave the connection unable to publish later writes.
    let index_rows = query_rows(conn, "PRAGMA index_list(models)", ()).await?;
    let mut indexes = Vec::with_capacity(index_rows.len());
    for row in index_rows {
        indexes.push((
            row.get::<String>(1)?,
            row.get::<i64>(2)?,
            row.get::<String>(3)?,
        ));
    }

    for (index, unique, origin) in indexes {
        if unique == 0 || origin != "u" {
            continue;
        }
        let info_rows = query_rows(
            conn,
            &format!("PRAGMA index_info(\"{}\")", index.replace('"', "\"\"")),
            (),
        )
        .await?;
        let mut columns = Vec::with_capacity(info_rows.len());
        for row in info_rows {
            columns.push(row.get::<String>(2)?);
        }
        if columns == ["provider_id", "model_name"] {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn rebuild_models_table(conn: &Connection, preserve_is_custom: bool) -> turso::Result<()> {
    let foreign_keys_were_on = query_i64(conn, "PRAGMA foreign_keys", ())
        .await
        .unwrap_or(0);
    if foreign_keys_were_on != 0 {
        conn.execute_batch("PRAGMA foreign_keys=OFF").await?;
    }
    let copy_is_custom = if preserve_is_custom {
        ", is_custom"
    } else {
        ""
    };
    let result = conn
        .execute_batch(&format!(
            "BEGIN IMMEDIATE;
             DROP TABLE IF EXISTS models_new;
             CREATE TABLE models_new (
                 id                          INTEGER PRIMARY KEY AUTOINCREMENT,
                 model_name                  TEXT    NOT NULL,
                 provider_id                 INTEGER NOT NULL,
                 context_length              INTEGER NOT NULL DEFAULT 0,
                 max_output_tokens           INTEGER NOT NULL DEFAULT 0,
                 vision_ability              INTEGER NOT NULL DEFAULT 0,
                 supports_function_calling   INTEGER NOT NULL DEFAULT 1,
                 supports_streaming          INTEGER NOT NULL DEFAULT 1,
                 supports_thinking           INTEGER NOT NULL DEFAULT 0,
                 thinking_enabled            INTEGER NOT NULL DEFAULT 0,
                 input_token_price           REAL    NOT NULL DEFAULT 0,
                 output_token_price          REAL    NOT NULL DEFAULT 0,
                 is_custom                   INTEGER NOT NULL DEFAULT 1,
                 UNIQUE(provider_id, model_name),
                 FOREIGN KEY (provider_id) REFERENCES providers(id) ON DELETE CASCADE
             );
             INSERT INTO models_new (
                 id, model_name, provider_id, context_length, max_output_tokens,
                 vision_ability, supports_function_calling, supports_streaming,
                 supports_thinking, thinking_enabled, input_token_price, output_token_price
             )
             SELECT id, model_name, provider_id, context_length, max_output_tokens,
                    vision_ability, supports_function_calling, supports_streaming,
                    supports_thinking, thinking_enabled, input_token_price, output_token_price
                    {copy_is_custom}
             FROM models;
             DROP TABLE models;
             ALTER TABLE models_new RENAME TO models;
             COMMIT;",
        ))
        .await;
    if foreign_keys_were_on != 0 {
        conn.execute_batch("PRAGMA foreign_keys=ON").await?;
    }
    result
}

// ─────────────────────────────────────────────────────────────────────
// Row mappings
// ─────────────────────────────────────────────────────────────────────

/// A row from the `providers` table.
// Mirrors the `providers` table schema; not every column is consumed yet.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)]
pub struct ProviderRow {
    pub id: i64,
    pub name: String,
    pub provider_type: String,
    pub base_url: String,
    pub api_key: String,
    pub auth_method: String,
}

impl ProviderRow {
    pub async fn all(conn: &Connection) -> turso::Result<Vec<ProviderRow>> {
        let rows = query_rows(
            conn,
            "SELECT id, name, provider_type, base_url, api_key, auth_method FROM providers ORDER BY id",
            (),
        )
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ProviderRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    provider_type: row.get(2)?,
                    base_url: row.get(3)?,
                    api_key: row.get(4)?,
                    auth_method: row.get(5)?,
                })
            })
            .collect()
    }
}

/// A row from the `models` table — a user-added model or a provider's
/// remote-catalogue import (e.g. OpenRouter's `/v1/models`). Mirrors the
/// [`ModelInfo`](agentik_sdk::model::ModelInfo) columns that survive a DB
/// round-trip.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ModelRow {
    pub model_name: String,
    /// Owning provider's `name` (== its provider-type string).
    pub provider_name: String,
    pub context_length: u64,
    pub max_output_tokens: u64,
    pub vision_ability: bool,
    pub supports_function_calling: bool,
    pub supports_streaming: bool,
    pub supports_thinking: bool,
    pub thinking_enabled: bool,
    pub input_token_price: f64,
    pub output_token_price: f64,
    /// True when the entry is user-added, edited, or catalogue-imported.
    /// SDK presets are `false` and remain read-only in the TUI.
    #[serde(default)]
    pub custom: bool,
}

impl ModelRow {
    /// All model rows joined with their provider name, ordered by model name.
    pub async fn all(conn: &Connection) -> turso::Result<Vec<ModelRow>> {
        let rows = query_rows(
            conn,
            "SELECT m.model_name, p.name, m.context_length, m.max_output_tokens,
                    m.vision_ability, m.supports_function_calling, m.supports_streaming,
                    m.supports_thinking, m.thinking_enabled,
                    m.input_token_price, m.output_token_price
                    , m.is_custom
             FROM models m JOIN providers p ON p.id = m.provider_id
             ORDER BY m.model_name",
            (),
        )
        .await?;
        rows.iter().map(row_to_model).collect()
    }

    /// Look up a single model by (provider name, model name).
    pub async fn find(
        conn: &Connection,
        provider_name: &str,
        model_name: &str,
    ) -> Option<ModelRow> {
        query_one(
            conn,
            "SELECT m.model_name, p.name, m.context_length, m.max_output_tokens,
                    m.vision_ability, m.supports_function_calling, m.supports_streaming,
                    m.supports_thinking, m.thinking_enabled,
                    m.input_token_price, m.output_token_price
                    , m.is_custom
             FROM models m JOIN providers p ON p.id = m.provider_id
             WHERE p.name = ?1 AND m.model_name = ?2",
            turso::params![provider_name, model_name],
        )
        .await
        .ok()
        .flatten()
        .and_then(|row| row_to_model(&row).ok())
    }

    /// Convert to a metadata-only [`ModelInfo`](agentik_sdk::model::ModelInfo)
    /// — `provider_id` is left nil; the caller binds it when constructing
    /// the provider config.
    pub fn to_model_info(&self) -> agentik_sdk::model::ModelInfo {
        agentik_sdk::model::ModelInfo {
            model_name: self.model_name.clone(),
            provider_id: Uuid::nil(),
            context_length: self.context_length,
            max_output_tokens: self.max_output_tokens,
            vision_ability: self.vision_ability,
            supports_function_calling: self.supports_function_calling,
            supports_streaming: self.supports_streaming,
            supports_thinking: self.supports_thinking,
            thinking_enabled: self.thinking_enabled,
            input_token_price: self.input_token_price,
            output_token_price: self.output_token_price,
            custom: self.custom,
            ..Default::default()
        }
    }
}

/// Map one SELECT row (column order as in [`ModelRow::all`]) to a `ModelRow`.
/// SQLite integers are read as `i64` and losslessly widened.
fn row_to_model(row: &Row) -> turso::Result<ModelRow> {
    Ok(ModelRow {
        model_name: row.get(0)?,
        provider_name: row.get(1)?,
        context_length: row.get::<i64>(2)?.max(0) as u64,
        max_output_tokens: row.get::<i64>(3)?.max(0) as u64,
        vision_ability: row.get::<i64>(4)? != 0,
        supports_function_calling: row.get::<i64>(5)? != 0,
        supports_streaming: row.get::<i64>(6)? != 0,
        supports_thinking: row.get::<i64>(7)? != 0,
        thinking_enabled: row.get::<i64>(8)? != 0,
        input_token_price: row.get(9)?,
        output_token_price: row.get(10)?,
        custom: row.get::<i64>(11)? != 0,
    })
}

// ─────────────────────────────────────────────────────────────────────
// Free SQL helpers (single-writer style, over `&Connection`)
// ─────────────────────────────────────────────────────────────────────

/// Provider credentials as needed to build a [`Model`].
#[derive(Debug, Clone)]
pub struct ProviderAuth {
    pub provider_type: String,
    pub api_key: String,
    pub base_url: String,
}

/// Look up a provider's credentials by row name.
async fn provider_auth(conn: &Connection, name: &str) -> Option<ProviderAuth> {
    let row = query_one(
        conn,
        "SELECT api_key, base_url, provider_type FROM providers WHERE name = ?1",
        (name,),
    )
    .await
    .ok()
    .flatten()?;
    Some(ProviderAuth {
        provider_type: row.get(2).ok()?,
        api_key: row.get(0).ok()?,
        base_url: row.get(1).ok()?,
    })
}

/// Insert or update a provider row (credentials + base URL). The stored
/// `auth_method` is derived from the provider type's default — the column
/// is not user-editable.
pub async fn save_provider(conn: &Connection, params: &SaveProviderParams) -> StorageResult<()> {
    if params.provider_type.trim().eq_ignore_ascii_case("acp") {
        return Err(ModelStorageError::Message(
            "ACP harnesses are managed independently under ACP Harnesses, not as model providers"
                .into(),
        ));
    }
    let provider_type = ProviderType::from(params.provider_type.as_str());
    let auth_method = if provider_type == ProviderType::Gemini
        && !agentik_sdk::provider::gemini::oauth::looks_like_token_blob(&params.api_key)
    {
        agentik_sdk::http::auth::AuthMethod::GeminiApiKey
            .storage_tag()
            .to_string()
    } else {
        agentik_sdk::provider::registry::default_auth_method(&provider_type)
            .storage_tag()
            .to_string()
    };
    let existing: Option<i64> = query_i64(
        conn,
        "SELECT id FROM providers WHERE name = ?1",
        (params.name.as_str(),),
    )
    .await;
    let result = if let Some(id) = existing {
        conn.execute(
            "UPDATE providers SET api_key = ?1, base_url = ?2, auth_method = ?3 WHERE id = ?4",
            turso::params![
                params.api_key.as_str(),
                params.base_url.as_str(),
                auth_method.as_str(),
                id
            ],
        )
        .await
    } else {
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            turso::params![
                params.name.as_str(),
                params.provider_type.as_str(),
                params.base_url.as_str(),
                params.api_key.as_str(),
                auth_method.as_str()
            ],
        )
        .await
    };
    result?;
    Ok(())
}

/// New-provider parameters (mirrors the HTTP `SaveProviderRequest` without
/// tying this module to the wire type).
#[derive(Debug, Clone)]
pub struct SaveProviderParams {
    pub name: String,
    pub provider_type: String,
    pub base_url: String,
    pub api_key: String,
}

/// Insert or update a user-owned model row. `original_model_name` identifies
/// the row being renamed; `None` creates a new custom model.
#[derive(Debug, Clone)]
pub struct SaveModelParams {
    pub provider_name: String,
    pub original_model_name: Option<String>,
    pub model: ModelRow,
}

/// Parameters for removing a custom model row. Built-in SDK presets are
/// protected at this layer; see [`delete_model`].
#[derive(Debug, Clone)]
pub struct DeleteModelParams {
    pub provider_name: String,
    pub model_name: String,
}

pub async fn save_model(
    conn: &Connection,
    params: &SaveModelParams,
) -> Result<(), ModelStorageError> {
    let model_name = params.model.model_name.trim();
    if model_name.is_empty() || model_name.contains(':') {
        return Err(ModelStorageError::Message(
            "model name must be non-empty and must not contain ':'".into(),
        ));
    }
    if params.model.context_length == 0 || params.model.max_output_tokens == 0 {
        return Err(ModelStorageError::Message(
            "context length and max output must be greater than zero".into(),
        ));
    }
    if params.model.thinking_enabled && !params.model.supports_thinking {
        return Err(ModelStorageError::Message(
            "thinking enabled requires thinking support".into(),
        ));
    }

    let provider_id: i64 = query_one(
        conn,
        "SELECT id FROM providers WHERE name = ?1",
        (params.provider_name.as_str(),),
    )
    .await
    .map_err(|_| {
        ModelStorageError::Message(format!(
            "provider `{}` is not configured",
            params.provider_name
        ))
    })?
    .and_then(|row| row.get::<i64>(0).ok())
    .ok_or_else(|| {
        ModelStorageError::Message(format!(
            "provider `{}` is not configured",
            params.provider_name
        ))
    })?;

    let original = params
        .original_model_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if let Some(original) = original {
        if ModelRow::find(conn, &params.provider_name, original)
            .await
            .is_none()
        {
            return Err(ModelStorageError::Message(format!(
                "custom model `{original}` was not found"
            )));
        }
    }

    let duplicate = query_i64(
        conn,
        "SELECT COUNT(*) FROM models m JOIN providers p ON p.id = m.provider_id
         WHERE p.name = ?1 AND m.model_name = ?2 AND (?3 IS NULL OR m.model_name <> ?3)",
        turso::params![params.provider_name.as_str(), model_name, original],
    )
    .await
    .unwrap_or(0);
    if duplicate > 0 {
        return Err(ModelStorageError::Message(format!(
            "model `{model_name}` already exists for `{}`",
            params.provider_name
        )));
    }

    if let Some(original) = original {
        conn.execute(
            "UPDATE models SET
                 model_name = ?1, context_length = ?2, max_output_tokens = ?3,
                 vision_ability = ?4, supports_function_calling = ?5,
                 supports_streaming = ?6, supports_thinking = ?7,
                 thinking_enabled = ?8, input_token_price = ?9,
                 output_token_price = ?10, is_custom = 1
             WHERE provider_id = ?11 AND model_name = ?12",
            turso::params![
                model_name,
                params.model.context_length as i64,
                params.model.max_output_tokens as i64,
                params.model.vision_ability as i64,
                params.model.supports_function_calling as i64,
                params.model.supports_streaming as i64,
                params.model.supports_thinking as i64,
                params.model.thinking_enabled as i64,
                params.model.input_token_price,
                params.model.output_token_price,
                provider_id,
                original
            ],
        )
        .await?;
        if original != model_name {
            let old_spec = format!("{}:{original}", params.provider_name);
            let new_spec = format!("{}:{model_name}", params.provider_name);
            conn.execute(
                "UPDATE settings SET value = ?1 WHERE key = 'active_model' AND value = ?2",
                turso::params![new_spec.as_str(), old_spec.as_str()],
            )
            .await?;
        }
    } else {
        conn.execute(
            "INSERT INTO models (
                 model_name, provider_id, context_length, max_output_tokens,
                 vision_ability, supports_function_calling, supports_streaming,
                 supports_thinking, thinking_enabled, input_token_price,
                 output_token_price, is_custom
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1)",
            turso::params![
                model_name,
                provider_id,
                params.model.context_length as i64,
                params.model.max_output_tokens as i64,
                params.model.vision_ability as i64,
                params.model.supports_function_calling as i64,
                params.model.supports_streaming as i64,
                params.model.supports_thinking as i64,
                params.model.thinking_enabled as i64,
                params.model.input_token_price,
                params.model.output_token_price
            ],
        )
        .await?;
    }
    Ok(())
}

/// Remove a custom model row. Built-in SDK presets (`is_custom = 0`) are
/// refused at this layer so the storage backend never silently deletes a
/// read-only row, regardless of which caller triggered the request.
///
/// The active-model spec (if pointing at this row) is intentionally left
/// dangling: `resolve_model_spec` treats an unknown spec as None and the
/// next invocation falls back to the default model. A best-effort rewrite
/// here would race against concurrent UI updates and bring no real
/// recovery benefit.
pub async fn delete_model(
    conn: &Connection,
    params: &DeleteModelParams,
) -> Result<(), ModelStorageError> {
    let model_name = params.model_name.trim();
    if model_name.is_empty() {
        return Err(ModelStorageError::Message(
            "model name must not be empty".into(),
        ));
    }
    if model_name.contains(':') {
        return Err(ModelStorageError::Message(
            "model name must not contain ':'".into(),
        ));
    }

    let row = ModelRow::find(conn, &params.provider_name, model_name)
        .await
        .ok_or_else(|| {
            ModelStorageError::Message(format!(
                "custom model `{model_name}` was not found for provider `{}`",
                params.provider_name
            ))
        })?;
    if !row.custom {
        return Err(ModelStorageError::Message(format!(
            "model `{model_name}` is a built-in preset and cannot be deleted"
        )));
    }

    let affected = conn
        .execute(
            "DELETE FROM models
             WHERE provider_id = (SELECT id FROM providers WHERE name = ?1)
               AND model_name = ?2",
            turso::params![params.provider_name.as_str(), model_name],
        )
        .await?;
    if affected == 0 {
        return Err(ModelStorageError::Message(format!(
            "custom model `{model_name}` was not found for provider `{}`",
            params.provider_name
        )));
    }
    Ok(())
}

/// Read the ChatGPT token blob JSON stored in a provider row's `api_key`.
pub async fn chatgpt_blob_json(conn: &Connection, provider: &str) -> Option<String> {
    query_one(
        conn,
        "SELECT api_key FROM providers WHERE name = ?1",
        (provider,),
    )
    .await
    .ok()
    .flatten()
    .and_then(|row| row.get::<String>(0).ok())
}

/// Persist a ChatGPT token blob JSON to the openai provider row.
pub async fn save_chatgpt_blob_json(conn: &Connection, blob_json: &str) -> turso::Result<()> {
    let base_url = agentik_sdk::provider::registry::default_base_url(&ProviderType::Openai)
        .unwrap_or_default()
        .to_string();
    let existing = query_i64(
        conn,
        "SELECT id FROM providers WHERE name = ?1",
        (OPENAI_PROVIDER_ROW,),
    )
    .await;
    let result = if let Some(id) = existing {
        conn.execute(
            "UPDATE providers SET api_key = ?1, base_url = ?2, auth_method = 'chatgpt' WHERE id = ?3",
            turso::params![blob_json, base_url.as_str(), id],
        )
        .await
    } else {
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('openai', 'openai', ?1, ?2, 'chatgpt')",
            turso::params![base_url.as_str(), blob_json],
        )
        .await
    };
    result.map(|_| ())
}

/// Read the Gemini token blob JSON stored in the gemini provider row's `api_key`.
pub async fn gemini_blob_json(conn: &Connection, provider: &str) -> Option<String> {
    query_one(
        conn,
        "SELECT api_key FROM providers WHERE name = ?1",
        (provider,),
    )
    .await
    .ok()
    .flatten()
    .and_then(|row| row.get::<String>(0).ok())
    .filter(|raw| agentik_sdk::provider::gemini::oauth::looks_like_token_blob(raw))
}

/// Persist a Gemini OAuth token blob JSON to the gemini provider row.
pub async fn save_gemini_blob_json(
    conn: &Connection,
    blob_json: &str,
    base_url: &str,
) -> turso::Result<()> {
    let base_url = if base_url.trim().is_empty() {
        agentik_sdk::provider::registry::default_base_url(&ProviderType::Gemini)
            .unwrap_or_default()
            .to_string()
    } else {
        base_url.to_string()
    };
    let existing = query_i64(
        conn,
        "SELECT id FROM providers WHERE name = ?1",
        (GEMINI_PROVIDER_ROW,),
    )
    .await;
    let result = if let Some(id) = existing {
        conn.execute(
            "UPDATE providers SET api_key = ?1, base_url = ?2, auth_method = 'gemini_oauth' WHERE id = ?3",
            turso::params![blob_json, base_url.as_str(), id],
        )
        .await
    } else {
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('gemini', 'gemini', ?1, ?2, 'gemini_oauth')",
            turso::params![base_url.as_str(), blob_json],
        )
        .await
    };
    result.map(|_| ())
}

/// Upsert a freshly fetched catalogue without deleting user-owned custom
/// models. This is atomic, so a mid-loop failure cannot leave a partial
/// refresh.
pub async fn replace_provider_models(
    conn: &mut Connection,
    provider_name: &str,
    models: &[ModelInfo],
) -> turso::Result<usize> {
    let tx = conn.transaction().await?;
    let provider_id = query_one(
        &tx,
        "SELECT id FROM providers WHERE name = ?1",
        (provider_name,),
    )
    .await?
    .ok_or_else(|| turso::Error::Misuse(format!("provider `{provider_name}` is not configured")))?
    .get::<i64>(0)?;
    for m in models {
        tx.execute(
            "INSERT OR REPLACE INTO models (model_name, provider_id, context_length,
             max_output_tokens, vision_ability, supports_function_calling, supports_streaming,
             supports_thinking, thinking_enabled, input_token_price, output_token_price,
             is_custom)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
             ON CONFLICT(provider_id, model_name) DO UPDATE SET
                 context_length = excluded.context_length,
                 max_output_tokens = excluded.max_output_tokens,
                 vision_ability = excluded.vision_ability,
                 supports_function_calling = excluded.supports_function_calling,
                 supports_streaming = excluded.supports_streaming,
                 supports_thinking = excluded.supports_thinking,
                 thinking_enabled = excluded.thinking_enabled,
                 input_token_price = excluded.input_token_price,
                 output_token_price = excluded.output_token_price,
                 is_custom = excluded.is_custom",
            turso::params![
                m.model_name.as_str(),
                provider_id,
                m.context_length as i64,
                m.max_output_tokens as i64,
                m.vision_ability as i64,
                m.supports_function_calling as i64,
                m.supports_streaming as i64,
                m.supports_thinking as i64,
                m.thinking_enabled as i64,
                m.input_token_price,
                m.output_token_price,
                1,
            ],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(models.len())
}

/// The `active_model` setting's raw `"provider_name:model_name"` spec,
/// when one is configured.
pub async fn active_model_spec(conn: &Connection) -> Option<String> {
    get_setting(conn, "active_model").await
}

/// Read one `settings` row. Missing key → `None`; a real DB error also
/// degrades to `None` (settings are best-effort display state).
pub async fn get_setting(conn: &Connection, key: &str) -> Option<String> {
    query_one(conn, "SELECT value FROM settings WHERE key = ?1", (key,))
        .await
        .ok()
        .flatten()
        .and_then(|row| row.get::<String>(0).ok())
}

/// Write one `settings` row.
pub async fn put_setting(conn: &Connection, key: &str, value: &str) -> turso::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        turso::params![key, value],
    )
    .await
    .map(|_| ())
}

// ─────────────────────────────────────────────────────────────────────
// Strategy groups
// ─────────────────────────────────────────────────────────────────────

/// Prefix marking a model-selection string that names a strategy group
/// rather than a single `provider:model`. Provider names cannot contain
/// `:`, so `group:<id>` never collides with a model spec.
pub const GROUP_SPEC_PREFIX: &str = "group:";

/// How a group picks a member for a new turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupStrategy {
    /// First healthy eligible member; later members are fallbacks.
    Failover,
    /// Sample among healthy eligible members by relative weight.
    Weighted,
}

impl GroupStrategy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "failover" => Some(Self::Failover),
            "weighted" => Some(Self::Weighted),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failover => "failover",
            Self::Weighted => "weighted",
        }
    }
}

/// One member of a strategy group. Members are identified by provider
/// *and* model name: two providers can deploy the same model name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupMemberRow {
    /// Zero-based position; the failover order.
    pub position: u32,
    pub provider_name: String,
    pub model_name: String,
    /// Relative weight for [`GroupStrategy::Weighted`]; must be positive.
    pub weight: u32,
}

impl GroupMemberRow {
    /// The `provider_name:model_name` selection string for this member.
    pub fn spec(&self) -> String {
        format!("{}:{}", self.provider_name, self.model_name)
    }
}

/// A row from the `model_groups` table with its ordered members.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroupRow {
    /// Stable id; the name is mutable, references go through the id.
    pub id: String,
    pub name: String,
    pub strategy: GroupStrategy,
    pub members: Vec<GroupMemberRow>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Default for GroupRow {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            strategy: GroupStrategy::Failover,
            members: Vec::new(),
            created_at: 0,
            updated_at: 0,
        }
    }
}

impl GroupRow {
    /// The `group:<id>` selection string for this group.
    pub fn spec(&self) -> String {
        format!("{GROUP_SPEC_PREFIX}{}", self.id)
    }
}

/// What a model-selection string names: a strategy group or a single
/// `provider:model`. Every place that accepts a selection (daemon
/// default, per-agent preference) understands both forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSelection {
    Group(String),
    Model(String),
}

pub fn parse_selection(spec: &str) -> ModelSelection {
    match spec.strip_prefix(GROUP_SPEC_PREFIX) {
        Some(id) if !id.is_empty() => ModelSelection::Group(id.to_string()),
        _ => ModelSelection::Model(spec.to_string()),
    }
}

async fn all_groups(conn: &Connection) -> turso::Result<Vec<GroupRow>> {
    let group_rows = query_rows(
        conn,
        "SELECT id, name, strategy, created_at, updated_at FROM model_groups ORDER BY created_at, id",
        (),
    )
    .await?;
    let mut groups: Vec<GroupRow> = Vec::with_capacity(group_rows.len());
    for row in group_rows {
        let strategy: String = row.get(2)?;
        groups.push(GroupRow {
            id: row.get(0)?,
            name: row.get(1)?,
            strategy: GroupStrategy::parse(&strategy).unwrap_or(GroupStrategy::Failover),
            members: Vec::new(),
            created_at: row.get(3)?,
            updated_at: row.get(4)?,
        });
    }
    let member_rows = query_rows(
        conn,
        "SELECT group_id, provider_name, model_name, weight FROM model_group_members
         ORDER BY group_id, position",
        (),
    )
    .await?;
    for row in member_rows {
        let group_id: String = row.get(0)?;
        let member = GroupMemberRow {
            position: 0,
            provider_name: row.get(1)?,
            model_name: row.get(2)?,
            weight: row.get::<i64>(3)?.max(0) as u32,
        };
        if let Some(group) = groups.iter_mut().find(|group| group.id == group_id) {
            let mut member = member;
            member.position = group.members.len() as u32;
            group.members.push(member);
        }
    }
    Ok(groups)
}

/// Insert or replace a strategy group together with its members, after
/// validating the invariants the runtime relies on.
pub async fn save_group(conn: &mut Connection, group: &GroupRow) -> Result<(), ModelStorageError> {
    if group.id.trim().is_empty() {
        return Err(ModelStorageError::Message(
            "group id must not be empty".into(),
        ));
    }
    let name = group.name.trim();
    if name.is_empty() {
        return Err(ModelStorageError::Message(
            "group name must not be empty".into(),
        ));
    }
    if group.members.is_empty() {
        return Err(ModelStorageError::Message(format!(
            "group `{name}` needs at least one member"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    for member in &group.members {
        if member.provider_name.trim().is_empty() || member.model_name.trim().is_empty() {
            return Err(ModelStorageError::Message(format!(
                "group `{name}` has a member without a provider or model name"
            )));
        }
        if member.weight == 0 {
            return Err(ModelStorageError::Message(format!(
                "group `{name}` member `{}`:{} must have a positive weight",
                member.provider_name, member.model_name
            )));
        }
        if !seen.insert((member.provider_name.as_str(), member.model_name.as_str())) {
            return Err(ModelStorageError::Message(format!(
                "group `{name}` lists `{}`:{} more than once",
                member.provider_name, member.model_name
            )));
        }
    }

    let tx = conn.transaction().await?;
    let now = chrono::Utc::now().timestamp_millis();
    // 0 when the group is new: take the caller's creation stamp, else now.
    let stored: i64 = query_i64(
        &tx,
        "SELECT COALESCE(MAX(created_at), 0) FROM model_groups WHERE id = ?1",
        (group.id.as_str(),),
    )
    .await
    .unwrap_or(0);
    let created_at = if stored > 0 {
        stored
    } else {
        group.created_at.max(now)
    };
    tx.execute(
        "INSERT OR REPLACE INTO model_groups (id, name, strategy, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        turso::params![
            group.id.as_str(),
            name,
            group.strategy.as_str(),
            created_at,
            now
        ],
    )
    .await?;
    // Members are replaced wholesale: the (group, position) key makes a
    // position-by-position UPDATE unable to shrink the list.
    tx.execute(
        "DELETE FROM model_group_members WHERE group_id = ?1",
        (group.id.as_str(),),
    )
    .await?;
    // Position is the list order; a caller's stale `position` values
    // (or duplicates) must not leak into the failover order.
    for (position, member) in group.members.iter().enumerate() {
        tx.execute(
            "INSERT INTO model_group_members (group_id, position, provider_name, model_name, weight)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            turso::params![
                group.id.as_str(),
                position as i64,
                member.provider_name.as_str(),
                member.model_name.as_str(),
                i64::from(member.weight)
            ],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────
// Storage abstraction
// ─────────────────────────────────────────────────────────────────────

/// Errors surfaced by a [`ModelStorage`] backend.
#[derive(Debug, thiserror::Error)]
pub enum ModelStorageError {
    #[error("database error: {0}")]
    Db(#[from] turso::Error),
    #[error("configuration store: {0}")]
    Config(#[from] autonomics_config::ConfigError),
    #[error("{0}")]
    Message(String),
}

pub type StorageResult<T> = std::result::Result<T, ModelStorageError>;

/// Async storage facade over the app database — the seam the daemon's
/// model actor depends on. Methods map one-to-one onto the free SQL
/// helpers above; the default turso impl runs each call on the
/// configuration store's database thread.
#[async_trait]
pub trait ModelStorage: Send + Sync {
    async fn providers(&self) -> StorageResult<Vec<ProviderRow>>;
    async fn models(&self) -> StorageResult<Vec<ModelRow>>;
    async fn find_model(
        &self,
        provider_name: &str,
        model_name: &str,
    ) -> StorageResult<Option<ModelRow>>;
    async fn provider_auth(&self, name: &str) -> StorageResult<Option<ProviderAuth>>;
    async fn active_model_spec(&self) -> StorageResult<Option<String>>;
    async fn set_active_model(&self, spec: &str) -> StorageResult<()>;
    async fn save_provider(&self, params: &SaveProviderParams) -> StorageResult<()>;
    async fn save_model(&self, params: &SaveModelParams) -> StorageResult<()>;
    async fn delete_model(&self, params: &DeleteModelParams) -> StorageResult<()>;
    async fn replace_provider_models(
        &self,
        provider_name: &str,
        models: &[ModelInfo],
    ) -> StorageResult<usize>;
    async fn chatgpt_blob_json(&self) -> StorageResult<Option<String>>;
    async fn save_chatgpt_blob_json(&self, blob_json: &str) -> StorageResult<()>;
    async fn gemini_blob_json(&self) -> StorageResult<Option<String>>;
    async fn save_gemini_blob_json(&self, blob_json: &str, base_url: &str) -> StorageResult<()>;
    async fn get_setting(&self, key: &str) -> StorageResult<Option<String>>;
    async fn put_setting(&self, key: &str, value: &str) -> StorageResult<()>;
    /// Every strategy group with its ordered members.
    async fn groups(&self) -> StorageResult<Vec<GroupRow>>;
    /// Validate and insert or replace a strategy group.
    async fn save_group(&self, group: &GroupRow) -> StorageResult<()>;
    /// Delete a strategy group. `false` when no group has that id.
    async fn delete_group(&self, id: &str) -> StorageResult<bool>;
}

/// The default [`ModelStorage`]: the unified configuration database
/// (`config.db`) through [`autonomics_config::ConfigStore`], with foreign
/// keys on and the schema ensured. Opening it also seals every provider
/// `api_key` that an older version left as plaintext. The daemon must
/// hold the instance lock before opening it.
#[derive(Debug)]
pub struct ConfigModelStorage {
    store: autonomics_config::ConfigStore,
}

/// Open one provider's stored credential. A credential that cannot be
/// opened (sealed with a key that is no longer available) reads as *not
/// configured* instead of failing the whole read: one provider whose
/// secret is lost must not keep the daemon from starting or from listing
/// the others.
fn open_credential(provider: &str, stored: &str, store: &autonomics_config::ConfigStore) -> String {
    match store.reveal(&key_scope(provider), stored) {
        Ok(opened) => opened,
        Err(error) => {
            tracing::warn!(
                provider,
                %error,
                "stored credential cannot be opened; the provider reads as having no credential \
                 until it is entered again"
            );
            String::new()
        }
    }
}

/// The sealing scope of a provider row's `api_key`.
fn key_scope(provider: &str) -> String {
    autonomics_config::scope("providers", provider, "api_key")
}

impl ConfigModelStorage {
    pub fn open(path: &std::path::Path) -> StorageResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ModelStorageError::Message(format!("create {}: {e}", parent.display()))
            })?;
        }
        let store = autonomics_config::ConfigStore::open(path)?;
        store.with_conn(|handle| async move {
            let conn = handle.connect().await?;
            ensure_app_schema(&conn).await
        })?;
        store.migrate_plaintext_provider_keys()?;
        Ok(Self { store })
    }

    /// The underlying configuration store.
    pub fn config_store(&self) -> &autonomics_config::ConfigStore {
        &self.store
    }

    fn with_db<T, F, Fut>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(autonomics_config::DbHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = turso::Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        Ok(self.store.with_conn(f)?)
    }
}

#[async_trait]
impl ModelStorage for ConfigModelStorage {
    async fn providers(&self) -> StorageResult<Vec<ProviderRow>> {
        let mut rows = self.with_db(|handle| async move {
            let conn = handle.connect().await?;
            ProviderRow::all(&conn).await
        })?;
        for row in &mut rows {
            row.api_key = open_credential(&row.name, &row.api_key, &self.store);
        }
        Ok(rows)
    }

    async fn models(&self) -> StorageResult<Vec<ModelRow>> {
        self.with_db(|handle| async move {
            let conn = handle.connect().await?;
            ModelRow::all(&conn).await
        })
    }

    async fn find_model(
        &self,
        provider_name: &str,
        model_name: &str,
    ) -> StorageResult<Option<ModelRow>> {
        let provider_name = provider_name.to_string();
        let model_name = model_name.to_string();
        self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            Ok(ModelRow::find(&conn, &provider_name, &model_name).await)
        })
    }

    async fn provider_auth(&self, name: &str) -> StorageResult<Option<ProviderAuth>> {
        let row_name = name.to_string();
        let auth = self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            Ok(provider_auth(&conn, &row_name).await)
        })?;
        Ok(auth.map(|auth| ProviderAuth {
            provider_type: auth.provider_type,
            base_url: auth.base_url,
            api_key: open_credential(name, &auth.api_key, &self.store),
        }))
    }

    async fn active_model_spec(&self) -> StorageResult<Option<String>> {
        self.with_db(|handle| async move {
            let conn = handle.connect().await?;
            Ok(active_model_spec(&conn).await)
        })
    }

    async fn set_active_model(&self, spec: &str) -> StorageResult<()> {
        let spec = spec.to_string();
        self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            put_setting(&conn, "active_model", &spec).await
        })
    }

    async fn save_provider(&self, params: &SaveProviderParams) -> StorageResult<()> {
        // The credential is sealed before it touches the database; the
        // auth-method decision is made on the plaintext.
        let mut sealed = params.clone();
        sealed.api_key = self.store.seal(&key_scope(&params.name), &params.api_key);
        self.store.with_conn_res(move |handle| async move {
            let conn = handle.connect().await?;
            save_provider(&conn, &sealed).await
        })
    }

    async fn save_model(&self, params: &SaveModelParams) -> StorageResult<()> {
        let params = params.clone();
        self.store.with_conn_res(move |handle| async move {
            let conn = handle.connect().await?;
            save_model(&conn, &params).await
        })
    }

    async fn delete_model(&self, params: &DeleteModelParams) -> StorageResult<()> {
        let params = params.clone();
        self.store.with_conn_res(move |handle| async move {
            let conn = handle.connect().await?;
            delete_model(&conn, &params).await
        })
    }

    async fn replace_provider_models(
        &self,
        provider_name: &str,
        models: &[ModelInfo],
    ) -> StorageResult<usize> {
        let provider_name = provider_name.to_string();
        let models = models.to_vec();
        self.store.with_conn_res(move |handle| async move {
            let mut conn = handle.connect().await?;
            replace_provider_models(&mut conn, &provider_name, &models)
                .await
                .map_err(ModelStorageError::Db)
        })
    }

    async fn chatgpt_blob_json(&self) -> StorageResult<Option<String>> {
        self.open_blob(OPENAI_PROVIDER_ROW).await
    }

    async fn save_chatgpt_blob_json(&self, blob_json: &str) -> StorageResult<()> {
        let sealed = self.store.seal(&key_scope(OPENAI_PROVIDER_ROW), blob_json);
        self.store.with_conn_res(move |handle| async move {
            let conn = handle.connect().await?;
            save_chatgpt_blob_json(&conn, &sealed)
                .await
                .map_err(ModelStorageError::Db)
        })
    }

    async fn gemini_blob_json(&self) -> StorageResult<Option<String>> {
        // The token-blob shape is checked on the opened value, never on
        // the ciphertext stored in its place.
        let opened = self.open_blob(GEMINI_PROVIDER_ROW).await?;
        Ok(opened.filter(|raw| agentik_sdk::provider::gemini::oauth::looks_like_token_blob(raw)))
    }

    async fn save_gemini_blob_json(&self, blob_json: &str, base_url: &str) -> StorageResult<()> {
        let sealed = self.store.seal(&key_scope(GEMINI_PROVIDER_ROW), blob_json);
        let base_url = base_url.to_string();
        self.store.with_conn_res(move |handle| async move {
            let conn = handle.connect().await?;
            save_gemini_blob_json(&conn, &sealed, &base_url)
                .await
                .map_err(ModelStorageError::Db)
        })
    }

    async fn get_setting(&self, key: &str) -> StorageResult<Option<String>> {
        // Display settings live in the `runtime.display` section.
        if autonomics_config::DISPLAY_KEYS.contains(&key) {
            let shown = self
                .store
                .resolve("runtime.display", None)?
                .values
                .get(key)
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            return Ok(Some(if shown { "1" } else { "0" }.to_string()));
        }
        let key = key.to_string();
        self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            Ok(get_setting(&conn, &key).await)
        })
    }

    async fn put_setting(&self, key: &str, value: &str) -> StorageResult<()> {
        if autonomics_config::DISPLAY_KEYS.contains(&key) {
            self.store.set_field(
                "runtime.display",
                key,
                serde_json::Value::Bool(value == "1"),
            )?;
            return Ok(());
        }
        let key = key.to_string();
        let value = value.to_string();
        self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            put_setting(&conn, &key, &value).await
        })
    }

    async fn groups(&self) -> StorageResult<Vec<GroupRow>> {
        self.with_db(|handle| async move {
            let conn = handle.connect().await?;
            all_groups(&conn).await
        })
    }

    async fn save_group(&self, group: &GroupRow) -> StorageResult<()> {
        let group = group.clone();
        self.store.with_conn_res(move |handle| async move {
            let mut conn = handle.connect().await?;
            save_group(&mut conn, &group).await
        })
    }

    async fn delete_group(&self, id: &str) -> StorageResult<bool> {
        let id = id.to_string();
        self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            conn.execute("DELETE FROM model_groups WHERE id = ?1", (id,))
                .await
                .map(|affected| affected > 0)
        })
    }
}

impl ConfigModelStorage {
    /// Open the sealed credential blob of the provider row `provider`.
    async fn open_blob(&self, provider: &'static str) -> StorageResult<Option<String>> {
        let stored = self.with_db(move |handle| async move {
            let conn = handle.connect().await?;
            Ok(chatgpt_blob_json(&conn, provider).await)
        })?;
        match stored {
            Some(stored) => match self.store.reveal(&key_scope(provider), &stored) {
                Ok(opened) => Ok(Some(opened)),
                Err(error) => {
                    tracing::warn!(
                        provider,
                        %error,
                        "stored sign-in cannot be opened; the provider reads as signed out until \
                         the sign-in is repeated"
                    );
                    Ok(None)
                }
            },
            None => Ok(None),
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// Resolution
// ─────────────────────────────────────────────────────────────────────

/// Resolve the installation's active model.
///
/// Reads `active_model` from the `settings` table (format:
/// `"provider_name:model_name"`) and delegates to
/// [`resolve_model_spec`]. Returns `None` if no model is configured,
/// credentials are missing, or any lookup fails — callers treat that as
/// "run without a model".
pub async fn resolve_active_model(conn: &Connection) -> Option<Model> {
    let active = active_model_spec(conn).await?;
    resolve_model_spec(conn, &active).await
}

/// Build a [`Model`] from a `"provider_name:model_name"` spec, using
/// provider credentials from the `providers` table.
///
/// Delegates to [`resolve_from_parts`]; returns `None` if the spec is
/// malformed, the provider is not configured (or has an empty API key),
/// or the model is unknown.
pub async fn resolve_model_spec(conn: &Connection, spec: &str) -> Option<Model> {
    // Parse "provider_name:model_name" — model names may themselves
    // contain colons, so split on the LAST colon.
    let (provider_name, model_name) = spec.rsplit_once(':')?;
    let auth = provider_auth(conn, provider_name).await?;
    let db_model = ModelRow::find(conn, provider_name, model_name).await;
    resolve_from_parts(provider_name, model_name, &auth, db_model)
}

/// Storage-independent model construction. Persisted custom metadata wins
/// over the SDK preset, then build the provider config + client stack.
///
/// Returns `None` for an empty API key (except Ollama, which is local by
/// default) or an unknown model.
pub fn resolve_from_parts(
    provider_name: &str,
    model_name: &str,
    auth: &ProviderAuth,
    db_model: Option<ModelRow>,
) -> Option<Model> {
    use agentik_sdk::provider::registry;

    if auth.provider_type.eq_ignore_ascii_case("acp") {
        return None;
    }

    if auth.api_key.is_empty() && provider_name != "ollama" {
        return None;
    }

    let provider_type = ProviderType::from(provider_name);
    let base_url = if auth.base_url.is_empty() {
        registry::default_base_url(&provider_type)
            .unwrap_or("")
            .to_string()
    } else {
        auth.base_url.clone()
    };
    let auth_method = registry::default_auth_method(&provider_type);
    let preset_models = registry::preset_models(&provider_type).unwrap_or_default();
    let mut model_info = db_model.map(|row| row.to_model_info()).or_else(|| {
        preset_models
            .into_iter()
            .find(|m| m.model_name == model_name)
    })?;

    let provider_config = ProviderConfig {
        id: Uuid::nil(),
        name: provider_name.to_string(),
        provider_type,
        base_url,
        api_key: auth.api_key.clone(),
        auth_method,
    };
    model_info.provider_id = provider_config.id;

    Model::new(model_info, &provider_config).ok()
}

/// Fold the SDK's built-in provider catalogues into a storage catalog view.
///
/// Thin clients (the GUI) have no in-process SDK registry, so the catalog
/// they consume must already carry the built-in models the TUI merges
/// client-side. Storage rows win over same-named presets (custom metadata
/// overrides the preset), and every built-in provider type without a
/// storage row gains a placeholder provider row (negative id, no
/// credentials) so the config UI can offer credentials for it. Idempotent:
/// presets already present in `models` are skipped, so folding an already
/// folded view is a no-op.
pub fn catalog_with_sdk_presets(
    mut providers: Vec<ProviderRow>,
    mut models: Vec<ModelRow>,
) -> (Vec<ProviderRow>, Vec<ModelRow>) {
    use agentik_sdk::provider::registry;
    use std::collections::HashSet;

    // Ignore legacy ACP rows left in older `app.db` files now that ACP
    // harnesses live in their own independent registry.
    let legacy_acp_names: HashSet<String> = providers
        .iter()
        .filter(|provider| provider.provider_type.eq_ignore_ascii_case("acp"))
        .map(|provider| provider.name.clone())
        .collect();
    if !legacy_acp_names.is_empty() {
        providers.retain(|provider| !provider.provider_type.eq_ignore_ascii_case("acp"));
        models.retain(|model| !legacy_acp_names.contains(&model.provider_name));
    }

    for (index, type_str) in registry::known_provider_types().into_iter().enumerate() {
        let provider_type = ProviderType::from(type_str);
        let has_row = providers.iter().any(|provider| {
            provider.provider_type.eq_ignore_ascii_case(type_str)
                || provider.name.eq_ignore_ascii_case(type_str)
        });
        if !has_row {
            providers.push(ProviderRow {
                id: -(index as i64) - 1,
                name: type_str.to_string(),
                provider_type: type_str.to_string(),
                base_url: registry::default_base_url(&provider_type)
                    .unwrap_or("")
                    .to_string(),
                api_key: String::new(),
                auth_method: registry::default_auth_method(&provider_type)
                    .storage_tag()
                    .to_string(),
            });
        }
        let stored: HashSet<String> = models
            .iter()
            .filter(|model| model.provider_name.eq_ignore_ascii_case(type_str))
            .map(|model| model.model_name.clone())
            .collect();
        for preset in registry::preset_models(&provider_type).unwrap_or_default() {
            if stored.contains(&preset.model_name) {
                continue;
            }
            models.push(ModelRow {
                provider_name: type_str.to_string(),
                model_name: preset.model_name,
                context_length: preset.context_length,
                max_output_tokens: preset.max_output_tokens,
                vision_ability: preset.vision_ability,
                supports_function_calling: preset.supports_function_calling,
                supports_streaming: preset.supports_streaming,
                supports_thinking: preset.supports_thinking,
                thinking_enabled: preset.thinking_enabled,
                input_token_price: preset.input_token_price,
                output_token_price: preset.output_token_price,
                custom: false,
            });
        }
    }
    // Grouped by provider then model name: the GUI renders one flat list in
    // the composer picker and per-provider sections in the config page.
    models
        .sort_by(|a, b| (&a.provider_name, &a.model_name).cmp(&(&b.provider_name, &b.model_name)));
    (providers, models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::{Deref, DerefMut};

    struct TestDb {
        conn: Connection,
        _db: turso::Database,
    }

    impl Deref for TestDb {
        type Target = Connection;

        fn deref(&self) -> &Connection {
            &self.conn
        }
    }

    impl DerefMut for TestDb {
        fn deref_mut(&mut self) -> &mut Connection {
            &mut self.conn
        }
    }

    async fn memory_conn() -> TestDb {
        let db = turso::Builder::new_local(":memory:").build().await.unwrap();
        let conn = db.connect().unwrap();
        TestDb { conn, _db: db }
    }

    async fn conn() -> TestDb {
        let db = memory_conn().await;
        ensure_app_schema(&db.conn).await.unwrap();
        db
    }

    async fn open_file(path: &std::path::Path) -> (turso::Database, Connection) {
        let db = turso::Builder::new_local(&path.to_string_lossy())
            .experimental_multiprocess_wal(true)
            .build()
            .await
            .unwrap();
        let conn = db.connect().unwrap();
        conn.pragma_update("busy_timeout", 5000).await.unwrap();
        conn.pragma_update("foreign_keys", "ON").await.unwrap();
        (db, conn)
    }

    #[tokio::test]
    async fn acp_provider_is_rejected_and_legacy_rows_are_filtered_from_model_catalog() {
        let conn = conn().await;
        let params = SaveProviderParams {
            name: "acp-deepseek".into(),
            provider_type: "ACP".into(),
            base_url: String::new(),
            api_key: String::new(),
        };
        assert!(save_provider(&conn, &params).await.is_err());

        // Simulate a legacy row from an older database.
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('acp-legacy', 'acp', '', '', 'None')",
            (),
        )
        .await
        .unwrap();
        let (providers, models) = catalog_with_sdk_presets(
            ProviderRow::all(&conn).await.unwrap(),
            ModelRow::all(&conn).await.unwrap(),
        );
        assert!(providers.iter().all(|row| row.name != "acp-legacy"));
        assert!(models.iter().all(|row| row.provider_name != "acp-legacy"));
        assert!(
            resolve_model_spec(&conn, "acp-legacy:default")
                .await
                .is_none()
        );
    }

    async fn seed_custom_provider(conn: &Connection) {
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('Custom', 'Custom', 'http://localhost:9', 'test-key', 'Anthropic')",
            (),
        )
        .await
        .unwrap();
        conn.execute(
            "INSERT INTO models (model_name, provider_id, context_length, max_output_tokens)
             VALUES ('db-only-model', (SELECT id FROM providers WHERE name = 'Custom'), 12345, 999)",
            (),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn schema_init_is_idempotent() {
        let conn = conn().await;
        ensure_app_schema(&conn).await.unwrap();
        ensure_app_schema(&conn).await.unwrap();
    }

    #[tokio::test]
    async fn migrates_legacy_model_schema_to_custom_rows() {
        let conn = memory_conn().await;
        conn.execute(
            "CREATE TABLE providers (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                provider_type TEXT NOT NULL,
                base_url TEXT NOT NULL,
                api_key TEXT NOT NULL,
                auth_method TEXT NOT NULL DEFAULT 'Anthropic'
            )",
            (),
        )
        .await
        .unwrap();
        conn.execute(
            "CREATE TABLE models (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                model_name TEXT NOT NULL UNIQUE,
                provider_id INTEGER NOT NULL,
                context_length INTEGER NOT NULL DEFAULT 0,
                max_output_tokens INTEGER NOT NULL DEFAULT 0,
                vision_ability INTEGER NOT NULL DEFAULT 0,
                supports_function_calling INTEGER NOT NULL DEFAULT 1,
                supports_streaming INTEGER NOT NULL DEFAULT 1,
                supports_thinking INTEGER NOT NULL DEFAULT 0,
                input_token_price REAL NOT NULL DEFAULT 0,
                output_token_price REAL NOT NULL DEFAULT 0,
                FOREIGN KEY (provider_id) REFERENCES providers(id) ON DELETE CASCADE
            )",
            (),
        )
        .await
        .unwrap();
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key)
             VALUES ('ollama', 'ollama', 'http://localhost:11434', '')",
            (),
        )
        .await
        .unwrap();
        conn.execute(
            "INSERT INTO models (model_name, provider_id, context_length)
             VALUES ('legacy-model', (SELECT id FROM providers WHERE name = 'ollama'), 4096)",
            (),
        )
        .await
        .unwrap();

        ensure_app_schema(&conn).await.unwrap();
        assert!(models_unique_by_provider(&conn).await.unwrap());
        let row = ModelRow::find(&conn, "ollama", "legacy-model")
            .await
            .expect("legacy model should survive migration");
        assert!(row.custom);
        assert_eq!(row.context_length, 4096);
    }

    #[tokio::test]
    async fn resolves_db_imported_model_for_custom_provider() {
        let conn = conn().await;
        seed_custom_provider(&conn).await;
        let model = resolve_model_spec(&conn, "Custom:db-only-model")
            .await
            .expect("DB-imported model should resolve");
        assert_eq!(model.context_length(), 12345);
    }

    #[tokio::test]
    async fn resolve_active_model_follows_settings_key() {
        let conn = conn().await;
        assert!(
            resolve_active_model(&conn).await.is_none(),
            "no settings yet"
        );
        seed_custom_provider(&conn).await;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('active_model', 'Custom:db-only-model')",
            (),
        )
        .await
        .unwrap();
        assert_eq!(
            active_model_spec(&conn).await.as_deref(),
            Some("Custom:db-only-model")
        );
        assert!(resolve_active_model(&conn).await.is_some());
    }

    #[tokio::test]
    async fn empty_api_key_or_unknown_provider_returns_none() {
        let conn = conn().await;
        assert!(resolve_model_spec(&conn, "missing:any").await.is_none());
        assert!(resolve_model_spec(&conn, "no-colon-spec").await.is_none());
        seed_custom_provider(&conn).await;
        conn.execute(
            "UPDATE providers SET api_key = '' WHERE name = 'Custom'",
            (),
        )
        .await
        .unwrap();
        assert!(
            resolve_model_spec(&conn, "Custom:db-only-model")
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn ollama_resolves_without_an_api_key() {
        let conn = conn().await;
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('ollama', 'ollama', 'http://localhost:11434', '', 'None')",
            (),
        )
        .await
        .unwrap();
        conn.execute(
            "INSERT INTO models (model_name, provider_id, context_length, max_output_tokens)
             VALUES ('llama3.2', (SELECT id FROM providers WHERE name = 'ollama'), 8192, 4096)",
            (),
        )
        .await
        .unwrap();

        let model = resolve_model_spec(&conn, "ollama:llama3.2")
            .await
            .expect("local Ollama provider should resolve without credentials");
        assert_eq!(model.provider_name(), "ollama");
    }

    #[tokio::test]
    async fn custom_models_save_edit_and_resolve() {
        let mut conn = conn().await;
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('ollama', 'ollama', 'http://localhost:11434', '', 'None')",
            (),
        )
        .await
        .unwrap();
        let model = ModelRow {
            provider_name: "ollama".into(),
            model_name: "local-agent".into(),
            context_length: 77_000,
            max_output_tokens: 8_000,
            vision_ability: false,
            supports_function_calling: true,
            supports_streaming: true,
            supports_thinking: false,
            thinking_enabled: false,
            input_token_price: 0.0,
            output_token_price: 0.0,
            custom: true,
        };
        save_model(
            &conn,
            &SaveModelParams {
                provider_name: "ollama".into(),
                original_model_name: None,
                model: model.clone(),
            },
        )
        .await
        .expect("custom model should save");

        let resolved = resolve_model_spec(&conn, "ollama:local-agent")
            .await
            .expect("custom model should resolve");
        assert_eq!(resolved.context_length(), 77_000);

        conn.execute(
            "INSERT INTO models (model_name, provider_id, context_length, max_output_tokens)
             VALUES ('preserve-me', (SELECT id FROM providers WHERE name = 'ollama'), 4096, 1024)",
            (),
        )
        .await
        .unwrap();
        replace_provider_models(
            &mut conn,
            "ollama",
            &[agentik_sdk::model::ModelInfo {
                model_name: "local-agent".into(),
                context_length: 64_000,
                max_output_tokens: 8_000,
                ..Default::default()
            }],
        )
        .await
        .expect("remote catalogue upsert should succeed");
        let preserved = ModelRow::find(&conn, "ollama", "preserve-me")
            .await
            .expect("user-owned custom model must survive refresh");
        assert!(preserved.custom);
        let refreshed = ModelRow::find(&conn, "ollama", "local-agent")
            .await
            .unwrap();
        assert!(refreshed.custom);
        assert_eq!(refreshed.context_length, 64_000);

        let renamed = ModelRow {
            model_name: "local-agent-v2".into(),
            context_length: 88_000,
            ..model
        };
        save_model(
            &conn,
            &SaveModelParams {
                provider_name: "ollama".into(),
                original_model_name: Some("local-agent".into()),
                model: renamed,
            },
        )
        .await
        .expect("custom model rename should save");
        let row = ModelRow::find(&conn, "ollama", "local-agent-v2")
            .await
            .unwrap();
        assert!(row.custom);
        assert_eq!(row.context_length, 88_000);
        assert!(
            ModelRow::find(&conn, "ollama", "local-agent")
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn custom_storage_overrides_builtin_metadata_and_blocks_builtin_edits() {
        let conn = conn().await;
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('deepseek', 'deepseek', 'https://api.deepseek.com', 'key', 'Bearer')",
            (),
        )
        .await
        .unwrap();
        let preset = agentik_sdk::provider::registry::preset_models(&ProviderType::Deepseek)
            .unwrap()
            .into_iter()
            .next()
            .expect("deepseek preset");
        let custom = ModelRow {
            provider_name: "deepseek".into(),
            model_name: preset.model_name.clone(),
            context_length: 123_456,
            max_output_tokens: 8_192,
            custom: true,
            ..ModelRow::default()
        };
        save_model(
            &conn,
            &SaveModelParams {
                provider_name: "deepseek".into(),
                original_model_name: None,
                model: custom,
            },
        )
        .await
        .expect("custom override may shadow a preset name");

        let model = resolve_model_spec(&conn, &format!("deepseek:{}", preset.model_name))
            .await
            .expect("custom override should resolve");
        assert_eq!(model.context_length(), 123_456);

        let error = save_model(
            &conn,
            &SaveModelParams {
                provider_name: "deepseek".into(),
                original_model_name: Some("never-saved".into()),
                model: ModelRow {
                    provider_name: "deepseek".into(),
                    model_name: "never-saved".into(),
                    context_length: 8_192,
                    max_output_tokens: 1_024,
                    custom: true,
                    ..ModelRow::default()
                },
            },
        )
        .await
        .expect_err("editing a missing row must not synthesize a custom model");
        assert!(error.to_string().contains("was not found"));
    }

    #[tokio::test]
    async fn delete_model_removes_custom_row_and_refuses_builtins() {
        let conn = conn().await;
        // Seed a built-in (custom=0) and a custom row under the same provider.
        conn.execute(
            "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
             VALUES ('ollama', 'ollama', 'http://localhost:11434', '', 'None')",
            (),
        )
        .await
        .unwrap();
        conn.execute(
            "INSERT INTO models (model_name, provider_id, is_custom,
                                  context_length, max_output_tokens)
             VALUES ('preset-llama', (SELECT id FROM providers WHERE name='ollama'),
                     0, 8192, 2048)",
            (),
        )
        .await
        .unwrap();
        save_model(
            &conn,
            &SaveModelParams {
                provider_name: "ollama".into(),
                original_model_name: None,
                model: ModelRow {
                    provider_name: "ollama".into(),
                    model_name: "local-agent".into(),
                    context_length: 32_768,
                    max_output_tokens: 4_096,
                    custom: true,
                    ..ModelRow::default()
                },
            },
        )
        .await
        .expect("seed custom row");

        // Built-in preset: refused even if the caller asks to remove it.
        let err = delete_model(
            &conn,
            &DeleteModelParams {
                provider_name: "ollama".into(),
                model_name: "preset-llama".into(),
            },
        )
        .await
        .expect_err("built-in preset must be protected");
        assert!(err.to_string().contains("built-in preset"));
        assert!(
            ModelRow::find(&conn, "ollama", "preset-llama")
                .await
                .is_some()
        );

        // Custom row: removed.
        delete_model(
            &conn,
            &DeleteModelParams {
                provider_name: "ollama".into(),
                model_name: "local-agent".into(),
            },
        )
        .await
        .expect("custom row should delete");
        assert!(
            ModelRow::find(&conn, "ollama", "local-agent")
                .await
                .is_none()
        );

        // Second delete: "not found" error, no panic, no row mutation.
        let err = delete_model(
            &conn,
            &DeleteModelParams {
                provider_name: "ollama".into(),
                model_name: "local-agent".into(),
            },
        )
        .await
        .expect_err("already-deleted row must report not found");
        assert!(err.to_string().contains("was not found"));
    }

    #[tokio::test]
    async fn delete_model_rejects_empty_name_and_colons() {
        let conn = conn().await;
        let err = delete_model(
            &conn,
            &DeleteModelParams {
                provider_name: "ollama".into(),
                model_name: "  ".into(),
            },
        )
        .await
        .expect_err("blank model name rejected");
        assert!(err.to_string().contains("must not be empty"));

        let err = delete_model(
            &conn,
            &DeleteModelParams {
                provider_name: "ollama".into(),
                model_name: "a:b".into(),
            },
        )
        .await
        .expect_err("':' in model name rejected");
        assert!(err.to_string().contains("must not contain ':'"));
    }

    /// 两个 provider 的 preset 含同名模型（zai / bailian 都有 glm-5.3）：
    /// spec 里的 provider 必须决定解析结果，绝不许"先注册的 provider 赢"。
    #[tokio::test]
    async fn resolve_model_spec_is_provider_precise_for_same_named_models() {
        let conn = conn().await;
        for (name, url) in [("zai", "https://api.z.ai"), ("bailian", "https://b.test")] {
            conn.execute(
                "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
                 VALUES (?1, ?1, ?2, 'key', 'Bearer')",
                turso::params![name, url],
            )
            .await
            .unwrap();
        }
        // 两家 preset 确实共享该模型名，测试才有意义。
        let shared = registry_preset_names("zai")
            .intersection(&registry_preset_names("bailian"))
            .next()
            .expect("zai and bailian share a preset model name")
            .clone();

        let model = resolve_model_spec(&conn, &format!("bailian:{shared}"))
            .await
            .expect("second provider resolves");
        assert_eq!(model.provider_name(), "bailian");
        assert_eq!(model.model_spec(), format!("bailian:{shared}"));

        let model = resolve_model_spec(&conn, &format!("zai:{shared}"))
            .await
            .expect("first resolves");
        assert_eq!(model.provider_name(), "zai");
    }

    /// Preset model names of a registry-known provider type.
    fn registry_preset_names(provider: &str) -> std::collections::HashSet<String> {
        let provider_type = agentik_sdk::model::ProviderType::from(provider);
        agentik_sdk::provider::registry::preset_models(&provider_type)
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.model_name)
            .collect()
    }

    // ── catalog_with_sdk_presets ────────────────────────────────────

    /// Every built-in provider type shows up with its presets even with no
    /// storage rows at all — the GUI has no in-process registry.
    #[test]
    fn preset_catalog_covers_all_provider_types_without_storage() {
        let (providers, models) = catalog_with_sdk_presets(Vec::new(), Vec::new());
        let types = agentik_sdk::provider::registry::known_provider_types();
        assert_eq!(providers.len(), types.len());
        for type_str in types {
            let provider = providers
                .iter()
                .find(|p| p.provider_type == type_str)
                .unwrap_or_else(|| panic!("{type_str} has a provider row"));
            assert!(provider.id < 0, "{type_str} placeholder uses a negative id");
            assert!(
                provider.api_key.is_empty(),
                "{type_str} placeholder carries no credentials"
            );
            let models: Vec<_> = models
                .iter()
                .filter(|m| m.provider_name == type_str)
                .collect();
            // Ollama discovers models from the local instance at runtime;
            // its static preset catalogue is intentionally empty.
            if type_str != "ollama" {
                assert!(!models.is_empty(), "{type_str} contributes preset models");
            }
            assert!(
                models.iter().all(|m| !m.custom),
                "{type_str} presets are not custom"
            );
        }
    }

    /// DB rows shadow same-named presets (custom metadata wins), and a
    /// configured provider keeps its real row instead of a placeholder.
    #[test]
    fn preset_catalog_lets_storage_rows_shadow_presets() {
        let preset_name = registry_preset_names("deepseek")
            .into_iter()
            .next()
            .expect("deepseek preset");
        let shadow = ModelRow {
            model_name: preset_name,
            provider_name: "deepseek".into(),
            context_length: 12345,
            custom: true,
            ..Default::default()
        };
        let configured = ProviderRow {
            id: 7,
            name: "deepseek".into(),
            provider_type: "deepseek".into(),
            base_url: "https://api.deepseek.test".into(),
            api_key: "k".into(),
            auth_method: "Bearer".into(),
        };
        let (providers, models) = catalog_with_sdk_presets(vec![configured], vec![shadow]);
        assert_eq!(
            providers
                .iter()
                .filter(|p| p.provider_type == "deepseek")
                .count(),
            1,
            "configured provider keeps its storage row"
        );
        assert_eq!(
            providers
                .iter()
                .find(|p| p.provider_type == "deepseek")
                .unwrap()
                .id,
            7
        );
        let matches: Vec<_> = models
            .iter()
            .filter(|m| m.provider_name == "deepseek" && m.custom)
            .collect();
        assert_eq!(matches.len(), 1, "shadowed preset is not duplicated");
        assert_eq!(matches[0].context_length, 12345, "DB metadata wins");
    }

    /// Folding an already folded catalog is a no-op (the TUI re-merges on
    /// top of the served catalog).
    #[test]
    fn preset_catalog_fold_is_idempotent() {
        let once = catalog_with_sdk_presets(Vec::new(), Vec::new());
        let twice = catalog_with_sdk_presets(once.0.clone(), once.1.clone());
        assert_eq!(once.0.len(), twice.0.len());
        assert_eq!(once.1.len(), twice.1.len());
    }

    // ── ConfigModelStorage round-trips ──────────────────────────────

    #[tokio::test]
    async fn storage_round_trips_provider_settings_and_catalogue() {
        let dir = tempfile::tempdir().unwrap();
        let storage = ConfigModelStorage::open(&dir.path().join("app.db")).unwrap();

        storage
            .save_provider(&SaveProviderParams {
                name: "Custom".into(),
                provider_type: "Custom".into(),
                base_url: "http://localhost:9".into(),
                api_key: "test-key".into(),
            })
            .await
            .unwrap();

        let auth = storage.provider_auth("Custom").await.unwrap().unwrap();
        assert_eq!(auth.api_key, "test-key");
        assert_eq!(auth.base_url, "http://localhost:9");
        assert!(storage.provider_auth("missing").await.unwrap().is_none());

        storage
            .put_setting("active_model", "Custom:db-only-model")
            .await
            .unwrap();
        assert_eq!(
            storage.active_model_spec().await.unwrap().as_deref(),
            Some("Custom:db-only-model")
        );
        assert_eq!(
            storage
                .get_setting("active_model")
                .await
                .unwrap()
                .as_deref(),
            Some("Custom:db-only-model")
        );
        assert_eq!(storage.get_setting("missing").await.unwrap(), None);

        let n = storage
            .replace_provider_models(
                "Custom",
                &[agentik_sdk::model::ModelInfo {
                    model_name: "db-only-model".into(),
                    context_length: 12345,
                    ..agentik_sdk::model::ModelInfo::default()
                }],
            )
            .await
            .unwrap();
        assert_eq!(n, 1);
        let row = storage
            .find_model("Custom", "db-only-model")
            .await
            .unwrap()
            .expect("imported row visible");
        assert_eq!(row.context_length, 12345);
        assert_eq!(storage.models().await.unwrap().len(), 1);
        assert_eq!(storage.providers().await.unwrap().len(), 1);

        storage
            .save_chatgpt_blob_json("{\"access_token\":\"t\"}")
            .await
            .unwrap();
        assert_eq!(
            storage.chatgpt_blob_json().await.unwrap().as_deref(),
            Some("{\"access_token\":\"t\"}")
        );
        storage
            .save_gemini_blob_json(
                "{\"access_token\":\"ya29.test\"}",
                "https://daily-cloudcode-pa.googleapis.com",
            )
            .await
            .unwrap();
        assert_eq!(
            storage.gemini_blob_json().await.unwrap().as_deref(),
            Some("{\"access_token\":\"ya29.test\"}")
        );
        storage
            .set_active_model("Custom:db-only-model")
            .await
            .unwrap();
    }

    // ── Strategy groups ─────────────────────────────────────────────

    fn member(position: u32, provider: &str, model: &str, weight: u32) -> GroupMemberRow {
        GroupMemberRow {
            position,
            provider_name: provider.into(),
            model_name: model.into(),
            weight,
        }
    }

    fn sample_group(name: &str) -> GroupRow {
        GroupRow {
            id: "g-1".into(),
            name: name.into(),
            strategy: GroupStrategy::Weighted,
            members: vec![
                member(0, "ollama", "qwen3:8b", 3),
                member(1, "openai", "gpt", 1),
            ],
            created_at: 0,
            updated_at: 0,
        }
    }

    /// Everything but the server-assigned timestamps.
    fn same_group(a: &GroupRow, b: &GroupRow) -> bool {
        a.id == b.id && a.name == b.name && a.strategy == b.strategy && a.members == b.members
    }

    async fn save_error(group: &GroupRow) -> String {
        let mut conn = memory_conn().await;
        save_group(&mut conn, group).await.unwrap_err().to_string()
    }

    /// An upgraded database has the group tables and zero groups — the
    /// schema call is idempotent on an existing file.
    #[tokio::test]
    async fn upgraded_database_starts_with_zero_groups() {
        let conn = memory_conn().await;
        // The pre-group layout: call once on a connection that already
        // has every older table.
        ensure_app_schema(&conn).await.unwrap();
        ensure_app_schema(&conn).await.unwrap();
        assert!(all_groups(&conn).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn group_round_trips_with_order_weights_and_rename() {
        let dir = tempfile::tempdir().unwrap();
        let storage = ConfigModelStorage::open(&dir.path().join("app.db")).unwrap();
        storage.save_group(&sample_group("本地优先")).await.unwrap();

        let stored = storage.groups().await.unwrap();
        assert_eq!(stored.len(), 1);
        assert!(same_group(&stored[0], &sample_group("本地优先")));
        assert_eq!(stored[0].spec(), "group:g-1");

        // A rename keeps the stable id that selections reference.
        let mut renamed = sample_group("renamed");
        renamed.strategy = GroupStrategy::Failover;
        storage.save_group(&renamed).await.unwrap();
        let stored = storage.groups().await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, "g-1");
        assert_eq!(stored[0].name, "renamed");
        assert_eq!(stored[0].strategy, GroupStrategy::Failover);
        assert!(stored[0].created_at > 0 && stored[0].updated_at >= stored[0].created_at);

        assert!(storage.delete_group("g-1").await.unwrap());
        assert!(!storage.delete_group("g-1").await.unwrap());
        assert!(storage.groups().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn replacing_a_group_drops_its_old_members() {
        let dir = tempfile::tempdir().unwrap();
        let storage = ConfigModelStorage::open(&dir.path().join("app.db")).unwrap();
        storage.save_group(&sample_group("one")).await.unwrap();
        let mut shrunk = sample_group("one");
        shrunk.members.truncate(1);
        storage.save_group(&shrunk).await.unwrap();
        let stored = storage.groups().await.unwrap();
        assert_eq!(stored.len(), 1);
        assert!(same_group(&stored[0], &shrunk));
    }

    #[tokio::test]
    async fn group_invariants_are_enforced() {
        let mut group = sample_group("empty");
        group.members.clear();
        assert!(save_error(&group).await.contains("at least one member"));

        let mut group = sample_group("dup");
        group.members.push(member(2, "openai", "gpt", 5));
        assert!(save_error(&group).await.contains("more than once"));

        let mut group = sample_group("zero");
        group.members[1].weight = 0;
        assert!(save_error(&group).await.contains("positive weight"));

        let mut group = sample_group("blank");
        group.name = "  ".into();
        assert!(save_error(&group).await.contains("name must not be empty"));
    }

    /// Positions come from list order, whatever the caller stamped on the
    /// members — the failover order must never depend on client-side
    /// bookkeeping.
    #[tokio::test]
    async fn member_positions_follow_list_order() {
        let dir = tempfile::tempdir().unwrap();
        let storage = ConfigModelStorage::open(&dir.path().join("app.db")).unwrap();
        let mut group = sample_group("stale");
        // Stale and duplicated positions.
        group.members[0].position = 7;
        group.members[1].position = 7;
        storage.save_group(&group).await.unwrap();
        let stored = &storage.groups().await.unwrap()[0];
        let order: Vec<(&str, &str)> = stored
            .members
            .iter()
            .map(|member| (member.provider_name.as_str(), member.model_name.as_str()))
            .collect();
        assert_eq!(order, vec![("ollama", "qwen3:8b"), ("openai", "gpt")]);
        assert!(
            stored
                .members
                .iter()
                .enumerate()
                .all(|(index, member)| member.position == index as u32)
        );
    }

    #[test]
    fn selection_strings_distinguish_groups_from_models() {
        // Model names may contain colons; only a leading `group:` selects a group.
        assert_eq!(
            parse_selection("group:abc"),
            ModelSelection::Group("abc".into())
        );
        assert_eq!(
            parse_selection("ollama:qwen3:8b"),
            ModelSelection::Model("ollama:qwen3:8b".into())
        );
        assert_eq!(
            parse_selection("mygroup:model"),
            ModelSelection::Model("mygroup:model".into())
        );
        assert_eq!(sample_group("x").spec(), "group:g-1");
        assert_eq!(member(0, "openai", "o3:pro", 1).spec(), "openai:o3:pro");
    }

    #[tokio::test]
    async fn replace_provider_models_is_atomic_on_unknown_provider() {
        let dir = tempfile::tempdir().unwrap();
        let storage = ConfigModelStorage::open(&dir.path().join("app.db")).unwrap();
        assert!(
            storage
                .replace_provider_models("ghost", &[agentik_sdk::model::ModelInfo::default()])
                .await
                .is_err()
        );
    }

    /// The `api_key` as it sits on disk.
    fn stored_api_key(storage: &ConfigModelStorage, provider: &str) -> String {
        let provider = provider.to_string();
        storage
            .config_store()
            .with_conn(move |handle| async move {
                let conn = handle.connect().await?;
                let row = query_one(
                    &conn,
                    "SELECT api_key FROM providers WHERE name = ?1",
                    (provider,),
                )
                .await?
                .expect("a provider row");
                row.get::<String>(0)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn provider_credentials_are_sealed_on_disk_and_opened_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        let storage = ConfigModelStorage::open(&path).unwrap();
        storage
            .save_provider(&SaveProviderParams {
                name: "Custom".into(),
                provider_type: "Custom".into(),
                base_url: "http://localhost:9".into(),
                api_key: "test-key".into(),
            })
            .await
            .unwrap();
        storage
            .save_chatgpt_blob_json("{\"access_token\":\"chatgpt-secret\"}")
            .await
            .unwrap();
        storage
            .save_gemini_blob_json("gemini-plain-blob", "")
            .await
            .unwrap();

        for (provider, secret) in [
            ("Custom", "test-key"),
            (OPENAI_PROVIDER_ROW, "chatgpt-secret"),
            (GEMINI_PROVIDER_ROW, "gemini-plain-blob"),
        ] {
            let on_disk = stored_api_key(&storage, provider);
            assert!(on_disk.starts_with("enc:v1:"), "{provider}: {on_disk}");
            assert!(!on_disk.contains(secret), "{provider}: {on_disk}");
        }

        assert_eq!(
            storage
                .provider_auth("Custom")
                .await
                .unwrap()
                .unwrap()
                .api_key,
            "test-key"
        );
        assert_eq!(
            storage.chatgpt_blob_json().await.unwrap().unwrap(),
            "{\"access_token\":\"chatgpt-secret\"}"
        );
        let rows = storage.providers().await.unwrap();
        assert_eq!(
            rows.iter().find(|r| r.name == "Custom").unwrap().api_key,
            "test-key"
        );

        // A new process opens the same sealed rows with the same key file.
        let reopened = ConfigModelStorage::open(&path).unwrap();
        assert_eq!(
            reopened
                .provider_auth("Custom")
                .await
                .unwrap()
                .unwrap()
                .api_key,
            "test-key"
        );
        assert_eq!(
            reopened.chatgpt_blob_json().await.unwrap().unwrap(),
            "{\"access_token\":\"chatgpt-secret\"}"
        );
    }

    #[tokio::test]
    async fn opening_an_older_database_seals_its_plaintext_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        {
            // What an older version leaves behind: plaintext credentials.
            let (db, conn) = open_file(&path).await;
            ensure_app_schema(&conn).await.unwrap();
            conn.execute(
                "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
                 VALUES ('openai', 'openai', 'u', 'sk-legacy', 'chatgpt')",
                (),
            )
            .await
            .unwrap();
            conn.execute(
                "INSERT INTO providers (name, provider_type, base_url, api_key, auth_method)
                 VALUES ('ollama', 'ollama', 'u', '', 'none')",
                (),
            )
            .await
            .unwrap();
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('chat_only', '1')",
                (),
            )
            .await
            .unwrap();
            drop(conn);
            drop(db);
        }
        assert!(!dir.path().join("config.key").exists());

        let storage = ConfigModelStorage::open(&path).unwrap();
        assert!(dir.path().join("config.key").exists());
        assert!(stored_api_key(&storage, "openai").starts_with("enc:v1:"));
        assert_eq!(stored_api_key(&storage, "ollama"), "");
        assert_eq!(
            storage
                .provider_auth("openai")
                .await
                .unwrap()
                .unwrap()
                .api_key,
            "sk-legacy"
        );
        // Opening it again neither double-seals nor loses the credential.
        let again = ConfigModelStorage::open(&path).unwrap();
        assert_eq!(
            again
                .provider_auth("openai")
                .await
                .unwrap()
                .unwrap()
                .api_key,
            "sk-legacy"
        );
    }

    #[tokio::test]
    async fn a_sealed_database_without_its_key_does_not_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        ConfigModelStorage::open(&path)
            .unwrap()
            .save_provider(&SaveProviderParams {
                name: "Custom".into(),
                provider_type: "Custom".into(),
                base_url: "http://localhost:9".into(),
                api_key: "secret".into(),
            })
            .await
            .unwrap();
        std::fs::remove_file(dir.path().join("config.key")).unwrap();
        let error = ConfigModelStorage::open(&path).unwrap_err();
        assert!(matches!(error, ModelStorageError::Config(_)), "{error}");
        assert!(!dir.path().join("config.key").exists());
    }

    #[tokio::test]
    async fn display_settings_live_in_the_runtime_display_section() {
        let dir = tempfile::tempdir().unwrap();
        let storage = ConfigModelStorage::open(&dir.path().join("app.db")).unwrap();
        for key in autonomics_config::DISPLAY_KEYS {
            assert_eq!(
                storage.get_setting(key).await.unwrap().as_deref(),
                Some("0")
            );
        }
        storage.put_setting("chat_only", "1").await.unwrap();
        storage.put_setting("collapse_thinking", "0").await.unwrap();
        assert_eq!(
            storage.get_setting("chat_only").await.unwrap().as_deref(),
            Some("1")
        );
        assert_eq!(
            storage
                .get_setting("collapse_thinking")
                .await
                .unwrap()
                .as_deref(),
            Some("0")
        );
        let display = storage.config_store().section("runtime.display").unwrap();
        assert_eq!(display["chat_only"], true);
        assert_eq!(display["collapse_thinking"], false);
        // The legacy `settings` row is left alone, and other keys still use it.
        storage.put_setting("active_model", "x:y").await.unwrap();
        assert_eq!(
            storage
                .get_setting("active_model")
                .await
                .unwrap()
                .as_deref(),
            Some("x:y")
        );
    }

    #[tokio::test]
    async fn a_credential_sealed_with_a_lost_key_reads_as_not_configured() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        let storage = ConfigModelStorage::open(&path).unwrap();
        for (name, key) in [("Custom", "lost-secret"), ("Other", "other-secret")] {
            storage
                .save_provider(&SaveProviderParams {
                    name: name.into(),
                    provider_type: "Custom".into(),
                    base_url: "http://localhost:9".into(),
                    api_key: key.into(),
                })
                .await
                .unwrap();
        }
        // `Custom`'s credential and `openai`'s sign-in blob are sealed with
        // keys nobody holds any more.
        let foreign =
            autonomics_config::SecretBox::ephemeral().protect(&key_scope("Custom"), "lost-secret");
        let foreign_oauth =
            autonomics_config::SecretBox::ephemeral().protect(&key_scope("openai"), "{}");
        storage.save_chatgpt_blob_json("{}").await.unwrap();
        let (db, conn) = open_file(&path).await;
        conn.execute(
            "UPDATE providers SET api_key = ?1 WHERE name = 'Custom'",
            turso::params![foreign.as_str()],
        )
        .await
        .unwrap();
        conn.execute(
            "UPDATE providers SET api_key = ?1 WHERE name = 'openai'",
            turso::params![foreign_oauth.as_str()],
        )
        .await
        .unwrap();
        drop(conn);
        drop(db);

        let storage = ConfigModelStorage::open(&path).unwrap();
        let rows = storage.providers().await.unwrap();
        let key = |name: &str| {
            rows.iter()
                .find(|r| r.name == name)
                .expect("provider row")
                .api_key
                .clone()
        };
        assert_eq!(key("Custom"), "", "reads as not configured");
        assert_eq!(
            key("Other"),
            "other-secret",
            "other providers are unaffected"
        );
        assert_eq!(
            storage
                .provider_auth("Custom")
                .await
                .unwrap()
                .unwrap()
                .api_key,
            ""
        );
        assert_eq!(
            storage.chatgpt_blob_json().await.unwrap(),
            None,
            "unopenable OAuth blob reads as signed out"
        );
        // The orphaned row stays exactly as it was: nothing was re-sealed.
        let stored = stored_api_key(&storage, "Custom");
        assert_eq!(stored, foreign);
    }
}
