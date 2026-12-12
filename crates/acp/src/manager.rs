//! High-level ACP Harness & Session Manager.
//!
//! Completely independent from internal LLM model providers and internal agent
//! actors: owns its own Turso persistence (`acp.db`), manages external ACP
//! child processes, handles permission Decision Gates, attaches Autonomics's
//! local Streamable HTTP `/mcp` server when supported, and broadcasts typed
//! [`AcpGatewayEvent`] updates for SSE fan-out.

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
use crate::presets::builtin_presets;
use crate::protocol::{
    ParsedSessionUpdate, build_http_mcp_server, build_initialize_params, evaluate_auto_permission,
    format_permission_result, parse_config_options, parse_initialize_result,
    parse_permission_request, parse_session_setup, parse_session_update,
};
use crate::storage::{AcpStorage, StoredSessionRow, validate_harness_input};
use crate::types::{
    AcpGatewayEvent, AgentCapabilitiesView, AgentInfo, AvailableCommand, ConfigOption,
    CreateSessionRequest, HarnessConfig, HarnessInput, HarnessPreset, PendingPermission,
    PermissionDecision, PermissionMode, PlanEntry, ProbeResult, SessionDetail, SessionModesState,
    SessionStatus, SessionSummary, UpdateSessionRequest, UsageInfo,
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

struct ActiveTurn {
    turn_id: String,
    cancel: CancellationToken,
}

struct LiveSessionState {
    status: SessionStatus,
    permission_mode: PermissionMode,
    cwd: String,
    config_options: Vec<ConfigOption>,
    modes: Option<SessionModesState>,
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
            default_cwd,
            mcp,
            live: RwLock::new(HashMap::new()),
            starting: Mutex::new(HashSet::new()),
            events,
        }))
    }

    /// Subscribe to real-time [`AcpGatewayEvent`] updates.
    pub fn subscribe(&self) -> broadcast::Receiver<AcpGatewayEvent> {
        self.events.subscribe()
    }

    fn emit(&self, event: AcpGatewayEvent) {
        let _ = self.events.send(event);
    }

    // ── Presets & Harnesses ──────────────────────────────────────────

    pub fn list_presets(&self) -> Vec<HarnessPreset> {
        builtin_presets()
    }

    pub async fn list_harnesses(&self) -> Result<Vec<HarnessConfig>> {
        self.storage.list_harnesses().await
    }

    pub async fn get_harness(&self, id: &str) -> Result<HarnessConfig> {
        self.storage
            .get_harness(id)
            .await?
            .ok_or_else(|| AcpError::NotFound(format!("harness `{id}` not found")))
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
            external_session_id: None,
            permission_mode: req.permission_mode.unwrap_or(harness.permission_mode),
            attach_mcp: req.attach_mcp.unwrap_or(harness.attach_mcp),
            status: SessionStatus::Stopped,
            agent_info: None,
            capabilities: None,
            config_options: vec![],
            modes: None,
            last_error: None,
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

    /// Send a user prompt to an ACP session. Lazily starts (or resumes) the
    /// underlying harness process, returns the assigned `turn_id` immediately,
    /// and executes the turn asynchronously while streaming updates over SSE.
    pub async fn send_prompt(self: &Arc<Self>, session_id: &str, text: String) -> Result<String> {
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
                // Cancel any pending permission gates immediately so the
                // harness can unwind cleanly.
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

        // Ensure all session/update notifications queued before the RPC result
        // are drained and flushed to storage before TurnFinished fires.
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

        {
            let mut st = live.state.lock().await;
            st.active_turn = None;
            st.status = next_status;
            st.last_error = error_msg.clone();
        }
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

    /// Answer a pending permission Decision Gate request.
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

    /// Dynamically change an ACP v1 session configuration option (`session/set_config_option`).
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

        let updated = if let Some(opts) = result.get("configOptions") {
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
        let modes = {
            let mut st = live.state.lock().await;
            st.config_options = updated.clone();
            st.modes.clone()
        };
        self.storage
            .update_session_options(session_id, &updated, modes.as_ref())
            .await?;
        self.emit(AcpGatewayEvent::ConfigOptionsUpdated {
            session_id: session_id.to_string(),
            config_options: updated.clone(),
        });
        Ok(updated)
    }

    /// Dynamically switch legacy ACP session mode (`session/set_mode`).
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

        let (config_options, modes) = {
            let mut st = live.state.lock().await;
            if let Some(modes) = &mut st.modes {
                modes.current_mode_id = mode_id.clone();
            } else {
                st.modes = Some(SessionModesState {
                    current_mode_id: mode_id.clone(),
                    available_modes: vec![],
                });
            }
            (st.config_options.clone(), st.modes.clone().unwrap())
        };
        self.storage
            .update_session_options(session_id, &config_options, Some(&modes))
            .await?;
        self.emit(AcpGatewayEvent::ModeUpdated {
            session_id: session_id.to_string(),
            current_mode_id: mode_id,
            modes: Some(modes.clone()),
        });
        Ok(modes)
    }

    /// Gracefully shut down every running external ACP harness process.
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

        // 2. Optional ARE HTTP MCP attachment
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

        // Start a temporary pump so notifications emitted during session/load or
        // session/new (e.g. available_commands_update) are captured cleanly.
        let (pump_cmd_tx, pump_cmd_rx) = mpsc::unbounded_channel();

        // 3. `session/resume`, `session/load`, or `session/new`
        let mut setup = None;
        let mut resumed_notice: Option<String> = None;
        if let Some(prev_ext_id) = &row.external_session_id {
            if init.capabilities.resume_session {
                let res = process
                    .rpc
                    .call(
                        "session/resume",
                        json!({
                            "sessionId": prev_ext_id,
                            "cwd": row.cwd,
                            "mcpServers": mcp_servers,
                        }),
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
                        json!({
                            "sessionId": prev_ext_id,
                            "cwd": row.cwd,
                            "mcpServers": mcp_servers,
                        }),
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
                let val = match process
                    .rpc
                    .call(
                        "session/new",
                        json!({
                            "cwd": row.cwd,
                            "mcpServers": mcp_servers,
                        }),
                        Some(SETUP_TIMEOUT),
                    )
                    .await
                {
                    Ok(v) => v,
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
                None,
            )
            .await?;

        let live = Arc::new(LiveSession {
            session_id: session_id.to_string(),
            external_session_id,
            process,
            mcp_attached,
            agent_info: init.agent_info,
            capabilities: init.capabilities,
            state: Mutex::new(LiveSessionState {
                status: SessionStatus::Idle,
                permission_mode: row.permission_mode,
                cwd: row.cwd.clone(),
                config_options: setup.config_options.clone(),
                modes: setup.modes.clone(),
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
                config_options: setup.config_options,
            });
        }
        if let Some(modes) = setup.modes {
            self.emit(AcpGatewayEvent::ModeUpdated {
                session_id: session_id.to_string(),
                current_mode_id: modes.current_mode_id.clone(),
                modes: Some(modes),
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
                                // Drain any notifications already queued before the RPC result.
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

            // Process exited — clean up live registration if still pointing at this instance.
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
                let merged = {
                    let mut st = live.state.lock().await;
                    merge_tool_call(&mut st.tool_calls, raw)
                };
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
                {
                    let mut st = live.state.lock().await;
                    st.plan = entries.clone();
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
                let modes = {
                    let mut st = live.state.lock().await;
                    st.config_options = options.clone();
                    st.modes.clone()
                };
                let _ = self
                    .storage
                    .update_session_options(&live.session_id, &options, modes.as_ref())
                    .await;
                self.emit(AcpGatewayEvent::ConfigOptionsUpdated {
                    session_id: live.session_id.clone(),
                    config_options: options,
                });
            }
            ParsedSessionUpdate::CurrentModeUpdate(mode_id) => {
                let (options, modes) = {
                    let mut st = live.state.lock().await;
                    if let Some(modes) = &mut st.modes {
                        modes.current_mode_id = mode_id.clone();
                    } else {
                        st.modes = Some(SessionModesState {
                            current_mode_id: mode_id.clone(),
                            available_modes: vec![],
                        });
                    }
                    (st.config_options.clone(), st.modes.clone())
                };
                let _ = self
                    .storage
                    .update_session_options(&live.session_id, &options, modes.as_ref())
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
        let (mode, cwd, turn_id, turn_cancel) = {
            let st = live.state.lock().await;
            (
                st.permission_mode,
                st.cwd.clone(),
                st.active_turn.as_ref().map(|t| t.turn_id.clone()),
                st.active_turn.as_ref().map(|t| t.cancel.clone()),
            )
        };

        // Flush text before recording permission decision in chronological order.
        self.flush_text_buffers(&live, turn_id.as_deref()).await;

        if let Some(decision) = evaluate_auto_permission(mode, &cwd, &permission) {
            let _ = live
                .process
                .rpc
                .respond_ok(req.rpc_id, format_permission_result(&decision));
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

        // Interactive Decision Gate: register pending request, notify UI, wait
        // asynchronously without blocking the session pump.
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
            (
                std::mem::take(&mut st.thought_buf),
                std::mem::take(&mut st.assistant_buf),
            )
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
                    external_session_id: Some(live.external_session_id.clone()),
                    permission_mode: st.permission_mode,
                    attach_mcp: row.attach_mcp,
                    mcp_attached: live.mcp_attached,
                    status: st.status,
                    live: true,
                    pending_permissions_count: st.pending_permissions.len(),
                    last_error: st.last_error.clone().or(row.last_error),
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
                external_session_id: row.external_session_id,
                permission_mode: row.permission_mode,
                attach_mcp: row.attach_mcp,
                mcp_attached: false,
                status: row.status,
                live: false,
                pending_permissions_count: 0,
                last_error: row.last_error,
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
        permission_mode: h.permission_mode,
        attach_mcp: h.attach_mcp,
        enabled: h.enabled,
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
        Some(p) => PathBuf::from(p),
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
    async fn full_turn_with_permission_gate_tool_calls_and_config_option() {
        let dir = tempfile::tempdir().unwrap();
        let storage = AcpStorage::open_in_memory().await.unwrap();
        let manager = AcpManager::new(storage, dir.path().to_path_buf(), None)
            .await
            .unwrap();

        let script = r#"
            IFS= read -r line
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"test-acp","title":"Test Harness","version":"1.0"},"agentCapabilities":{"loadSession":false,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"authMethods":[]}}'
            IFS= read -r line
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ext-1","configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"fast","options":[{"value":"fast","name":"Fast"},{"value":"deep","name":"Deep"}]}]}}'
            IFS= read -r line
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"plan","entries":[{"content":"Run analysis","status":"in_progress","priority":"high"}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"Run pytest","kind":"execute","status":"pending","rawInput":{"command":"pytest"}}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":"perm-1","method":"session/request_permission","params":{"sessionId":"ext-1","toolCall":{"toolCallId":"tc-1","title":"Run pytest","kind":"execute","rawInput":{"command":"pytest"}},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"reject-once","name":"Reject","kind":"reject_once"}]}}'
            IFS= read -r perm_reply
            case "$perm_reply" in *'"optionId":"allow-once"'*) ;; *) exit 2;; esac
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"tc-1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"3 passed"}}]}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"All tests "}}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ext-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"passed."}}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
            IFS= read -r cfg_req
            printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"deep","options":[{"value":"fast","name":"Fast"},{"value":"deep","name":"Deep"}]}]}}'
            IFS= read -r close_req
            printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{}}'
        "#;

        let harness = manager
            .create_harness(&HarnessInput {
                name: "Mock Harness".into(),
                preset: None,
                command: "sh".into(),
                args: vec!["-c".into(), script.into()],
                env: BTreeMap::new(),
                env_remove: vec![],
                default_cwd: None,
                permission_mode: PermissionMode::Ask,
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
                permission_mode: Some(PermissionMode::Ask),
                attach_mcp: Some(false),
            })
            .await
            .unwrap();
        let sid = session.summary.id.clone();

        let mut rx = manager.subscribe();
        let _turn_id = manager
            .send_prompt(&sid, "run the tests".into())
            .await
            .unwrap();

        // Wait for the PermissionRequested event and approve it.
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

        // Wait for TurnFinished.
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

        // Switch config option live.
        let updated_opts = manager
            .set_config_option(&sid, "model".into(), "deep".into())
            .await
            .unwrap();
        assert_eq!(updated_opts[0].current_value, "deep");

        // Inspect persisted detail.
        let detail = manager.get_session(&sid).await.unwrap();
        assert_eq!(detail.summary.status, SessionStatus::Idle);
        assert!(detail.pending_permissions.is_empty());
        assert_eq!(detail.plan.len(), 1);
        assert!(
            detail
                .events
                .iter()
                .any(|e| e.kind == "assistant_message" && e.payload["text"] == "All tests passed.")
        );
        assert!(
            detail
                .events
                .iter()
                .any(|e| e.kind == "tool_call" && e.payload["status"] == "completed")
        );

        manager.stop_session(&sid).await.unwrap();
        let stopped = manager.get_session(&sid).await.unwrap();
        assert_eq!(stopped.summary.status, SessionStatus::Stopped);
        assert!(!stopped.summary.live);
    }
}
