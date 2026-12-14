//! High-level ACP Harness & Session Manager.
//!
//! Completely independent from internal LLM model providers and internal agent
//! actors: owns its own Turso persistence (`acp.db`), supports all 36 Orca
//! built-in presets + the official ACP Registry, manages external ACP child
//! processes, handles `authenticate` & per-harness permission-mode wire sync,
//! attaches Autonomics's local Streamable HTTP `/mcp` server when supported,
//! and broadcasts typed [`AcpGatewayEvent`] updates for SSE fan-out.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::client::{
    AcpProcess, AcpProcessChannels, InboundNotification, InboundRequest, probe_harness,
};
use crate::error::{AcpError, Result};
use crate::presets::{
    builtin_presets, default_auth_method_for, expand_tilde, preset_to_harness_input,
};
use crate::protocol::{
    ParsedSessionUpdate, PermissionWireWrite, build_http_mcp_server, build_initialize_params,
    evaluate_auto_permission, format_permission_result, is_auth_required_error,
    parse_config_options, parse_initialize_result, parse_permission_request, parse_session_setup,
    parse_session_update, resolve_permission_wire_write,
};
use crate::registry::AcpRegistryClient;
use crate::storage::{AcpStorage, StoredSessionRow, validate_harness_input};
use crate::types::{
    AcpGatewayEvent, AgentCapabilitiesView, AgentInfo, AvailableCommand, ConfigOption,
    CreateSessionRequest, DiscoverHarnessesResult, HarnessConfig, HarnessInput, HarnessPreset,
    PendingPermission, PermissionDecision, PermissionMode, PlanEntry, PresetAvailability,
    ProbeResult, RegistryAgentEntry, SessionDetail, SessionModelsState, SessionModesState,
    SessionStatus, SessionSummary, ToolCallDigest, TurnOutcome, TurnProgress, UpdateSessionRequest,
    UsageInfo,
};

const EVENT_CHANNEL_CAPACITY: usize = 1024;
const INIT_TIMEOUT: Duration = Duration::from_secs(30);
const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(8);

/// Configuration allowing ACP sessions to attach Autonomics's local Streamable
/// HTTP MCP server automatically.
#[derive(Clone)]
pub struct McpEndpointConfig {
    /// Bound gateway socket address (`host:port`), populated once the HTTP
    /// server binds.
    pub addr: Arc<ArcSwapOption<String>>,
    /// Bearer token accepted by `/mcp`. Never sent to browsers; injected
    /// strictly server-side into local ACP harness subprocesses.
    pub bearer_token: String,
}

impl McpEndpointConfig {
    fn resolve_http_server(&self) -> Option<Value> {
        let addr = self.addr.load_full()?;
        let normalized = normalize_loopback_addr(&addr);
        let url = format!("http://{normalized}/mcp");
        Some(build_http_mcp_server(&url, &self.bearer_token))
    }
}

fn normalize_loopback_addr(addr: &str) -> String {
    if let Some(port) = addr.strip_prefix("0.0.0.0:") {
        format!("127.0.0.1:{port}")
    } else if let Some(port) = addr.strip_prefix("[::]:") {
        format!("127.0.0.1:{port}")
    } else if let Some(port) = addr.strip_prefix(":::") {
        format!("127.0.0.1:{port}")
    } else {
        addr.to_string()
    }
}

enum PumpCommand {
    SetSuppressReplay(bool),
    FlushTurn {
        turn_id: String,
        ack: oneshot::Sender<()>,
    },
}

struct PendingPermissionEntry {
    info: PendingPermission,
    tx: oneshot::Sender<PermissionDecision>,
}

/// Caller-owned handle returned by [`AcpManager::send_prompt_tracked`].
///
/// Unlike [`AcpManager::subscribe`] (a lossy broadcast channel intended for UI
/// fan-out), `outcome` is a dedicated oneshot guaranteed to deliver the
/// terminal [`TurnOutcome`] once the turn finishes.
pub struct TrackedTurn {
    pub session_id: String,
    pub turn_id: String,
    pub progress: mpsc::UnboundedReceiver<TurnProgress>,
    pub outcome: oneshot::Receiver<TurnOutcome>,
}

struct ActiveTurn {
    turn_id: String,
    cancel: CancellationToken,
    progress_tx: Option<mpsc::UnboundedSender<TurnProgress>>,
    outcome_tx: Option<oneshot::Sender<TurnOutcome>>,
    assistant_segments: Vec<String>,
    tool_call_order: Vec<String>,
}

struct LiveSessionState {
    status: SessionStatus,
    permission_mode: PermissionMode,
    cwd: String,
    additional_dirs: Vec<String>,
    config_options: Vec<ConfigOption>,
    modes: Option<SessionModesState>,
    models: Option<SessionModelsState>,
    available_commands: Vec<AvailableCommand>,
    plan: Vec<PlanEntry>,
    usage: Option<UsageInfo>,
    pending_permissions: HashMap<String, PendingPermissionEntry>,
    active_turn: Option<ActiveTurn>,
    last_error: Option<String>,
    assistant_buf: String,
    thought_buf: String,
    tool_calls: HashMap<String, Value>,
}

struct LiveSession {
    session_id: String,
    harness_preset: Option<String>,
    external_session_id: String,
    process: Arc<AcpProcess>,
    mcp_attached: bool,
    agent_info: Option<AgentInfo>,
    capabilities: AgentCapabilitiesView,
    state: Mutex<LiveSessionState>,
    pump_cmd_tx: mpsc::UnboundedSender<PumpCommand>,
}

/// Top-level coordinator for independent ACP harnesses and sessions.
pub struct AcpManager {
    storage: Arc<AcpStorage>,
    registry: AcpRegistryClient,
    default_cwd: PathBuf,
    mcp: Option<McpEndpointConfig>,
    live: RwLock<HashMap<String, Arc<LiveSession>>>,
    starting: Mutex<HashSet<String>>,
    events: broadcast::Sender<AcpGatewayEvent>,
}

impl AcpManager {
    /// Create a new manager backed by `storage`. Resets any sessions left in
    /// transient statuses from an earlier daemon run to `stopped`.
    pub async fn new(
        storage: AcpStorage,
        default_cwd: PathBuf,
        mcp: Option<McpEndpointConfig>,
    ) -> Result<Arc<Self>> {
        storage.reset_transient_statuses().await?;
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Ok(Arc::new(Self {
            storage: Arc::new(storage),
            registry: AcpRegistryClient::default(),
            default_cwd,
            mcp,
            live: RwLock::new(HashMap::new()),
            starting: Mutex::new(HashSet::new()),
            events,
        }))
    }

    /// Default working directory configured for new ACP sessions.
    pub fn default_cwd(&self) -> &Path {
        &self.default_cwd
    }

    /// Subscribe to real-time [`AcpGatewayEvent`] updates.
    pub fn subscribe(&self) -> broadcast::Receiver<AcpGatewayEvent> {
        self.events.subscribe()
    }

    fn emit(&self, event: AcpGatewayEvent) {
        let _ = self.events.send(event);
    }

    // ── Presets, Registry & Auto-Discovery ───────────────────────────

    pub fn list_presets(&self) -> Vec<HarnessPreset> {
        builtin_presets()
    }

    /// Fetch the official ACP Registry catalog (cached 1h, offline fallback).
    pub async fn list_registry(&self, force_refresh: bool) -> Result<Vec<RegistryAgentEntry>> {
        self.registry.list(force_refresh).await
    }

    /// Scan all built-in Orca presets on this host and import any locally
    /// installed harnesses (including adapter presets whose host CLI + `npx`
    /// fallback are both present, such as `codex` via `@agentclientprotocol/codex-acp`)
    /// that are not yet registered in `acp_harnesses`.
    pub async fn discover_and_import_harnesses(&self) -> Result<DiscoverHarnessesResult> {
        let presets = builtin_presets();
        let existing = self.storage.list_harnesses().await?;
        let existing_presets: HashSet<String> =
            existing.iter().filter_map(|h| h.preset.clone()).collect();
        let existing_names: HashSet<String> =
            existing.iter().map(|h| h.name.to_lowercase()).collect();

        let scanned = presets.len();
        let mut added = Vec::new();
        let mut skipped_existing = Vec::new();

        for preset in presets {
            let ready = match preset.availability {
                PresetAvailability::Native => Some(false),
                PresetAvailability::Fallback if preset.host_cli_detected => Some(true),
                _ => None,
            };
            let Some(use_fallback) = ready else {
                continue;
            };
            if existing_presets.contains(&preset.id)
                || existing_names.contains(&preset.name.to_lowercase())
            {
                skipped_existing.push(preset.id);
                continue;
            }
            let input = preset_to_harness_input(&preset, use_fallback);
            match self.storage.create_harness(&input).await {
                Ok(created) => added.push(created),
                Err(AcpError::Conflict(_)) => skipped_existing.push(preset.id),
                Err(err) => return Err(err),
            }
        }

        if !added.is_empty() {
            self.emit(AcpGatewayEvent::HarnessesChanged);
        }
        Ok(DiscoverHarnessesResult {
            added,
            skipped_existing,
            scanned,
        })
    }

    // ── Harnesses CRUD & Probe ───────────────────────────────────────

    pub async fn list_harnesses(&self) -> Result<Vec<HarnessConfig>> {
        self.storage.list_harnesses().await
    }

    pub async fn get_harness(&self, id: &str) -> Result<HarnessConfig> {
        self.storage
            .get_harness(id)
            .await?
            .ok_or_else(|| AcpError::NotFound(format!("harness `{id}` not found")))
    }

    /// Resolve a configured harness by exact ID, case-insensitive display name,
    /// or unique preset slug.
    pub async fn find_harness(&self, id_or_name: &str) -> Result<HarnessConfig> {
        let needle = id_or_name.trim();
        if needle.is_empty() {
            return Err(AcpError::InvalidConfig(
                "harness identifier must not be empty".into(),
            ));
        }
        let all = self.storage.list_harnesses().await?;
        if let Some(exact) = all.iter().find(|h| h.id == needle) {
            return Ok(exact.clone());
        }
        if let Some(by_name) = all.iter().find(|h| h.name.eq_ignore_ascii_case(needle)) {
            return Ok(by_name.clone());
        }
        let preset_matches: Vec<&HarnessConfig> = all
            .iter()
            .filter(|h| {
                h.preset
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(needle))
            })
            .collect();
        if preset_matches.len() == 1 {
            return Ok(preset_matches[0].clone());
        }
        let enabled_preset_matches: Vec<&HarnessConfig> =
            preset_matches.into_iter().filter(|h| h.enabled).collect();
        if enabled_preset_matches.len() == 1 {
            return Ok(enabled_preset_matches[0].clone());
        }
        Err(AcpError::NotFound(format!(
            "harness `{needle}` not found (use exact id, name, or unique preset)"
        )))
    }

    pub async fn create_harness(&self, input: &HarnessInput) -> Result<HarnessConfig> {
        let created = self.storage.create_harness(input).await?;
        self.emit(AcpGatewayEvent::HarnessesChanged);
        Ok(created)
    }

    pub async fn update_harness(&self, id: &str, input: &HarnessInput) -> Result<HarnessConfig> {
        let updated = self.storage.update_harness(id, input).await?;
        self.emit(AcpGatewayEvent::HarnessesChanged);
        Ok(updated)
    }

    pub async fn delete_harness(&self, id: &str) -> Result<()> {
        self.storage.delete_harness(id).await?;
        self.emit(AcpGatewayEvent::HarnessesChanged);
        Ok(())
    }

    pub async fn probe_harness_id(&self, id: &str) -> Result<ProbeResult> {
        let harness = self.get_harness(id).await?;
        let input = harness_to_input(&harness);
        Ok(probe_harness(&input).await)
    }

    pub async fn probe_harness_draft(&self, input: &HarnessInput) -> Result<ProbeResult> {
        let validated = validate_harness_input(input)?;
        Ok(probe_harness(&validated).await)
    }

    // ── Sessions CRUD ────────────────────────────────────────────────

    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let rows = self.storage.list_sessions().await?;
        let live_map = self.live.read().await;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let live_sess = live_map.get(&row.id).cloned();
            out.push(self.build_summary(row, live_sess.as_deref()).await);
        }
        Ok(out)
    }

    pub async fn create_session(&self, req: CreateSessionRequest) -> Result<SessionDetail> {
        let harness = self.get_harness(&req.harness_id).await?;
        if !harness.enabled {
            return Err(AcpError::InvalidConfig(format!(
                "harness `{}` is disabled",
                harness.name
            )));
        }
        let cwd = resolve_session_cwd(
            req.cwd.as_deref(),
            harness.default_cwd.as_deref(),
            &self.default_cwd,
        )?;
        let additional_dirs = resolve_additional_dirs(&req.additional_dirs)?;
        let now = now_ms();
        let id = uuid::Uuid::new_v4().to_string();
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| default_session_title(&harness.name, &cwd));

        let row = StoredSessionRow {
            id: id.clone(),
            harness_id: harness.id.clone(),
            harness_name: harness.name.clone(),
            title,
            cwd,
            additional_dirs,
            external_session_id: None,
            permission_mode: req.permission_mode.unwrap_or(harness.permission_mode),
            attach_mcp: req.attach_mcp.unwrap_or(harness.attach_mcp),
            status: SessionStatus::Stopped,
            agent_info: None,
            capabilities: None,
            config_options: vec![],
            modes: None,
            models: None,
            last_error: None,
            created_by_agent: req
                .created_by_agent
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            wiki_entry_id: req
                .wiki_entry_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            created_at: now,
            updated_at: now,
        };
        self.storage.insert_session(&row).await?;
        let summary = self.build_summary(row, None).await;
        self.emit(AcpGatewayEvent::SessionCreated {
            session: summary.clone(),
        });
        self.get_session(&id).await
    }

    pub async fn get_session(&self, id: &str) -> Result<SessionDetail> {
        let row = self
            .storage
            .get_session(id)
            .await?
            .ok_or_else(|| AcpError::NotFound(format!("session `{id}` not found")))?;
        let events = self.storage.list_events(id).await?;
        let live_sess = self.live.read().await.get(id).cloned();
        let summary = self.build_summary(row.clone(), live_sess.as_deref()).await;

        if let Some(live) = live_sess {
            let st = live.state.lock().await;
            let pending_permissions = st
                .pending_permissions
                .values()
                .map(|entry| entry.info.clone())
                .collect();
            Ok(SessionDetail {
                summary,
                agent_info: live.agent_info.clone().or(row.agent_info),
                capabilities: Some(live.capabilities.clone()),
                config_options: st.config_options.clone(),
                modes: st.modes.clone(),
                models: st.models.clone(),
                available_commands: st.available_commands.clone(),
                plan: st.plan.clone(),
                usage: st.usage.clone(),
                pending_permissions,
                stderr: live.process.rpc.stderr_snapshot(),
                events,
            })
        } else {
            Ok(SessionDetail {
                summary,
                agent_info: row.agent_info,
                capabilities: row.capabilities,
                config_options: row.config_options,
                modes: row.modes,
                models: row.models,
                available_commands: vec![],
                plan: vec![],
                usage: None,
                pending_permissions: vec![],
                stderr: vec![],
                events,
            })
        }
    }

    pub async fn update_session(
        &self,
        id: &str,
        req: UpdateSessionRequest,
    ) -> Result<SessionSummary> {
        let updated = self
            .storage
            .update_session_metadata(
                id,
                req.title.as_deref(),
                req.permission_mode,
                req.attach_mcp,
            )
            .await?;
        let live_sess = self.live.read().await.get(id).cloned();
        if let Some(live) = &live_sess
            && let Some(mode) = req.permission_mode
        {
            live.state.lock().await.permission_mode = mode;
            self.sync_permission_wire_mode(live, mode).await;
        }
        let summary = self.build_summary(updated, live_sess.as_deref()).await;
        self.emit(AcpGatewayEvent::SessionUpdated {
            session: summary.clone(),
        });
        Ok(summary)
    }

    pub async fn delete_session(&self, id: &str) -> Result<()> {
        let _ = self.stop_session_internal(id, false).await;
        self.storage.delete_session(id).await?;
        self.emit(AcpGatewayEvent::SessionDeleted {
            session_id: id.to_string(),
        });
        Ok(())
    }

    // ── Live Session Control ─────────────────────────────────────────

    pub async fn send_prompt(self: &Arc<Self>, session_id: &str, text: String) -> Result<String> {
        self.send_prompt_internal(session_id, text, None, None)
            .await
    }

    /// Start an ACP turn and return a reliable [`TrackedTurn`] carrying
    /// structured progress updates and a guaranteed terminal [`TurnOutcome`].
    pub async fn send_prompt_tracked(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
    ) -> Result<TrackedTurn> {
        let (progress_tx, progress) = mpsc::unbounded_channel();
        let (outcome_tx, outcome) = oneshot::channel();
        let turn_id = self
            .send_prompt_internal(session_id, text, Some(progress_tx), Some(outcome_tx))
            .await?;
        Ok(TrackedTurn {
            session_id: session_id.to_string(),
            turn_id,
            progress,
            outcome,
        })
    }

    async fn send_prompt_internal(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
        progress_tx: Option<mpsc::UnboundedSender<TurnProgress>>,
        outcome_tx: Option<oneshot::Sender<TurnOutcome>>,
    ) -> Result<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(AcpError::InvalidConfig(
                "prompt text must not be empty".into(),
            ));
        }

        let live = self.ensure_live_session(session_id).await?;
        let turn_id = uuid::Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();

        {
            let mut st = live.state.lock().await;
            if st.active_turn.is_some() {
                return Err(AcpError::Busy(
                    "another turn is already active in this ACP session".into(),
                ));
            }
            st.active_turn = Some(ActiveTurn {
                turn_id: turn_id.clone(),
                cancel: cancel.clone(),
                progress_tx,
                outcome_tx,
                assistant_segments: Vec::new(),
                tool_call_order: Vec::new(),
            });
            st.status = SessionStatus::Running;
            st.last_error = None;
            st.assistant_buf.clear();
            st.thought_buf.clear();
            st.tool_calls.clear();
        }
        let _ = self
            .storage
            .update_session_status(session_id, SessionStatus::Running, None)
            .await;

        let prompt_event = self
            .storage
            .append_event(
                session_id,
                Some(&turn_id),
                "user_prompt",
                &json!({ "text": text }),
            )
            .await?;
        self.emit(AcpGatewayEvent::SessionEvent {
            session_id: session_id.to_string(),
            event: prompt_event,
        });
        self.emit_session_summary(session_id).await;

        let manager = Arc::clone(self);
        let sid = session_id.to_string();
        let tid = turn_id.clone();
        tokio::spawn(async move {
            manager.execute_turn(sid, tid, text, live, cancel).await;
        });

        Ok(turn_id)
    }

    async fn execute_turn(
        self: Arc<Self>,
        session_id: String,
        turn_id: String,
        text: String,
        live: Arc<LiveSession>,
        cancel: CancellationToken,
    ) {
        let params = json!({
            "sessionId": live.external_session_id,
            "prompt": [{ "type": "text", "text": text }],
        });
        let call_fut = live.process.rpc.call("session/prompt", params, None);
        tokio::pin!(call_fut);

        let rpc_result = tokio::select! {
            res = &mut call_fut => res,
            _ = cancel.cancelled() => {
                self.cancel_pending_permissions(&live).await;
                let _ = live.process.rpc.notify(
                    "session/cancel",
                    json!({ "sessionId": live.external_session_id }),
                );
                match tokio::time::timeout(CANCEL_TIMEOUT, &mut call_fut).await {
                    Ok(res) => res,
                    Err(_) => Err(AcpError::Cancelled),
                }
            }
        };

        let (ack_tx, ack_rx) = oneshot::channel();
        if live
            .pump_cmd_tx
            .send(PumpCommand::FlushTurn {
                turn_id: turn_id.clone(),
                ack: ack_tx,
            })
            .is_ok()
        {
            let _ = tokio::time::timeout(Duration::from_secs(3), ack_rx).await;
        }
        self.cancel_pending_permissions(&live).await;

        let (stop_reason, error_msg, next_status, drop_live) = match rpc_result {
            Ok(val) => {
                let reason = val
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn")
                    .to_string();
                (reason, None, SessionStatus::Idle, false)
            }
            Err(AcpError::Cancelled) => ("cancelled".to_string(), None, SessionStatus::Idle, false),
            Err(err) => {
                if cancel.is_cancelled() {
                    ("cancelled".to_string(), None, SessionStatus::Idle, false)
                } else {
                    let drop = matches!(err, AcpError::Process(_));
                    let msg = err.to_string();
                    ("error".to_string(), Some(msg), SessionStatus::Error, drop)
                }
            }
        };

        let (outcome_tx, outcome) = {
            let mut st = live.state.lock().await;
            let active = st.active_turn.take();
            st.status = next_status;
            st.last_error = error_msg.clone();

            let (outcome_tx, assistant_text, tool_call_order) = match active {
                Some(turn) => (
                    turn.outcome_tx,
                    turn.assistant_segments.join("\n\n"),
                    turn.tool_call_order,
                ),
                None => (None, String::new(), Vec::new()),
            };
            let mut tool_calls = Vec::with_capacity(st.tool_calls.len());
            let mut seen_ids = HashSet::new();
            let mut touched_paths = Vec::new();
            for id in tool_call_order {
                if let Some(raw) = st.tool_calls.get(&id) {
                    seen_ids.insert(id);
                    let digest = extract_tool_call_digest(raw);
                    for path in &digest.locations {
                        if !touched_paths.contains(path) {
                            touched_paths.push(path.clone());
                        }
                    }
                    tool_calls.push(digest);
                }
            }
            for (id, raw) in &st.tool_calls {
                if seen_ids.contains(id) {
                    continue;
                }
                let digest = extract_tool_call_digest(raw);
                for path in &digest.locations {
                    if !touched_paths.contains(path) {
                        touched_paths.push(path.clone());
                    }
                }
                tool_calls.push(digest);
            }
            let outcome = TurnOutcome {
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                stop_reason: stop_reason.clone(),
                assistant_text,
                tool_calls,
                plan: st.plan.clone(),
                usage: st.usage.clone(),
                touched_paths,
                error: error_msg.clone(),
            };
            (outcome_tx, outcome)
        };
        if drop_live {
            self.live.write().await.remove(&session_id);
        }
        let _ = self
            .storage
            .update_session_status(&session_id, next_status, error_msg.as_deref())
            .await;

        if let Some(err_text) = &error_msg {
            if let Ok(ev) = self
                .storage
                .append_event(
                    &session_id,
                    Some(&turn_id),
                    "error",
                    &json!({ "message": err_text }),
                )
                .await
            {
                self.emit(AcpGatewayEvent::SessionEvent {
                    session_id: session_id.clone(),
                    event: ev,
                });
            }
        } else if let Ok(ev) = self
            .storage
            .append_event(
                &session_id,
                Some(&turn_id),
                "turn_end",
                &json!({ "stop_reason": stop_reason }),
            )
            .await
        {
            self.emit(AcpGatewayEvent::SessionEvent {
                session_id: session_id.clone(),
                event: ev,
            });
        }

        if let Some(tx) = outcome_tx {
            let _ = tx.send(outcome);
        }

        self.emit(AcpGatewayEvent::TurnFinished {
            session_id: session_id.clone(),
            turn_id,
            stop_reason,
            error: error_msg,
        });
        self.emit_session_summary(&session_id).await;
    }

    pub async fn cancel_turn(&self, session_id: &str) -> Result<()> {
        let Some(live) = self.live.read().await.get(session_id).cloned() else {
            return Ok(());
        };
        let cancel = {
            let st = live.state.lock().await;
            st.active_turn.as_ref().map(|t| t.cancel.clone())
        };
        if let Some(token) = cancel {
            token.cancel();
        }
        self.cancel_pending_permissions(&live).await;
        Ok(())
    }

    pub async fn stop_session(&self, session_id: &str) -> Result<SessionSummary> {
        self.stop_session_internal(session_id, true).await?;
        let row = self
            .storage
            .get_session(session_id)
            .await?
            .ok_or_else(|| AcpError::NotFound(format!("session `{session_id}` not found")))?;
        Ok(self.build_summary(row, None).await)
    }

    async fn stop_session_internal(&self, session_id: &str, emit_update: bool) -> Result<()> {
        let removed = self.live.write().await.remove(session_id);
        if let Some(live) = removed {
            let cancel = {
                let st = live.state.lock().await;
                st.active_turn.as_ref().map(|t| t.cancel.clone())
            };
            if let Some(token) = cancel {
                token.cancel();
            }
            self.cancel_pending_permissions(&live).await;
            live.process
                .shutdown(
                    Some(&live.external_session_id),
                    live.capabilities.close_session,
                )
                .await;
        }
        let _ = self
            .storage
            .update_session_status(session_id, SessionStatus::Stopped, None)
            .await;
        if emit_update {
            self.emit_session_summary(session_id).await;
        }
        Ok(())
    }

    pub async fn respond_permission(
        &self,
        session_id: &str,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<()> {
        let live = self
            .live
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| AcpError::NotFound(format!("session `{session_id}` is not running")))?;
        let entry = {
            let mut st = live.state.lock().await;
            st.pending_permissions.remove(request_id)
        };
        let entry = entry.ok_or_else(|| {
            AcpError::NotFound(format!(
                "permission request `{request_id}` not found or already resolved"
            ))
        })?;
        let _ = entry.tx.send(decision);
        Ok(())
    }

    pub async fn set_config_option(
        &self,
        session_id: &str,
        config_id: String,
        value: String,
    ) -> Result<Vec<ConfigOption>> {
        let live = self
            .live
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                AcpError::Conflict(
                    "start the ACP session first before changing config options".into(),
                )
            })?;
        self.apply_config_option(&live, config_id, value).await
    }

    async fn apply_config_option(
        &self,
        live: &Arc<LiveSession>,
        config_id: String,
        value: String,
    ) -> Result<Vec<ConfigOption>> {
        let result = live
            .process
            .rpc
            .call(
                "session/set_config_option",
                json!({
                    "sessionId": live.external_session_id,
                    "configId": config_id,
                    "value": value,
                }),
                Some(CONTROL_TIMEOUT),
            )
            .await?;

        let updated = if let Some(opts) = result
            .get("configOptions")
            .or_else(|| result.get("config_options"))
        {
            parse_config_options(opts)
        } else {
            let mut st = live.state.lock().await;
            for opt in &mut st.config_options {
                if opt.id == config_id {
                    opt.current_value = value.clone();
                }
            }
            st.config_options.clone()
        };
        let (modes, models) = {
            let mut st = live.state.lock().await;
            st.config_options = updated.clone();
            (st.modes.clone(), st.models.clone())
        };
        self.storage
            .update_session_options(&live.session_id, &updated, modes.as_ref(), models.as_ref())
            .await?;
        self.emit(AcpGatewayEvent::ConfigOptionsUpdated {
            session_id: live.session_id.clone(),
            config_options: updated.clone(),
        });
        Ok(updated)
    }

    pub async fn set_mode(&self, session_id: &str, mode_id: String) -> Result<SessionModesState> {
        let live = self
            .live
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                AcpError::Conflict("start the ACP session first before switching modes".into())
            })?;
        self.apply_mode(&live, mode_id).await
    }

    async fn apply_mode(
        &self,
        live: &Arc<LiveSession>,
        mode_id: String,
    ) -> Result<SessionModesState> {
        live.process
            .rpc
            .call(
                "session/set_mode",
                json!({
                    "sessionId": live.external_session_id,
                    "modeId": mode_id,
                }),
                Some(CONTROL_TIMEOUT),
            )
            .await?;

        let (config_options, modes, models) = {
            let mut st = live.state.lock().await;
            if let Some(modes) = &mut st.modes {
                modes.current_mode_id = mode_id.clone();
            } else {
                st.modes = Some(SessionModesState {
                    current_mode_id: mode_id.clone(),
                    available_modes: vec![],
                });
            }
            (
                st.config_options.clone(),
                st.modes.clone().unwrap(),
                st.models.clone(),
            )
        };
        self.storage
            .update_session_options(
                &live.session_id,
                &config_options,
                Some(&modes),
                models.as_ref(),
            )
            .await?;
        self.emit(AcpGatewayEvent::ModeUpdated {
            session_id: live.session_id.clone(),
            current_mode_id: mode_id,
            modes: Some(modes.clone()),
        });
        Ok(modes)
    }

    /// Dynamically switch legacy ACP session model (`session/set_model`).
    pub async fn set_model(
        &self,
        session_id: &str,
        model_id: String,
    ) -> Result<SessionModelsState> {
        let live = self
            .live
            .read()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| {
                AcpError::Conflict("start the ACP session first before switching models".into())
            })?;
        live.process
            .rpc
            .call(
                "session/set_model",
                json!({
                    "sessionId": live.external_session_id,
                    "modelId": model_id,
                }),
                Some(CONTROL_TIMEOUT),
            )
            .await?;

        let (config_options, modes, models) = {
            let mut st = live.state.lock().await;
            if let Some(models) = &mut st.models {
                models.current_model_id = model_id.clone();
            } else {
                st.models = Some(SessionModelsState {
                    current_model_id: model_id.clone(),
                    available_models: vec![],
                });
            }
            (
                st.config_options.clone(),
                st.modes.clone(),
                st.models.clone().unwrap(),
            )
        };
        self.storage
            .update_session_options(session_id, &config_options, modes.as_ref(), Some(&models))
            .await?;
        self.emit(AcpGatewayEvent::ModelsUpdated {
            session_id: session_id.to_string(),
            models: models.clone(),
        });
        Ok(models)
    }

    /// Best-effort sync of a harness's wire-level permission selector
    /// (Copilot `allow_all`, Droid, Goose, Kimi, Qwen, Devin, CodeBuddy,
    /// Hermes, Antigravity) to match `mode`.
    async fn sync_permission_wire_mode(&self, live: &Arc<LiveSession>, mode: PermissionMode) {
        let write = {
            let st = live.state.lock().await;
            resolve_permission_wire_write(
                live.harness_preset.as_deref(),
                mode,
                &st.config_options,
                st.modes.as_ref(),
            )
        };
        match write {
            Some(PermissionWireWrite::ConfigOption { config_id, value }) => {
                if let Err(err) = self.apply_config_option(live, config_id, value).await {
                    tracing::debug!(session_id = %live.session_id, %err, "wire permission config sync skipped");
                }
            }
            Some(PermissionWireWrite::Mode { mode_id }) => {
                if let Err(err) = self.apply_mode(live, mode_id).await {
                    tracing::debug!(session_id = %live.session_id, %err, "wire permission mode sync skipped");
                }
            }
            None => {}
        }
    }

    pub async fn shutdown_all(&self) {
        let sessions: Vec<Arc<LiveSession>> = {
            let mut map = self.live.write().await;
            map.drain().map(|(_, v)| v).collect()
        };
        for live in sessions {
            self.cancel_pending_permissions(&live).await;
            live.process
                .shutdown(
                    Some(&live.external_session_id),
                    live.capabilities.close_session,
                )
                .await;
            let _ = self
                .storage
                .update_session_status(&live.session_id, SessionStatus::Stopped, None)
                .await;
        }
    }

    // ── Internal process boot & pump ─────────────────────────────────

    async fn ensure_live_session(self: &Arc<Self>, session_id: &str) -> Result<Arc<LiveSession>> {
        if let Some(existing) = self.live.read().await.get(session_id).cloned() {
            return Ok(existing);
        }

        {
            let mut starting = self.starting.lock().await;
            if !starting.insert(session_id.to_string()) {
                return Err(AcpError::Busy("ACP session is already starting".into()));
            }
        }
        let guard = StartingGuard {
            manager: Arc::clone(self),
            session_id: session_id.to_string(),
        };

        let row = self
            .storage
            .get_session(session_id)
            .await?
            .ok_or_else(|| AcpError::NotFound(format!("session `{session_id}` not found")))?;
        let harness = self.get_harness(&row.harness_id).await?;
        if !harness.enabled {
            return Err(AcpError::InvalidConfig(format!(
                "harness `{}` is disabled",
                harness.name
            )));
        }

        self.storage
            .update_session_status(session_id, SessionStatus::Starting, None)
            .await?;
        self.emit_session_summary(session_id).await;

        let input = harness_to_input(&harness);
        let (stderr_tx, stderr_rx) = mpsc::unbounded_channel();
        let (process, channels) =
            match AcpProcess::spawn(&input, Path::new(&row.cwd), Some(stderr_tx)) {
                Ok(pair) => pair,
                Err(err) => {
                    let _ = self
                        .storage
                        .update_session_status(
                            session_id,
                            SessionStatus::Error,
                            Some(&err.to_string()),
                        )
                        .await;
                    self.emit_session_summary(session_id).await;
                    return Err(err);
                }
            };
        let process = Arc::new(process);

        // 1. ACP v1 `initialize`
        let init_val = match process
            .rpc
            .call("initialize", build_initialize_params(), Some(INIT_TIMEOUT))
            .await
        {
            Ok(v) => v,
            Err(err) => {
                process.shutdown(None, false).await;
                let _ = self
                    .storage
                    .update_session_status(session_id, SessionStatus::Error, Some(&err.to_string()))
                    .await;
                self.emit_session_summary(session_id).await;
                return Err(err);
            }
        };
        let init = match parse_initialize_result(&init_val) {
            Some(o) if o.protocol_version == 1 => o,
            Some(o) => {
                process.shutdown(None, false).await;
                let msg = format!(
                    "harness negotiated unsupported ACP protocol version {}",
                    o.protocol_version
                );
                let _ = self
                    .storage
                    .update_session_status(session_id, SessionStatus::Error, Some(&msg))
                    .await;
                self.emit_session_summary(session_id).await;
                return Err(AcpError::Protocol(msg));
            }
            None => {
                process.shutdown(None, false).await;
                let msg = "harness `initialize` response missing protocolVersion".to_string();
                let _ = self
                    .storage
                    .update_session_status(session_id, SessionStatus::Error, Some(&msg))
                    .await;
                self.emit_session_summary(session_id).await;
                return Err(AcpError::Protocol(msg));
            }
        };

        // 2. Optional pre-session `authenticate` when explicitly configured
        let resolved_auth = harness.auth_method.clone().or_else(|| {
            default_auth_method_for(harness.preset.as_deref(), &init.auth_methods, &harness.env)
        });
        let mut authenticated = false;
        if let Some(method_id) = &harness.auth_method
            && (init.auth_methods.is_empty()
                || init.auth_methods.iter().any(|m| &m.id == method_id))
        {
            if let Err(err) = process
                .rpc
                .call(
                    "authenticate",
                    json!({ "methodId": method_id }),
                    Some(SETUP_TIMEOUT),
                )
                .await
            {
                process.shutdown(None, false).await;
                let msg = format!("ACP authenticate `{method_id}` failed: {err}");
                let _ = self
                    .storage
                    .update_session_status(session_id, SessionStatus::Error, Some(&msg))
                    .await;
                self.emit_session_summary(session_id).await;
                return Err(AcpError::Protocol(msg));
            }
            authenticated = true;
        }

        // 3. Optional ARE HTTP MCP attachment
        let mut mcp_servers = Vec::new();
        let mut mcp_attached = false;
        if row.attach_mcp
            && init.capabilities.mcp_http
            && let Some(mcp_cfg) = &self.mcp
            && let Some(server_entry) = mcp_cfg.resolve_http_server()
        {
            mcp_servers.push(server_entry);
            mcp_attached = true;
        }

        let (pump_cmd_tx, pump_cmd_rx) = mpsc::unbounded_channel();

        let build_setup_params = |extra_session_id: Option<&str>| {
            let mut obj = serde_json::Map::new();
            if let Some(sid) = extra_session_id {
                obj.insert("sessionId".into(), Value::String(sid.to_string()));
            }
            obj.insert("cwd".into(), Value::String(row.cwd.clone()));
            obj.insert("mcpServers".into(), Value::Array(mcp_servers.clone()));
            if !row.additional_dirs.is_empty() && init.capabilities.additional_directories {
                obj.insert(
                    "additionalDirectories".into(),
                    Value::Array(
                        row.additional_dirs
                            .iter()
                            .cloned()
                            .map(Value::String)
                            .collect(),
                    ),
                );
            }
            Value::Object(obj)
        };

        // 4. `session/resume`, `session/load`, or `session/new` (with auth retry)
        let mut setup = None;
        let mut resumed_notice: Option<String> = None;
        if let Some(prev_ext_id) = &row.external_session_id {
            if init.capabilities.resume_session {
                let res = process
                    .rpc
                    .call(
                        "session/resume",
                        build_setup_params(Some(prev_ext_id)),
                        Some(SETUP_TIMEOUT),
                    )
                    .await;
                match res {
                    Ok(val) => {
                        let mut parsed = parse_session_setup(&val);
                        if parsed.session_id.is_none() {
                            parsed.session_id = Some(prev_ext_id.clone());
                        }
                        setup = Some(parsed);
                    }
                    Err(err) => {
                        tracing::info!(session_id, error = %err, "ACP session/resume failed; falling back to session/new");
                        resumed_notice = Some(format!(
                            "Could not resume previous harness session ({err}); started a fresh ACP session."
                        ));
                    }
                }
            } else if init.capabilities.load_session {
                let _ = pump_cmd_tx.send(PumpCommand::SetSuppressReplay(true));
                let res = process
                    .rpc
                    .call(
                        "session/load",
                        build_setup_params(Some(prev_ext_id)),
                        Some(SETUP_TIMEOUT),
                    )
                    .await;
                let _ = pump_cmd_tx.send(PumpCommand::SetSuppressReplay(false));
                match res {
                    Ok(val) => {
                        let mut parsed = parse_session_setup(&val);
                        if parsed.session_id.is_none() {
                            parsed.session_id = Some(prev_ext_id.clone());
                        }
                        setup = Some(parsed);
                    }
                    Err(err) => {
                        tracing::info!(session_id, error = %err, "ACP session/load failed; falling back to session/new");
                        resumed_notice = Some(format!(
                            "Could not load previous harness session ({err}); started a fresh ACP session."
                        ));
                    }
                }
            }
        }

        let setup = match setup {
            Some(s) => s,
            None => {
                let first = process
                    .rpc
                    .call("session/new", build_setup_params(None), Some(SETUP_TIMEOUT))
                    .await;
                let val = match first {
                    Ok(v) => v,
                    Err(err)
                        if !authenticated
                            && is_auth_required_error(&err)
                            && resolved_auth.is_some() =>
                    {
                        let method_id = resolved_auth.as_deref().unwrap();
                        if let Err(auth_err) = process
                            .rpc
                            .call(
                                "authenticate",
                                json!({ "methodId": method_id }),
                                Some(SETUP_TIMEOUT),
                            )
                            .await
                        {
                            process.shutdown(None, false).await;
                            let msg = format!("ACP authenticate `{method_id}` failed: {auth_err}");
                            let _ = self
                                .storage
                                .update_session_status(session_id, SessionStatus::Error, Some(&msg))
                                .await;
                            self.emit_session_summary(session_id).await;
                            return Err(AcpError::Protocol(msg));
                        }
                        match process
                            .rpc
                            .call("session/new", build_setup_params(None), Some(SETUP_TIMEOUT))
                            .await
                        {
                            Ok(v) => v,
                            Err(retry_err) => {
                                process.shutdown(None, false).await;
                                let _ = self
                                    .storage
                                    .update_session_status(
                                        session_id,
                                        SessionStatus::Error,
                                        Some(&retry_err.to_string()),
                                    )
                                    .await;
                                self.emit_session_summary(session_id).await;
                                return Err(retry_err);
                            }
                        }
                    }
                    Err(err) => {
                        process.shutdown(None, false).await;
                        let _ = self
                            .storage
                            .update_session_status(
                                session_id,
                                SessionStatus::Error,
                                Some(&err.to_string()),
                            )
                            .await;
                        self.emit_session_summary(session_id).await;
                        return Err(err);
                    }
                };
                parse_session_setup(&val)
            }
        };

        let Some(external_session_id) = setup.session_id else {
            process.shutdown(None, false).await;
            let msg =
                "harness `session/new` returned no sessionId; check harness login".to_string();
            let _ = self
                .storage
                .update_session_status(session_id, SessionStatus::Error, Some(&msg))
                .await;
            self.emit_session_summary(session_id).await;
            return Err(AcpError::Protocol(msg));
        };

        self.storage
            .update_session_runtime_fields(
                session_id,
                Some(&external_session_id),
                SessionStatus::Idle,
                init.agent_info.as_ref(),
                Some(&init.capabilities),
                &setup.config_options,
                setup.modes.as_ref(),
                setup.models.as_ref(),
                None,
            )
            .await?;

        let live = Arc::new(LiveSession {
            session_id: session_id.to_string(),
            harness_preset: harness.preset.clone(),
            external_session_id,
            process,
            mcp_attached,
            agent_info: init.agent_info,
            capabilities: init.capabilities,
            state: Mutex::new(LiveSessionState {
                status: SessionStatus::Idle,
                permission_mode: row.permission_mode,
                cwd: row.cwd.clone(),
                additional_dirs: row.additional_dirs.clone(),
                config_options: setup.config_options.clone(),
                modes: setup.modes.clone(),
                models: setup.models.clone(),
                available_commands: vec![],
                plan: vec![],
                usage: None,
                pending_permissions: HashMap::new(),
                active_turn: None,
                last_error: None,
                assistant_buf: String::new(),
                thought_buf: String::new(),
                tool_calls: HashMap::new(),
            }),
            pump_cmd_tx,
        });

        self.live
            .write()
            .await
            .insert(session_id.to_string(), Arc::clone(&live));
        drop(guard);

        self.spawn_session_pump(Arc::clone(&live), channels, stderr_rx, pump_cmd_rx);

        // Sync harness-enforced permission selector (Copilot, Droid, Goose,
        // Kimi, Qwen, Devin, CodeBuddy, Hermes, Antigravity) right on open.
        self.sync_permission_wire_mode(&live, row.permission_mode)
            .await;

        if let Some(notice) = resumed_notice
            && let Ok(ev) = self
                .storage
                .append_event(session_id, None, "notice", &json!({ "message": notice }))
                .await
        {
            self.emit(AcpGatewayEvent::SessionEvent {
                session_id: session_id.to_string(),
                event: ev,
            });
        }

        if !setup.config_options.is_empty() {
            self.emit(AcpGatewayEvent::ConfigOptionsUpdated {
                session_id: session_id.to_string(),
                config_options: live.state.lock().await.config_options.clone(),
            });
        }
        if let Some(modes) = live.state.lock().await.modes.clone() {
            self.emit(AcpGatewayEvent::ModeUpdated {
                session_id: session_id.to_string(),
                current_mode_id: modes.current_mode_id.clone(),
                modes: Some(modes),
            });
        }
        if let Some(models) = setup.models {
            self.emit(AcpGatewayEvent::ModelsUpdated {
                session_id: session_id.to_string(),
                models,
            });
        }
        self.emit_session_summary(session_id).await;
        Ok(live)
    }

    fn spawn_session_pump(
        self: &Arc<Self>,
        live: Arc<LiveSession>,
        mut channels: AcpProcessChannels,
        mut stderr_rx: mpsc::UnboundedReceiver<String>,
        mut cmd_rx: mpsc::UnboundedReceiver<PumpCommand>,
    ) {
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let mut suppress_replay = false;
            let mut notifs_open = true;
            let mut reqs_open = true;
            let mut stderr_open = true;

            while notifs_open || reqs_open {
                tokio::select! {
                    biased;
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            Some(PumpCommand::SetSuppressReplay(flag)) => {
                                suppress_replay = flag;
                            }
                            Some(PumpCommand::FlushTurn { turn_id, ack }) => {
                                while let Ok(notif) = channels.notifications.try_recv() {
                                    manager.handle_notification(&live, notif, suppress_replay).await;
                                }
                                manager.flush_text_buffers(&live, Some(&turn_id)).await;
                                let _ = ack.send(());
                            }
                            None => {}
                        }
                    }
                    notif = channels.notifications.recv(), if notifs_open => {
                        match notif {
                            Some(notif) => manager.handle_notification(&live, notif, suppress_replay).await,
                            None => notifs_open = false,
                        }
                    }
                    req = channels.requests.recv(), if reqs_open => {
                        match req {
                            Some(req) => manager.handle_inbound_request(Arc::clone(&live), req).await,
                            None => reqs_open = false,
                        }
                    }
                    line = stderr_rx.recv(), if stderr_open => {
                        match line {
                            Some(line) => {
                                manager.emit(AcpGatewayEvent::StderrLine {
                                    session_id: live.session_id.clone(),
                                    line,
                                });
                            }
                            None => stderr_open = false,
                        }
                    }
                }
            }

            let removed = {
                let mut map = manager.live.write().await;
                if map
                    .get(&live.session_id)
                    .is_some_and(|cur| Arc::ptr_eq(cur, &live))
                {
                    map.remove(&live.session_id);
                    true
                } else {
                    false
                }
            };
            if removed {
                manager.cancel_pending_permissions(&live).await;
                let was_running = {
                    let st = live.state.lock().await;
                    st.active_turn.is_some()
                };
                if !was_running {
                    let _ = manager
                        .storage
                        .update_session_status(&live.session_id, SessionStatus::Stopped, None)
                        .await;
                    manager.emit_session_summary(&live.session_id).await;
                }
            }
        });
    }

    async fn handle_notification(
        &self,
        live: &Arc<LiveSession>,
        notif: InboundNotification,
        suppress_replay: bool,
    ) {
        if notif.method != "session/update" {
            return;
        }
        if let Some(sid) = notif.params.get("sessionId").and_then(Value::as_str)
            && sid != live.external_session_id
        {
            return;
        }
        let Some(update) = notif.params.get("update") else {
            return;
        };
        let parsed = parse_session_update(update);
        let turn_id = {
            let st = live.state.lock().await;
            st.active_turn.as_ref().map(|t| t.turn_id.clone())
        };

        match parsed {
            ParsedSessionUpdate::AgentMessageChunk(text) => {
                if suppress_replay || text.is_empty() {
                    return;
                }
                {
                    let mut st = live.state.lock().await;
                    st.assistant_buf.push_str(&text);
                }
                self.emit(AcpGatewayEvent::MessageChunk {
                    session_id: live.session_id.clone(),
                    turn_id: turn_id.unwrap_or_default(),
                    text,
                });
            }
            ParsedSessionUpdate::AgentThoughtChunk(text) => {
                if suppress_replay || text.is_empty() {
                    return;
                }
                {
                    let mut st = live.state.lock().await;
                    st.thought_buf.push_str(&text);
                }
                self.emit(AcpGatewayEvent::ThoughtChunk {
                    session_id: live.session_id.clone(),
                    turn_id: turn_id.unwrap_or_default(),
                    text,
                });
            }
            ParsedSessionUpdate::ToolCall(raw) | ParsedSessionUpdate::ToolCallUpdate(raw) => {
                if suppress_replay {
                    return;
                }
                self.flush_text_buffers(live, turn_id.as_deref()).await;
                let (merged, progress_tx) = {
                    let mut st = live.state.lock().await;
                    let merged = merge_tool_call(&mut st.tool_calls, raw);
                    let tc_id = merged
                        .get("toolCallId")
                        .or_else(|| merged.get("tool_call_id"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let ptx = if let Some(turn) = &mut st.active_turn {
                        if let Some(id) = tc_id
                            && !turn.tool_call_order.contains(&id)
                        {
                            turn.tool_call_order.push(id);
                        }
                        turn.progress_tx.clone()
                    } else {
                        None
                    };
                    (merged, ptx)
                };
                if let Some(tx) = progress_tx {
                    let digest = extract_tool_call_digest(&merged);
                    let _ = tx.send(TurnProgress::ToolCall {
                        tool_call_id: digest.tool_call_id,
                        title: digest.title,
                        tool_kind: digest.kind,
                        status: digest.status,
                    });
                }
                if let Ok(ev) = self
                    .storage
                    .append_event(&live.session_id, turn_id.as_deref(), "tool_call", &merged)
                    .await
                {
                    self.emit(AcpGatewayEvent::SessionEvent {
                        session_id: live.session_id.clone(),
                        event: ev,
                    });
                }
                self.emit(AcpGatewayEvent::ToolCall {
                    session_id: live.session_id.clone(),
                    turn_id: turn_id.unwrap_or_default(),
                    tool_call: merged,
                });
            }
            ParsedSessionUpdate::Plan(entries) => {
                let progress_tx = {
                    let mut st = live.state.lock().await;
                    st.plan = entries.clone();
                    st.active_turn.as_ref().and_then(|t| t.progress_tx.clone())
                };
                if let Some(tx) = progress_tx {
                    let completed = entries
                        .iter()
                        .filter(|e| e.status.eq_ignore_ascii_case("completed"))
                        .count();
                    let in_progress = entries
                        .iter()
                        .filter(|e| e.status.eq_ignore_ascii_case("in_progress"))
                        .count();
                    let _ = tx.send(TurnProgress::PlanUpdated {
                        total: entries.len(),
                        completed,
                        in_progress,
                    });
                }
                if !suppress_replay
                    && let Ok(ev) = self
                        .storage
                        .append_event(
                            &live.session_id,
                            turn_id.as_deref(),
                            "plan",
                            &json!({ "entries": entries }),
                        )
                        .await
                {
                    self.emit(AcpGatewayEvent::SessionEvent {
                        session_id: live.session_id.clone(),
                        event: ev,
                    });
                }
                self.emit(AcpGatewayEvent::PlanUpdated {
                    session_id: live.session_id.clone(),
                    entries,
                });
            }
            ParsedSessionUpdate::ConfigOptionUpdate(options) => {
                let (modes, models) = {
                    let mut st = live.state.lock().await;
                    st.config_options = options.clone();
                    (st.modes.clone(), st.models.clone())
                };
                let _ = self
                    .storage
                    .update_session_options(
                        &live.session_id,
                        &options,
                        modes.as_ref(),
                        models.as_ref(),
                    )
                    .await;
                self.emit(AcpGatewayEvent::ConfigOptionsUpdated {
                    session_id: live.session_id.clone(),
                    config_options: options,
                });
            }
            ParsedSessionUpdate::CurrentModeUpdate(mode_id) => {
                let (options, modes, models) = {
                    let mut st = live.state.lock().await;
                    if let Some(modes) = &mut st.modes {
                        modes.current_mode_id = mode_id.clone();
                    } else {
                        st.modes = Some(SessionModesState {
                            current_mode_id: mode_id.clone(),
                            available_modes: vec![],
                        });
                    }
                    (
                        st.config_options.clone(),
                        st.modes.clone(),
                        st.models.clone(),
                    )
                };
                let _ = self
                    .storage
                    .update_session_options(
                        &live.session_id,
                        &options,
                        modes.as_ref(),
                        models.as_ref(),
                    )
                    .await;
                self.emit(AcpGatewayEvent::ModeUpdated {
                    session_id: live.session_id.clone(),
                    current_mode_id: mode_id,
                    modes,
                });
            }
            ParsedSessionUpdate::AvailableCommandsUpdate(commands) => {
                {
                    let mut st = live.state.lock().await;
                    st.available_commands = commands.clone();
                }
                self.emit(AcpGatewayEvent::CommandsUpdated {
                    session_id: live.session_id.clone(),
                    commands,
                });
            }
            ParsedSessionUpdate::UsageUpdate(usage) => {
                {
                    let mut st = live.state.lock().await;
                    st.usage = Some(usage.clone());
                }
                self.emit(AcpGatewayEvent::UsageUpdated {
                    session_id: live.session_id.clone(),
                    usage,
                });
            }
            ParsedSessionUpdate::SessionInfoUpdate { title } => {
                if let Some(title) = title {
                    let _ = self
                        .storage
                        .update_session_title(&live.session_id, &title)
                        .await;
                    self.emit_session_summary(&live.session_id).await;
                }
            }
            ParsedSessionUpdate::Other { kind, raw } => {
                tracing::debug!(session_id = %live.session_id, %kind, ?raw, "unhandled ACP session/update");
            }
        }
    }

    async fn handle_inbound_request(self: &Arc<Self>, live: Arc<LiveSession>, req: InboundRequest) {
        if req.method != "session/request_permission" {
            let _ = live.process.rpc.respond_error(
                req.rpc_id,
                -32601,
                "Method not supported by client",
            );
            return;
        }

        let request_id = uuid::Uuid::new_v4().to_string();
        let permission = parse_permission_request(
            request_id.clone(),
            live.session_id.clone(),
            &req.params,
            now_ms(),
        );
        let (mode, cwd, additional_dirs, turn_id, turn_cancel, progress_tx) = {
            let st = live.state.lock().await;
            (
                st.permission_mode,
                st.cwd.clone(),
                st.additional_dirs.clone(),
                st.active_turn.as_ref().map(|t| t.turn_id.clone()),
                st.active_turn.as_ref().map(|t| t.cancel.clone()),
                st.active_turn.as_ref().and_then(|t| t.progress_tx.clone()),
            )
        };

        self.flush_text_buffers(&live, turn_id.as_deref()).await;

        if let Some(decision) = evaluate_auto_permission(mode, &cwd, &additional_dirs, &permission)
        {
            let _ = live
                .process
                .rpc
                .respond_ok(req.rpc_id, format_permission_result(&decision));
            if let Some(tx) = &progress_tx {
                let _ = tx.send(TurnProgress::PermissionResolved {
                    request_id: request_id.clone(),
                    auto_approved: true,
                    outcome: format_decision_label(&decision),
                });
            }
            if let Ok(ev) = self
                .storage
                .append_event(
                    &live.session_id,
                    turn_id.as_deref(),
                    "permission_resolved",
                    &json!({
                        "request_id": request_id,
                        "title": permission.title,
                        "kind": permission.kind,
                        "decision": decision,
                        "auto_approved": true,
                    }),
                )
                .await
            {
                self.emit(AcpGatewayEvent::SessionEvent {
                    session_id: live.session_id.clone(),
                    event: ev,
                });
            }
            self.emit(AcpGatewayEvent::PermissionResolved {
                session_id: live.session_id.clone(),
                request_id,
                decision,
                auto_approved: true,
            });
            return;
        }

        let (tx, rx) = oneshot::channel::<PermissionDecision>();
        {
            let mut st = live.state.lock().await;
            st.pending_permissions.insert(
                request_id.clone(),
                PendingPermissionEntry {
                    info: permission.clone(),
                    tx,
                },
            );
            st.status = SessionStatus::WaitingPermission;
        }
        let _ = self
            .storage
            .update_session_status(&live.session_id, SessionStatus::WaitingPermission, None)
            .await;
        if let Ok(ev) = self
            .storage
            .append_event(
                &live.session_id,
                turn_id.as_deref(),
                "permission_request",
                &serde_json::to_value(&permission).unwrap_or(Value::Null),
            )
            .await
        {
            self.emit(AcpGatewayEvent::SessionEvent {
                session_id: live.session_id.clone(),
                event: ev,
            });
        }
        if let Some(tx) = &progress_tx {
            let _ = tx.send(TurnProgress::PermissionRequested {
                permission: permission.clone(),
            });
        }
        self.emit(AcpGatewayEvent::PermissionRequested {
            session_id: live.session_id.clone(),
            permission: permission.clone(),
        });
        self.emit_session_summary(&live.session_id).await;

        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let decision = match turn_cancel {
                Some(cancel) => tokio::select! {
                    res = rx => res.unwrap_or(PermissionDecision::Cancelled),
                    _ = cancel.cancelled() => PermissionDecision::Cancelled,
                },
                None => rx.await.unwrap_or(PermissionDecision::Cancelled),
            };
            let _ = live
                .process
                .rpc
                .respond_ok(req.rpc_id, format_permission_result(&decision));

            if let Some(tx) = &progress_tx {
                let _ = tx.send(TurnProgress::PermissionResolved {
                    request_id: request_id.clone(),
                    auto_approved: false,
                    outcome: format_decision_label(&decision),
                });
            }

            let next_status = {
                let mut st = live.state.lock().await;
                st.pending_permissions.remove(&request_id);
                if st.pending_permissions.is_empty() && st.active_turn.is_some() {
                    st.status = SessionStatus::Running;
                    Some(SessionStatus::Running)
                } else {
                    None
                }
            };
            if let Some(status) = next_status {
                let _ = manager
                    .storage
                    .update_session_status(&live.session_id, status, None)
                    .await;
            }
            if let Ok(ev) = manager
                .storage
                .append_event(
                    &live.session_id,
                    turn_id.as_deref(),
                    "permission_resolved",
                    &json!({
                        "request_id": request_id,
                        "title": permission.title,
                        "kind": permission.kind,
                        "decision": decision,
                        "auto_approved": false,
                    }),
                )
                .await
            {
                manager.emit(AcpGatewayEvent::SessionEvent {
                    session_id: live.session_id.clone(),
                    event: ev,
                });
            }
            manager.emit(AcpGatewayEvent::PermissionResolved {
                session_id: live.session_id.clone(),
                request_id,
                decision,
                auto_approved: false,
            });
            manager.emit_session_summary(&live.session_id).await;
        });
    }

    async fn flush_text_buffers(&self, live: &Arc<LiveSession>, turn_id: Option<&str>) {
        let (thought, assistant) = {
            let mut st = live.state.lock().await;
            let thought = std::mem::take(&mut st.thought_buf);
            let assistant = std::mem::take(&mut st.assistant_buf);
            if !assistant.is_empty()
                && let Some(turn) = &mut st.active_turn
                && turn_id.is_none_or(|tid| turn.turn_id == tid)
            {
                turn.assistant_segments.push(assistant.clone());
            }
            (thought, assistant)
        };
        if !thought.is_empty()
            && let Ok(ev) = self
                .storage
                .append_event(
                    &live.session_id,
                    turn_id,
                    "thought",
                    &json!({ "text": thought }),
                )
                .await
        {
            self.emit(AcpGatewayEvent::SessionEvent {
                session_id: live.session_id.clone(),
                event: ev,
            });
        }
        if !assistant.is_empty()
            && let Ok(ev) = self
                .storage
                .append_event(
                    &live.session_id,
                    turn_id,
                    "assistant_message",
                    &json!({ "text": assistant }),
                )
                .await
        {
            self.emit(AcpGatewayEvent::SessionEvent {
                session_id: live.session_id.clone(),
                event: ev,
            });
        }
    }

    async fn cancel_pending_permissions(&self, live: &Arc<LiveSession>) {
        let drained: Vec<PendingPermissionEntry> = {
            let mut st = live.state.lock().await;
            st.pending_permissions.drain().map(|(_, v)| v).collect()
        };
        for entry in drained {
            let _ = entry.tx.send(PermissionDecision::Cancelled);
        }
    }

    async fn emit_session_summary(&self, session_id: &str) {
        if let Ok(Some(row)) = self.storage.get_session(session_id).await {
            let live_sess = self.live.read().await.get(session_id).cloned();
            let summary = self.build_summary(row, live_sess.as_deref()).await;
            self.emit(AcpGatewayEvent::SessionUpdated { session: summary });
        }
    }

    async fn build_summary(
        &self,
        row: StoredSessionRow,
        live: Option<&LiveSession>,
    ) -> SessionSummary {
        match live {
            Some(live) => {
                let st = live.state.lock().await;
                SessionSummary {
                    id: row.id,
                    harness_id: row.harness_id,
                    harness_name: row.harness_name,
                    title: row.title,
                    cwd: row.cwd,
                    additional_dirs: row.additional_dirs,
                    external_session_id: Some(live.external_session_id.clone()),
                    permission_mode: st.permission_mode,
                    attach_mcp: row.attach_mcp,
                    mcp_attached: live.mcp_attached,
                    status: st.status,
                    live: true,
                    pending_permissions_count: st.pending_permissions.len(),
                    last_error: st.last_error.clone().or(row.last_error),
                    created_by_agent: row.created_by_agent,
                    wiki_entry_id: row.wiki_entry_id,
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                }
            }
            None => SessionSummary {
                id: row.id,
                harness_id: row.harness_id,
                harness_name: row.harness_name,
                title: row.title,
                cwd: row.cwd,
                additional_dirs: row.additional_dirs,
                external_session_id: row.external_session_id,
                permission_mode: row.permission_mode,
                attach_mcp: row.attach_mcp,
                mcp_attached: false,
                status: row.status,
                live: false,
                pending_permissions_count: 0,
                last_error: row.last_error,
                created_by_agent: row.created_by_agent,
                wiki_entry_id: row.wiki_entry_id,
                created_at: row.created_at,
                updated_at: row.updated_at,
            },
        }
    }
}

struct StartingGuard {
    manager: Arc<AcpManager>,
    session_id: String,
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        let manager = Arc::clone(&self.manager);
        let sid = self.session_id.clone();
        tokio::spawn(async move {
            manager.starting.lock().await.remove(&sid);
        });
    }
}

fn harness_to_input(h: &HarnessConfig) -> HarnessInput {
    HarnessInput {
        name: h.name.clone(),
        preset: h.preset.clone(),
        command: h.command.clone(),
        args: h.args.clone(),
        env: h.env.clone(),
        env_remove: h.env_remove.clone(),
        default_cwd: h.default_cwd.clone(),
        auth_method: h.auth_method.clone(),
        permission_mode: h.permission_mode,
        description: h.description.clone(),
        tags: h.tags.clone(),
        attach_mcp: h.attach_mcp,
        enabled: h.enabled,
    }
}

fn format_decision_label(decision: &PermissionDecision) -> String {
    match decision {
        PermissionDecision::Selected { option_id } => format!("selected:{option_id}"),
        PermissionDecision::Cancelled => "cancelled".to_string(),
    }
}

fn extract_tool_call_digest(raw: &Value) -> ToolCallDigest {
    let tool_call_id = raw
        .get("toolCallId")
        .or_else(|| raw.get("tool_call_id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Tool call")
        .to_string();
    let kind = raw
        .get("kind")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let status = raw
        .get("status")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let mut locations = Vec::new();
    if let Some(arr) = raw.get("locations").and_then(Value::as_array) {
        for loc in arr {
            if let Some(p) = loc.get("path").and_then(Value::as_str)
                && !p.is_empty()
                && !locations.iter().any(|existing| existing == p)
            {
                locations.push(p.to_string());
            }
        }
    }
    if let Some(arr) = raw.get("content").and_then(Value::as_array) {
        for item in arr {
            if item.get("type").and_then(Value::as_str) == Some("diff")
                && let Some(p) = item.get("path").and_then(Value::as_str)
                && !p.is_empty()
                && !locations.iter().any(|existing| existing == p)
            {
                locations.push(p.to_string());
            }
        }
    }
    ToolCallDigest {
        tool_call_id,
        title,
        kind,
        status,
        locations,
    }
}

fn resolve_session_cwd(
    explicit: Option<&str>,
    harness_default: Option<&str>,
    fallback_dir: &Path,
) -> Result<String> {
    let raw = explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| harness_default.map(str::trim).filter(|s| !s.is_empty()));
    let path = match raw {
        Some(p) => expand_tilde(p),
        None => {
            if fallback_dir.is_dir() {
                fallback_dir.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| AcpError::InvalidConfig(format!("resolve working dir: {e}")))?
            }
        }
    };
    if !path.exists() {
        return Err(AcpError::InvalidConfig(format!(
            "working directory does not exist: {}",
            path.display()
        )));
    }
    if !path.is_dir() {
        return Err(AcpError::InvalidConfig(format!(
            "working directory is not a directory: {}",
            path.display()
        )));
    }
    let canonical = path.canonicalize().unwrap_or(path);
    Ok(canonical.display().to_string())
}

fn resolve_additional_dirs(dirs: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for raw in dirs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = expand_tilde(trimmed);
        if !path.exists() || !path.is_dir() {
            return Err(AcpError::InvalidConfig(format!(
                "additional directory does not exist or is not a directory: {}",
                path.display()
            )));
        }
        let canonical = path.canonicalize().unwrap_or(path);
        let s = canonical.display().to_string();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

fn default_session_title(harness_name: &str, cwd: &str) -> String {
    let folder = Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(cwd);
    format!("{harness_name} · {folder}")
}

fn merge_tool_call(map: &mut HashMap<String, Value>, incoming: Value) -> Value {
    let Some(id) = incoming
        .get("toolCallId")
        .or_else(|| incoming.get("tool_call_id"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
    else {
        return incoming;
    };
    match map.get_mut(&id) {
        Some(existing) => {
            if let (Some(dst), Some(src)) = (existing.as_object_mut(), incoming.as_object()) {
                for (k, v) in src {
                    if !v.is_null() {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            existing.clone()
        }
        None => {
            map.insert(id, incoming.clone());
            incoming
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn full_turn_with_permission_gate_wire_sync_and_legacy_model_switch() {
        let dir = tempfile::tempdir().unwrap();
        let storage = AcpStorage::open_in_memory().await.unwrap();
        let manager = AcpManager::new(storage, dir.path().to_path_buf(), None)
            .await
            .unwrap();

        let script = r#"
            IFS= read -r line
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"copilot-mock","title":"Copilot Mock","version":"1.1.0"},"agentCapabilities":{"loadSession":false,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{},"additionalDirectories":{}}},"authMethods":[{"id":"cached_token","name":"Cached token"}]}}'
            IFS= read -r auth_line
            case "$auth_line" in *'"method":"authenticate"'*'"methodId":"cached_token"'*) ;; *) exit 9;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{}}'
            IFS= read -r new_line
            printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"sessionId":"ext-1","models":{"currentModelId":"gpt-5","availableModels":[{"modelId":"gpt-5","name":"GPT-5"},{"modelId":"gpt-5-mini","name":"GPT-5 Mini"}]},"configOptions":[{"id":"allow_all","name":"Permissions","category":"permissions","currentValue":"on","options":[{"value":"off","name":"Manual"},{"value":"auto","name":"Assisted"},{"value":"on","name":"Allow all"}]}]}}'
            IFS= read -r perm_sync_line
            case "$perm_sync_line" in *'"method":"session/set_config_option"'*'"configId":"allow_all"'*'"value":"off"'*) ;; *) exit 10;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"id":"allow_all","name":"Permissions","category":"permissions","currentValue":"off","options":[{"value":"off","name":"Manual"},{"value":"auto","name":"Assisted"},{"value":"on","name":"Allow all"}]}]}}'
            IFS= read -r prompt_line
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"plan","entries":[{"content":"Run analysis","status":"in_progress","priority":"high"}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"Run pytest","kind":"execute","status":"pending","rawInput":{"command":"pytest"}}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission","params":{"sessionId":"ext-1","toolCall":{"toolCallId":"tc-1","title":"Run pytest","kind":"execute","rawInput":{"command":"pytest"}},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"reject-once","name":"Reject","kind":"reject_once"}]}}'
            IFS= read -r perm_reply
            case "$perm_reply" in *'"optionId":"allow-once"'*) ;; *) exit 2;; esac
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"tc-1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"3 passed"}}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"All tests passed."}}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}'
            IFS= read -r model_req
            case "$model_req" in *'"method":"session/set_model"'*'"modelId":"gpt-5-mini"'*) ;; *) exit 11;; esac
            printf '%s\n' '{"jsonrpc":"2.0","id":6,"result":{}}'
            IFS= read -r close_req
            printf '%s\n' '{"jsonrpc":"2.0","id":7,"result":{}}'
        "#;

        let harness = manager
            .create_harness(&HarnessInput {
                name: "Copilot Mock".into(),
                preset: Some("copilot".into()),
                command: "sh".into(),
                args: vec!["-c".into(), script.into()],
                env: BTreeMap::new(),
                env_remove: vec![],
                default_cwd: None,
                auth_method: Some("cached_token".into()),
                permission_mode: PermissionMode::Ask,
                description: Some("Copilot test harness".into()),
                tags: vec!["coding".into()],
                attach_mcp: false,
                enabled: true,
            })
            .await
            .unwrap();

        let session = manager
            .create_session(CreateSessionRequest {
                harness_id: harness.id.clone(),
                title: Some("Analysis run".into()),
                cwd: Some(dir.path().display().to_string()),
                additional_dirs: vec![],
                permission_mode: Some(PermissionMode::Ask),
                attach_mcp: Some(false),
                created_by_agent: None,
                wiki_entry_id: None,
            })
            .await
            .unwrap();
        let sid = session.summary.id.clone();

        let mut rx = manager.subscribe();
        let _turn_id = manager
            .send_prompt(&sid, "run the tests".into())
            .await
            .unwrap();

        let req_id = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(AcpGatewayEvent::PermissionRequested {
                    session_id,
                    permission,
                }) = rx.recv().await
                    && session_id == sid
                {
                    return permission.request_id;
                }
            }
        })
        .await
        .expect("expected permission request");

        manager
            .respond_permission(
                &sid,
                &req_id,
                PermissionDecision::Selected {
                    option_id: "allow-once".into(),
                },
            )
            .await
            .unwrap();

        let stop_reason = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(AcpGatewayEvent::TurnFinished {
                    session_id,
                    stop_reason,
                    error,
                    ..
                }) = rx.recv().await
                    && session_id == sid
                {
                    assert!(error.is_none(), "unexpected error: {error:?}");
                    return stop_reason;
                }
            }
        })
        .await
        .expect("expected turn finished");
        assert_eq!(stop_reason, "end_turn");

        let updated_models = manager.set_model(&sid, "gpt-5-mini".into()).await.unwrap();
        assert_eq!(updated_models.current_model_id, "gpt-5-mini");

        let detail = manager.get_session(&sid).await.unwrap();
        assert_eq!(detail.config_options[0].current_value, "off");
        assert_eq!(detail.models.unwrap().current_model_id, "gpt-5-mini");

        manager.stop_session(&sid).await.unwrap();
    }

    #[tokio::test]
    async fn send_prompt_tracked_collects_progress_outcome_and_touched_paths() {
        assert_eq!(
            PermissionMode::AutoAllowAll.clamp_to_max(PermissionMode::Ask),
            PermissionMode::Ask
        );
        assert_eq!(
            PermissionMode::Ask.clamp_to_max(PermissionMode::AutoAllowAll),
            PermissionMode::Ask
        );
        assert_eq!(
            PermissionMode::AutoAllowAll.clamp_to_max(PermissionMode::AutoAllowWorkspace),
            PermissionMode::AutoAllowWorkspace
        );

        let dir = tempfile::tempdir().unwrap();
        let storage = AcpStorage::open_in_memory().await.unwrap();
        let manager = AcpManager::new(storage, dir.path().to_path_buf(), None)
            .await
            .unwrap();

        let script = r#"
            IFS= read -r init_line
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"tracked-mock","title":"Tracked Mock","version":"1.0"},"agentCapabilities":{"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
            IFS= read -r new_line
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-tracked"}}'
            IFS= read -r prompt_line
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-tracked","update":{"sessionUpdate":"plan","entries":[{"content":"Analyze cohort","status":"completed"}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-tracked","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"Write report","kind":"edit","status":"in_progress","locations":[{"path":"results/report.md"}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-tracked","update":{"sessionUpdate":"tool_call_update","toolCallId":"tc-1","status":"completed","content":[{"type":"diff","path":"results/table.csv","oldText":"","newText":"a,b\n1,2\n"}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-tracked","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Report generated."}}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
            IFS= read -r close_line
            printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{}}'
        "#;

        let harness = manager
            .create_harness(&HarnessInput {
                name: "Tracked Bio Harness".into(),
                preset: Some("codex".into()),
                command: "sh".into(),
                args: vec!["-c".into(), script.into()],
                env: BTreeMap::new(),
                env_remove: vec![],
                default_cwd: None,
                auth_method: None,
                permission_mode: PermissionMode::AutoAllowWorkspace,
                description: Some("Bioinformatics Python/R runner".into()),
                tags: vec!["bioinformatics".into(), "python".into()],
                attach_mcp: false,
                enabled: true,
            })
            .await
            .unwrap();

        assert_eq!(
            manager
                .find_harness("tracked bio harness")
                .await
                .unwrap()
                .id,
            harness.id
        );
        assert_eq!(manager.find_harness("codex").await.unwrap().id, harness.id);

        let session = manager
            .create_session(CreateSessionRequest {
                harness_id: harness.id.clone(),
                title: Some("Cohort analysis".into()),
                cwd: Some(dir.path().display().to_string()),
                additional_dirs: vec![],
                permission_mode: Some(PermissionMode::AutoAllowWorkspace),
                attach_mcp: Some(false),
                created_by_agent: Some("/root/researcher".into()),
                wiki_entry_id: Some("wiki-1".into()),
            })
            .await
            .unwrap();
        assert_eq!(
            session.summary.created_by_agent.as_deref(),
            Some("/root/researcher")
        );
        assert_eq!(session.summary.wiki_entry_id.as_deref(), Some("wiki-1"));

        let mut tracked = manager
            .send_prompt_tracked(&session.summary.id, "generate report".into())
            .await
            .unwrap();

        let outcome = tokio::time::timeout(Duration::from_secs(5), &mut tracked.outcome)
            .await
            .expect("tracked turn timed out")
            .expect("outcome channel closed");

        assert_eq!(outcome.stop_reason, "end_turn");
        assert_eq!(outcome.assistant_text, "Report generated.");
        assert_eq!(outcome.tool_calls.len(), 1);
        assert_eq!(outcome.tool_calls[0].title, "Write report");
        assert_eq!(outcome.tool_calls[0].status.as_deref(), Some("completed"));
        assert!(
            outcome
                .touched_paths
                .contains(&"results/report.md".to_string())
        );
        assert!(
            outcome
                .touched_paths
                .contains(&"results/table.csv".to_string())
        );
        assert_eq!(outcome.plan.len(), 1);

        let mut progress_items = Vec::new();
        while let Ok(item) = tracked.progress.try_recv() {
            progress_items.push(item);
        }
        assert!(
            progress_items.iter().any(|p| matches!(
                p,
                TurnProgress::PlanUpdated {
                    total: 1,
                    completed: 1,
                    ..
                }
            )),
            "expected PlanUpdated progress: {progress_items:?}"
        );
        assert!(
            progress_items.iter().any(
                |p| matches!(p, TurnProgress::ToolCall { title, .. } if title == "Write report")
            ),
            "expected ToolCall progress: {progress_items:?}"
        );

        manager.stop_session(&session.summary.id).await.unwrap();
    }
}
