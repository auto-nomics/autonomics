//! Turso persistence layer for independent ACP harnesses, sessions, and
//! session timeline events (`<state_dir>/acp.db`).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;
use tokio::sync::Mutex;
use turso::{Connection, Value as SqlValue};

use crate::adapter_version::{AdapterVerification, managed_adapter, stable_version};
use crate::error::{AcpError, Result};
use crate::mcp::types::{HostServerDef, McpTransport, McpWorkspaces};
use crate::types::{
    AgentCapabilitiesView, AgentInfo, ConfigOption, HarnessConfig, HarnessHandoff, HarnessInput,
    McpAccessMode, PermissionMode, SessionForkKind, SessionModelsState, SessionModesState,
    SessionStatus, StoredSessionEvent,
};
use crate::usage::types::{AccountUsagePreferences, ProviderUsageSnapshot, UsageProviderId};
use crate::workspace::{Workspace, WorkspaceKind, WorkspaceMount};

/// One row of `acp_mcp_servers`: a host-list server as it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMcpRecord {
    pub id: String,
    pub name: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    /// A command server's environment, as the list keeps it.
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    /// The sealed vault entry holding this HTTP server's headers or sign-in.
    pub credential_id: Option<String>,
    pub shared_process: bool,
    pub enabled: bool,
    pub agents_off: Vec<String>,
    pub workspaces: McpWorkspaces,
    pub created_at: i64,
    pub updated_at: i64,
}

impl HostMcpRecord {
    /// The server as a definition: headers stay sealed in the vault.
    pub fn definition(&self) -> HostServerDef {
        match self.transport {
            McpTransport::Http => HostServerDef::Http {
                name: self.name.clone(),
                url: self.url.clone().unwrap_or_default(),
                headers: BTreeMap::new(),
                credential: self.credential_id.clone(),
            },
            McpTransport::Stdio => HostServerDef::Command {
                name: self.name.clone(),
                command: self.command.clone().unwrap_or_default(),
                args: self.args.clone(),
                env: self.env.clone(),
            },
        }
    }
}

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
    mcp_access      TEXT NOT NULL DEFAULT 'read_only',
    enabled         INTEGER NOT NULL DEFAULT 1,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    launch_revision INTEGER NOT NULL DEFAULT 0,
    previous_adapter_version TEXT,
    adapter_verification_json TEXT,
    previous_deployed_command TEXT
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
    mcp_access           TEXT NOT NULL DEFAULT 'read_only',
    status               TEXT NOT NULL DEFAULT 'stopped',
    agent_info_json      TEXT,
    capabilities_json    TEXT,
    config_options_json  TEXT,
    modes_json           TEXT,
    models_json          TEXT,
    last_error           TEXT,
    created_by_agent     TEXT,
    wiki_entry_id        TEXT,
    forked_from_session_id TEXT,
    forked_from_event_seq  INTEGER,
    fork_kind              TEXT,
    fork_context_pending   INTEGER NOT NULL DEFAULT 0,
    handoff_json         TEXT,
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

CREATE TABLE IF NOT EXISTS acp_prompt_images (
    session_id TEXT NOT NULL,
    event_seq INTEGER NOT NULL,
    attachment_index INTEGER NOT NULL,
    mime_type TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (session_id, event_seq, attachment_index)
);

-- The host's MCP server list. Saved header values and sign-ins never live
-- here: `credential_id` names a sealed entry in the vault.
CREATE TABLE IF NOT EXISTS acp_mcp_servers (
    id                   TEXT PRIMARY KEY NOT NULL,
    name                 TEXT NOT NULL UNIQUE,
    transport            TEXT NOT NULL,
    command              TEXT,
    args_json            TEXT NOT NULL DEFAULT '[]',
    env_json             TEXT NOT NULL DEFAULT '{}',
    url                  TEXT,
    credential_id        TEXT,
    shared_process       INTEGER NOT NULL DEFAULT 0,
    enabled              INTEGER NOT NULL DEFAULT 1,
    agents_off_json      TEXT NOT NULL DEFAULT '[]',
    workspaces_json      TEXT NOT NULL DEFAULT '{\"later\":true,\"on\":[],\"off\":[]}',
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);

-- Per harness: whether the user let Autonomics keep its servers in that
-- harness's own MCP file.
CREATE TABLE IF NOT EXISTS acp_mcp_file_sync_consent (
    agent_id   TEXT PRIMARY KEY NOT NULL,
    enabled    INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

-- Monotonic counters. `mcp_epoch` advances on every write to the list, to a
-- sign-in, or on a revocation, so a running session can tell whether the
-- servers it launched with are still what the list says.
CREATE TABLE IF NOT EXISTS acp_meta_counters (
    key   TEXT PRIMARY KEY NOT NULL,
    value INTEGER NOT NULL
);

-- Account-usage tracking: the user's display preferences, and each
-- provider's last reading so the status bar has something to show before
-- the first refresh of a daemon run.
CREATE TABLE IF NOT EXISTS acp_usage_preferences (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- A workspace: one directory a harness session runs in, with the mounts a
-- session there is given. `crates/acp/src/workspace` owns this table.
CREATE TABLE IF NOT EXISTS acp_workspaces (
    id                      TEXT PRIMARY KEY NOT NULL,
    name                    TEXT NOT NULL,
    slug                    TEXT NOT NULL,
    kind                    TEXT NOT NULL,
    root_path               TEXT NOT NULL UNIQUE,
    parent_workspace_id     TEXT,
    git_branch              TEXT,
    base_branch             TEXT,
    mounts_json             TEXT NOT NULL DEFAULT '[]',
    default_harness_id      TEXT,
    default_permission_mode TEXT NOT NULL DEFAULT 'auto_allow_workspace',
    default_mcp_access      TEXT NOT NULL DEFAULT 'read_only',
    standing_instructions   TEXT,
    wiki_entry_id           TEXT,
    target_location_id      TEXT,
    remote_root_path        TEXT,
    tags_json               TEXT NOT NULL DEFAULT '[]',
    pinned                  INTEGER NOT NULL DEFAULT 0,
    archived                INTEGER NOT NULL DEFAULT 0,
    created_by_agent        TEXT,
    created_at              INTEGER NOT NULL,
    updated_at              INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_acp_workspaces_active
    ON acp_workspaces(archived, pinned DESC, updated_at DESC);

CREATE TABLE IF NOT EXISTS acp_usage_cache (
    provider      TEXT PRIMARY KEY NOT NULL,
    snapshot_json TEXT NOT NULL,
    updated_at    INTEGER NOT NULL
);
";

const MIGRATION_ALTERS: &[&str] = &[
    "ALTER TABLE acp_harnesses ADD COLUMN launch_revision INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE acp_harnesses ADD COLUMN previous_adapter_version TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN adapter_verification_json TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN previous_deployed_command TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN auth_method TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN description TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN tags_json TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE acp_sessions ADD COLUMN additional_dirs_json TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE acp_sessions ADD COLUMN models_json TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN created_by_agent TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN wiki_entry_id TEXT",
    "ALTER TABLE acp_workspaces ADD COLUMN target_location_id TEXT",
    "ALTER TABLE acp_workspaces ADD COLUMN remote_root_path TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN mcp_delivered_json TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN mcp_resume_cursor TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN linked_skill_roots_json TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE acp_sessions ADD COLUMN standing_instructions TEXT",
    "ALTER TABLE acp_harnesses ADD COLUMN mcp_access TEXT NOT NULL DEFAULT 'read_only'",
    "ALTER TABLE acp_sessions ADD COLUMN mcp_access TEXT NOT NULL DEFAULT 'read_only'",
    "ALTER TABLE acp_sessions ADD COLUMN workspace_id TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN read_only_dirs_json TEXT NOT NULL DEFAULT '[]'",
    "ALTER TABLE acp_sessions ADD COLUMN forked_from_session_id TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN forked_from_event_seq INTEGER",
    "ALTER TABLE acp_sessions ADD COLUMN fork_kind TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN fork_context_pending INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE acp_sessions ADD COLUMN handoff_json TEXT",
    "ALTER TABLE acp_sessions ADD COLUMN selection_only INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE acp_sessions ADD COLUMN selection_read_tools INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE acp_sessions ADD COLUMN citation_verification INTEGER NOT NULL DEFAULT 0",
];

/// Stored row for `acp_sessions`.
#[derive(Debug, Clone)]
pub struct StoredSessionRow {
    pub id: String,
    pub selection_only: bool,
    pub selection_read_tools: bool,
    pub citation_verification: bool,
    pub harness_id: String,
    pub harness_name: String,
    pub title: String,
    pub cwd: String,
    pub additional_dirs: Vec<String>,
    pub external_session_id: Option<String>,
    pub permission_mode: PermissionMode,
    pub attach_mcp: bool,
    pub mcp_access: McpAccessMode,
    pub status: SessionStatus,
    pub agent_info: Option<AgentInfo>,
    pub capabilities: Option<AgentCapabilitiesView>,
    pub config_options: Vec<ConfigOption>,
    pub modes: Option<SessionModesState>,
    pub models: Option<SessionModelsState>,
    pub last_error: Option<String>,
    pub created_by_agent: Option<String>,
    pub wiki_entry_id: Option<String>,
    /// What the session's last launch was given from the host's MCP list,
    /// for its `/mcp` rows and to tell whether the list moved since.
    pub mcp_delivered: Option<Value>,
    /// Antigravity: the session's sign-in and MCP set, which a reopen must match.
    pub mcp_resume_cursor: Option<String>,
    /// Skill folders bound to this session, handed to its harness at launch.
    pub linked_skill_roots: Vec<String>,
    /// Standing instructions delivered to the harness's system prompt.
    pub standing_instructions: Option<String>,
    /// The workspace a session was opened in, when it was opened in one.
    pub workspace_id: Option<String>,
    /// Roots a session may read but never edit without asking, whatever its
    /// permission mode: read-only mounts and a managed workspace's `inputs/`.
    pub read_only_dirs: Vec<String>,
    /// The chat this session was forked from, if any.
    pub forked_from_session_id: Option<String>,
    /// The last copied event seq of the source history (child boundary).
    pub forked_from_event_seq: Option<i64>,
    /// `native` (ACP `session/fork`) or `portable` (local transcript copy).
    pub fork_kind: Option<SessionForkKind>,
    /// A portable fork still owes its harness the inherited history as context.
    pub fork_context_pending: bool,
    /// Pending state of an in-chat harness switch, if any.
    pub handoff: Option<HarnessHandoff>,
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
                        attach_mcp, enabled, created_at, updated_at, mcp_access,
                        launch_revision, previous_adapter_version, adapter_verification_json, previous_deployed_command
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
        read_harness(&conn, id).await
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
            mcp_access: validated.mcp_access,
            enabled: validated.enabled,
            created_at: now,
            updated_at: now,
            launch_revision: 0,
            previous_deployed_command: None,
            previous_adapter_version: None,
            adapter_verification: None,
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
            SqlValue::Text(config.mcp_access.as_str().to_string()),
        ];
        conn.execute(
            "INSERT INTO acp_harnesses (
                id, name, preset, command, args_json, env_json, env_remove_json,
                default_cwd, auth_method, permission_mode, description, tags_json,
                attach_mcp, enabled, created_at, updated_at, mcp_access
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params,
        )
        .await
        .map_err(map_unique_err)?;
        Ok(config)
    }

    pub async fn update_harness(&self, id: &str, input: &HarnessInput) -> Result<HarnessConfig> {
        self.update_harness_at_revision(id, input, None).await
    }

    pub async fn update_harness_at_revision(
        &self,
        id: &str,
        input: &HarnessInput,
        expected_revision: Option<i64>,
    ) -> Result<HarnessConfig> {
        let validated = validate_harness_input(input)?;
        let now = now_ms();
        let args_json = serde_json::to_string(&validated.args).map_err(storage_err)?;
        let env_json = serde_json::to_string(&validated.env).map_err(storage_err)?;
        let env_remove_json = serde_json::to_string(&validated.env_remove).map_err(storage_err)?;
        let tags_json = serde_json::to_string(&validated.tags).map_err(storage_err)?;

        let conn = self.conn.lock().await;
        let current = read_harness(&conn, id)
            .await?
            .ok_or_else(|| missing_harness(id))?;
        let launch_changed = current.preset != validated.preset
            || current.command != validated.command
            || current.args != validated.args
            || current.env != validated.env
            || current.env_remove != validated.env_remove
            || current.default_cwd != validated.default_cwd;
        let current_adapter =
            managed_adapter(current.preset.as_deref(), &current.command, &current.args);
        let incoming_adapter = managed_adapter(
            validated.preset.as_deref(),
            &validated.command,
            &validated.args,
        );
        let adapter_changed = current_adapter != incoming_adapter;
        if expected_revision.is_some_and(|revision| revision != current.launch_revision)
            || (expected_revision.is_none()
                && adapter_changed
                && current_adapter.is_some()
                && current.launch_revision > 0)
        {
            return Err(stale_harness());
        }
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
            SqlValue::Text(validated.mcp_access.as_str().to_string()),
            SqlValue::Integer(bool_i64(validated.enabled)),
            SqlValue::Integer(now),
            SqlValue::Text(id.to_string()),
            SqlValue::Integer(current.launch_revision),
            SqlValue::Integer(i64::from(launch_changed)),
            SqlValue::Integer(i64::from(adapter_changed)),
        ];
        let changed = conn
            .execute(
                "UPDATE acp_harnesses
                 SET name = ?1, preset = ?2, command = ?3, args_json = ?4, env_json = ?5,
                     env_remove_json = ?6, default_cwd = ?7, auth_method = ?8,
                     permission_mode = ?9, description = ?10, tags_json = ?11,
                     attach_mcp = ?12, mcp_access = ?13, enabled = ?14, updated_at = ?15,
                     launch_revision = launch_revision + ?18,
                     previous_adapter_version = CASE WHEN ?19 = 1 THEN NULL ELSE previous_adapter_version END,
                     adapter_verification_json = CASE WHEN ?18 = 1 THEN NULL ELSE adapter_verification_json END,
                     previous_deployed_command = CASE WHEN command = ?3 THEN previous_deployed_command ELSE NULL END
                 WHERE id = ?16 AND launch_revision = ?17",
                params,
            )
            .await
            .map_err(map_unique_err)?;
        if changed == 0 {
            return Err(stale_harness());
        }
        let _ = conn
            .execute(
                "UPDATE acp_sessions SET harness_name = ?1 WHERE harness_id = ?2",
                (validated.name.as_str(), id),
            )
            .await;
        read_harness(&conn, id)
            .await?
            .ok_or_else(|| missing_harness(id))
    }

    /// Apply an exact candidate already checked by the caller against its release source.
    pub async fn apply_adapter_version(
        &self,
        id: &str,
        expected_revision: i64,
        version: &str,
    ) -> Result<HarnessConfig> {
        self.change_adapter_version(id, expected_revision, Some(version))
            .await
    }

    pub async fn restore_adapter_version(
        &self,
        id: &str,
        expected_revision: i64,
    ) -> Result<HarnessConfig> {
        self.change_adapter_version(id, expected_revision, None)
            .await
    }

    async fn change_adapter_version(
        &self,
        id: &str,
        expected_revision: i64,
        candidate: Option<&str>,
    ) -> Result<HarnessConfig> {
        let conn = self.conn.lock().await;
        let mut harness = read_harness(&conn, id)
            .await?
            .ok_or_else(|| missing_harness(id))?;
        let state = harness.adapter_version().ok_or_else(|| {
            AcpError::InvalidConfig("this harness has no managed package adapter".into())
        })?;
        if candidate.is_some() && candidate == state.configured_version.as_deref() {
            return Ok(harness);
        }
        if state.revision != expected_revision {
            return Err(stale_harness());
        }

        let (target, previous) = if let Some(candidate) = candidate {
            let parsed = stable_version(candidate).ok_or_else(|| {
                AcpError::InvalidConfig("expected an exact stable package version".into())
            })?;
            if state
                .configured_version
                .as_deref()
                .and_then(stable_version)
                .is_some_and(|current| parsed <= current)
            {
                return Err(AcpError::InvalidConfig(
                    "candidate is older than the configured version".into(),
                ));
            }
            if state.previous_version.is_some()
                && !matches!(
                    state.verification,
                    Some(AdapterVerification::Verified { .. })
                )
            {
                return Err(AcpError::Conflict(
                    "verify or restore the current adapter version first".into(),
                ));
            }
            (candidate, state.configured_version.as_deref())
        } else {
            let previous = state.previous_version.as_deref().ok_or_else(|| {
                AcpError::Conflict("no previous fixed adapter version to restore".into())
            })?;
            (previous, None)
        };
        let adapter = managed_adapter(harness.preset.as_deref(), &harness.command, &harness.args)
            .ok_or_else(|| {
            AcpError::InvalidConfig("invalid package launch configuration".into())
        })?;
        let index = adapter.index;
        harness.args[index] = format!("{}{}{target}", state.package, state.runner.separator());
        let args_json = serde_json::to_string(&harness.args).map_err(storage_err)?;
        let changed = conn
            .execute(
                "UPDATE acp_harnesses SET args_json = ?1, previous_adapter_version = ?2,
                 adapter_verification_json = NULL, launch_revision = launch_revision + 1,
                 updated_at = ?3
             WHERE id = ?4 AND launch_revision = ?5",
                (
                    args_json,
                    opt_sql_text(previous),
                    now_ms(),
                    id,
                    expected_revision,
                ),
            )
            .await
            .map_err(storage_err)?;
        if changed == 0 {
            return Err(stale_harness());
        }
        read_harness(&conn, id)
            .await?
            .ok_or_else(|| missing_harness(id))
    }

    /// Switch between already verified private binary deployments.
    pub(crate) async fn switch_deployed_command(
        &self,
        id: &str,
        revision: i64,
        command: &str,
        previous: Option<&str>,
    ) -> Result<HarnessConfig> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "UPDATE acp_harnesses SET command = ?1, previous_deployed_command = ?2,
                 launch_revision = launch_revision + 1, updated_at = ?3
             WHERE id = ?4 AND launch_revision = ?5",
                (command, opt_sql_text(previous), now_ms(), id, revision),
            )
            .await
            .map_err(storage_err)?;
        if changed == 0 {
            return Err(stale_harness());
        }
        read_harness(&conn, id)
            .await?
            .ok_or_else(|| missing_harness(id))
    }

    pub(crate) async fn record_adapter_verification(
        &self,
        id: &str,
        launch_revision: i64,
        verification: &AdapterVerification,
    ) -> Result<bool> {
        let json = serde_json::to_string(verification).map_err(storage_err)?;
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "UPDATE acp_harnesses SET adapter_verification_json = ?1
             WHERE id = ?2 AND launch_revision = ?3",
                (json, id, launch_revision),
            )
            .await
            .map_err(storage_err)?;
        Ok(changed != 0)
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
                        wiki_entry_id, created_at, updated_at,
                        mcp_delivered_json, mcp_resume_cursor, linked_skill_roots_json,
                        standing_instructions, mcp_access, workspace_id,
                        read_only_dirs_json, forked_from_session_id, forked_from_event_seq,
                        fork_kind, fork_context_pending, handoff_json, selection_only, selection_read_tools, citation_verification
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
                        wiki_entry_id, created_at, updated_at,
                        mcp_delivered_json, mcp_resume_cursor, linked_skill_roots_json,
                        standing_instructions, mcp_access, workspace_id,
                        read_only_dirs_json, forked_from_session_id, forked_from_event_seq,
                        fork_kind, fork_context_pending, handoff_json, selection_only, selection_read_tools, citation_verification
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
        self.insert_session_with_events(row, &[]).await
    }

    /// Insert a freshly forked session and its copied timeline in one transaction.
    pub async fn insert_session_with_events(
        &self,
        row: &StoredSessionRow,
        events: &[StoredSessionEvent],
    ) -> Result<()> {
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
        let mcp_delivered_json = row
            .mcp_delivered
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let linked_skill_roots_json =
            serde_json::to_string(&row.linked_skill_roots).map_err(storage_err)?;
        let read_only_dirs_json =
            serde_json::to_string(&row.read_only_dirs).map_err(storage_err)?;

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
            opt_sql_text(mcp_delivered_json.as_deref()),
            opt_sql_text(row.mcp_resume_cursor.as_deref()),
            SqlValue::Text(linked_skill_roots_json),
            opt_sql_text(row.standing_instructions.as_deref()),
            SqlValue::Text(row.mcp_access.as_str().to_string()),
            opt_sql_text(row.workspace_id.as_deref()),
            SqlValue::Text(read_only_dirs_json),
            opt_sql_text(row.forked_from_session_id.as_deref()),
            row.forked_from_event_seq
                .map(SqlValue::Integer)
                .unwrap_or(SqlValue::Null),
            opt_sql_text(row.fork_kind.map(|kind| kind.as_str())),
            SqlValue::Integer(bool_i64(row.fork_context_pending)),
            opt_sql_text(
                row.handoff
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(storage_err)?
                    .as_deref(),
            ),
            SqlValue::Integer(bool_i64(row.selection_only)),
            SqlValue::Integer(bool_i64(row.selection_read_tools)),
            SqlValue::Integer(bool_i64(row.citation_verification)),
        ];
        conn.execute("BEGIN", ()).await.map_err(storage_err)?;
        let result: Result<()> = async {
        conn.execute(
            "INSERT INTO acp_sessions (
                id, harness_id, harness_name, title, cwd, additional_dirs_json,
                external_session_id, permission_mode, attach_mcp, status,
                agent_info_json, capabilities_json, config_options_json,
                modes_json, models_json, last_error, created_by_agent,
                wiki_entry_id, created_at, updated_at,
                mcp_delivered_json, mcp_resume_cursor, linked_skill_roots_json,
                standing_instructions, mcp_access, workspace_id, read_only_dirs_json,
                forked_from_session_id, forked_from_event_seq, fork_kind, fork_context_pending,
                handoff_json, selection_only, selection_read_tools, citation_verification
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35)",
            params,
        )
        .await
        .map_err(storage_err)?;
        for event in events {
            let payload_json = serde_json::to_string(&event.payload).map_err(storage_err)?;
            conn.execute(
                "INSERT INTO acp_events (session_id, seq, turn_id, kind, payload_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    row.id.as_str(),
                    event.seq,
                    event.turn_id.as_deref(),
                    event.kind.as_str(),
                    payload_json.as_str(),
                    event.created_at,
                ),
            )
            .await
            .map_err(storage_err)?;
        }
        if let Some(source) = &row.forked_from_session_id {
            conn.execute(
                "INSERT INTO acp_prompt_images
                 SELECT ?1, event_seq, attachment_index, mime_type, data FROM acp_prompt_images
                 WHERE session_id = ?2 AND event_seq <= ?3",
                (row.id.as_str(), source.as_str(), row.forked_from_event_seq.unwrap_or(0)),
            ).await.map_err(storage_err)?;
        }
        Ok(())
        }.await;
        finish_transaction(&conn, result).await
    }

    /// Atomically consume a portable fork's one-time context handoff flag.
    pub async fn take_fork_context_pending(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT fork_context_pending FROM acp_sessions WHERE id = ?1",
                [id],
            )
            .await
            .map_err(storage_err)?;
        let pending = match rows.next().await.map_err(storage_err)? {
            Some(row) => col_i64(&row, 0)? != 0,
            None => return Ok(false),
        };
        drop(rows);
        if pending {
            conn.execute(
                "UPDATE acp_sessions SET fork_context_pending = 0 WHERE id = ?1",
                [id],
            )
            .await
            .map_err(storage_err)?;
        }
        Ok(pending)
    }

    /// Move a chat onto another harness (or back to the one it was switched
    /// from). A recorded switch context supersedes a portable fork's, so the
    /// next prompt does not carry the transcript twice. Negotiated per-process state does not carry across harnesses, so
    /// it is cleared; `external_session_id` is what the new row keeps.
    pub async fn switch_session_harness(
        &self,
        id: &str,
        harness: &HarnessConfig,
        external_session_id: Option<&str>,
        handoff: Option<&HarnessHandoff>,
    ) -> Result<()> {
        let handoff_json = handoff
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions
             SET harness_id = ?1, harness_name = ?2, external_session_id = ?3,
                 permission_mode = ?4,
                 attach_mcp = CASE WHEN citation_verification != 0 THEN attach_mcp ELSE ?5 END,
                 mcp_access = CASE WHEN citation_verification != 0 THEN mcp_access ELSE ?6 END,
                 agent_info_json = NULL, capabilities_json = NULL, config_options_json = '[]',
                 modes_json = NULL, models_json = NULL, last_error = NULL,
                 status = 'stopped', handoff_json = ?7, updated_at = ?8,
                 fork_context_pending = CASE WHEN ?7 IS NULL THEN fork_context_pending ELSE 0 END
             WHERE id = ?9",
            (
                harness.id.as_str(),
                harness.name.as_str(),
                external_session_id,
                harness.permission_mode.as_str(),
                bool_i64(harness.attach_mcp),
                harness.mcp_access.as_str(),
                handoff_json.as_deref(),
                now_ms(),
                id,
            ),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    /// Mark whether a chat's harness switch still owes its context. No-op without a switch.
    pub async fn set_handoff_context_pending(&self, id: &str, pending: bool) -> Result<()> {
        let mut handoff = self
            .get_session(id)
            .await?
            .and_then(|row| row.handoff)
            .ok_or_else(|| AcpError::NotFound(format!("session `{id}` not found")))?;
        if handoff.context_pending == pending {
            return Ok(());
        }
        handoff.context_pending = pending;
        let handoff_json = serde_json::to_string(&handoff).map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET handoff_json = ?1 WHERE id = ?2",
            (handoff_json.as_str(), id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn set_fork_context_pending(&self, id: &str, pending: bool) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET fork_context_pending = ?1 WHERE id = ?2",
            (bool_i64(pending), id),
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
        mcp_access: Option<McpAccessMode>,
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
        if let Some(access) = mcp_access {
            current.mcp_access = access;
        }
        current.updated_at = now_ms();
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions
             SET title = ?1, permission_mode = ?2, attach_mcp = ?3, mcp_access = ?4, updated_at = ?5
             WHERE id = ?6",
            (
                current.title.as_str(),
                current.permission_mode.as_str(),
                bool_i64(current.attach_mcp),
                current.mcp_access.as_str(),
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
            conn.execute("DELETE FROM acp_prompt_images WHERE session_id = ?1", [id])
                .await
                .map_err(storage_err)?;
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

    // ── Session MCP / skills ─────────────────────────────────────────

    /// Record what a session's launch was given, and the cursor a reopen of
    /// it must match (`None` clears either).
    pub async fn update_session_mcp(
        &self,
        id: &str,
        delivered: Option<&Value>,
        resume_cursor: Option<&str>,
    ) -> Result<()> {
        let delivered_json = delivered
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET mcp_delivered_json = ?1, mcp_resume_cursor = ?2 WHERE id = ?3",
            (delivered_json.as_deref(), resume_cursor, id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn update_session_linked_skill_roots(
        &self,
        id: &str,
        roots: &[String],
    ) -> Result<()> {
        let roots_json = serde_json::to_string(roots).map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET linked_skill_roots_json = ?1, updated_at = ?2 WHERE id = ?3",
            (roots_json.as_str(), now_ms(), id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn update_session_standing_instructions(
        &self,
        id: &str,
        text: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET standing_instructions = ?1, updated_at = ?2 WHERE id = ?3",
            (text, now_ms(), id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    // ── Host MCP servers ─────────────────────────────────────────────

    pub async fn list_mcp_servers(&self) -> Result<Vec<HostMcpRecord>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, name, transport, command, args_json, env_json, url,
                        credential_id, shared_process, enabled, agents_off_json,
                        workspaces_json, created_at, updated_at
                 FROM acp_mcp_servers ORDER BY created_at ASC, name ASC",
                (),
            )
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.push(decode_mcp_server(&row)?);
        }
        Ok(out)
    }

    pub async fn insert_mcp_server(&self, record: &HostMcpRecord) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO acp_mcp_servers (
                id, name, transport, command, args_json, env_json, url, credential_id,
                shared_process, enabled, agents_off_json, workspaces_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            mcp_params(record),
        )
        .await
        .map_err(map_unique_err)?;
        Ok(())
    }

    pub async fn update_mcp_server(&self, record: &HostMcpRecord) -> Result<()> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute(
                "UPDATE acp_mcp_servers
                 SET name = ?2, transport = ?3, command = ?4, args_json = ?5, env_json = ?6,
                     url = ?7, credential_id = ?8, shared_process = ?9, enabled = ?10,
                     agents_off_json = ?11, workspaces_json = ?12, updated_at = ?13
                 WHERE id = ?1",
                {
                    let mut params = mcp_params(record);
                    params.truncate(13);
                    params
                },
            )
            .await
            .map_err(map_unique_err)?;
        if changed == 0 {
            return Err(AcpError::NotFound(format!(
                "MCP server `{}` not found",
                record.id
            )));
        }
        Ok(())
    }

    pub async fn delete_mcp_server(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().await;
        let changed = conn
            .execute("DELETE FROM acp_mcp_servers WHERE id = ?1", [id])
            .await
            .map_err(storage_err)?;
        Ok(changed > 0)
    }

    // ── File sync consent ────────────────────────────────────────────

    pub async fn file_sync_consent(&self) -> Result<BTreeMap<String, bool>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT agent_id, enabled FROM acp_mcp_file_sync_consent",
                (),
            )
            .await
            .map_err(storage_err)?;
        let mut out = BTreeMap::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.insert(col_text(&row, 0)?, col_i64(&row, 1)? != 0);
        }
        Ok(out)
    }

    pub async fn set_file_sync_consent(&self, agent_id: &str, enabled: bool) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO acp_mcp_file_sync_consent (agent_id, enabled, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(agent_id) DO UPDATE SET enabled = ?2, updated_at = ?3",
            (agent_id, bool_i64(enabled), now_ms()),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    // ── Counters ─────────────────────────────────────────────────────

    pub async fn read_counter(&self, key: &str) -> Result<i64> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query("SELECT value FROM acp_meta_counters WHERE key = ?1", [key])
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => col_i64(&row, 0),
            None => Ok(0),
        }
    }

    /// Advance `key` by one and return its new value.
    pub async fn bump_counter(&self, key: &str) -> Result<i64> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO acp_meta_counters (key, value) VALUES (?1, 1)
             ON CONFLICT(key) DO UPDATE SET value = value + 1",
            [key],
        )
        .await
        .map_err(storage_err)?;
        let mut rows = conn
            .query("SELECT value FROM acp_meta_counters WHERE key = ?1", [key])
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => col_i64(&row, 0),
            None => Ok(1),
        }
    }

    // ── Account usage ───────────────────────────────────────────────

    /// The saved display preferences, or `None` before the first change.
    pub async fn load_usage_preferences(&self) -> Result<Option<AccountUsagePreferences>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT value_json FROM acp_usage_preferences WHERE id = 1",
                (),
            )
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => {
                let mut prefs: AccountUsagePreferences = serde_json::from_str(&col_text(&row, 0)?)
                    .map_err(|e| AcpError::Storage(format!("decode usage preferences: {e}")))?;
                prefs.normalize();
                Ok(Some(prefs))
            }
            None => Ok(None),
        }
    }

    pub async fn save_usage_preferences(&self, prefs: &AccountUsagePreferences) -> Result<()> {
        let json = serde_json::to_string(prefs)
            .map_err(|e| AcpError::Storage(format!("encode usage preferences: {e}")))?;
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO acp_usage_preferences (id, value_json, updated_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET value_json = ?1, updated_at = ?2",
            (json, now_ms()),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    /// Every provider's last reading. A row that no longer decodes (an
    /// older schema) is skipped rather than failing the whole load.
    pub async fn load_usage_cache(
        &self,
    ) -> Result<BTreeMap<UsageProviderId, ProviderUsageSnapshot>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query("SELECT provider, snapshot_json FROM acp_usage_cache", ())
            .await
            .map_err(storage_err)?;
        let mut out = BTreeMap::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            let provider = col_text(&row, 0)?;
            if let Ok(snapshot) = serde_json::from_str::<ProviderUsageSnapshot>(&col_text(&row, 1)?)
                && snapshot.provider.as_str() == provider
                && UsageProviderId::parse(&provider).is_some()
            {
                out.insert(snapshot.provider, snapshot);
            }
        }
        Ok(out)
    }

    pub async fn save_usage_snapshot(&self, snapshot: &ProviderUsageSnapshot) -> Result<()> {
        let json = serde_json::to_string(snapshot)
            .map_err(|e| AcpError::Storage(format!("encode usage snapshot: {e}")))?;
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO acp_usage_cache (provider, snapshot_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(provider) DO UPDATE SET snapshot_json = ?2, updated_at = ?3",
            (snapshot.provider.as_str(), json, now_ms()),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    // ── Events ───────────────────────────────────────────────────────

    /// Store `workspace_id` on a session. An unknown workspace is refused.
    pub async fn set_session_workspace(&self, id: &str, workspace_id: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET workspace_id = ?1 WHERE id = ?2",
            (workspace_id, id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    /// Store what a session's workspace adds to it: its additional
    /// directories, the roots it may not edit unasked, its skill roots, and
    /// its standing instructions behind the workspace's.
    pub async fn update_session_dirs(
        &self,
        id: &str,
        additional_dirs: &[String],
        read_only_dirs: &[String],
        linked_skill_roots: &[String],
        standing_instructions: Option<&str>,
    ) -> Result<()> {
        let dirs = serde_json::to_string(additional_dirs).map_err(storage_err)?;
        let read_only = serde_json::to_string(read_only_dirs).map_err(storage_err)?;
        let skills = serde_json::to_string(linked_skill_roots).map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions
             SET additional_dirs_json = ?1, read_only_dirs_json = ?2,
                 linked_skill_roots_json = ?3, standing_instructions = ?4
             WHERE id = ?5",
            (dirs, read_only, skills, standing_instructions, id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    /// Store the roots a session may read but not edit without asking.
    pub async fn update_session_read_only_dirs(&self, id: &str, dirs: &[String]) -> Result<()> {
        let dirs_json = serde_json::to_string(dirs).map_err(storage_err)?;
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET read_only_dirs_json = ?1 WHERE id = ?2",
            (dirs_json, id),
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    /// Sessions that belong to no workspace yet, oldest first.
    pub async fn list_sessions_without_workspace(&self) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, cwd FROM acp_sessions
                 WHERE workspace_id IS NULL
                 ORDER BY created_at ASC, id ASC",
                (),
            )
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.push((col_text(&row, 0)?, col_text(&row, 1)?));
        }
        Ok(out)
    }

    // ── Workspaces ───────────────────────────────────────────────────

    /// Every workspace, pinned first and then by last update. Archived ones
    /// are returned only when `include_archived` is set.
    pub async fn list_workspaces(&self, include_archived: bool) -> Result<Vec<Workspace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, name, slug, kind, root_path, parent_workspace_id, git_branch,
                        base_branch, mounts_json, default_harness_id,
                        default_permission_mode, default_mcp_access, standing_instructions,
                        wiki_entry_id, tags_json, pinned, archived, created_by_agent,
                        created_at, updated_at, target_location_id, remote_root_path
                 FROM acp_workspaces
                 WHERE ?1 OR archived = 0
                 ORDER BY pinned DESC, updated_at DESC, created_at DESC",
                [i64::from(include_archived)],
            )
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.push(decode_workspace(&row)?);
        }
        Ok(out)
    }

    pub async fn get_workspace(&self, id: &str) -> Result<Option<Workspace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, name, slug, kind, root_path, parent_workspace_id, git_branch,
                        base_branch, mounts_json, default_harness_id,
                        default_permission_mode, default_mcp_access, standing_instructions,
                        wiki_entry_id, tags_json, pinned, archived, created_by_agent,
                        created_at, updated_at, target_location_id, remote_root_path
                 FROM acp_workspaces WHERE id = ?1",
                [id],
            )
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => Ok(Some(decode_workspace(&row)?)),
            None => Ok(None),
        }
    }

    pub async fn find_workspace_by_root(&self, root_path: &str) -> Result<Option<Workspace>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, name, slug, kind, root_path, parent_workspace_id, git_branch,
                        base_branch, mounts_json, default_harness_id,
                        default_permission_mode, default_mcp_access, standing_instructions,
                        wiki_entry_id, tags_json, pinned, archived, created_by_agent,
                        created_at, updated_at, target_location_id, remote_root_path
                 FROM acp_workspaces WHERE root_path = ?1",
                [root_path],
            )
            .await
            .map_err(storage_err)?;
        match rows.next().await.map_err(storage_err)? {
            Some(row) => Ok(Some(decode_workspace(&row)?)),
            None => Ok(None),
        }
    }

    /// Insert a workspace, or replace the row that has the same `id`.
    pub async fn upsert_workspace(&self, ws: &Workspace) -> Result<()> {
        let mounts_json = serde_json::to_string(&ws.mounts).map_err(storage_err)?;
        let tags_json = serde_json::to_string(&ws.tags).map_err(storage_err)?;
        let params: Vec<SqlValue> = vec![
            SqlValue::Text(ws.id.clone()),
            SqlValue::Text(ws.name.clone()),
            SqlValue::Text(ws.slug.clone()),
            SqlValue::Text(ws.kind.as_str().to_string()),
            SqlValue::Text(ws.root_path.clone()),
            opt_sql_text(ws.parent_workspace_id.as_deref()),
            opt_sql_text(ws.git_branch.as_deref()),
            opt_sql_text(ws.base_branch.as_deref()),
            SqlValue::Text(mounts_json),
            opt_sql_text(ws.default_harness_id.as_deref()),
            SqlValue::Text(ws.permission_mode.as_str().to_string()),
            SqlValue::Text(ws.mcp_access.as_str().to_string()),
            opt_sql_text(ws.standing_instructions.as_deref()),
            opt_sql_text(ws.wiki_entry_id.as_deref()),
            SqlValue::Text(tags_json),
            SqlValue::Integer(bool_i64(ws.pinned)),
            SqlValue::Integer(bool_i64(ws.archived)),
            opt_sql_text(ws.created_by_agent.as_deref()),
            SqlValue::Integer(ws.created_at),
            SqlValue::Integer(ws.updated_at),
            opt_sql_text(ws.target_location_id.as_deref()),
            opt_sql_text(ws.remote_root_path.as_deref()),
        ];
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT OR REPLACE INTO acp_workspaces (
                id, name, slug, kind, root_path, parent_workspace_id, git_branch,
                base_branch, mounts_json, default_harness_id, default_permission_mode,
                default_mcp_access, standing_instructions, wiki_entry_id, tags_json,
                pinned, archived, created_by_agent, created_at, updated_at,
                target_location_id, remote_root_path
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                       ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
            params,
        )
        .await
        .map_err(storage_err)?;
        Ok(())
    }

    pub async fn delete_workspace(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE acp_sessions SET workspace_id = NULL WHERE workspace_id = ?1",
            [id],
        )
        .await
        .map_err(storage_err)?;
        let n = conn
            .execute("DELETE FROM acp_workspaces WHERE id = ?1", [id])
            .await
            .map_err(storage_err)?;
        Ok(n > 0)
    }

    /// How many sessions each workspace has.
    pub async fn sessions_per_workspace(&self) -> Result<BTreeMap<String, usize>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT workspace_id, COUNT(*) FROM acp_sessions
                 WHERE workspace_id IS NOT NULL
                 GROUP BY workspace_id",
                (),
            )
            .await
            .map_err(storage_err)?;
        let mut out = BTreeMap::new();
        while let Some(row) = rows.next().await.map_err(storage_err)? {
            out.insert(col_text(&row, 0)?, col_i64(&row, 1)? as usize);
        }
        Ok(out)
    }

    pub async fn append_event(
        &self,
        session_id: &str,
        turn_id: Option<&str>,
        kind: &str,
        payload: &Value,
    ) -> Result<StoredSessionEvent> {
        self.append_event_with_images(session_id, turn_id, kind, payload, &[])
            .await
    }

    pub(crate) async fn append_event_with_images(
        &self,
        session_id: &str,
        turn_id: Option<&str>,
        kind: &str,
        payload: &Value,
        images: &[(i64, String, Vec<u8>)],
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
        if !images.is_empty() {
            conn.execute("BEGIN", ()).await.map_err(storage_err)?;
        }
        let result: Result<()> = async {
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
            for (index, mime, bytes) in images {
                conn.execute(
                    "INSERT INTO acp_prompt_images VALUES (?1, ?2, ?3, ?4, ?5)",
                    (
                        session_id,
                        next_seq,
                        *index,
                        mime.as_str(),
                        SqlValue::Blob(bytes.clone()),
                    ),
                )
                .await
                .map_err(storage_err)?;
            }
            Ok(())
        }
        .await;
        if images.is_empty() {
            result?;
        } else {
            finish_transaction(&conn, result).await?;
        }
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

    pub(crate) async fn prompt_image(
        &self,
        session_id: &str,
        seq: i64,
        index: i64,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT mime_type, data FROM acp_prompt_images
             WHERE session_id = ?1 AND event_seq = ?2 AND attachment_index = ?3",
                (session_id, seq, index),
            )
            .await
            .map_err(storage_err)?;
        let Some(row) = rows.next().await.map_err(storage_err)? else {
            return Ok(None);
        };
        let mime = col_text(&row, 0)?;
        match row.get_value(1).map_err(storage_err)? {
            SqlValue::Blob(bytes) => Ok(Some((mime, bytes))),
            _ => Err(AcpError::Storage("Invalid prompt image".into())),
        }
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

    pub(crate) async fn turn_prompt(
        &self,
        session_id: &str,
        turn_id: &str,
    ) -> Result<Option<Value>> {
        let conn = self.conn.lock().await;
        let mut rows = conn.query(
            "SELECT payload_json FROM acp_events WHERE session_id = ?1 AND turn_id = ?2 AND kind = 'user_prompt' LIMIT 1",
            (session_id, turn_id),
        ).await.map_err(storage_err)?;
        let Some(row) = rows.next().await.map_err(storage_err)? else {
            return Ok(None);
        };
        serde_json::from_str(&col_text(&row, 0)?)
            .map(Some)
            .map_err(storage_err)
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
        mcp_access: input.mcp_access,
        enabled: input.enabled,
    })
}

fn missing_harness(id: &str) -> AcpError {
    AcpError::NotFound(format!("harness `{id}` not found"))
}

fn stale_harness() -> AcpError {
    AcpError::Conflict("harness launch configuration changed; reload before editing".into())
}

async fn read_harness(conn: &Connection, id: &str) -> Result<Option<HarnessConfig>> {
    let mut rows = conn
        .query(
            "SELECT id, name, preset, command, args_json, env_json, env_remove_json,
                        default_cwd, auth_method, permission_mode, description, tags_json,
                        attach_mcp, enabled, created_at, updated_at, mcp_access,
                        launch_revision, previous_adapter_version, adapter_verification_json, previous_deployed_command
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
        mcp_access: col_opt_text(row, 16)?
            .map(|s| McpAccessMode::parse(&s))
            .unwrap_or_default(),
        enabled: col_i64(row, 13)? != 0,
        created_at: col_i64(row, 14)?,
        updated_at: col_i64(row, 15)?,
        launch_revision: col_i64(row, 17)?,
        previous_adapter_version: col_opt_text(row, 18)?,
        previous_deployed_command: col_opt_text(row, 20)?,
        adapter_verification: col_opt_text(row, 19)?
            .map(|json| serde_json::from_str(&json).map_err(storage_err))
            .transpose()?,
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
        selection_only: col_i64(row, 32)? != 0,
        selection_read_tools: col_i64(row, 33)? != 0,
        citation_verification: col_i64(row, 34)? != 0,
        harness_id: col_text(row, 1)?,
        harness_name: col_text(row, 2)?,
        title: col_text(row, 3)?,
        cwd: col_text(row, 4)?,
        additional_dirs,
        external_session_id: col_opt_text(row, 6)?,
        permission_mode: PermissionMode::parse(&col_text(row, 7)?),
        attach_mcp: col_i64(row, 8)? != 0,
        mcp_access: col_opt_text(row, 24)?
            .map(|s| McpAccessMode::parse(&s))
            .unwrap_or_default(),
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
        mcp_delivered: col_opt_text(row, 20)?.and_then(|s| serde_json::from_str(&s).ok()),
        mcp_resume_cursor: col_opt_text(row, 21)?,
        linked_skill_roots: col_opt_text(row, 22)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        standing_instructions: col_opt_text(row, 23)?,
        workspace_id: col_opt_text(row, 25)?,
        read_only_dirs: col_opt_text(row, 26)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        forked_from_session_id: col_opt_text(row, 27)?,
        forked_from_event_seq: col_opt_i64(row, 28)?,
        fork_kind: col_opt_text(row, 29)?.map(|s| SessionForkKind::parse(&s)),
        fork_context_pending: col_i64(row, 30)? != 0,
        handoff: col_opt_text(row, 31)?
            .map(|raw| serde_json::from_str(&raw))
            .transpose()
            .map_err(storage_err)?,
    })
}

fn decode_workspace(row: &turso::Row) -> Result<Workspace> {
    Ok(Workspace {
        id: col_text(row, 0)?,
        name: col_text(row, 1)?,
        slug: col_text(row, 2)?,
        kind: WorkspaceKind::parse(&col_text(row, 3)?),
        root_path: col_text(row, 4)?,
        parent_workspace_id: col_opt_text(row, 5)?,
        git_branch: col_opt_text(row, 6)?,
        base_branch: col_opt_text(row, 7)?,
        mounts: col_opt_text(row, 8)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        default_harness_id: col_opt_text(row, 9)?,
        permission_mode: PermissionMode::parse(&col_text(row, 10)?),
        mcp_access: McpAccessMode::parse(&col_text(row, 11)?),
        standing_instructions: col_opt_text(row, 12)?,
        wiki_entry_id: col_opt_text(row, 13)?,
        tags: col_opt_text(row, 14)?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        pinned: col_i64(row, 15)? != 0,
        archived: col_i64(row, 16)? != 0,
        created_by_agent: col_opt_text(row, 17)?,
        created_at: col_i64(row, 18)?,
        updated_at: col_i64(row, 19)?,
        target_location_id: col_opt_text(row, 20)?,
        remote_root_path: col_opt_text(row, 21)?,
    })
}

fn mcp_params(record: &HostMcpRecord) -> Vec<SqlValue> {
    let args_json = serde_json::to_string(&record.args).unwrap_or_else(|_| "[]".into());
    let env_json = serde_json::to_string(&record.env).unwrap_or_else(|_| "{}".into());
    let agents_off_json = serde_json::to_string(&record.agents_off).unwrap_or_else(|_| "[]".into());
    let workspaces_json = serde_json::to_string(&record.workspaces).unwrap_or_else(|_| "{}".into());
    vec![
        SqlValue::Text(record.id.clone()),
        SqlValue::Text(record.name.clone()),
        SqlValue::Text(record.transport.as_str().to_string()),
        opt_sql_text(record.command.as_deref()),
        SqlValue::Text(args_json),
        SqlValue::Text(env_json),
        opt_sql_text(record.url.as_deref()),
        opt_sql_text(record.credential_id.as_deref()),
        SqlValue::Integer(bool_i64(record.shared_process)),
        SqlValue::Integer(bool_i64(record.enabled)),
        SqlValue::Text(agents_off_json),
        SqlValue::Text(workspaces_json),
        SqlValue::Integer(record.updated_at),
        SqlValue::Integer(record.created_at),
    ]
}

fn decode_mcp_server(row: &turso::Row) -> Result<HostMcpRecord> {
    let args: Vec<String> = serde_json::from_str(&col_text(row, 4)?).unwrap_or_default();
    let env: BTreeMap<String, String> =
        serde_json::from_str(&col_text(row, 5)?).unwrap_or_default();
    let agents_off: Vec<String> = serde_json::from_str(&col_text(row, 10)?).unwrap_or_default();
    let workspaces: McpWorkspaces =
        serde_json::from_str(&col_text(row, 11)?).unwrap_or_else(|_| McpWorkspaces {
            later: false,
            on: Vec::new(),
            off: Vec::new(),
        });
    Ok(HostMcpRecord {
        id: col_text(row, 0)?,
        name: col_text(row, 1)?,
        transport: match col_text(row, 2)?.as_str() {
            "command" | "stdio" => McpTransport::Stdio,
            _ => McpTransport::Http,
        },
        command: col_opt_text(row, 3)?,
        args,
        env,
        url: col_opt_text(row, 6)?,
        credential_id: col_opt_text(row, 7)?,
        shared_process: col_i64(row, 8)? != 0,
        enabled: col_i64(row, 9)? != 0,
        agents_off,
        workspaces,
        created_at: col_i64(row, 12)?,
        updated_at: col_i64(row, 13)?,
    })
}

async fn finish_transaction(conn: &Connection, result: Result<()>) -> Result<()> {
    let result = match result {
        Ok(()) => conn
            .execute("COMMIT", ())
            .await
            .map(|_| ())
            .map_err(storage_err),
        Err(err) => Err(err),
    };
    if result.is_err() {
        let _ = conn.execute("ROLLBACK", ()).await;
    }
    result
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

fn col_opt_i64(row: &turso::Row, idx: usize) -> Result<Option<i64>> {
    match row.get_value(idx).map_err(storage_err)? {
        SqlValue::Null => Ok(None),
        SqlValue::Integer(n) => Ok(Some(n)),
        other => Err(AcpError::Storage(format!(
            "expected NULL/INTEGER at col {idx}, got {other:?}"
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
    async fn binary_deployment_switches_save_a_single_revision_checked_recovery_point() {
        let store = AcpStorage::open_in_memory().await.unwrap();
        let input: HarnessInput = serde_json::from_value(json!({
            "name": "Native fixture", "command": "/managed/v1/agent", "args": ["acp"]
        }))
        .unwrap();
        let initial = store.create_harness(&input).await.unwrap();
        let upgraded = store
            .switch_deployed_command(
                &initial.id,
                initial.launch_revision,
                "/managed/v2/agent",
                Some(&initial.command),
            )
            .await
            .unwrap();
        assert_eq!(
            upgraded.previous_deployed_command.as_deref(),
            Some("/managed/v1/agent")
        );
        assert_eq!(upgraded.args, ["acp"]);
        assert!(matches!(
            store
                .switch_deployed_command(
                    &initial.id,
                    initial.launch_revision,
                    &initial.command,
                    None
                )
                .await,
            Err(AcpError::Conflict(_))
        ));
        let restored = store
            .switch_deployed_command(
                &initial.id,
                upgraded.launch_revision,
                &initial.command,
                None,
            )
            .await
            .unwrap();
        assert_eq!(restored.command, initial.command);
        assert!(restored.previous_deployed_command.is_none());
    }

    #[tokio::test]
    async fn adapter_switches_are_revision_checked_and_restore_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("acp.db");
        let store = AcpStorage::open(&path).await.unwrap();
        let mut input: HarnessInput = serde_json::from_value(json!({
            "name": "Codex npm",
            "preset": "codex",
            "command": "npx",
            "args": ["-y", "@agentclientprotocol/codex-acp", "--extra"],
        }))
        .unwrap();
        let harness = store.create_harness(&input).await.unwrap();
        let id = &harness.id;
        assert_eq!(harness.adapter_version().unwrap().configured_version, None);
        assert!(store.apply_adapter_version(id, 0, "latest").await.is_err());
        let fixed = store.apply_adapter_version(id, 0, "2.1.0").await.unwrap();
        let fixed_state = fixed.adapter_version().unwrap();
        assert_eq!(fixed_state.previous_version, None);
        let (first, second) = tokio::join!(
            store.apply_adapter_version(id, fixed_state.revision, "2.2.0"),
            store.apply_adapter_version(id, fixed_state.revision, "2.3.0"),
        );
        assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
        let switched = first.or(second).unwrap();
        let state = switched.adapter_version().unwrap();
        assert_eq!(switched.args[2], "--extra");
        assert_eq!(state.previous_version.as_deref(), Some("2.1.0"));
        assert!(
            store
                .apply_adapter_version(id, state.revision, "2.4.0")
                .await
                .is_err()
        );
        assert!(matches!(
            store.update_harness(id, &input).await,
            Err(AcpError::Conflict(_))
        ));
        let failed = AdapterVerification::Failed {
            error: "initialize failed".into(),
        };
        assert!(
            !store
                .record_adapter_verification(id, fixed_state.revision, &failed)
                .await
                .unwrap()
        );
        assert!(
            store
                .record_adapter_verification(id, state.revision, &failed)
                .await
                .unwrap()
        );
        drop(store);

        let store = AcpStorage::open(&path).await.unwrap();
        let current = store.get_harness(id).await.unwrap().unwrap();
        assert_eq!(
            current.adapter_version().unwrap().verification,
            Some(failed)
        );
        let restored = store
            .restore_adapter_version(id, state.revision)
            .await
            .unwrap();
        let restored = restored.adapter_version().unwrap();
        assert_eq!(restored.configured_version.as_deref(), Some("2.1.0"));
        assert_eq!(restored.previous_version, None);
        assert_eq!(restored.verification, None);
        assert!(
            store
                .restore_adapter_version(id, restored.revision)
                .await
                .is_err()
        );

        input.command = "codex-acp".into();
        input.args.clear();
        let native = store
            .update_harness_at_revision(id, &input, Some(restored.revision))
            .await
            .unwrap();
        assert!(native.adapter_version().is_none());
    }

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
                mcp_access: McpAccessMode::Curate,
                enabled: true,
            })
            .await
            .unwrap();
        assert_eq!(created.auth_method.as_deref(), Some("oauth-personal"));
        assert_eq!(created.mcp_access, McpAccessMode::Curate);
        assert_eq!(store.list_harnesses().await.unwrap().len(), 1);

        let now = now_ms();
        let sess = StoredSessionRow {
            selection_only: false,
            selection_read_tools: false,
            citation_verification: false,
            id: "sess-1".into(),
            harness_id: created.id.clone(),
            harness_name: created.name.clone(),
            title: "Exploratory analysis".into(),
            cwd: "/tmp".into(),
            additional_dirs: vec!["/var/tmp".into()],
            workspace_id: None,
            read_only_dirs: vec![],
            external_session_id: Some("ext-42".into()),
            permission_mode: PermissionMode::Ask,
            attach_mcp: true,
            mcp_access: McpAccessMode::Curate,
            status: SessionStatus::Running,
            agent_info: None,
            capabilities: None,
            config_options: vec![],
            modes: None,
            models: None,
            last_error: None,
            created_by_agent: Some("/root/researcher".into()),
            wiki_entry_id: Some("entry-123".into()),
            mcp_delivered: Some(json!({"names": ["linear"], "epoch": 3})),
            mcp_resume_cursor: Some("{\"v\":1}".into()),
            linked_skill_roots: vec!["/skills/project-a".into()],
            standing_instructions: None,
            forked_from_session_id: None,
            forked_from_event_seq: None,
            fork_kind: None,
            fork_context_pending: false,
            handoff: None,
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
        assert_eq!(loaded.linked_skill_roots, vec!["/skills/project-a"]);
        assert_eq!(loaded.mcp_delivered.unwrap()["epoch"], 3);
        assert_eq!(loaded.mcp_resume_cursor.as_deref(), Some("{\"v\":1}"));
        store
            .update_session_mcp("sess-1", None, Some::<&str>("{\"v\":1,\"mcp\":[]}"))
            .await
            .unwrap();
        let loaded = store.get_session("sess-1").await.unwrap().unwrap();
        assert!(loaded.mcp_delivered.is_none());
        assert_eq!(
            loaded.mcp_resume_cursor.as_deref(),
            Some("{\"v\":1,\"mcp\":[]}")
        );

        // The host's MCP server list, the file-sync consent, and the epoch.
        let record = HostMcpRecord {
            id: "abcd1234".into(),
            name: "linear".into(),
            transport: McpTransport::Http,
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            url: Some("https://mcp.linear.app/mcp".into()),
            credential_id: Some("cred-0001".into()),
            shared_process: false,
            enabled: true,
            agents_off: vec!["kimi".into()],
            workspaces: McpWorkspaces {
                later: true,
                on: vec![],
                off: vec!["folder:x".into()],
            },
            created_at: now,
            updated_at: now,
        };
        store.insert_mcp_server(&record).await.unwrap();
        let mut changed = record.clone();
        changed.shared_process = true;
        store.update_mcp_server(&changed).await.unwrap();
        let listed = store.list_mcp_servers().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].definition().credential_id(), Some("cred-0001"));
        assert!(listed[0].shared_process);
        assert_eq!(listed[0].agents_off, vec!["kimi"]);
        assert!(!listed[0].workspaces.is_on_in(Some("folder:x")));
        assert_eq!(store.read_counter("mcp_epoch").await.unwrap(), 0);
        assert_eq!(store.bump_counter("mcp_epoch").await.unwrap(), 1);
        assert_eq!(store.bump_counter("mcp_epoch").await.unwrap(), 2);
        assert!(store.delete_mcp_server("abcd1234").await.unwrap());
        assert!(store.list_mcp_servers().await.unwrap().is_empty());
        store.set_file_sync_consent("grok", true).await.unwrap();
        assert_eq!(
            store.file_sync_consent().await.unwrap(),
            BTreeMap::from([("grok".to_string(), true)])
        );

        store.delete_session("sess-1").await.unwrap();
        assert!(store.get_session("sess-1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn usage_preferences_and_snapshots_round_trip() {
        let store = AcpStorage::open_in_memory().await.unwrap();
        assert!(store.load_usage_preferences().await.unwrap().is_none());
        let mut prefs = AccountUsagePreferences {
            gemini_cli_oauth_enabled: true,
            poll_interval_secs: 999_999,
            pinned_providers: vec![UsageProviderId::Claude],
            ..AccountUsagePreferences::default()
        };
        store.save_usage_preferences(&prefs).await.unwrap();
        let loaded = store.load_usage_preferences().await.unwrap().unwrap();
        assert!(loaded.gemini_cli_oauth_enabled);
        assert_eq!(loaded.poll_interval_secs, 3600, "clamped on load");
        prefs.poll_interval_secs = 60;
        store.save_usage_preferences(&prefs).await.unwrap();
        assert_eq!(
            store
                .load_usage_preferences()
                .await
                .unwrap()
                .unwrap()
                .poll_interval_secs,
            60
        );

        let mut snapshot = ProviderUsageSnapshot::empty(UsageProviderId::Codex, 5);
        snapshot.plan_type = Some("pro".into());
        store.save_usage_snapshot(&snapshot).await.unwrap();
        snapshot.updated_at = 9;
        store.save_usage_snapshot(&snapshot).await.unwrap();
        let cache = store.load_usage_cache().await.unwrap();
        assert_eq!(cache.len(), 1);
        assert_eq!(cache[&UsageProviderId::Codex].updated_at, 9);
    }
}
