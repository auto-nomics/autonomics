//! Turso persistence layer for independent ACP harnesses, sessions, and
//! session timeline events (`<state_dir>/acp.db`).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use tokio::sync::Mutex;
use turso::{Connection, Value as SqlValue};

use crate::error::{AcpError, Result};
use crate::types::{
    AgentCapabilitiesView, AgentInfo, ConfigOption, HarnessConfig, HarnessInput, PermissionMode,
    SessionModelsState, SessionModesState, SessionStatus, StoredSessionEvent,
};

const SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS acp_harnesses (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL UNIQUE,
    preset          TEXT,
    command         TEXT NOT NULL,
    args_json       TEXT NOT NULL DEFAULT '[]',
    env_json        TEXT NOT NULL DEFAULT '{}',
    env_remove_json TEXT NOT NULL DEFAULT '[]',
    default_cwd     TEXT,
    auth_method     TEXT,
    permission_mode TEXT NOT NULL DEFAULT 'ask',
    description     TEXT,
    tags_json       TEXT NOT NULL DEFAULT '[]',
    attach_mcp      INTEGER NOT NULL DEFAULT 1,
    enabled         INTEGER NOT NULL DEFAULT 1,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS acp_sessions (
    id                   TEXT PRIMARY KEY NOT NULL,
    harness_id           TEXT NOT NULL,
    harness_name         TEXT NOT NULL,
    title                TEXT NOT NULL,
    cwd                  TEXT NOT NULL,
    additional_dirs_json TEXT NOT NULL DEFAULT '[]',
    external_session_id  TEXT,
    permission_mode      TEXT NOT NULL DEFAULT 'ask',
    attach_mcp           INTEGER NOT NULL DEFAULT 1,
    status               TEXT NOT NULL DEFAULT 'stopped',
    agent_info_json      TEXT,
    capabilities_json    TEXT,
    config_options_json  TEXT,
    modes_json           TEXT,
    models_json          TEXT,
    last_error           TEXT,
    created_by_agent     TEXT,
    wiki_entry_id        TEXT,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_acp_sessions_updated
    ON acp_sessions(updated_at DESC);

CREATE TABLE IF NOT EXISTS acp_events (
    session_id   TEXT NOT NULL,
    seq          INTEGER NOT NULL,
    turn_id      TEXT,
    kind         TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (session_id, seq)
);
";

const MIGRATION_ALTERS: &[&str] = &[
    "ALTER TABLE acp_harnesses ADD COLUMN auth_method TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN description TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN tags_json TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE acp_sessions ADD COLUMN additional_dirs_json TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE acp_sessions ADD COLUMN models_json TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN created_by_agent TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN wiki_entry_id TEXT",
];

/// Stored row for `acp_sessions`.
#[derive(Debug, Clone)]
pub struct StoredSessionRow {
    pub id: String,
    pub harness_id: String,
    pub harness_name: String,
    pub title: String,
    pub cwd: String,
    pub additional_dirs: Vec<String>,
    pub external_session_id: Option<String>,
    pub permission_mode: PermissionMode,
    pub attach_mcp: bool,
    pub status: SessionStatus,
    pub agent_info: Option<AgentInfo>,
    pub capabilities: Option<AgentCapabilitiesView>,
    pub config_options: Vec<ConfigOption>,
    pub modes: Option<SessionModesState>,
    pub models: Option<SessionModelsState>,
    pub last_error: Option<String>,
    pub created_by_agent: Option<String>,
    pub wiki_entry_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Turso-backed store for ACP harnesses, sessions, and transcripts.
pub struct AcpStorage {
    conn: Mutex<Connection>,
}

impl AcpStorage {
    /// Open or create the Turso database at `path` and initialize its schema.
    pub async fn open(path: &Path) -> Result<Self> {
        let path_str = path.to_string_lossy().to_string();
        Self::open_str(&path_str).await
    }

    /// Open an in-memory Turso database (for unit and integration tests).
    pub async fn open_in_memory() -> Result<Self> {
        Self::open_str(":memory:").await
    }

    async fn open_str(path: &str) -> Result<Self> {
        if path != ":memory:"
            && let Some(parent) = Path::new(path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| AcpError::Storage(format!("create db parent dir: {e}")))?;
        }
        let mut builder = turso::Builder::new_local(path);
        if path != ":memory:" {
            builder = builder.experimental_multiprocess_wal(true);
        }
        let db = builder
            .build()
            .await
            .map_err(|e| AcpError::Storage(format!("open acp db `{path}`: {e}")))?;

        // Run DDL on a throwaway connection so the main connection does not
        // pin its MVCC snapshot during initialization.
        {
            let init = db
                .connect()
                .map_err(|e| AcpError::Storage(format!("connect init: {e}")))?;
            if path != ":memory:" {
                init.pragma_update("busy_timeout", 5000)
                    .await
                    .map_err(|e| AcpError::Storage(format!("pragma busy_timeout: {e}")))?;
            }
            init.execute_batch(SCHEMA_SQL)
                .await
                .map_err(|e| AcpError::Storage(format!("init acp schema: {e}")))?;
            for sql in MIGRATION_ALTERS {
                if let Err(err) = init.execute(sql, ()).await {
                    let msg = err.to_string().to_lowercase();
                    if !msg.contains("duplicate column") {
                        return Err(AcpError::Storage(format!("migrate `{sql}`: {err}")));
                    }
                }
            }
        }

        let conn = db
            .connect()
            .map_err(|e| AcpError::Storage(format!("connect acp db: {e}")))?;
        if path != ":memory:" {
            conn.pragma_update("busy_timeout", 5000)
                .await
                .map_err(|e| AcpError::Storage(format!("pragma busy_timeout: {e}")))?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Mark sessions left in live/transient statuses from a prior daemon run as
    /// `stopped` on startup.
    pub async fn reset_transient_statuses(&self) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET status = 'stopped'
             WHERE status IN ('starting', 'idle', 'running', 'waiting_permission')",
            (),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    // ── Harnesses ────────────────────────────────────────────────────

    pub async fn list_harnesses(&self) -> Result<Vec<HarnessConfig>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, name, preset, command, args_json, env_json, env_remove_json,
                        default_cwd, auth_method, permission_mode, description, tags_json,
                        attach_mcp, enabled, created_at, updated_at
                 FROM acp_harnesses
                 ORDER BY created_at ASC, name ASC",
                (),
            )
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.push(decode_harness(&row)?);
        }
        Ok(out)
    }

    pub async fn get_harness(&self, id: &str) -> Result<Option<HarnessConfig>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, name, preset, command, args_json, env_json, env_remove_json,
                        default_cwd, auth_method, permission_mode, description, tags_json,
                        attach_mcp, enabled, created_at, updated_at
                 FROM acp_harnesses WHERE id = ?1",
                [id],
            )
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => Ok(Some(decode_harness(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn create_harness(&self, input: &HarnessInput) -> Result<HarnessConfig> {
        let validated = validate_harness_input(input)?;
        let now = now_ms();
        let id = uuid::Uuid::new_v4().to_string();
        let config = HarnessConfig {
            id: id.clone(),
            name: validated.name,
            preset: validated.preset,
            command: validated.command,
            args: validated.args,
            env: validated.env,
            env_remove: validated.env_remove,
            default_cwd: validated.default_cwd,
            auth_method: validated.auth_method,
            permission_mode: validated.permission_mode,
            description: validated.description,
            tags: validated.tags,
            attach_mcp: validated.attach_mcp,
            enabled: validated.enabled,
            created_at: now,
            updated_at: now,
        };
        let args_json = serde_json::to_string(&config.args).map_err(storage_err)?;
        let env_json = serde_json::to_string(&config.env).map_err(storage_err)?;
        let env_remove_json = serde_json::to_string(&config.env_remove).map_err(storage_err)?;
        let tags_json = serde_json::to_string(&config.tags).map_err(storage_err)?;

        let conn = self.conn.lock().await;
        let params: Vec<SqlValue> = vec![
            SqlValue::Text(config.id.clone()),
            SqlValue::Text(config.name.clone()),
            opt_sql_text(config.preset.as_deref()),
            SqlValue::Text(config.command.clone()),
            SqlValue::Text(args_json),
            SqlValue::Text(env_json),
            SqlValue::Text(env_remove_json),
            opt_sql_text(config.default_cwd.as_deref()),
            opt_sql_text(config.auth_method.as_deref()),
            SqlValue::Text(config.permission_mode.as_str().to_string()),
            opt_sql_text(config.description.as_deref()),
            SqlValue::Text(tags_json),
            SqlValue::Integer(bool_i64(config.attach_mcp)),
            SqlValue::Integer(bool_i64(config.enabled)),
            SqlValue::Integer(config.created_at),
            SqlValue::Integer(config.updated_at),
        ];
        conn.execute(
            "INSERT INTO acp_harnesses (
                id, name, preset, command, args_json, env_json, env_remove_json,
                default_cwd, auth_method, permission_mode, description, tags_json,
                attach_mcp, enabled, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params,
        )
        .await
        .map_err(map_unique_err)?;
        Ok(config)
    }

    pub async fn update_harness(&self, id: &str, input: &HarnessInput) -> Result<HarnessConfig> {
        let validated = validate_harness_input(input)?;
        let now = now_ms();
        let args_json = serde_json::to_string(&validated.args).map_err(storage_err)?;
        let env_json = serde_json::to_string(&validated.env).map_err(storage_err)?;
        let env_remove_json = serde_json::to_string(&validated.env_remove).map_err(storage_err)?;
        let tags_json = serde_json::to_string(&validated.tags).map_err(storage_err)?;

        let conn = self.conn.lock().await;
        let params: Vec<SqlValue> = vec![
            SqlValue::Text(validated.name.clone()),
            opt_sql_text(validated.preset.as_deref()),
            SqlValue::Text(validated.command.clone()),
            SqlValue::Text(args_json),
            SqlValue::Text(env_json),
            SqlValue::Text(env_remove_json),
            opt_sql_text(validated.default_cwd.as_deref()),
            opt_sql_text(validated.auth_method.as_deref()),
            SqlValue::Text(validated.permission_mode.as_str().to_string()),
            opt_sql_text(validated.description.as_deref()),
            SqlValue::Text(tags_json),
            SqlValue::Integer(bool_i64(validated.attach_mcp)),
            SqlValue::Integer(bool_i64(validated.enabled)),
            SqlValue::Integer(now),
            SqlValue::Text(id.to_string()),
        ];
        let changed = conn
            .execute(
                "UPDATE acp_harnesses
                 SET name = ?1, preset = ?2, command = ?3, args_json = ?4, env_json = ?5,
                     env_remove_json = ?6, default_cwd = ?7, auth_method = ?8,
                     permission_mode = ?9, description = ?10, tags_json = ?11,
                     attach_mcp = ?12, enabled = ?13, updated_at = ?14
                 WHERE id = ?15",
                params,
            )
            .await
            .map_err(map_unique_err)?;
        if changed == 0 {
            return Err(AcpError::NotFound(format!("harness `{id}` not found")));
        }
        let _ = conn
            .execute(
                "UPDATE acp_sessions SET harness_name = ?1 WHERE harness_id = ?2",
                (validated.name.as_str(), id),
            )
            .await;
        let mut rows = conn
            .query(
                "SELECT id, name, preset, command, args_json, env_json, env_remove_json,
                        default_cwd, auth_method, permission_mode, description, tags_json,
                        attach_mcp, enabled, created_at, updated_at
                 FROM acp_harnesses WHERE id = ?1",
                [id],
            )
            .await
            .map_err(storage_err)?;
        let row = rows
            .next()
            .await
            .map_err(storage_err)?
            .ok_or_else(|| AcpError::NotFound(format!("harness `{id}` not found")))?;
        decode_harness(&row)
    }

    pub async fn delete_harness(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute("DELETE FROM acp_harnesses WHERE id = ?1", [id])
            .await
            .map_err(storage_err)?;
        if changed == 0 {
            return Err(AcpError::NotFound(format!("harness `{id}` not found")));
        }
        Ok(())
    }

    // ── Sessions ─────────────────────────────────────────────────────

    pub async fn list_sessions(&self) -> Result<Vec<StoredSessionRow>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, harness_id, harness_name, title, cwd, additional_dirs_json,
                        external_session_id, permission_mode, attach_mcp, status,
                        agent_info_json, capabilities_json, config_options_json,
                        modes_json, models_json, last_error, created_by_agent,
                        wiki_entry_id, created_at, updated_at
                 FROM acp_sessions
                 ORDER BY updated_at DESC, created_at DESC",
                (),
            )
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.push(decode_session(&row)?);
        }
        Ok(out)
    }

    pub async fn get_session(&self, id: &str) -> Result<Option<StoredSessionRow>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, harness_id, harness_name, title, cwd, additional_dirs_json,
                        external_session_id, permission_mode, attach_mcp, status,
                        agent_info_json, capabilities_json, config_options_json,
                        modes_json, models_json, last_error, created_by_agent,
                        wiki_entry_id, created_at, updated_at
                 FROM acp_sessions WHERE id = ?1",
                [id],
            )
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => Ok(Some(decode_session(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn insert_session(&self, row: &StoredSessionRow) -> Result<()> {
        let additional_dirs_json =
            serde_json::to_string(&row.additional_dirs).map_err(storage_err)?;
        let agent_info_json = row
            .agent_info
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let capabilities_json = row
            .capabilities
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let config_options_json =
            serde_json::to_string(&row.config_options).map_err(storage_err)?;
        let modes_json = row
            .modes
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let models_json = row
            .models
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;

        let conn = self.conn.lock().await;
        let params: Vec<SqlValue> = vec![
            SqlValue::Text(row.id.clone()),
            SqlValue::Text(row.harness_id.clone()),
            SqlValue::Text(row.harness_name.clone()),
            SqlValue::Text(row.title.clone()),
            SqlValue::Text(row.cwd.clone()),
            SqlValue::Text(additional_dirs_json),
            opt_sql_text(row.external_session_id.as_deref()),
            SqlValue::Text(row.permission_mode.as_str().to_string()),
            SqlValue::Integer(bool_i64(row.attach_mcp)),
            SqlValue::Text(row.status.as_str().to_string()),
            opt_sql_text(agent_info_json.as_deref()),
            opt_sql_text(capabilities_json.as_deref()),
            SqlValue::Text(config_options_json),
            opt_sql_text(modes_json.as_deref()),
            opt_sql_text(models_json.as_deref()),
            opt_sql_text(row.last_error.as_deref()),
            opt_sql_text(row.created_by_agent.as_deref()),
            opt_sql_text(row.wiki_entry_id.as_deref()),
            SqlValue::Integer(row.created_at),
            SqlValue::Integer(row.updated_at),
        ];
        conn.execute(
            "INSERT INTO acp_sessions (
                id, harness_id, harness_name, title, cwd, additional_dirs_json,
                external_session_id, permission_mode, attach_mcp, status,
                agent_info_json, capabilities_json, config_options_json,
                modes_json, models_json, last_error, created_by_agent,
                wiki_entry_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params,
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn update_session_metadata(
        &self,
        id: &str,
        title: Option<&str>,
        permission_mode: Option<PermissionMode>,
        attach_mcp: Option<bool>,
    ) -> Result<StoredSessionRow> {
        let mut current = self
            .get_session(id)
            .await?
            .ok_or_else(|| AcpError::NotFound(format!("session `{id}` not found")))?;
        if let Some(t) = title {
            let trimmed = t.trim();
            if trimmed.is_empty() {
                return Err(AcpError::InvalidConfig(
                    "session title cannot be empty".into(),
                ));
            }
            current.title = trimmed.to_string();
        }
        if let Some(mode) = permission_mode {
            current.permission_mode = mode;
        }
        if let Some(mcp) = attach_mcp {
            current.attach_mcp = mcp;
        }
        current.updated_at = now_ms();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions
             SET title = ?1, permission_mode = ?2, attach_mcp = ?3, updated_at = ?4
             WHERE id = ?5",
            (
                current.title.as_str(),
                current.permission_mode.as_str(),
                bool_i64(current.attach_mcp),
                current.updated_at,
                id,
            ),
        )
        .await
        .map_err(storage_err)?;
        Ok(current)
    }

    pub async fn update_session_runtime_fields(
        &self,
        id: &str,
        external_session_id: Option<&str>,
        status: SessionStatus,
        agent_info: Option<&AgentInfo>,
        capabilities: Option<&AgentCapabilitiesView>,
        config_options: &[ConfigOption],
        modes: Option<&SessionModesState>,
        models: Option<&SessionModelsState>,
        last_error: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        let agent_info_json = agent_info
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let capabilities_json = capabilities
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let config_options_json = serde_json::to_string(config_options).map_err(storage_err)?;
        let modes_json = modes
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let models_json = models
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;

        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions
             SET external_session_id = ?1, status = ?2, agent_info_json = ?3,
                 capabilities_json = ?4, config_options_json = ?5, modes_json = ?6,
                 models_json = ?7, last_error = ?8, updated_at = ?9
             WHERE id = ?10",
            (
                external_session_id,
                status.as_str(),
                agent_info_json.as_deref(),
                capabilities_json.as_deref(),
                Some(config_options_json.as_str()),
                modes_json.as_deref(),
                models_json.as_deref(),
                last_error,
                now,
                id,
            ),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn update_session_status(
        &self,
        id: &str,
        status: SessionStatus,
        last_error: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET status = ?1, last_error = ?2, updated_at = ?3 WHERE id = ?4",
            (status.as_str(), last_error, now, id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn update_session_title(&self, id: &str, title: &str) -> Result<()> {
        let now = now_ms();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET title = ?1, updated_at = ?2 WHERE id = ?3",
            (title, now, id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn update_session_options(
        &self,
        id: &str,
        config_options: &[ConfigOption],
        modes: Option<&SessionModesState>,
        models: Option<&SessionModelsState>,
    ) -> Result<()> {
        let now = now_ms();
        let config_options_json = serde_json::to_string(config_options).map_err(storage_err)?;
        let modes_json = modes
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let models_json = models
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions
             SET config_options_json = ?1, modes_json = ?2, models_json = ?3, updated_at = ?4
             WHERE id = ?5",
            (
                Some(config_options_json.as_str()),
                modes_json.as_deref(),
                models_json.as_deref(),
                now,
                id,
            ),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn delete_session(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute("BEGIN", ()).await.map_err(storage_err)?;
        let res: Result<u64> = async {
            conn.execute("DELETE FROM acp_events WHERE session_id = ?1", [id])
                .await
                .map_err(storage_err)?;
            let changed = conn
                .execute("DELETE FROM acp_sessions WHERE id = ?1", [id])
                .await
                .map_err(storage_err)?;
            Ok(changed)
        }
        .await;
        match res {
            Ok(changed) => {
                conn.execute("COMMIT", ()).await.map_err(storage_err)?;
                if changed == 0 {
                    return Err(AcpError::NotFound(format!("session `{id}` not found")));
                }
                Ok(())
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(err)
            }
        }
    }

    // ── Events ───────────────────────────────────────────────────────

    pub async fn append_event(
        &self,
        session_id: &str,
        turn_id: Option<&str>,
        kind: &str,
        payload: &Value,
    ) -> Result<StoredSessionEvent> {
        let now = now_ms();
        let payload_json = serde_json::to_string(payload).map_err(storage_err)?;
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM acp_events WHERE session_id = ?1",
                [session_id],
            )
            .await
            .map_err(storage_err)?;
        let next_seq = match rows.next().await.map_err(storage_err)? {
            Some(row) => col_i64(&row, 0)?,
            None => 1,
        };
        drop(rows);
        conn.execute(
            "INSERT INTO acp_events (session_id, seq, turn_id, kind, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            (
                session_id,
                next_seq,
                turn_id,
                kind,
                payload_json.as_str(),
                now,
            ),
        )
        .await
        .map_err(storage_err)?;
        let _ = conn
            .execute(
                "UPDATE acp_sessions SET updated_at = ?1 WHERE id = ?2",
                (now, session_id),
            )
            .await;
        Ok(StoredSessionEvent {
            seq: next_seq,
            session_id: session_id.to_string(),
            turn_id: turn_id.map(ToOwned::to_owned),
            kind: kind.to_string(),
            payload: payload.clone(),
            created_at: now,
        })
    }

    pub async fn list_events(&self, session_id: &str) -> Result<Vec<StoredSessionEvent>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT seq, session_id, turn_id, kind, payload_json, created_at
                 FROM acp_events
                 WHERE session_id = ?1
                 ORDER BY seq ASC",
                [session_id],
            )
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            let payload_str = col_text(&row, 4)?;
            let payload = serde_json::from_str(&payload_str).unwrap_or(Value::String(payload_str));
            out.push(StoredSessionEvent {
                seq: col_i64(&row, 0)?,
                session_id: col_text(&row, 1)?,
                turn_id: col_opt_text(&row, 2)?,
                kind: col_text(&row, 3)?,
                payload,
                created_at: col_i64(&row, 5)?,
            });
        }
        Ok(out)
    }
}

pub fn validate_harness_input(input: &HarnessInput) -> Result<HarnessInput> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(AcpError::InvalidConfig(
            "harness name must not be empty".into(),
        ));
    }
    let command = input.command.trim().to_string();
    if command.is_empty() {
        return Err(AcpError::InvalidConfig(
            "harness command must not be empty".into(),
        ));
    }
    let preset = input
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let default_cwd = input
        .default_cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let auth_method = input
        .auth_method
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mut env = BTreeMap::new();
    for (k, v) in &input.env {
        let key = k.trim();
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return Err(AcpError::InvalidConfig(format!(
                "invalid environment variable name `{k}`"
            )));
        }
        env.insert(key.to_string(), v.clone());
    }
    let env_remove = input
        .env_remove
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let description = input
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mut tags = Vec::new();
    for raw in &input.tags {
        let tag = raw.trim();
        if !tag.is_empty() && !tags.iter().any(|t: &String| t.eq_ignore_ascii_case(tag)) {
            tags.push(tag.to_string());
        }
    }
    Ok(HarnessInput {
        name,
        preset,
        command,
        args: input.args.clone(),
        env,
        env_remove,
        default_cwd,
        auth_method,
        permission_mode: input.permission_mode,
        description,
        tags,
        attach_mcp: input.attach_mcp,
        enabled: input.enabled,
    })
}

fn decode_harness(row: &turso::Row) -> Result<HarnessConfig> {
    let args: Vec<String> = serde_json::from_str(&col_text(row, 4)?).unwrap_or_default();
    let env: BTreeMap<String, String> =
        serde_json::from_str(&col_text(row, 5)?).unwrap_or_default();
    let env_remove: Vec<String> = serde_json::from_str(&col_text(row, 6)?).unwrap_or_default();
    let tags: Vec<String> = col_opt_text(row, 11)?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(HarnessConfig {
        id: col_text(row, 0)?,
        name: col_text(row, 1)?,
        preset: col_opt_text(row, 2)?,
        command: col_text(row, 3)?,
        args,
        env,
        env_remove,
        default_cwd: col_opt_text(row, 7)?,
        auth_method: col_opt_text(row, 8)?,
        permission_mode: PermissionMode::parse(&col_text(row, 9)?),
        description: col_opt_text(row, 10)?,
        tags,
        attach_mcp: col_i64(row, 12)? != 0,
        enabled: col_i64(row, 13)? != 0,
        created_at: col_i64(row, 14)?,
        updated_at: col_i64(row, 15)?,
    })
}

fn decode_session(row: &turso::Row) -> Result<StoredSessionRow> {
    let additional_dirs: Vec<String> = serde_json::from_str(&col_text(row, 5)?).unwrap_or_default();
    let agent_info = col_opt_text(row, 10)?.and_then(|s| serde_json::from_str(&s).ok());
    let capabilities = col_opt_text(row, 11)?.and_then(|s| serde_json::from_str(&s).ok());
    let config_options = col_opt_text(row, 12)?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let modes = col_opt_text(row, 13)?.and_then(|s| serde_json::from_str(&s).ok());
    let models = col_opt_text(row, 14)?.and_then(|s| serde_json::from_str(&s).ok());
    Ok(StoredSessionRow {
        id: col_text(row, 0)?,
        harness_id: col_text(row, 1)?,
        harness_name: col_text(row, 2)?,
        title: col_text(row, 3)?,
        cwd: col_text(row, 4)?,
        additional_dirs,
        external_session_id: col_opt_text(row, 6)?,
        permission_mode: PermissionMode::parse(&col_text(row, 7)?),
        attach_mcp: col_i64(row, 8)? != 0,
        status: SessionStatus::parse(&col_text(row, 9)?),
        agent_info,
        capabilities,
        config_options,
        modes,
        models,
        last_error: col_opt_text(row, 15)?,
        created_by_agent: col_opt_text(row, 16)?,
        wiki_entry_id: col_opt_text(row, 17)?,
        created_at: col_i64(row, 18)?,
        updated_at: col_i64(row, 19)?,
    })
}

fn col_text(row: &turso::Row, idx: usize) -> Result<String> {
    match row.get_value(idx).map_err(storage_err)? {
        SqlValue::Text(s) => Ok(s),
        other => Err(AcpError::Storage(format!(
            "expected TEXT at col {idx}, got {other:?}"
        ))),
    }
}

fn col_opt_text(row: &turso::Row, idx: usize) -> Result<Option<String>> {
    match row.get_value(idx).map_err(storage_err)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(s) => Ok(Some(s)),
        other => Err(AcpError::Storage(format!(
            "expected NULL/TEXT at col {idx}, got {other:?}"
        ))),
    }
}

fn col_i64(row: &turso::Row, idx: usize) -> Result<i64> {
    match row.get_value(idx).map_err(storage_err)? {
        SqlValue::Integer(n) => Ok(n),
        other => Err(AcpError::Storage(format!(
            "expected INTEGER at col {idx}, got {other:?}"
        ))),
    }
}

fn bool_i64(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

fn opt_sql_text(value: Option<&str>) -> SqlValue {
    match value {
        Some(s) => SqlValue::Text(s.to_string()),
        None => SqlValue::Null,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn storage_err(err: impl std::fmt::Display) -> AcpError {
    AcpError::Storage(err.to_string())
}

fn map_unique_err(err: impl std::fmt::Display) -> AcpError {
    let msg = err.to_string();
    if msg.to_lowercase().contains("unique") {
        AcpError::Conflict("a harness with this name already exists".into())
    } else {
        AcpError::Storage(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn harness_and_session_crud_round_trip() {
        let store = AcpStorage::open_in_memory().await.unwrap();
        let created = store
            .create_harness(&HarnessInput {
                name: "Antigravity Local".into(),
                preset: Some("antigravity".into()),
                command: "agy".into(),
                args: vec!["acp".into()],
                env: BTreeMap::from([("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into())]),
                env_remove: vec![],
                default_cwd: Some("/tmp".into()),
                auth_method: Some("oauth-personal".into()),
                permission_mode: PermissionMode::AutoAllowWorkspace,
                description: Some("Local Antigravity harness".into()),
                tags: vec!["flagship".into(), "research".into()],
                attach_mcp: true,
                enabled: true,
            })
            .await
            .unwrap();
        assert_eq!(created.auth_method.as_deref(), Some("oauth-personal"));
        assert_eq!(store.list_harnesses().await.unwrap().len(), 1);

        let now = now_ms();
        let sess = StoredSessionRow {
            id: "sess-1".into(),
            harness_id: created.id.clone(),
            harness_name: created.name.clone(),
            title: "Exploratory analysis".into(),
            cwd: "/tmp".into(),
            additional_dirs: vec!["/var/tmp".into()],
            external_session_id: Some("ext-42".into()),
            permission_mode: PermissionMode::Ask,
            attach_mcp: true,
            status: SessionStatus::Running,
            agent_info: None,
            capabilities: None,
            config_options: vec![],
            modes: None,
            models: None,
            last_error: None,
            created_by_agent: Some("/root/researcher".into()),
            wiki_entry_id: Some("entry-123".into()),
            created_at: now,
            updated_at: now,
        };
        store.insert_session(&sess).await.unwrap();
        let ev1 = store
            .append_event("sess-1", Some("t1"), "user_prompt", &json!({"text": "hi"}))
            .await
            .unwrap();
        assert_eq!(ev1.seq, 1);

        store.reset_transient_statuses().await.unwrap();
        let loaded = store.get_session("sess-1").await.unwrap().unwrap();
        assert_eq!(loaded.status, SessionStatus::Stopped);
        assert_eq!(loaded.additional_dirs, vec!["/var/tmp"]);

        store.delete_session("sess-1").await.unwrap();
        assert!(store.get_session("sess-1").await.unwrap().is_none());
    }
}
