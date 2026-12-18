//! Research Information Layer MCP (Model Context Protocol) server surface at `/mcp`.
//!
//! Exposes a strictly curated, read-first tool surface over Streamable HTTP
//! JSON-RPC 2.0 so external ACP harnesses (Claude Code, Codex, Antigravity,
//! Gemini CLI, OpenCode, ...) injected with `http://127.0.0.1:<port>/mcp` can
//! query Autonomics's Wiki and Bibliography without being able to mutate or
//! delete curated knowledge, spawn agents, or recurse into ACP:
//!
//! - **Wiki (read-only)**: `wiki_search`, `wiki_list`, `wiki_get`, `wiki_links`,
//!   `wiki_mentions`, `wiki_citations`, `wiki_versions`, `wiki_attachments`,
//!   `wiki_get_attachment`, `wiki_get_demo`.
//! - **Wiki Artifact Provenance (append-only)**: `wiki_attach_artifact` so
//!   external harnesses can formally register generated figures, tables, or
//!   scripts back against a Wiki entry / plan step.
//! - **Bibliography (read-only)**: `bib_list_collection`, `bib_search_library`,
//!   `bib_get_article`, `bib_resolve_citekeys`, `bib_read_figure`.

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

/// Agent attribution recorded when external MCP callers attach artifacts.
pub const MCP_AGENT_ID: &str = "acp-mcp";

/// Latest MCP protocol version advertised by this server.
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Older MCP protocol versions accepted transparently during `initialize`.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];

/// Shared MCP handler state built once at gateway startup from [`SharedInfra`].
#[derive(Clone)]
pub struct McpServer {
    registry: Arc<ToolRegistry>,
    state_dir: std::path::PathBuf,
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
        if let Some(board) = infra.wiki.task_board() {
            registrations.push(wiki::tools::artifact_registration(board, MCP_AGENT_ID));
        }
        registrations.extend(bib_base::bib_read_registrations(Arc::clone(&infra.bib)));

        let mut registry = ToolRegistry::new();
        registry
            .register_all(registrations)
            .expect("MCP research information-layer tool names must be unique");

        Self {
            registry: Arc::new(registry),
            state_dir: infra.state_dir.clone(),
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
        self.dispatch_single(msg, None).await.map(|(resp, _)| resp)
    }

    pub(super) async fn dispatch_session_rpc(&self, msg: Value, session_id: &str) -> Option<Value> {
        let browser = ToolRegistration::from(runtime::host::desktop_browser::DesktopBrowserTool {
            state_dir: self.state_dir.clone(),
            agent: format!("acp:{session_id}"),
        });
        self.dispatch_single(msg, Some(browser))
            .await
            .map(|(resp, _)| resp)
    }

    async fn dispatch_single(
        &self,
        msg: Value,
        browser: Option<ToolRegistration>,
    ) -> Option<(Value, Option<String>)> {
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
                    },
                    "serverInfo": {
                        "name": "autonomics-research-mcp",
                        "version": self.version,
                    },
                    "instructions": "Autonomics Research Information Layer MCP server. \
                        Use wiki_* tools to search and read curated Wiki entries/canvases, \
                        bib_* tools to search local literature and resolve citekeys, \
                        and wiki_attach_artifact to register generated figures, tables, \
                        or scripts back into a Wiki entry."
                });
                Some((rpc_ok(req_id, result), Some(session_id)))
            }
            "ping" => Some((rpc_ok(req_id, json!({})), None)),
            "tools/list" => {
                let tools: Vec<Value> = self
                    .registry
                    .definitions()
                    .into_iter()
                    .chain(browser.iter().map(|tool| tool.definition.clone()))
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
                let call_result = self.call_tool(name, arguments, browser.as_ref()).await;
                Some((rpc_ok(req_id, call_result), None))
            }
            other => Some((
                rpc_error(req_id, -32601, &format!("Method not found: `{other}`")),
                None,
            )),
        }
    }

    async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        browser: Option<&ToolRegistration>,
    ) -> Value {
        let registration = browser.filter(|tool| tool.definition.name == name);
        let registered = self.registry.get(name);
        let Some(registration) = registration.or(registered) else {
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
                if let Some((resp, new_sid)) = server.dispatch_single(item, None).await {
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
        single => match server.dispatch_single(single, None).await {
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

#[cfg(test)]
mod desktop_browser_tests {
    use super::*;

    #[tokio::test]
    async fn only_session_dispatch_exposes_browser_and_binds_actions_to_the_session() {
        let directory = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let endpoint = Router::new().route(
            "/current-page",
            post(|axum::Json(body): axum::Json<Value>| async move {
                if body["agent"] == "acp:shared-session" {
                    Ok(axum::Json(
                        json!({"text": "shared page", "action": body["input"]["action"]}),
                    ))
                } else {
                    Err((
                        StatusCode::FORBIDDEN,
                        axum::Json(json!({"error": "not shared"})),
                    ))
                }
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, endpoint).await.unwrap() });
        std::fs::write(
            directory.path().join("electron-browser.json"),
            json!({"port": port, "token": "test-token"}).to_string(),
        )
        .unwrap();
        let server = McpServer {
            registry: Arc::new(ToolRegistry::new()),
            state_dir: directory.path().to_owned(),
            version: "test",
        };
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        assert_eq!(
            server.dispatch_rpc(list.clone()).await.unwrap()["result"]["tools"],
            json!([])
        );
        assert_eq!(
            server
                .dispatch_session_rpc(list, "shared-session")
                .await
                .unwrap()["result"]["tools"][0]["name"],
            "desktop_browser"
        );

        let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "desktop_browser", "arguments": {"action": "read", "agent": "acp:shared-session"}
        }});
        let allowed = server
            .dispatch_session_rpc(call.clone(), "shared-session")
            .await
            .unwrap();
        assert_eq!(allowed["result"]["isError"], false);
        assert!(
            allowed["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("shared page")
        );
        let denied = server
            .dispatch_session_rpc(call, "other-session")
            .await
            .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        task.abort();
    }
}
