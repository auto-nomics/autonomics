//! The host's own MCP server list (Orca `mcp-host-list*.ts`,
//! `tool-oauth/bot-tool-owned-sign-in.ts` and
//! `agent-own-mcp-server-names.ts`).
//!
//! One list per host says which MCP servers a session gets, for which
//! harnesses and workspaces. A server's saved header values and Autonomics's
//! own sign-ins never sit in the list: they are sealed in the vault under a
//! credential id. Every write advances the list's epoch, so a running session
//! can tell whether the servers it launched with are still what the list says.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use sha2::Digest;
use tokio::sync::{Mutex, RwLock};

use crate::error::{AcpError, Result};
use crate::mcp::agent_configs::{
    AgentMcpConfigContext, discover_agent_mcp_servers, read_agent_mcp_servers,
};
use crate::mcp::credentials::{
    CredentialVault, HeadersCredential, OAuthChange, OAuthRecord, VaultSnapshot,
};
use crate::mcp::file_entry::FileInstance;
use crate::mcp::file_sync::{FileLedger, SyncDeps, sync_agent_files};
use crate::mcp::oauth::{
    AuthNeed, OAuthHttp, OAuthSignIn, discover_auth, sign_in_status, unreadable_sign_in_status,
};
use crate::mcp::relay::{CredentialAnswer, CredentialSource, Relay, RelayTarget, probe_direct};
use crate::mcp::shared_process::launch_fingerprint;
use crate::mcp::types::{
    DiscoveredMcpServer, HostServerDef, MCP_FILE_AGENTS, McpErrorCode, McpFileAgent,
    McpMaskedSecret, McpProbeReport, McpSecretRow, McpServerDetails, McpServerInput, McpServerView,
    McpSignInProgress, McpSignInState, McpTransport, McpWorkspaces, is_mcp_agent_id,
    is_mcp_env_name, is_mcp_header_name, is_mcp_server_name, mcp_error, validate_server_def,
};
use crate::storage::{AcpStorage, HostMcpRecord};

/// How an address is sorted when it is added: what it needs of Autonomics.
type AuthProbe = Arc<
    dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = AuthNeed> + Send>>
        + Send
        + Sync,
>;

/// The counter every write to the list advances.
pub const EPOCH_KEY: &str = "mcp_epoch";

/// What a launch gets from the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchServer {
    pub record: HostMcpRecord,
    /// Changes only when this server, its saved values or its sign-in do
    /// (not when a token refreshes), so a running session can tell which of
    /// its servers an edit touched.
    pub digest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchServers {
    pub servers: Vec<LaunchServer>,
    /// The list's epoch read with it; a later one means the list moved since.
    pub epoch: i64,
}

/// The host's MCP server list and everything that hangs off it.
pub struct HostMcp {
    storage: Arc<AcpStorage>,
    vault: Arc<CredentialVault>,
    http: OAuthHttp,
    pub oauth: Arc<OAuthSignIn>,
    relay: RwLock<Option<Arc<Relay>>>,
    state_dir: PathBuf,
    home_dir: PathBuf,
    /// Itself, for the work it spawns.
    me: std::sync::OnceLock<Weak<Self>>,
    /// What an address needs before it can be used; tests answer without the network.
    auth_probe: std::sync::Mutex<Option<AuthProbe>>,
    /// One file sync at a time.
    syncing: Mutex<()>,
}

/// An input with its saved rows resolved.
#[derive(Clone)]
enum Resolved {
    Http {
        name: String,
        url: String,
        headers: BTreeMap<String, String>,
        /// A sign-in the edit keeps (the editor never sees its tokens).
        credential: Option<String>,
    },
    Command(HostServerDef),
}

impl Resolved {
    fn into_def(self) -> HostServerDef {
        match self {
            Self::Http {
                name,
                url,
                headers,
                credential,
            } => HostServerDef::Http {
                name,
                url,
                headers,
                credential,
            },
            Self::Command(def) => def,
        }
    }
}

/// A server as it will be stored, and what the vault must hold for it.
struct Pending {
    record: HostMcpRecord,
    /// Saved header values to seal, by credential id.
    headers: Option<(String, HeadersCredential)>,
    /// A sign-in to open signed out, by credential id.
    sign_in: Option<(String, String)>,
    /// What to seal back if the list cannot be written (an edited server's
    /// previous values, under the id being reused).
    restore: Option<(String, HeadersCredential)>,
    /// The server this one replaces, when it does.
    replaces: Option<HostMcpRecord>,
}

fn digest_hex(value: &Value) -> String {
    sha2::Sha256::digest(value.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn origin_of(url: &str) -> String {
    url::Url::parse(url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|_| url.to_string())
}

fn gone() -> AcpError {
    mcp_error(
        McpErrorCode::ServerGone,
        "This server is no longer on this host.",
    )
}

/// The error of an input's rows, in the reader's words (Orca `botToolInputError`).
fn input_problem(input: &McpServerInput) -> Option<String> {
    let invalid = || Some("Enter a valid server name and URL or executable.".to_string());
    let (remote, url, command, args, rows) = match input {
        McpServerInput::Http { url, headers, .. } => (true, url.as_str(), "", &[][..], headers),
        McpServerInput::Command {
            command, args, env, ..
        } => (false, "", command.as_str(), args.as_slice(), env),
    };
    let text = |value: &str| value.len() <= 4096 && !value.contains('\0');
    if !is_mcp_server_name(input.name()) {
        return invalid();
    }
    if remote {
        // An HTTP(S) URL without embedded credentials.
        let usable = url.len() <= 2048
            && url::Url::parse(url).is_ok_and(|parsed| {
                matches!(parsed.scheme(), "http" | "https")
                    && parsed.username().is_empty()
                    && parsed.password().unwrap_or("").is_empty()
            });
        if !usable {
            return Some("Use an HTTP or HTTPS URL without embedded credentials.".into());
        }
    } else if command.is_empty()
        || command.len() > 1024
        || command.trim() != command
        || command.contains(['\r', '\n'])
        || args.len() > 64
        || !args.iter().all(|arg| text(arg))
    {
        return invalid();
    }
    let names: Vec<String> = rows
        .iter()
        .map(|row| {
            if remote {
                row.key.to_lowercase()
            } else {
                row.key.clone()
            }
        })
        .collect();
    let unique: HashSet<&String> = names.iter().collect();
    if unique.len() != names.len() {
        return Some("Each header or environment name must be unique.".into());
    }
    let name_ok = |key: &str| {
        if remote {
            is_mcp_header_name(key)
        } else {
            is_mcp_env_name(key)
        }
    };
    if rows.iter().any(|row| {
        !name_ok(&row.key)
            || (!row.keep.unwrap_or(false) && row.value.as_deref().unwrap_or("").is_empty())
            || row
                .value
                .as_deref()
                .is_some_and(|value| !text(value) || (remote && value.contains(['\r', '\n'])))
    }) {
        return Some("Enter a valid name and value for every row, or remove the row.".into());
    }
    None
}

impl HostMcp {
    pub fn new(
        storage: Arc<AcpStorage>,
        vault: Arc<CredentialVault>,
        state_dir: PathBuf,
        home_dir: PathBuf,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            storage,
            vault,
            http: OAuthHttp::new(),
            oauth: Arc::new(OAuthSignIn::default()),
            relay: RwLock::new(None),
            state_dir,
            home_dir,
            me: std::sync::OnceLock::from(me.clone()),
            auth_probe: std::sync::Mutex::new(None),
            syncing: Mutex::new(()),
        })
    }

    /// The relay that serves this list's servers, once it exists.
    pub async fn attach_relay(&self, relay: Arc<Relay>) {
        *self.relay.write().await = Some(relay);
    }

    pub async fn relay(&self) -> Option<Arc<Relay>> {
        self.relay.read().await.clone()
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn vault(&self) -> &Arc<CredentialVault> {
        &self.vault
    }

    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    /// The Autonomics instance the list's file entries belong to: its state
    /// folder and its CLI launcher, when the binary can be found.
    pub fn instance(&self) -> FileInstance {
        FileInstance {
            state_dir: self.state_dir.clone(),
            launcher: std::env::current_exe()
                .ok()
                .filter(|launcher| launcher.is_file()),
        }
    }

    // ── Reading ───────────────────────────────────────────────────────

    pub async fn records(&self) -> Result<Vec<HostMcpRecord>> {
        self.storage.list_mcp_servers().await
    }

    pub async fn record(&self, id: &str) -> Result<HostMcpRecord> {
        self.storage
            .list_mcp_servers()
            .await?
            .into_iter()
            .find(|record| record.id == id)
            .ok_or_else(gone)
    }

    pub async fn epoch(&self) -> i64 {
        self.storage.read_counter(EPOCH_KEY).await.unwrap_or(0)
    }

    /// The server's own settings and saved values, never its switches: what
    /// an editor sends back to save, and what tells whether it is stale.
    pub fn server_version(&self, snapshot: &VaultSnapshot, record: &HostMcpRecord) -> String {
        let credential = record
            .credential_id
            .clone()
            .filter(|_| record.transport == McpTransport::Http);
        let mut print = json!([record.id, record.definition()]);
        if let Some(credential) = &credential {
            // A sign-in's digest names its grant, never a token refresh; a
            // saved header's changes on any edit.
            print = json!([
                print,
                snapshot.fingerprints(&BTreeSet::from([credential.clone()]))
            ]);
        }
        if record.shared_process {
            print = json!([print, "shared"]);
        }
        digest_hex(&print)
    }

    /// One server as a client shows it.
    pub async fn view(&self, snapshot: &VaultSnapshot, record: &HostMcpRecord) -> McpServerView {
        let credential = record
            .credential_id
            .clone()
            .filter(|_| record.transport == McpTransport::Http);
        let mut sign_in = credential
            .as_ref()
            .and_then(|credential| snapshot.oauth(credential))
            .as_ref()
            .and_then(|entry| sign_in_status(Some(entry)));
        // What is saved for it doesn't open on this computer.
        if sign_in.is_none()
            && let Some(credential) = &credential
            && snapshot.is_unreadable(credential)
        {
            sign_in = Some(unreadable_sign_in_status());
        }
        let has_headers = credential
            .as_ref()
            .is_some_and(|credential| snapshot.credential(credential).is_some());
        // Its saved key is missing or doesn't open here, and its server
        // offers no sign-in.
        let key_missing = credential.is_some() && sign_in.is_none() && !has_headers;
        let process = match self.relay().await {
            Some(relay) if record.shared_process => relay.processes.state_of(&record.id).await,
            _ => None,
        };
        McpServerView {
            id: record.id.clone(),
            name: record.name.clone(),
            detail: record.definition().detail(),
            transport: record.transport,
            // An HTTP server that takes no saved headers and no sign-in of Autonomics's.
            remote: record.transport == McpTransport::Http && credential.is_none(),
            sign_in,
            key_missing: key_missing.then_some(true),
            agents_off: record.agents_off.clone(),
            workspaces: record.workspaces.clone(),
            shared_process: record.shared_process,
            enabled: record.enabled,
            process,
            version: self.server_version(snapshot, record),
        }
    }

    /// Every server, and per harness whether the user let Autonomics keep its
    /// servers in that harness's own MCP file.
    pub async fn list(&self) -> Result<crate::mcp::types::McpHostList> {
        let records = self.records().await?;
        let snapshot = self.vault.snapshot()?;
        let mut servers = Vec::with_capacity(records.len());
        for record in &records {
            servers.push(self.view(&snapshot, record).await);
        }
        let mut agent_files = BTreeMap::new();
        for agent in MCP_FILE_AGENTS {
            agent_files.insert(agent.as_str().to_string(), false);
        }
        agent_files.extend(self.storage.file_sync_consent().await?);
        Ok(crate::mcp::types::McpHostList {
            servers,
            agent_files,
            agent_problems: BTreeMap::new(),
        })
    }

    /// One server for the editor: saved values masked.
    pub async fn details(&self, id: &str) -> Result<McpServerDetails> {
        let record = self.record(id).await?;
        let snapshot = self.vault.snapshot()?;
        let credential = record
            .credential_id
            .clone()
            .filter(|_| record.transport == McpTransport::Http);
        // For a sign-in only its id is shown: there are no values to edit.
        let is_sign_in = credential
            .as_ref()
            .is_some_and(|credential| snapshot.oauth(credential).is_some());
        let secrets = match (&credential, is_sign_in) {
            (Some(credential), false) => snapshot
                .header_names(credential)
                .into_iter()
                .map(|key| McpMaskedSecret {
                    key,
                    configured: true,
                })
                .collect(),
            (None, _) => record
                .env
                .keys()
                .map(|key| McpMaskedSecret {
                    key: key.clone(),
                    configured: true,
                })
                .collect(),
            (_, true) => Vec::new(),
        };
        Ok(McpServerDetails {
            id: record.id.clone(),
            version: self.server_version(&snapshot, &record),
            name: record.name.clone(),
            transport: record.transport,
            url: record.url.clone(),
            command: record.command.clone(),
            args: record.args.clone(),
            secrets,
            credential_id: credential.filter(|_| is_sign_in),
        })
    }

    // ── Resolving what an editor sends ────────────────────────────────

    /// An input with its rows resolved against what was saved before: a row
    /// marked to keep takes the saved value, and only while the destination
    /// (the server's origin, or its command) is unchanged.
    fn resolve_input(
        &self,
        input: &McpServerInput,
        previous: Option<&HostServerDef>,
    ) -> Result<Resolved> {
        if let Some(problem) = input_problem(input) {
            return Err(AcpError::InvalidConfig(problem));
        }
        let same_destination = |input: &McpServerInput| -> bool {
            match (previous, input) {
                (
                    Some(HostServerDef::Http { url: before, .. }),
                    McpServerInput::Http { url, .. },
                ) => origin_of(before) == origin_of(url),
                (
                    Some(HostServerDef::Command {
                        command: before, ..
                    }),
                    McpServerInput::Command { command, .. },
                ) => before == command,
                _ => false,
            }
        };
        let saved = |key: &str, remote: bool| -> Option<String> {
            match previous {
                Some(HostServerDef::Http { headers, .. }) if remote => headers.get(key).cloned(),
                Some(HostServerDef::Command { env, .. }) if !remote => env.get(key).cloned(),
                _ => None,
            }
        };
        let resolve = |rows: &[McpSecretRow], remote: bool| -> Result<BTreeMap<String, String>> {
            let mut out = BTreeMap::new();
            for row in rows {
                let value = if row.keep.unwrap_or(false) {
                    if !same_destination(input) {
                        return Err(AcpError::InvalidConfig(
                            "The server's address changed, so a saved value cannot be kept; enter it again.".into(),
                        ));
                    }
                    saved(&row.key, remote).ok_or_else(|| {
                        AcpError::InvalidConfig(
                            "A value marked to keep is no longer saved; enter it again.".into(),
                        )
                    })?
                } else {
                    row.value.clone().unwrap_or_default()
                };
                if value.is_empty() {
                    return Err(AcpError::InvalidConfig(
                        "Enter a value, or remove the row.".into(),
                    ));
                }
                out.insert(row.key.clone(), value);
            }
            Ok(out)
        };
        match input {
            McpServerInput::Http { name, url, headers } => {
                // The editor never sees a sign-in: with no headers it stays,
                // and a new address starts a new one.
                let credential = if headers.is_empty() {
                    previous.and_then(|previous| match previous {
                        HostServerDef::Http { credential, .. } => credential.clone(),
                        _ => None,
                    })
                } else {
                    None
                };
                Ok(Resolved::Http {
                    name: name.clone(),
                    url: url.clone(),
                    headers: resolve(headers, true)?,
                    credential,
                })
            }
            McpServerInput::Command {
                name,
                command,
                args,
                env,
            } => {
                let def = validate_server_def(&HostServerDef::Command {
                    name: name.clone(),
                    command: command.clone(),
                    args: args.clone(),
                    env: resolve(env, false)?,
                })
                .map_err(|err| AcpError::InvalidConfig(err.to_string()))?;
                Ok(Resolved::Command(def))
            }
        }
    }

    /// A stored server with its saved headers put back, for an edit to start from.
    fn with_saved_headers(&self, server: &HostServerDef) -> HostServerDef {
        let HostServerDef::Http {
            name,
            url,
            credential: Some(credential),
            ..
        } = server
        else {
            return server.clone();
        };
        // Its tokens are Autonomics's own sign-in; a generic edit keeps the id
        // and changes no values.
        if self.vault.oauth(credential).is_some() {
            return server.clone();
        }
        match self.vault.credential(credential) {
            Some(saved) => HostServerDef::Http {
                name: name.clone(),
                url: saved.url,
                headers: saved.headers,
                credential: None,
            },
            None => HostServerDef::Http {
                name: name.clone(),
                url: url.clone(),
                headers: BTreeMap::new(),
                credential: None,
            },
        }
    }

    /// A new address is sorted by what it answers: one that needs a sign-in
    /// gets a credential id Autonomics signs in under. One with saved values,
    /// or that answers without a sign-in, is added as given.
    async fn classify_added(&self, server: HostServerDef) -> Result<(HostServerDef, bool)> {
        let HostServerDef::Http {
            name,
            url,
            headers,
            credential: None,
        } = &server
        else {
            return Ok((server, false));
        };
        if !headers.is_empty() {
            return Ok((server, false));
        }
        let url = url.clone();
        match self.discover(&url).await {
            AuthNeed::None => Ok((server, false)),
            AuthNeed::Oauth(_) => Ok((
                HostServerDef::Http {
                    name: name.clone(),
                    url,
                    headers: BTreeMap::new(),
                    credential: Some(crate::mcp::credentials::new_credential_id()?),
                },
                true,
            )),
            AuthNeed::Unsupported => Err(AcpError::InvalidConfig(
                "This app isn't supported yet.".into(),
            )),
            AuthNeed::Unavailable => Err(AcpError::InvalidConfig(
                "Can't reach this app. Check the address, then try again.".into(),
            )),
        }
    }
}

impl Pending {
    /// What writing `server` under `name` puts in the list and in the vault.
    /// `replaces`: the server an edit replaces, whose switches are kept and
    /// whose credential id a header server keeps through a rename.
    fn new(
        vault: &CredentialVault,
        id: &str,
        name: String,
        server: HostServerDef,
        sign_in: bool,
        replaces: Option<&HostMcpRecord>,
        workspaces: Option<McpWorkspaces>,
        agents_off: Vec<String>,
    ) -> Result<Self> {
        let now = chrono::Utc::now().timestamp_millis();
        let agents_off = match replaces {
            Some(previous) => previous.agents_off.clone(),
            None => {
                let mut seen = HashSet::new();
                agents_off
                    .into_iter()
                    .filter(|agent| seen.insert(agent.clone()))
                    .collect()
            }
        };
        let workspaces = match (replaces, workspaces) {
            (Some(previous), _) => previous.workspaces.clone(),
            (None, Some(given)) => given,
            (None, None) => McpWorkspaces::default(),
        };
        let enabled = replaces.map(|previous| previous.enabled).unwrap_or(true);
        let created_at = replaces.map(|previous| previous.created_at).unwrap_or(now);
        let record =
            |transport, command, args, env, url, credential_id, shared_process| HostMcpRecord {
                id: id.to_string(),
                name: name.clone(),
                transport,
                command,
                args,
                env,
                url,
                credential_id,
                shared_process,
                enabled,
                agents_off: agents_off.clone(),
                workspaces: workspaces.clone(),
                created_at,
                updated_at: now,
            };
        Ok(match server {
            HostServerDef::Http {
                url,
                headers,
                credential,
                ..
            } => {
                // Saved header values are sealed; a header server edited
                // in place keeps its credential id (never a sign-in's).
                let (credential_id, sealed, restore) = if headers.is_empty() {
                    (credential, None, None)
                } else {
                    let id = match replaces.and_then(|previous| previous.credential_id.clone()) {
                        Some(id) if vault.oauth(&id).is_none() => id,
                        _ => crate::mcp::credentials::new_credential_id()?,
                    };
                    let restore = vault.credential(&id).map(|saved| (id.clone(), saved));
                    (
                        Some(id.clone()),
                        Some((
                            id,
                            HeadersCredential {
                                url: url.clone(),
                                headers,
                            },
                        )),
                        restore,
                    )
                };
                let to_open = sign_in
                    .then(|| {
                        credential_id
                            .clone()
                            .map(|credential| (credential, url.clone()))
                    })
                    .flatten();
                Self {
                    record: record(
                        McpTransport::Http,
                        None,
                        Vec::new(),
                        BTreeMap::new(),
                        Some(url),
                        credential_id,
                        false,
                    ),
                    headers: sealed,
                    sign_in: to_open,
                    restore,
                    replaces: replaces.cloned(),
                }
            }
            HostServerDef::Command {
                command, args, env, ..
            } => Self {
                record: record(
                    McpTransport::Stdio,
                    Some(command),
                    args,
                    env,
                    None,
                    None,
                    replaces
                        .map(|previous| previous.shared_process)
                        .unwrap_or(false),
                ),
                headers: None,
                sign_in: None,
                restore: None,
                replaces: replaces.cloned(),
            },
        })
    }
}

impl HostMcp {
    /// Adds each of `given` in one write, as a server Autonomics signs in to
    /// when its address asks for a sign-in. A name from a paste that is taken
    /// gets a free one (`linear-2`); a name the user gave is refused before
    /// any network probe.
    pub async fn add(
        &self,
        given: &[McpServerInput],
        name_given: bool,
        workspaces: Option<McpWorkspaces>,
        agents_off: Vec<String>,
    ) -> Result<Vec<McpServerView>> {
        if given.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(workspaces) = &workspaces
            && let Some(problem) = workspaces.problem()
        {
            return Err(AcpError::InvalidConfig(problem));
        }
        let records = self.records().await?;
        // Names free for a paste to take: what the list has, and what this
        // write added before it.
        let mut taken: HashSet<String> = records.iter().map(|record| record.name.clone()).collect();
        if name_given {
            // A name the user gave is refused before any network probe: one
            // the list has, or one given twice in the same batch.
            let mut batch = HashSet::new();
            for input in given {
                let name = input.name();
                if taken.contains(name) || !batch.insert(name.to_string()) {
                    return Err(mcp_error(
                        McpErrorCode::ServerNameTaken,
                        format!("This host already has a server named {name}."),
                    ));
                }
            }
        }
        let mut sorted = Vec::new();
        for input in given {
            let resolved = self.resolve_input(input, None)?;
            match self.classify_added(resolved.into_def()).await {
                Ok(sorted_one) => sorted.push(sorted_one),
                Err(error) if given.len() == 1 => return Err(error),
                Err(error) => {
                    return Err(AcpError::InvalidConfig(format!(
                        "{}: {}",
                        input.name(),
                        match &error {
                            AcpError::InvalidConfig(message) => message.clone(),
                            other => other.to_string(),
                        }
                    )));
                }
            }
        }
        let mut pending = Vec::new();
        for (server, sign_in) in sorted {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let name = crate::mcp::agent_configs::free_server_name(server.name(), &taken);
            taken.insert(name.clone());
            pending.push(Pending::new(
                &self.vault,
                &id,
                name,
                server,
                sign_in,
                None,
                workspaces.clone(),
                agents_off.clone(),
            )?);
        }
        self.write(&pending).await?;
        self.views_of(
            pending
                .iter()
                .map(|pending| pending.record.id.clone())
                .collect(),
        )
        .await
    }

    /// The editor's save; `version` is the one `details` gave, so an edit to
    /// this server since refuses. It covers only the server's own settings: a
    /// switch flipped meanwhile doesn't.
    pub async fn update(
        &self,
        id: &str,
        version: &str,
        input: &McpServerInput,
    ) -> Result<McpServerView> {
        let before = self.record(id).await?;
        let snapshot = self.vault.snapshot()?;
        if self.server_version(&snapshot, &before) != version {
            return Err(mcp_error(
                McpErrorCode::ServerStale,
                "This server changed since the editor opened. Reopen it before saving.",
            ));
        }
        let records = self.records().await?;
        if records
            .iter()
            .any(|record| record.id != id && record.name == input.name())
        {
            return Err(mcp_error(
                McpErrorCode::ServerNameTaken,
                format!("This host already has a server named {}.", input.name()),
            ));
        }
        let saved_before = self.with_saved_headers(&before.definition());
        let resolved = self.resolve_input(input, Some(&saved_before))?;
        let no_headers = matches!(
            &resolved,
            Resolved::Http { headers, .. } if headers.is_empty()
        );
        let url_changed = matches!(
            (&resolved, before.url.as_deref()),
            (Resolved::Http { url, .. }, Some(before_url)) if url != before_url
        );
        let cleared_headers = no_headers
            && matches!(
                &saved_before,
                HostServerDef::Http { headers, .. } if !headers.is_empty()
            );
        // Re-classify on URL change (even from OAuth) or when all headers
        // are removed on the same URL.
        let reclassify = no_headers && (url_changed || cleared_headers);
        let kept_sign_in = matches!(
            &resolved,
            Resolved::Http {
                credential: Some(_),
                ..
            }
        );
        let candidate = match &resolved {
            Resolved::Http {
                name, url, headers, ..
            } if reclassify && kept_sign_in => Resolved::Http {
                name: name.clone(),
                url: url.clone(),
                headers: headers.clone(),
                credential: None,
            },
            _ => resolved.clone(),
        };
        let (server, sign_in) = if reclassify {
            self.classify_added(candidate.into_def()).await?
        } else {
            (resolved.into_def(), false)
        };
        let pending = Pending::new(
            &self.vault,
            id,
            input.name().to_string(),
            server,
            sign_in,
            Some(&before),
            None,
            Vec::new(),
        )?;
        self.write(&[pending]).await?;
        self.views_of(vec![id.to_string()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(gone)
    }

    /// Removes a server: its sign-in's tokens are revoked with it, and no
    /// token reaches it any more.
    pub async fn remove(&self, id: &str) -> Result<()> {
        let before = self.record(id).await?;
        self.storage.delete_mcp_server(id).await?;
        if let Some(credential) = &before.credential_id {
            self.drop_credentials(&BTreeSet::from([credential.clone()]))
                .await?;
        }
        self.after_change().await;
        Ok(())
    }

    /// Whether `agent` gets this server.
    pub async fn set_agent_enabled(
        &self,
        id: &str,
        agent: &str,
        enabled: bool,
    ) -> Result<McpServerView> {
        if !is_mcp_agent_id(agent) {
            return Err(AcpError::InvalidConfig(format!(
                "`{agent}` is not a harness id"
            )));
        }
        self.change_extras(id, |record| {
            // Already as asked: nothing to write.
            if record.agents_off.iter().any(|off| off == agent) != enabled {
                return Ok(false);
            }
            let off: Vec<String> = record
                .agents_off
                .iter()
                .filter(|other| other.as_str() != agent)
                .cloned()
                .collect();
            record.agents_off = if enabled {
                off
            } else {
                let mut off = off;
                off.push(agent.to_string());
                off
            };
            Ok(true)
        })
        .await
    }

    /// With `base` (the choice the editor showed), only what the editor
    /// changed is written, so a save from another client since then survives.
    pub async fn set_workspaces(
        &self,
        id: &str,
        workspaces: McpWorkspaces,
        base: Option<McpWorkspaces>,
    ) -> Result<McpServerView> {
        if let Some(problem) = workspaces.problem() {
            return Err(AcpError::InvalidConfig(problem));
        }
        self.change_extras(id, |record| {
            let next = match base {
                Some(base) => McpWorkspaces::merge(&record.workspaces.clone(), &base, &workspaces),
                None => workspaces.clone(),
            };
            if next == record.workspaces {
                return Ok(false);
            }
            record.workspaces = next;
            Ok(true)
        })
        .await
    }

    /// Sharing one process is only for a server Autonomics starts with a command.
    pub async fn set_shared_process(&self, id: &str, enabled: bool) -> Result<McpServerView> {
        self.change_extras(id, |record| {
            if record.transport != McpTransport::Stdio {
                return Err(mcp_error(
                    McpErrorCode::ServerNotCommand,
                    "Only a server Autonomics starts with a command can share one process.",
                ));
            }
            if record.shared_process == enabled {
                return Ok(false);
            }
            record.shared_process = enabled;
            Ok(true)
        })
        .await
    }

    /// Off for every session, whichever harness or workspace.
    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<McpServerView> {
        self.change_extras(id, |record| {
            if record.enabled == enabled {
                return Ok(false);
            }
            record.enabled = enabled;
            Ok(true)
        })
        .await
    }

    /// Change one server's switches, and tell the relay and the running
    /// sessions the list moved.
    async fn change_extras(
        &self,
        id: &str,
        change: impl FnOnce(&mut HostMcpRecord) -> Result<bool>,
    ) -> Result<McpServerView> {
        let mut record = self.record(id).await?;
        if change(&mut record)? {
            record.updated_at = chrono::Utc::now().timestamp_millis();
            self.storage.update_mcp_server(&record).await?;
            self.after_change().await;
        }
        let snapshot = self.vault.snapshot()?;
        Ok(self.view(&snapshot, &record).await)
    }

    /// The servers a paste names, added under free names unless the client
    /// named the single one.
    pub async fn import_paste(&self, text: &str, name: Option<&str>) -> Result<Vec<McpServerView>> {
        let servers = crate::mcp::paste::mcp_servers_of_paste(text, name)
            .map_err(|error| AcpError::InvalidConfig(error.to_string()))?;
        self.add(&servers, name.is_some(), None, Vec::new()).await
    }

    /// Write `pending` to the list and the vault. Sealed first: without a list
    /// entry nothing reaches a credential.
    async fn write(&self, pending: &[Pending]) -> Result<()> {
        let sealed: BTreeMap<String, HeadersCredential> = pending
            .iter()
            .filter_map(|pending| pending.headers.clone())
            .collect();
        if !sealed.is_empty() {
            self.vault.change(&sealed, &BTreeSet::new())?;
        }
        let mut opened = Vec::new();
        for (credential, url) in pending.iter().filter_map(|pending| pending.sign_in.clone()) {
            self.oauth.create_sign_in(&self.vault, &credential, &url)?;
            opened.push(credential);
        }
        let mut written = Vec::new();
        let outcome: Result<()> = async {
            for pending in pending {
                if pending.replaces.is_some() {
                    self.storage.update_mcp_server(&pending.record).await?;
                } else {
                    self.storage.insert_mcp_server(&pending.record).await?;
                }
                written.push(pending.record.id.clone());
            }
            Ok(())
        }
        .await;
        if let Err(error) = outcome {
            // Take the list back to what it was, then forget or restore what
            // was sealed.
            for id in &written {
                let _ = self.storage.delete_mcp_server(id).await;
            }
            let mut fresh: BTreeSet<String> = sealed.keys().cloned().collect();
            fresh.extend(opened);
            let _ = self.vault.change(&BTreeMap::new(), &fresh);
            let restore: BTreeMap<String, HeadersCredential> = pending
                .iter()
                .filter_map(|pending| pending.restore.clone())
                .collect();
            if !restore.is_empty() {
                let _ = self.vault.change(&restore, &BTreeSet::new());
            }
            if !written.is_empty() {
                self.after_change().await;
            }
            return Err(error);
        }
        // A credential the edit no longer uses goes: an edited server's old
        // sign-in or saved values.
        let replaced: BTreeSet<String> = pending
            .iter()
            .filter_map(|pending| {
                let previous = pending.replaces.as_ref()?;
                let old = previous.credential_id.as_ref()?;
                (pending.record.credential_id.as_ref() != Some(old)).then(|| old.clone())
            })
            .collect();
        if !replaced.is_empty() {
            self.drop_credentials(&replaced).await?;
        }
        self.after_change().await;
        Ok(())
    }

    /// Forget credentials no server uses: their sign-ins' tokens are revoked,
    /// and no token reaches them any more.
    async fn drop_credentials(&self, credentials: &BTreeSet<String>) -> Result<()> {
        let ended = self.vault.change(&BTreeMap::new(), credentials)?;
        for entry in &ended {
            self.oauth.revoke_ended(&self.http, entry).await;
        }
        if let Some(relay) = self.relay().await {
            for credential in credentials {
                relay.credential_ended(credential).await;
            }
        }
        Ok(())
    }

    async fn views_of(&self, ids: Vec<String>) -> Result<Vec<McpServerView>> {
        let records = self.records().await?;
        let snapshot = self.vault.snapshot()?;
        let mut views = Vec::new();
        for record in &records {
            if ids.contains(&record.id) {
                views.push(self.view(&snapshot, record).await);
            }
        }
        Ok(views)
    }

    /// The list moved: its epoch advances, so running sessions compare; the
    /// relay stops what went; the agents' own files catch up.
    async fn after_change(&self) {
        let _ = self.storage.bump_counter(EPOCH_KEY).await;
        if let Some(relay) = self.relay().await
            && let Ok(records) = self.records().await
        {
            let live: HashMap<String, (String, HostMcpRecord)> = records
                .iter()
                .filter(|record| record.shared_process && record.enabled)
                .map(|record| {
                    (
                        record.id.clone(),
                        (launch_fingerprint(record), record.clone()),
                    )
                })
                .collect();
            relay.reconcile(&|id| live.get(id).cloned()).await;
        }
        self.sync_files();
    }

    /// Keep the agents' own MCP files in step with the list, best effort, one
    /// run at a time.
    pub fn sync_files(&self) {
        let Some(me) = self.me.get().and_then(Weak::upgrade) else {
            return;
        };
        tokio::spawn(async move {
            let _one_at_a_time = me.syncing.lock().await;
            let instance = me.instance();
            let home_dir = me.home_dir.clone();
            let state_dir = me.state_dir.clone();
            let consent = me.storage.file_sync_consent().await.unwrap_or_default();
            let records = me.records().await.unwrap_or_default();
            let log = tokio::task::spawn_blocking(move || {
                let ledger = FileLedger::new(&state_dir);
                let env: BTreeMap<String, String> = std::env::vars().collect();
                sync_agent_files(&SyncDeps {
                    instance: &instance,
                    home_dir: &home_dir,
                    env: &env,
                    consent: &consent,
                    records: &records,
                    ledger: &ledger,
                })
            })
            .await
            .unwrap_or_default();
            for line in log {
                tracing::warn!(target: "acp_mcp", "{line}");
            }
        });
    }
}

/// Whether `agent` gets a server in the workspace with `workspace_key`: off
/// for the agent, or in a workspace it is off in. A session in no workspace
/// (`None`) follows the server's choice for workspaces added later.
pub fn is_on_for_launch(record: &HostMcpRecord, agent: &str, workspace_key: Option<&str>) -> bool {
    if !record.enabled {
        return false;
    }
    // Orca stores `opencode2` as `opencode`; either spelling switches it off.
    let normalized = if agent == "opencode2" {
        "opencode"
    } else {
        agent
    };
    if record
        .agents_off
        .iter()
        .any(|off| off == normalized || off == agent)
    {
        return false;
    }
    record.workspaces.is_on_in(workspace_key)
}

#[async_trait::async_trait]
impl CredentialSource for HostMcp {
    async fn credential(&self, credential_id: &str, rejected: Option<&str>) -> CredentialAnswer {
        let Ok(snapshot) = self.vault.snapshot() else {
            return CredentialAnswer::Unavailable;
        };
        // The address the list gives this credential: `None` once its server
        // is gone, so nothing stored under the id is offered.
        let tool_url = self
            .records()
            .await
            .ok()
            .and_then(|records| {
                records
                    .into_iter()
                    .find(|record| record.credential_id.as_deref() == Some(credential_id))
            })
            .and_then(|record| record.url);
        let digest = |value: &Value| digest_hex(value);
        // The store opens only entries sealed for this id; the address must
        // also be the server's.
        if let Some(sign_in) = snapshot.oauth(credential_id) {
            if tool_url.as_deref() != Some(sign_in.url.as_str()) {
                return CredentialAnswer::Missing;
            }
            let grant = match rejected {
                Some(rejected) => {
                    self.oauth
                        .refresh_after_rejection(&self.http, &self.vault, credential_id, rejected)
                        .await
                }
                None => {
                    self.oauth
                        .access_token(&self.http, &self.vault, credential_id)
                        .await
                }
            };
            return match grant {
                // A sign-in's identity stays the same across token refreshes
                // and changes when it is replaced or signed out.
                Some(grant) => CredentialAnswer::Ready {
                    url: sign_in.url.clone(),
                    headers: BTreeMap::from([(
                        "authorization".to_string(),
                        format!("Bearer {}", grant.token),
                    )]),
                    session: digest(&json!(["oauth", sign_in.url, grant.grant])),
                    bearer: Some(grant.token),
                },
                // A refresh the token server didn't answer leaves the
                // sign-in standing.
                None if sign_in_status(Some(&sign_in))
                    .is_some_and(|status| status.state == McpSignInState::SignedIn) =>
                {
                    CredentialAnswer::Unavailable
                }
                None => CredentialAnswer::SignInNeeded,
            };
        }
        let Some(credential) = snapshot.credential(credential_id) else {
            // A reset keychain or a copied home folder: its row asks to sign
            // in or enter the key again.
            if tool_url.is_some() && snapshot.is_unreadable(credential_id) {
                return CredentialAnswer::Unreadable;
            }
            if tool_url.is_some() && !snapshot.has(credential_id) {
                return CredentialAnswer::Lost;
            }
            return CredentialAnswer::Missing;
        };
        if tool_url.as_deref() != Some(credential.url.as_str()) {
            return CredentialAnswer::Missing;
        }
        // Saved headers change it on any edit.
        CredentialAnswer::Ready {
            url: credential.url.clone(),
            session: digest(&json!([
                credential.url,
                credential.headers.iter().collect::<Vec<_>>()
            ])),
            headers: credential.headers,
            bearer: None,
        }
    }

    async fn shared_server(&self, server_id: &str) -> Option<HostMcpRecord> {
        self.records()
            .await
            .ok()?
            .into_iter()
            .find(|record| record.id == server_id && record.shared_process && record.enabled)
    }
}

impl HostMcp {
    /// The servers `agent` gets in the workspace with `workspace_key`, each
    /// with its digest, and the list's epoch read before them: a write in
    /// between makes this launch look stale, never current. Read only, so a
    /// launch never writes the list.
    pub async fn servers_for_launch(
        &self,
        agent: &str,
        workspace_key: Option<&str>,
    ) -> Result<LaunchServers> {
        let epoch = self.epoch().await;
        let records = self.records().await?;
        let snapshot = self.vault.snapshot()?;
        let mut servers = Vec::new();
        for record in records {
            if is_on_for_launch(&record, agent, workspace_key) {
                let digest = self.launch_digest(&snapshot, &record);
                servers.push(LaunchServer { record, digest });
            }
        }
        Ok(LaunchServers { servers, epoch })
    }

    /// What changes when a server or its saved values or sign-in do; the
    /// server's switches are not part of it.
    fn launch_digest(&self, snapshot: &VaultSnapshot, record: &HostMcpRecord) -> String {
        let credential = record
            .credential_id
            .clone()
            .filter(|_| record.transport == McpTransport::Http);
        let mut print = json!(record.definition());
        if let Some(credential) = &credential {
            print = json!([
                print,
                snapshot.fingerprints(&BTreeSet::from([credential.clone()]))
            ]);
        }
        // Sharing switched on or off changes where its sessions reach it.
        if record.shared_process {
            print = json!([print, "shared"]);
        }
        digest_hex(&print)
    }

    /// What an address needs: a probe a test installed, else the network.
    async fn discover(&self, url: &str) -> AuthNeed {
        let probe = self
            .auth_probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(probe) = probe {
            return probe(url.to_string()).await;
        }
        discover_auth(&self.http, url, false).await
    }

    #[cfg(test)]
    pub(crate) fn set_auth_probe(&self, answer: Option<AuthNeed>) {
        *self
            .auth_probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = answer.map(|answer| -> AuthProbe {
            Arc::new(move |_url: String| Box::pin(std::future::ready(answer.clone())))
        });
    }

    // ── Sign-in ───────────────────────────────────────────────────────

    /// The credential of the sign-in Autonomics keeps for server `id`, when
    /// it signs in to it. `starting`: a new sign-in starts on it, so a lost
    /// or unreadable saved entry is replaced with a signed-out sign-in, but
    /// only when the address asks for one.
    async fn sign_in_credential(&self, id: &str, starting: bool) -> Result<Option<String>> {
        let record = self.record(id).await?;
        let HostServerDef::Http {
            url,
            credential: Some(credential),
            ..
        } = record.definition()
        else {
            return Ok(None);
        };
        if self.vault.oauth(&credential).is_some() {
            return Ok(Some(credential));
        }
        if !starting {
            return Ok(None);
        }
        // A key server keeps its entry for Edit.
        if !self.vault.snapshot()?.is_unreadable(&credential) {
            return Ok(None);
        }
        match self.discover(&url).await {
            AuthNeed::Oauth(_) => {
                self.vault
                    .commit_oauth(&credential, false, true, |_current| OAuthChange::Replace {
                        url: url.clone(),
                        grant: 0,
                        record: crate::mcp::credentials::OAuthRecord {
                            resource: url.clone(),
                            ..Default::default()
                        },
                    })?;
                Ok(Some(credential))
            }
            AuthNeed::Unsupported => Err(AcpError::InvalidConfig(
                "This app isn't supported yet.".into(),
            )),
            AuthNeed::Unavailable => Err(AcpError::InvalidConfig(
                "Can't reach this app. Check the address, then try again.".into(),
            )),
            AuthNeed::None => Err(mcp_error(
                McpErrorCode::ServerNoSignIn,
                "Autonomics doesn't sign in to this server.",
            )),
        }
    }

    /// Start Autonomics's sign-in to a server: the browser opens at the
    /// returned address, and the answer comes back to `redirect_uri`, the
    /// caller's loopback listener.
    pub async fn start_sign_in(&self, id: &str, redirect_uri: &str) -> Result<McpSignInProgress> {
        let Some(credential) = self.sign_in_credential(id, true).await? else {
            return Err(mcp_error(
                McpErrorCode::ServerNoSignIn,
                "Autonomics doesn't sign in to this server.",
            ));
        };
        self.oauth
            .begin(&self.http, &self.vault, &credential, redirect_uri)
            .await
            .map_err(AcpError::from)?;
        Ok(self.oauth.progress_of(&credential).await)
    }

    /// Finish a sign-in from the link the browser was redirected to, for a
    /// user who cannot be reached on this machine's loopback.
    pub async fn complete_sign_in_pasted(&self, id: &str, pasted: &str) -> Result<McpServerView> {
        let Some(credential) = self.sign_in_credential(id, false).await? else {
            return Err(mcp_error(
                McpErrorCode::ServerNoSignIn,
                "Autonomics doesn't sign in to this server.",
            ));
        };
        let Some(attempt) = self.oauth.attempt_of(&credential).await else {
            return Err(AcpError::InvalidConfig(
                "No sign-in is waiting on this server. Start it first.".into(),
            ));
        };
        let Some(query) = crate::mcp::oauth::pasted_callback_query(pasted, &attempt) else {
            return Err(AcpError::InvalidConfig(
                "That link is not the return address of this sign-in.".into(),
            ));
        };
        self.oauth
            .complete_from_callback(&self.http, &self.vault, &attempt, &query)
            .await
            .map_err(AcpError::from)?;
        self.sign_in_changed(&credential).await;
        self.views_of(vec![id.to_string()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(gone)
    }

    /// How the sign-in to server `id` stands, as a client polls it.
    pub async fn sign_in_progress(&self, id: &str) -> McpSignInProgress {
        match self.sign_in_credential(id, false).await {
            Ok(Some(credential)) => self.oauth.progress_of(&credential).await,
            _ => McpSignInProgress::Idle,
        }
    }

    /// Cancel the sign-in waiting on a server.
    pub async fn cancel_sign_in(&self, id: &str) -> Result<()> {
        if let Some(credential) = self.sign_in_credential(id, false).await? {
            self.oauth.cancel(&credential).await;
        }
        Ok(())
    }

    /// Signs Autonomics out of the server: its tokens are revoked, and its
    /// row reads signed out, ready to sign in again.
    pub async fn sign_out(&self, id: &str) -> Result<McpServerView> {
        let record = self.record(id).await?;
        let snapshot = self.vault.snapshot()?;
        let before = self.view(&snapshot, &record).await;
        let was_lost = before
            .sign_in
            .as_ref()
            .is_some_and(|status| status.state == McpSignInState::Lost);
        match self.sign_in_credential(id, false).await? {
            Some(credential) => {
                let state = before
                    .sign_in
                    .as_ref()
                    .map(|status| status.state)
                    .unwrap_or(McpSignInState::SignedOut);
                if matches!(state, McpSignInState::SignedIn | McpSignInState::Lost) {
                    self.oauth
                        .sign_out(&self.http, &self.vault, &credential)
                        .await;
                    self.after_change().await;
                }
            }
            // One whose saved entry is lost or doesn't open here has no
            // sign-in to end.
            None if !was_lost => {
                return Err(mcp_error(
                    McpErrorCode::ServerNoSignIn,
                    "Autonomics doesn't sign in to this server.",
                ));
            }
            None => {}
        }
        let record = self.record(id).await?;
        let snapshot = self.vault.snapshot()?;
        Ok(self.view(&snapshot, &record).await)
    }

    /// A sign-in to `credential` was completed or replaced: sessions
    /// launched without its tools compare again.
    pub async fn sign_in_changed(&self, credential: &str) {
        let Some(relay) = self.relay().await else {
            return;
        };
        // A replaced sign-in ends the upstream sessions made under the old one.
        relay.credential_ended(credential).await;
        self.after_change().await;
    }

    // ── Health check ──────────────────────────────────────────────────

    /// Connect to a server the way a harness would and list its tools.
    pub async fn probe(&self, id: &str) -> Result<McpProbeReport> {
        let record = self.record(id).await?;
        let Some(relay) = self.relay().await else {
            return Err(AcpError::Process("the MCP relay is not running".into()));
        };
        Ok(match record.transport {
            McpTransport::Stdio => relay.probe_shared(&record).await,
            McpTransport::Http => match &record.credential_id {
                Some(credential) => {
                    relay
                        .probe(&RelayTarget::Credential(credential.clone()))
                        .await
                }
                None => probe_direct(&self.http, record.url.as_deref().unwrap_or("")).await,
            },
        })
    }

    // ── Importing from the agents' own configs ────────────────────────

    /// "In your agents": every harness's user-level MCP servers, merged
    /// across harnesses by name and URL or command.
    pub fn discovered(&self) -> Vec<DiscoveredMcpServer> {
        let env: BTreeMap<String, String> = std::env::vars().collect();
        let context = AgentMcpConfigContext {
            home_dir: &self.home_dir,
            env: &env,
        };
        discover_agent_mcp_servers(&context, &|_| false)
    }

    /// Add a server from the "In your agents" list, as its harness spells it.
    pub async fn import_discovered(&self, key: &str) -> Result<McpServerView> {
        let env: BTreeMap<String, String> = std::env::vars().collect();
        let context = AgentMcpConfigContext {
            home_dir: &self.home_dir,
            env: &env,
        };
        for agent in crate::mcp::agent_configs::MCP_CONFIG_AGENTS {
            for found in read_agent_mcp_servers(agent, &context, None, &|_| false, false) {
                let merge_key = crate::mcp::agent_configs::agent_mcp_server_merge_key(
                    &found.config_name,
                    &found.server,
                );
                if crate::mcp::agent_configs::discovery_key(&merge_key) != key {
                    continue;
                }
                let input = crate::mcp::paste::input_of(&found.server);
                return self
                    .add(&[input], true, None, Vec::new())
                    .await?
                    .into_iter()
                    .next()
                    .ok_or_else(gone);
            }
        }
        Err(AcpError::NotFound(format!(
            "no server of this host's agents has the key `{key}`"
        )))
    }

    // ── The agents' own files ─────────────────────────────────────────

    /// Per harness: whether the user let Autonomics keep its servers in that
    /// harness's own MCP file.
    pub async fn file_sync_consent(&self) -> Result<BTreeMap<String, bool>> {
        let mut consent = BTreeMap::new();
        for agent in MCP_FILE_AGENTS {
            consent.insert(agent.as_str().to_string(), false);
        }
        consent.extend(self.storage.file_sync_consent().await?);
        Ok(consent)
    }

    /// The user's consent, or its withdrawal, for Autonomics to keep its
    /// servers in `agent`'s own MCP file. A change syncs the file now.
    pub async fn set_file_sync_consent(
        &self,
        agent: McpFileAgent,
        allowed: bool,
    ) -> Result<BTreeMap<String, bool>> {
        self.storage
            .set_file_sync_consent(agent.as_str(), allowed)
            .await?;
        self.after_change().await;
        self.file_sync_consent().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        _dir: tempfile::TempDir,
        host: Arc<HostMcp>,
    }

    async fn rig() -> Rig {
        rig_answering(None).await
    }

    /// A rig whose addresses are sorted as `answer` says, without the network.
    async fn rig_answering(answer: Option<AuthNeed>) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let storage = AcpStorage::open_in_memory().await.unwrap();
        let state = dir.path().join("state");
        let vault = CredentialVault::open(&state.join("mcp")).unwrap();
        let host = HostMcp::new(
            Arc::new(storage),
            Arc::new(vault),
            state.clone(),
            dir.path().join("home"),
        );
        // No address here needs a sign-in unless a test says so.
        host.set_auth_probe(Some(answer.unwrap_or(AuthNeed::None)));
        Rig { host, _dir: dir }
    }

    fn command(name: &str, command: &str) -> McpServerInput {
        McpServerInput::Command {
            name: name.into(),
            command: command.into(),
            args: vec!["-y".into()],
            env: vec![McpSecretRow {
                key: "TOKEN".into(),
                value: Some("secret-env".into()),
                keep: None,
            }],
        }
    }

    fn http(name: &str, url: &str, key: &str) -> McpServerInput {
        McpServerInput::Http {
            name: name.into(),
            url: url.into(),
            headers: vec![McpSecretRow {
                key: "X-Api-Key".into(),
                value: Some(key.into()),
                keep: None,
            }],
        }
    }

    #[tokio::test]
    async fn a_command_server_is_listed_with_its_env_and_never_probed() {
        let rig = rig().await;
        let views = rig
            .host
            .add(&[command("fetch", "uvx")], true, None, vec![])
            .await
            .unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].name, "fetch");
        assert_eq!(views[0].transport, McpTransport::Stdio);
        assert!(!views[0].remote);
        assert!(views[0].sign_in.is_none());
        assert!(views[0].enabled);
        let records = rig.host.records().await.unwrap();
        assert_eq!(records[0].command.as_deref(), Some("uvx"));
        assert_eq!(records[0].env["TOKEN"], "secret-env");
        assert_eq!(rig.host.epoch().await, 1);
    }

    #[tokio::test]
    async fn an_http_servers_headers_are_sealed_and_its_row_masks_them() {
        let rig = rig().await;
        let views = rig
            .host
            .add(
                &[http("linear", "https://mcp.linear.app/mcp", "sk-live-1")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let view = &views[0];
        assert_eq!(view.transport, McpTransport::Http);
        // It takes saved headers: not remote, and nothing is asked of the network.
        assert!(!view.remote);
        let record = rig.host.record(&view.id).await.unwrap();
        // The list holds only the credential id; the value is in the vault.
        assert!(record.credential_id.is_some());
        assert!(!format!("{record:?}").contains("sk-live-1"));
        let snapshot = rig.host.vault.snapshot().unwrap();
        assert_eq!(
            snapshot
                .credential(record.credential_id.as_deref().unwrap())
                .unwrap()
                .headers["X-Api-Key"],
            "sk-live-1"
        );
        // The editor sees the header's name, never its value.
        let details = rig.host.details(&view.id).await.unwrap();
        assert_eq!(
            details.secrets,
            vec![McpMaskedSecret {
                key: "X-Api-Key".into(),
                configured: true
            }]
        );
        assert!(
            details.credential_id.is_none(),
            "a saved-key server shows no sign-in"
        );
        assert_eq!(details.version, view.version);
        // The version names the saved values: another key is another version.
        rig.host
            .vault
            .change(
                &BTreeMap::from([(
                    record.credential_id.clone().unwrap(),
                    HeadersCredential {
                        url: "https://mcp.linear.app/mcp".into(),
                        headers: BTreeMap::from([(
                            "X-Api-Key".to_string(),
                            "sk-live-2".to_string(),
                        )]),
                    },
                )]),
                &BTreeSet::new(),
            )
            .unwrap();
        assert_ne!(
            rig.host.details(&view.id).await.unwrap().version,
            view.version
        );
    }

    #[tokio::test]
    async fn names_are_refused_or_freed_and_bad_inputs_refused_before_any_probe() {
        let rig = rig().await;
        rig.host
            .add(&[command("fetch", "uvx")], true, None, vec![])
            .await
            .unwrap();
        // A name the user gave is refused.
        let error = rig
            .host
            .add(&[command("fetch", "npx")], true, None, vec![])
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AcpError::Mcp {
                code: McpErrorCode::ServerNameTaken,
                ..
            }
        ));
        // A name from a paste gets a free one.
        let views = rig
            .host
            .add(
                &[command("fetch", "npx"), command("fetch", "pnpm")],
                false,
                None,
                vec![],
            )
            .await
            .unwrap();
        assert_eq!(
            views
                .iter()
                .map(|view| view.name.as_str())
                .collect::<Vec<_>>(),
            vec!["fetch-2", "fetch-3"]
        );
        // Rows: a repeated name, an empty value, an unknown flag.
        let bad = |env: Vec<McpSecretRow>| McpServerInput::Command {
            name: "x".into(),
            command: "npx".into(),
            args: vec![],
            env,
        };
        for env in [
            vec![
                McpSecretRow {
                    key: "A".into(),
                    value: Some("1".into()),
                    keep: None,
                },
                McpSecretRow {
                    key: "A".into(),
                    value: Some("2".into()),
                    keep: None,
                },
            ],
            vec![McpSecretRow {
                key: "A".into(),
                value: Some(String::new()),
                keep: None,
            }],
            vec![McpSecretRow {
                key: "1BAD".into(),
                value: Some("v".into()),
                keep: None,
            }],
        ] {
            let error = rig
                .host
                .add(&[bad(env)], false, None, vec![])
                .await
                .unwrap_err();
            assert!(matches!(error, AcpError::InvalidConfig(_)), "{error}");
        }
        assert_eq!(rig.host.records().await.unwrap().len(), 3);
        // An address with embedded credentials is no URL.
        let error = rig
            .host
            .add(
                &[http("x", "https://u:p@mcp.test/", "k")],
                false,
                None,
                vec![],
            )
            .await
            .unwrap_err();
        assert!(matches!(error, AcpError::InvalidConfig(_)));
    }

    #[tokio::test]
    async fn an_edit_refuses_a_stale_version_keeps_its_credential_and_reseals() {
        let rig = rig().await;
        let view = rig
            .host
            .add(
                &[http("linear", "https://mcp.linear.app/mcp", "sk-live-1")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap()
            .remove(0);
        let id = view.id.clone();
        let credential = rig.host.record(&id).await.unwrap().credential_id.unwrap();
        // Stale: the server changed since the editor opened.
        let stale = rig
            .host
            .update(
                &id,
                "not-the-version",
                &http("linear", "https://mcp.linear.app/mcp", "sk-live-9"),
            )
            .await
            .unwrap_err();
        assert!(matches!(
            stale,
            AcpError::Mcp {
                code: McpErrorCode::ServerStale,
                ..
            }
        ));
        let version = rig.host.details(&id).await.unwrap().version;
        // A rename with a new key: same id for the credential, new value sealed.
        let updated = rig
            .host
            .update(
                &id,
                &version,
                &http("linear-renamed", "https://mcp.linear.app/mcp", "sk-live-2"),
            )
            .await
            .unwrap();
        assert_eq!(updated.name, "linear-renamed");
        assert_eq!(
            rig.host.record(&id).await.unwrap().credential_id,
            Some(credential.clone())
        );
        assert_eq!(
            rig.host.vault.credential(&credential).unwrap().headers["X-Api-Key"],
            "sk-live-2"
        );
        assert_eq!(rig.host.records().await.unwrap().len(), 1);
        // A row marked to keep takes the saved value, and only while the
        // address's origin is unchanged.
        let version = rig.host.details(&id).await.unwrap().version;
        let keep = McpServerInput::Http {
            name: "linear-renamed".into(),
            url: "https://elsewhere.test/mcp".into(),
            headers: vec![McpSecretRow {
                key: "X-Api-Key".into(),
                value: None,
                keep: Some(true),
            }],
        };
        let error = rig.host.update(&id, &version, &keep).await.unwrap_err();
        assert!(error.to_string().contains("address changed"), "{error}");
        // On the same origin the saved value is kept.
        let keep = McpServerInput::Http {
            name: "linear-renamed".into(),
            url: "https://mcp.linear.app/other".into(),
            headers: vec![McpSecretRow {
                key: "X-Api-Key".into(),
                value: None,
                keep: Some(true),
            }],
        };
        let version = rig.host.details(&id).await.unwrap().version;
        let updated = rig.host.update(&id, &version, &keep).await.unwrap();
        assert!(!updated.remote);
        assert_eq!(
            rig.host.vault.credential(&credential).unwrap().headers["X-Api-Key"],
            "sk-live-2"
        );
        let cleared = McpServerInput::Http {
            name: "linear-renamed".into(),
            url: "https://mcp.linear.app/other".into(),
            headers: vec![],
        };
        let version = rig.host.details(&id).await.unwrap().version;
        let updated = rig.host.update(&id, &version, &cleared).await.unwrap();
        // All headers removed on a changed address: it is sorted again (this
        // rig's addresses need no sign-in), so it is a remote server now.
        assert!(updated.remote);
        assert!(rig.host.record(&id).await.unwrap().credential_id.is_none());
        assert!(
            rig.host.vault.credential(&credential).is_none(),
            "the saved key went with the headers"
        );
        // Turning it into a command server drops the saved key.
        let version = rig.host.details(&id).await.unwrap().version;
        rig.host
            .update(&id, &version, &command("linear-renamed", "npx"))
            .await
            .unwrap();
        assert!(rig.host.vault.credential(&credential).is_none());
        let _ = version;
        assert!(rig.host.record(&id).await.unwrap().credential_id.is_none());
        assert!(rig.host.vault.snapshot().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn switches_change_the_epoch_and_the_digest_they_should() {
        let rig = rig().await;
        let view = rig
            .host
            .add(&[command("shared", "npx")], true, None, vec![])
            .await
            .unwrap()
            .remove(0);
        let id = view.id.clone();
        // Sharing is for a command server only; an http server is refused.
        let http_view = rig
            .host
            .add(&[http("web", "https://web.test/", "k")], true, None, vec![])
            .await
            .unwrap()
            .remove(0);
        let error = rig
            .host
            .set_shared_process(&http_view.id, true)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AcpError::Mcp {
                code: McpErrorCode::ServerNotCommand,
                ..
            }
        ));
        rig.host.set_shared_process(&id, true).await.unwrap();
        assert_eq!(
            rig.host.epoch().await,
            3,
            "one per write: two added, one switched"
        );
        let before = rig
            .host
            .servers_for_launch("cursor", Some("/repo"))
            .await
            .unwrap();
        // Off for another harness: that harness no longer gets it, and its
        // digest is unchanged.
        rig.host
            .set_agent_enabled(&id, "codex", false)
            .await
            .unwrap();
        let codex = rig
            .host
            .servers_for_launch("codex", Some("/repo"))
            .await
            .unwrap();
        assert!(
            codex.servers.iter().all(|server| server.record.id != id),
            "off for codex: {:?}",
            rig.host.record(&id).await.unwrap().agents_off
        );
        assert_eq!(
            codex.servers.len(),
            1,
            "the other server of this list is still on for codex"
        );
        let cursor = rig
            .host
            .servers_for_launch("cursor", Some("/repo"))
            .await
            .unwrap();
        assert_eq!(cursor.servers[0].digest, before.servers[0].digest);
        assert_eq!(cursor.epoch, rig.host.epoch().await);
        // A workspace it is off in.
        rig.host
            .set_workspaces(
                &id,
                McpWorkspaces {
                    later: true,
                    on: vec![],
                    off: vec!["/repo".into()],
                },
                None,
            )
            .await
            .unwrap();
        assert!(
            rig.host
                .servers_for_launch("cursor", Some("/repo"))
                .await
                .unwrap()
                .servers
                .iter()
                .all(|server| server.record.id != id)
        );
        assert_eq!(
            rig.host
                .servers_for_launch("cursor", Some("/other"))
                .await
                .unwrap()
                .servers
                .len(),
            2
        );
        // Merging a workspace edit keeps another client's save.
        let stored = rig.host.record(&id).await.unwrap().workspaces.clone();
        let merged = McpWorkspaces::merge(
            &McpWorkspaces {
                later: true,
                on: vec![],
                off: vec!["/other".into()],
            },
            &McpWorkspaces::default(),
            &stored,
        );
        // A workspace added later still follows the server's `later` choice.
        assert!(merged.is_on_in(None));
        assert!(
            merged.off.iter().any(|key| key == "/repo")
                && merged.off.iter().any(|key| key == "/other")
        );
        // Sharing switched off changes where its sessions reach it.
        let with_shared = cursor.servers[0].digest.clone();
        rig.host.set_shared_process(&id, false).await.unwrap();
        let without = rig
            .host
            .servers_for_launch("cursor", Some("/other"))
            .await
            .unwrap();
        assert_ne!(without.servers[0].digest, with_shared);
        // Off for every session, whichever harness or workspace.
        rig.host.set_enabled(&id, false).await.unwrap();
        for workspace in [Some("/other"), None] {
            assert!(
                rig.host
                    .servers_for_launch("cursor", workspace)
                    .await
                    .unwrap()
                    .servers
                    .iter()
                    .all(|server| server.record.id != id)
            );
        }
        // Asking for what is already so writes nothing.
        let epoch = rig.host.epoch().await;
        rig.host.set_enabled(&id, false).await.unwrap();
        assert_eq!(rig.host.epoch().await, epoch);
    }

    #[tokio::test]
    async fn a_relay_ask_answers_from_the_vault_and_nothing_once_the_server_is_gone() {
        let rig = rig().await;
        let view = rig
            .host
            .add(
                &[http("linear", "https://mcp.linear.app/mcp", "sk-live-1")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap()
            .remove(0);
        let credential = rig
            .host
            .record(&view.id)
            .await
            .unwrap()
            .credential_id
            .unwrap();
        let CredentialAnswer::Ready {
            url,
            headers,
            session,
            bearer,
        } = rig.host.credential(&credential, None).await
        else {
            panic!("the saved headers are ready");
        };
        assert_eq!(url, "https://mcp.linear.app/mcp");
        assert_eq!(headers["X-Api-Key"], "sk-live-1");
        assert!(
            bearer.is_none(),
            "saved headers are passed on as refused, never refreshed"
        );
        assert_eq!(session.len(), 64);
        // Editing the value changes the session identity.
        let version = rig.host.details(&view.id).await.unwrap().version;
        rig.host
            .update(
                &view.id,
                &version,
                &http("linear", "https://mcp.linear.app/mcp", "sk-live-2"),
            )
            .await
            .unwrap();
        assert_ne!(
            rig.host.credential(&credential, None).await,
            CredentialAnswer::Ready {
                url,
                headers,
                session,
                bearer
            }
        );
        // An unknown credential, and the server's once removed.
        assert_eq!(
            rig.host.credential("cred-none", None).await,
            CredentialAnswer::Missing
        );
        rig.host.remove(&view.id).await.unwrap();
        assert_eq!(
            rig.host.credential(&credential, None).await,
            CredentialAnswer::Missing
        );
        assert!(rig.host.vault.credential(&credential).is_none());
        assert_eq!(
            rig.host.record(&view.id).await.unwrap_err().to_string(),
            gone().to_string()
        );
        // A shared command server is answered while it is on the list and shared.
        let shared = rig
            .host
            .add(&[command("shared", "npx")], true, None, vec![])
            .await
            .unwrap()
            .remove(0);
        assert!(rig.host.shared_server(&shared.id).await.is_none());
        rig.host.set_shared_process(&shared.id, true).await.unwrap();
        assert!(rig.host.shared_server(&shared.id).await.is_some());
        rig.host.remove(&shared.id).await.unwrap();
        assert!(rig.host.shared_server(&shared.id).await.is_none());
    }

    #[tokio::test]
    async fn pasted_servers_are_added_and_sign_in_states_read_from_the_vault() {
        let rig = rig().await;
        let views = rig
            .host
            .import_paste("uvx mcp-server-thing", Some("given"))
            .await
            .unwrap();
        assert_eq!(views[0].name, "given");
        assert_eq!(views[0].transport, McpTransport::Stdio);
        let error = rig.host.import_paste("{not json", None).await.unwrap_err();
        assert!(matches!(error, AcpError::InvalidConfig(_)));
        // A server Autonomics does not sign in to.
        let error = rig.host.sign_out(&views[0].id).await.unwrap_err();
        assert!(matches!(
            error,
            AcpError::Mcp {
                code: McpErrorCode::ServerNoSignIn,
                ..
            }
        ));
        assert_eq!(
            rig.host.sign_in_progress(&views[0].id).await,
            McpSignInProgress::Idle
        );
        // A sign-in that is not waiting cannot be completed.
        let http_view = rig
            .host
            .add(&[http("web", "https://web.test/", "k")], true, None, vec![])
            .await
            .unwrap()
            .remove(0);
        let error = rig
            .host
            .complete_sign_in_pasted(&http_view.id, "https://x/cb?code=a&state=b")
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AcpError::Mcp {
                code: McpErrorCode::ServerNoSignIn,
                ..
            }
        ));
        rig.host.cancel_sign_in(&http_view.id).await.unwrap();
        // The consent for the agents' own files.
        let consent = rig.host.file_sync_consent().await.unwrap();
        assert_eq!(consent.len(), MCP_FILE_AGENTS.len());
        assert!(consent.values().all(|allowed| !allowed));
        let consent = rig
            .host
            .set_file_sync_consent(McpFileAgent::Grok, true)
            .await
            .unwrap();
        assert!(consent["grok"]);
        assert!(!consent["cursor"]);
    }
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;
    use crate::mcp::oauth::AuthServer;

    /// An authorization server with dynamic registration.
    fn oauth_answer() -> AuthNeed {
        AuthNeed::Oauth(Box::new(AuthServer {
            issuer: "https://auth.test".into(),
            authorization_endpoint: "https://auth.test/authorize".into(),
            token_endpoint: "https://auth.test/token".into(),
            registration_endpoint: Some("https://auth.test/register".into()),
            revocation_endpoint: None,
            revocation_endpoint_auth_methods_supported: None,
            authorization_response_iss_parameter_supported: None,
            scopes_supported: None,
            token_endpoint_auth_methods_supported: None,
            code_challenge_methods_supported: None,
            response_types_supported: None,
            resource: "https://mcp.linear.app/mcp".into(),
            resource_metadata_url: None,
            scope: None,
        }))
    }

    struct Rig {
        host: Arc<HostMcp>,
        _dir: tempfile::TempDir,
    }

    async fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let storage = AcpStorage::open_in_memory().await.unwrap();
        let state = dir.path().join("state");
        let vault = CredentialVault::open(&state.join("mcp")).unwrap();
        let host = HostMcp::new(
            Arc::new(storage),
            Arc::new(vault),
            state,
            dir.path().join("home"),
        );
        // Every address needs Autonomics's sign-in, and supports it.
        host.set_auth_probe(Some(oauth_answer()));
        Rig { host, _dir: dir }
    }

    #[tokio::test]
    async fn an_address_that_needs_a_sign_in_gets_a_credential_signed_out() {
        let owner = rig().await;
        let rig = &owner.host;
        let input = McpServerInput::Http {
            name: "linear".into(),
            url: "https://mcp.linear.app/mcp".into(),
            headers: vec![],
        };
        let view = rig
            .add(&[input], true, None, vec![])
            .await
            .unwrap()
            .remove(0);
        // With no headers of its own the server is sorted by what it answers.
        assert!(!view.remote);
        let status = view.sign_in.as_ref().expect("a sign-in row");
        assert_eq!(status.state, McpSignInState::SignedOut);
        let credential = rig.record(&view.id).await.unwrap().credential_id.unwrap();
        assert!(rig.vault.oauth(&credential).is_some());
        assert_eq!(rig.vault.oauth(&credential).unwrap().grant, 0);
        assert!(
            rig.vault.credential(&credential).is_none(),
            "a sign-in holds no saved headers"
        );
        // The editor sees the sign-in's id, and no values to edit.
        let details = rig.details(&view.id).await.unwrap();
        assert_eq!(details.credential_id.as_deref(), Some(credential.as_str()));
        assert!(details.secrets.is_empty());
        // The relay asks for its token: there is none yet, and that is a
        // sign-in answer, never a 401.
        assert_eq!(
            rig.credential(&credential, None).await,
            CredentialAnswer::SignInNeeded
        );
        // Signing out of a server that was never signed in to does nothing.
        let view = rig.sign_out(&view.id).await.unwrap();
        assert_eq!(
            view.sign_in.as_ref().unwrap().state,
            McpSignInState::SignedOut
        );
    }

    #[tokio::test]
    async fn a_stored_sign_in_answers_the_relay_with_its_token() {
        let owner = rig().await;
        let rig = &owner.host;
        let input = McpServerInput::Http {
            name: "linear".into(),
            url: "https://mcp.linear.app/mcp".into(),
            headers: vec![],
        };
        let view = rig
            .add(&[input], true, None, vec![])
            .await
            .unwrap()
            .remove(0);
        let credential = rig.record(&view.id).await.unwrap().credential_id.unwrap();
        // Tokens as a completed sign-in stores them.
        rig.vault
            .commit_oauth(&credential, false, false, |_current| OAuthChange::Replace {
                url: "https://mcp.linear.app/mcp".into(),
                grant: 1,
                record: OAuthRecord {
                    resource: "https://mcp.linear.app/mcp".into(),
                    tokens: Some(crate::mcp::credentials::OAuthTokens {
                        access_token: "at-1".into(),
                        token_type: "Bearer".into(),
                        refresh_token: None,
                        expires_in: Some(3600),
                        scope: None,
                    }),
                    obtained_at: Some(chrono::Utc::now().timestamp_millis()),
                    ..Default::default()
                },
            })
            .unwrap();
        let CredentialAnswer::Ready {
            url,
            headers,
            session,
            bearer,
        } = rig.credential(&credential, None).await
        else {
            panic!("a stored sign-in answers with its token");
        };
        assert_eq!(url, "https://mcp.linear.app/mcp");
        assert_eq!(headers["authorization"], "Bearer at-1");
        assert_eq!(bearer.as_deref(), Some("at-1"));
        assert_eq!(session.len(), 64);
        // A new grant is a new upstream session.
        rig.vault
            .commit_oauth(&credential, false, false, |current| OAuthChange::Replace {
                url: "https://mcp.linear.app/mcp".into(),
                grant: 2,
                record: current.unwrap().record,
            })
            .unwrap();
        let CredentialAnswer::Ready { session: next, .. } = rig.credential(&credential, None).await
        else {
            panic!();
        };
        assert_ne!(next, session);
        // No refresh token and the app refused it: the sign-in is over.
        assert_eq!(
            rig.oauth
                .refresh_after_rejection(&rig.http, &rig.vault, &credential, "at-1")
                .await,
            None
        );
        assert_eq!(
            rig.sign_in_progress(&view.id).await,
            McpSignInProgress::Idle
        );
    }
}
