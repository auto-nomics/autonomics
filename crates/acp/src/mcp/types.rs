//! Domain and wire types for host-managed MCP servers.
//!
//! Autonomics keeps one MCP server list per host, beside the research MCP it
//! serves itself, and hands each ACP session the servers on for its harness
//! and workspace. A server with saved headers, or one Autonomics signs in to
//! itself, reaches the harness only as Autonomics's loopback relay address
//! plus a grant token, so no saved value ever reaches the harness's argv,
//! environment or config files.
//!
//! The shapes follow Orca's `shared/mcp-servers/mcp-servers.ts`,
//! `shared/bot-tools.ts` and `shared/bot-tool-sign-in.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{AcpError, Result};

/// The host's list, as a harness sees it, is keyed by harness preset id.
/// Orca stores `opencode2` as `opencode`.
pub const MCP_CONFIG_AGENT_ALIASES: &[(&str, &str)] =
    &[("opencode2", "opencode"), ("claude-code", "claude")];

/// Stable id of a host-list entry, and what names a shared server on the relay.
pub const MCP_SERVER_ID_MIN_LEN: usize = 8;
pub const MCP_SERVER_ID_MAX_LEN: usize = 64;

/// An agent id as the host names it (`claude`, `codex`…); loose, so a newer
/// client's agents pass.
pub const MCP_SERVER_AGENT_MAX_LEN: usize = 64;

/// Workspace keys a server's `on`/`off` lists may hold.
pub const MCP_WORKSPACE_LIST_MAX: usize = 1000;
pub const MCP_WORKSPACE_KEY_MAX_LEN: usize = 512;

/// `^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$`: Orca's server names are narrower than
/// agents' config keys.
pub fn is_mcp_server_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    match bytes.first() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    bytes.len() <= 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

/// `^[A-Za-z0-9_-]{8,64}$`
pub fn is_mcp_server_id(id: &str) -> bool {
    (MCP_SERVER_ID_MIN_LEN..=MCP_SERVER_ID_MAX_LEN).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `^[a-z0-9][a-z0-9-]{0,63}$`
pub fn is_mcp_agent_id(agent: &str) -> bool {
    let bytes = agent.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MCP_SERVER_AGENT_MAX_LEN
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// A token in an HTTP header name (RFC 7230 `token`).
pub fn is_mcp_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                        | b'-'
                )
        })
}

/// `^[A-Za-z_][A-Za-z0-9_]*$`
pub fn is_mcp_env_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    match bytes.first() {
        Some(first) if first.is_ascii_alphabetic() || *first == b'_' => {}
        _ => return false,
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

const TEXT_MAX: usize = 4096;

fn is_text(value: &str) -> bool {
    value.len() <= TEXT_MAX && !value.contains('\0')
}

/// Where a server is on: a workspace in `on` has it, one in `off` doesn't,
/// and any other (one added later) follows `later`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpWorkspaces {
    pub later: bool,
    #[serde(default)]
    pub on: Vec<String>,
    #[serde(default)]
    pub off: Vec<String>,
}

impl Default for McpWorkspaces {
    /// All workspaces.
    fn default() -> Self {
        Self {
            later: true,
            on: Vec::new(),
            off: Vec::new(),
        }
    }
}

impl McpWorkspaces {
    /// Whether the server is on in the workspace with this key; one named
    /// nowhere follows `later`. `key` is `None` for a session in no workspace.
    pub fn is_on_in(&self, key: Option<&str>) -> bool {
        if let Some(key) = key {
            if self.on.iter().any(|entry| entry == key) {
                return true;
            }
            if self.off.iter().any(|entry| entry == key) {
                return false;
            }
        }
        self.later
    }

    /// Why this choice cannot be stored: a bad key, a too-long list, or a
    /// workspace named both on and off.
    pub fn problem(&self) -> Option<String> {
        if self.on.len() > MCP_WORKSPACE_LIST_MAX || self.off.len() > MCP_WORKSPACE_LIST_MAX {
            return Some("too many workspaces".into());
        }
        for key in self.on.iter().chain(self.off.iter()) {
            if key.is_empty()
                || key.len() > MCP_WORKSPACE_KEY_MAX_LEN
                || key.contains("::")
                || key.starts_with("worktree:")
            {
                return Some(format!("invalid workspace key `{key}`"));
            }
        }
        if !self.on.is_empty() && !self.off.is_empty() {
            let off: std::collections::HashSet<&str> =
                self.off.iter().map(String::as_str).collect();
            if self.on.iter().any(|key| off.contains(key.as_str())) {
                return Some("a workspace is either on or off".into());
            }
        }
        None
    }

    /// `next` applied onto `stored` as the edit it was from `base`: only the
    /// workspaces (and `later`) the editor changed take `next`'s value, so
    /// another client's save since `base` survives (Orca
    /// `mergeMcpServerWorkspaces`).
    pub fn merge(stored: &Self, base: &Self, next: &Self) -> Self {
        let later = if base.later == next.later {
            stored.later
        } else {
            next.later
        };
        let is_on = |choice: &Self, key: &str| {
            choice.on.iter().any(|entry| entry == key)
                || (choice.later && !choice.off.iter().any(|entry| entry == key))
        };
        let mut keys: Vec<String> = stored
            .on
            .iter()
            .chain(&stored.off)
            .chain(&base.on)
            .chain(&base.off)
            .chain(&next.on)
            .chain(&next.off)
            .cloned()
            .collect();
        keys.sort();
        keys.dedup();
        let keep = |key: &str| {
            if is_on(base, key) == is_on(next, key) {
                is_on(stored, key)
            } else {
                is_on(next, key)
            }
        };
        if later {
            Self {
                later,
                on: Vec::new(),
                off: keys.into_iter().filter(|key| !keep(key)).collect(),
            }
        } else {
            Self {
                later,
                on: keys.into_iter().filter(|key| keep(key)).collect(),
                off: Vec::new(),
            }
        }
    }
}

/// One saved header or environment value an editor sends: a new value, or
/// `keep` for the value already saved under that name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpSecretRow {
    pub key: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub keep: Option<bool>,
}

/// A server as an editor or a paste submits it (Orca `BotToolInput`). An HTTP
/// server's headers and a command server's environment never travel in the
/// clear further than this call: they are sealed in the credential vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpServerInput {
    /// A Streamable HTTP server.
    Http {
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<McpSecretRow>,
    },
    /// A server Autonomics starts with a command.
    Command {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<McpSecretRow>,
    },
}

impl McpServerInput {
    pub fn name(&self) -> &str {
        match self {
            Self::Http { name, .. } | Self::Command { name, .. } => name,
        }
    }
}

/// A host-list server as its definition is stored (Orca `BotToolServer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(untagged)]
pub enum HostServerDef {
    /// A Streamable HTTP server. `credential` names its sealed headers — or
    /// Autonomics's own sign-in to it — in the vault; `headers` is only ever
    /// set in transit, before the values are sealed (a stored entry never
    /// launches with them).
    Http {
        name: String,
        url: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential: Option<String>,
    },
    /// A server started with a command, speaking MCP over stdio.
    Command {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
}

impl HostServerDef {
    pub fn name(&self) -> &str {
        match self {
            Self::Http { name, .. } | Self::Command { name, .. } => name,
        }
    }

    pub fn with_name(self, name: String) -> Self {
        match self {
            Self::Http {
                url,
                headers,
                credential,
                ..
            } => Self::Http {
                name,
                url,
                headers,
                credential,
            },
            Self::Command {
                command, args, env, ..
            } => Self::Command {
                name,
                command,
                args,
                env,
            },
        }
    }

    /// The URL, or the command line that starts it (Orca `botToolDetail`).
    pub fn detail(&self) -> String {
        match self {
            Self::Http { url, .. } => url.clone(),
            Self::Command { command, args, .. } => std::iter::once(command.as_str())
                .chain(args.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    pub fn transport(&self) -> McpTransport {
        match self {
            Self::Http { .. } => McpTransport::Http,
            Self::Command { .. } => McpTransport::Stdio,
        }
    }

    pub fn credential_id(&self) -> Option<&str> {
        match self {
            Self::Http { credential, .. } => credential.as_deref(),
            Self::Command { .. } => None,
        }
    }

    /// Whether header values are travelling in the clear: a stored entry like
    /// this never launches (Orca `toolValuesUnmoved`).
    pub fn has_clear_headers(&self) -> bool {
        matches!(self, Self::Http { headers, .. } if !headers.is_empty())
    }
}

fn is_trimmed_no_newlines(value: &str) -> bool {
    value.trim() == value && !value.contains(['\r', '\n'])
}

/// Check a stored definition (Orca `BotToolServerSchema`): a valid name, an
/// HTTP(S) URL without embedded credentials, header and environment names,
/// and values that fit.
pub fn validate_server_def(server: &HostServerDef) -> Result<HostServerDef> {
    let name_problem =
        || AcpError::InvalidConfig(format!("`{}` is not a valid server name", server.name()));
    if !is_mcp_server_name(server.name()) {
        return Err(name_problem());
    }
    match server {
        HostServerDef::Http {
            url,
            headers,
            credential,
            ..
        } => {
            let parsed = url::Url::parse(url).ok().filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().unwrap_or("").is_empty()
            });
            if url.len() > 2048 || parsed.is_none() {
                return Err(AcpError::InvalidConfig(
                    "use an HTTP or HTTPS URL without embedded credentials".to_string(),
                ));
            }
            for (key, value) in headers {
                if !is_mcp_header_name(key) || !is_text(value) || value.contains(['\r', '\n']) {
                    return Err(AcpError::InvalidConfig(format!(
                        "header `{key}` is not valid"
                    )));
                }
            }
            if credential
                .as_deref()
                .is_some_and(|credential| !is_mcp_server_id(credential))
            {
                return Err(AcpError::InvalidConfig(
                    "a credential id has the wrong shape".to_string(),
                ));
            }
        }
        HostServerDef::Command {
            command, args, env, ..
        } => {
            if command.is_empty() || command.len() > 1024 || !is_trimmed_no_newlines(command) {
                return Err(AcpError::InvalidConfig(
                    "enter one executable path".to_string(),
                ));
            }
            if args.len() > 64 || args.iter().any(|arg| !is_text(arg)) {
                return Err(AcpError::InvalidConfig(
                    "an argument is too long or invalid".to_string(),
                ));
            }
            for (key, value) in env {
                if !is_mcp_env_name(key) || !is_text(value) {
                    return Err(AcpError::InvalidConfig(format!(
                        "environment variable `{key}` is not valid"
                    )));
                }
            }
        }
    }
    Ok(server.clone())
}

/// How a server is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpTransport {
    /// Autonomics (or a shared process) starts it with a command over stdio.
    Stdio,
    /// A Streamable HTTP address.
    Http,
}

impl McpTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "command",
            Self::Http => "http",
        }
    }
}

/// Why the last sign-in could not start, kept until the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpSignInProblem {
    /// The app needs a sign-in Autonomics cannot make yet.
    Unsupported,
    /// The app did not answer.
    Unreachable,
}

/// A tool row's sign-in: state only, never a token (Orca `BotToolSignInStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpSignInStatus {
    /// `signed_in`, `signed_out` or `lost`.
    pub state: McpSignInState,
    /// The app gave no refresh token, so it works until its token expires.
    #[serde(default)]
    pub limited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<McpSignInProblem>,
    /// What is saved for it does not open on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpSignInState {
    SignedIn,
    SignedOut,
    /// The app refused the stored sign-in: sign in again.
    Lost,
}

/// Why a sign-in ended without tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpSignInFailure {
    NoTool,
    Unsupported,
    Unavailable,
    Expired,
    Cancelled,
    Denied,
    IssuerMismatch,
    Refused,
    Superseded,
}

impl McpSignInFailure {
    /// The reader's words for a failure (Orca `botToolSignInFailureWords`).
    pub fn message(self) -> &'static str {
        match self {
            Self::Unsupported => "This app isn't supported yet.",
            Self::Unavailable => "Can't reach this app. Check the address, then try again.",
            Self::NoTool => "This list no longer has that server.",
            Self::Denied => "Access wasn't allowed.",
            Self::Expired => "The sign-in expired. Try again.",
            Self::Cancelled | Self::IssuerMismatch | Self::Refused | Self::Superseded => {
                "Couldn't sign in. Try again."
            }
        }
    }
}

/// A sign-in in progress (Orca `BotToolSignInProgress`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpSignInProgress {
    Idle,
    /// The browser is to open at `authorization_url`; `expires_at` is epoch ms.
    Waiting {
        attempt_id: String,
        authorization_url: String,
        #[serde(default)]
        authorization_origin: String,
        expires_at: i64,
    },
    Done,
    Failed {
        code: McpSignInFailure,
    },
}

/// What an address needs, from discovery (Orca `BotToolAuthKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpAuthKind {
    /// It answered MCP without a sign-in and names no authorization server.
    None,
    /// Autonomics signs in to it.
    Oauth,
    /// It needs a sign-in Autonomics cannot make yet (no dynamic registration).
    Unsupported,
    /// No answer to decide on; try again.
    Unavailable,
}

/// One server in the host's list, as a client shows it (Orca `McpServer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpServerView {
    /// Stable across renames.
    pub id: String,
    pub name: String,
    /// The URL, or the command line that starts it.
    pub detail: String,
    /// `http` or `command`.
    pub transport: McpTransport,
    /// An HTTP server that takes no saved headers and no sign-in of Autonomics's.
    pub remote: bool,
    /// Present only on a server Autonomics signs in to itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<McpSignInStatus>,
    /// Its saved key is missing or does not open on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_missing: Option<bool>,
    /// Harnesses it is off for; on for every other.
    pub agents_off: Vec<String>,
    pub workspaces: McpWorkspaces,
    /// A command server Autonomics runs once for every session.
    pub shared_process: bool,
    /// Off for every session, whichever harness or workspace.
    pub enabled: bool,
    /// A shared command server's last start, once it has been asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<SharedProcessState>,
    /// The server's own settings and saved values, for an editor's stale check.
    pub version: String,
}

/// What became of a shared command server's last start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SharedProcessState {
    /// Asked for, and not running now.
    Stopped,
    Running,
    /// Its start failed; retried on the next request after a short pause.
    Failed {
        reason: String,
    },
}

/// A saved value's name, with whether one is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpMaskedSecret {
    pub key: String,
    pub configured: bool,
}

/// One server under `id`, for the editor (Orca `BotToolDetails`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpServerDetails {
    pub id: String,
    /// Send it back to save: a server changed since refuses.
    pub version: String,
    pub name: String,
    pub transport: McpTransport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Saved header or environment names; values never leave the vault.
    pub secrets: Vec<McpMaskedSecret>,
    /// For an editor that keeps a saved sign-in: its credential id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
}

/// Why no server from Autonomics reaches a harness's sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpAgentProblem {
    /// `blocked`: the harness's own (organization) settings refuse them;
    /// `terminal_off`: only its terminal sessions cannot take them.
    pub kind: String,
    pub detail: String,
}

/// What listing the host's servers answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpHostList {
    pub servers: Vec<McpServerView>,
    /// Per agent, whether the user let Autonomics keep its servers in that
    /// agent's own MCP file.
    pub agent_files: BTreeMap<String, bool>,
    /// By harness; one with no problem is absent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_problems: BTreeMap<String, McpAgentProblem>,
}

/// A server set up in a harness's own config or a repo's files, merged across
/// harnesses by URL or command (Orca `DiscoveredMcpServer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DiscoveredMcpServer {
    /// Opaque; names this entry to a later import.
    pub key: String,
    pub name: String,
    pub detail: String,
    pub transport: McpTransport,
    pub agents: Vec<String>,
    /// The absolute config paths it came from.
    pub files: Vec<String>,
    /// Empty for a user-level server; for a local-scope one, the repos or
    /// folders it is limited to.
    pub project_names: Vec<String>,
    /// False for a repo's own files (shared with the team): listed, never moved.
    pub movable: bool,
}

/// What a bridge's stdio is connected to (Orca `McpServerConnection`). It
/// carries tokens and secret env, so it is never logged or persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerConnection {
    /// Off for that agent, workspace or caller.
    Off,
    /// An HTTP address with the headers to send: Autonomics's relay and its
    /// grant token when Autonomics holds the sign-in or saved values.
    Url {
        url: String,
        headers: BTreeMap<String, String>,
    },
    Command {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

/// What an independent probe of a server found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct McpProbeReport {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default)]
    pub tool_count: Option<u64>,
    /// The first few tool names, for a settings page.
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How a server stands for one session (Orca `AgentSessionMcpServerStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpServerStatus {
    /// The session has not started; the row is what its next launch gets.
    NotStarted,
    /// The harness is running and reports nothing about it.
    Unreported,
    Connected,
    Failed,
    /// Autonomics's sign-in to it is missing or was refused.
    NeedsAuth,
    Disabled,
}

/// One row of a session's server list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SessionMcpServerRow {
    pub name: String,
    pub status: McpServerStatus,
    /// `autonomics` for one Autonomics delivered, else the file it comes from
    /// (`user`, `project`, `local`); `None` for the built-in research server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub can_sign_in: bool,
    #[serde(default)]
    pub can_reconnect: bool,
    #[serde(default)]
    pub can_toggle: bool,
    /// Autonomics removed or changed the server since the session launched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<McpDriftKind>,
    /// The host-list entry behind an Autonomics-delivered row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub signs_in: bool,
}

/// What Autonomics did to a server a running session launched with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpDriftKind {
    Changed,
    Removed,
}

/// A session's MCP servers, whether or not the harness can list its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SessionMcpView {
    pub session_id: String,
    /// The harness process is up.
    pub running: bool,
    pub servers: Vec<SessionMcpServerRow>,
    /// By server name: what changed since the launch.
    pub changes: BTreeMap<String, McpDriftKind>,
    /// Why this harness takes none of the servers passed to a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignores_session_mcp: Option<String>,
    /// Its next prompt restarts the harness to pick the changes up.
    pub restart_recommended: bool,
}

/// Typed refusals the GUI and the CLI act on (Orca
/// `MCP_SERVER_TYPED_FAILURE_CODES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpErrorCode {
    /// The server is no longer on this host.
    ServerGone,
    /// This host already has a server by that name.
    ServerNameTaken,
    /// Autonomics does not sign in to this server.
    ServerNoSignIn,
    /// The server changed since the editor opened.
    ServerStale,
    /// Only a server Autonomics starts with a command can share a process.
    ServerNotCommand,
    /// A plugin's server goes only with its plugin.
    ServerFromPlugin,
    /// The caller's session is not one the server is on for.
    ServerNotForCaller,
    /// Host MCP servers are off for this agent.
    ServersOff,
    /// The list is not ready yet.
    ServersNotYet,
}

impl McpErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ServerGone => "mcp_server_gone",
            Self::ServerNameTaken => "mcp_server_name_taken",
            Self::ServerNoSignIn => "mcp_server_no_sign_in",
            Self::ServerStale => "mcp_server_stale",
            Self::ServerNotCommand => "mcp_server_not_command",
            Self::ServerFromPlugin => "mcp_server_from_plugin",
            Self::ServerNotForCaller => "mcp_server_not_for_caller",
            Self::ServersOff => "mcp_servers_off",
            Self::ServersNotYet => "mcp_servers_not_yet",
        }
    }
}

/// Build the typed error for a refusal.
pub fn mcp_error(code: McpErrorCode, message: impl Into<String>) -> crate::error::AcpError {
    crate::error::AcpError::Mcp {
        code,
        message: message.into(),
    }
}

/// An ACP `McpServer` as `session/new` takes it on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpServerSpec {
    /// A stdio server: `{ name, command, args, env: [{name, value}] }`.
    Stdio {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<McpEnvPair>,
    },
    /// An HTTP or SSE server: `{ type, name, url, headers: [{name, value}] }`.
    Url {
        #[serde(rename = "type")]
        transport: String,
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<McpEnvPair>,
    },
}

impl McpServerSpec {
    pub fn name(&self) -> &str {
        match self {
            Self::Stdio { name, .. } | Self::Url { name, .. } => name,
        }
    }

    /// Whether the harness starts this server with a command.
    pub fn is_stdio(&self) -> bool {
        matches!(self, Self::Stdio { .. })
    }
}

/// One `name`/`value` pair as ACP spells environment and headers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpEnvPair {
    pub name: String,
    pub value: String,
}

/// The harnesses whose terminal CLI reads only its own MCP file, so
/// Autonomics keeps its servers there once the user allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum McpFileAgent {
    Grok,
    Cursor,
    Droid,
    Antigravity,
}

pub const MCP_FILE_AGENTS: [McpFileAgent; 4] = [
    McpFileAgent::Grok,
    McpFileAgent::Cursor,
    McpFileAgent::Droid,
    McpFileAgent::Antigravity,
];

impl McpFileAgent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grok => "grok",
            Self::Cursor => "cursor",
            Self::Droid => "droid",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "grok" => Some(Self::Grok),
            "cursor" => Some(Self::Cursor),
            "droid" => Some(Self::Droid),
            "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_orca() {
        assert!(is_mcp_server_name("linear"));
        assert!(is_mcp_server_name("My-Server_2"));
        assert!(!is_mcp_server_name("-lead"));
        assert!(!is_mcp_server_name("has.dot"));
        assert!(!is_mcp_server_name(""));
        assert!(is_mcp_server_name(&"a".repeat(64)));
        assert!(!is_mcp_server_name(&"a".repeat(65)));

        assert!(is_mcp_server_id("abcd-_12"));
        assert!(!is_mcp_server_id("short"));
        assert!(is_mcp_agent_id("qwen-code"));
        assert!(!is_mcp_agent_id("Qwen"));
        assert!(is_mcp_header_name("x-api-key"));
        assert!(!is_mcp_header_name("a b"));
        assert!(is_mcp_env_name("API_KEY"));
        assert!(!is_mcp_env_name("1KEY"));
        assert!(is_text("ok"));
        assert!(!is_text(&"x".repeat(TEXT_MAX + 1)));
    }

    #[test]
    fn workspace_choice_follows_later() {
        let all = McpWorkspaces::default();
        assert!(all.is_on_in(Some("repo")));
        assert!(all.is_on_in(None));
        let off_one = McpWorkspaces {
            later: true,
            on: vec![],
            off: vec!["folder:a".into()],
        };
        assert!(!off_one.is_on_in(Some("folder:a")));
        assert!(off_one.is_on_in(Some("repo")));
        // A session in no workspace follows `later`, whatever the lists say.
        assert!(off_one.is_on_in(None));
        let on_one = McpWorkspaces {
            later: false,
            on: vec!["repo".into()],
            off: vec![],
        };
        assert!(on_one.is_on_in(Some("repo")));
        assert!(!on_one.is_on_in(Some("other")));
        assert!(!on_one.is_on_in(None));
        assert!(on_one.problem().is_none());
        let both = McpWorkspaces {
            later: false,
            on: vec!["x".into()],
            off: vec!["x".into()],
        };
        assert!(both.problem().is_some());
    }

    #[test]
    fn merging_a_workspace_edit_keeps_another_clients_save() {
        let stored = McpWorkspaces {
            later: true,
            on: vec![],
            off: vec!["a".into(), "b".into()],
        };
        // The editor saw `a` off, and turns `a` on; meanwhile `b` was turned off.
        let base = McpWorkspaces {
            later: true,
            on: vec![],
            off: vec!["a".into()],
        };
        let next = McpWorkspaces::default();
        let merged = McpWorkspaces::merge(&stored, &base, &next);
        assert_eq!(
            merged,
            McpWorkspaces {
                later: true,
                on: vec![],
                off: vec!["b".into()]
            }
        );
    }
}
