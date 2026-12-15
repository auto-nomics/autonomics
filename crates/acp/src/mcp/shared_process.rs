//! A host-list command server that Autonomics runs once on the host for every
//! session that uses it (Orca `mcp-servers/shared-process`).
//!
//! Autonomics is the child's only MCP client; each harness's MCP session over
//! the relay gets its own server end that answers `initialize` from the
//! child's own and passes every other request and notification through. A
//! child runs while some session uses it, starts again when its command,
//! args or env change, and stops once nothing uses it, it stops being
//! shared, or it is removed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::Digest;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, Notify, oneshot};
use tokio_util::sync::CancellationToken;

use crate::error::{AcpError, Result};
use crate::mcp::normalize::normalize_tools_list_result;
use crate::mcp::relay::{RelayMethod, RelayReply, RelayRequest, rpc_error, rpc_ok};
use crate::storage::HostMcpRecord;

/// `npx -y` fetches the package on its first run.
const START_TIMEOUT: Duration = Duration::from_secs(120);
/// Each harness keeps its own (shorter) limit; this only stops a call nobody
/// is waiting on any more.
const CALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const STOP_GRACE: Duration = Duration::from_secs(2);
/// A session that keeps no event stream open counts as gone after this long
/// without a request.
const SESSION_IDLE: Duration = Duration::from_secs(15 * 60);
const MAX_SESSIONS: usize = 256;
/// A start that failed is answered as failed for this long, so agents
/// retrying cannot spawn in a loop.
const FAILED_START: Duration = Duration::from_secs(10);
/// How long a new child waits for the one it replaces to exit (its port, its lock).
const REPLACED_EXIT: Duration = Duration::from_secs(5);
const REAP_INTERVAL: Duration = Duration::from_secs(60);
/// One message past this would end the server for every harness using it.
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const STDERR_BUDGET: usize = 4 * 1024;

/// What starts the child: an absolute program, its args and env, run in `cwd`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedMcpLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub cwd: PathBuf,
}

/// What the harness runs on this host, for resolving a server's command.
#[derive(Debug, Clone, Default)]
pub struct HostEnvironment {
    /// The daemon's own environment, which the child inherits.
    pub inherited: std::collections::BTreeMap<String, String>,
    pub home_dir: Option<PathBuf>,
}

/// Environment variables that name Autonomics's own plumbing and must not
/// reach a server it starts for a harness.
const IDENTITY_ENV: &[&str] = &[
    "AUTONOMICS_STRUCTURED_SESSION",
    "AUTONOMICS_ACP_DIRECT_MCP_AGENT",
    crate::mcp::file_entry::INSTANCE_ENV,
];
const IDENTITY_ENV_PREFIX: &str = crate::mcp::file_entry::MCP_STDIO_TARGET_ENV;

fn drop_inherited_identity_env(env: &mut std::collections::BTreeMap<String, String>) {
    env.retain(|key, _| {
        let upper = key.to_ascii_uppercase();
        !IDENTITY_ENV.iter().any(|name| upper == *name) && !upper.starts_with(IDENTITY_ENV_PREFIX)
    });
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
    }
}

/// Resolve a bare command on the child's own `PATH` (each relative entry read
/// from `cwd`), with `~/` and relative paths read from `cwd`.
pub fn resolve_launch_program(
    command: &str,
    env: &std::collections::BTreeMap<String, String>,
    cwd: &Path,
    home_dir: Option<&Path>,
) -> Option<PathBuf> {
    let expanded = if let Some(rest) = command.strip_prefix("~/") {
        home_dir.map(|home| home.join(rest))?
    } else {
        PathBuf::from(command)
    };
    if expanded.components().count() > 1 || expanded.is_absolute() {
        let resolved = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        return is_executable_file(&resolved).then_some(resolved);
    }
    let name = expanded.file_name()?.to_string_lossy().into_owned();
    let path_key = env
        .keys()
        .find(|key| key.eq_ignore_ascii_case("PATH"))
        .cloned()?;
    for dir in env
        .get(&path_key)
        .map(|value| value.split(':').map(PathBuf::from).collect::<Vec<_>>())
        .unwrap_or_default()
    {
        let dir = if dir.is_absolute() {
            dir
        } else {
            cwd.join(dir)
        };
        let candidate = dir.join(&name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// The environment a shared server runs with: the daemon's own, with the
/// server's env over it, and none of Autonomics's identity in it (it serves
/// every session, so it carries none's).
pub fn prepare_mcp_command_launch(
    server: &HostMcpRecord,
    host: &HostEnvironment,
) -> Result<SharedMcpLaunch> {
    let cwd = host
        .home_dir
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let mut env = host.inherited.clone();
    drop_inherited_identity_env(&mut env);
    // Case-insensitive on Windows, so the server's `Path` replaces the inherited `PATH`.
    for (key, value) in &server.env {
        if cfg!(windows)
            && let Some(existing) = env
                .keys()
                .find(|name| name.eq_ignore_ascii_case(key))
                .cloned()
        {
            env.remove(&existing);
        }
        env.insert(key.clone(), value.clone());
    }
    let command = server.command.clone().unwrap_or_default();
    let program = resolve_launch_program(&command, &env, &cwd, host.home_dir.as_deref())
        .ok_or_else(|| AcpError::Process(format!("{command} wasn't found on this computer")))?;
    Ok(SharedMcpLaunch {
        program,
        args: server.args.clone(),
        env,
        cwd,
    })
}

/// What names a shared server: its command, args and env. A change starts a
/// new child.
pub fn launch_fingerprint(server: &HostMcpRecord) -> String {
    let digest = sha2::Sha256::digest(
        serde_json::to_string(&json!([
            server.command.clone().unwrap_or_default(),
            server.args,
            server.env
        ]))
        .unwrap_or_default()
        .as_bytes(),
    );
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// ─── The child's stdio JSON-RPC ────────────────────────────────────────────

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

/// A child speaking newline-delimited JSON-RPC 2.0 on stdio.
struct ChildJsonRpc {
    stdin: Mutex<tokio::process::ChildStdin>,
    pending: Pending,
    next_id: AtomicU64,
    pid: Option<u32>,
    /// Set once the child's stdout ended or it was stopped.
    closed: CancellationToken,
    stderr_tail: Arc<Mutex<Vec<String>>>,
}

impl ChildJsonRpc {
    fn spawn(launch: &SharedMcpLaunch) -> Result<Arc<Self>> {
        let mut command = tokio::process::Command::new(&launch.program);
        command
            .args(&launch.args)
            .current_dir(&launch.cwd)
            .env_clear()
            .envs(&launch.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().map_err(|error| {
            AcpError::Process(format!(
                "failed to start `{}`: {error}",
                launch.program.display()
            ))
        })?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Process("missing stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Process("missing stdout".into()))?;
        let stderr = child.stderr.take();
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let closed = CancellationToken::new();
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));

        // The child's exit is what ends it: keep the handle and signal `closed`.
        let reader_pending = Arc::clone(&pending);
        let reader_tail = Arc::clone(&stderr_tail);
        let reader_closed = closed.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) if line.len() <= MAX_FRAME_BYTES => {
                        // A line that isn't JSON-RPC (a server logging to
                        // stdout) is skipped, as agents skip it.
                        let Ok(message) = serde_json::from_str::<Value>(&line) else {
                            continue;
                        };
                        let Some(id) = message.get("id").cloned() else {
                            continue;
                        };
                        let Some(number) = id.as_u64() else {
                            continue;
                        };
                        let waiter = reader_pending
                            .lock()
                            .await
                            .remove(&number)
                            .filter(|_| message.get("method").is_none());
                        if let Some(waiter) = waiter {
                            let outcome = match message.get("error") {
                                Some(error) => Err(AcpError::Protocol(format!(
                                    "{} (code {})",
                                    error
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("MCP server error"),
                                    error.get("code").and_then(Value::as_i64).unwrap_or(-1)
                                ))),
                                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                            };
                            let _ = waiter.send(outcome);
                        }
                    }
                    Ok(Some(_)) => {
                        // An oversized message is not one the SDK can read back.
                        break;
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            reader_closed.cancel();
            let drained: Vec<_> = reader_pending
                .lock()
                .await
                .drain()
                .map(|(_, tx)| tx)
                .collect();
            let tail = {
                let guard = reader_tail.lock().await;
                guard
                    .iter()
                    .rev()
                    .take(2)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            for tx in drained {
                let _ = tx.send(Err(AcpError::Process(format!(
                    "the server's process has ended{tail}",
                    tail = if tail.is_empty() {
                        String::new()
                    } else {
                        format!(": {tail}")
                    }
                ))));
            }
        });
        // The first few KiB of what the child writes to stderr, as warnings.
        if let Some(stderr) = stderr {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                let mut budget = STDERR_BUDGET;
                while let Ok(Some(line)) = lines.next_line().await {
                    if budget == 0 {
                        break;
                    }
                    budget = budget.saturating_sub(line.len());
                    tracing::warn!(target: "acp_mcp", "{line}");
                    let mut tail = tail.lock().await;
                    if tail.len() >= 4 {
                        tail.remove(0);
                    }
                    tail.push(line.chars().take(512).collect());
                }
            });
        }
        // Reap the child when it exits.
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(Arc::new(Self {
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(0),
            pid,
            closed,
            stderr_tail,
        }))
    }

    async fn send(&self, frame: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(frame)
            .map_err(|e| AcpError::Protocol(format!("serialize MCP frame: {e}")))?;
        if line.len() > MAX_FRAME_BYTES {
            return Err(AcpError::Protocol("MCP frame too large".into()));
        }
        line.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(&line)
            .await
            .map_err(|e| AcpError::Process(format!("the server's process has ended: {e}")))
    }

    async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if let Err(error) = self
            .send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await
        {
            self.pending.lock().await.remove(&id);
            return Err(error);
        }
        let answer = tokio::select! {
            answer = rx => answer.unwrap_or_else(|_| Err(AcpError::Process("the server's process has ended".into()))),
            _ = self.closed.cancelled() => Err(AcpError::Process("the server's process has ended".into())),
            _ = tokio::time::sleep(timeout) => {
                self.pending.lock().await.remove(&id);
                Err(AcpError::Timeout(format!("{method} timed out")))
            }
        };
        answer
    }

    fn stderr_tail(&self) -> Vec<String> {
        self.stderr_tail
            .try_lock()
            .map(|tail| tail.clone())
            .unwrap_or_default()
    }
}

// ─── One shared server ─────────────────────────────────────────────────────

#[derive(Debug)]
struct AgentSession {
    last_request: Instant,
}

/// Why a shared server could not answer.
#[derive(Debug)]
pub enum SharedMcpError {
    /// The child could not be started, or did not answer `initialize`.
    StartFailed(String),
    /// It stopped: a session's server end is gone, and a new session must try
    /// again with a new child.
    Stopped,
}

/// One command server Autonomics runs once on the host.
pub struct SharedMcpProcess {
    pub name: String,
    /// The command, args and env it was started with; a change starts a new one.
    pub fingerprint: String,
    child: Mutex<Option<Arc<ChildJsonRpc>>>,
    /// The child's answer to Autonomics's `initialize`, which every session is
    /// introduced with.
    initialize: Mutex<Option<Value>>,
    sessions: Mutex<HashMap<String, AgentSession>>,
    /// Initializes waiting for the child; it is not stopped as unused while one does.
    waiting: Mutex<usize>,
    /// Held from deciding the child is unused until it has stopped, and
    /// from inserting a session until the bookkeeping is done, so a session
    /// can never land on a child that is being stopped.
    usage: Mutex<()>,
    stopped: AtomicBool,
    ready: Notify,
    /// Set with a plain lock: read from synchronous callers too.
    start_failure: std::sync::Mutex<Option<String>>,
    /// Settles once the child has exited, or at once if it never started one.
    exited: CancellationToken,
    /// How long the child gets to answer `initialize`.
    start_timeout: Duration,
}

impl SharedMcpProcess {
    fn new(name: &str, fingerprint: String) -> Self {
        Self {
            name: name.to_string(),
            fingerprint,
            child: Mutex::new(None),
            initialize: Mutex::new(None),
            sessions: Mutex::new(HashMap::new()),
            waiting: Mutex::new(0),
            usage: Mutex::new(()),
            stopped: AtomicBool::new(false),
            ready: Notify::new(),
            start_failure: std::sync::Mutex::new(None),
            exited: CancellationToken::new(),
            start_timeout: START_TIMEOUT,
        }
    }

    /// Start the child and initialize it.
    pub fn start(name: &str, fingerprint: String, launch: SharedMcpLaunch) -> Arc<Self> {
        Self::start_with_timeout(name, fingerprint, launch, START_TIMEOUT)
    }

    fn start_with_timeout(
        name: &str,
        fingerprint: String,
        launch: SharedMcpLaunch,
        start_timeout: Duration,
    ) -> Arc<Self> {
        let mut process = Self::new(name, fingerprint);
        process.start_timeout = start_timeout;
        let process = Arc::new(process);
        let task = Arc::clone(&process);
        tokio::spawn(async move { task.start_child(launch).await });
        process
    }

    /// A server whose command could not even be prepared: every request is
    /// answered as failed until the pool replaces it.
    pub fn start_failed(name: &str, fingerprint: String, reason: String) -> Arc<Self> {
        let process = Arc::new(Self::new(name, fingerprint));
        *process
            .start_failure
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(reason);
        process
    }

    async fn start_child(self: Arc<Self>, launch: SharedMcpLaunch) {
        let outcome: Result<Value> = async {
            let child = ChildJsonRpc::spawn(&launch)?;
            *self.child.lock().await = Some(Arc::clone(&child));
            let closed = child.closed.clone();
            let exited = self.exited.clone();
            let process = Arc::clone(&self);
            tokio::spawn(async move {
                closed.cancelled().await;
                process.child_ended();
                exited.cancel();
            });
            let initialized = match tokio::time::timeout(
                self.start_timeout,
                child.call(
                    "initialize",
                    json!({
                        "protocolVersion": crate::mcp::oauth::PROTOCOL_VERSION,
                        "capabilities": {},
                        "clientInfo": { "name": "autonomics", "version": env!("CARGO_PKG_VERSION") }
                    }),
                    START_TIMEOUT,
                ),
            )
            .await
            {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    return Err(AcpError::Timeout(
                        "the server did not answer initialize in time".into(),
                    ));
                }
            };
            // The initialized notification completes the handshake.
            let _ = child
                .send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
                .await;
            Ok(initialized)
        }
        .await;
        match outcome {
            Ok(result) => *self.initialize.lock().await = Some(result),
            Err(error) => {
                if !self.stopped.load(Ordering::SeqCst) {
                    let stderr = self
                        .child
                        .lock()
                        .await
                        .as_ref()
                        .map(|child| child.stderr_tail().join(" | "))
                        .unwrap_or_default();
                    let reason = format!(
                        "{}'s shared process couldn't start: {error}{}",
                        self.name,
                        if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(" ({stderr})")
                        }
                    );
                    tracing::warn!(target: "acp_mcp", "{reason}");
                    *self.start_failure.lock().unwrap_or_else(|p| p.into_inner()) = Some(reason);
                }
                self.stop(false).await;
            }
        }
        self.ready.notify_waiters();
    }

    /// The child's stdout ended. That usually stops it just before; if not,
    /// this was not Autonomics's request.
    fn child_ended(&self) {
        if !self.stopped.swap(true, Ordering::SeqCst) {
            tracing::warn!(target: "acp_mcp", "{}'s shared process exited", self.name);
        }
        self.ready.notify_waiters();
    }

    /// End every session's server end and the child; `now` kills it at once
    /// (Autonomics is quitting).
    pub async fn stop(&self, now: bool) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        self.sessions.lock().await.clear();
        let child = self.child.lock().await.take();
        if let Some(child) = child {
            child.closed.cancel();
            // The whole tree, even once the root exited: a wrapper such as
            // `npx` can leave its server behind. The child runs in its own
            // process group, created for it with `process_group(0)`.
            #[cfg(unix)]
            if let Some(pid) = child.pid {
                // SAFETY: signalling that isolated process group.
                unsafe {
                    libc::kill(
                        -(pid as i32),
                        if now { libc::SIGKILL } else { libc::SIGTERM },
                    );
                }
                if !now {
                    tokio::spawn(async move {
                        tokio::time::sleep(STOP_GRACE).await;
                        // SAFETY: force-terminating the same isolated group
                        // after its grace elapsed.
                        unsafe {
                            libc::kill(-(pid as i32), libc::SIGKILL);
                        }
                    });
                }
            }
        }
        self.exited.cancel();
        self.ready.notify_waiters();
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Its launch could not be prepared, or its child never answered.
    pub fn start_failure(&self) -> Option<String> {
        self.start_failure
            .lock()
            .ok()
            .and_then(|failure| failure.clone())
    }

    /// The last session ended and nothing waits on a start: nothing else uses
    /// the child, so it stops now. The caller holds `usage`.
    async fn stop_if_unused_holding(&self) {
        if !self.sessions.lock().await.is_empty()
            || *self.waiting.lock().await != 0
            || self.initialize.lock().await.is_none()
        {
            return;
        }
        self.stop(false).await;
    }

    /// One request a session made to this server.
    pub async fn handle(
        &self,
        request: &RelayRequest,
        normalize: bool,
    ) -> std::result::Result<RelayReply, SharedMcpError> {
        if let Some(session_id) = &request.mcp_session_id {
            let mut sessions = self.sessions.lock().await;
            let Some(session) = sessions.get_mut(session_id) else {
                return Ok(RelayReply::session_gone());
            };
            session.last_request = Instant::now();
            if request.method == RelayMethod::Delete {
                sessions.remove(session_id);
                drop(sessions);
                let _usage = self.usage.lock().await;
                self.stop_if_unused_holding().await;
                return Ok(RelayReply::no_content());
            }
            if request.method != RelayMethod::Post {
                return Ok(RelayReply::method_not_allowed());
            }
            return self.serve(request, normalize).await;
        }
        if request.method != RelayMethod::Post || !is_initialize_request(&request.body) {
            return Ok(RelayReply::no_session());
        }
        if let Some(reason) = self.start_failure() {
            return Err(SharedMcpError::StartFailed(reason));
        }
        if self.is_stopped() {
            return Err(SharedMcpError::Stopped);
        }
        // Counted from before the wait, so the last other session ending
        // meanwhile cannot stop the child.
        *self.waiting.lock().await += 1;
        if self.initialize.lock().await.is_none() {
            let ready = self.ready.notified();
            tokio::select! {
                _ = ready => {}
                _ = self.exited.cancelled() => {}
            }
        }
        let session_id = uuid::Uuid::new_v4().to_string();
        let _usage = self.usage.lock().await;
        *self.waiting.lock().await -= 1;
        // A child that stopped while this waited is replaced by the caller's
        // next try.
        if let Some(reason) = self.start_failure() {
            return Err(SharedMcpError::StartFailed(reason));
        }
        let Some(initialize) = self.initialize.lock().await.clone() else {
            return Err(SharedMcpError::Stopped);
        };
        if self.is_stopped() {
            return Err(SharedMcpError::Stopped);
        }
        {
            let mut sessions = self.sessions.lock().await;
            sessions.insert(
                session_id.clone(),
                AgentSession {
                    last_request: Instant::now(),
                },
            );
            // Past the cap, the oldest sessions end; their agents start over
            // if they come back.
            let excess = sessions.len().saturating_sub(MAX_SESSIONS);
            if excess > 0 {
                let mut oldest: Vec<(Instant, String)> = sessions
                    .iter()
                    .filter(|(id, _)| id.as_str() != session_id)
                    .map(|(id, session)| (session.last_request, id.clone()))
                    .collect();
                oldest.sort();
                oldest.into_iter().take(excess).for_each(|(_, id)| {
                    sessions.remove(&id);
                });
            }
        }
        // Answer the handshake from the child's own initialize result.
        let mut reply = answer_initialize(&initialize, &request.body, normalize);
        reply
            .headers
            .push(("mcp-session-id".to_string(), session_id));
        Ok(reply)
    }

    /// Answer the requests of a session whose handshake is done, by passing
    /// them to the child as Autonomics's own.
    async fn serve(
        &self,
        request: &RelayRequest,
        normalize: bool,
    ) -> std::result::Result<RelayReply, SharedMcpError> {
        let Some(body) = request.body.as_deref() else {
            return Ok(RelayReply::parse_error());
        };
        let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
            return Ok(RelayReply::parse_error());
        };
        let child = self
            .child
            .lock()
            .await
            .clone()
            .filter(|_| !self.is_stopped())
            .ok_or(SharedMcpError::Stopped)?;
        let mut responses = Vec::new();
        for message in messages_of(&parsed) {
            if let Some(response) = serve_message(&child, &message, normalize).await {
                match response {
                    Ok(response) => responses.push(response),
                    Err(()) => return Err(SharedMcpError::Stopped),
                }
            }
        }
        Ok(reply_of(&parsed, responses))
    }
}

/// The messages of a JSON-RPC body: a batch, or one.
fn messages_of(parsed: &Value) -> Vec<Value> {
    parsed
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![parsed.clone()])
}

/// Relay the bodies of `parsed`, each a single message, as the reply is shaped.
fn reply_of(parsed: &Value, responses: Vec<Value>) -> RelayReply {
    match (responses.len(), parsed.is_array()) {
        (0, _) => RelayReply::accepted(),
        (1, false) => RelayReply::json(serde_json::to_vec(&responses[0]).unwrap_or_default()),
        _ => RelayReply::json(serde_json::to_vec(&responses).unwrap_or_default()),
    }
}

/// Answer one message of an initialized session; `Err(())` when the child is
/// gone and the session with it.
async fn serve_message(
    child: &Arc<ChildJsonRpc>,
    message: &Value,
    normalize: bool,
) -> Option<std::result::Result<Value, ()>> {
    let method = message.get("method").and_then(Value::as_str)?;
    let id = message.get("id").cloned()?;
    if method == "ping" {
        return Some(Ok(rpc_ok(id, json!({}))));
    }
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match child.call(method, params, CALL_TIMEOUT).await {
        Ok(result) => {
            let result = if normalize && method == "tools/list" {
                normalize_tools_list_result(&result).unwrap_or(result)
            } else {
                result
            };
            Some(Ok(rpc_ok(id, result)))
        }
        // Its server end is gone: the harness starts over.
        Err(error) if child.closed.is_cancelled() => {
            let _ = error;
            Some(Err(()))
        }
        Err(error) => Some(Ok(rpc_error(
            id,
            -32000,
            &format!("the shared server did not answer: {error}"),
        ))),
    }
}

/// Whether a POST body is an MCP `initialize` request.
pub fn is_initialize_request(body: &Option<Vec<u8>>) -> bool {
    let Some(body) = body else {
        return false;
    };
    match serde_json::from_slice::<Value>(body) {
        Ok(parsed) => messages_of(&parsed).iter().any(is_initialize_message),
        Err(_) => false,
    }
}

fn is_initialize_message(message: &Value) -> bool {
    message.get("method").and_then(Value::as_str) == Some("initialize")
        && message.get("id").is_some()
}

/// Answer a body's `initialize` requests from the child's own result; other
/// messages in the same batch have no session yet and are not answered.
fn answer_initialize(initialize: &Value, body: &Option<Vec<u8>>, _normalize: bool) -> RelayReply {
    let Some(body) = body.as_deref() else {
        return RelayReply::parse_error();
    };
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return RelayReply::parse_error();
    };
    let responses: Vec<Value> = messages_of(&parsed)
        .into_iter()
        .filter(is_initialize_message)
        .map(|message| rpc_ok(message["id"].clone(), initialize.clone()))
        .collect();
    reply_of(&parsed, responses)
}

// ─── The pool ──────────────────────────────────────────────────────────────

/// How one attempt to answer ended.
enum Step {
    Done(RelayReply),
    /// The child stopped while an initialize waited for it: one more try
    /// starts a new child.
    Retry,
}

/// The shared command servers of the host list, as the relay reaches them.
/// Checked against the list on every request, so an edit made anywhere
/// applies on the next one.
pub struct SharedMcpProcesses {
    running: Mutex<HashMap<String, Arc<SharedMcpProcess>>>,
    /// A server's failed start while its window lasts: what it was, and when.
    failed: Mutex<HashMap<String, (String, Instant)>>,
    /// A stopped child's exit, which the next child of that server waits for.
    exiting: Mutex<HashMap<String, Instant>>,
    host: HostEnvironment,
    /// How long a new child gets to answer `initialize`, in milliseconds.
    start_timeout_ms: AtomicU64,
}

impl SharedMcpProcesses {
    pub fn new(host: HostEnvironment) -> Arc<Self> {
        Arc::new(Self {
            running: Mutex::new(HashMap::new()),
            failed: Mutex::new(HashMap::new()),
            exiting: Mutex::new(HashMap::new()),
            host,
            start_timeout_ms: AtomicU64::new(START_TIMEOUT.as_millis() as u64),
        })
    }

    /// Stop the children of servers that are gone, no longer shared or changed.
    pub async fn reconcile(&self, live: &(dyn Fn(&str) -> Option<(String, HostMcpRecord)> + Sync)) {
        let snapshot: Vec<(String, Arc<SharedMcpProcess>)> = self
            .running
            .lock()
            .await
            .iter()
            .map(|(id, process)| (id.clone(), Arc::clone(process)))
            .collect();
        for (id, process) in snapshot {
            let stale = match live(&id) {
                None => true,
                Some((fingerprint, _)) => fingerprint != process.fingerprint,
            };
            if stale {
                process.stop(false).await;
            }
        }
    }

    /// Autonomics is quitting: every child is killed now.
    pub async fn close(&self) {
        let processes: Vec<Arc<SharedMcpProcess>> = self
            .running
            .lock()
            .await
            .drain()
            .map(|(_, process)| process)
            .collect();
        for process in processes {
            process.stop(true).await;
        }
        self.failed.lock().await.clear();
        self.exiting.lock().await.clear();
    }

    /// The state of a server's last start, for its row once it has been asked for.
    pub async fn state_of(&self, server_id: &str) -> Option<crate::mcp::types::SharedProcessState> {
        use crate::mcp::types::SharedProcessState;
        if let Some(process) = self.running.lock().await.get(server_id)
            && !process.is_stopped()
            && process.start_failure().is_none()
        {
            return Some(SharedProcessState::Running);
        }
        self.failed
            .lock()
            .await
            .get(server_id)
            .map(|(reason, _)| SharedProcessState::Failed {
                reason: reason.clone(),
            })
    }

    /// One request for the shared server `server_id`. `lookup` answers the
    /// server while it is still on the list and set to share one process.
    pub async fn handle(
        self: &Arc<Self>,
        server_id: &str,
        request: &RelayRequest,
        lookup: &(dyn Fn(&str) -> Option<HostMcpRecord> + Sync),
        normalize: bool,
    ) -> RelayReply {
        for _ in 0..2 {
            match self
                .handle_once(server_id, request, lookup, normalize)
                .await
            {
                Step::Done(reply) => return reply,
                Step::Retry => continue,
            }
        }
        RelayReply::unavailable_for(request.body.as_deref())
    }

    async fn handle_once(
        self: &Arc<Self>,
        server_id: &str,
        request: &RelayRequest,
        lookup: &(dyn Fn(&str) -> Option<HostMcpRecord> + Sync),
        normalize: bool,
    ) -> Step {
        let Some(server) = lookup(server_id) else {
            let stopped = self.running.lock().await.remove(server_id);
            if let Some(stopped) = stopped {
                stopped.stop(false).await;
            }
            return Step::Done(RelayReply::not_found(
                "This server isn't shared on this computer any more.",
            ));
        };
        let fingerprint = launch_fingerprint(&server);
        let process = match self
            .current(server_id, &server, &fingerprint, request)
            .await
        {
            Ok(process) => process,
            Err(reply) => return Step::Done(reply),
        };
        match process.handle(request, normalize).await {
            Ok(reply) => Step::Done(reply),
            Err(SharedMcpError::StartFailed(reason)) => {
                // Every session waiting on that start lands here; the first records it.
                let recorded = self
                    .failed
                    .lock()
                    .await
                    .entry(server_id.to_string())
                    .or_insert_with(|| (fingerprint.clone(), Instant::now()))
                    .0
                    == fingerprint;
                if recorded {
                    tracing::warn!(target: "acp_mcp", "{}: {reason}", server.name);
                }
                Step::Done(RelayReply::unavailable_for(request.body.as_deref()))
            }
            Err(SharedMcpError::Stopped) => {
                // A session's server end is gone: its agent starts over. A
                // fresh initialize gets one more try, with a new child.
                let mut running = self.running.lock().await;
                if running
                    .get(server_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &process))
                {
                    running.remove(server_id);
                }
                drop(running);
                if request.mcp_session_id.is_some() {
                    Step::Done(RelayReply::session_gone())
                } else {
                    Step::Retry
                }
            }
        }
    }

    /// The process to answer with: the running one for this very server, or a
    /// newly started one. `Err`: the reply that ends the request instead.
    async fn current(
        self: &Arc<Self>,
        server_id: &str,
        server: &HostMcpRecord,
        fingerprint: &str,
        request: &RelayRequest,
    ) -> std::result::Result<Arc<SharedMcpProcess>, RelayReply> {
        let existing = self.running.lock().await.get(server_id).cloned();
        if let Some(existing) = &existing {
            if existing.fingerprint != fingerprint || existing.is_stopped() {
                // A session from a child that stopped, or ran an older command:
                // its agent starts over.
                if existing.fingerprint == fingerprint && request.mcp_session_id.is_some() {
                    return Err(RelayReply::session_gone());
                }
                self.replace(server_id, Arc::clone(existing)).await;
            } else if let Some(reason) = existing.start_failure() {
                // A start that failed is answered as failed for a while, so
                // agents retrying cannot spawn in a loop.
                let in_window =
                    self.failed
                        .lock()
                        .await
                        .get(server_id)
                        .is_some_and(|(failed, at)| {
                            failed == fingerprint && at.elapsed() < FAILED_START
                        });
                if in_window {
                    tracing::debug!(target: "acp_mcp", "{reason}");
                    return Err(RelayReply::unavailable_for(request.body.as_deref()));
                }
                self.replace(server_id, Arc::clone(existing)).await;
            } else {
                return Ok(Arc::clone(existing));
            }
        }
        if request.mcp_session_id.is_some() {
            return Err(RelayReply::session_gone());
        }
        if request.method != RelayMethod::Post || !is_initialize_request(&request.body) {
            return Err(RelayReply::no_session());
        }
        Ok(self.start(server_id, server, fingerprint).await)
    }

    async fn replace(&self, server_id: &str, old: Arc<SharedMcpProcess>) {
        self.running.lock().await.remove(server_id);
        old.stop(false).await;
    }

    async fn start(
        self: &Arc<Self>,
        server_id: &str,
        server: &HostMcpRecord,
        fingerprint: &str,
    ) -> Arc<SharedMcpProcess> {
        self.failed.lock().await.remove(server_id);
        let process = match prepare_mcp_command_launch(server, &self.host) {
            Ok(launch) => {
                // A new child waits (at most a few seconds) for the one it
                // replaces to exit: its port, its lock.
                if let Some(at) = self.exiting.lock().await.get(server_id).cloned() {
                    let left = REPLACED_EXIT.saturating_sub(at.elapsed());
                    if !left.is_zero() {
                        tokio::time::sleep(left).await;
                    }
                }
                SharedMcpProcess::start_with_timeout(
                    &server.name,
                    fingerprint.to_string(),
                    launch,
                    Duration::from_millis(self.start_timeout_ms.load(Ordering::SeqCst)),
                )
            }
            Err(error) => {
                let reason = error.to_string();
                tracing::warn!(target: "acp_mcp", "{}: {reason}", server.name);
                self.failed.lock().await.insert(
                    server_id.to_string(),
                    (fingerprint.to_string(), Instant::now()),
                );
                SharedMcpProcess::start_failed(&server.name, fingerprint.to_string(), reason)
            }
        };
        self.running
            .lock()
            .await
            .insert(server_id.to_string(), Arc::clone(&process));
        // Forget it once it stops, and let its replacement wait for its exit.
        let pool = Arc::clone(self);
        let stopped = Arc::clone(&process);
        let stopped_id = server_id.to_string();
        tokio::spawn(async move {
            stopped.exited.cancelled().await;
            pool.exiting
                .lock()
                .await
                .insert(stopped_id.clone(), Instant::now());
            let mut running = pool.running.lock().await;
            if running
                .get(&stopped_id)
                .is_some_and(|current| Arc::ptr_eq(current, &stopped))
            {
                running.remove(&stopped_id);
            }
        });
        // End sessions nobody has used for a while; an unused child then stops.
        let reaper = Arc::clone(&process);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(REAP_INTERVAL).await;
                if reaper.is_stopped() {
                    break;
                }
                let idle: Vec<String> = {
                    let mut sessions = reaper.sessions.lock().await;
                    let before = Instant::now() - SESSION_IDLE;
                    let idle: Vec<String> = sessions
                        .iter()
                        .filter(|(_, session)| session.last_request < before)
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in &idle {
                        sessions.remove(id);
                    }
                    idle
                };
                if !idle.is_empty() {
                    let _usage = reaper.usage.lock().await;
                    reaper.stop_if_unused_holding().await;
                }
            }
        });
        process
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::relay::RelayTarget;
    use std::collections::BTreeMap;

    /// A tiny MCP server on stdio: answers `initialize`, `tools/list` and `ping`.
    const SERVER: &str = r#"
import json, sys, os
count = int(os.environ.get("SERVER_COUNT", "1"))
with open(os.environ["SERVER_LOG"], "a") as log:
    log.write(f"start {os.getpid()} {count}\n")
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"], "capabilities": {"logging": {}}, "serverInfo": {"name": "mock", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": f"tool-{count}", "inputSchema": {"type": "object", "properties": {"rows": {"type": "array"}}}}]}
    elif method == "tools/call":
        result = {"content": [{"type": "text", "text": f"server {count}"}]}
    else:
        result = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}) + "\n")
    sys.stdout.flush()
"#;

    fn host(dir: &Path, count: u32) -> HostEnvironment {
        let mut inherited: BTreeMap<String, String> = std::env::vars().collect();
        inherited.insert(
            "SERVER_LOG".into(),
            dir.join("servers.log").display().to_string(),
        );
        inherited.insert("SERVER_COUNT".into(), count.to_string());
        inherited.insert("AUTONOMICS_STRUCTURED_SESSION".into(), "1".into());
        HostEnvironment {
            inherited,
            home_dir: Some(dir.to_path_buf()),
        }
    }

    fn server(_dir: &Path, count: u32) -> HostMcpRecord {
        HostMcpRecord {
            id: "srv-shared1".into(),
            name: "shared".into(),
            transport: crate::mcp::types::McpTransport::Stdio,
            command: Some("python3".into()),
            args: vec!["-c".into(), SERVER.into()],
            env: BTreeMap::from([("SERVER_COUNT".to_string(), count.to_string())]),
            url: None,
            credential_id: None,
            shared_process: true,
            enabled: true,
            agents_off: vec![],
            workspaces: crate::mcp::types::McpWorkspaces::default(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn initialize(count: u32) -> RelayRequest {
        let mut request =
            RelayRequest::new("POST", RelayTarget::Process("srv-shared1".into()), true);
        request.body = Some(
            serde_json::to_vec(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "harness"}}
            }))
            .unwrap(),
        );
        let _ = count;
        request
    }

    #[tokio::test]
    async fn one_child_serves_every_session_and_normalizes_its_tools() {
        if std::process::Command::new("python3")
            .arg("-c")
            .arg("import sys")
            .status()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let pool = SharedMcpProcesses::new(host(dir.path(), 1));
        let server = server(dir.path(), 1);
        let lookup = |_: &str| Some(server.clone());
        // Two sessions open against one server: one child answers both.
        let first = pool
            .handle("srv-shared1", &initialize(1), &lookup, true)
            .await;
        assert_eq!(
            first.status,
            200,
            "{}",
            String::from_utf8_lossy(&first.body)
        );
        let first_session = header(&first.headers, "mcp-session-id")
            .unwrap()
            .to_string();
        assert!(first.body.windows(10).any(|w| w == b"2025-06-18"));
        let second = pool
            .handle("srv-shared1", &initialize(1), &lookup, true)
            .await;
        let second_session = header(&second.headers, "mcp-session-id")
            .unwrap()
            .to_string();
        assert_ne!(first_session, second_session);
        let mut tools = RelayRequest::new("POST", RelayTarget::Process("srv-shared1".into()), true);
        tools.mcp_session_id = Some(first_session.clone());
        tools.body = Some(br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_vec());
        let listed = pool.handle("srv-shared1", &tools, &lookup, true).await;
        let parsed: Value = serde_json::from_slice(&listed.body).unwrap();
        // Antigravity's `items` is filled in on the way back.
        assert_eq!(parsed["result"]["tools"][0]["name"], "tool-1");
        assert_eq!(
            parsed["result"]["tools"][0]["inputSchema"]["properties"]["rows"]["items"]["type"],
            "string"
        );
        // Without the normalization flag the schema passes as it is.
        let mut raw = tools.clone();
        raw.body = Some(br#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#.to_vec());
        let listed = pool.handle("srv-shared1", &raw, &lookup, false).await;
        let parsed: Value = serde_json::from_slice(&listed.body).unwrap();
        assert!(
            parsed["result"]["tools"][0]["inputSchema"]["properties"]["rows"]
                .get("items")
                .is_none()
        );
        // A ping is answered by the relay's server end.
        let mut ping = RelayRequest::new("POST", RelayTarget::Process("srv-shared1".into()), false);
        ping.mcp_session_id = Some(second_session.clone());
        ping.body = Some(br#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#.to_vec());
        let reply = pool.handle("srv-shared1", &ping, &lookup, false).await;
        assert_eq!(
            String::from_utf8_lossy(&reply.body),
            r#"{"id":4,"jsonrpc":"2.0","result":{}}"#
        );
        // One child for both sessions.
        let log = std::fs::read_to_string(dir.path().join("servers.log")).unwrap();
        assert_eq!(log.lines().count(), 1, "{log}");
        // Ending a session keeps the child for the other.
        let mut end =
            RelayRequest::new("DELETE", RelayTarget::Process("srv-shared1".into()), false);
        end.mcp_session_id = Some(second_session.clone());
        assert_eq!(
            pool.handle("srv-shared1", &end, &lookup, false)
                .await
                .status,
            200
        );
        assert!(pool.state_of("srv-shared1").await.is_some());
        // A session that ended is gone.
        assert_eq!(
            pool.handle("srv-shared1", &ping, &lookup, false)
                .await
                .status,
            404
        );
        // The other session still works.
        assert_eq!(
            pool.handle("srv-shared1", &raw, &lookup, false)
                .await
                .status,
            200
        );
        // No session and no initialize: refused before the child is asked.
        let mut stray =
            RelayRequest::new("POST", RelayTarget::Process("srv-shared1".into()), false);
        stray.body = Some(br#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#.to_vec());
        assert_eq!(
            pool.handle("srv-shared1", &stray, &lookup, false)
                .await
                .status,
            400
        );
        // A request without a body is not an initialize.
        let bodyless = RelayRequest::new("POST", RelayTarget::Process("srv-shared1".into()), false);
        assert_eq!(
            pool.handle("srv-shared1", &bodyless, &lookup, false)
                .await
                .status,
            400
        );
        // The last session ended: nothing uses the child, which stops.
        let mut last =
            RelayRequest::new("DELETE", RelayTarget::Process("srv-shared1".into()), false);
        last.mcp_session_id = Some(first_session);
        pool.handle("srv-shared1", &last, &lookup, false).await;
        let third = pool
            .handle("srv-shared1", &initialize(1), &lookup, false)
            .await;
        let _ = header(&third.headers, "mcp-session-id")
            .unwrap()
            .to_string();
        pool.close().await;
        let log = std::fs::read_to_string(dir.path().join("servers.log")).unwrap();
        assert!(
            log.lines().count() >= 2,
            "a stopped child is started again: {log}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_changed_command_replaces_the_child_and_a_gone_server_stops_it() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SharedMcpProcesses::new(host(dir.path(), 1));
        let server = server(dir.path(), 1);
        let lookup = |_: &str| Some(server.clone());
        let opened = pool
            .handle("srv-shared1", &initialize(1), &lookup, false)
            .await;
        let session = header(&opened.headers, "mcp-session-id")
            .unwrap()
            .to_string();
        assert_eq!(opened.status, 200);
        // The server's command changes: its old session is gone and a new child starts.
        let mut changed = server.clone();
        changed.args = vec!["-c".into(), SERVER.replace("mock", "mock-v2")];
        let mut tools =
            RelayRequest::new("POST", RelayTarget::Process("srv-shared1".into()), false);
        tools.mcp_session_id = Some(session.clone());
        tools.body = Some(br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_vec());
        let reply = pool
            .handle("srv-shared1", &tools, &|_| Some(changed.clone()), false)
            .await;
        assert_eq!(reply.status, 404, "the session belonged to the old child");
        let reopened = pool
            .handle(
                "srv-shared1",
                &initialize(1),
                &|_| Some(changed.clone()),
                false,
            )
            .await;
        assert_eq!(reopened.status, 200);
        // The server is removed: its child stops and nothing answers.
        let reply = pool
            .handle("srv-shared1", &initialize(1), &|_| None, false)
            .await;
        assert_eq!(reply.status, 404);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_command_that_cannot_start_is_answered_as_failed_without_a_loop() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SharedMcpProcesses::new(host(dir.path(), 1));
        // A child that never answers is given up on quickly here.
        pool.start_timeout_ms.store(2_000, Ordering::SeqCst);
        let mut missing = server(dir.path(), 1);
        missing.command = Some("definitely-not-a-command-9999".into());
        let lookup = |_: &str| Some(missing.clone());
        let reply = pool
            .handle("srv-shared1", &initialize(1), &lookup, false)
            .await;
        assert_eq!(
            reply.status,
            502,
            "{}",
            String::from_utf8_lossy(&reply.body)
        );
        let parsed: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(parsed["id"], 1);
        assert_eq!(parsed["error"]["code"], -32000);
        assert!(matches!(
            pool.state_of("srv-shared1").await,
            Some(crate::mcp::types::SharedProcessState::Failed { .. })
        ));
        // A child that starts but never answers initialize fails the same way.
        let mut silent = server(dir.path(), 1);
        silent.args = vec!["-c".into(), "import time; time.sleep(60)".into()];
        let reply = pool
            .handle(
                "srv-shared1",
                &initialize(1),
                &|_| Some(silent.clone()),
                false,
            )
            .await;
        assert_eq!(reply.status, 502);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_launch_resolves_the_command_on_the_childs_own_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("mock-mcp-server");
        std::fs::write(&script, "#!/bin/sh\nsleep 60\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut record = server(dir.path(), 1);
        record.command = Some("mock-mcp-server".into());
        record.args = vec![];
        // Not on the daemon's PATH: the launch fails.
        assert!(prepare_mcp_command_launch(&record, &host(dir.path(), 1)).is_err());
        let mut environment = host(dir.path(), 1);
        environment.inherited.insert(
            "PATH".into(),
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
        let launch = prepare_mcp_command_launch(&record, &environment).unwrap();
        assert_eq!(launch.program, script);
        assert_eq!(launch.cwd, dir.path());
        // Autonomics's own identity never reaches a server.
        assert!(!launch.env.contains_key("AUTONOMICS_STRUCTURED_SESSION"));
        assert_eq!(launch.env["SERVER_COUNT"], "1");
        // A `~/` command reads from the home folder.
        let mut at_home = record.clone();
        at_home.command = Some("~/bin/mock-mcp-server".into());
        assert_eq!(
            prepare_mcp_command_launch(&at_home, &environment)
                .unwrap()
                .program,
            script
        );
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn a_fingerprint_follows_the_command_args_and_env() {
        let dir = tempfile::tempdir().unwrap();
        let record = server(dir.path(), 1);
        let first = launch_fingerprint(&record);
        assert_eq!(first, launch_fingerprint(&record.clone()));
        let mut other = record.clone();
        other.env.insert("SERVER_COUNT".into(), "2".into());
        assert_ne!(first, launch_fingerprint(&other));
        other = record.clone();
        other.args.push("-u".into());
        assert_ne!(first, launch_fingerprint(&other));
        // A name change is not a new command.
        other = record.clone();
        other.name = "renamed".into();
        assert_eq!(first, launch_fingerprint(&other));
    }
}
