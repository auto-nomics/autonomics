//! Antigravity's three MCP quirks (Orca `antigravity-acp-mcp-servers.ts` and
//! `agy-conversation-backend.ts`).
//!
//! 1. **Scoped names.** Every Antigravity chat shares one `agy acp` server
//!    process, so two sessions given a server under one global name would
//!    collide. Each server Autonomics hands a session is renamed to a unique
//!    `<name>_<8 hex>` per scope and definition.
//! 2. **Wrapped stdio.** A stdio server is handed as `autonomics mcp
//!    stdio-bridge`, so a Windows `.cmd` shim or a Unix launcher survives
//!    Antigravity's spawn; the real command travels in the environment, in
//!    chunks no platform's limit exceeds.
//! 3. **Resume cursor.** agy keeps a session's MCP set, so resuming a session
//!    whose servers changed would silently run with the old ones. The set a
//!    session was opened with is recorded beside it; when it no longer
//!    matches, the session is replaced by a new one instead of resumed.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;

use crate::mcp::types::{McpEnvPair, McpServerSpec};

pub const STDIO_BRIDGE_ARGS: [&str; 2] = ["mcp", "stdio-bridge"];
pub const MCP_STDIO_TARGET_ENV: &str = "AUTONOMICS_MCP_STDIO_TARGET";
/// Keep each env entry well below Linux's 128 KiB `MAX_ARG_STRLEN` (and
/// `cmd.exe`'s 8,191-character limit).
pub const MAX_ENV_CHUNK_BYTES: usize = 64 * 1024;
pub const MAX_CMD_ENV_CHUNK_BYTES: usize = 4_096;
const MAX_SCOPED_NAME_LENGTH: usize = 64;
const SCOPE_SUFFIX_LENGTH: usize = 8;

/// Split `payload` into env entries each at most `max_chunk_bytes` of UTF-8,
/// never splitting a character: `AUTONOMICS_MCP_STDIO_TARGET`, then
/// `AUTONOMICS_MCP_STDIO_TARGET_0`, `_1`, ….
pub fn encode_stdio_target_env(payload: &str, max_chunk_bytes: usize) -> Vec<McpEnvPair> {
    if payload.len() <= max_chunk_bytes {
        return vec![McpEnvPair {
            name: MCP_STDIO_TARGET_ENV.to_string(),
            value: payload.to_string(),
        }];
    }
    let mut entries = Vec::new();
    let mut index = 0;
    let mut start = 0;
    while start < payload.len() {
        let mut end = start;
        let mut bytes = 0;
        while end < payload.len() {
            let next = payload[end..].chars().next().map_or(0, char::len_utf8);
            if bytes + next > max_chunk_bytes && end > start {
                break;
            }
            bytes += next;
            end += next;
        }
        entries.push(McpEnvPair {
            name: format!("{MCP_STDIO_TARGET_ENV}_{index}"),
            value: payload[start..end].to_string(),
        });
        index += 1;
        start = end;
    }
    entries
}

/// Reassemble the payload from [`encode_stdio_target_env`]'s entries.
pub fn decode_stdio_target_env(env: &std::collections::BTreeMap<String, String>) -> Option<String> {
    if let Some(payload) = env.get(MCP_STDIO_TARGET_ENV).filter(|v| !v.is_empty()) {
        return Some(payload.clone());
    }
    let mut parts = Vec::new();
    for index in 0..128 {
        match env.get(&format!("{MCP_STDIO_TARGET_ENV}_{index}")) {
            Some(chunk) => parts.push(chunk.clone()),
            None => break,
        }
    }
    (!parts.is_empty()).then(|| parts.concat())
}

fn sorted_pairs(pairs: &[McpEnvPair]) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|pair| (pair.name.to_lowercase(), pair.value.clone()))
        .collect();
    pairs.sort();
    pairs
}

/// A loopback relay path (with its query), when the URL is one.
fn loopback_relay_path(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let loopback = matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    );
    if parsed.scheme() != "http" || !loopback || !parsed.path().starts_with("/mcp-relay/") {
        return None;
    }
    Some(format!(
        "{}{}",
        parsed.path(),
        parsed
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default()
    ))
}

/// Stable config identity for scoping: excludes the ephemeral loopback relay
/// port and bearer token, which change every run.
fn stable_identity(server: &McpServerSpec) -> Value {
    match server {
        McpServerSpec::Stdio {
            command, args, env, ..
        } => serde_json::json!({
            "kind": "stdio",
            "command": command,
            "args": args,
            "env": sorted_pairs(env),
        }),
        McpServerSpec::Url {
            transport,
            url,
            headers,
            ..
        } => match loopback_relay_path(url) {
            Some(relay_path)
                if headers
                    .iter()
                    .any(|h| h.name.eq_ignore_ascii_case("authorization")) =>
            {
                serde_json::json!({
                    "kind": transport,
                    "relayPath": relay_path,
                    "headers": sorted_pairs(&headers.iter().filter(|h| !h.name.eq_ignore_ascii_case("authorization")).cloned().collect::<Vec<_>>()),
                })
            }
            _ => serde_json::json!({
                "kind": transport,
                "url": url,
                "headers": sorted_pairs(headers),
            }),
        },
    }
}

fn scoped_prefix(name: &str) -> String {
    const LIMIT: usize = MAX_SCOPED_NAME_LENGTH - SCOPE_SUFFIX_LENGTH - 1;
    let mut prefix = String::new();
    for ch in name.chars() {
        if prefix.len() + ch.len_utf8() > LIMIT {
            break;
        }
        prefix.push(ch);
    }
    prefix
}

/// Deterministic scoped MCP server name for a shared Antigravity ACP server
/// (always suffixed).
pub fn scope_antigravity_server_name(server: &McpServerSpec, scope_key: &str) -> String {
    let hash = sha2::Sha256::digest(
        serde_json::to_string(&serde_json::json!([
            scope_key,
            server.name(),
            stable_identity(server)
        ]))
        .unwrap_or_default()
        .as_bytes(),
    );
    let suffix: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}_{}", scoped_prefix(server.name()), suffix)
}

/// A server under another name.
fn renamed(server: &McpServerSpec, name: String) -> McpServerSpec {
    match server {
        McpServerSpec::Stdio {
            command, args, env, ..
        } => McpServerSpec::Stdio {
            name,
            command: command.clone(),
            args: args.clone(),
            env: env.clone(),
        },
        McpServerSpec::Url {
            transport,
            url,
            headers,
            ..
        } => McpServerSpec::Url {
            transport: transport.clone(),
            name,
            url: url.clone(),
            headers: headers.clone(),
        },
    }
}

/// Scope every server's name for Antigravity; other harnesses are untouched.
pub fn scope_antigravity_servers(
    preset: &str,
    servers: &[McpServerSpec],
    scope_key: &str,
) -> Vec<McpServerSpec> {
    if preset != "antigravity" {
        return servers.to_vec();
    }
    servers
        .iter()
        .map(|server| renamed(server, scope_antigravity_server_name(server, scope_key)))
        .collect()
}

/// Scope every server's name, and wrap each stdio one behind
/// `autonomics mcp stdio-bridge` when a launcher is known.
///
/// `scope_key` names what the servers belong to (`host` for the host's list).
/// `launcher` is the absolute path of the `autonomics` binary; `None` leaves
/// stdio servers as they are. `windows_cmd_shim`: the launcher is a `.cmd`
/// script, which Antigravity can only start through `cmd`.
pub fn wrap_antigravity_servers(
    preset: &str,
    servers: &[McpServerSpec],
    scope_key: &str,
    launcher: Option<&Path>,
    windows_cmd_shim: bool,
) -> Vec<McpServerSpec> {
    let scoped = scope_antigravity_servers(preset, servers, scope_key);
    if preset != "antigravity" || launcher.is_none() {
        return scoped;
    }
    let launcher = launcher.expect("checked above").display().to_string();
    scoped
        .into_iter()
        .map(|server| match server {
            McpServerSpec::Url { .. } => server,
            McpServerSpec::Stdio {
                name,
                command,
                args,
                env,
                ..
            } => {
                let payload = serde_json::json!({
                    "command": command,
                    "args": args,
                    "env": env.iter().map(|pair| (pair.name.clone(), pair.value.clone())).collect::<std::collections::BTreeMap<_, _>>(),
                });
                let payload = serde_json::to_string(&payload).unwrap_or_default();
                let env = encode_stdio_target_env(
                    &payload,
                    if windows_cmd_shim {
                        MAX_CMD_ENV_CHUNK_BYTES
                    } else {
                        MAX_ENV_CHUNK_BYTES
                    },
                );
                if windows_cmd_shim {
                    McpServerSpec::Stdio {
                        name,
                        command: "cmd".to_string(),
                        args: [
                            "/c",
                            launcher.as_str(),
                            STDIO_BRIDGE_ARGS[0],
                            STDIO_BRIDGE_ARGS[1],
                        ]
                        .into_iter()
                        .map(str::to_string)
                        .collect(),
                        env,
                    }
                } else {
                    McpServerSpec::Stdio {
                        name,
                        command: launcher.clone(),
                        args: STDIO_BRIDGE_ARGS.iter().map(|arg| (*arg).to_string()).collect(),
                        env,
                    }
                }
            }
        })
        .collect()
}

// ─── Resume cursor ─────────────────────────────────────────────────────────

const MAX_CURSOR_LENGTH: usize = 4096;
const MAX_MCP_NAME_HASHES: usize = 200;

/// What one Antigravity chat keeps about how it was opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyCursor {
    pub v: u8,
    /// The sign-in the session runs on: a change moves it to a new session.
    pub auth: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The servers the session was opened with: a hash per name, or past
    /// [`MAX_MCP_NAME_HASHES`] one digest of them all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpState {
    Names(Vec<String>),
    Digest(String),
}

/// Why a saved session must be replaced rather than resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyReplacement {
    BackendChanged(&'static str),
    McpServersChanged(&'static str),
}

fn hash_mcp_server_name(name: &str) -> String {
    sha2::Sha256::digest(name.as_bytes())
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn digest_mcp_name_hashes(sorted_hashes: &[String]) -> String {
    sha2::Sha256::digest(
        serde_json::to_string(sorted_hashes)
            .unwrap_or_default()
            .as_bytes(),
    )
    .iter()
    .take(8)
    .map(|b| format!("{b:02x}"))
    .collect()
}

fn launch_mcp_name_hashes(names: &[String]) -> Vec<String> {
    let mut hashes: Vec<String> = names
        .iter()
        .map(|name| hash_mcp_server_name(name))
        .collect();
    hashes.sort();
    hashes.dedup();
    hashes
}

fn encode_mcp_state(sorted_hashes: Vec<String>) -> McpState {
    if sorted_hashes.len() > MAX_MCP_NAME_HASHES {
        McpState::Digest(digest_mcp_name_hashes(&sorted_hashes))
    } else {
        McpState::Names(sorted_hashes)
    }
}

/// Read a saved cursor; `None` when there is none, or when it is malformed,
/// oversized or of a newer schema (which must fail closed).
pub fn read_agy_cursor(cursor: Option<&str>) -> Option<AgyCursor> {
    let cursor = cursor?;
    if cursor.len() > MAX_CURSOR_LENGTH {
        return None;
    }
    serde_json::from_str::<AgyCursor>(cursor)
        .ok()
        .filter(|parsed| parsed.v == 1)
}

/// The sign-in route a session runs on, as the cursor names it.
pub fn agy_auth_route(auth_method: Option<&str>) -> &'static str {
    match auth_method {
        None | Some("oauth-personal") | Some("cached_token") => "agy-login",
        Some(id) if id.contains("api") => "gemini-api-key",
        Some(_) => "agent-platform",
    }
}

/// The cursor to save once a session opened: the sign-in, the model it
/// started on, and the servers it was given (added to those an earlier run of
/// the same session recorded).
pub fn record_agy_cursor(
    previous: Option<&str>,
    auth_route: &str,
    server_names: &[String],
    startup_model: Option<&str>,
) -> String {
    let recorded = read_agy_cursor(previous);
    let current = launch_mcp_name_hashes(server_names);
    let mcp = match recorded.as_ref().and_then(|recorded| recorded.mcp.as_ref()) {
        Some(McpState::Names(recorded)) => {
            let mut merged = recorded.clone();
            merged.extend(current);
            merged.sort();
            merged.dedup();
            encode_mcp_state(merged)
        }
        _ => encode_mcp_state(current),
    };
    let model = startup_model
        .map(ToOwned::to_owned)
        .or_else(|| {
            recorded
                .as_ref()
                .and_then(|recorded| recorded.model.clone())
        })
        .filter(|model| !model.is_empty() && model.len() <= 256);
    let cursor = AgyCursor {
        v: 1,
        auth: recorded
            .as_ref()
            .map_or_else(|| auth_route.to_string(), |recorded| recorded.auth.clone()),
        model,
        mcp: Some(mcp),
    };
    serde_json::to_string(&cursor).unwrap_or_default()
}

/// The same cursor with another model, when it names one.
pub fn agy_cursor_with_model(cursor: &str, model: &str) -> Option<String> {
    let recorded = read_agy_cursor(Some(cursor))?;
    if model.is_empty() || model.len() > 256 || recorded.model.as_deref() == Some(model) {
        return None;
    }
    let next = AgyCursor {
        model: Some(model.to_string()),
        ..recorded
    };
    serde_json::to_string(&next).ok()
}

/// Why the saved session must be replaced before any reopen attempt; `None`
/// when it may be resumed.
///
/// - A cursor of another sign-in, or one this build cannot read, is a backend
///   change.
/// - A server the session was opened with that is gone now, or (past the list
///   limit) a different server set, means agy would run the old set.
/// - A session opened before cursors recorded servers is replaced when it
///   would now get any; one that never had any (no servers named now) is left.
pub fn diagnose_before_resume(
    cursor: Option<&str>,
    auth_route: &str,
    server_names: &[String],
) -> Option<AgyReplacement> {
    let recorded = read_agy_cursor(cursor);
    if recorded
        .as_ref()
        .is_some_and(|recorded| recorded.auth != auth_route)
    {
        return Some(AgyReplacement::BackendChanged("auth-changed"));
    }
    let current = launch_mcp_name_hashes(server_names);
    match recorded.as_ref().and_then(|recorded| recorded.mcp.as_ref()) {
        None => {
            if cursor.is_some_and(|cursor| !cursor.is_empty()) && recorded.is_none() {
                // Present but malformed, oversized, or a newer schema.
                return Some(AgyReplacement::BackendChanged("unrecognized-cursor"));
            }
            match recorded {
                Some(_) => {
                    if current.is_empty() {
                        None
                    } else {
                        Some(AgyReplacement::McpServersChanged("pre-mcp-cursor"))
                    }
                }
                // Adopted external conversations never had Autonomics's
                // servers; adding them is additive only when there are none.
                None => (!current.is_empty())
                    .then_some(AgyReplacement::McpServersChanged("cursorless-with-mcp")),
            }
        }
        Some(McpState::Names(recorded)) => {
            let present = current
                .iter()
                .collect::<std::collections::HashSet<&String>>();
            recorded
                .iter()
                .any(|hash| !present.contains(hash))
                .then_some(AgyReplacement::McpServersChanged("mcp-server-removed"))
        }
        Some(McpState::Digest(recorded)) => {
            let McpState::Digest(digest) = encode_mcp_state(current) else {
                return Some(AgyReplacement::McpServersChanged("mcp-digest-changed"));
            };
            (digest != *recorded).then_some(AgyReplacement::McpServersChanged("mcp-digest-changed"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn http(name: &str, url: &str, token: &str) -> McpServerSpec {
        McpServerSpec::Url {
            transport: "http".into(),
            name: name.into(),
            url: url.into(),
            headers: vec![
                McpEnvPair {
                    name: "Authorization".into(),
                    value: format!("Bearer {token}"),
                },
                McpEnvPair {
                    name: "X-Other".into(),
                    value: "keep".into(),
                },
            ],
        }
    }

    #[test]
    fn a_stdio_target_is_chunked_without_splitting_characters() {
        let pairs = encode_stdio_target_env("short", 64);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].name, MCP_STDIO_TARGET_ENV);
        let payload = "é".repeat(50);
        let pairs = encode_stdio_target_env(&payload, 33);
        assert!(pairs.len() > 1);
        assert_eq!(pairs[0].name, format!("{MCP_STDIO_TARGET_ENV}_0"));
        assert!(pairs.iter().all(|pair| pair.value.len() <= 33));
        assert!(pairs.iter().all(|pair| pair.value.starts_with('é')));
        let env: BTreeMap<String, String> = pairs
            .iter()
            .map(|pair| (pair.name.clone(), pair.value.clone()))
            .collect();
        assert_eq!(
            decode_stdio_target_env(&env).as_deref(),
            Some(payload.as_str())
        );
        assert_eq!(decode_stdio_target_env(&BTreeMap::new()), None);
    }

    #[test]
    fn scoped_names_ignore_the_relays_port_and_token() {
        let a = http(
            "research",
            "http://127.0.0.1:40001/mcp-relay/builtin/research/mcp",
            "token-a",
        );
        let b = http(
            "research",
            "http://127.0.0.1:49999/mcp-relay/builtin/research/mcp",
            "token-b",
        );
        let first = scope_antigravity_server_name(&a, "host");
        assert_eq!(first, scope_antigravity_server_name(&b, "host"));
        assert!(first.starts_with("research_"));
        assert_eq!(first.len(), "research".len() + 1 + SCOPE_SUFFIX_LENGTH);
        // A different other header, server, or scope is another name.
        let mut other_header = b.clone();
        if let McpServerSpec::Url { headers, .. } = &mut other_header {
            headers[1].value = "drop".into();
        }
        assert_ne!(first, scope_antigravity_server_name(&other_header, "host"));
        let other = http("research", "https://mcp.example.test/mcp", "t");
        assert_ne!(first, scope_antigravity_server_name(&other, "host"));
        assert_ne!(first, scope_antigravity_server_name(&a, "session:1"));
        // A direct URL keeps its address in its identity, token or no.
        let direct_a = http("x", "https://mcp.example.test/mcp", "t1");
        let direct_b = http("x", "https://mcp.example.test/mcp", "t2");
        assert_ne!(
            scope_antigravity_server_name(&direct_a, "host"),
            scope_antigravity_server_name(&direct_b, "host")
        );
        // A long name is cut so the whole stays within 64 characters.
        let long = http(&"l".repeat(80), "https://mcp.example.test", "t");
        assert_eq!(
            scope_antigravity_server_name(&long, "host").len(),
            MAX_SCOPED_NAME_LENGTH
        );
        // Other harnesses are left alone.
        let servers = vec![a.clone()];
        assert_eq!(
            scope_antigravity_servers("codex", &servers, "host"),
            servers
        );
        let scoped = scope_antigravity_servers("antigravity", &servers, "host");
        assert_eq!(scoped[0].name(), first);
    }

    #[test]
    fn stdio_servers_are_wrapped_behind_the_bridge() {
        let stdio = McpServerSpec::Stdio {
            name: "local".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "srv".into()],
            env: vec![McpEnvPair {
                name: "K".into(),
                value: "v".into(),
            }],
        };
        let servers = vec![stdio.clone(), http("web", "https://w.test", "t")];
        // Without a launcher only the names are scoped.
        let bare = wrap_antigravity_servers("antigravity", &servers, "host", None, false);
        assert!(matches!(&bare[0], McpServerSpec::Stdio { command, .. } if command == "npx"));
        let wrapped = wrap_antigravity_servers(
            "antigravity",
            &servers,
            "host",
            Some(Path::new("/usr/bin/autonomics")),
            false,
        );
        let McpServerSpec::Stdio {
            command, args, env, ..
        } = &wrapped[0]
        else {
            panic!("still stdio");
        };
        assert_eq!(command, "/usr/bin/autonomics");
        assert_eq!(
            args,
            &STDIO_BRIDGE_ARGS
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        );
        let payload = decode_stdio_target_env(
            &env.iter()
                .map(|pair| (pair.name.clone(), pair.value.clone()))
                .collect(),
        )
        .unwrap();
        let payload: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(payload["command"], "npx");
        assert_eq!(payload["args"], serde_json::json!(["-y", "srv"]));
        assert_eq!(payload["env"]["K"], "v");
        assert!(matches!(wrapped[1], McpServerSpec::Url { .. }));
        // On Windows a `.cmd` launcher goes through cmd, with smaller chunks.
        let shim = wrap_antigravity_servers(
            "antigravity",
            &servers,
            "host",
            Some(Path::new("C:\\autonomics.cmd")),
            true,
        );
        let McpServerSpec::Stdio { command, args, .. } = &shim[0] else {
            panic!("still stdio");
        };
        assert_eq!(command, "cmd");
        assert_eq!(args[..3], ["/c", "C:\\autonomics.cmd", "mcp"]);
        // Other harnesses are not touched.
        assert_eq!(
            wrap_antigravity_servers(
                "codex",
                &servers,
                "host",
                Some(Path::new("/usr/bin/autonomics")),
                false
            ),
            servers
        );
    }

    #[test]
    fn a_cursor_records_the_servers_a_session_opened_with() {
        let names = vec!["autonomics".to_string(), "linear".to_string()];
        let cursor = record_agy_cursor(None, "agy-login", &names, Some("gemini-2.5-pro"));
        let parsed = read_agy_cursor(Some(&cursor)).unwrap();
        assert_eq!(parsed.auth, "agy-login");
        assert_eq!(parsed.model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(
            parsed.mcp,
            Some(McpState::Names(launch_mcp_name_hashes(&names)))
        );
        // Order does not matter, and a later opening adds to the recorded set.
        let again = record_agy_cursor(
            Some(&cursor),
            "agy-login",
            &["extra".into(), "linear".into()],
            None,
        );
        let merged = read_agy_cursor(Some(&again)).unwrap();
        let McpState::Names(hashes) = merged.mcp.clone().unwrap() else {
            panic!("a short list stays a list");
        };
        assert_eq!(hashes.len(), 3);
        assert_eq!(merged.model.as_deref(), Some("gemini-2.5-pro"));
        // Past the list limit one digest stands for the set.
        let many: Vec<String> = (0..300).map(|i| format!("s{i}")).collect();
        let digest = record_agy_cursor(None, "agy-login", &many, None);
        assert!(matches!(
            read_agy_cursor(Some(&digest)).unwrap().mcp,
            Some(McpState::Digest(_))
        ));
        // With a model, and only with a different one.
        assert_eq!(agy_cursor_with_model(&cursor, "gemini-2.5-pro"), None);
        let moved = agy_cursor_with_model(&cursor, "gemini-3").unwrap();
        assert_eq!(
            read_agy_cursor(Some(&moved)).unwrap().model.as_deref(),
            Some("gemini-3")
        );
        // Unreadable cursors read as none.
        assert!(read_agy_cursor(None).is_none());
        assert!(read_agy_cursor(Some("not json")).is_none());
        assert!(read_agy_cursor(Some("{}")).is_none());
        assert!(read_agy_cursor(Some(&"x".repeat(MAX_CURSOR_LENGTH + 1))).is_none());
    }

    #[test]
    fn a_resume_is_refused_exactly_when_the_servers_moved() {
        let names = vec!["a".to_string(), "b".to_string()];
        let cursor = record_agy_cursor(None, "agy-login", &names, None);
        // The same set, or more, resumes.
        assert_eq!(
            diagnose_before_resume(Some(&cursor), "agy-login", &names),
            None
        );
        assert_eq!(
            diagnose_before_resume(
                Some(&cursor),
                "agy-login",
                &["a".into(), "b".into(), "c".into()]
            ),
            None
        );
        // A server the session opened with is gone.
        assert_eq!(
            diagnose_before_resume(Some(&cursor), "agy-login", &["a".into()]),
            Some(AgyReplacement::McpServersChanged("mcp-server-removed"))
        );
        // Another sign-in, or a cursor this build cannot read.
        assert_eq!(
            diagnose_before_resume(Some(&cursor), "gemini-api-key", &names),
            Some(AgyReplacement::BackendChanged("auth-changed"))
        );
        assert_eq!(
            diagnose_before_resume(Some("garbage"), "agy-login", &names),
            Some(AgyReplacement::BackendChanged("unrecognized-cursor"))
        );
        // No cursor: a session that would now get servers is replaced.
        assert_eq!(
            diagnose_before_resume(None, "agy-login", &names),
            Some(AgyReplacement::McpServersChanged("cursorless-with-mcp"))
        );
        assert_eq!(diagnose_before_resume(None, "agy-login", &[]), None);
        // An empty cursor is no cursor.
        assert_eq!(
            diagnose_before_resume(Some(""), "agy-login", &names),
            Some(AgyReplacement::McpServersChanged("cursorless-with-mcp"))
        );
        // A cursor from before servers were recorded.
        let early = serde_json::to_string(&AgyCursor {
            v: 1,
            auth: "agy-login".into(),
            model: None,
            mcp: None,
        })
        .unwrap();
        assert_eq!(
            diagnose_before_resume(Some(&early), "agy-login", &names),
            Some(AgyReplacement::McpServersChanged("pre-mcp-cursor"))
        );
        assert_eq!(diagnose_before_resume(Some(&early), "agy-login", &[]), None);
        // The digest form.
        let many: Vec<String> = (0..300).map(|i| format!("s{i}")).collect();
        let digest = record_agy_cursor(None, "agy-login", &many, None);
        assert_eq!(
            diagnose_before_resume(Some(&digest), "agy-login", &many),
            None
        );
        assert_eq!(
            diagnose_before_resume(Some(&digest), "agy-login", &names),
            Some(AgyReplacement::McpServersChanged("mcp-digest-changed"))
        );
        assert_eq!(agy_auth_route(None), "agy-login");
        assert_eq!(agy_auth_route(Some("gemini-api-key")), "gemini-api-key");
        assert_eq!(agy_auth_route(Some("agent-platform")), "agent-platform");
    }
}
