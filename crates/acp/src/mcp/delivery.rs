//! What a session's launch gives its harness (Orca `session-mcp-launch.ts`,
//! `session-mcp-tools.ts`, `session-host-mcp-delivery.ts` and
//! `bot-tools-acp.ts`).
//!
//! Decided on the host that runs the harness: the servers on for its harness
//! and workspace from the host's list, beside the ones the harness's own config
//! already names (which win a shared name), and — when the session asks for
//! it — Autonomics's research MCP. A server with saved values, a sign-in, or a
//! command Autonomics runs once for every session reaches the harness only as
//! Autonomics's loopback relay address plus a token that opens exactly what
//! this session was given: no saved value ever reaches the harness's argv,
//! environment or config.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::Result;
use crate::mcp::agent_configs::{
    ConfigScope, McpConfigAgent, agent_own_mcp_config, agent_own_mcp_server_names,
};
use crate::mcp::antigravity::wrap_antigravity_servers;
use crate::mcp::credentials;
use crate::mcp::host_list::{HostMcp, LaunchServer, LaunchServers};
use crate::mcp::oauth::sign_in_status;
use crate::mcp::own_servers::{own_mcp_loader_for, read_omp_mcp_servers, read_own_mcp_servers};
use crate::mcp::relay::{
    BUILTIN_REMOTE, BUILTIN_RESEARCH, Relay, RelayTarget, relay_builtin_url, relay_process_url,
    relay_server_url,
};
use crate::mcp::types::{
    HostServerDef, McpDriftKind, McpEnvPair, McpServerSpec, McpServerStatus, McpSignInState,
    McpTransport, SessionMcpServerRow, SessionMcpView,
};
use crate::presets::{extra_install_dirs_for_preset, mcp_policy, resolve_executable_in_dirs};
use crate::storage::HostMcpRecord;

/// What a session's launch was given, as its harness sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionMcpDelivery {
    /// Sent on `session/new`: Autonomics's beside the harness's own.
    pub servers: Vec<McpServerSpec>,
    /// Names of the host-list servers the session got, as the list spells them.
    pub delivered_names: Vec<String>,
    /// Autonomics's servers as the harness is given them, by name (scoped for
    /// Antigravity): what its saved MCP set is compared with.
    pub orca_server_names: Vec<String>,
    /// Host-list servers the harness's own config already had, which run instead.
    pub shadowed: Vec<String>,
    /// Added to the harness's environment: the relay token, and loopback in
    /// both `NO_PROXY` spellings when a server goes through the relay.
    pub env: BTreeMap<String, String>,
    /// Keys dropped from the harness's inherited environment.
    pub env_remove: Vec<String>,
    /// The relay token, when some server goes through the relay.
    pub token: Option<String>,
    /// Why the harness takes none of the servers passed to a session.
    pub tools_off: Option<String>,
    /// Keyed digest of Autonomics's servers; `None` when the harness's own
    /// could not be read, so no launch compares an unknown set.
    pub tools_key: Option<String>,
    /// What the list was when this launch read it.
    pub launched: LaunchedMcp,
}

/// What a launch read of the host's list, kept with the session so its later
/// turns can tell whether the servers it got moved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchedMcp {
    /// The list's epoch read before it; a later one means the list moved since.
    pub epoch: i64,
    /// Each host-list server this launch considered's digest, by name.
    pub digests: BTreeMap<String, String>,
    /// Which host-list servers the session got; `None` when its harness
    /// ignores a session's servers, so no edit is its.
    pub delivered: Option<BTreeSet<String>>,
    /// Host-list servers this harness reaches through Autonomics's entries in
    /// its own MCP file.
    pub bridged: Vec<String>,
    /// Host-list servers switched off or tool-limited in the harness's own file.
    pub suppressed: BTreeMap<String, SuppressedWhy>,
    /// The workspace key the launch chose servers by.
    #[serde(default)]
    pub workspace: Option<String>,
}

/// Why a host-list server was not given to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuppressedWhy {
    /// Its entry in the harness's own file is disabled.
    Disabled,
    /// Its entry there restricts the tools the server exposes.
    Restricted,
}

/// What a session knows about its harness when it launches.
pub struct DeliveryContext<'a> {
    pub preset: &'a str,
    pub cwd: &'a Path,
    /// What the harness process will see: inherited values included.
    pub env: &'a BTreeMap<String, String>,
    /// The workspace the session is in (`None` for none).
    pub workspace_key: Option<&'a str>,
    /// The launched CLI's version; `None` when it could not be read.
    pub version: Option<&'a str>,
    /// Whether the session also gets Autonomics's research MCP.
    pub research: bool,
    pub remote: bool,
    pub session_id: &'a str,
}

/// The environment variable that names the relay token, for a harness that
/// expands `${VAR}` in a server's headers.
pub const MCP_TOKEN_ENV: &str = "AUTONOMICS_MCP_TOKEN";

/// Tells a harness whose MCP file Autonomics keeps that its file's bridges are
/// not needed: this process gets Autonomics's servers directly.
pub const DIRECT_MCP_AGENT_ENV: &str = "AUTONOMICS_ACP_DIRECT_MCP_AGENT";

/// Harnesses that expand `${VAR}` in a server's headers, so their servers name only the variable.
const ENV_REFERENCING_HARNESS: &[&str] = &["claude-code", "pi"];

/// The relay's address on this host, once the gateway bound its socket.
static RELAY_ORIGIN: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// Remember the relay's address for the launches that follow.
pub fn set_relay_origin(origin: &str) {
    if let Ok(mut guard) = RELAY_ORIGIN.write() {
        *guard = origin.trim_end_matches('/').to_string();
    }
}

/// The relay's address; unset until the gateway bound its socket.
pub fn relay_origin() -> String {
    RELAY_ORIGIN
        .read()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

/// Marks a host-list server as one Autonomics runs once for every session.
fn shared_id(record: &HostMcpRecord) -> Option<&str> {
    (record.shared_process && record.transport == McpTransport::Stdio).then_some(record.id.as_str())
}

fn normalize_for(preset: &str) -> bool {
    preset == "antigravity"
}

/// `env` with loopback hosts listed in both `NO_PROXY` spellings so relayed
/// MCP calls bypass proxies: both harness CLIs send loopback calls into
/// `HTTP(S)_PROXY` unless `NO_PROXY` names loopback. Only what changes.
fn loopback_no_proxy(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut entries: Vec<String> = ["NO_PROXY", "no_proxy"]
        .iter()
        .filter_map(|name| env.get(*name))
        .flat_map(|value| value.split(','))
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect();
    for host in ["127.0.0.1", "localhost", "::1"] {
        if !entries.iter().any(|entry| entry == host) {
            entries.push(host.to_string());
        }
    }
    let joined = entries.join(",");
    BTreeMap::from([
        ("NO_PROXY".to_string(), joined.clone()),
        ("no_proxy".to_string(), joined),
    ])
}

/// A short keyed digest of the servers a harness was given, to tell later
/// whether it still has the set a launch would give it: any change to a server
/// (its url, command, arguments, environment or headers) changes it, and
/// order doesn't. It's an HMAC under this install's secret, so no stored key
/// lets a value in it be guessed.
pub async fn mcp_server_set_key(host: &HostMcp, servers: &[McpServerSpec]) -> Result<String> {
    // No servers hold nothing to guess, so the empty set keeps one key across
    // runs and installs.
    if servers.is_empty() {
        return Ok("none".into());
    }
    let mut each: Vec<String> = servers
        .iter()
        .map(|server| {
            let (transport, url, command, args, env, headers): (
                Option<String>,
                Option<String>,
                Option<String>,
                Option<Vec<String>>,
                &[McpEnvPair],
                &[McpEnvPair],
            ) = match server {
                McpServerSpec::Stdio {
                    command, args, env, ..
                } => (
                    None,
                    None,
                    Some(command.clone()),
                    Some(args.clone()),
                    env,
                    &[],
                ),
                McpServerSpec::Url {
                    transport,
                    url,
                    headers,
                    ..
                } => (
                    Some(transport.clone()),
                    Some(url.clone()),
                    None,
                    None,
                    &[],
                    headers,
                ),
            };
            json!([
                server.name(),
                url,
                transport,
                command,
                args.unwrap_or_default(),
                env.iter()
                    .map(|pair| (pair.name.clone(), pair.value.clone()))
                    .collect::<BTreeMap<_, _>>(),
                headers
                    .iter()
                    .map(|pair| (pair.name.clone(), pair.value.clone()))
                    .collect::<BTreeMap<_, _>>()
            ])
            .to_string()
        })
        .collect();
    each.sort();
    let secret = set_key_secret(host).await?;
    let digest = hmac_sha256(
        &secret,
        serde_json::to_string(&each).unwrap_or_default().as_bytes(),
    );
    Ok(digest.iter().take(16).map(|b| format!("{b:02x}")).collect())
}

async fn set_key_secret(host: &HostMcp) -> Result<Vec<u8>> {
    let path = host.state_dir().join("mcp").join("set-key.secret");
    let fresh = credentials::random_bytes::<32>("MCP set key")?
        .as_slice()
        .to_vec();
    match credentials::write_private_file(&path, &fresh, true) {
        Ok(()) => Ok(fresh),
        // Another process made it first: use theirs.
        Err(_) => std::fs::read(&path)
            .map_err(|error| crate::error::AcpError::Storage(format!("read MCP set key: {error}"))),
    }
}

/// HMAC-SHA256.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    use hmac::{Hmac, Mac};
    let mut mac =
        hmac::Hmac::<sha2::Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// Put a session's MCP servers together for its launch.
pub async fn deliver(
    host: &HostMcp,
    relay: &Relay,
    ctx: &DeliveryContext<'_>,
) -> Result<SessionMcpDelivery> {
    let policy = mcp_policy(ctx.preset);
    let home = host.home_dir();
    // The harness's own servers, which a same-named server from the host's list leaves running.
    let own =
        read_own_mcp_servers(ctx.preset, ctx.cwd, ctx.env, home, ctx.version).unwrap_or_default();
    // A loader that needs the harness's version reads nothing without it.
    let own_read = own_mcp_loader_for(ctx.preset).is_none() || ctx.version.is_some();
    // What the harness's own config files name here, readable entries or not:
    // a name they already use is taken; a host-list server Autonomics's own
    // bridge entries in its files already serve is not given a second time;
    // one disabled or tool-limited there is left out with its switches intact.
    let config = agent_own_mcp_config(
        ctx.preset,
        home,
        ctx.env,
        Some(&ctx.cwd.to_string_lossy()),
        host.state_dir(),
    );
    // The harness ignores a session's servers: none of the host's list's.
    let ignores = policy.bot_tools_off.is_some();
    // The list's epoch read before the list: a write in between makes this
    // launch look stale, never current.
    let epoch = host.epoch().await;
    let offered = host
        .servers_for_launch(ctx.preset, ctx.workspace_key)
        .await?;
    let had_offered = ctx.research || ctx.remote || !offered.servers.is_empty();
    let launch = if ignores {
        LaunchServers::default()
    } else {
        offered
    };
    let own_names: HashSet<&str> = own.iter().map(|server| server.name()).collect();
    let mut shadowed = Vec::new();
    let mut shared = Vec::new();
    let mut plain = Vec::new();
    let mut digests = BTreeMap::new();
    let mut delivered = BTreeSet::new();
    let mut suppressed = BTreeMap::new();
    let mut bridged = Vec::new();
    for LaunchServer { record, digest } in &launch.servers {
        let name = &record.name;
        digests.insert(name.clone(), digest.clone());
        if config.names.contains(name) || own_names.contains(name.as_str()) {
            shadowed.push(name.clone());
            continue;
        }
        if policy.direct_bridged_mcp {
            // Antigravity gets enabled bridged servers directly on session/new
            // (its synced file bridge stands down via DIRECT_MCP_AGENT_ENV);
            // disabled or tool-limited entries in its file stay out.
            if config.disabled_bridged.contains(name) {
                suppressed.insert(name.clone(), SuppressedWhy::Disabled);
                continue;
            }
            if config.restricted_bridged.contains(name) {
                suppressed.insert(name.clone(), SuppressedWhy::Restricted);
                continue;
            }
            delivered.insert(name.clone());
            match shared_id(record) {
                Some(_) => shared.push(record.clone()),
                None => plain.push(record.clone()),
            }
        } else if config.bridged.contains(name) {
            // Bridged host servers reach the harness through Autonomics's entries in
            // its own file: they count as delivered, but are not sent again.
            delivered.insert(name.clone());
            bridged.push(name.clone());
        } else {
            delivered.insert(name.clone());
            match shared_id(record) {
                Some(_) => shared.push(record.clone()),
                None => plain.push(record.clone()),
            }
        }
    }
    // The research MCP is one of Autonomics's servers too. Freehand rejects
    // any ACP `mcpServers` entry that shadows a global name in its own
    // `config.json`, so leave `"autonomics"` shadowed if the user defined one there.
    let research_shadowed = ctx.research
        && !ignores
        && ctx.preset == "freehand"
        && config.names.iter().any(|name| name == "autonomics");
    if research_shadowed {
        shadowed.push("autonomics".to_string());
    }
    let research = ctx.research && !ignores && !research_shadowed;
    // A server with saved values or a sign-in goes through the relay, and so
    // does a command server Autonomics runs once for every session.
    let remote = ctx.remote && !ignores && !config.names.iter().any(|name| name == BUILTIN_REMOTE);
    let through_relay = research
        || remote
        || !shared.is_empty()
        || plain.iter().any(|record| record.credential_id.is_some());
    let normalize = normalize_for(ctx.preset);
    let origin = relay_origin();
    let mut servers = Vec::new();
    let mut env = BTreeMap::new();
    let mut token = None;
    if through_relay && origin.is_empty() {
        return Err(crate::error::AcpError::Process(
            "the MCP relay has no address yet".into(),
        ));
    }
    if through_relay {
        let mut reach = BTreeSet::new();
        let mut targets = Vec::new();
        if research {
            targets.push((
                "autonomics",
                relay_builtin_url(&origin, BUILTIN_RESEARCH, normalize),
                RelayTarget::Builtin(BUILTIN_RESEARCH.to_string()),
            ));
        }
        if remote {
            targets.push((
                BUILTIN_REMOTE,
                relay_builtin_url(&origin, BUILTIN_REMOTE, normalize),
                RelayTarget::Builtin(BUILTIN_REMOTE.to_string()),
            ));
        }
        for record in &shared {
            targets.push((
                record.name.as_str(),
                relay_process_url(&origin, &record.id, normalize),
                RelayTarget::Process(record.id.clone()),
            ));
        }
        for record in plain.iter().filter(|record| record.credential_id.is_some()) {
            let credential = record.credential_id.as_deref().unwrap_or_default();
            targets.push((
                record.name.as_str(),
                relay_server_url(&origin, credential, normalize),
                RelayTarget::Credential(credential.to_string()),
            ));
        }
        reach.extend(targets.iter().map(|(_, _, target)| target.clone()));
        // A session's token stays the same across its launches, and opens
        // exactly the servers it was given.
        let granted = relay.grants.grant(ctx.session_id, reach).await?;
        // Claude and Pi expand `${VAR}` in a server's headers, so their
        // servers name only the variable and the token travels in the environment.
        let references_env = ENV_REFERENCING_HARNESS.contains(&ctx.preset);
        let authorization = if references_env {
            env.insert(MCP_TOKEN_ENV.to_string(), granted.clone());
            format!("Bearer ${{{MCP_TOKEN_ENV}}}")
        } else {
            format!("Bearer {granted}")
        };
        token = Some(granted);
        for (name, url, _) in targets {
            servers.push(McpServerSpec::Url {
                transport: "http".to_string(),
                name: name.to_string(),
                url,
                headers: vec![McpEnvPair {
                    name: "authorization".to_string(),
                    value: authorization.clone(),
                }],
            });
        }
        env.extend(loopback_no_proxy(ctx.env));
    }
    // A server with nothing of Autonomics's in it is sent as it is.
    servers.extend(
        plain
            .iter()
            .filter(|record| record.credential_id.is_none())
            .map(spec_of),
    );
    // Scoped for a harness whose chats share one server process, and its stdio
    // servers started through Autonomics's own bridge.
    let launcher = host.instance().launcher;
    let shim = launcher.as_ref().is_some_and(|launcher| {
        launcher.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
    });
    let orca_names: HashSet<&str> = servers.iter().map(|server| server.name()).collect();
    let mut orca =
        wrap_antigravity_servers(ctx.preset, &servers, "host", launcher.as_deref(), shim);
    // For a harness that refuses a stdio `command` that is not an absolute
    // path (ACP calls it a path): the path as the PATH its server gets finds
    // it, then Autonomics's known install dirs; one nothing finds is left out
    // with a warning, so the session still starts without that tool.
    if policy.absolute_mcp_commands {
        orca.retain_mut(|server| match server {
            McpServerSpec::Url { .. } => true,
            McpServerSpec::Stdio {
                name, command, env, ..
            } => {
                if Path::new(command.as_str()).is_absolute() {
                    return true;
                }
                // The server's own environment over the harness's.
                let mut search_env: BTreeMap<String, String> = ctx.env.clone();
                search_env.extend(
                    env.iter()
                        .map(|pair| (pair.name.clone(), pair.value.clone())),
                );
                match resolve_command(command, &search_env, ctx.cwd, home, ctx.preset) {
                    Some(path) => {
                        *command = path.to_string_lossy().into_owned();
                        true
                    }
                    None => {
                        tracing::warn!(
                            target: "acp_mcp",
                            "MCP server \"{name}\" left out: command \"{command}\" not found"
                        );
                        false
                    }
                }
            }
        });
    }
    // As given, before the harness's own are added.
    let orca_server_names: Vec<String> = orca
        .iter()
        .map(|server| server.name().to_string())
        .collect();
    let tools_key = if own_read {
        Some(mcp_server_set_key(host, &orca).await?)
    } else {
        None
    };
    // The harness's own beside Autonomics's, Autonomics's winning a shared name.
    let own_kept: Vec<McpServerSpec> = own
        .into_iter()
        .filter(|server| !orca_names.contains(server.name()))
        .collect();
    orca.extend(own_kept);
    let mut env_remove = Vec::new();
    if policy.direct_bridged_mcp {
        env.insert(DIRECT_MCP_AGENT_ENV.to_string(), ctx.preset.to_string());
    } else {
        env_remove.push(DIRECT_MCP_AGENT_ENV.to_string());
    }
    Ok(SessionMcpDelivery {
        servers: orca,
        delivered_names: delivered.iter().cloned().collect(),
        orca_server_names,
        shadowed,
        env,
        env_remove,
        token,
        // Its launch had servers but the harness takes none: it is told why.
        tools_off: (ignores && had_offered)
            .then_some(policy.bot_tools_off)
            .flatten()
            .map(ToOwned::to_owned),
        tools_key,
        launched: LaunchedMcp {
            epoch,
            digests,
            delivered: (!ignores).then_some(delivered),
            bridged,
            suppressed,
            workspace: ctx.workspace_key.map(ToOwned::to_owned),
        },
    })
}

/// The absolute path of a stdio server's `command`: `~/` from the home folder,
/// a path with a separator relative to `base`, a bare name on the `PATH` the
/// server gets (relative entries from `base`), then Autonomics's known install
/// folders for `preset`.
fn resolve_command(
    command: &str,
    env: &BTreeMap<String, String>,
    base: &Path,
    home: &Path,
    preset: &str,
) -> Option<PathBuf> {
    let is_executable = |path: &Path| -> bool {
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
    };
    let candidate = if let Some(rest) = command.strip_prefix("~/") {
        Some(home.join(rest))
    } else if command.contains(['/', '\\']) {
        Some(PathBuf::from(command))
    } else {
        let path = env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var("PATH").ok())?;
        for dir in path.split(':') {
            let dir = PathBuf::from(dir);
            let dir = if dir.is_absolute() {
                dir
            } else {
                base.join(dir)
            };
            let found = dir.join(command);
            if is_executable(&found) {
                return Some(found);
            }
        }
        return resolve_executable_in_dirs(command, &extra_install_dirs_for_preset(Some(preset)));
    };
    let resolved = match candidate {
        Some(path) if path.is_absolute() => path,
        Some(path) => base.join(path),
        None => return None,
    };
    is_executable(&resolved).then_some(resolved)
}

/// A host-list server as the harness is given it, with nothing of Autonomics's in it.
fn spec_of(record: &HostMcpRecord) -> McpServerSpec {
    match record.definition() {
        HostServerDef::Http { name, url, .. } => McpServerSpec::Url {
            transport: "http".to_string(),
            name,
            url,
            headers: Vec::new(),
        },
        HostServerDef::Command {
            name,
            command,
            args,
            env,
            ..
        } => McpServerSpec::Stdio {
            name,
            command,
            args,
            env: env
                .iter()
                .map(|(key, value)| McpEnvPair {
                    name: key.clone(),
                    value: value.clone(),
                })
                .collect(),
        },
    }
}

/// The host-list servers a running session got that Autonomics has since removed
/// or changed, by name: the session keeps the launch's copy until it restarts.
/// Compared only once per list epoch; a list that cannot be read now is
/// compared again on the next poll.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpDrift {
    pub changes: BTreeMap<String, McpDriftKind>,
}

pub async fn host_changes(
    host: &HostMcp,
    launched: &LaunchedMcp,
    preset: &str,
    workspace_key: Option<&str>,
) -> McpDrift {
    // Its harness ignores a session's servers: no edit is its. Or it got none.
    let Some(delivered) = &launched.delivered else {
        return McpDrift::default();
    };
    if delivered.is_empty() {
        return McpDrift::default();
    }
    let epoch = host.epoch().await;
    let workspace_changed = workspace_key != launched.workspace.as_deref();
    if !workspace_changed && epoch == launched.epoch {
        return McpDrift::default();
    }
    let Ok(now) = host.servers_for_launch(preset, workspace_key).await else {
        return McpDrift::default();
    };
    let after: BTreeMap<String, String> = now
        .servers
        .iter()
        .map(|server| (server.record.name.clone(), server.digest.clone()))
        .collect();
    McpDrift {
        changes: launched
            .digests
            .iter()
            .filter(|(name, _)| delivered.contains(*name))
            .filter_map(|(name, before)| match after.get(name) {
                Some(digest) if digest == before => None,
                Some(_) => Some((name.clone(), McpDriftKind::Changed)),
                None => Some((name.clone(), McpDriftKind::Removed)),
            })
            .collect(),
    }
}

/// Whether the session's next turn must restart its harness: a server it got,
/// or would get now, changed or was added since its launch. A server its
/// harness's own config shadowed is never its to compare; an edit that is not
/// this session's moves the recorded epoch on.
pub async fn launch_tools_changed(
    host: &HostMcp,
    launched: &mut LaunchedMcp,
    preset: &str,
    workspace_key: Option<&str>,
) -> Result<bool> {
    let Some(delivered) = launched.delivered.clone() else {
        return Ok(false);
    };
    let epoch = host.epoch().await;
    let workspace_changed = workspace_key != launched.workspace.as_deref();
    if !workspace_changed && epoch == launched.epoch {
        return Ok(false);
    }
    let Ok(now) = host.servers_for_launch(preset, workspace_key).await else {
        // The list cannot be read now: the next turn compares again, so a
        // change is not lost.
        return Ok(false);
    };
    let after: BTreeMap<String, String> = now
        .servers
        .iter()
        .map(|server| (server.record.name.clone(), server.digest.clone()))
        .collect();
    let changed = touches_session(&launched.digests, &after, &delivered);
    // Not this session's: nothing to act on.
    launched.epoch = epoch;
    Ok(changed)
}

fn touches_session(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    delivered: &BTreeSet<String>,
) -> bool {
    // A server the session's own config left out is not this session's.
    let left_out = |name: &String| before.contains_key(name) && !delivered.contains(name);
    before
        .keys()
        .chain(after.keys())
        .any(|name| !left_out(name) && before.get(name) != after.get(name))
}

/// The session's servers, whether or not its harness can list its own: what its
/// next launch gets from the host's list before it runs, what it was given
/// while it runs (reported by nothing, so none reported), and what its
/// harness's own config files hold.
pub async fn session_view(
    host: &HostMcp,
    launched: Option<&LaunchedMcp>,
    ctx: &DeliveryContext<'_>,
    running: bool,
) -> Result<SessionMcpView> {
    let policy = mcp_policy(ctx.preset);
    let home = host.home_dir();
    let config = agent_own_mcp_config(
        ctx.preset,
        home,
        ctx.env,
        Some(&ctx.cwd.to_string_lossy()),
        host.state_dir(),
    );
    // OMP's own ACP mode skips its own MCP config; a session sends it the
    // servers its own files define.
    let omp_names: Vec<String> = if ctx.preset == "omp" {
        read_omp_mcp_servers(
            ctx.cwd,
            ctx.env,
            home,
            Some(crate::mcp::own_servers::OMP_TOLERATES_FAILED_MCP_SERVERS),
        )
        .iter()
        .map(|server| server.name().to_string())
        .collect()
    } else {
        Vec::new()
    };
    let base_status = if running {
        McpServerStatus::Unreported
    } else {
        McpServerStatus::NotStarted
    };
    let changes = match launched {
        Some(launched) => host_changes(host, launched, ctx.preset, ctx.workspace_key).await,
        None => McpDrift::default(),
    };
    let mut rows: Vec<SessionMcpServerRow> = Vec::new();
    // Autonomics's rows: none for a harness that takes none of its servers.
    if policy.bot_tools_off.is_none() {
        let taken: HashSet<&String> = config.names.iter().chain(omp_names.iter()).collect();
        let mut suppressed: BTreeMap<String, McpServerStatus> = launched
            .map(|launched| {
                launched
                    .suppressed
                    .iter()
                    .map(|(name, why)| {
                        let status = match why {
                            SuppressedWhy::Disabled => McpServerStatus::Disabled,
                            SuppressedWhy::Restricted => base_status,
                        };
                        (name.clone(), status)
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        let live = host
            .servers_for_launch(ctx.preset, ctx.workspace_key)
            .await
            .unwrap_or_default();
        let bridged: HashSet<String> = launched
            .map(|launched| launched.bridged.iter().cloned().collect())
            .unwrap_or_default();
        // A running harness has what it launched with; before it runs, what its
        // next launch gets: those its own config leaves to it, and those
        // bridged to it through Autonomics's entries in its own file.
        let mut names: Vec<String> = match launched
            .filter(|_| running)
            .and_then(|launched| launched.delivered.as_ref())
        {
            Some(delivered) => {
                let mut names: Vec<String> = delivered.iter().cloned().collect();
                names.extend(
                    launched
                        .map(|launched| launched.bridged.iter().cloned())
                        .unwrap_or_default(),
                );
                // Kept on from an earlier launch although switched off since.
                names.extend(
                    live.servers
                        .iter()
                        .filter(|server| {
                            !taken.contains(&server.record.name)
                                && suppressed.contains_key(&server.record.name)
                        })
                        .map(|server| server.record.name.clone()),
                );
                names
            }
            None => live
                .servers
                .iter()
                .filter(|server| {
                    !taken.contains(&server.record.name) || bridged.contains(&server.record.name)
                })
                .map(|server| server.record.name.clone())
                .collect(),
        };
        names.sort();
        names.dedup();
        // Sign-ins are read for active rows only: each one opens a sealed entry.
        let snapshot = host.vault().snapshot()?;
        for name in names {
            let entry = live
                .servers
                .iter()
                .find(|server| server.record.name == name);
            let (url, server_id, signs_in, signed_in) = match entry {
                Some(server) => {
                    let sign_in = server
                        .record
                        .credential_id
                        .as_deref()
                        .and_then(|credential| snapshot.oauth(credential));
                    (
                        server.record.url.clone(),
                        Some(server.record.id.clone()),
                        sign_in.is_some(),
                        sign_in
                            .as_ref()
                            .and_then(|entry| sign_in_status(Some(entry)))
                            .is_some_and(|status| status.state == McpSignInState::SignedIn),
                    )
                }
                None => (None, None, false, false),
            };
            let status = suppressed.remove(&name).unwrap_or({
                if signs_in && !signed_in {
                    McpServerStatus::NeedsAuth
                } else {
                    base_status
                }
            });
            rows.push(SessionMcpServerRow {
                name: name.clone(),
                status,
                source: Some("autonomics".into()),
                tool_count: None,
                error: None,
                can_sign_in: false,
                can_reconnect: false,
                can_toggle: false,
                change: changes.changes.get(&name).copied(),
                server_id,
                url,
                signs_in,
            });
        }
    }
    // The harness's own, one row per file entry; Autonomics's own bridges
    // show under Autonomics.
    let claude = McpConfigAgent::for_preset(ctx.preset) == Some(McpConfigAgent::Claude);
    for entry in &config.entries {
        if config.autonomics_owned.contains(&entry.name) {
            continue;
        }
        // Claude keeps a folder's own servers in its user file: it calls them local.
        let source = match entry.scope {
            ConfigScope::Project => "project",
            ConfigScope::User if claude && entry.project_path.is_some() => "local",
            ConfigScope::User => "user",
        };
        let status = if entry.disabled || config.folder_disabled.contains(&entry.name) {
            McpServerStatus::Disabled
        } else {
            base_status
        };
        rows.push(SessionMcpServerRow {
            name: entry.name.clone(),
            status,
            source: Some(source.into()),
            tool_count: None,
            error: None,
            can_sign_in: false,
            can_reconnect: false,
            can_toggle: false,
            change: None,
            server_id: None,
            url: None,
            signs_in: false,
        });
    }
    for name in omp_names {
        rows.push(SessionMcpServerRow {
            name,
            status: base_status,
            source: None,
            tool_count: None,
            error: None,
            can_sign_in: false,
            can_reconnect: false,
            can_toggle: false,
            change: None,
            server_id: None,
            url: None,
            signs_in: false,
        });
    }
    let restart_recommended = if !running {
        false
    } else if !changes.changes.is_empty() {
        true
    } else if let Some(launched) = launched {
        let mut copy = launched.clone();
        launch_tools_changed(host, &mut copy, ctx.preset, ctx.workspace_key)
            .await
            .unwrap_or(false)
    } else {
        false
    };
    Ok(SessionMcpView {
        session_id: ctx.session_id.to_string(),
        running,
        restart_recommended,
        ignores_session_mcp: policy.bot_tools_off.map(ToOwned::to_owned),
        changes: changes.changes,
        servers: rows,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::mcp::credentials::CredentialVault;
    use crate::mcp::oauth::AuthNeed;
    use crate::mcp::shared_process::{HostEnvironment, SharedMcpProcesses};
    use crate::mcp::types::{McpSecretRow, McpServerInput, McpWorkspaces};
    use crate::storage::AcpStorage;

    const ORIGIN: &str = "http://127.0.0.1:4100";

    struct Rig {
        _dir: tempfile::TempDir,
        host: Arc<HostMcp>,
        relay: Relay,
        home: PathBuf,
    }

    async fn rig() -> Rig {
        set_relay_origin(ORIGIN);
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let state = dir.path().join("state");
        let storage = AcpStorage::open_in_memory().await.unwrap();
        let vault = Arc::new(CredentialVault::open(&state.join("mcp")).unwrap());
        let host = HostMcp::new(Arc::new(storage), vault, state, home.clone());
        host.set_auth_probe(Some(AuthNeed::None));
        let relay = Relay::new(
            host.clone(),
            SharedMcpProcesses::new(HostEnvironment::default()),
        );
        Rig {
            host,
            relay,
            home,
            _dir: dir,
        }
    }

    fn command(name: &str, command: &str) -> McpServerInput {
        McpServerInput::Command {
            name: name.into(),
            command: command.into(),
            args: vec![],
            env: vec![],
        }
    }

    fn http_with_key(name: &str, url: &str) -> McpServerInput {
        McpServerInput::Http {
            name: name.into(),
            url: url.into(),
            headers: vec![McpSecretRow {
                key: "X-Api-Key".into(),
                value: Some("sk-live".into()),
                keep: None,
            }],
        }
    }

    fn http_plain(name: &str, url: &str) -> McpServerInput {
        McpServerInput::Http {
            name: name.into(),
            url: url.into(),
            headers: vec![],
        }
    }

    fn context<'a>(
        preset: &'a str,
        cwd: &'a Path,
        env: &'a BTreeMap<String, String>,
        session: &'a str,
    ) -> DeliveryContext<'a> {
        DeliveryContext {
            preset,
            cwd,
            env,
            workspace_key: Some("/repo"),
            version: None,
            research: false,
            remote: false,
            session_id: session,
        }
    }

    async fn view(host: &HostMcp, name: &str) -> crate::mcp::types::McpServerView {
        host.list()
            .await
            .unwrap()
            .servers
            .into_iter()
            .find(|view| view.name == name)
            .unwrap()
    }

    #[tokio::test]
    async fn a_shared_command_server_and_one_with_saved_values_go_through_the_relay() {
        let rig = rig().await;
        rig.host
            .add(
                &[command("tool", "uvx"), command("shared", "npx")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let shared = view(&rig.host, "shared").await;
        rig.host.set_shared_process(&shared.id, true).await.unwrap();
        rig.host
            .add(
                &[
                    http_with_key("linear", "https://mcp.linear.app/mcp"),
                    http_plain("open", "https://open.test/mcp"),
                ],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let env = BTreeMap::from([("PATH".to_string(), "/usr/bin".to_string())]);
        let delivery = deliver(
            &rig.host,
            &rig.relay,
            &context("codex", &cwd, &env, "session-1"),
        )
        .await
        .unwrap();
        let names: Vec<&str> = delivery
            .servers
            .iter()
            .map(|server| server.name())
            .collect();
        assert_eq!(names, vec!["shared", "linear", "tool", "open"]);
        // The shared one is a relay address with the session's token.
        let McpServerSpec::Url {
            url,
            headers,
            transport,
            ..
        } = &delivery.servers[0]
        else {
            panic!("{:?}", delivery.servers[0]);
        };
        assert_eq!(transport, "http");
        assert_eq!(url, &relay_process_url(ORIGIN, &shared.id, false));
        let token = delivery.token.clone().expect("a token was granted");
        assert_eq!(headers[0].value, format!("Bearer {token}"));
        // One with saved values: by its credential id.
        let McpServerSpec::Url { url, .. } = &delivery.servers[1] else {
            panic!();
        };
        let credential = rig
            .host
            .record(&view(&rig.host, "linear").await.id)
            .await
            .unwrap()
            .credential_id
            .unwrap();
        assert_eq!(url, &relay_server_url(ORIGIN, &credential, false));
        // Plain command and plain HTTP travel directly.
        let McpServerSpec::Stdio { command, .. } = &delivery.servers[2] else {
            panic!();
        };
        assert_eq!(command, "uvx");
        let McpServerSpec::Url { url, headers, .. } = &delivery.servers[3] else {
            panic!();
        };
        assert_eq!(url, "https://open.test/mcp");
        assert!(headers.is_empty());
        // The token opens exactly those two relayed targets and nothing else.
        assert!(
            rig.relay
                .grants
                .allows(&token, &RelayTarget::Process(shared.id.clone()))
                .await
        );
        assert!(
            rig.relay
                .grants
                .allows(&token, &RelayTarget::Credential(credential.clone()))
                .await
        );
        assert!(
            !rig.relay
                .grants
                .allows(&token, &RelayTarget::Builtin(BUILTIN_RESEARCH.to_string()))
                .await
        );
        assert!(
            !rig.relay
                .grants
                .allows("forged", &RelayTarget::Process(shared.id.clone()))
                .await
        );
        // The harness must reach loopback directly.
        assert!(delivery.env["NO_PROXY"].contains("127.0.0.1"));
        assert!(
            delivery.env["NO_PROXY"].contains("localhost")
                && delivery.env["no_proxy"].contains("::1")
        );
        assert!(
            !delivery.env.contains_key("PATH"),
            "only what changes is added"
        );
        assert_eq!(delivery.env_remove, vec![DIRECT_MCP_AGENT_ENV]);
        assert!(delivery.tools_key.is_some());
        assert_eq!(
            delivery.delivered_names,
            vec!["linear", "open", "shared", "tool"]
        );
        assert!(delivery.shadowed.is_empty());
        assert_eq!(delivery.launched.epoch, rig.host.epoch().await);
        assert_eq!(
            delivery.launched.delivered,
            Some(BTreeSet::from([
                "linear".to_string(),
                "open".to_string(),
                "shared".to_string(),
                "tool".to_string(),
            ]))
        );
        // A later launch of the same session keeps its token.
        let again = deliver(
            &rig.host,
            &rig.relay,
            &context("codex", &cwd, &env, "session-1"),
        )
        .await
        .unwrap();
        assert_eq!(again.token.as_deref(), Some(token.as_str()));
    }

    #[tokio::test]
    async fn the_research_mcp_is_relays_builtin_and_claude_names_the_token_by_its_variable() {
        let rig = rig().await;
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let env = BTreeMap::new();
        let mut ctx = context("claude-code", &cwd, &env, "session-1");
        ctx.research = true;
        let delivery = deliver(&rig.host, &rig.relay, &ctx).await.unwrap();
        let [
            McpServerSpec::Url {
                name, url, headers, ..
            },
        ] = delivery.servers.as_slice()
        else {
            panic!("{:?}", delivery.servers);
        };
        assert_eq!(name, "autonomics");
        assert_eq!(url, &relay_builtin_url(ORIGIN, BUILTIN_RESEARCH, false));
        // Claude expands `${VAR}` in a server's headers.
        assert_eq!(headers[0].value, "Bearer ${AUTONOMICS_MCP_TOKEN}");
        let token = delivery.token.clone().unwrap();
        assert_eq!(delivery.env["AUTONOMICS_MCP_TOKEN"], token);
        assert!(
            rig.relay
                .grants
                .allows(&token, &RelayTarget::Builtin(BUILTIN_RESEARCH.to_string()))
                .await
        );
        assert_eq!(delivery.orca_server_names, vec!["autonomics".to_string()]);
        assert!(
            delivery.delivered_names.is_empty(),
            "the research MCP is not the host list's"
        );
        // Antigravity's is normalized and scoped.
        let mut ctx = context("antigravity", &cwd, &env, "session-2");
        ctx.research = true;
        let delivery = deliver(&rig.host, &rig.relay, &ctx).await.unwrap();
        let McpServerSpec::Url { url, .. } = &delivery.servers[0] else {
            panic!();
        };
        assert!(url.ends_with("?normalize=array-items"));
        assert!(delivery.servers[0].name().starts_with("autonomics_"));
        assert_eq!(delivery.env[DIRECT_MCP_AGENT_ENV], "antigravity");
        assert!(delivery.env_remove.is_empty());
    }

    #[tokio::test]
    async fn the_harness_own_server_of_the_same_name_wins_and_its_edits_never_trigger_drift() {
        let rig = rig().await;
        // Codex's own config already has `linear`.
        std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
        std::fs::write(
            rig.home.join(".codex").join("config.toml"),
            "[mcp_servers.linear]\ncommand = \"npx\"\n",
        )
        .unwrap();
        rig.host
            .add(
                &[command("linear", "uvx"), command("other", "uvx")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let env = BTreeMap::new();
        let delivery = deliver(
            &rig.host,
            &rig.relay,
            &context("codex", &cwd, &env, "session-1"),
        )
        .await
        .unwrap();
        assert_eq!(delivery.shadowed, vec!["linear"]);
        assert_eq!(delivery.delivered_names, vec!["other"]);
        assert!(
            delivery
                .servers
                .iter()
                .all(|server| server.name() != "linear"),
            "Codex reads its own config.toml, so host linear is omitted"
        );
        // Editing the shadowed server does not trigger drift or restart for this session.
        let mut launched = delivery.launched.clone();
        let linear_id = view(&rig.host, "linear").await.id;
        rig.host.set_enabled(&linear_id, false).await.unwrap();
        assert!(
            !launch_tools_changed(&rig.host, &mut launched, "codex", Some("/repo"))
                .await
                .unwrap()
        );
        assert!(
            host_changes(&rig.host, &delivery.launched, "codex", Some("/repo"))
                .await
                .changes
                .is_empty()
        );
        // Editing the delivered server DOES trigger drift and restart.
        let other_id = view(&rig.host, "other").await.id;
        let version = rig.host.details(&other_id).await.unwrap().version;
        rig.host
            .update(&other_id, &version, &command("other", "pnpm"))
            .await
            .unwrap();
        assert_eq!(
            host_changes(&rig.host, &delivery.launched, "codex", Some("/repo"))
                .await
                .changes
                .get("other"),
            Some(&McpDriftKind::Changed)
        );
        assert!(
            launch_tools_changed(&rig.host, &mut launched, "codex", Some("/repo"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_harness_that_takes_no_servers_is_told_why_and_sends_none() {
        let rig = rig().await;
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let env = BTreeMap::new();
        // With no servers offered, tools_off is None.
        let empty = deliver(
            &rig.host,
            &rig.relay,
            &context("cline", &cwd, &env, "session-0"),
        )
        .await
        .unwrap();
        assert!(empty.tools_off.is_none());
        assert_eq!(empty.launched.delivered, None);

        rig.host
            .add(
                &[
                    command("tool", "uvx"),
                    http_with_key("linear", "https://mcp.linear.app/mcp"),
                ],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let mut ctx = context("cline", &cwd, &env, "session-1");
        ctx.research = true;
        let delivery = deliver(&rig.host, &rig.relay, &ctx).await.unwrap();
        assert!(delivery.servers.is_empty(), "not even the research MCP");
        assert_eq!(
            delivery.tools_off.as_deref(),
            Some("Cline doesn't load the tools Autonomics passes to its chats")
        );
        assert!(delivery.token.is_none());
        assert!(delivery.env.is_empty());
        assert_eq!(delivery.launched.delivered, None);
        // An edit to the list is never this session's.
        let mut launched = delivery.launched.clone();
        rig.host
            .set_enabled(&view(&rig.host, "tool").await.id, false)
            .await
            .unwrap();
        assert!(
            !launch_tools_changed(&rig.host, &mut launched, "cline", Some("/repo"))
                .await
                .unwrap()
        );
        let view = session_view(&rig.host, Some(&launched), &ctx, true)
            .await
            .unwrap();
        assert!(view.servers.is_empty());
        assert_eq!(
            view.ignores_session_mcp.as_deref(),
            Some("Cline doesn't load the tools Autonomics passes to its chats")
        );
        assert!(!view.restart_recommended);
    }

    #[tokio::test]
    async fn a_harness_that_refuses_relative_commands_gets_paths() {
        let rig = rig().await;
        std::fs::create_dir_all(rig.home.join("bin")).unwrap();
        let found = rig.home.join("bin").join("found-mcp-xyz");
        std::fs::write(&found, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&found, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        rig.host
            .add(
                &[
                    command("sh", "sh"),
                    command("found", "found-mcp-xyz"),
                    command("missing", "missing-mcp-xyz-9999"),
                ],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        // The harness's PATH is searched (relative entries from its folder).
        let env = BTreeMap::from([(
            "PATH".to_string(),
            format!("{}", rig.home.join("bin").display()),
        )]);
        let delivery = deliver(
            &rig.host,
            &rig.relay,
            &context("dsh", &cwd, &env, "session-1"),
        )
        .await
        .unwrap();
        let commands: BTreeMap<String, String> = delivery
            .servers
            .iter()
            .filter_map(|server| match server {
                McpServerSpec::Stdio { name, command, .. } => Some((name.clone(), command.clone())),
                _ => None,
            })
            .collect();
        assert!(Path::new(&commands["sh"]).is_absolute());
        assert_eq!(commands["found"], found.to_string_lossy());
        // One nothing finds is left out, so the session still starts.
        assert!(!commands.contains_key("missing"));
    }

    #[tokio::test]
    async fn drift_and_session_view_track_removed_changed_and_added_servers() {
        let rig = rig().await;
        rig.host
            .add(
                &[command("alpha", "uvx"), command("beta", "npx")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let env = BTreeMap::new();
        let ctx = context("codex", &cwd, &env, "session-1");
        let delivery = deliver(&rig.host, &rig.relay, &ctx).await.unwrap();
        let before_view = session_view(&rig.host, Some(&delivery.launched), &ctx, true)
            .await
            .unwrap();
        assert!(!before_view.restart_recommended);
        assert_eq!(before_view.servers.len(), 2);
        assert!(
            before_view
                .servers
                .iter()
                .all(|row| row.status == McpServerStatus::Unreported)
        );

        // Remove `alpha`, add `gamma` (restricted to `/repo`).
        let alpha_id = view(&rig.host, "alpha").await.id;
        rig.host.remove(&alpha_id).await.unwrap();
        rig.host
            .add(
                &[command("gamma", "uvx")],
                true,
                Some(McpWorkspaces {
                    later: false,
                    on: vec!["/repo".to_string()],
                    off: vec![],
                }),
                vec![],
            )
            .await
            .unwrap();
        let drift = host_changes(&rig.host, &delivery.launched, "codex", Some("/repo")).await;
        assert_eq!(drift.changes.get("alpha"), Some(&McpDriftKind::Removed));
        assert!(!drift.changes.contains_key("beta"));

        let after_view = session_view(&rig.host, Some(&delivery.launched), &ctx, true)
            .await
            .unwrap();
        assert!(after_view.restart_recommended);
        let alpha_row = after_view
            .servers
            .iter()
            .find(|row| row.name == "alpha")
            .unwrap();
        assert_eq!(alpha_row.change, Some(McpDriftKind::Removed));

        // Changing workspace key also flags restart.
        let mut launched = delivery.launched.clone();
        assert!(
            launch_tools_changed(&rig.host, &mut launched, "codex", Some("/other-repo"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn freehand_shadows_global_mcp_servers_including_autonomics() {
        let rig = rig().await;
        rig.host
            .add(
                &[command("alpha", "uvx"), command("beta", "npx")],
                true,
                None,
                vec![],
            )
            .await
            .unwrap();
        let freehand_dir = rig.home.join(".freehand");
        std::fs::create_dir_all(&freehand_dir).unwrap();
        std::fs::write(
            freehand_dir.join("config.json"),
            r#"{"mcp_servers":{"alpha":{"command":"echo","args":["local"]},"autonomics":{"url":"http://127.0.0.1:9999/mcp"}}}"#,
        )
        .unwrap();
        let cwd = rig.home.join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let env = BTreeMap::new();
        let mut ctx = context("freehand", &cwd, &env, "session-fh");
        ctx.research = true;
        let delivery = deliver(&rig.host, &rig.relay, &ctx).await.unwrap();
        let delivered_names: Vec<&str> = delivery.servers.iter().map(|s| s.name()).collect();
        assert_eq!(delivered_names, vec!["beta"]);
        assert!(delivery.shadowed.contains(&"alpha".to_string()));
        assert!(delivery.shadowed.contains(&"autonomics".to_string()));
    }
}
