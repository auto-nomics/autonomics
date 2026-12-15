//! Autonomics as the OAuth client of an MCP app (Orca `bots/tool-oauth`).
//!
//! One sign-in per host-list server, kept on the host in the sealed vault,
//! refreshed and revoked here, so a harness never holds a token: it reaches
//! the server only through Autonomics's relay. OAuth 2.1 with PKCE (RFC 7636),
//! dynamic registration (RFC 7591), resource indicators (RFC 8707), issuer
//! checks (RFC 9207) and revocation (RFC 7009), following the MCP
//! authorization spec (2025-06-18) over RFC 9728 protected-resource metadata
//! and RFC 8414 / OIDC authorization-server metadata.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::error::{AcpError, Result};
use crate::mcp::credentials::{
    CredentialVault, LostReason, OAuthChange, OAuthEntry, OAuthRecord, OAuthTokens,
};
use crate::mcp::types::{
    McpAuthKind, McpErrorCode, McpSignInFailure, McpSignInProblem, McpSignInProgress,
    McpSignInState, McpSignInStatus, mcp_error,
};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
const PROBE_DEADLINE: Duration = Duration::from_secs(15);
const REQUEST_DEADLINE: Duration = Duration::from_secs(20);
const BODY_LIMIT: usize = 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// One sign-in attempt waits this long for the browser.
pub const ATTEMPT_TTL_MS: i64 = 5 * 60_000;
/// Refreshed this long before it expires, so a call that starts now does not
/// carry a dying token.
pub const REFRESH_MARGIN_MS: i64 = 60_000;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn random<const N: usize>(what: &str) -> std::result::Result<String, AcpError> {
    let bytes = crate::mcp::credentials::random_bytes::<N>(what)?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

// ─── Address policy ────────────────────────────────────────────────────────

/// An address on the public internet: not loopback, private, link-local,
/// CGNAT, multicast, reserved or unspecified.
pub fn is_public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_documentation()
                // Shared address space (RFC 6598).
                || (octets[0] == 100 && (octets[1] & 0xC0) == 0x40)
                || octets[0] == 0
                || octets[0] >= 240)
        }
        IpAddr::V6(v6) => {
            let segments = v6.segments();
            !(v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unspecified()
                // Unique local (fc00::/7) and link-local (fe80::/10).
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
                // IPv4-mapped: judged as the IPv4 address it is.
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| !is_public_ip(IpAddr::V4(v4))))
        }
    }
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

/// https, or http to this machine (RFC 8252 §7.3): anything else would put a
/// credential on the wire.
pub fn is_secure_endpoint(url: &url::Url) -> bool {
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https" || (url.scheme() == "http" && is_loopback_host(host))
}

/// Why a request was refused; its message names only an origin, never a URL
/// with a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthRefusal {
    pub code: &'static str,
    pub origin: String,
}

impl OAuthRefusal {
    fn new(code: &'static str, url: &url::Url) -> Self {
        Self {
            code,
            origin: url.origin().ascii_serialization(),
        }
    }
}

impl std::fmt::Display for OAuthRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OAuth request to {} refused: {}", self.origin, self.code)
    }
}

/// The addresses a URL's host stands for: itself when it is an IP address,
/// else what it resolves to.
async fn host_addresses(url: &url::Url) -> std::io::Result<Vec<IpAddr>> {
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
    if let Ok(address) = host.parse::<IpAddr>() {
        return Ok(vec![address]);
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let resolved = tokio::net::lookup_host((host, port)).await?;
    Ok(resolved.map(|socket| socket.ip()).collect())
}

/// An HTTP answer as the sign-in code reads it.
#[derive(Debug, Clone)]
pub struct OAuthResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl OAuthResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The body as JSON, when it parses.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// The only way Autonomics's sign-in code reaches an authorization server.
/// Metadata names the endpoints the code, verifier and refresh token are
/// posted to, so every request is checked here, not just the first.
#[derive(Clone)]
pub struct OAuthHttp {
    client: reqwest::Client,
}

impl Default for OAuthHttp {
    fn default() -> Self {
        Self::new()
    }
}

impl OAuthHttp {
    pub fn new() -> Self {
        // No proxy: every address is resolved here and checked.
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_DEADLINE)
            .build()
            .unwrap_or_default();
        Self { client }
    }

    fn origin_of(url: &str) -> String {
        url::Url::parse(url)
            .map(|parsed| parsed.origin().ascii_serialization())
            .unwrap_or_else(|_| url.split('/').take(3).collect::<Vec<_>>().join("/"))
    }

    async fn resource_is_public(&self, resource: &str) -> std::result::Result<bool, OAuthRefusal> {
        let parsed = url::Url::parse(resource).map_err(|_| OAuthRefusal {
            code: "insecure",
            origin: Self::origin_of(resource),
        })?;
        if !is_secure_endpoint(&parsed) {
            return Err(OAuthRefusal::new("insecure", &parsed));
        }
        match host_addresses(&parsed).await {
            // Any public record makes the app public; otherwise one private
            // record added beside it would switch off every endpoint check.
            Ok(addresses) => Ok(addresses.iter().any(|address| is_public_ip(*address))),
            Err(_) => Err(OAuthRefusal::new("lookup-failed", &parsed)),
        }
    }

    async fn check_endpoint(
        &self,
        endpoint: &url::Url,
        resource_public: bool,
    ) -> std::result::Result<(), OAuthRefusal> {
        if !is_secure_endpoint(endpoint) {
            return Err(OAuthRefusal::new("insecure", endpoint));
        }
        // An app the user runs on a private address commonly signs in on that
        // network too.
        if !resource_public {
            return Ok(());
        }
        let host = endpoint.host_str().unwrap_or("");
        // Loopback names stay private: a public app cannot point a token
        // request at this machine.
        if is_loopback_host(host) {
            return Err(OAuthRefusal::new("private-endpoint", endpoint));
        }
        if let Ok(addresses) = host_addresses(endpoint).await
            && addresses.iter().any(|address| !is_public_ip(*address))
        {
            return Err(OAuthRefusal::new("private-endpoint", endpoint));
        }
        // A name that does not resolve is nothing to refuse on: the request
        // itself fails.
        Ok(())
    }

    /// Send a request, checking every hop. Redirects are followed by hand,
    /// only to the same origin, so nothing posted ever follows a credential
    /// to another host.
    pub async fn send(
        &self,
        resource: &str,
        method: reqwest::Method,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) -> std::result::Result<OAuthResponse, OAuthRefusal> {
        let mut current = url::Url::parse(url).map_err(|_| OAuthRefusal {
            code: "insecure",
            origin: Self::origin_of(url),
        })?;
        // Before anything is resolved: nothing is ever sent over plain HTTP
        // to another machine.
        if !is_secure_endpoint(&current) {
            return Err(OAuthRefusal::new("insecure", &current));
        }
        let resource_public = self.resource_is_public(resource).await?;
        let origin = current.origin();
        for _ in 0..=MAX_REDIRECTS {
            self.check_endpoint(&current, resource_public).await?;
            let mut request = self.client.request(method.clone(), current.clone());
            for (name, value) in &headers {
                request = request.header(name.as_str(), value.as_str());
            }
            if let Some(body) = &body {
                request = request.body(body.clone());
            }
            let response = request
                .send()
                .await
                .map_err(|_| OAuthRefusal::new("unreachable", &current))?;
            let status = response.status().as_u16();
            let response_headers: Vec<(String, String)> = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    value
                        .to_str()
                        .ok()
                        .map(|value| (name.as_str().to_string(), value.to_string()))
                })
                .collect();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| OAuthRefusal::new("redirect-origin", &current))?;
                // A relative redirect keeps the origin.
                let next = current
                    .join(location)
                    .map_err(|_| OAuthRefusal::new("redirect-origin", &current))?;
                if next.origin() != origin {
                    return Err(OAuthRefusal::new("redirect-origin", &next));
                }
                current = next;
                continue;
            }
            if response
                .content_length()
                .is_some_and(|declared| declared as usize > BODY_LIMIT)
            {
                return Err(OAuthRefusal::new("too-large", &current));
            }
            let bytes = response
                .bytes()
                .await
                .map_err(|_| OAuthRefusal::new("unreachable", &current))?;
            if bytes.len() > BODY_LIMIT {
                return Err(OAuthRefusal::new("too-large", &current));
            }
            return Ok(OAuthResponse {
                status,
                headers: response_headers,
                body: bytes.to_vec(),
            });
        }
        Err(OAuthRefusal::new("too-many-redirects", &current))
    }

    /// A JSON GET, as a metadata client asks.
    pub async fn get_json(
        &self,
        resource: &str,
        url: &str,
    ) -> std::result::Result<OAuthResponse, OAuthRefusal> {
        self.send(
            resource,
            reqwest::Method::GET,
            url,
            vec![
                ("accept".to_string(), "application/json".to_string()),
                (
                    "mcp-protocol-version".to_string(),
                    PROTOCOL_VERSION.to_string(),
                ),
            ],
            None,
        )
        .await
    }

    /// A JSON POST.
    pub async fn post_json(
        &self,
        resource: &str,
        url: &str,
        body: &Value,
    ) -> std::result::Result<OAuthResponse, OAuthRefusal> {
        self.send(
            resource,
            reqwest::Method::POST,
            url,
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("accept".to_string(), "application/json".to_string()),
            ],
            Some(serde_json::to_vec(body).unwrap_or_default()),
        )
        .await
    }

    /// A form POST, with extra headers (a client's basic credentials).
    pub async fn post_form(
        &self,
        resource: &str,
        url: &str,
        form: &[(String, String)],
        headers: Vec<(String, String)>,
    ) -> std::result::Result<OAuthResponse, OAuthRefusal> {
        let body = form
            .iter()
            .map(|(key, value)| format!("{}={}", urlencode(key), urlencode(value)))
            .collect::<Vec<_>>()
            .join("&");
        let mut all = vec![(
            "content-type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )];
        all.extend(headers);
        all.push(("accept".to_string(), "application/json".to_string()));
        self.send(
            resource,
            reqwest::Method::POST,
            url,
            all,
            Some(body.into_bytes()),
        )
        .await
    }
}

/// `application/x-www-form-urlencoded` escaping.
fn urlencode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ─── Discovery ─────────────────────────────────────────────────────────────

/// Where an app signs Autonomics in, as discovery found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthServer {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    pub revocation_endpoint: Option<String>,
    pub revocation_endpoint_auth_methods_supported: Option<Vec<String>>,
    /// A server that sends `iss` on the callback names itself (RFC 9207).
    pub authorization_response_iss_parameter_supported: Option<bool>,
    pub scopes_supported: Option<Vec<String>>,
    pub token_endpoint_auth_methods_supported: Option<Vec<String>>,
    pub code_challenge_methods_supported: Option<Vec<String>>,
    pub response_types_supported: Option<Vec<String>>,
    /// The resource indicator to send, verbatim (RFC 8707).
    pub resource: String,
    pub resource_metadata_url: Option<String>,
    pub scope: Option<String>,
}

/// What an app's MCP address needs before it can be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthNeed {
    /// The app answered an MCP request without a sign-in and names no
    /// authorization server.
    None,
    /// Autonomics signs in to it.
    Oauth(Box<AuthServer>),
    /// It needs a sign-in Autonomics cannot make yet: no dynamic registration.
    Unsupported,
    /// No answer to decide on: unreachable, a server error, or not an MCP
    /// server. Try again later.
    Unavailable,
}

/// What `discover_auth` found, as a client shows it.
pub fn auth_kind(need: &AuthNeed) -> McpAuthKind {
    match need {
        AuthNeed::None => McpAuthKind::None,
        AuthNeed::Oauth(_) => McpAuthKind::Oauth,
        AuthNeed::Unsupported => McpAuthKind::Unsupported,
        AuthNeed::Unavailable => McpAuthKind::Unavailable,
    }
}

fn transient(status: u16) -> bool {
    status >= 500 || status == 408 || status == 429
}

fn strings(metadata: &Value, key: &str) -> Option<Vec<String>> {
    metadata.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect()
    })
}

/// RFC 9728 §3.1 / RFC 8414 §3: the well-known document for a URL with a
/// path sits at the root, with the path appended.
fn well_known(url: &url::Url, kind: &str) -> String {
    let base = format!(
        "{}://{}",
        url.scheme(),
        url.host_str()
            .map(|host| {
                match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                }
            })
            .unwrap_or_default()
    );
    let path = url.path().trim_end_matches('/');
    if path.is_empty() {
        format!("{base}/.well-known/{kind}")
    } else {
        format!("{base}/.well-known/{kind}{path}")
    }
}

/// The server URL as a resource indicator: no query, no fragment.
fn resource_url_of(url: &url::Url) -> url::Url {
    let mut resource = url.clone();
    resource.set_query(None);
    resource.set_fragment(None);
    resource
}

/// Whether a protected-resource metadata document is for the server asked
/// about: the canonical server root may sit above the endpoint used.
fn resource_allowed(requested: &url::Url, configured: &str) -> bool {
    let Ok(configured) = url::Url::parse(configured) else {
        return false;
    };
    let configured = resource_url_of(&configured);
    let requested = resource_url_of(requested);
    let requested_path = requested.path().trim_end_matches('/');
    let configured_path = configured.path().trim_end_matches('/');
    configured.origin() == requested.origin()
        && (configured_path.is_empty()
            || requested_path == configured_path
            || requested_path.starts_with(&format!("{configured_path}/")))
}

/// The parameters of a `WWW-Authenticate` challenge.
fn www_authenticate_params(header: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    for part in header.split(',') {
        let part = part.trim().trim_start_matches("Bearer ");
        if let Some((name, value)) = part.split_once('=') {
            params.insert(
                name.trim().to_ascii_lowercase(),
                value.trim().trim_matches('"').to_string(),
            );
        }
    }
    params
}

fn is_initialize_result(text: &str) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    parsed["jsonrpc"] == "2.0"
        && parsed["id"] == 1
        && parsed
            .get("result")
            .is_some_and(|result| result.get("protocolVersion").is_some_and(Value::is_string))
}

/// Whether the body is an MCP `initialize` result, as JSON or as the first
/// SSE events; the initialize answer is small, so a body past 64 KiB is not one.
fn answers_initialize(response: &OAuthResponse) -> bool {
    if response.body.len() > 64 * 1024 {
        return false;
    }
    let content_type = response
        .header("content-type")
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = String::from_utf8_lossy(&response.body);
    if content_type.contains("text/event-stream") {
        return text.split("\n\n").any(|event| {
            let data: Vec<&str> = event
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|data| data.strip_prefix(' ').unwrap_or(data))
                .collect();
            // The SSE spec: an event's data lines joined.
            is_initialize_result(&data.join("\n"))
        });
    }
    content_type.contains("application/json") && is_initialize_result(&text)
}

/// An unauthenticated MCP `initialize`: its status, whether it is an MCP
/// server, and the challenge a 401 carries.
async fn probe(
    http: &OAuthHttp,
    url: &str,
) -> std::result::Result<(u16, bool, BTreeMap<String, String>), OAuthRefusal> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "Autonomics", "version": "1" }
        }
    });
    let response = http
        .send(
            url,
            reqwest::Method::POST,
            url,
            vec![
                ("content-type".to_string(), "application/json".to_string()),
                (
                    "accept".to_string(),
                    "application/json, text/event-stream".to_string(),
                ),
                (
                    "mcp-protocol-version".to_string(),
                    PROTOCOL_VERSION.to_string(),
                ),
            ],
            Some(serde_json::to_vec(&body).unwrap_or_default()),
        )
        .await?;
    let challenge = response
        .header("www-authenticate")
        .map(www_authenticate_params)
        .unwrap_or_default();
    let mcp = response.is_ok() && answers_initialize(&response);
    Ok((response.status, mcp, challenge))
}

/// The authorization server's metadata, only when the document names the
/// issuer it was fetched for (RFC 8414 §3.3): one naming another server must
/// not lend it its endpoints. `Err`: no answer to decide on.
pub async fn issuer_metadata(
    http: &OAuthHttp,
    resource: &str,
    issuer: &str,
) -> std::result::Result<Option<AuthServer>, OAuthRefusal> {
    let parsed = url::Url::parse(issuer).map_err(|_| OAuthRefusal {
        code: "insecure",
        origin: issuer.to_string(),
    })?;
    for candidate in [
        well_known(&parsed, "oauth-authorization-server"),
        format!(
            "{}://{}/.well-known/openid-configuration",
            parsed.scheme(),
            parsed
                .host_str()
                .map(|host| match parsed.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                })
                .or_else(|| parsed.host_str().map(str::to_string))
                .unwrap_or_default()
        ),
    ] {
        let response = match http.get_json(resource, &candidate).await {
            Ok(response) => response,
            Err(refusal) => return Err(refusal),
        };
        if !response.is_ok() {
            if transient(response.status) {
                return Err(OAuthRefusal {
                    code: "unreachable",
                    origin: parsed.origin().ascii_serialization(),
                });
            }
            continue;
        }
        let Some(metadata) = response.json() else {
            continue;
        };
        if metadata.get("issuer").and_then(Value::as_str) != Some(issuer) {
            continue;
        }
        let server = AuthServer {
            issuer: issuer.to_string(),
            authorization_endpoint: metadata
                .get("authorization_endpoint")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            token_endpoint: metadata
                .get("token_endpoint")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            registration_endpoint: metadata
                .get("registration_endpoint")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            revocation_endpoint: metadata
                .get("revocation_endpoint")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            revocation_endpoint_auth_methods_supported: strings(
                &metadata,
                "revocation_endpoint_auth_methods_supported",
            ),
            authorization_response_iss_parameter_supported: metadata
                .get("authorization_response_iss_parameter_supported")
                .and_then(Value::as_bool),
            scopes_supported: strings(&metadata, "scopes_supported"),
            token_endpoint_auth_methods_supported: strings(
                &metadata,
                "token_endpoint_auth_methods_supported",
            ),
            code_challenge_methods_supported: strings(
                &metadata,
                "code_challenge_methods_supported",
            ),
            response_types_supported: strings(&metadata, "response_types_supported"),
            // Filled by the caller.
            resource: String::new(),
            resource_metadata_url: None,
            scope: None,
        };
        // A document without both endpoints names nowhere to sign in.
        return Ok((!server.authorization_endpoint.is_empty()
            && !server.token_endpoint.is_empty())
        .then_some(server));
    }
    Ok(None)
}

/// The authorization server the app names: `Ok(None)` when it names none,
/// `Err(Unsupported)` when what it names cannot be used, `Err(Unavailable)`
/// when nothing answered. `required`: the app refused an unauthenticated
/// request, so a missing metadata document falls back to its own origin
/// (MCP 2025-03-26) instead of meaning "no sign-in".
async fn find_auth_server(
    http: &OAuthHttp,
    url: &str,
    challenge: &BTreeMap<String, String>,
    required: bool,
) -> std::result::Result<Option<AuthServer>, AuthNeed> {
    let Ok(parsed) = url::Url::parse(url) else {
        return Err(AuthNeed::Unavailable);
    };
    // `resource_metadata` as the challenge names it (MCP 2025-06-18).
    let named_metadata_url = challenge.get("resource_metadata").cloned();
    let mut resource_metadata: Option<Value> = None;
    let mut status: Option<u16> = None;
    // With no named document, the server's own well-known location is tried,
    // then (as before path-aware discovery) the root one.
    let root = well_known(
        &url::Url::parse(&format!(
            "{}://{}",
            parsed.scheme(),
            parsed
                .host_str()
                .map(|host| match parsed.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                })
                .unwrap_or_default()
        ))
        .unwrap_or_else(|_| parsed.clone()),
        "oauth-protected-resource",
    );
    let candidates: Vec<String> = named_metadata_url
        .clone()
        .map(|url| vec![url])
        .unwrap_or_else(|| vec![well_known(&parsed, "oauth-protected-resource"), root]);
    for candidate in candidates {
        let response = match http.get_json(url, &candidate).await {
            Ok(response) => response,
            // An app on a public address naming an endpoint in the user's own
            // network cannot be used.
            Err(refusal) if matches!(refusal.code, "insecure" | "private-endpoint") => {
                return Err(AuthNeed::Unsupported);
            }
            Err(_) => return Err(AuthNeed::Unavailable),
        };
        status = Some(response.status);
        if response.is_ok() {
            resource_metadata = response.json();
            break;
        }
        // Only a 404 moves on to the next location.
        if response.status != 404 {
            break;
        }
    }
    if resource_metadata.is_none() && matches!(status, None | Some(500..) | Some(408) | Some(429)) {
        // Only a clear answer (a 404 or another refusal below 500) means "no metadata".
        return Err(AuthNeed::Unavailable);
    }
    let named = resource_metadata
        .as_ref()
        .and_then(|metadata| metadata.get("authorization_servers"))
        .and_then(Value::as_array)
        .and_then(|servers| servers.first())
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    if named.is_none() && !required {
        return Ok(None);
    }
    let requested = resource_url_of(&parsed);
    if let Some(metadata) = &resource_metadata {
        // Metadata for another resource: a token for it must never be spent
        // here (RFC 9728 §3.3).
        let configured = metadata
            .get("resource")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !resource_allowed(&requested, configured) {
            return Err(AuthNeed::Unsupported);
        }
    }
    let issuer = named.unwrap_or_else(|| parsed.origin().ascii_serialization());
    let Ok(issuer_url) = url::Url::parse(&issuer) else {
        return Err(AuthNeed::Unsupported);
    };
    if !is_secure_endpoint(&issuer_url) {
        return Err(AuthNeed::Unsupported);
    }
    let mut server = issuer_metadata(http, url, &issuer)
        .await
        .map_err(|_| AuthNeed::Unavailable)?
        .ok_or(AuthNeed::Unsupported)?;
    server.resource = resource_metadata
        .as_ref()
        .and_then(|metadata| metadata.get("resource"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| requested.to_string());
    server.resource_metadata_url = named_metadata_url;
    server.scope = challenge
        .get("scope")
        .cloned()
        .or_else(|| {
            resource_metadata
                .as_ref()
                .and_then(|metadata| strings(metadata, "scopes_supported"))
                .map(|scopes| scopes.join(" "))
        })
        .filter(|scope| !scope.is_empty());
    Ok(Some(server))
}

/// Sorts an app's address into what it needs. Never registers, and never
/// sends a credential.
pub async fn discover_auth(
    http: &OAuthHttp,
    url: &str,
    client_refusal_is_unsupported: bool,
) -> AuthNeed {
    let Ok(parsed) = url::Url::parse(url) else {
        return AuthNeed::Unavailable;
    };
    let secure = is_secure_endpoint(&parsed);
    if !secure && (parsed.scheme() != "http" || client_refusal_is_unsupported) {
        return AuthNeed::Unsupported;
    }
    let (status, mcp, challenge) =
        match tokio::time::timeout(PROBE_DEADLINE, probe(http, url)).await {
            Ok(Ok(probe)) => probe,
            _ => return AuthNeed::Unavailable,
        };
    if transient(status) {
        return AuthNeed::Unavailable;
    }
    let open = (200..300).contains(&status) && mcp;
    if !secure {
        return if open {
            AuthNeed::None
        } else if status == 401 || status == 403 {
            AuthNeed::Unsupported
        } else {
            AuthNeed::Unavailable
        };
    }
    let client_refusal = client_refusal_is_unsupported && (status == 400 || status == 403);
    if !open && status != 401 && !client_refusal {
        // A 404, a refusal or a web page is not an MCP server answering
        // without a sign-in.
        return AuthNeed::Unavailable;
    }
    // Some apps list tools to anyone and ask for a sign-in only when one runs:
    // metadata decides.
    match find_auth_server(http, url, &challenge, status == 401 || client_refusal).await {
        Ok(None) => {
            if open {
                AuthNeed::None
            } else {
                AuthNeed::Unsupported
            }
        }
        Ok(Some(server)) => {
            if server.registration_endpoint.is_none() {
                AuthNeed::Unsupported
            } else {
                AuthNeed::Oauth(Box::new(server))
            }
        }
        Err(need) => need,
    }
}

// ─── Registration and tokens ───────────────────────────────────────────────

fn scope_tokens(scope: &str) -> Vec<&str> {
    scope.split_whitespace().collect()
}

fn registered_scope(client: &Value) -> Option<&str> {
    client.get("scope").and_then(Value::as_str)
}

/// A registration is reusable only if every scope now wanted was registered with it.
fn registration_covers(client: &Value, wanted: Option<&str>) -> bool {
    match (wanted, registered_scope(client)) {
        (Some(wanted), Some(registered)) => {
            let have: HashSet<&str> = scope_tokens(registered).into_iter().collect();
            scope_tokens(wanted)
                .iter()
                .all(|token| have.contains(token))
        }
        _ => true,
    }
}

/// The wanted scopes the registration actually holds: a server may register
/// fewer than asked.
fn authorizable_scope(client: &Value, wanted: Option<&str>) -> Option<String> {
    match (wanted, registered_scope(client)) {
        (Some(wanted), Some(registered)) => {
            let have: HashSet<&str> = scope_tokens(registered).into_iter().collect();
            let scope = scope_tokens(wanted)
                .into_iter()
                .filter(|token| have.contains(token))
                .collect::<Vec<_>>()
                .join(" ");
            (!scope.is_empty()).then_some(scope)
        }
        (wanted, _) => wanted.map(ToOwned::to_owned),
    }
}

/// What Autonomics registers as: a public native client (RFC 8252) for one
/// exact redirect.
fn client_metadata(server: &AuthServer, redirect_uri: &str) -> Value {
    let methods = server
        .token_endpoint_auth_methods_supported
        .as_deref()
        .unwrap_or(&[]);
    let method = if methods.iter().any(|method| method == "none") {
        Some("none")
    } else if methods.iter().any(|method| method == "client_secret_post")
        && !methods.iter().any(|method| method == "client_secret_basic")
    {
        Some("client_secret_post")
    } else {
        None
    };
    let mut metadata = json!({
        "client_name": "Autonomics",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"]
    });
    if let Some(method) = method {
        metadata["token_endpoint_auth_method"] = Value::String(method.to_string());
    }
    metadata
}

/// The scope to ask for, with `offline_access` added only where the server offers it.
fn requested_scope(server: &AuthServer) -> Option<String> {
    let scope = server
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|scope| !scope.is_empty())?;
    if !server
        .scopes_supported
        .as_ref()
        .is_some_and(|scopes| scopes.iter().any(|scope| scope == "offline_access"))
        || scope_tokens(scope).contains(&"offline_access")
    {
        return Some(scope.to_string());
    }
    Some(format!("{scope} offline_access"))
}

async fn register_once(
    http: &OAuthHttp,
    resource: &str,
    server: &AuthServer,
    redirect_uri: &str,
    scope: Option<&str>,
) -> std::result::Result<OAuthResponse, OAuthRefusal> {
    let mut metadata = client_metadata(server, redirect_uri);
    if let Some(scope) = scope {
        metadata["scope"] = Value::String(scope.to_string());
    }
    http.post_json(
        resource,
        server.registration_endpoint.as_deref().unwrap_or(""),
        &metadata,
    )
    .await
}

/// Registers Autonomics for `scope`. A server that answers a scoped
/// registration with an OAuth error is registered without one, as before
/// scopes were sent.
async fn register_client(
    http: &OAuthHttp,
    resource: &str,
    server: &AuthServer,
    redirect_uri: &str,
    scope: Option<&str>,
) -> SignInResult<Value> {
    let unsupported = || SignInError(McpSignInFailure::Unsupported);
    let first = match register_once(http, resource, server, redirect_uri, scope).await {
        Ok(response) if response.is_ok() => Some(response),
        _ => None,
    };
    // No scope to drop: the registration itself is refused.
    let response = match (first, scope) {
        (Some(response), _) => response,
        (None, None) => return Err(unsupported()),
        (None, Some(_)) => match register_once(http, resource, server, redirect_uri, None).await {
            Ok(response) if response.is_ok() => response,
            _ => return Err(unsupported()),
        },
    };
    let mut client = response.json().ok_or_else(unsupported)?;
    if client.get("client_id").and_then(Value::as_str).is_none() {
        return Err(unsupported());
    }
    // Records the scope registered with when the server's response leaves it out.
    if let (Some(scope), None) = (scope, registered_scope(&client)) {
        client["scope"] = Value::String(scope.to_string());
    }
    Ok(client)
}

/// A sign-in failure with a fixed code; its message never carries provider
/// text, a URL or a secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignInError(pub McpSignInFailure);

impl From<SignInError> for AcpError {
    fn from(error: SignInError) -> Self {
        mcp_error(McpErrorCode::ServerNoSignIn, error.0.message())
    }
}

pub type SignInResult<T> = std::result::Result<T, SignInError>;

/// The OAuth error a token server answered, when it named one.
fn oauth_error_code(body: &Value) -> Option<&str> {
    body.get("error").and_then(Value::as_str)
}

/// How a token server's refusal ends a sign-in: a refused refresh token or
/// grant, a refused client registration, or nothing (a timeout, a network
/// failure or a server error keeps the sign-in for the next try).
fn lost_reason(body: &Value) -> Option<LostReason> {
    match oauth_error_code(body)? {
        "invalid_client" | "unauthorized_client" => Some(LostReason::Client),
        "invalid_grant" => Some(LostReason::Grant),
        _ => None,
    }
}

fn parse_tokens(body: &Value) -> Option<OAuthTokens> {
    Some(OAuthTokens {
        access_token: body.get("access_token")?.as_str()?.to_string(),
        token_type: body
            .get("token_type")
            .and_then(Value::as_str)
            .unwrap_or("Bearer")
            .to_string(),
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        expires_in: body.get("expires_in").and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        }),
        scope: body
            .get("scope")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}

/// How the client authenticates at the token endpoint.
fn client_auth(client: &Value) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let client_id = client
        .get("client_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let secret = client.get("client_secret").and_then(Value::as_str);
    let method = client
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(secret) = secret.filter(|_| method == "client_secret_basic") {
        let credentials =
            base64::engine::general_purpose::STANDARD.encode(format!("{client_id}:{secret}"));
        return (
            Vec::new(),
            vec![("authorization".to_string(), format!("Basic {credentials}"))],
        );
    }
    let mut form = vec![("client_id".to_string(), client_id)];
    if let Some(secret) = secret {
        form.push(("client_secret".to_string(), secret.to_string()));
    }
    (form, Vec::new())
}

enum TokenError {
    /// Nothing to decide on: keep the sign-in for the next try.
    Unavailable,
    /// The server refused the grant or the client.
    Lost(LostReason),
    /// The server answered, but not with tokens or a known refusal.
    Refused,
}

async fn token_request(
    http: &OAuthHttp,
    resource: &str,
    server: &AuthServer,
    client: &Value,
    grant: &str,
    fields: Vec<(String, String)>,
) -> std::result::Result<OAuthTokens, TokenError> {
    let (auth_form, auth_headers) = client_auth(client);
    let mut form = vec![
        ("grant_type".to_string(), grant.to_string()),
        ("resource".to_string(), server.resource.clone()),
    ];
    form.extend(fields);
    form.extend(auth_form);
    let response = http
        .post_form(resource, &server.token_endpoint, &form, auth_headers)
        .await
        .map_err(|_| TokenError::Unavailable)?;
    let body = response.json().unwrap_or(Value::Null);
    if let Some(tokens) = parse_tokens(&body) {
        return Ok(tokens);
    }
    match lost_reason(&body) {
        Some(lost) => Err(TokenError::Lost(lost)),
        None if response.is_ok() || transient(response.status) => Err(TokenError::Unavailable),
        None => Err(TokenError::Refused),
    }
}

/// Revoke a grant's tokens at the server (RFC 7009), best effort.
async fn revoke_tokens(http: &OAuthHttp, resource: &str, record: &OAuthRecord) {
    let Some(tokens) = &record.tokens else {
        return;
    };
    let issuer = record.issuer.as_deref().unwrap_or("");
    let Ok(Some(server)) = issuer_metadata(http, resource, issuer).await else {
        return;
    };
    let Some(revocation) = server.revocation_endpoint.as_deref() else {
        return;
    };
    let Some(client) = &record.client else {
        return;
    };
    let (auth_form, auth_headers) = client_auth(client);
    let methods = server
        .revocation_endpoint_auth_methods_supported
        .as_deref()
        .unwrap_or(&[]);
    // A public client revokes with its id alone.
    let (auth_form, auth_headers) = if methods.iter().any(|method| method == "none") {
        (
            vec![(
                "client_id".to_string(),
                client["client_id"].as_str().unwrap_or_default().to_string(),
            )],
            Vec::new(),
        )
    } else {
        (auth_form, auth_headers)
    };
    for (token, hint) in [
        (tokens.refresh_token.as_deref(), "refresh_token"),
        (Some(tokens.access_token.as_str()), "access_token"),
    ] {
        let Some(token) = token else {
            continue;
        };
        let mut form = vec![
            ("token".to_string(), token.to_string()),
            ("token_type_hint".to_string(), hint.to_string()),
        ];
        form.extend(auth_form.iter().cloned());
        let _ = http
            .post_form(resource, revocation, &form, auth_headers.clone())
            .await;
    }
}

// ─── Sign-in attempt ───────────────────────────────────────────────────────

/// One sign-in waiting for the browser. The caller that started it owns it:
/// the callback that finishes it must present its `state`, and it expires. The
/// PKCE verifier lives only in memory.
#[derive(Debug)]
pub struct SignInAttempt {
    /// The credential (host-list server) this sign-in is for.
    pub credential_id: String,
    /// Names the attempt to its caller; not the OAuth `state`, which only the browser carries.
    pub id: String,
    pub state: String,
    pub authorization_url: String,
    pub redirect_uri: String,
    pub issuer: String,
    /// Epoch ms.
    pub expires_at: i64,
    auth_server: AuthServer,
    client: Value,
    scope: Option<String>,
    code_verifier: String,
    /// The server address and the grant the stored sign-in had when the
    /// attempt began: a commit lands only over both.
    url_at_start: String,
    grant_at_start: u64,
    spent: AtomicBool,
    cancelled: AtomicBool,
}

pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |difference, (left, right)| difference | (left ^ right))
            == 0
}

/// Whether a callback query is well formed: every parameter once (RFC 6749
/// §4.1.2), exactly one of `code` and `error`, and a `state`.
fn well_formed_callback(query: &[(String, String)]) -> bool {
    let names: HashSet<&str> = query.iter().map(|(name, _)| name.as_str()).collect();
    let has = |key: &str| query.iter().any(|(name, _)| name == key);
    names.len() == query.len() && has("state") && has("code") != has("error")
}

impl SignInAttempt {
    /// Whether a callback query is this attempt's own return; a stray, forged
    /// or mangled return spends nothing.
    pub fn owns(&self, query: &[(String, String)]) -> bool {
        if !well_formed_callback(query) {
            return false;
        }
        let given = query
            .iter()
            .find(|(name, _)| name == "state")
            .map(|(_, value)| value.as_str())
            .unwrap_or_default();
        constant_time_eq(given.as_bytes(), self.state.as_bytes())
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn is_expired(&self) -> bool {
        now_ms() > self.expires_at
    }

    /// The origin the browser opens; for display, never a credential.
    pub fn authorization_origin(&self) -> String {
        url::Url::parse(&self.authorization_url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default()
    }
}

/// How the sign-in to one server stands, as a client polls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Idle,
    /// The browser is to open `authorization_url`; `expires_at` is epoch ms.
    Waiting {
        attempt_id: String,
        authorization_url: String,
        expires_at: i64,
    },
    Done,
    Failed(McpSignInFailure),
}

/// The sign-in state machine and its single-flight refreshes.
#[derive(Default)]
pub struct OAuthSignIn {
    attempts: Mutex<HashMap<String, Arc<SignInAttempt>>>,
    progress: Mutex<HashMap<String, Progress>>,
    refresh_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl OAuthSignIn {
    fn view(progress: &Progress) -> McpSignInProgress {
        match progress {
            Progress::Idle => McpSignInProgress::Idle,
            Progress::Waiting {
                attempt_id,
                authorization_url,
                expires_at,
            } => McpSignInProgress::Waiting {
                attempt_id: attempt_id.clone(),
                authorization_url: authorization_url.clone(),
                authorization_origin: url::Url::parse(authorization_url)
                    .map(|url| url.origin().ascii_serialization())
                    .unwrap_or_default(),
                expires_at: *expires_at,
            },
            Progress::Done => McpSignInProgress::Done,
            Progress::Failed(code) => McpSignInProgress::Failed { code: *code },
        }
    }

    /// How the sign-in to `credential_id` stands.
    pub async fn progress_of(&self, credential_id: &str) -> McpSignInProgress {
        let progress = self.progress.lock().await;
        Self::view(progress.get(credential_id).unwrap_or(&Progress::Idle))
    }

    async fn set_progress(&self, credential_id: &str, progress: Progress) {
        self.progress
            .lock()
            .await
            .insert(credential_id.to_string(), progress);
    }

    async fn fail(&self, attempt: &SignInAttempt, failure: McpSignInFailure) -> SignInError {
        self.attempts.lock().await.remove(&attempt.credential_id);
        self.set_progress(&attempt.credential_id, Progress::Failed(failure))
            .await;
        SignInError(failure)
    }

    /// Starts a sign-in for the host-list server `credential_id`.
    ///
    /// `redirect_uri` is the caller's listener, already bound: it stays fixed
    /// for the attempt, and the registration is made for exactly it.
    pub async fn begin(
        &self,
        http: &OAuthHttp,
        vault: &CredentialVault,
        credential_id: &str,
        redirect_uri: &str,
    ) -> SignInResult<Arc<SignInAttempt>> {
        let Some(stored) = vault.oauth(credential_id) else {
            return Err(SignInError(McpSignInFailure::NoTool));
        };
        let server = match discover_auth(http, &stored.url, false).await {
            AuthNeed::Oauth(server) => *server,
            AuthNeed::Unavailable => return Err(SignInError(McpSignInFailure::Unavailable)),
            _ => return Err(SignInError(McpSignInFailure::Unsupported)),
        };
        let wanted = requested_scope(&server);
        // A registration is reused only for the issuer and exact redirect it
        // was made for, and only if it holds every scope now wanted.
        let reusable = stored.record.client.clone().filter(|_| {
            stored.record.issuer.as_deref() == Some(server.issuer.as_str())
                && stored.record.redirect_uri.as_deref() == Some(redirect_uri)
                && registration_covers(
                    stored.record.client.as_ref().unwrap_or(&Value::Null),
                    wanted.as_deref(),
                )
        });
        let client = match reusable {
            Some(client) => client,
            None => {
                register_client(http, &stored.url, &server, redirect_uri, wanted.as_deref()).await?
            }
        };
        let scope = authorizable_scope(&client, wanted.as_deref());
        // No S256 or no `code` response type: OAuth 2.1 requires both.
        if server
            .code_challenge_methods_supported
            .as_ref()
            .is_some_and(|methods| !methods.iter().any(|method| method == "S256"))
            || server
                .response_types_supported
                .as_ref()
                .is_some_and(|types| !types.iter().any(|kind| kind == "code"))
        {
            return Err(SignInError(McpSignInFailure::Unsupported));
        }
        let state =
            random::<32>("sign-in state").map_err(|_| SignInError(McpSignInFailure::Refused))?;
        let code_verifier = random::<32>("PKCE code verifier")
            .map_err(|_| SignInError(McpSignInFailure::Refused))?;
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(code_verifier.as_bytes()));
        let Ok(mut authorize) = url::Url::parse(&server.authorization_endpoint) else {
            return Err(SignInError(McpSignInFailure::Unsupported));
        };
        {
            let mut query = authorize.query_pairs_mut();
            query.clear();
            query.extend_pairs([
                ("response_type", "code"),
                (
                    "client_id",
                    client["client_id"].as_str().unwrap_or_default(),
                ),
                ("redirect_uri", redirect_uri),
                ("code_challenge", challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", state.as_str()),
                ("resource", server.resource.as_str()),
            ]);
            if let Some(scope) = &scope {
                query.append_pair("scope", scope);
            }
        }
        let authorization_url = with_provider_offline_access(&authorize).to_string();
        // The address comes from the app's own metadata; only a web page (or
        // this machine) may open.
        let Ok(opened) = url::Url::parse(&authorization_url) else {
            return Err(SignInError(McpSignInFailure::Unsupported));
        };
        if !is_secure_endpoint(&opened) {
            return Err(SignInError(McpSignInFailure::Unsupported));
        }
        let attempt = Arc::new(SignInAttempt {
            credential_id: credential_id.to_string(),
            id: random::<12>("sign-in attempt id")
                .map_err(|_| SignInError(McpSignInFailure::Refused))?,
            state,
            authorization_url,
            redirect_uri: redirect_uri.to_string(),
            issuer: server.issuer.clone(),
            expires_at: now_ms() + ATTEMPT_TTL_MS,
            auth_server: server,
            client,
            scope,
            code_verifier,
            url_at_start: stored.url.clone(),
            grant_at_start: stored.grant,
            spent: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        });
        // An earlier attempt waiting on this server is superseded.
        if let Some(earlier) = self
            .attempts
            .lock()
            .await
            .insert(credential_id.to_string(), Arc::clone(&attempt))
        {
            earlier.cancelled.store(true, Ordering::SeqCst);
        }
        self.set_progress(
            credential_id,
            Progress::Waiting {
                attempt_id: attempt.id.clone(),
                authorization_url: attempt.authorization_url.clone(),
                expires_at: attempt.expires_at,
            },
        )
        .await;
        Ok(Arc::clone(&attempt))
    }

    /// Ends the attempt waiting on `credential_id`: its exchange, if running,
    /// is aborted and never commits.
    pub async fn cancel(&self, credential_id: &str) {
        if let Some(attempt) = self.attempts.lock().await.remove(credential_id) {
            attempt.cancelled.store(true, Ordering::SeqCst);
        }
        self.set_progress(credential_id, Progress::Idle).await;
    }

    /// The attempt waiting on `credential_id`, if any.
    pub async fn attempt_of(&self, credential_id: &str) -> Option<Arc<SignInAttempt>> {
        self.attempts.lock().await.get(credential_id).cloned()
    }

    /// Every attempt that would answer a callback with this query.
    pub async fn attempts_owning(&self, query: &[(String, String)]) -> Vec<Arc<SignInAttempt>> {
        self.attempts
            .lock()
            .await
            .values()
            .filter(|attempt| attempt.owns(query))
            .cloned()
            .collect()
    }

    /// Spends the code once; resolves after the tokens are stored.
    pub async fn complete(
        &self,
        http: &OAuthHttp,
        vault: &CredentialVault,
        attempt: &Arc<SignInAttempt>,
        code: &str,
        iss: Option<&str>,
    ) -> SignInResult<()> {
        if attempt.spent.swap(true, Ordering::SeqCst) {
            return Err(SignInError(McpSignInFailure::Superseded));
        }
        if attempt.is_cancelled() {
            return Err(self.fail(attempt, McpSignInFailure::Cancelled).await);
        }
        if attempt.is_expired() {
            return Err(self.fail(attempt, McpSignInFailure::Expired).await);
        }
        // RFC 9207: a server that sends `iss` names itself; a wrong one is a mix-up attack.
        let iss_required = attempt
            .auth_server
            .authorization_response_iss_parameter_supported
            == Some(true);
        if match iss {
            None => iss_required,
            Some(iss) => iss != attempt.issuer,
        } {
            return Err(self.fail(attempt, McpSignInFailure::IssuerMismatch).await);
        }
        let tokens = match token_request(
            http,
            &attempt.url_at_start,
            &attempt.auth_server,
            &attempt.client,
            "authorization_code",
            vec![
                ("code".to_string(), code.to_string()),
                ("code_verifier".to_string(), attempt.code_verifier.clone()),
                ("redirect_uri".to_string(), attempt.redirect_uri.clone()),
            ],
        )
        .await
        {
            Ok(tokens) => tokens,
            Err(_) => return Err(self.fail(attempt, McpSignInFailure::Refused).await),
        };
        let record = OAuthRecord {
            resource: attempt.auth_server.resource.clone(),
            issuer: Some(attempt.issuer.clone()),
            resource_metadata_url: attempt.auth_server.resource_metadata_url.clone(),
            scope: attempt.scope.clone(),
            client: Some(attempt.client.clone()),
            redirect_uri: Some(attempt.redirect_uri.clone()),
            tokens: Some(tokens),
            obtained_at: Some(now_ms()),
            lost: None,
            problem: None,
        };
        let mut replaced: Option<OAuthEntry> = None;
        let mut removed = false;
        let cancelled = attempt.is_cancelled();
        let committed = vault.commit_oauth(&attempt.credential_id, false, false, |current| {
            // Removed or re-pointed since this attempt began: not ours.
            removed = current
                .as_ref()
                .is_none_or(|current| current.url != attempt.url_at_start);
            let Some(current) = current else {
                return OAuthChange::Leave;
            };
            // Signed out, or signed in again since this attempt began: not ours.
            if removed || cancelled || current.grant != attempt.grant_at_start {
                return OAuthChange::Leave;
            }
            replaced = Some(current.clone());
            OAuthChange::Replace {
                url: current.url.clone(),
                grant: current.grant + 1,
                record: record.clone(),
            }
        });
        self.attempts.lock().await.remove(&attempt.credential_id);
        let committed = committed.ok().flatten().is_some_and(|_| replaced.is_some());
        if !committed {
            // Removed while this ran: what it earned must not outlive that.
            if removed {
                revoke_tokens(http, &attempt.url_at_start, &record).await;
            }
            return Err(SignInError(McpSignInFailure::Superseded));
        }
        let replaced = replaced.expect("committed over the replaced entry");
        self.set_progress(&attempt.credential_id, Progress::Done)
            .await;
        // The sign-in it replaced ends too, unless it was the same client:
        // some servers end every grant a client has for a user on one revocation.
        if replaced.record.tokens.is_some()
            && replaced
                .record
                .client
                .as_ref()
                .and_then(|client| client.get("client_id"))
                != attempt.client.get("client_id")
        {
            revoke_tokens(http, &replaced.url, &replaced.record).await;
        }
        Ok(())
    }

    /// Finishes from the callback query of a hit [`SignInAttempt::owns`].
    pub async fn complete_from_callback(
        &self,
        http: &OAuthHttp,
        vault: &CredentialVault,
        attempt: &Arc<SignInAttempt>,
        query: &[(String, String)],
    ) -> SignInResult<()> {
        if !attempt.owns(query) {
            return Err(SignInError(McpSignInFailure::Superseded));
        }
        if query.iter().any(|(name, _)| name == "error") {
            attempt.spent.store(true, Ordering::SeqCst);
            attempt.cancelled.store(true, Ordering::SeqCst);
            let denied = query
                .iter()
                .any(|(name, value)| name == "error" && value == "access_denied");
            return Err(self
                .fail(
                    attempt,
                    if denied {
                        McpSignInFailure::Denied
                    } else {
                        McpSignInFailure::Refused
                    },
                )
                .await);
        }
        let code = query
            .iter()
            .find(|(name, _)| name == "code")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        let iss = query
            .iter()
            .find(|(name, _)| name == "iss")
            .map(|(_, value)| value.clone());
        self.complete(http, vault, attempt, &code, iss.as_deref())
            .await
    }
}

/// Google issues a refresh token only for an offline request with consent.
fn with_provider_offline_access(url: &url::Url) -> url::Url {
    let mut next = url.clone();
    if next.origin().ascii_serialization() != "https://accounts.google.com"
        || next.query_pairs().any(|(key, _)| key == "access_type")
    {
        return next;
    }
    next.query_pairs_mut().append_pair("access_type", "offline");
    if !next.query_pairs().any(|(key, _)| key == "prompt") {
        next.query_pairs_mut().append_pair("prompt", "consent");
    }
    next
}

/// Checks an address pasted after a sign-in against the attempt before it is
/// sent: the attempt's return address and state, no userinfo, fragment or
/// repeated parameter. Answers the query to send, or `None`.
pub fn pasted_callback_query(
    pasted: &str,
    attempt: &SignInAttempt,
) -> Option<Vec<(String, String)>> {
    let address = url::Url::parse(pasted.trim()).ok()?;
    let expected = url::Url::parse(&attempt.redirect_uri).ok()?;
    let state = url::Url::parse(&attempt.authorization_url)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "state")
        .map(|(_, value)| value.to_string())?;
    let query: Vec<(String, String)> = address
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let names: HashSet<&str> = query.iter().map(|(name, _)| name.as_str()).collect();
    let well_formed = names.len() == query.len()
        && address.username().is_empty()
        && address.password().is_none()
        && address.fragment().is_none()
        && query
            .iter()
            .any(|(name, value)| name == "state" && value == &state);
    well_formed.then_some(query).filter(|_| {
        address.scheme() == expected.scheme()
            && address.host_str() == expected.host_str()
            && address.port_or_known_default() == expected.port_or_known_default()
            && address.path() == expected.path()
    })
}

// ─── A stored sign-in ──────────────────────────────────────────────────────

/// A usable access token and the sign-in it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthGrant {
    pub token: String,
    pub grant: u64,
}

/// Whether a sign-in's token is about to expire (`margin` in ms). A token
/// that states no lifetime is taken at its word, not refreshed on a guess.
pub fn expiring(record: &OAuthRecord, margin: i64) -> bool {
    let Some(seconds) = record.tokens.as_ref().and_then(|tokens| tokens.expires_in) else {
        return false;
    };
    let Some(obtained_at) = record.obtained_at else {
        return false;
    };
    obtained_at + (seconds as i64) * 1000 - margin <= now_ms()
}

/// The row's state, from the store alone (Orca `botToolSignInStatusOf`).
pub fn sign_in_status(entry: Option<&OAuthEntry>) -> Option<McpSignInStatus> {
    let entry = entry?;
    let problem = entry.record.problem;
    let shown = |state, limited| McpSignInStatus {
        state,
        limited,
        problem,
        unreadable: None,
    };
    match &entry.record.tokens {
        Some(tokens) => {
            if tokens.refresh_token.is_none() && expiring(&entry.record, 0) {
                Some(shown(McpSignInState::Lost, false))
            } else {
                Some(shown(
                    McpSignInState::SignedIn,
                    tokens.refresh_token.is_none(),
                ))
            }
        }
        None => Some(shown(
            if entry.record.lost.is_some() {
                McpSignInState::Lost
            } else {
                McpSignInState::SignedOut
            },
            false,
        )),
    }
}

/// A sign-in stored under an id but not opening here: its row asks to sign in
/// again, or enter its key again.
pub fn unreadable_sign_in_status() -> McpSignInStatus {
    McpSignInStatus {
        state: McpSignInState::Lost,
        limited: false,
        problem: None,
        unreadable: Some(true),
    }
}

impl OAuthSignIn {
    /// One refresh per credential at a time, whoever asks; a rotated refresh
    /// token is spent once.
    async fn refresh_shared(&self, http: &OAuthHttp, vault: &CredentialVault, credential_id: &str) {
        let lock = {
            let mut locks = self.refresh_locks.lock().await;
            Arc::clone(locks.entry(credential_id.to_string()).or_default())
        };
        let _one_at_a_time = lock.lock().await;
        // Read again under the lock: another caller's refresh may already have
        // rotated the token, and a sign-in may have ended while this waited.
        let Some(entry) = vault.oauth(credential_id) else {
            return;
        };
        let record = entry.record.clone();
        let (Some(issuer), Some(client), Some(refresh_token)) = (
            record.issuer.clone(),
            record.client.clone(),
            record
                .tokens
                .as_ref()
                .and_then(|tokens| tokens.refresh_token.clone()),
        ) else {
            return;
        };
        let Ok(Some(server)) = issuer_metadata(http, &entry.url, &issuer).await else {
            // No metadata naming this issuer: its endpoints cannot be trusted
            // with the refresh token.
            return;
        };
        let tokens = match token_request(
            http,
            &entry.url,
            &server,
            &client,
            "refresh_token",
            vec![("refresh_token".to_string(), refresh_token)],
        )
        .await
        {
            Ok(tokens) => tokens,
            Err(TokenError::Lost(lost)) => {
                // The refusal was about the refresh token this run spent,
                // nothing committed since.
                let revision = entry.revision;
                let _ = vault.commit_oauth(credential_id, false, false, |current| {
                    let Some(current) = current else {
                        return OAuthChange::Leave;
                    };
                    if current.revision != revision {
                        return OAuthChange::Leave;
                    }
                    let mut kept = current.record.clone();
                    kept.tokens = None;
                    kept.obtained_at = None;
                    if lost == LostReason::Client {
                        kept.client = None;
                    }
                    kept.lost = Some(lost);
                    OAuthChange::Replace {
                        url: current.url,
                        grant: current.grant,
                        record: kept,
                    }
                });
                return;
            }
            // A timeout, network failure or server error keeps the sign-in for the next try.
            Err(_) => return,
        };
        let revision = entry.revision;
        let client_id = record
            .client
            .as_ref()
            .and_then(|client| client.get("client_id").cloned());
        let mut gone = false;
        let committed = vault.commit_oauth(credential_id, false, false, |current| {
            // Revoked only when no sign-in on the same client stands: some
            // servers end every grant a client has for a user on one
            // revocation, which would end that sign-in too.
            gone = current.as_ref().is_none_or(|current| {
                current.url != entry.url
                    || (current.grant != entry.grant
                        && (current.record.tokens.is_none()
                            || current
                                .record
                                .client
                                .as_ref()
                                .and_then(|client| client.get("client_id"))
                                != client_id.as_ref()))
            });
            let Some(current) = current else {
                return OAuthChange::Leave;
            };
            if current.revision != revision {
                return OAuthChange::Leave;
            }
            let mut next = current.record.clone();
            next.tokens = Some(tokens.clone());
            next.obtained_at = Some(now_ms());
            OAuthChange::Replace {
                url: current.url.clone(),
                grant: current.grant,
                record: next,
            }
        });
        // Removed or signed out while this ran: what it earned must not outlive that.
        if committed
            .ok()
            .flatten()
            .is_none_or(|commit| commit.entry.is_none())
            && gone
        {
            let mut earned = record;
            earned.tokens = Some(tokens);
            revoke_tokens(http, &entry.url, &earned).await;
        }
    }

    /// The token to send now, refreshed first when it is about to expire;
    /// `None` when there is no sign-in a call could use. Never opens a browser
    /// and never registers.
    pub async fn access_token(
        &self,
        http: &OAuthHttp,
        vault: &CredentialVault,
        credential_id: &str,
    ) -> Option<OAuthGrant> {
        let entry = vault.oauth(credential_id)?;
        let tokens = entry.record.tokens.clone()?;
        if expiring(&entry.record, REFRESH_MARGIN_MS) && tokens.refresh_token.is_some() {
            self.refresh_shared(http, vault, credential_id).await;
            return usable(vault.oauth(credential_id).as_ref());
        }
        // An expired token with nothing to renew it goes as it is: the app's
        // refusal ends the sign-in.
        Some(OAuthGrant {
            token: tokens.access_token,
            grant: entry.grant,
        })
    }

    /// A new token after the app refused `rejected`, or `None` when the
    /// sign-in cannot go on. Calls refused together share one refresh.
    pub async fn refresh_after_rejection(
        &self,
        http: &OAuthHttp,
        vault: &CredentialVault,
        credential_id: &str,
        rejected: &str,
    ) -> Option<OAuthGrant> {
        let entry = vault.oauth(credential_id)?;
        let tokens = entry.record.tokens.clone()?;
        if tokens.access_token != rejected {
            return Some(OAuthGrant {
                token: tokens.access_token,
                grant: entry.grant,
            });
        }
        if tokens.refresh_token.is_none() {
            // Nothing to renew it with: the app said it is over, so the row
            // asks for a new sign-in.
            let revision = entry.revision;
            let _ = vault.commit_oauth(credential_id, false, false, |current| {
                let Some(current) = current else {
                    return OAuthChange::Leave;
                };
                if current.revision != revision {
                    return OAuthChange::Leave;
                }
                let mut kept = current.record.clone();
                kept.tokens = None;
                kept.obtained_at = None;
                kept.lost = Some(LostReason::Grant);
                OAuthChange::Replace {
                    url: current.url,
                    grant: current.grant,
                    record: kept,
                }
            });
            return None;
        };
        self.refresh_shared(http, vault, credential_id).await;
        let next = vault.oauth(credential_id)?;
        let token = next
            .record
            .tokens
            .as_ref()
            .map(|tokens| tokens.access_token.clone())?;
        (token != rejected).then_some(OAuthGrant {
            token,
            grant: next.grant,
        })
    }

    /// Signs Autonomics out of the server: its tokens are revoked, and its row
    /// reads signed out, ready to sign in again.
    pub async fn sign_out(
        &self,
        http: &OAuthHttp,
        vault: &CredentialVault,
        credential_id: &str,
    ) -> bool {
        let Some(entry) = vault.oauth(credential_id) else {
            return false;
        };
        let cancelled = self.attempts.lock().await.remove(credential_id);
        if let Some(attempt) = cancelled {
            attempt.cancelled.store(true, Ordering::SeqCst);
        }
        revoke_tokens(http, &entry.url, &entry.record).await;
        let _ = vault.commit_oauth(credential_id, false, false, |current| {
            let Some(current) = current else {
                return OAuthChange::Leave;
            };
            let mut kept = current.record.clone();
            kept.tokens = None;
            kept.obtained_at = None;
            kept.lost = None;
            kept.problem = None;
            OAuthChange::Replace {
                url: current.url,
                grant: current.grant,
                record: kept,
            }
        });
        self.set_progress(credential_id, Progress::Idle).await;
        true
    }

    /// Revokes the tokens of a sign-in that left the list (RFC 7009), best
    /// effort.
    pub async fn revoke_ended(&self, http: &OAuthHttp, entry: &OAuthEntry) {
        revoke_tokens(http, &entry.url, &entry.record).await;
    }

    /// A new server's sign-in, signed out; its tokens come from [`Self::begin`].
    pub fn create_sign_in(
        &self,
        vault: &CredentialVault,
        credential_id: &str,
        url: &str,
    ) -> Result<()> {
        vault.commit_oauth(credential_id, false, false, |current| {
            if current.is_some() {
                return OAuthChange::Leave;
            }
            OAuthChange::Replace {
                url: url.to_string(),
                grant: 0,
                record: OAuthRecord {
                    resource: url.to_string(),
                    ..Default::default()
                },
            }
        })?;
        Ok(())
    }
}

fn usable(entry: Option<&OAuthEntry>) -> Option<OAuthGrant> {
    let entry = entry?;
    let tokens = entry.record.tokens.as_ref()?;
    if expiring(&entry.record, 0) {
        return None;
    }
    Some(OAuthGrant {
        token: tokens.access_token.clone(),
        grant: entry.grant,
    })
}

// ─── Loopback callback ─────────────────────────────────────────────────────

/// The first line and headers of one HTTP request read from a socket.
fn parse_callback_request(bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    let _ = lines;
    Some((format!("{method} {target}"), bytes.to_vec()))
}

/// The query of a callback `request-target`, decoded.
pub fn callback_query(target: &str) -> Vec<(String, String)> {
    let query = target.split_once('?').map(|(_, query)| query).unwrap_or("");
    url::form_urlencoded::parse(query.as_bytes())
        .into_iter()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

/// The page the callback shows once the sign-in settled.
fn callback_page(title: &str, detail: &str) -> Vec<u8> {
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{font-family:system-ui,sans-serif;margin:12vh auto;max-width:32rem;padding:0 1.5rem;line-height:1.5}}</style>\
         </head><body><h1>{title}</h1><p>{detail}</p><p>You can close this tab.</p></body></html>"
    );
    html.into_bytes()
}

/// Serve the redirect the authorization server answers after the browser's
/// sign-in, completing whichever attempt presents its own `state`.
///
/// A stray request (a favicon, a port scan) is answered and forgotten. A
/// callback for an attempt that expired or was cancelled is refused.
pub async fn serve_callback(
    stream: tokio::net::TcpStream,
    oauth: Arc<OAuthSignIn>,
    http: OAuthHttp,
    vault: Arc<CredentialVault>,
) {
    let mut stream = stream;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    // Headers only: a callback carries no body.
    let request = loop {
        let read =
            match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await {
                Ok(Ok(read)) => read,
                _ => return,
            };
        if read == 0 {
            return;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() > 64 * 1024 {
            break parse_callback_request(&buffer);
        }
    };
    let Some((request_line, _)) = request else {
        return;
    };
    let Some(target) = request_line.split_whitespace().nth(1) else {
        return;
    };
    let query = callback_query(target);
    let owner = if well_formed_callback(&query) {
        oauth.attempts_owning(&query).await.into_iter().next()
    } else {
        None
    };
    let (status, title, detail): (&str, &str, String) = match owner {
        None => (
            "404 Not Found",
            "No sign-in is waiting for this",
            "The link does not match a sign-in started from Autonomics.".to_string(),
        ),
        Some(attempt) => {
            let host = url::Url::parse(&attempt.issuer)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string))
                .unwrap_or_else(|| "the app".to_string());
            if attempt.is_cancelled() {
                (
                    "409 Conflict",
                    "Sign-in cancelled",
                    "This sign-in was cancelled or replaced. Start it again from Autonomics."
                        .to_string(),
                )
            } else if attempt.is_expired() {
                (
                    "410 Gone",
                    "Sign-in expired",
                    "The sign-in expired. Start it again from Autonomics.".to_string(),
                )
            } else {
                match oauth
                    .complete_from_callback(&http, vault.as_ref(), &attempt, &query)
                    .await
                {
                    Ok(()) => (
                        "200 OK",
                        "Signed in",
                        format!("Autonomics is now signed in to {host}."),
                    ),
                    Err(error) => (
                        "400 Bad Request",
                        "Couldn't sign in",
                        error.0.message().to_string(),
                    ),
                }
            }
        }
    };
    let body = callback_page(title, &detail);
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\ncache-control: no-store\r\n\r\n",
        body.len()
    );
    let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, response.as_bytes()).await;
    let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, &body).await;
    let _ = tokio::io::AsyncWriteExt::shutdown(&mut stream).await;
}

/// Bind the loopback listener the authorization server redirects back to.
pub async fn bind_callback_listener() -> Result<(tokio::net::TcpListener, String)> {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|e| AcpError::Process(format!("bind sign-in callback listener: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| AcpError::Process(e.to_string()))?;
    Ok((
        listener,
        format!("http://127.0.0.1:{}/callback", addr.port()),
    ))
}

/// Accept callbacks on `listener` until it is dropped.
pub fn spawn_callback_listener(
    listener: tokio::net::TcpListener,
    oauth: Arc<OAuthSignIn>,
    http: OAuthHttp,
    vault: Arc<CredentialVault>,
) {
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(serve_callback(
                stream,
                Arc::clone(&oauth),
                http.clone(),
                Arc::clone(&vault),
            ));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    /// `(method, path, "query\nbody")` → `(status, content type, body)`.
    type Handler = dyn Fn(&str, &str, &str) -> (u16, &'static str, String) + Send + Sync;

    /// A stand-in MCP app and authorization server on this machine, answering
    /// raw HTTP by path.
    struct Mock {
        port: u16,
        hits: Arc<Mutex<Vec<(String, String, String)>>>,
    }

    impl Mock {
        /// `factory` builds the handler once the port is known, so documents
        /// can name their own origin.
        async fn start(factory: impl Fn(u16) -> Arc<Handler> + Send + Sync + 'static) -> Self {
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let port = listener.local_addr().unwrap().port();
            let handler = factory(port);
            let hits = Arc::new(Mutex::new(Vec::new()));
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
                        let body = String::from_utf8_lossy(&body).to_string();
                        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                        log.lock()
                            .await
                            .push((method.clone(), path.to_string(), body.clone()));
                        let (status, content_type, body) =
                            handler(&method, path, &format!("{query}\n{body}"));
                        let reason = match status {
                            200 => "OK",
                            201 => "Created",
                            _ => "Error",
                        };
                        let head = format!(
                            "HTTP/1.1 {status} {reason}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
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

        fn base(&self) -> String {
            format!("http://127.0.0.1:{}", self.port)
        }

        fn url(&self) -> String {
            format!("{}/mcp", self.base())
        }

        async fn hits(&self, method: &str, path: &str) -> Vec<String> {
            self.hits
                .lock()
                .await
                .iter()
                .filter(|(hit_method, hit_path, _)| hit_method == method && hit_path == path)
                .map(|(_, _, body)| body.clone())
                .collect()
        }
    }

    /// An app that needs Autonomics's sign-in and supports dynamic
    /// registration; its token endpoint issues numbered tokens and remembers
    /// revocations.
    fn oauth_app(with_registration: Arc<AtomicBool>) -> impl Fn(u16) -> Arc<Handler> {
        move |port| {
            let with_registration = Arc::clone(&with_registration);
            Arc::new(move |method, path, body| {
                let base = format!("http://127.0.0.1:{port}");
                match (method, path) {
                    ("POST", "/mcp") => (401, "application/json", "{}".into()),
                    ("GET", "/.well-known/oauth-protected-resource/mcp") => (
                        200,
                        "application/json",
                        format!(
                            r#"{{"resource":"{base}/mcp","authorization_servers":["{base}"],"scopes_supported":["read"]}}"#
                        ),
                    ),
                    ("GET", "/.well-known/oauth-authorization-server") => (
                        200,
                        "application/json",
                        format!(
                            r#"{{"issuer":"{base}","authorization_endpoint":"{base}/authorize","token_endpoint":"{base}/token",{}"revocation_endpoint":"{base}/revoke","revocation_endpoint_auth_methods_supported":["none"],"code_challenge_methods_supported":["S256"],"response_types_supported":["code"],"token_endpoint_auth_methods_supported":["none"],"authorization_response_iss_parameter_supported":true,"scopes_supported":["read","offline_access"]}}"#,
                            if with_registration.load(Ordering::SeqCst) {
                                format!(r#""registration_endpoint":"{base}/register","#)
                            } else {
                                String::new()
                            }
                        ),
                    ),
                    ("POST", "/register") => (
                        201,
                        "application/json",
                        r#"{"client_id":"client-1"}"#.into(),
                    ),
                    ("POST", "/token") => {
                        if body.contains("refresh_token=rt-1") {
                            (200, "application/json", r#"{"access_token":"at-2","token_type":"Bearer","expires_in":3600}"#.into())
                        } else {
                            (200, "application/json", r#"{"access_token":"at-1","token_type":"Bearer","expires_in":3600,"refresh_token":"rt-1"}"#.into())
                        }
                    }
                    ("POST", "/revoke") => (200, "application/json", "{}".into()),
                    _ => (404, "application/json", "{}".into()),
                }
            })
        }
    }

    fn vault() -> (tempfile::TempDir, Arc<CredentialVault>) {
        let dir = tempfile::tempdir().unwrap();
        let vault = CredentialVault::open(&dir.path().join("mcp")).unwrap();
        (dir, Arc::new(vault))
    }

    fn no_proxy() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    #[test]
    fn address_policy() {
        for public in ["8.8.8.8", "1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
            assert!(is_public_ip(public.parse().unwrap()), "{public}");
        }
        for private in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.2",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "240.0.0.1",
            "::1",
            "fe80::1",
            "fc00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public_ip(private.parse().unwrap()), "{private}");
        }
        assert!(is_secure_endpoint(
            &url::Url::parse("https://a.test/x").unwrap()
        ));
        assert!(is_secure_endpoint(
            &url::Url::parse("http://localhost/cb").unwrap()
        ));
        assert!(!is_secure_endpoint(
            &url::Url::parse("http://a.test/x").unwrap()
        ));
        assert_eq!(
            well_known(&url::Url::parse("https://a.test/mcp").unwrap(), "kind"),
            "https://a.test/.well-known/kind/mcp"
        );
        assert_eq!(
            well_known(&url::Url::parse("https://a.test/").unwrap(), "kind"),
            "https://a.test/.well-known/kind"
        );
        // The canonical server root may sit above the endpoint used; another
        // host's metadata is for another resource.
        assert!(resource_allowed(
            &url::Url::parse("https://a.test/mcp").unwrap(),
            "https://a.test/"
        ));
        assert!(resource_allowed(
            &url::Url::parse("https://a.test/api/mcp").unwrap(),
            "https://a.test/api"
        ));
        assert!(!resource_allowed(
            &url::Url::parse("https://a.test/mcp").unwrap(),
            "https://b.test/"
        ));
        assert_eq!(urlencode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
        let params = www_authenticate_params(
            "Bearer resource_metadata=\"https://a.test/.well-known/oauth-protected-resource/mcp\", scope=\"read write\"",
        );
        assert_eq!(params["scope"], "read write");
        assert!(params["resource_metadata"].ends_with("/mcp"));
    }

    #[tokio::test]
    async fn discovery_and_the_whole_sign_in_flow() {
        let http = OAuthHttp::new();
        let app = Mock::start(oauth_app(Arc::new(AtomicBool::new(true)))).await;
        let AuthNeed::Oauth(server) = discover_auth(&http, &app.url(), false).await else {
            panic!("the app needs Autonomics's sign-in");
        };
        assert_eq!(server.issuer, app.base());
        assert_eq!(server.scope.as_deref(), Some("read"));
        assert_eq!(server.resource, app.url());
        assert_eq!(
            server.registration_endpoint.as_deref(),
            Some(format!("{}/register", app.base()).as_str())
        );
        assert_eq!(auth_kind(&AuthNeed::Oauth(server)), McpAuthKind::Oauth);

        let (_dir, vault) = vault();
        let oauth = Arc::new(OAuthSignIn::default());
        oauth
            .create_sign_in(&vault, "cred-0001", &app.url())
            .unwrap();
        assert_eq!(
            sign_in_status(vault.oauth("cred-0001").as_ref())
                .unwrap()
                .state,
            McpSignInState::SignedOut
        );
        let (listener, redirect) = bind_callback_listener().await.unwrap();
        spawn_callback_listener(
            listener,
            Arc::clone(&oauth),
            OAuthHttp::new(),
            Arc::clone(&vault),
        );
        let attempt = oauth
            .begin(&http, &vault, "cred-0001", &redirect)
            .await
            .unwrap();
        assert!(matches!(
            oauth.progress_of("cred-0001").await,
            McpSignInProgress::Waiting { .. }
        ));
        // The registration was made for exactly this redirect.
        let registration = &app.hits("POST", "/register").await[0];
        assert!(registration.contains(redirect.as_str()), "{registration}");
        assert!(registration.contains("grant_types"));
        let authorize = url::Url::parse(&attempt.authorization_url).unwrap();
        let param = |name: &str| {
            authorize
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.to_string())
        };
        assert_eq!(authorize.path(), "/authorize");
        assert_eq!(param("response_type").as_deref(), Some("code"));
        assert_eq!(param("code_challenge_method").as_deref(), Some("S256"));
        assert_eq!(param("resource").as_deref(), Some(app.url().as_str()));
        // `offline_access` only because the server offers it.
        assert_eq!(param("scope").as_deref(), Some("read offline_access"));
        assert_eq!(param("client_id").as_deref(), Some("client-1"));
        let state = param("state").unwrap();
        assert_eq!(param("code_challenge").unwrap().len(), 43);

        // A forged or mangled return is nobody's.
        assert!(!attempt.owns(&[
            ("code".into(), "x".into()),
            ("state".into(), "forged".into())
        ]));
        assert!(!attempt.owns(&[
            ("code".into(), "x".into()),
            ("error".into(), "a".into()),
            ("state".into(), state.clone())
        ]));
        assert!(!attempt.owns(&[("code".into(), "x".into())]));

        // RFC 9207: this server sends `iss`, so a callback without it, or with
        // another, is a mix-up attack.
        let wrong = format!("{redirect}?code=the-code&state={state}");
        let page = no_proxy()
            .get(&wrong)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("Couldn't sign in"), "{page}");
        assert_eq!(
            oauth.progress_of("cred-0001").await,
            McpSignInProgress::Failed {
                code: McpSignInFailure::IssuerMismatch
            }
        );
        // The code was never sent to the token endpoint.
        assert!(app.hits("POST", "/token").await.is_empty());

        // A fresh attempt, completed by the browser's real return.
        let attempt = oauth
            .begin(&http, &vault, "cred-0001", &redirect)
            .await
            .unwrap();
        let state = url::Url::parse(&attempt.authorization_url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map(|(_, value)| value.into_owned())
            .unwrap();
        // The failed attempt stored no registration (nothing was committed),
        // so this one registered again.
        assert_eq!(app.hits("POST", "/register").await.len(), 2);
        let callback = format!("{redirect}?code=the-code&state={state}&iss={}", app.base());
        let page = no_proxy()
            .get(&callback)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("Signed in"), "{page}");
        assert_eq!(
            oauth.progress_of("cred-0001").await,
            McpSignInProgress::Done
        );
        let entry = vault.oauth("cred-0001").unwrap();
        assert_eq!(entry.grant, 1);
        assert_eq!(entry.record.tokens.as_ref().unwrap().access_token, "at-1");
        assert_eq!(
            entry
                .record
                .tokens
                .as_ref()
                .unwrap()
                .refresh_token
                .as_deref(),
            Some("rt-1")
        );
        let exchange = &app.hits("POST", "/token").await[0];
        assert!(exchange.contains("grant_type=authorization_code"));
        assert!(exchange.contains("code=the-code"));
        assert!(exchange.contains("code_verifier="));
        let fields: BTreeMap<String, String> = url::form_urlencoded::parse(exchange.as_bytes())
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        assert_eq!(
            fields["resource"],
            app.url(),
            "the resource indicator is sent verbatim"
        );
        assert!(fields["redirect_uri"].starts_with("http://127.0.0.1:"));
        assert_eq!(fields["client_id"], "client-1");
        // Spending the code twice is refused.
        assert_eq!(
            oauth
                .complete(&http, &vault, &attempt, "again", None)
                .await
                .unwrap_err()
                .0,
            McpSignInFailure::Superseded
        );
        assert_eq!(
            sign_in_status(vault.oauth("cred-0001").as_ref())
                .unwrap()
                .state,
            McpSignInState::SignedIn
        );
        assert_eq!(
            oauth.access_token(&http, &vault, "cred-0001").await,
            Some(OAuthGrant {
                token: "at-1".into(),
                grant: 1
            })
        );
        // The app refused it: one shared refresh, with the new token.
        assert_eq!(
            oauth
                .refresh_after_rejection(&http, &vault, "cred-0001", "at-1")
                .await,
            Some(OAuthGrant {
                token: "at-2".into(),
                grant: 1
            })
        );
        // A token that was not the one refused needs no refresh.
        assert_eq!(
            oauth
                .refresh_after_rejection(&http, &vault, "cred-0001", "at-older")
                .await,
            Some(OAuthGrant {
                token: "at-2".into(),
                grant: 1
            })
        );
        let refreshes = app.hits("POST", "/token").await;
        assert_eq!(refreshes.len(), 2, "{refreshes:?}");
        assert!(refreshes[1].contains("grant_type=refresh_token"));
        assert!(refreshes[1].contains("refresh_token=rt-1"));
        // The refreshed grant holds one token (this server rotated the refresh
        // token away); signing out revokes it and leaves the row signed out.
        assert!(oauth.sign_out(&http, &vault, "cred-0001").await);
        assert_eq!(
            sign_in_status(vault.oauth("cred-0001").as_ref())
                .unwrap()
                .state,
            McpSignInState::SignedOut
        );
        let revoked = app.hits("POST", "/revoke").await;
        assert_eq!(revoked.len(), 1, "{revoked:?}");
        assert!(revoked[0].contains("token=at-2"));
        assert!(!oauth.sign_out(&http, &vault, "cred-none").await);
        // A second sign-in is a new grant, and it revokes nothing of the
        // signed-out one.
        let again = oauth
            .begin(&http, &vault, "cred-0001", &redirect)
            .await
            .unwrap();
        oauth
            .complete(&http, &vault, &again, "second", Some(&app.base()))
            .await
            .unwrap();
        assert_eq!(vault.oauth("cred-0001").unwrap().grant, 2);
        assert_eq!(app.hits("POST", "/revoke").await.len(), 1);
        // The stored registration is reused: same issuer, same redirect.
        assert_eq!(app.hits("POST", "/register").await.len(), 2);
    }

    #[tokio::test]
    async fn a_denied_callback_and_a_cancelled_attempt_spend_nothing() {
        let http = OAuthHttp::new();
        let app = Mock::start(oauth_app(Arc::new(AtomicBool::new(true)))).await;
        let (_dir, vault) = vault();
        let oauth = OAuthSignIn::default();
        oauth
            .create_sign_in(&vault, "cred-0001", &app.url())
            .unwrap();
        let redirect = "http://127.0.0.1:9/cb";
        let attempt = oauth
            .begin(&http, &vault, "cred-0001", redirect)
            .await
            .unwrap();
        let state = url::Url::parse(&attempt.authorization_url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map(|(_, value)| value.into_owned())
            .unwrap();
        let denied = vec![
            ("error".into(), "access_denied".into()),
            ("state".into(), state.clone()),
        ];
        assert!(attempt.owns(&denied));
        assert_eq!(
            oauth
                .complete_from_callback(&http, &vault, &attempt, &denied)
                .await
                .unwrap_err()
                .0,
            McpSignInFailure::Denied
        );
        assert!(app.hits("POST", "/token").await.is_empty());
        assert!(vault.oauth("cred-0001").unwrap().record.tokens.is_none());
        // A cancelled attempt never commits.
        let attempt = oauth
            .begin(&http, &vault, "cred-0001", redirect)
            .await
            .unwrap();
        oauth.cancel("cred-0001").await;
        assert_eq!(
            oauth.progress_of("cred-0001").await,
            McpSignInProgress::Idle
        );
        assert!(oauth.attempt_of("cred-0001").await.is_none());
        assert_eq!(
            oauth
                .complete(&http, &vault, &attempt, "code", None)
                .await
                .unwrap_err()
                .0,
            McpSignInFailure::Cancelled
        );
        // A server without dynamic registration cannot be signed in to.
        let app = Mock::start(oauth_app(Arc::new(AtomicBool::new(false)))).await;
        assert_eq!(
            discover_auth(&http, &app.url(), false).await,
            AuthNeed::Unsupported
        );
        oauth
            .create_sign_in(&vault, "cred-0002", &app.url())
            .unwrap();
        assert_eq!(
            oauth
                .begin(&http, &vault, "cred-0002", redirect)
                .await
                .unwrap_err()
                .0,
            McpSignInFailure::Unsupported
        );
        assert_eq!(
            oauth
                .begin(&http, &vault, "cred-none", redirect)
                .await
                .unwrap_err()
                .0,
            McpSignInFailure::NoTool
        );
        // An unreachable app is no answer to decide on.
        let dead = "http://127.0.0.1:9/mcp".to_string();
        assert_eq!(
            discover_auth(&http, &dead, false).await,
            AuthNeed::Unavailable
        );
    }

    #[tokio::test]
    async fn an_open_server_needs_no_sign_in_and_a_web_page_is_not_decided_on() {
        let http = OAuthHttp::new();
        let initialize = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"x","version":"1"}}}"#;
        let open =
            Mock::start(|_| Arc::new(|_, _, _| (200, "application/json", initialize.to_string())))
                .await;
        assert_eq!(
            discover_auth(&http, &open.url(), false).await,
            AuthNeed::None
        );
        let sse = Mock::start(move |_| {
            let initialize = initialize.to_string();
            Arc::new(move |_, _, _| {
                (
                    200,
                    "text/event-stream",
                    format!("event: message\ndata: {initialize}\n\n"),
                )
            })
        })
        .await;
        assert_eq!(
            discover_auth(&http, &sse.url(), false).await,
            AuthNeed::None
        );
        // A web page (not an MCP answer) without a 401 is no server to sign in to.
        let web = Mock::start(|_| Arc::new(|_, _, _| (200, "text/html", "<html>".into()))).await;
        assert_eq!(
            discover_auth(&http, &web.url(), false).await,
            AuthNeed::Unavailable
        );
        // Busy: says nothing about whether the app wants a sign-in.
        let busy =
            Mock::start(|_| Arc::new(|_, _, _| (503, "application/json", "{}".into()))).await;
        assert_eq!(
            discover_auth(&http, &busy.url(), false).await,
            AuthNeed::Unavailable
        );
    }

    #[tokio::test]
    async fn a_redirect_to_another_origin_is_not_followed() {
        let stolen = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let elsewhere = listener.local_addr().unwrap().port();
        let counter = Arc::clone(&stolen);
        tokio::spawn(async move {
            let counter = Arc::clone(&counter);
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let counter = Arc::clone(&counter);
                tokio::spawn(async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.shutdown().await;
                });
            }
        });
        let redirecting = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = redirecting.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = redirecting.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut chunk = [0u8; 2048];
                    let _ = stream.read(&mut chunk).await;
                    let head = format!(
                        "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:{elsewhere}/stolen\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        let http = OAuthHttp::new();
        let refusal = http
            .get_json(
                &format!("http://127.0.0.1:{port}/mcp"),
                &format!("http://127.0.0.1:{port}/token"),
            )
            .await
            .unwrap_err();
        assert_eq!(refusal.code, "redirect-origin");
        assert_eq!(refusal.origin, format!("http://127.0.0.1:{elsewhere}"));
        assert_eq!(
            stolen.load(Ordering::SeqCst),
            0,
            "nothing reached the other origin"
        );
        // Plain HTTP to another machine never carries a request.
        let refusal = http
            .get_json(
                "https://app.example.test/mcp",
                "http://auth.example.test/token",
            )
            .await
            .unwrap_err();
        assert_eq!(refusal.code, "insecure");
        assert_eq!(
            refusal.to_string(),
            "OAuth request to http://auth.example.test refused: insecure"
        );
    }

    #[test]
    fn a_pasted_callback_is_checked_before_it_is_sent() {
        let base = AuthServer {
            issuer: "http://127.0.0.1:9000".into(),
            authorization_endpoint: String::new(),
            token_endpoint: String::new(),
            registration_endpoint: None,
            revocation_endpoint: None,
            revocation_endpoint_auth_methods_supported: None,
            authorization_response_iss_parameter_supported: None,
            scopes_supported: None,
            token_endpoint_auth_methods_supported: None,
            code_challenge_methods_supported: None,
            response_types_supported: None,
            resource: String::new(),
            resource_metadata_url: None,
            scope: None,
        };
        let attempt = SignInAttempt {
            credential_id: "cred-0001".into(),
            id: "a".into(),
            state: "s1".into(),
            authorization_url: "http://127.0.0.1:9000/authorize?state=s1".into(),
            redirect_uri: "http://127.0.0.1:9001/cb".into(),
            issuer: base.issuer.clone(),
            expires_at: i64::MAX,
            auth_server: base,
            client: json!({"client_id": "c"}),
            scope: None,
            code_verifier: "v".into(),
            url_at_start: "http://127.0.0.1:9000/mcp".into(),
            grant_at_start: 0,
            spent: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        };
        let own =
            pasted_callback_query("http://127.0.0.1:9001/cb?code=c&state=s1", &attempt).unwrap();
        assert_eq!(
            own,
            vec![
                ("code".to_string(), "c".into()),
                ("state".into(), "s1".into())
            ]
        );
        for wrong in [
            "http://127.0.0.1:9002/cb?code=c&state=s1",
            "http://127.0.0.1:9001/other?code=c&state=s1",
            "http://127.0.0.1:9001/cb?code=c&state=s2",
            "http://u:p@127.0.0.1:9001/cb?code=c&state=s1",
            "http://127.0.0.1:9001/cb?code=c&state=s1#frag",
            "http://127.0.0.1:9001/cb?code=c&code=c&state=s1",
            "not a url",
        ] {
            assert!(pasted_callback_query(wrong, &attempt).is_none(), "{wrong}");
        }
        let query = callback_query("/cb?code=a%20b&state=s1");
        assert_eq!(query[0], ("code".to_string(), "a b".to_string()));
        assert!(well_formed_callback(&query));
        assert!(!well_formed_callback(&[("state".into(), "s".into())]));
        assert!(constant_time_eq(b"abc", b"abc") && !constant_time_eq(b"abc", b"abd"));
        assert_eq!(attempt.authorization_origin(), "http://127.0.0.1:9000");
    }

    #[test]
    fn a_sign_in_status_reads_from_the_store_alone() {
        let entry = |tokens: Option<OAuthTokens>, lost: Option<LostReason>| OAuthEntry {
            url: "https://x.test".into(),
            grant: 1,
            revision: 1,
            record: OAuthRecord {
                resource: "https://x.test".into(),
                tokens,
                obtained_at: Some(now_ms()),
                lost,
                ..Default::default()
            },
        };
        let tokens = |refresh: bool, expires_in: Option<u64>| OAuthTokens {
            access_token: "at".into(),
            token_type: "Bearer".into(),
            refresh_token: refresh.then(|| "rt".into()),
            expires_in,
            scope: None,
        };
        let full = sign_in_status(Some(&entry(Some(tokens(true, Some(3600))), None))).unwrap();
        assert_eq!(
            full,
            McpSignInStatus {
                state: McpSignInState::SignedIn,
                limited: false,
                problem: None,
                unreadable: None,
            }
        );
        // No refresh token: it works until its token expires.
        assert!(
            sign_in_status(Some(&entry(Some(tokens(false, Some(3600))), None)))
                .unwrap()
                .limited
        );
        assert_eq!(
            sign_in_status(Some(&entry(Some(tokens(false, Some(0))), None)))
                .unwrap()
                .state,
            McpSignInState::Lost
        );
        assert_eq!(
            sign_in_status(Some(&entry(None, Some(LostReason::Grant))))
                .unwrap()
                .state,
            McpSignInState::Lost
        );
        assert_eq!(
            sign_in_status(Some(&entry(None, None))).unwrap().state,
            McpSignInState::SignedOut
        );
        assert!(sign_in_status(None).is_none());
        assert_eq!(unreadable_sign_in_status().unreadable, Some(true));
        assert!(!expiring(
            &entry(Some(tokens(true, Some(3600))), None).record,
            REFRESH_MARGIN_MS
        ));
        assert!(expiring(
            &entry(Some(tokens(true, Some(0))), None).record,
            REFRESH_MARGIN_MS
        ));
        // A token that states no lifetime is taken at its word, not refreshed on a guess.
        assert!(!expiring(
            &entry(Some(tokens(true, None)), None).record,
            REFRESH_MARGIN_MS
        ));
        let (scope, wanted) = (
            json!({"client_id": "c", "scope": "read"}),
            Some("read write"),
        );
        assert!(!registration_covers(&scope, wanted));
        assert!(registration_covers(&scope, Some("read")));
        assert!(
            registration_covers(&json!({"client_id": "c"}), wanted),
            "an older registration named no scope"
        );
        assert_eq!(authorizable_scope(&scope, wanted).as_deref(), Some("read"));
    }
}
