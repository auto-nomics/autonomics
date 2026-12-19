//! Full-duplex stdio JSON-RPC 2.0 ACP process transport + harness probe.
//!
//! Each spawned harness runs in its own Unix process group (`process_group(0)`)
//! with piped stdin/stdout/stderr:
//! - Outbound RPC calls (`initialize`, `session/new`, `session/prompt`,
//!   `session/set_config_option`, `session/set_mode`, `session/close`) can
//!   overlap without blocking stdout parsing.
//! - Inbound notifications (`session/update`) and inbound agent requests
//!   (`session/request_permission`) are dispatched over dedicated channels so
//!   permission approval never deadlocks stdout reading.
//! - Stderr is captured into a bounded ring buffer and optionally streamed live
//!   for UI diagnostics.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio_util::codec::{FramedRead, LinesCodec};
use tokio_util::sync::CancellationToken;

use crate::error::{AcpError, Result};
use crate::protocol::{build_initialize_params, parse_initialize_result};
use crate::types::{HarnessInput, ProbeResult};

/// Maximum JSON-RPC line length accepted on stdout/stdin (16 MiB — covers large
/// file diffs and tool outputs from coding harnesses).
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_STDERR_LINES: usize = 256;
const MAX_STDERR_LINE_BYTES: usize = 2048;
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Inbound JSON-RPC notification from the harness (e.g. `session/update`).
#[derive(Debug, Clone)]
pub struct InboundNotification {
    pub method: String,
    pub params: Value,
}

/// Inbound JSON-RPC request from the harness expecting a reply (e.g.
/// `session/request_permission`).
#[derive(Debug, Clone)]
pub struct InboundRequest {
    pub rpc_id: Value,
    pub cancellation: Option<CancellationToken>,
    pub prompt_in_flight: bool,
    pub method: String,
    pub params: Value,
}

struct PendingRpc {
    reply: oneshot::Sender<Result<Value>>,
    is_prompt: bool,
}

/// Cloneable handle to the JSON-RPC wire of a running ACP harness process.
#[derive(Clone)]
pub struct AcpRpcHandle {
    writer_tx: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<Mutex<HashMap<u64, PendingRpc>>>,
    next_id: Arc<AtomicU64>,
    inbound_questions: Arc<Mutex<HashMap<Value, CancellationToken>>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

impl AcpRpcHandle {
    /// Send a JSON-RPC request and await its `result` (or `error`).
    pub async fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().expect("acp pending lock poisoned");
            pending.insert(
                id,
                PendingRpc {
                    reply: tx,
                    is_prompt: method == "session/prompt",
                },
            );
        }
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        if let Err(err) = self.send_json(&frame) {
            self.pending
                .lock()
                .expect("acp pending lock poisoned")
                .remove(&id);
            return Err(err);
        }

        let response = match timeout {
            Some(dur) => tokio::time::timeout(dur, rx).await.map_err(|_| {
                self.pending
                    .lock()
                    .expect("acp pending lock poisoned")
                    .remove(&id);
                AcpError::Timeout(format!("ACP `{method}` timed out after {}s", dur.as_secs()))
            })?,
            None => rx.await,
        };
        match response {
            Ok(result) => result,
            Err(_) => Err(AcpError::Process(self.disconnect_message(method))),
        }
    }

    /// Send a JSON-RPC notification (no response expected).
    pub fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    /// Send a successful JSON-RPC response to an inbound agent request.
    pub fn respond_ok(&self, rpc_id: Value, result: Value) -> Result<()> {
        self.inbound_questions
            .lock()
            .expect("ACP inbound questions lock poisoned")
            .remove(&rpc_id);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": result,
        }))
    }

    /// Send a JSON-RPC error response to an inbound agent request.
    pub fn respond_error(&self, rpc_id: Value, code: i64, message: &str) -> Result<()> {
        self.inbound_questions
            .lock()
            .expect("ACP inbound questions lock poisoned")
            .remove(&rpc_id);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": { "code": code, "message": message },
        }))
    }

    /// Snapshot the captured stderr lines.
    pub fn stderr_snapshot(&self) -> Vec<String> {
        self.stderr
            .lock()
            .expect("acp stderr lock poisoned")
            .iter()
            .cloned()
            .collect()
    }

    fn disconnect_message(&self, method: &str) -> String {
        let tail = self.stderr_snapshot();
        if tail.is_empty() {
            format!("harness process disconnected while executing `{method}`")
        } else {
            let preview = tail
                .iter()
                .rev()
                .take(4)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join(" | ");
            format!("harness process disconnected during `{method}`: {preview}")
        }
    }

    fn send_json(&self, value: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(value)
            .map_err(|e| AcpError::Protocol(format!("serialize JSON-RPC frame: {e}")))?;
        if line.len() > MAX_FRAME_BYTES {
            return Err(AcpError::Protocol(
                "outgoing ACP frame exceeds maximum size".into(),
            ));
        }
        line.push(b'\n');
        self.writer_tx
            .send(line)
            .map_err(|_| AcpError::Process("harness stdin channel closed".into()))
    }
}

/// Owned running ACP child process paired with its RPC handle and background I/O tasks.
pub struct AcpProcess {
    pub rpc: AcpRpcHandle,
    child: tokio::sync::Mutex<Option<Child>>,
    pid: Option<u32>,
    _io_tasks: Vec<tokio::task::JoinHandle<()>>,
}

/// Channels returned alongside [`AcpProcess::spawn`] for consuming inbound wire traffic.
pub struct AcpProcessChannels {
    pub notifications: mpsc::UnboundedReceiver<InboundNotification>,
    pub requests: mpsc::UnboundedReceiver<InboundRequest>,
}

impl AcpProcess {
    /// Spawn a configured ACP harness in `cwd`.
    pub fn spawn(
        spec: &HarnessInput,
        cwd: &Path,
        stderr_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> Result<(Self, AcpProcessChannels)> {
        if !cwd.exists() || !cwd.is_dir() {
            return Err(AcpError::InvalidConfig(format!(
                "working directory does not exist or is not a directory: {}",
                cwd.display()
            )));
        }
        let extra_dirs = crate::presets::extra_install_dirs_for_preset(spec.preset.as_deref());
        let resolved_cmd = crate::presets::resolve_executable_in_dirs(&spec.command, &extra_dirs)
            .unwrap_or_else(|| crate::presets::expand_tilde(&spec.command));
        let mut command = Command::new(&resolved_cmd);
        command.args(&spec.args);
        for key in &spec.env_remove {
            command.env_remove(key);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        command
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = command.spawn().map_err(|error| {
            AcpError::Process(format!("failed to start `{}`: {error}", spec.command))
        })?;
        let pid = child.id();
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Process("missing harness stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Process("missing harness stdout".into()))?;
        let stderr_pipe = child.stderr.take();

        let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (notif_tx, notif_rx) = mpsc::unbounded_channel::<InboundNotification>();
        let (req_tx, req_rx) = mpsc::unbounded_channel::<InboundRequest>();
        let pending: Arc<Mutex<HashMap<u64, PendingRpc>>> = Arc::new(Mutex::new(HashMap::new()));
        let stderr_buf: Arc<Mutex<VecDeque<String>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(MAX_STDERR_LINES)));

        let mut io_tasks = Vec::new();

        // Writer task
        io_tasks.push(tokio::spawn(async move {
            while let Some(bytes) = writer_rx.recv().await {
                if stdin.write_all(&bytes).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        }));

        // Stderr capture task
        if let Some(stderr_pipe) = stderr_pipe {
            let stderr_store = Arc::clone(&stderr_buf);
            io_tasks.push(tokio::spawn(async move {
                let mut reader = BufReader::new(stderr_pipe).lines();
                while let Ok(Some(mut line)) = reader.next_line().await {
                    if line.len() > MAX_STDERR_LINE_BYTES {
                        let mut cut = MAX_STDERR_LINE_BYTES;
                        while cut > 0 && !line.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        line.truncate(cut);
                        line.push_str("...");
                    }
                    {
                        let mut guard = stderr_store.lock().expect("acp stderr lock poisoned");
                        if guard.len() >= MAX_STDERR_LINES {
                            guard.pop_front();
                        }
                        guard.push_back(line.clone());
                    }
                    if let Some(tx) = &stderr_tx {
                        let _ = tx.send(line);
                    }
                }
            }));
        }

        // Stdout JSON-RPC reader task
        let inbound_questions = Arc::new(Mutex::new(HashMap::<Value, CancellationToken>::new()));
        let questions_reader = Arc::clone(&inbound_questions);
        let pending_reader = Arc::clone(&pending);
        let stderr_reader = Arc::clone(&stderr_buf);
        io_tasks.push(tokio::spawn(async move {
            let mut framed =
                FramedRead::new(stdout, LinesCodec::new_with_max_length(MAX_FRAME_BYTES));
            while let Some(line_res) = framed.next().await {
                let line = match line_res {
                    Ok(line) => line,
                    Err(err) => {
                        tracing::warn!(error = %err, "ACP stdout framing error");
                        break;
                    }
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let message: Value = match serde_json::from_str(trimmed) {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::debug!(error = %err, "ignoring non-JSON line on ACP stdout");
                        continue;
                    }
                };

                if let Some(method) = message.get("method").and_then(Value::as_str) {
                    let params = message.get("params").cloned().unwrap_or(Value::Null);
                    if let Some(rpc_id) = message.get("id").cloned() {
                        let cancellation =
                            crate::question::QuestionProtocol::detect(method, &params).map(|_| {
                                let token = CancellationToken::new();
                                questions_reader
                                    .lock()
                                    .expect("ACP inbound questions lock poisoned")
                                    .insert(rpc_id.clone(), token.clone());
                                token
                            });
                        // Capture the prompt boundary on the wire. The manager may still be
                        // flushing the foreground turn when this question reaches its pump.
                        let prompt_in_flight = cancellation.is_some()
                            && pending_reader
                                .lock()
                                .expect("acp pending lock poisoned")
                                .values()
                                .any(|pending| pending.is_prompt && !pending.reply.is_closed());
                        let _ = req_tx.send(InboundRequest {
                            rpc_id,
                            cancellation,
                            prompt_in_flight,
                            method: method.to_string(),
                            params,
                        });
                    } else if method == "$/cancel_request" {
                        if let Some(token) = questions_reader
                            .lock()
                            .expect("ACP inbound questions lock poisoned")
                            .remove(&params["requestId"])
                        {
                            token.cancel();
                        }
                    } else {
                        let _ = notif_tx.send(InboundNotification {
                            method: method.to_string(),
                            params,
                        });
                    }
                } else if let Some(id) = message.get("id").and_then(Value::as_u64) {
                    let waiter = pending_reader
                        .lock()
                        .expect("acp pending lock poisoned")
                        .remove(&id);
                    if let Some(waiter) = waiter {
                        let outcome = if let Some(error) = message.get("error") {
                            Err(AcpError::Protocol(format_rpc_error(error)))
                        } else if let Some(result) = message.get("result") {
                            Ok(result.clone())
                        } else {
                            Err(AcpError::Protocol("ACP response missing `result`".into()))
                        };
                        let _ = waiter.reply.send(outcome);
                    }
                }
            }

            for (_, token) in questions_reader
                .lock()
                .expect("ACP inbound questions lock poisoned")
                .drain()
            {
                token.cancel();
            }

            // Fail any outstanding waiters when stdout closes.
            let tail = {
                let guard = stderr_reader.lock().expect("acp stderr lock poisoned");
                guard
                    .iter()
                    .rev()
                    .take(4)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            let msg = if tail.is_empty() {
                "harness process exited unexpectedly".to_string()
            } else {
                format!("harness process exited unexpectedly: {tail}")
            };
            let drained: Vec<_> = pending_reader
                .lock()
                .expect("acp pending lock poisoned")
                .drain()
                .map(|(_, waiter)| waiter.reply)
                .collect();
            for tx in drained {
                let _ = tx.send(Err(AcpError::Process(msg.clone())));
            }
        }));

        let rpc = AcpRpcHandle {
            writer_tx,
            pending,
            inbound_questions,
            next_id: Arc::new(AtomicU64::new(0)),
            stderr: stderr_buf,
        };
        Ok((
            Self {
                rpc,
                child: tokio::sync::Mutex::new(Some(child)),
                pid,
                _io_tasks: io_tasks,
            },
            AcpProcessChannels {
                notifications: notif_rx,
                requests: req_rx,
            },
        ))
    }

    /// Gracefully close an active external session (best effort) and terminate
    /// the entire process group without leaving orphan child processes.
    pub async fn shutdown(&self, external_session_id: Option<&str>, supports_close: bool) {
        if supports_close && let Some(ext_id) = external_session_id {
            let _ = self
                .rpc
                .call(
                    "session/close",
                    json!({ "sessionId": ext_id }),
                    Some(Duration::from_secs(2)),
                )
                .await;
        }
        let mut child_guard = self.child.lock().await;
        if let Some(mut child) = child_guard.take() {
            #[cfg(unix)]
            if let Some(pid) = self.pid {
                // SAFETY: sending SIGTERM to the isolated process group we
                // created with `process_group(0)`.
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
            if tokio::time::timeout(Duration::from_millis(800), child.wait())
                .await
                .is_err()
            {
                #[cfg(unix)]
                if let Some(pid) = self.pid {
                    // SAFETY: force-terminating the isolated process group
                    // after SIGTERM grace elapsed.
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGKILL);
                    }
                }
                let _ = child.kill().await;
                let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
            }
        }
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: best-effort cleanup of the isolated process group on drop.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

/// Extract human-readable detail from a JSON-RPC `error.data` payload.
fn extract_rpc_error_detail(data: Option<&Value>) -> Option<String> {
    const MAX_DETAIL_CHARS: usize = 512;
    let data = data?;
    let raw = match data {
        Value::Null => return None,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.to_string()
        }
        Value::Object(map) => {
            if map.is_empty() {
                return None;
            }
            for key in ["details", "detail", "message", "error"] {
                if let Some(text) = map
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(truncate_chars(text, MAX_DETAIL_CHARS));
                }
            }
            serde_json::to_string(data).ok()?
        }
        Value::Array(items) if items.is_empty() => return None,
        other => serde_json::to_string(other).ok()?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, MAX_DETAIL_CHARS))
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn format_rpc_error(error: &Value) -> String {
    let code = error.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let msg = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("harness returned an RPC error");
    match extract_rpc_error_detail(error.get("data")) {
        Some(detail) if !msg.contains(&detail) => format!("{msg}: {detail} (code {code})"),
        _ => format!("{msg} (code {code})"),
    }
}

/// Probe a harness specification by running an ACP v1 `initialize` handshake
/// and tearing down the process cleanly.
pub async fn probe_harness(spec: &HarnessInput) -> ProbeResult {
    probe_harness_with_timeout(spec, PROBE_TIMEOUT).await
}

pub(crate) async fn probe_harness_with_timeout(
    spec: &HarnessInput,
    timeout: Duration,
) -> ProbeResult {
    let started = Instant::now();
    let cwd = spec
        .default_cwd
        .as_deref()
        .map(Path::new)
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir()));

    let (process, _channels) = match AcpProcess::spawn(spec, &cwd, None) {
        Ok(pair) => pair,
        Err(err) => {
            return ProbeResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                protocol_version: None,
                agent_info: None,
                capabilities: None,
                auth_methods: vec![],
                stderr: vec![],
                error: Some(err.to_string()),
            };
        }
    };

    let init_res = process
        .rpc
        .call("initialize", build_initialize_params(), Some(timeout))
        .await;
    // Allow a short moment for any trailing stderr diagnostics on failure.
    if init_res.is_err() {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let stderr = process.rpc.stderr_snapshot();
    process.shutdown(None, false).await;
    let latency_ms = started.elapsed().as_millis() as u64;

    match init_res {
        Ok(val) => match parse_initialize_result(&val) {
            Some(outcome) if outcome.protocol_version == 1 => ProbeResult {
                ok: true,
                latency_ms,
                protocol_version: Some(outcome.protocol_version),
                agent_info: outcome.agent_info,
                capabilities: Some(outcome.capabilities),
                auth_methods: outcome.auth_methods,
                stderr,
                error: None,
            },
            Some(outcome) => ProbeResult {
                ok: false,
                latency_ms,
                protocol_version: Some(outcome.protocol_version),
                agent_info: outcome.agent_info,
                capabilities: Some(outcome.capabilities),
                auth_methods: outcome.auth_methods,
                stderr,
                error: Some(format!(
                    "unsupported ACP protocol version {}; expected v1",
                    outcome.protocol_version
                )),
            },
            None => ProbeResult {
                ok: false,
                latency_ms,
                protocol_version: None,
                agent_info: None,
                capabilities: None,
                auth_methods: vec![],
                stderr,
                error: Some("harness `initialize` response missing protocolVersion".into()),
            },
        },
        Err(err) => ProbeResult {
            ok: false,
            latency_ms,
            protocol_version: None,
            agent_info: None,
            capabilities: None,
            auth_methods: vec![],
            stderr,
            error: Some(err.to_string()),
        },
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn probe_captures_capabilities_and_stderr() {
        let spec = HarnessInput {
            name: "mock".into(),
            preset: None,
            command: "sh".into(),
            args: vec![
                "-c".into(),
                r#"
                    echo "harness starting on stderr" >&2
                    IFS= read -r line
                    printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"mock-acp","title":"Mock Harness","version":"1.2.3"},"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"promptCapabilities":{"image":true},"sessionCapabilities":{"resume":{},"close":{}}},"authMethods":[]}}'
                "#
                .into(),
            ],
            env: BTreeMap::new(),
            env_remove: vec![],
            default_cwd: None,
            auth_method: None,
            permission_mode: crate::types::PermissionMode::Ask,
            description: None,
            tags: vec![],
            attach_mcp: true,
            mcp_access: crate::types::McpAccessMode::ReadOnly,
            enabled: true,
        };
        let res = probe_harness(&spec).await;
        assert!(res.ok, "probe failed: {:?}", res.error);
        assert_eq!(res.protocol_version, Some(1));
        assert_eq!(
            res.agent_info.as_ref().unwrap().title.as_deref(),
            Some("Mock Harness")
        );
        let caps = res.capabilities.unwrap();
        assert!(caps.load_session);
        assert!(caps.resume_session);
        assert!(caps.mcp_http);
        assert!(res.stderr.iter().any(|l| l.contains("harness starting")));
    }

    #[tokio::test]
    async fn probe_reports_missing_binary_cleanly() {
        let spec = HarnessInput {
            name: "missing".into(),
            preset: None,
            command: "definitely-missing-acp-binary-9999".into(),
            args: vec![],
            env: BTreeMap::new(),
            env_remove: vec![],
            default_cwd: None,
            auth_method: None,
            permission_mode: crate::types::PermissionMode::Ask,
            description: None,
            tags: vec![],
            attach_mcp: false,
            mcp_access: crate::types::McpAccessMode::ReadOnly,
            enabled: true,
        };
        let res = probe_harness(&spec).await;
        assert!(!res.ok);
        assert!(res.error.is_some());
    }

    #[tokio::test]
    #[ignore = "requires claude-agent-acp installed on PATH"]
    async fn probe_live_claude_agent_acp() {
        let preset = crate::presets::builtin_presets()
            .into_iter()
            .find(|p| p.id == "claude-code")
            .unwrap();
        let spec = crate::presets::preset_to_harness_input(&preset, false);
        let res = probe_harness(&spec).await;
        assert!(
            res.ok,
            "live probe failed: {:?} stderr={:?}",
            res.error, res.stderr
        );
        assert_eq!(res.protocol_version, Some(1));
        assert!(res.agent_info.is_some());
    }

    #[tokio::test]
    #[ignore = "requires Google Antigravity CLI (agy) installed locally"]
    async fn probe_live_antigravity_acp() {
        let preset = crate::presets::builtin_presets()
            .into_iter()
            .find(|p| p.id == "antigravity")
            .unwrap();
        let spec = crate::presets::preset_to_harness_input(&preset, false);
        let res = probe_harness(&spec).await;
        assert!(
            res.ok,
            "live agy probe failed: {:?} stderr={:?}",
            res.error, res.stderr
        );
        assert_eq!(res.protocol_version, Some(1));
        assert!(res.capabilities.unwrap().mcp_http);
        assert!(!res.auth_methods.is_empty());
    }

    #[tokio::test]
    #[ignore = "requires Freehand CLI (`freehand`) installed locally"]
    async fn probe_live_freehand_acp() {
        let preset = crate::presets::builtin_presets()
            .into_iter()
            .find(|p| p.id == "freehand")
            .unwrap();
        let spec = crate::presets::preset_to_harness_input(&preset, false);
        let res = probe_harness(&spec).await;
        assert!(
            res.ok,
            "live freehand probe failed: {:?} stderr={:?}",
            res.error, res.stderr
        );
        assert_eq!(res.protocol_version, Some(1));
        assert_eq!(
            res.agent_info.as_ref().map(|info| info.name.as_str()),
            Some("freehand")
        );
        let caps = res.capabilities.unwrap();
        assert!(caps.load_session);
        assert!(caps.mcp_http);
        assert!(!caps.mcp_sse);
    }

    #[test]
    fn format_rpc_error_includes_structured_data_details() {
        assert_eq!(
            format_rpc_error(&json!({
                "code": -32603,
                "message": "Internal error",
                "data": { "details": "mcp-client(autonomics): initial connection failed" }
            })),
            "Internal error: mcp-client(autonomics): initial connection failed (code -32603)"
        );
        assert_eq!(
            format_rpc_error(&json!({
                "code": -32000,
                "message": "Authentication required",
                "data": {}
            })),
            "Authentication required (code -32000)"
        );
        assert_eq!(
            format_rpc_error(&json!({
                "code": -32602,
                "message": "Invalid params",
                "data": "cwd must be absolute"
            })),
            "Invalid params: cwd must be absolute (code -32602)"
        );
    }
}
