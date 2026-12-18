//! Loopback HTTP MCP relay endpoint (`/mcp-relay/*`) and OAuth redirect
//! callback (`/mcp-relay/oauth/callback`).
//!
//! Mounted outside the gateway bearer/cookie auth middleware because external
//! ACP harness processes authenticate to the relay using per-session scoped
//! grant tokens (and the relay rejects browser `Origin` headers).

use std::collections::HashMap;
use std::sync::Arc;

use acp::AcpManager;
use acp::mcp::relay::{BuiltinMcp, RelayRequest, relay_tool_path};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get};
use serde_json::Value;

use super::mcp::McpServer;

/// Adapter exposing Autonomics's Research Information Layer [`McpServer`] as
/// the relay's built-in `autonomics-research` target (supporting Antigravity
/// schema normalization and per-session grant tokens).
pub struct BuiltinResearchMcp(pub McpServer);

#[async_trait::async_trait]
impl BuiltinMcp for BuiltinResearchMcp {
    async fn dispatch(&self, request: &Value) -> Option<Value> {
        self.0.dispatch_rpc(request.clone()).await
    }

    async fn dispatch_for_session(&self, request: &Value, session_id: &str) -> Option<Value> {
        self.0
            .dispatch_session_rpc(request.clone(), session_id)
            .await
    }
}

/// Build the root-mounted MCP relay & OAuth callback router.
pub fn router(acp: Arc<AcpManager>) -> Router {
    Router::new()
        .route("/mcp-relay/{kind}/{id}/mcp", any(handle_relay))
        .route("/mcp-relay/oauth/callback", get(handle_oauth_callback))
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024))
        .with_state(acp)
}

async fn handle_relay(
    State(acp): State<Arc<AcpManager>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some((target, normalize)) = relay_tool_path(uri.path(), uri.query()) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let mut req = RelayRequest::new(method.as_str(), target, normalize);
    req.origin = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    req.mcp_session_id = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    req.token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            let trimmed = raw.trim();
            let (scheme, token) = trimmed.split_once(' ')?;
            scheme
                .eq_ignore_ascii_case("bearer")
                .then(|| token.trim().to_string())
                .filter(|t| !t.is_empty())
        });
    for (name, value) in &headers {
        if let Ok(val) = value.to_str() {
            req.headers
                .push((name.as_str().to_string(), val.to_string()));
        }
    }
    if !body.is_empty() {
        req.body = Some(body.to_vec());
    }

    let reply = acp.relay().handle(req).await;
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = (status, axum::body::Body::from(reply.body)).into_response();
    for (name, value) in reply.headers {
        if let (Ok(hname), Ok(hval)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            response.headers_mut().append(hname, hval);
        }
    }
    response
}

async fn handle_oauth_callback(
    State(acp): State<Arc<AcpManager>>,
    uri: Uri,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(server_id) = params.get("server_id").cloned().filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Html(oauth_html(
                "Sign-in incomplete",
                "Missing server identifier in OAuth callback.",
            )),
        )
            .into_response();
    };
    let origin = acp::mcp::delivery::relay_origin();
    let full_url = if origin.is_empty() {
        format!("http://127.0.0.1{}", uri)
    } else {
        format!("{origin}{uri}")
    };
    match acp
        .host_mcp()
        .complete_sign_in_pasted(&server_id, &full_url)
        .await
    {
        Ok(view) => {
            acp.emit_mcp_servers_changed();
            (
                StatusCode::OK,
                Html(oauth_html(
                    "Signed in",
                    &format!(
                        "Autonomics is now signed in to {}. You may close this browser tab.",
                        escape_html(&view.name)
                    ),
                )),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Html(oauth_html(
                "Sign-in failed",
                &format!(
                    "Could not complete sign-in: {}",
                    escape_html(&err.to_string())
                ),
            )),
        )
            .into_response(),
    }
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn oauth_html(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;max-width:480px;\
         margin:15vh auto;padding:24px;color:#111;background:#fafafa}}h1{{font-size:20px}}\
         p{{color:#444;line-height:1.5}}</style></head><body><h1>{title}</h1><p>{body}</p></body></html>"
    )
}
