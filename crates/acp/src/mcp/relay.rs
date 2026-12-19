//! Autonomics's loopback relay for MCP servers (Orca `bot-tool-relay`).
//!
//! A harness sends each call to `127.0.0.1` with its own grant token, and
//! Autonomics adds the server's saved headers or its own sign-in's token and
//! passes the call to the real server and back. A command server Autonomics
//! runs once for every session is reached through it too. So no saved value
//! ever reaches a harness's argv, environment or config, and a token granted
//! to one session opens only the servers that session was given.
//!
//! The engine is HTTP-framework-free: the gateway translates one axum request
//! into a [`RelayRequest`] and writes back the [`RelayReply`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::AsyncFnMut;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sha2::Digest;
use tokio::sync::{Mutex, RwLock};

use crate::error::Result;
use crate::mcp::credentials::{new_credential_id, new_grant_token};
use crate::mcp::normalize::{may_need_schema_normalization, normalize_tools_list_result};
use crate::mcp::shared_process::SharedMcpProcesses;
use crate::mcp::types::McpProbeReport;
use crate::storage::HostMcpRecord;

/// Where the relay is mounted on the gateway.
pub const RELAY_PREFIX: &str = "/mcp-relay";

/// What a relay path names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RelayTarget {
    /// A server with saved values Autonomics adds, by credential id.
    Credential(String),
    /// A command server in the host list that Autonomics runs once, by its id.
    Process(String),
    /// A server Autonomics serves itself (the research MCP), by name.
    Builtin(String),
}

/// The id of the built-in research MCP server on the relay.
pub const BUILTIN_REMOTE: &str = "autonomics-remote";
pub const BUILTIN_RESEARCH: &str = "autonomics-research";

/// `?normalize=array-items`: Antigravity cannot take array tool parameters
/// without `items`, so a relayed `tools/list` answer is normalized for it.
const NORMALIZE_QUERY: &str = "normalize=array-items";

fn id_is_valid(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The relay address of a server with saved values.
pub fn relay_server_url(origin: &str, credential_id: &str, normalize: bool) -> String {
    format!(
        "{origin}{RELAY_PREFIX}/servers/{credential_id}/mcp{}",
        if normalize {
            format!("?{NORMALIZE_QUERY}")
        } else {
            String::new()
        }
    )
}

/// The relay address of a host-list command server Autonomics runs once.
pub fn relay_process_url(origin: &str, server_id: &str, normalize: bool) -> String {
    format!(
        "{origin}{RELAY_PREFIX}/processes/{server_id}/mcp{}",
        if normalize {
            format!("?{NORMALIZE_QUERY}")
        } else {
            String::new()
        }
    )
}

/// The relay address of a server Autonomics serves itself.
pub fn relay_builtin_url(origin: &str, builtin_id: &str, normalize: bool) -> String {
    format!(
        "{origin}{RELAY_PREFIX}/builtin/{builtin_id}/mcp{}",
        if normalize {
            format!("?{NORMALIZE_QUERY}")
        } else {
            String::new()
        }
    )
}

/// What a request path and query name; `None` for any other path.
pub fn relay_tool_path(path: &str, query: Option<&str>) -> Option<(RelayTarget, bool)> {
    let rest = path.strip_prefix(RELAY_PREFIX)?;
    let (scope, tail) = rest.trim_start_matches('/').split_once('/')?;
    let (id, endpoint) = tail.split_once('/')?;
    if endpoint != "mcp" || !id_is_valid(id) {
        return None;
    }
    let target = match scope {
        "servers" => RelayTarget::Credential(id.to_string()),
        "processes" => RelayTarget::Process(id.to_string()),
        "builtin" => RelayTarget::Builtin(id.to_string()),
        _ => return None,
    };
    let normalize = query.is_some_and(|query| query.split('&').any(|part| part == NORMALIZE_QUERY));
    Some((target, normalize))
}

// ─── Grants ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Grant {
    session_id: String,
    /// What the token may reach: only the servers its session was given.
    reach: BTreeSet<RelayTarget>,
}

/// Who may use the relay in this run. Only a hash of each token is kept as a
/// grant's key, so nothing stored lets a token be recovered; the token itself
/// is held in memory for the launches of the same session.
#[derive(Default)]
pub struct RelayGrants {
    /// By hash of the token.
    grants: Mutex<HashMap<[u8; 32], Grant>>,
    /// Each session's token in this run.
    tokens: Mutex<HashMap<String, String>>,
}

fn hash_token(token: &str) -> [u8; 32] {
    let digest = sha2::Sha256::digest(token.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

impl RelayGrants {
    /// The token for `session_id` in this run, reaching `reach` from now on
    /// (whatever it reached before is replaced). A session's token stays the
    /// same across its launches, so a harness that kept it is not cut off.
    pub async fn grant(&self, session_id: &str, reach: BTreeSet<RelayTarget>) -> Result<String> {
        let mut tokens = self.tokens.lock().await;
        let token = match tokens.get(session_id) {
            Some(token) => token.clone(),
            None => {
                let token = new_grant_token()?;
                tokens.insert(session_id.to_string(), token.clone());
                token
            }
        };
        self.grants.lock().await.insert(
            hash_token(&token),
            Grant {
                session_id: session_id.to_string(),
                reach,
            },
        );
        Ok(token)
    }

    /// The token granted to `session_id` in this run, if any.
    pub async fn token_of(&self, session_id: &str) -> Option<String> {
        self.tokens.lock().await.get(session_id).cloned()
    }

    /// Whether `token` may reach `target`.
    pub async fn allows(&self, token: &str, target: &RelayTarget) -> bool {
        self.session_for_target(token, target).await.is_some()
    }

    /// Return the `session_id` that owns `token` when it is allowed to reach
    /// `target`, or `None` otherwise.
    pub async fn session_for_target(&self, token: &str, target: &RelayTarget) -> Option<String> {
        self.grants
            .lock()
            .await
            .get(&hash_token(token))
            .filter(|grant| grant.reach.contains(target))
            .map(|grant| grant.session_id.clone())
    }

    /// Every token of `session_id` stops working.
    pub async fn revoke(&self, session_id: &str) {
        self.tokens.lock().await.remove(session_id);
        self.grants
            .lock()
            .await
            .retain(|_, grant| grant.session_id != session_id);
    }

    /// `target` reaches the end of its life (a removed server, an ended
    /// sign-in): no token reaches it any more.
    pub async fn drop_target(&self, target: &RelayTarget) {
        self.grants.lock().await.values_mut().for_each(|grant| {
            grant.reach.remove(target);
        });
    }

    /// Forgets every token (the relay is closing).
    pub async fn clear(&self) {
        self.grants.lock().await.clear();
        self.tokens.lock().await.clear();
    }
}

// ─── Requests and replies ──────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayMethod {
    Get,
    Post,
    Delete,
    Other,
}

impl RelayMethod {
    fn from_str(method: &str) -> Self {
        match method {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "DELETE" => Self::Delete,
            _ => Self::Other,
        }
    }
}

/// One request a harness made to the relay, as the gateway read it.
#[derive(Debug, Clone)]
pub struct RelayRequest {
    pub method: RelayMethod,
    pub target: RelayTarget,
    pub normalize: bool,
    /// The relay credential the harness presented, if any.
    pub token: Option<String>,
    /// The harness's own headers, as it sent them.
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub mcp_session_id: Option<String>,
    /// A browser page can reach loopback too; a request with an `Origin` is
    /// not a harness's.
    pub origin: Option<String>,
}

impl RelayRequest {
    pub fn new(method: &str, target: RelayTarget, normalize: bool) -> Self {
        Self {
            method: RelayMethod::from_str(method),
            target,
            normalize,
            token: None,
            headers: Vec::new(),
            body: None,
            mcp_session_id: None,
            origin: None,
        }
    }
}

/// What the relay answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

const JSON: &str = "application/json";
/// Sessions past the cap, calls past the limit.
const CALL_LIMIT: usize = 512;
const CLEANUP_LIMIT: usize = 64;
/// A tool call may think for minutes before its first byte.
const POST_HEADERS_DEADLINE: Duration = Duration::from_secs(5 * 60);
const OTHER_HEADERS_DEADLINE: Duration = Duration::from_secs(30);
const MAX_TOOLS_LIST_REQUEST_BYTES: usize = 16 * 1024;

pub fn rpc_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The JSON-RPC error code MCP clients read as "this server needs authorization".
const SIGN_IN_NEEDED_CODE: i64 = -32001;
/// Also how the tray knows a server failed only for want of Autonomics's sign-in.
pub const SIGN_IN_NEEDED: &str = "Sign in to this app in Autonomics to use it.";
/// A JSON-RPC server error: the call didn't reach the tool, and may work if tried again.
const UNAVAILABLE_CODE: i64 = -32000;
const UNAVAILABLE: &str = "This tool can't be used from this computer right now. Try again later.";
const SESSION_ENDED: &str = "This tool's session ended. Start a new one.";
const UNREADABLE: &str = "Autonomics can't open this server's saved sign-in or key on this computer. Sign in again, or enter its key again, in Autonomics's MCP servers settings.";
const LOST: &str = "Autonomics can't find this server's saved sign-in or key on this computer. Sign in again, or enter its key again, in Autonomics's MCP servers settings.";
const REMOVED: &str = "Autonomics's MCP servers no longer include this server. Your next message picks up the change.";

impl RelayReply {
    fn with(status: u16, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    pub fn json(body: Vec<u8>) -> Self {
        Self::with(200, vec![("content-type".into(), JSON.into())], body)
    }

    pub fn accepted() -> Self {
        Self::with(202, Vec::new(), Vec::new())
    }

    pub fn no_content() -> Self {
        Self::with(200, Vec::new(), Vec::new())
    }

    pub fn parse_error() -> Self {
        Self::with(
            400,
            vec![("content-type".into(), JSON.into())],
            serde_json::to_vec(&rpc_error(Value::Null, -32700, "Parse error")).unwrap_or_default(),
        )
    }

    /// MCP 2025-03-26: a request without a session where one is needed.
    pub fn no_session() -> Self {
        Self::with(
            400,
            vec![("content-type".into(), JSON.into())],
            serde_json::to_vec(&rpc_error(
                Value::Null,
                -32000,
                "Bad Request: Mcp-Session-Id header required",
            ))
            .unwrap_or_default(),
        )
    }

    pub fn session_gone() -> Self {
        Self::with(
            404,
            vec![("content-type".into(), JSON.into())],
            serde_json::to_vec(&rpc_error(
                Value::Null,
                SIGN_IN_NEEDED_CODE,
                "Session not found",
            ))
            .unwrap_or_default(),
        )
    }

    pub fn method_not_allowed() -> Self {
        Self::with(
            405,
            vec![
                ("allow".into(), "POST".into()),
                ("content-type".into(), JSON.into()),
            ],
            br#"{"error":"Method Not Allowed"}"#.to_vec(),
        )
    }

    pub fn not_found(message: &str) -> Self {
        Self::with(
            404,
            vec![("content-type".into(), JSON.into())],
            serde_json::to_vec(&json!({ "error": message })).unwrap_or_default(),
        )
    }

    pub fn refused(status: u16, message: &str) -> Self {
        Self::with(
            status,
            vec![("content-type".into(), JSON.into())],
            serde_json::to_vec(&json!({ "error": message })).unwrap_or_default(),
        )
    }
}
/// The messages of a JSON-RPC body: a batch, or one.
fn messages_of(parsed: &Value) -> Vec<Value> {
    parsed
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![parsed.clone()])
}

/// The ids of the requests in a body: the messages that carry both `method`
/// and `id`.
fn request_ids(parsed: &Value) -> Vec<Value> {
    messages_of(parsed)
        .into_iter()
        .filter(|message| message.get("method").is_some() && message.get("id").is_some())
        .filter_map(|message| message.get("id").cloned())
        .collect()
}

/// One error per request in the body under its id; `None` when there is no
/// request to answer. Shaped like the request: one object, or a batch.
fn errors_for(parsed: &Value, code: i64, text: &str) -> Option<Value> {
    let ids = request_ids(parsed);
    if ids.is_empty() {
        return None;
    }
    let errors: Vec<Value> = ids
        .into_iter()
        .map(|id| rpc_error(id, code, text))
        .collect();
    Some(if parsed.is_array() {
        Value::Array(errors)
    } else {
        errors.into_iter().next().unwrap_or(Value::Null)
    })
}

/// The body of a POST as JSON, when it parses.
fn parse_body(body: Option<&[u8]>) -> Option<Value> {
    body.and_then(|body| serde_json::from_slice(body).ok())
}

fn json_headers() -> Vec<(String, String)> {
    vec![("content-type".into(), JSON.into())]
}

/// Answer each request in a POST body with a JSON-RPC error under its own id,
/// so the harness shows it for that call; a body of notifications alone gets
/// 202, an unparsable one 400, and GET or DELETE 405. Never a 401: either
/// harness would then start its own sign-in against the relay.
fn answer_each_request(
    method: RelayMethod,
    body: Option<&[u8]>,
    code: i64,
    text: &str,
) -> RelayReply {
    if method != RelayMethod::Post {
        return RelayReply::with(
            405,
            vec![
                ("content-type".into(), JSON.into()),
                ("allow".into(), "POST".into()),
            ],
            serde_json::to_vec(&json!({ "error": text })).unwrap_or_default(),
        );
    }
    let Some(parsed) = parse_body(body) else {
        return RelayReply::parse_error();
    };
    match errors_for(&parsed, code, text) {
        Some(errors) => RelayReply::json(serde_json::to_vec(&errors).unwrap_or_default()),
        None => RelayReply::accepted(),
    }
}

/// The ids of the `tools/list` requests in a request body.
pub fn tools_list_request_ids(body: &[u8]) -> HashSet<Value> {
    let Some(parsed) = parse_body(Some(body)) else {
        return HashSet::new();
    };
    messages_of(&parsed)
        .into_iter()
        .filter(|message| message.get("method").and_then(Value::as_str) == Some("tools/list"))
        .filter_map(|message| message.get("id").cloned())
        .collect()
}

/// Rewrite the `tools/list` answers in an upstream body for Antigravity: a
/// JSON body whole, an SSE stream event by event. `None` when nothing changed
/// (so the original bytes pass as they are).
fn normalize_tools_list_body(
    body: &[u8],
    content_type: &str,
    ids: &HashSet<Value>,
) -> Option<Vec<u8>> {
    let normalize_message = |message: &mut Value| -> bool {
        if !ids.contains(message.get("id").unwrap_or(&Value::Null))
            || message.get("result").is_none()
        {
            return false;
        }
        match normalize_tools_list_result(&message["result"]) {
            Some(next) => {
                message["result"] = next;
                true
            }
            None => false,
        }
    };
    if content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
    {
        let text = String::from_utf8_lossy(body);
        let mut out = String::with_capacity(text.len());
        let mut changed = false;
        for frame in sse_frames(&text) {
            // The frame is its lines, each ended alike, then the blank line.
            let body = frame.trim_end_matches(['\r', '\n']);
            let ending = if frame.contains("\r\n") {
                "\r\n"
            } else if frame.contains('\r') {
                "\r"
            } else {
                "\n"
            };
            let mut other: Vec<&str> = Vec::new();
            let mut data: Vec<&str> = Vec::new();
            for line in sse_lines(body) {
                match line.strip_prefix("data:") {
                    Some(data_line) => data.push(data_line.strip_prefix(' ').unwrap_or(data_line)),
                    None => other.push(line),
                }
            }
            let rewritten = data.last().and_then(|_| {
                serde_json::from_str::<Value>(&data.join("\n"))
                    .ok()
                    .and_then(|mut message| normalize_message(&mut message).then_some(message))
            });
            match rewritten {
                Some(message) => {
                    changed = true;
                    for line in &other {
                        out.push_str(line);
                        out.push_str(ending);
                    }
                    out.push_str("data: ");
                    out.push_str(&message.to_string());
                    out.push_str(ending);
                    out.push_str(ending);
                }
                None => out.push_str(frame),
            }
        }
        return changed.then_some(out.into_bytes());
    }
    if !content_type.to_ascii_lowercase().contains(JSON) {
        return None;
    }
    let parsed = parse_body(Some(body))?;
    let is_batch = parsed.is_array();
    let mut messages = messages_of(&parsed);
    let mut changed = false;
    for message in &mut messages {
        changed |= normalize_message(message);
    }
    if !changed {
        return None;
    }
    let next = if is_batch {
        Value::Array(messages)
    } else {
        messages.into_iter().next().unwrap_or(Value::Null)
    };
    serde_json::to_vec(&next).ok()
}

// ─── Sources ───────────────────────────────────────────────────────────────

/// What the relay asks for each call: the real address and headers for one
/// server, from saved headers or Autonomics's own sign-in (which it refreshes
/// here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialAnswer {
    Ready {
        url: String,
        headers: BTreeMap<String, String>,
        /// Which upstream session identity this call belongs to. A sign-in's
        /// stays the same across token refreshes and changes when it is
        /// replaced or signed out; saved headers change it on any edit.
        session: String,
        /// Autonomics's sign-in only: the token in `headers`, to pass back as
        /// `rejected` after a 401.
        bearer: Option<String>,
    },
    /// A server Autonomics signs in to with no sign-in a call can use.
    SignInNeeded,
    /// Its key isn't set up here, or the token server didn't answer.
    Unavailable,
    /// The list names it and an entry is stored, but it doesn't open here.
    Unreadable,
    /// The list names it, but nothing is stored under its id on this computer.
    Lost,
    /// The list has no such server.
    Missing,
}

#[async_trait::async_trait]
pub trait CredentialSource: Send + Sync {
    /// `rejected`: the bearer the app just refused with a 401, which asks for
    /// one refresh shared by every call refused with the same token.
    async fn credential(&self, credential_id: &str, rejected: Option<&str>) -> CredentialAnswer;
    /// The shared command server `id`, while it is on the list and set to
    /// share one process.
    async fn shared_server(&self, server_id: &str) -> Option<HostMcpRecord>;
}

/// A server Autonomics serves itself, as the relay reaches it.
#[async_trait::async_trait]
pub trait BuiltinMcp: Send + Sync {
    /// Answer one JSON-RPC message; `None` for a notification.
    /// `session_id` identifies the granted ACP session (or `"probe:..."`
    /// during a health check).
    async fn dispatch(&self, session_id: Option<&str>, request: &Value) -> Option<Value>;
}

// ─── Admission ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pool {
    Call,
    Cleanup,
}

/// How many calls are open at once, counted from arrival, before any wait.
/// A plain lock: held for a counter update, never across an await.
#[derive(Default)]
struct Admission {
    open: std::sync::Mutex<(usize, usize)>,
}

/// A call's slot, released when it ends however it does.
struct Slot<'a>(&'a Admission, Pool);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut open = self.0.open.lock().unwrap_or_else(|p| p.into_inner());
        match self.1 {
            Pool::Call => open.0 = open.0.saturating_sub(1),
            Pool::Cleanup => open.1 = open.1.saturating_sub(1),
        }
    }
}

// ─── The relay ─────────────────────────────────────────────────────────────

/// Headers that belong to one connection, not the request.
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
/// `authorization` and `cookie` are the harness's credentials for the relay.
const DROPPED_REQUEST_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "expect",
    "accept-encoding",
    "authorization",
    "cookie",
];
/// The body is passed on as it came, and a `www-authenticate` would start a
/// harness's own sign-in against the relay.
const DROPPED_RESPONSE_HEADERS: &[&str] =
    &["content-length", "content-encoding", "www-authenticate"];

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// What a refusal's body says, or its status when it says nothing.
fn answer_text(reply: &RelayReply) -> String {
    match serde_json::from_slice::<Value>(&reply.body) {
        Ok(parsed) => {
            if let Some(error) = parsed.get("error").and_then(Value::as_str) {
                return error.to_string();
            }
            if let Some(error) = parsed
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
            {
                return error.to_string();
            }
            String::from_utf8_lossy(&reply.body)
                .chars()
                .take(200)
                .collect()
        }
        Err(_) => format!("HTTP {}", reply.status),
    }
}

/// A probe's report from what listing its tools returned.
fn probe_report(outcome: std::result::Result<Vec<Value>, String>) -> McpProbeReport {
    McpProbeReport {
        ok: outcome.is_ok(),
        latency_ms: 0,
        tool_count: outcome.as_ref().ok().map(|tools| tools.len() as u64),
        tools: outcome
            .as_ref()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["name"].as_str().map(ToOwned::to_owned))
                    .take(50)
                    .collect()
            })
            .unwrap_or_default(),
        error: outcome.as_ref().err().cloned(),
    }
}

/// List the tools of a remote server that needs nothing of Autonomics's: the
/// health check of a server with no saved values and no sign-in.
pub async fn probe_direct(http: &crate::mcp::oauth::OAuthHttp, url: &str) -> McpProbeReport {
    use crate::mcp::oauth::PROTOCOL_VERSION;
    let started = std::time::Instant::now();
    let send = |body: Value, session: Option<&str>| {
        let mut headers = vec![
            ("content-type".to_string(), JSON.to_string()),
            (
                "accept".to_string(),
                "application/json, text/event-stream".to_string(),
            ),
            (
                "mcp-protocol-version".to_string(),
                PROTOCOL_VERSION.to_string(),
            ),
        ];
        if let Some(session) = session {
            headers.push(("mcp-session-id".to_string(), session.to_string()));
        }
        async move {
            match http
                .send(
                    url,
                    reqwest::Method::POST,
                    url,
                    headers,
                    Some(serde_json::to_vec(&body).unwrap_or_default()),
                )
                .await
            {
                Ok(response) => RelayReply::with(response.status, response.headers, response.body),
                Err(refusal) => RelayReply::refused(502, &refusal.to_string()),
            }
        }
    };
    let outcome = async {
        let initialized = send(
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": { "name": "autonomics", "version": "probe" } }
            }),
            None,
        )
        .await;
        if initialized.status != 200 {
            return Err(answer_text(&initialized));
        }
        let session = header(&initialized.headers, "mcp-session-id").map(ToOwned::to_owned);
        let _ = send(
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            session.as_deref(),
        )
        .await;
        let listed = send(
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            session.as_deref(),
        )
        .await;
        if listed.status != 200 {
            return Err(answer_text(&listed));
        }
        let parsed: Value = serde_json::from_slice(&listed.body)
            .map_err(|_| "the server's answer is not JSON".to_string())?;
        parsed["result"]["tools"]
            .as_array()
            .cloned()
            .ok_or_else(|| answer_text(&listed))
    }
    .await;
    McpProbeReport {
        latency_ms: started.elapsed().as_millis() as u64,
        ..probe_report(outcome)
    }
}

/// The header names a `Connection` header names are hop-by-hop too.
fn connection_headers(connection: Option<&str>) -> HashSet<String> {
    connection
        .map(|connection| {
            connection
                .split(',')
                .map(|name| name.trim().to_ascii_lowercase())
                .filter(|name| !name.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The frames of an SSE stream: each the lines up to and including a blank
/// line, with whatever follows the last one kept as a final (maybe partial)
/// frame.
fn sse_frames(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut frames = Vec::new();
    let mut start = 0;
    let mut line_start = 0;
    let mut at = 0;
    while at < bytes.len() {
        let (next, line_length) = match bytes[at] {
            b'\r' => {
                let next = if bytes.get(at + 1) == Some(&b'\n') {
                    at + 2
                } else {
                    at + 1
                };
                (next, at - line_start)
            }
            b'\n' => (at + 1, at - line_start),
            _ => {
                at += 1;
                continue;
            }
        };
        if line_length == 0 {
            frames.push(&text[start..next]);
            start = next;
        }
        line_start = next;
        at = next;
    }
    if start < text.len() {
        frames.push(&text[start..]);
    }
    frames
}

/// The lines of a frame's body, without their endings.
fn sse_lines(body: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find(['\r', '\n']) {
        lines.push(&rest[..at]);
        let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[at + skip..];
    }
    if !rest.is_empty() {
        lines.push(rest);
    }
    lines
}

/// Why a server's upstream refused, for its row.
fn refusal_problem(www_authenticate: Option<&str>, bearer: Option<&str>) -> String {
    if bearer.is_none() {
        return "The tool's server refused its saved values.".to_string();
    }
    // A 403 is about permission, not an expired token, so it is never refreshed.
    if www_authenticate.is_some_and(|value| value.contains("error=\"insufficient_scope")) {
        "The app needs more access than this sign-in allows.".to_string()
    } else {
        "The app refused this with the current sign-in.".to_string()
    }
}

/// The relay engine. Build one per gateway; its grants live as long as it.
pub struct Relay {
    pub grants: RelayGrants,
    pub processes: Arc<SharedMcpProcesses>,
    http: reqwest::Client,
    source: Arc<dyn CredentialSource>,
    builtins: RwLock<HashMap<String, Arc<dyn BuiltinMcp>>>,
    /// Which upstream session identity an MCP session was made under, by
    /// credential and session id, so a changed one starts over.
    sessions: Mutex<HashMap<String, String>>,
    /// Why a server's upstream last refused, by credential id.
    problems: Mutex<HashMap<String, String>>,
    admission: Admission,
}

/// Why the relay could not get an answer from the server.
enum Refused {
    /// Nothing listened, or the connection failed.
    Unreachable,
    /// The server did not answer in time.
    Late,
    /// It redirected: a credential must not follow.
    Redirected,
}

enum ProbeDispatch {
    Relay { target: RelayTarget, token: String },
    Shared { record: HostMcpRecord },
}

impl Relay {
    pub fn new(source: Arc<dyn CredentialSource>, processes: Arc<SharedMcpProcesses>) -> Self {
        // No redirect is followed by the client: a credential would follow it
        // to another host.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            grants: RelayGrants::default(),
            processes,
            http,
            source,
            builtins: RwLock::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            problems: Mutex::new(HashMap::new()),
            admission: Admission::default(),
        }
    }

    /// Serve a server Autonomics itself implements under `id`.
    pub async fn has_builtin(&self, id: &str) -> bool {
        self.builtins.read().await.contains_key(id)
    }

    pub async fn register_builtin(&self, id: &str, server: Arc<dyn BuiltinMcp>) {
        self.builtins.write().await.insert(id.to_string(), server);
    }

    /// Why the server behind `credential_id` last refused its upstream, if it did.
    pub async fn last_problem(&self, credential_id: &str) -> Option<String> {
        self.problems.lock().await.get(credential_id).cloned()
    }

    /// The server behind `credential_id` went: no token reaches it, its
    /// sessions end, and calls in flight for it are cut.
    pub async fn credential_ended(&self, credential_id: &str) {
        self.grants
            .drop_target(&RelayTarget::Credential(credential_id.to_string()))
            .await;
        self.sessions
            .lock()
            .await
            .retain(|key, _| !key.starts_with(&format!("{credential_id}\0")));
        self.problems.lock().await.remove(credential_id);
    }

    /// Stop the shared children of servers that are gone, no longer shared or changed.
    pub async fn reconcile(&self, live: &(dyn Fn(&str) -> Option<(String, HostMcpRecord)> + Sync)) {
        self.processes.reconcile(live).await;
    }

    /// Autonomics is quitting: every token stops working and every child is killed.
    pub async fn close(&self) {
        self.grants.clear().await;
        self.sessions.lock().await.clear();
        self.problems.lock().await.clear();
        self.processes.close().await;
    }

    fn admit<'a>(&'a self, method: RelayMethod) -> Option<Slot<'a>> {
        let pool = match method {
            RelayMethod::Delete => Pool::Cleanup,
            _ => Pool::Call,
        };
        let mut open = self
            .admission
            .open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (calls, cleanup) = *open;
        let full = match pool {
            Pool::Call => calls >= CALL_LIMIT,
            Pool::Cleanup => cleanup >= CLEANUP_LIMIT,
        };
        if full {
            return None;
        }
        *open = match pool {
            Pool::Call => (calls + 1, cleanup),
            Pool::Cleanup => (calls, cleanup + 1),
        };
        Some(Slot(&self.admission, pool))
    }

    /// One request a harness made to the relay.
    pub async fn handle(&self, request: RelayRequest) -> RelayReply {
        // A browser page can reach loopback too; a harness sends no Origin.
        if request.origin.is_some() {
            return RelayReply::refused(403, "Not allowed.");
        }
        if request.method == RelayMethod::Other {
            return RelayReply::method_not_allowed();
        }
        let Some(token) = request.token.as_deref().filter(|token| !token.is_empty()) else {
            return RelayReply::refused(401, "This tool needs the session's Autonomics MCP token.");
        };
        let Some(session_id) = self.grants.session_for_target(token, &request.target).await else {
            // Every token is a hash here, so an unknown one and one that
            // reaches no such server are told apart by nothing it could use.
            return RelayReply::refused(401, "This tool needs the session's Autonomics MCP token.");
        };
        let Some(_slot) = self.admit(request.method) else {
            return RelayReply::refused(429, "Too many tool calls at once.");
        };
        match &request.target {
            RelayTarget::Builtin(id) => self.dispatch_builtin(id, &session_id, &request).await,
            RelayTarget::Process(id) => {
                // Read the server once per request: an edit made anywhere
                // applies on the next one.
                let server = self.source.shared_server(id).await;
                self.processes
                    .handle(id, &request, &|_| server.clone(), request.normalize)
                    .await
            }
            RelayTarget::Credential(id) => self.forward(id, &request).await,
        }
    }

    /// Connect to `target` the way a harness would, through the relay, and
    /// list its tools: the health check of a server's row.
    pub async fn probe(&self, target: &RelayTarget) -> McpProbeReport {
        let started = std::time::Instant::now();
        let probe_id = format!("probe:{}", uuid::Uuid::new_v4());
        let reach = BTreeSet::from([target.clone()]);
        let token = match self.grants.grant(&probe_id, reach).await {
            Ok(token) => token,
            Err(error) => {
                return McpProbeReport {
                    ok: false,
                    latency_ms: 0,
                    tool_count: None,
                    tools: Vec::new(),
                    error: Some(error.to_string()),
                };
            }
        };
        let outcome = self
            .list_tools(ProbeDispatch::Relay {
                target: target.clone(),
                token,
            })
            .await;
        self.grants.revoke(&probe_id).await;
        McpProbeReport {
            latency_ms: started.elapsed().as_millis() as u64,
            ..probe_report(outcome)
        }
    }

    /// As [`Self::probe`] for a command server Autonomics would start once for
    /// every session: started for the check, and stopped when its session ends.
    pub async fn probe_shared(&self, record: &HostMcpRecord) -> McpProbeReport {
        let started = std::time::Instant::now();
        let outcome = self
            .list_tools(ProbeDispatch::Shared {
                record: record.clone(),
            })
            .await;
        McpProbeReport {
            latency_ms: started.elapsed().as_millis() as u64,
            ..probe_report(outcome)
        }
    }

    /// Open a session, list its tools and end the session: what both probes do.
    async fn list_tools(&self, dispatch: ProbeDispatch) -> std::result::Result<Vec<Value>, String> {
        let initialized = self
            .probe_post(
                &dispatch,
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": crate::mcp::oauth::PROTOCOL_VERSION, "capabilities": {}, "clientInfo": { "name": "autonomics", "version": "probe" } }
                }),
                None,
            )
            .await;
        if initialized.status != 200 {
            return Err(answer_text(&initialized));
        }
        let session = header(&initialized.headers, "mcp-session-id").map(ToOwned::to_owned);
        let _ = self
            .probe_post(
                &dispatch,
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                session.clone(),
            )
            .await;
        let listed = self
            .probe_post(
                &dispatch,
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
                session,
            )
            .await;
        if listed.status != 200 {
            return Err(answer_text(&listed));
        }
        let parsed: Value = serde_json::from_slice(&listed.body)
            .map_err(|_| "the server's answer is not JSON".to_string())?;
        parsed["result"]["tools"]
            .as_array()
            .cloned()
            .ok_or_else(|| answer_text(&listed))
    }

    async fn probe_post(
        &self,
        dispatch: &ProbeDispatch,
        body: Value,
        session: Option<String>,
    ) -> RelayReply {
        match dispatch {
            ProbeDispatch::Relay { target, token } => {
                let mut request = RelayRequest::new("POST", target.clone(), false);
                request.token = Some(token.clone());
                request.body = Some(serde_json::to_vec(&body).unwrap_or_default());
                request.mcp_session_id = session;
                self.handle(request).await
            }
            ProbeDispatch::Shared { record } => {
                let target = RelayTarget::Process(record.id.clone());
                let mut request = RelayRequest::new("POST", target, false);
                request.body = Some(serde_json::to_vec(&body).unwrap_or_default());
                request.mcp_session_id = session;
                let record_owned = record.clone();
                self.processes
                    .handle(
                        record.id.as_str(),
                        &request,
                        &move |_| Some(record_owned.clone()),
                        false,
                    )
                    .await
            }
        }
    }

    /// A server Autonomics serves itself: no upstream, the same session rules.
    async fn dispatch_builtin(
        &self,
        id: &str,
        session_id: &str,
        request: &RelayRequest,
    ) -> RelayReply {
        let Some(builtin) = self.builtins.read().await.get(id).cloned() else {
            return RelayReply::not_found("Autonomics serves no such server.");
        };
        match request.method {
            RelayMethod::Delete => return RelayReply::no_content(),
            RelayMethod::Post => {}
            _ => return RelayReply::method_not_allowed(),
        }
        let Some(body) = request.body.as_deref() else {
            return RelayReply::parse_error();
        };
        let Some(parsed) = parse_body(Some(body)) else {
            return RelayReply::parse_error();
        };
        let is_batch = parsed.is_array();
        let mut responses = Vec::new();
        for message in messages_of(&parsed) {
            if let Some(response) = builtin.dispatch(Some(session_id), &message).await {
                responses.push(response);
            }
        }
        if responses.is_empty() {
            return RelayReply::accepted();
        }
        if request.normalize {
            let ids = tools_list_request_ids(body);
            for response in &mut responses {
                if ids.contains(response.get("id").unwrap_or(&Value::Null))
                    && let Some(next) = response.get("result").and_then(normalize_tools_list_result)
                {
                    response["result"] = next;
                }
            }
        }
        let payload = if is_batch {
            Value::Array(responses)
        } else {
            responses.into_iter().next().unwrap_or(Value::Null)
        };
        RelayReply::json(serde_json::to_vec(&payload).unwrap_or_default())
    }

    /// Send the call with the credential's headers; the deadline covers only
    /// the wait for the answer's headers.
    async fn send_upstream(
        &self,
        answer: &CredentialAnswer,
        request: &RelayRequest,
        body: Option<&[u8]>,
    ) -> std::result::Result<(u16, RelayReply), Refused> {
        let CredentialAnswer::Ready {
            url,
            headers: saved,
            ..
        } = answer
        else {
            return Err(Refused::Unreachable);
        };
        let named = connection_headers(header(&request.headers, "connection"));
        let saved_names: HashSet<String> =
            saved.keys().map(|key| key.to_ascii_lowercase()).collect();
        let mut outgoing = self.http.request(
            match request.method {
                RelayMethod::Get => reqwest::Method::GET,
                RelayMethod::Post => reqwest::Method::POST,
                RelayMethod::Delete => reqwest::Method::DELETE,
                RelayMethod::Other => reqwest::Method::OPTIONS,
            },
            url,
        );
        for (name, value) in &request.headers {
            let lower = name.to_ascii_lowercase();
            if DROPPED_REQUEST_HEADERS.contains(&lower.as_str())
                || lower.starts_with("proxy-")
                || lower.starts_with("sec-fetch-")
                || named.contains(&lower)
                || saved_names.contains(&lower)
            {
                continue;
            }
            outgoing = outgoing.header(name.as_str(), value.as_str());
        }
        // Saved headers win whatever their case.
        for (name, value) in saved {
            outgoing = outgoing.header(name.as_str(), value.as_str());
        }
        if let Some(body) = body {
            outgoing = outgoing.body(body.to_vec());
        }
        let deadline = match request.method {
            RelayMethod::Post => POST_HEADERS_DEADLINE,
            _ => OTHER_HEADERS_DEADLINE,
        };
        let sent = match tokio::time::timeout(deadline, outgoing.send()).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => return Err(Refused::Unreachable),
            Err(_) => return Err(Refused::Late),
        };
        let status = sent.status().as_u16();
        // fetch keeps custom headers across a redirect to another host, so
        // none is followed.
        if (300..400).contains(&status) {
            return Err(Refused::Redirected);
        }
        let response_headers: Vec<(String, String)> = sent
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_ascii_lowercase(), value.to_string()))
            })
            .collect();
        // The status as the server gave it (the reply passes a 401 on as 403).
        let raw_status = status;
        let bytes = sent.bytes().await.map_err(|_| Refused::Unreachable)?;
        Ok((
            raw_status,
            upstream_reply(status, &response_headers, bytes.to_vec(), request),
        ))
    }

    /// A server with saved values, or one Autonomics signs in to.
    async fn forward(&self, credential_id: &str, request: &RelayRequest) -> RelayReply {
        let body: Option<Vec<u8>> = if request.method == RelayMethod::Post {
            request.body.clone()
        } else {
            None
        };
        let key = credential_id.to_string();
        let mut rejected: Option<String> = None;
        let upstream = loop {
            let answer = self
                .source
                .credential(credential_id, rejected.as_deref())
                .await;
            let ready = match answer {
                CredentialAnswer::Ready { .. } => answer,
                CredentialAnswer::SignInNeeded => {
                    return RelayReply::sign_in_needed(body.as_deref());
                }
                CredentialAnswer::Unavailable => {
                    return RelayReply::unavailable_for(body.as_deref());
                }
                CredentialAnswer::Unreadable => {
                    return RelayReply::answer_each(body.as_deref(), UNAVAILABLE_CODE, UNREADABLE);
                }
                CredentialAnswer::Lost => {
                    return RelayReply::answer_each(body.as_deref(), UNAVAILABLE_CODE, LOST);
                }
                CredentialAnswer::Missing => return RelayReply::not_found(REMOVED),
            };
            let CredentialAnswer::Ready {
                session, bearer, ..
            } = &ready
            else {
                unreachable!("checked above")
            };
            if let Some(session_id) = &request.mcp_session_id {
                let sessions = self.sessions.lock().await;
                let slot = format!("{key}\0{session_id}");
                // Saved headers adopt an unknown session; a sign-in never
                // does, so ended sessions cannot return.
                let known = sessions.get(&slot);
                let ended = match known {
                    None => bearer.is_some(),
                    Some(known) => known != session,
                };
                if ended {
                    return RelayReply::refused(404, SESSION_ENDED);
                }
            }
            let (raw_status, reply) = match self
                .send_upstream(&ready, request, body.as_deref())
                .await
            {
                Ok(answer) => answer,
                Err(Refused::Unreachable) => {
                    return RelayReply::refused(
                        502,
                        "Autonomics couldn't reach this tool's server.",
                    );
                }
                Err(Refused::Late) => {
                    return RelayReply::refused(504, "The tool's server didn't answer in time.");
                }
                Err(Refused::Redirected) => {
                    return RelayReply::refused(
                        502,
                        "The tool's server redirected; Autonomics won't send its saved values elsewhere.",
                    );
                }
            };
            // Only Autonomics's own sign-in can renew a refused token; saved
            // headers are passed on as refused.
            if raw_status == 401 && bearer.is_some() {
                if rejected.is_some() {
                    // A token fresh from the app was refused too: only a new
                    // sign-in helps.
                    return RelayReply::sign_in_needed(body.as_deref());
                }
                rejected = bearer.clone();
                continue;
            }
            break (reply, ready);
        };
        let (upstream, ready) = upstream;
        let CredentialAnswer::Ready {
            session, bearer, ..
        } = &ready
        else {
            unreachable!("checked above")
        };
        if upstream.status == 401 || upstream.status == 403 {
            let problem = refusal_problem(
                header(&upstream.headers, "www-authenticate"),
                bearer.as_deref(),
            );
            tracing::warn!(target: "acp_mcp", "{credential_id} refused with {}", upstream.status);
            self.problems.lock().await.insert(key.clone(), problem);
        } else if upstream.status < 400 {
            self.problems.lock().await.remove(&key);
        }
        if let Some(returned) = header(&upstream.headers, "mcp-session-id") {
            self.sessions
                .lock()
                .await
                .insert(format!("{key}\0{returned}"), session.clone());
        }
        if request.method == RelayMethod::Delete
            && let Some(session_id) = &request.mcp_session_id
            && upstream.status < 400
        {
            self.sessions
                .lock()
                .await
                .remove(&format!("{key}\0{session_id}"));
        }
        upstream
    }
}

/// An upstream answer as the relay passes it back.
fn upstream_reply(
    status: u16,
    headers: &[(String, String)],
    body: Vec<u8>,
    request: &RelayRequest,
) -> RelayReply {
    let named = connection_headers(
        header(headers, "connection")
            .map(|value| value.to_string())
            .as_deref(),
    );
    let mut out: Vec<(String, String)> = headers
        .iter()
        .filter(|(name, _)| {
            let name = name.as_str();
            !HOP_BY_HOP.contains(&name)
                && !DROPPED_RESPONSE_HEADERS.contains(&name)
                && !name.starts_with("proxy-")
                && !named.contains(name)
        })
        .cloned()
        .collect();
    // A refusal is passed on as 403 so neither harness starts a sign-in
    // against the relay.
    let status = if status == 401 { 403 } else { status };
    let content_type = header(headers, "content-type").unwrap_or("").to_string();
    let body = if request.normalize
        && request.method == RelayMethod::Post
        && (200..300).contains(&status)
        && status != 204
        && request.body.as_ref().is_some_and(|sent| {
            sent.len() <= MAX_TOOLS_LIST_REQUEST_BYTES
                && sent.windows(10).any(|window| window == b"tools/list")
        }) {
        let ids = request
            .body
            .as_deref()
            .map(tools_list_request_ids)
            .unwrap_or_default();
        if ids.is_empty() || !may_need_schema_normalization(&body) {
            body
        } else {
            normalize_tools_list_body(&body, &content_type, &ids).unwrap_or(body)
        }
    } else {
        body
    };
    out.push(("content-length".into(), body.len().to_string()));
    RelayReply::with(status, out, body)
}

impl RelayReply {
    fn sign_in_needed(body: Option<&[u8]>) -> Self {
        // The caller has already read the method; a non-POST is told 405 below.
        answer_each_request(RelayMethod::Post, body, SIGN_IN_NEEDED_CODE, SIGN_IN_NEEDED)
    }

    fn answer_each(body: Option<&[u8]>, code: i64, text: &str) -> Self {
        answer_each_request(RelayMethod::Post, body, code, text)
    }

    /// Whether the reply carries the "sign in" answer.
    pub fn is_sign_in_needed(&self) -> bool {
        self.body
            .windows(SIGN_IN_NEEDED.len())
            .any(|window| window == SIGN_IN_NEEDED.as_bytes())
    }

    /// A 502 whose body names each request's id, so the harness ties the
    /// failure to that call.
    pub fn unavailable_for(body: Option<&[u8]>) -> Self {
        let errors =
            parse_body(body).and_then(|parsed| errors_for(&parsed, UNAVAILABLE_CODE, UNAVAILABLE));
        let payload = errors
            .map(|errors| serde_json::to_vec(&errors).unwrap_or_default())
            .unwrap_or_else(|| {
                serde_json::to_vec(&json!({ "error": UNAVAILABLE })).unwrap_or_default()
            });
        Self::with(502, json_headers(), payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A stand-in upstream MCP server on this machine.
    struct Upstream {
        port: u16,
        hits: Arc<Mutex<Vec<(String, String, String)>>>,
    }

    impl Upstream {
        async fn start(
            handler: impl Fn(&str, &[(String, String)], &str) -> (u16, &'static str, String)
            + Send
            + Sync
            + 'static,
        ) -> Self {
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let hits = Arc::new(Mutex::new(Vec::new()));
            let handler = Arc::new(handler);
            let log = Arc::clone(&hits);
            tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let handler = Arc::clone(&handler);
                    let log = Arc::clone(&log);
                    tokio::spawn(async move {
                        let mut buffer = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let (head, body) = loop {
                            let Ok(read) = stream.read(&mut chunk).await else {
                                return;
                            };
                            if read == 0 {
                                return;
                            }
                            buffer.extend_from_slice(&chunk[..read]);
                            if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&buffer[..at]).to_string();
                                let length = head
                                    .lines()
                                    .filter_map(|line| {
                                        let (name, value) = line.split_once(':')?;
                                        name.eq_ignore_ascii_case("content-length")
                                            .then(|| value.trim().parse::<usize>().ok())?
                                    })
                                    .next()
                                    .unwrap_or(0);
                                if buffer.len() >= at + 4 + length {
                                    break (head, buffer[at + 4..at + 4 + length].to_vec());
                                }
                            }
                        };
                        let mut request =
                            head.lines().next().unwrap_or_default().split_whitespace();
                        let method = request.next().unwrap_or_default().to_string();
                        let target = request.next().unwrap_or_default().to_string();
                        let headers: Vec<(String, String)> = head
                            .lines()
                            .skip(1)
                            .filter_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                Some((name.trim().to_ascii_lowercase(), value.trim().to_string()))
                            })
                            .collect();
                        let body = String::from_utf8_lossy(&body).to_string();
                        log.lock().await.push((
                            method.clone(),
                            target.clone(),
                            format!("{headers:?}\n{body}"),
                        ));
                        let (status, content_type, body) = handler(&method, &headers, &body);
                        let head = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(body.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    });
                }
            });
            Self { port, hits }
        }

        fn url(&self) -> String {
            format!("http://127.0.0.1:{}/mcp", self.port)
        }
    }

    /// Saved headers for one credential, or a sign-in; whatever the test sets.
    #[derive(Default)]
    struct Source {
        credentials: Mutex<HashMap<String, CredentialAnswer>>,
        servers: Mutex<HashMap<String, (HostMcpRecord, u32)>>,
        asked: Mutex<Vec<(String, Option<String>)>>,
    }

    #[async_trait::async_trait]
    impl CredentialSource for Source {
        async fn credential(
            &self,
            credential_id: &str,
            rejected: Option<&str>,
        ) -> CredentialAnswer {
            self.asked
                .lock()
                .await
                .push((credential_id.to_string(), rejected.map(ToOwned::to_owned)));
            self.credentials
                .lock()
                .await
                .get(credential_id)
                .cloned()
                .unwrap_or(CredentialAnswer::Missing)
        }

        async fn shared_server(&self, server_id: &str) -> Option<HostMcpRecord> {
            self.servers
                .lock()
                .await
                .get(server_id)
                .map(|(server, _)| server.clone())
        }
    }

    struct Builtin(AtomicUsize);

    #[async_trait::async_trait]
    impl BuiltinMcp for Builtin {
        async fn dispatch(&self, _session_id: Option<&str>, request: &Value) -> Option<Value> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let id = request.get("id")?;
            Some(rpc_ok(
                id.clone(),
                json!({ "tools": [{ "name": "wiki_search", "inputSchema": { "type": "object", "properties": { "query": { "type": "string" }, "rows": { "type": "array" } } } }] }),
            ))
        }
    }

    fn relay(source: Arc<Source>) -> Relay {
        let host = crate::mcp::shared_process::HostEnvironment::default();
        Relay::new(source, SharedMcpProcesses::new(host))
    }

    fn request(method: &str, target: RelayTarget, token: &str, body: Value) -> RelayRequest {
        let mut request = RelayRequest::new(method, target, false);
        request.token = Some(token.to_string());
        request.body = Some(serde_json::to_vec(&body).unwrap_or_default());
        request
    }

    fn json(reply: &RelayReply) -> Value {
        serde_json::from_slice(&reply.body).unwrap_or(Value::Null)
    }

    #[test]
    fn a_path_names_a_server_and_the_normalization_flag() {
        assert_eq!(
            relay_tool_path(
                "/mcp-relay/servers/cred-0001/mcp",
                Some("normalize=array-items")
            ),
            Some((RelayTarget::Credential("cred-0001".into()), true))
        );
        assert_eq!(
            relay_tool_path("/mcp-relay/processes/srv-000001/mcp", None),
            Some((RelayTarget::Process("srv-000001".into()), false))
        );
        assert_eq!(
            relay_tool_path(
                "/mcp-relay/builtin/autonomics-research/mcp",
                Some("x=1&normalize=array-items")
            ),
            Some((RelayTarget::Builtin("autonomics-research".into()), true))
        );
        for other in [
            "/mcp-relay/servers/short/mcp",
            "/mcp-relay/servers/cred-0001/other",
            "/mcp-relay/unknown/cred-0001/mcp",
            "/mcp/servers/cred-0001/mcp",
            "/mcp-relay/servers/has.dot/mcp",
        ] {
            assert_eq!(relay_tool_path(other, None), None, "{other}");
        }
        let server = relay_server_url("http://127.0.0.1:4000", "cred-0001", true);
        assert_eq!(
            server,
            "http://127.0.0.1:4000/mcp-relay/servers/cred-0001/mcp?normalize=array-items"
        );
        let (path, query) = server
            .trim_start_matches("http://127.0.0.1:4000")
            .split_once('?')
            .unwrap();
        assert_eq!(
            relay_tool_path(path, Some(query)),
            Some((RelayTarget::Credential("cred-0001".into()), true))
        );
        assert_eq!(
            relay_process_url("http://127.0.0.1:4000", "srv-000001", false),
            "http://127.0.0.1:4000/mcp-relay/processes/srv-000001/mcp"
        );
    }

    #[tokio::test]
    async fn a_grant_opens_only_what_its_session_was_given() {
        let grants = RelayGrants::default();
        let reach = BTreeSet::from([RelayTarget::Credential("cred-0001".into())]);
        let token = grants.grant("session-1", reach).await.unwrap();
        assert_eq!(token.len(), 43);
        assert_eq!(
            grants
                .session_for_target(&token, &RelayTarget::Credential("cred-0001".into()))
                .await
                .as_deref(),
            Some("session-1")
        );
        assert!(
            grants
                .allows(&token, &RelayTarget::Credential("cred-0001".into()))
                .await
        );
        assert!(
            !grants
                .allows(&token, &RelayTarget::Credential("cred-0002".into()))
                .await
        );
        assert!(
            !grants
                .allows("forged", &RelayTarget::Credential("cred-0001".into()))
                .await
        );
        // Granting again keeps the token and replaces what it reaches.
        assert_eq!(
            grants
                .grant(
                    "session-1",
                    BTreeSet::from([RelayTarget::Credential("cred-0002".into())])
                )
                .await
                .unwrap(),
            token
        );
        assert_eq!(
            grants.token_of("session-1").await.as_deref(),
            Some(token.as_str())
        );
        assert_eq!(grants.token_of("session-none").await, None);
        assert!(
            !grants
                .allows(&token, &RelayTarget::Credential("cred-0001".into()))
                .await
        );
        assert!(
            grants
                .allows(&token, &RelayTarget::Credential("cred-0002".into()))
                .await
        );
        // A removed server, or a stopped session, ends its reach.
        grants
            .drop_target(&RelayTarget::Credential("cred-0002".into()))
            .await;
        assert!(
            !grants
                .allows(&token, &RelayTarget::Credential("cred-0002".into()))
                .await
        );
        grants
            .grant(
                "session-1",
                BTreeSet::from([RelayTarget::Builtin("x".into())]),
            )
            .await
            .unwrap();
        grants.revoke("session-1").await;
        assert!(
            !grants
                .allows(&token, &RelayTarget::Builtin("x".into()))
                .await
        );
    }

    #[tokio::test]
    async fn the_relay_adds_saved_values_and_never_leaks_them() {
        let upstream = Upstream::start(|_, headers, _| {
            if headers.iter().any(|(name, value)| name == "x-api-key" && value == "sk-live") {
                (
                    200,
                    "application/json",
                    r#"{"jsonrpc":"2.0","id":7,"result":{"tools":[{"name":"echo","inputSchema":{"type":"object","properties":{"rows":{"type":"array"}}}}]},"_session":"ok"}"#.to_string(),
                )
            } else {
                (401, "application/json", r#"{"error":"unauthorized"}"#.to_string())
            }
        })
        .await;
        let source = Arc::new(Source::default());
        let url = upstream.url();
        source.credentials.lock().await.insert(
            "cred-0001".into(),
            CredentialAnswer::Ready {
                url,
                headers: BTreeMap::from([("x-api-key".to_string(), "sk-live".to_string())]),
                session: "headers-1".to_string(),
                bearer: None,
            },
        );
        let relay = relay(Arc::clone(&source));
        let token = relay
            .grants
            .grant(
                "session-1",
                BTreeSet::from([RelayTarget::Credential("cred-0001".into())]),
            )
            .await
            .unwrap();
        let target = RelayTarget::Credential("cred-0001".into());
        let mut call = request(
            "POST",
            target.clone(),
            &token,
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" }),
        );
        call.headers = vec![
            ("content-type".into(), "application/json".into()),
            ("authorization".into(), format!("Bearer {token}")),
            ("cookie".into(), "session=abc".into()),
            ("x-api-key".into(), "the-harnesss-own-value".into()),
            ("x-trace".into(), "kept".into()),
        ];
        let reply = relay.handle(call).await;
        assert_eq!(
            reply.status,
            200,
            "{}",
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(json(&reply)["result"]["tools"][0]["name"], "echo");
        // The upstream got the saved key, not the relay credential or the harness's own key.
        let hits = upstream.hits.lock().await;
        let sent = &hits[0].2;
        assert!(sent.contains(r#"("x-api-key", "sk-live")"#), "{sent}");
        assert!(sent.contains(r#"("x-trace", "kept")"#));
        assert!(!sent.contains("the-harnesss-own-value"));
        assert!(
            !sent.contains(&token),
            "the relay credential never leaves the relay"
        );
        assert!(!sent.contains("session=abc"));
        drop(hits);
        // Nothing of the saved value comes back.
        assert!(!String::from_utf8_lossy(&reply.body).contains("sk-live"));
    }

    #[tokio::test]
    async fn sign_in_answers_and_session_rules_follow_orca() {
        let source = Arc::new(Source::default());
        let relay = relay(Arc::clone(&source));
        let target = RelayTarget::Credential("cred-0001".into());
        let token = relay
            .grants
            .grant("session-1", BTreeSet::from([target.clone()]))
            .await
            .unwrap();
        let body = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" });
        // The server is gone from the list.
        let reply = relay
            .handle(request("POST", target.clone(), &token, body.clone()))
            .await;
        assert_eq!(reply.status, 404);
        // No sign-in a call could use: never a 401.
        let mut answers = source.credentials.lock().await;
        answers.insert("cred-0001".into(), CredentialAnswer::SignInNeeded);
        drop(answers);
        let reply = relay
            .handle(request("POST", target.clone(), &token, body.clone()))
            .await;
        assert_eq!(reply.status, 200);
        assert_eq!(json(&reply)["error"]["code"], SIGN_IN_NEEDED_CODE);
        assert_eq!(json(&reply)["id"], 3);
        assert_eq!(json(&reply)["error"]["message"], SIGN_IN_NEEDED);
        assert!(reply.is_sign_in_needed());
        // Notifications alone get 202; GET is refused with 405.
        let notice = relay
            .handle(request(
                "POST",
                target.clone(),
                &token,
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            ))
            .await;
        assert_eq!(notice.status, 202);
        // Unavailable, unreadable and lost each say why.
        for (answer, expected) in [
            (CredentialAnswer::Unavailable, UNAVAILABLE),
            (CredentialAnswer::Unreadable, UNREADABLE),
            (CredentialAnswer::Lost, LOST),
        ] {
            source
                .credentials
                .lock()
                .await
                .insert("cred-0001".into(), answer.clone());
            let reply = relay
                .handle(request("POST", target.clone(), &token, body.clone()))
                .await;
            assert_eq!(
                reply.status,
                if matches!(answer, CredentialAnswer::Unavailable) {
                    502
                } else {
                    200
                }
            );
            assert_eq!(json(&reply)["error"]["message"], expected);
        }
        // An OAuth sign-in: a 401 is refreshed once, then "sign in".
        let upstream = Upstream::start(|_, headers, _| {
            let bearer = headers
                .iter()
                .find(|(name, _)| name == "authorization")
                .map(|(_, value)| value.clone());
            match bearer.as_deref() {
                Some("Bearer at-2") => (
                    200,
                    "application/json",
                    r#"{"jsonrpc":"2.0","id":3,"result":{"tools":[]}}"#.into(),
                ),
                Some(_) => (401, "application/json", r#"{"error":"expired"}"#.into()),
                None => (403, "application/json", "{}".into()),
            }
        })
        .await;
        let url = upstream.url();
        let ready = |token: &str| CredentialAnswer::Ready {
            url: url.clone(),
            headers: BTreeMap::from([("authorization".to_string(), format!("Bearer {token}"))]),
            session: format!("oauth-{token}"),
            bearer: Some(token.to_string()),
        };
        {
            let mut answers = source.credentials.lock().await;
            answers.insert("cred-0001".into(), ready("at-1"));
        }
        let reply = relay
            .handle(request("POST", target.clone(), &token, body.clone()))
            .await;
        assert_eq!(
            reply.status,
            200,
            "{}",
            String::from_utf8_lossy(&reply.body)
        );
        let asked = source.asked.lock().await;
        assert_eq!(
            asked.last().unwrap(),
            &("cred-0001".to_string(), Some("at-1".to_string())),
            "the refused bearer asks for one refresh"
        );
        drop(asked);
        // A sign-in never adopts an unknown session…
        let mut with_session = request("POST", target.clone(), &token, body.clone());
        with_session.mcp_session_id = Some("never-seen".into());
        assert_eq!(relay.handle(with_session).await.status, 404);
        // …and a saved-headers credential does.
        source.credentials.lock().await.insert(
            "cred-0001".into(),
            CredentialAnswer::Ready {
                url: url.clone(),
                headers: BTreeMap::from([("authorization".to_string(), "Bearer at-2".into())]),
                session: "headers".into(),
                bearer: None,
            },
        );
        let mut with_session = request("POST", target.clone(), &token, body.clone());
        with_session.mcp_session_id = Some("fresh".into());
        assert_eq!(relay.handle(with_session).await.status, 200);
        // The upstream's 401 reaches the harness as 403.
        source.credentials.lock().await.insert(
            "cred-0001".into(),
            CredentialAnswer::Ready {
                url: url.clone(),
                headers: BTreeMap::from([("authorization".to_string(), "Bearer at-1".into())]),
                session: "headers".into(),
                bearer: None,
            },
        );
        assert_eq!(
            relay
                .handle(request("POST", target.clone(), &token, body.clone()))
                .await
                .status,
            403
        );
        assert!(relay.last_problem("cred-0001").await.is_some());
        relay.credential_ended("cred-0001").await;
        assert!(!relay.grants.allows(&token, &target).await);
        assert!(relay.last_problem("cred-0001").await.is_none());
    }

    #[tokio::test]
    async fn everything_but_the_harness_is_refused() {
        let source = Arc::new(Source::default());
        let relay = relay(Arc::clone(&source));
        relay
            .register_builtin(BUILTIN_RESEARCH, Arc::new(Builtin(AtomicUsize::new(0))))
            .await;
        let target = RelayTarget::Builtin(BUILTIN_RESEARCH.to_string());
        let token = relay
            .grants
            .grant("session-1", BTreeSet::from([target.clone()]))
            .await
            .unwrap();
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        // No token, a forged token, a browser page, an unknown method.
        assert_eq!(
            relay
                .handle(request("POST", target.clone(), "", body.clone()))
                .await
                .status,
            401
        );
        assert_eq!(
            relay
                .handle(request("POST", target.clone(), "forged", body.clone()))
                .await
                .status,
            401
        );
        let mut browser = request("POST", target.clone(), &token, body.clone());
        browser.origin = Some("https://page.example.test".into());
        assert_eq!(relay.handle(browser).await.status, 403);
        assert_eq!(
            relay
                .handle(request("PUT", target.clone(), &token, body.clone()))
                .await
                .status,
            405
        );
        assert_eq!(
            relay
                .handle(request("GET", target.clone(), &token, body.clone()))
                .await
                .status,
            405
        );
        // A body that is not JSON.
        let mut raw = request("POST", target.clone(), &token, Value::Null);
        raw.body = Some(b"{not json".to_vec());
        assert_eq!(relay.handle(raw).await.status, 400);
        // The built-in server answers, and its arrays are normalized on request.
        let reply = relay
            .handle(request("POST", target.clone(), &token, body.clone()))
            .await;
        assert_eq!(reply.status, 200);
        assert!(
            json(&reply)["result"]["tools"][0]["inputSchema"]["properties"]["rows"]
                .get("items")
                .is_none()
        );
        let mut normalized = request("POST", target.clone(), &token, body.clone());
        normalized.normalize = true;
        let reply = relay.handle(normalized).await;
        assert_eq!(
            json(&reply)["result"]["tools"][0]["inputSchema"]["properties"]["rows"]["items"]["type"],
            "string"
        );
        // A notification is not answered.
        assert_eq!(
            relay
                .handle(request(
                    "POST",
                    target.clone(),
                    &token,
                    json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
                ))
                .await
                .status,
            202
        );
        // An unknown built-in.
        let other = RelayTarget::Builtin("no-such-server".into());
        let other_token = relay
            .grants
            .grant("session-2", BTreeSet::from([other.clone()]))
            .await
            .unwrap();
        assert_eq!(
            relay
                .handle(request("POST", other, &other_token, body.clone()))
                .await
                .status,
            404
        );
        // The probe lists the tools the way a harness would see them.
        let report = relay.probe(&target).await;
        assert!(report.ok, "{report:?}");
        assert_eq!(report.tool_count, Some(1));
        assert_eq!(report.tools, vec!["wiki_search".to_string()]);
    }

    #[tokio::test]
    async fn upstream_failures_are_refusals_with_a_status() {
        // A Location header needs raw control: answer with a tiny custom listener.
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut chunk = [0u8; 2048];
                    let _ = stream.read(&mut chunk).await;
                    let head = "HTTP/1.1 302 Found\r\nlocation: https://other.example.test/mcp\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        let source = Arc::new(Source::default());
        let redirect_url = format!("http://127.0.0.1:{port}/mcp");
        source.credentials.lock().await.insert(
            "cred-0001".into(),
            CredentialAnswer::Ready {
                url: redirect_url,
                headers: BTreeMap::new(),
                session: "s".into(),
                bearer: None,
            },
        );
        let relay = relay(Arc::clone(&source));
        let target = RelayTarget::Credential("cred-0001".into());
        let token = relay
            .grants
            .grant("session-1", BTreeSet::from([target.clone()]))
            .await
            .unwrap();
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let reply = relay
            .handle(request("POST", target.clone(), &token, body.clone()))
            .await;
        assert_eq!(reply.status, 502);
        assert!(String::from_utf8_lossy(&reply.body).contains("redirected"));
        // Nothing listening.
        source.credentials.lock().await.insert(
            "cred-0001".into(),
            CredentialAnswer::Ready {
                url: "http://127.0.0.1:9/mcp".into(),
                headers: BTreeMap::new(),
                session: "s".into(),
                bearer: None,
            },
        );
        let reply = relay
            .handle(request("POST", target.clone(), &token, body.clone()))
            .await;
        assert_eq!(reply.status, 502);
        assert!(String::from_utf8_lossy(&reply.body).contains("couldn't reach"));
    }

    #[tokio::test]
    async fn a_tools_list_answer_is_normalized_as_json_or_sse() {
        let upstream = Upstream::start(|_, headers, body| {
            let sse = headers.iter().any(|(name, _)| name == "x-sse");
            if !body.contains("tools/list") {
                return (200, "application/json", r#"{"jsonrpc":"2.0","id":9,"result":{}}"#.into());
            }
            if sse {
                (
                    200,
                    "text/event-stream",
                    "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":5,\"result\":{\"tools\":[]}}\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"tools\":[{\"name\":\"rows\",\"inputSchema\":{\"type\":\"object\",\"properties\":{\"rows\":{\"type\":\"array\"}},\"pattern\":\"(?=x)y\"}}]}}\n\n".into(),
                )
            } else {
                (
                    200,
                    "application/json",
                    r#"{"jsonrpc":"2.0","id":4,"result":{"tools":[{"name":"rows","inputSchema":{"type":"object","properties":{"rows":{"type":"array"}}}}]}}"#.into(),
                )
            }
        })
        .await;
        let source = Arc::new(Source::default());
        let url = upstream.url();
        source.credentials.lock().await.insert(
            "cred-0001".into(),
            CredentialAnswer::Ready {
                url,
                headers: BTreeMap::new(),
                session: "s".into(),
                bearer: None,
            },
        );
        let relay = relay(Arc::clone(&source));
        let target = RelayTarget::Credential("cred-0001".into());
        let token = relay
            .grants
            .grant("session-1", BTreeSet::from([target.clone()]))
            .await
            .unwrap();
        // JSON.
        let mut call = request(
            "POST",
            target.clone(),
            &token,
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
        );
        call.normalize = true;
        let reply = relay.handle(call).await;
        assert_eq!(
            json(&reply)["result"]["tools"][0]["inputSchema"]["properties"]["rows"]["items"]["type"],
            "string"
        );
        // SSE: the matching event is rewritten, the other kept byte for byte.
        let mut call = request(
            "POST",
            target.clone(),
            &token,
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
        );
        call.normalize = true;
        call.headers.push(("x-sse".into(), "1".into()));
        let reply = relay.handle(call).await;
        let text = String::from_utf8_lossy(&reply.body).to_string();
        assert!(text.contains("event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":5,\"result\":{\"tools\":[]}}\r\n\r\n"), "{text}");
        assert!(text.contains(r#""items":{"type":"string"}"#), "{text}");
        assert!(
            !text.contains("pattern"),
            "a pattern Go cannot compile is dropped: {text}"
        );
        // Without the flag nothing is touched.
        let mut call = request(
            "POST",
            target.clone(),
            &token,
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
        );
        call.headers.push(("x-sse".into(), "1".into()));
        let reply = relay.handle(call).await;
        assert!(String::from_utf8_lossy(&reply.body).contains("pattern"));
    }
}
