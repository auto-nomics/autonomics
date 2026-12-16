//! Research Information Layer MCP (Model Context Protocol) server surface at `/mcp`.
//!
//! Exposes a strictly curated, read-first tool and resource surface over
//! Streamable HTTP JSON-RPC 2.0 so external ACP harnesses (Claude Code, Codex,
//! Antigravity, Gemini CLI, OpenCode, ...) injected with
//! `http://127.0.0.1:<port>/mcp` can query Autonomics's Wiki, Bibliography,
//! and VFS without being able to mutate or delete curated knowledge, spawn
//! agents, or recurse into ACP:
//!
//! - **Wiki (read-only)**: `wiki_search`, `wiki_list`, `wiki_get`, `wiki_links`,
//!   `wiki_mentions`, `wiki_citations`, `wiki_versions`, `wiki_attachments`,
//!   `wiki_get_attachment`, `wiki_get_demo`.
//! - **Wiki Artifact Provenance (append-only)**: `wiki_attach_artifact` so
//!   external harnesses can formally register generated figures, tables, or
//!   scripts back against a Wiki entry / plan step.
//! - **Bibliography (read-only)**: `bib_list_collection`, `bib_search_library`,
//!   `bib_get_article`, `bib_resolve_citekeys`, `bib_read_figure`.
//! - **VFS Resources (read-only)**: `resources/list`, `resources/templates/list`,
//!   and `resources/read` (bounded UTF-8 text reads up to 1 MiB).

use std::sync::Arc;
use std::time::Duration;

use agentik_core::tools::{
    ProgressBuffer, ProgressLog, ToolContext, ToolRegistration, ToolRegistry,
};
use agentik_types::tools::{ToolInputSchema, ToolResult, ToolResultBlock, ToolResultContent};
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use runtime::SharedInfra;
use serde_json::{Value, json};
use vfs::OpendalFileStorage;
use vfs::browse::{self, VfsEntry};

/// Agent attribution recorded when external MCP callers attach artifacts.
pub const MCP_AGENT_ID: &str = "acp-mcp";

/// Latest MCP protocol version advertised by this server.
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Older MCP protocol versions accepted transparently during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];

/// Entries per `resources/list` page.
const RESOURCE_PAGE_LIMIT: usize = 200;

/// Upper bound for `resources/read` text bodies (1 MiB, matching `/api/v1/vfs/text`).
const RESOURCE_READ_MAX_BYTES: usize = 1024 * 1024;

/// Shared MCP handler state built once at gateway startup from [`SharedInfra`].
#[derive(Clone)]
pub struct McpServer {
    registry: Arc<ToolRegistry>,
    vfs: Arc<OpendalFileStorage>,
    version: &'static str,
}

impl McpServer {
    /// Assemble the curated Research Information Layer MCP surface from
    /// daemon-wide shared infrastructure.
    pub fn from_infra(infra: &SharedInfra, version: &'static str) -> Self {
        let mut registrations: Vec<ToolRegistration> = Vec::new();
        registrations.extend(wiki::tools::wiki_read_registrations(Arc::clone(
            &infra.wiki,
        )));
        if let Some(store) = infra.wiki.artifact_store() {
            registrations.push(wiki::tools::artifact_registration(store, MCP_AGENT_ID));
        }
        registrations.extend(bib_base::bib_read_registrations(Arc::clone(&infra.bib)));

        let mut registry = ToolRegistry::new();
        registry
            .register_all(registrations)
            .expect("MCP research information-layer tool names must be unique");

        Self {
            registry: Arc::new(registry),
            vfs: Arc::clone(&infra.file_storage),
            version,
        }
    }

    /// Build the axum router mounted at `/mcp`.
    ///
    /// Per the MCP Streamable HTTP specification, `POST /mcp` serves JSON-RPC
    /// requests/notifications, `DELETE /mcp` acknowledges session teardown, and
    /// `GET /mcp` returns `405 Method Not Allowed` because this server does not
    /// open unsolicited server-to-client SSE streams.
    pub fn router(self) -> Router {
        Router::new()
            .route(
                "/mcp",
                post(handle_post)
                    .delete(handle_delete)
                    .get(handle_get_unsupported),
            )
            .with_state(self)
    }

    /// Dispatch a single JSON-RPC message for in-process callers (such as the
    /// loopback MCP relay serving `builtin/autonomics-research`).
    pub async fn dispatch_rpc(&self, msg: Value) -> Option<Value> {
        self.dispatch_single(msg).await.map(|(resp, _)| resp)
    }

    async fn dispatch_single(&self, msg: Value) -> Option<(Value, Option<String>)> {
        let Some(obj) = msg.as_object() else {
            return Some((
                rpc_error(Value::Null, -32600, "Invalid Request: expected JSON object"),
                None,
            ));
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return id.map(|req_id| {
                (
                    rpc_error(req_id, -32600, "Invalid Request: missing `method`"),
                    None,
                )
            });
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        // JSON-RPC notifications carry no `id` and receive no response body.
        let req_id = id?;

        match method {
            "initialize" => {
                let requested = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(MCP_PROTOCOL_VERSION);
                let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                    requested
                } else {
                    MCP_PROTOCOL_VERSION
                };
                let session_id = uuid::Uuid::new_v4().to_string();
                let result = json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false },
                    },
                    "serverInfo": {
                        "name": "autonomics-research-mcp",
                        "version": self.version,
                    },
                    "instructions": "Autonomics Research Information Layer MCP server. \
                        Use wiki_* tools to search and read curated Wiki entries/canvases, \
                        bib_* tools to search local literature and resolve citekeys, \
                        resources/* to browse/read VFS files, and wiki_attach_artifact to \
                        register generated figures, tables, or scripts back into a Wiki entry."
                });
                Some((rpc_ok(req_id, result), Some(session_id)))
            }
            "ping" => Some((rpc_ok(req_id, json!({})), None)),
            "tools/list" => {
                let tools: Vec<Value> = self
                    .registry
                    .definitions()
                    .into_iter()
                    .map(|def| {
                        json!({
                            "name": def.name,
                            "description": def.description,
                            "inputSchema": tool_input_schema_to_json(&def.input_schema),
                        })
                    })
                    .collect();
                Some((rpc_ok(req_id, json!({ "tools": tools })), None))
            }
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Some((
                        rpc_error(req_id, -32602, "Invalid params: missing tool `name`"),
                        None,
                    ));
                };
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .filter(|v| !v.is_null())
                    .unwrap_or_else(|| json!({}));
                let call_result = self.call_tool(name, arguments).await;
                Some((rpc_ok(req_id, call_result), None))
            }
            "resources/list" => {
                let cursor = params.get("cursor").and_then(Value::as_str);
                match self.list_resources(cursor).await {
                    Ok(res) => Some((rpc_ok(req_id, res), None)),
                    Err((code, msg)) => Some((rpc_error(req_id, code, &msg), None)),
                }
            }
            "resources/templates/list" => Some((
                rpc_ok(
                    req_id,
                    json!({
                        "resourceTemplates": [
                            {
                                "uriTemplate": "local://{+path}",
                                "name": "Autonomics VFS file",
                                "description": "Read-only bounded UTF-8 text file from Autonomics VFS (up to 1 MiB).",
                                "mimeType": "text/plain",
                            }
                        ]
                    }),
                ),
                None,
            )),
            "resources/read" => {
                let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                    return Some((
                        rpc_error(req_id, -32602, "Invalid params: missing resource `uri`"),
                        None,
                    ));
                };
                match self.read_resource(uri).await {
                    Ok(res) => Some((rpc_ok(req_id, res), None)),
                    Err((code, msg)) => Some((rpc_error(req_id, code, &msg), None)),
                }
            }
            other => Some((
                rpc_error(req_id, -32601, &format!("Method not found: `{other}`")),
                None,
            )),
        }
    }

    async fn call_tool(&self, name: &str, arguments: Value) -> Value {
        let Some(registration) = self.registry.get(name) else {
            let available: Vec<String> = self
                .registry
                .definitions()
                .into_iter()
                .map(|d| d.name)
                .collect();
            return mcp_tool_error(format!(
                "Unknown tool '{name}'. Available tools: {}",
                available.join(", ")
            ));
        };

        if let Err(error) = registration.implementation.validate_input(&arguments) {
            return mcp_tool_error(format!("validation failed: {error}"));
        }

        let output: ProgressBuffer = Arc::new(std::sync::Mutex::new(ProgressLog::new()));
        let ctx = ToolContext {
            output: Some(output),
            metadata: Arc::new(std::sync::Mutex::new(Value::Null)),
            session: None,
            invoker: None,
        };

        let implementation = Arc::clone(&registration.implementation);
        let timeout = Duration::from_secs(implementation.timeout_seconds().clamp(5, 300));
        match tokio::time::timeout(
            timeout,
            implementation.execute_with_context(arguments, &ctx),
        )
        .await
        {
            Ok(Ok(result)) => tool_result_to_mcp(result),
            Ok(Err(error)) => mcp_tool_error(format!("tool '{name}' failed: {error}")),
            Err(_) => mcp_tool_error(format!(
                "tool '{name}' timed out after {}s",
                timeout.as_secs()
            )),
        }
    }

    async fn list_resources(&self, cursor: Option<&str>) -> Result<Value, (i64, String)> {
        let (path, offset) = match cursor {
            Some(raw) => decode_cursor(raw)
                .ok_or_else(|| (-32602, format!("invalid pagination cursor `{raw}`")))?,
            None => ("/".to_string(), 0usize),
        };
        let listing = browse::list(
            &self.vfs,
            &path,
            false,
            Some(RESOURCE_PAGE_LIMIT),
            Some(offset),
        )
        .await
        .map_err(browse_err_to_rpc)?;

        let resources: Vec<Value> = listing
            .entries
            .into_iter()
            .map(vfs_entry_to_resource)
            .collect();
        let mut out = json!({ "resources": resources });
        if let Some(next_offset) = listing.next_offset {
            out["nextCursor"] = Value::String(encode_cursor(&listing.path, next_offset));
        }
        Ok(out)
    }

    async fn read_resource(&self, uri: &str) -> Result<Value, (i64, String)> {
        let vpath = resource_uri_to_path(uri);
        let read = browse::read_text(&self.vfs, &vpath, RESOURCE_READ_MAX_BYTES)
            .await
            .map_err(browse_err_to_rpc)?;
        Ok(json!({
            "contents": [
                {
                    "uri": uri,
                    "mimeType": "text/plain",
                    "text": read.contents,
                }
            ]
        }))
    }
}

async fn handle_post(
    State(server): State<McpServer>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(val) => val,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(rpc_error(
                    Value::Null,
                    -32700,
                    &format!("Parse error: {err}"),
                )),
            )
                .into_response();
        }
    };

    let mut session_header = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);

    match payload {
        Value::Array(items) => {
            if items.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(rpc_error(
                        Value::Null,
                        -32600,
                        "Invalid Request: empty JSON-RPC batch",
                    )),
                )
                    .into_response();
            }
            let mut responses = Vec::new();
            for item in items {
                if let Some((resp, new_sid)) = server.dispatch_single(item).await {
                    if let Some(sid) = new_sid {
                        session_header = Some(sid);
                    }
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                return StatusCode::ACCEPTED.into_response();
            }
            build_json_response(Value::Array(responses), session_header)
        }
        single => match server.dispatch_single(single).await {
            Some((resp, new_sid)) => {
                if let Some(sid) = new_sid {
                    session_header = Some(sid);
                }
                build_json_response(resp, session_header)
            }
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

async fn handle_delete() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn handle_get_unsupported() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

fn build_json_response(body: Value, session_id: Option<String>) -> Response {
    let mut response = (StatusCode::OK, axum::Json(body)).into_response();
    if let Some(sid) = session_id
        && let Ok(val) = HeaderValue::from_str(&sid)
    {
        response.headers_mut().insert("mcp-session-id", val);
    }
    response
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

fn tool_input_schema_to_json(schema: &ToolInputSchema) -> Value {
    serde_json::to_value(schema).unwrap_or_else(|_| json!({ "type": "object", "properties": {} }))
}

fn mcp_tool_error(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

fn tool_result_to_mcp(result: ToolResult) -> Value {
    let blocks: Vec<Value> = match result.content {
        ToolResultContent::Text(text) => vec![json!({ "type": "text", "text": text })],
        ToolResultContent::Json(val) => vec![json!({
            "type": "text",
            "text": serde_json::to_string_pretty(&val).unwrap_or_default(),
        })],
        ToolResultContent::Blocks(items) => items
            .into_iter()
            .map(|block| match block {
                ToolResultBlock::Text { text } => json!({ "type": "text", "text": text }),
                ToolResultBlock::Image {
                    source: agentik_types::tools::ImageSource::Base64 { media_type, data },
                } => json!({
                    "type": "image",
                    "data": data,
                    "mimeType": media_type,
                }),
            })
            .collect(),
    };
    json!({
        "content": blocks,
        "isError": result.is_error.unwrap_or(false),
    })
}

fn encode_cursor(path: &str, offset: usize) -> String {
    format!("{path}\n{offset}")
}

fn decode_cursor(cursor: &str) -> Option<(String, usize)> {
    let (path, offset) = cursor.rsplit_once('\n')?;
    let offset = offset.parse().ok()?;
    Some((path.to_string(), offset))
}

fn resource_uri_to_path(uri: &str) -> String {
    let stripped = uri
        .strip_prefix("local://")
        .or_else(|| uri.strip_prefix("vfs://"))
        .unwrap_or(uri);
    if stripped.starts_with('/') {
        stripped.to_string()
    } else {
        format!("/{stripped}")
    }
}

fn vfs_entry_to_resource(entry: VfsEntry) -> Value {
    let uri = entry
        .uri
        .unwrap_or_else(|| format!("local://{}", entry.path.trim_start_matches('/')));
    let mime_type = if entry.is_dir {
        "inode/directory"
    } else {
        "text/plain"
    };
    json!({
        "uri": uri,
        "name": entry.name,
        "description": format!("{} ({} bytes)", entry.path, entry.size),
        "mimeType": mime_type,
    })
}

fn browse_err_to_rpc(err: browse::BrowseError) -> (i64, String) {
    match err {
        browse::BrowseError::NotFound(msg) => (-32002, msg),
        browse::BrowseError::PermissionDenied(msg) => (-32003, msg),
        other => (-32603, other.to_string()),
    }
}
