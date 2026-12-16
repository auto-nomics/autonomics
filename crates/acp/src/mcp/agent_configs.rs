//! Read-only: the MCP servers each harness loads from its own config, and
//! the "In your agents" list that merges them across harnesses by name and
//! URL or command.
//!
//! A server from Autonomics's list must not take a name the harness's own
//! files already use: Codex merges the two entries, and others replace or
//! shadow one with the other. Every name the files hold is taken, even one
//! whose entry Autonomics cannot read. This ports Orca's
//! `mcp-servers/agent-configs/agent-mcp-config-locations.ts` and
//! `agent-mcp-config-read.ts`, `agent-own-mcp-server-names.ts`, and
//! `shared/mcp/agent-mcp-config-entry.ts` and `agent-mcp-bridge-entry.ts`.
//!
//! Everything here reads files synchronously and never writes; call it off
//! the runtime thread.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::Digest;

use crate::mcp::config_file::read_agent_config_text;
use crate::mcp::file_entry::{INSTANCE_ENV, host_server_name_of_entry};
use crate::mcp::types::{
    DiscoveredMcpServer, HostServerDef, McpTransport, is_mcp_server_name, validate_server_def,
};

/// The harnesses whose own MCP config Autonomics reads, in the order merged
/// rows name them (Orca `MCP_CONFIG_AGENTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum McpConfigAgent {
    Claude,
    Codex,
    Opencode,
    Gemini,
    Copilot,
    Pi,
    Grok,
    Cursor,
    Droid,
    Amp,
    Antigravity,
    Freehand,
}

pub const MCP_CONFIG_AGENTS: [McpConfigAgent; 12] = [
    McpConfigAgent::Claude,
    McpConfigAgent::Codex,
    McpConfigAgent::Opencode,
    McpConfigAgent::Gemini,
    McpConfigAgent::Copilot,
    McpConfigAgent::Pi,
    McpConfigAgent::Grok,
    McpConfigAgent::Cursor,
    McpConfigAgent::Droid,
    McpConfigAgent::Amp,
    McpConfigAgent::Antigravity,
    McpConfigAgent::Freehand,
];

impl McpConfigAgent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Gemini => "gemini",
            Self::Copilot => "copilot",
            Self::Pi => "pi",
            Self::Grok => "grok",
            Self::Cursor => "cursor",
            Self::Droid => "droid",
            Self::Amp => "amp",
            Self::Antigravity => "antigravity",
            Self::Freehand => "freehand",
        }
    }

    /// The harness whose config files a preset's sessions read: a preset that
    /// is another's files (`opencode2` → `opencode`; the Claude adapter
    /// `claude-code` → Claude) reads those.
    pub fn for_preset(preset: &str) -> Option<Self> {
        let agent = match preset {
            "opencode2" => "opencode",
            "claude-code" => "claude",
            other => other,
        };
        MCP_CONFIG_AGENTS
            .iter()
            .copied()
            .find(|candidate| candidate.as_str() == agent)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFormat {
    Json,
    Toml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigScope {
    /// A file in the user's home.
    User,
    /// A file in the project: shared with the team, so Autonomics never moves
    /// servers out of it.
    Project,
}

/// One config file that may hold MCP servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpConfigLocation {
    pub agent: McpConfigAgent,
    pub path: PathBuf,
    pub format: ConfigFormat,
    pub scope: ConfigScope,
}

/// Where a harness's files are on this host.
#[derive(Debug, Clone, Copy)]
pub struct AgentMcpConfigContext<'a> {
    pub home_dir: &'a Path,
    /// The environment the harness runs with (a session's launch environment
    /// when known): a harness's own config folder may be relocated by it.
    pub env: &'a BTreeMap<String, String>,
}

fn env_dir(env: &BTreeMap<String, String>, name: &str) -> Option<String> {
    env.get(name)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn format_of(agent: McpConfigAgent) -> ConfigFormat {
    match agent {
        McpConfigAgent::Codex | McpConfigAgent::Grok => ConfigFormat::Toml,
        _ => ConfigFormat::Json,
    }
}

/// Codex's own home: a `CODEX_HOME` the user set, else `~/.codex`.
pub fn codex_source_home(context: &AgentMcpConfigContext<'_>) -> PathBuf {
    env_dir(context.env, "CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| context.home_dir.join(".codex"))
}

fn xdg_config_home(context: &AgentMcpConfigContext<'_>) -> PathBuf {
    env_dir(context.env, "XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| context.home_dir.join(".config"))
}

/// Claude's global config file: `$CLAUDE_CONFIG_DIR/.claude.json`, else `~/.claude.json`.
pub fn claude_global_config_file(context: &AgentMcpConfigContext<'_>) -> PathBuf {
    match env_dir(context.env, "CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir).join(".claude.json"),
        None => context.home_dir.join(".claude.json"),
    }
}

fn user_files(agent: McpConfigAgent, context: &AgentMcpConfigContext<'_>) -> Vec<PathBuf> {
    let home = context.home_dir;
    match agent {
        McpConfigAgent::Claude => vec![claude_global_config_file(context)],
        McpConfigAgent::Codex => vec![codex_source_home(context).join("config.toml")],
        McpConfigAgent::Opencode => {
            let dir = env_dir(context.env, "OPENCODE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| xdg_config_home(context).join("opencode"));
            let mut files = vec![dir.join("opencode.json"), dir.join("opencode.jsonc")];
            files.extend(env_dir(context.env, "OPENCODE_CONFIG").map(PathBuf::from));
            files
        }
        McpConfigAgent::Gemini => vec![home.join(".gemini").join("settings.json")],
        McpConfigAgent::Copilot => vec![
            env_dir(context.env, "COPILOT_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".copilot"))
                .join("mcp-config.json"),
        ],
        McpConfigAgent::Pi => vec![
            env_dir(context.env, "PI_CODING_AGENT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".pi").join("agent"))
                .join("mcp.json"),
        ],
        McpConfigAgent::Grok => vec![
            env_dir(context.env, "GROK_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".grok"))
                .join("config.toml"),
        ],
        McpConfigAgent::Cursor => vec![
            env_dir(context.env, "CURSOR_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".cursor"))
                .join("mcp.json"),
        ],
        McpConfigAgent::Droid => vec![
            env_dir(context.env, "FACTORY_HOME_OVERRIDE")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.to_path_buf())
                .join(".factory")
                .join("mcp.json"),
        ],
        McpConfigAgent::Amp => vec![xdg_config_home(context).join("amp").join("settings.json")],
        // agy ignores `GEMINI_HOME`; Autonomics launches it on the user's own home.
        McpConfigAgent::Antigravity => {
            vec![home.join(".gemini").join("config").join("mcp_config.json")]
        }
        // Freehand stores global MCP servers under `mcp_servers` in `$FREEHAND_HOME/config.json`.
        McpConfigAgent::Freehand => vec![
            env_dir(context.env, "FREEHAND_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".freehand"))
                .join("config.json"),
        ],
    }
}

fn project_files(agent: McpConfigAgent, project: &Path) -> Vec<PathBuf> {
    match agent {
        McpConfigAgent::Claude => vec![project.join(".mcp.json")],
        McpConfigAgent::Codex => vec![project.join(".codex").join("config.toml")],
        McpConfigAgent::Opencode => ["opencode.json", "opencode.jsonc"]
            .into_iter()
            .flat_map(|name| [project.join(name), project.join(".opencode").join(name)])
            .collect(),
        McpConfigAgent::Gemini => vec![project.join(".gemini").join("settings.json")],
        McpConfigAgent::Pi => vec![project.join(".pi").join("mcp.json")],
        McpConfigAgent::Grok => vec![project.join(".grok").join("config.toml")],
        McpConfigAgent::Cursor => vec![project.join(".cursor").join("mcp.json")],
        McpConfigAgent::Droid => vec![project.join(".factory").join("mcp.json")],
        McpConfigAgent::Copilot
        | McpConfigAgent::Amp
        | McpConfigAgent::Antigravity
        | McpConfigAgent::Freehand => Vec::new(),
    }
}

/// The harness's files in `project`'s repo only.
pub fn agent_mcp_project_config_locations(
    agent: McpConfigAgent,
    project: &Path,
) -> Vec<AgentMcpConfigLocation> {
    project_files(agent, project)
        .into_iter()
        .map(|path| AgentMcpConfigLocation {
            agent,
            path,
            format: format_of(agent),
            scope: ConfigScope::Project,
        })
        .collect()
}

/// The harness's user files, plus its files in `project` when one is given.
pub fn agent_mcp_config_locations(
    agent: McpConfigAgent,
    context: &AgentMcpConfigContext<'_>,
    project: Option<&Path>,
) -> Vec<AgentMcpConfigLocation> {
    let format = format_of(agent);
    user_files(agent, context)
        .into_iter()
        .map(|path| AgentMcpConfigLocation {
            agent,
            path,
            format,
            scope: ConfigScope::User,
        })
        .chain(
            project
                .map(|project| agent_mcp_project_config_locations(agent, project))
                .unwrap_or_default(),
        )
        .collect()
}

/// How a config file spells one server entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMcpDialect {
    /// The `mcpServers` family (Claude Code, Cursor, Copilot, Droid, Amp).
    McpJson,
    /// `mcp-json` as pasted from any client's docs, also in Cline's and
    /// Python clients' spellings (`streamableHttp`, per-tool `autoApprove`).
    PastedJson,
    /// Pi's `mcpServers`, which also expands leading `!command` values.
    PiJson,
    /// Like `mcp-json`, but a bare `url` is SSE and `httpUrl` is streamable HTTP.
    Gemini,
    /// OpenCode's `type: local|remote`, the command as one array, `environment`.
    OpencodeV1,
    OpencodeV2,
    /// Codex's and Grok's `[mcp_servers.<name>]` tables.
    CodexToml,
    GrokToml,
}

/// The file's parsed top level, or `None` when it does not parse as its format.
/// An empty file (agy leaves one) holds no servers.
pub fn parse_agent_mcp_config_text(text: &str, format: ConfigFormat) -> Option<Map<String, Value>> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    match format {
        ConfigFormat::Toml => {
            let parsed: toml::Value = toml::from_str(body).ok()?;
            object_of(toml_to_json(parsed))
        }
        ConfigFormat::Json => object_of(crate::jsonc::parse_jsonc(body).ok()?),
    }
}

fn object_of(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn toml_to_json(value: toml::Value) -> Value {
    match value {
        toml::Value::String(text) => Value::String(text),
        toml::Value::Integer(number) => Value::from(number),
        toml::Value::Float(number) => Value::from(number),
        toml::Value::Boolean(flag) => Value::Bool(flag),
        toml::Value::Datetime(when) => Value::String(when.to_string()),
        toml::Value::Array(items) => Value::Array(items.into_iter().map(toml_to_json).collect()),
        toml::Value::Table(table) => Value::Object(
            table
                .into_iter()
                .map(|(key, value)| (key, toml_to_json(value)))
                .collect(),
        ),
    }
}

pub fn value_at_key_path<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut value = root;
    // No copy per step: Claude's projects map holds one entry per folder it
    // ever opened.
    for segment in path {
        value = value.as_object()?.get(segment)?;
    }
    Some(value)
}

/// Where in a parsed file the servers sit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpServerBlock {
    /// The key path of the object holding the servers, by name.
    pub path: Vec<String>,
    pub dialect: AgentMcpDialect,
    /// Claude's per-project (local scope) servers in its user file.
    pub project_path: Option<String>,
    /// Names the harness keeps switched off here (Claude's `/mcp disable`
    /// list, Grok's file-wide one).
    pub disabled_names: HashSet<String>,
    /// Names with tool limits kept outside the entry (Grok's `disabled_mcp_tools`):
    /// never imported.
    pub restricted_names: HashSet<String>,
}

fn server_block(path: &[&str], dialect: AgentMcpDialect) -> AgentMcpServerBlock {
    AgentMcpServerBlock {
        path: path.iter().map(|s| (*s).to_string()).collect(),
        dialect,
        project_path: None,
        disabled_names: HashSet::new(),
        restricted_names: HashSet::new(),
    }
}

fn name_set(value: Option<&Value>) -> HashSet<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Where in a parsed file the servers sit; Claude's user file holds one block
/// per project too.
pub fn agent_mcp_server_blocks(
    location: &AgentMcpConfigLocation,
    parsed: &Map<String, Value>,
    skip_project: &dyn Fn(&str) -> bool,
) -> Vec<AgentMcpServerBlock> {
    match location.agent {
        McpConfigAgent::Claude => {
            let user = server_block(&["mcpServers"], AgentMcpDialect::McpJson);
            if location.scope == ConfigScope::Project {
                return vec![user];
            }
            let mut blocks = vec![user];
            for (project_path, project) in parsed
                .get("projects")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                if skip_project(project_path) {
                    continue;
                }
                blocks.push(AgentMcpServerBlock {
                    path: vec!["projects".into(), project_path.clone(), "mcpServers".into()],
                    dialect: AgentMcpDialect::McpJson,
                    project_path: Some(project_path.clone()),
                    disabled_names: name_set(project.get("disabledMcpServers")),
                    restricted_names: HashSet::new(),
                });
            }
            blocks
        }
        McpConfigAgent::Codex => vec![server_block(&["mcp_servers"], AgentMcpDialect::CodexToml)],
        McpConfigAgent::Grok => vec![AgentMcpServerBlock {
            disabled_names: name_set(parsed.get("disabled_mcp_servers")),
            restricted_names: parsed
                .get("disabled_mcp_tools")
                .and_then(Value::as_object)
                .map(|table| table.keys().cloned().collect())
                .unwrap_or_default(),
            ..server_block(&["mcp_servers"], AgentMcpDialect::GrokToml)
        }],
        McpConfigAgent::Gemini => vec![server_block(&["mcpServers"], AgentMcpDialect::Gemini)],
        McpConfigAgent::Opencode => {
            // 2.x nests servers under `mcp.servers`; 1.x keys them straight
            // under `mcp`, where a 1.x server named "servers" still carries
            // its own `type`.
            let servers = parsed.get("mcp").and_then(|mcp| mcp.get("servers"));
            let nested = servers
                .is_some_and(|servers| servers.get("type").is_none_or(|kind| !kind.is_string()));
            if nested {
                vec![server_block(
                    &["mcp", "servers"],
                    AgentMcpDialect::OpencodeV2,
                )]
            } else {
                vec![server_block(&["mcp"], AgentMcpDialect::OpencodeV1)]
            }
        }
        McpConfigAgent::Amp => vec![server_block(
            &["amp", "mcpServers"],
            AgentMcpDialect::McpJson,
        )],
        McpConfigAgent::Pi => vec![server_block(&["mcpServers"], AgentMcpDialect::PiJson)],
        McpConfigAgent::Copilot | McpConfigAgent::Cursor | McpConfigAgent::Droid => {
            vec![server_block(&["mcpServers"], AgentMcpDialect::McpJson)]
        }
        McpConfigAgent::Antigravity => {
            vec![server_block(&["mcpServers"], AgentMcpDialect::McpJson)]
        }
        McpConfigAgent::Freehand => {
            vec![server_block(&["mcp_servers"], AgentMcpDialect::McpJson)]
        }
    }
}

// ─── One entry as its dialect spells it ────────────────────────────────────

const MCP_JSON_HARMLESS_KEYS: &[&str] = &[
    "type",
    "transport",
    "enabled",
    "disabled",
    "timeout",
    "description",
];
const MCP_JSON_READ_KEYS: &[&str] = &[
    "command",
    "args",
    "env",
    "url",
    "httpUrl",
    "serverUrl",
    "headers",
];
const PER_TOOL_APPROVAL_KEYS: &[&str] = &["autoApprove", "alwaysAllow"];

/// Keys each dialect may hold beside the ones read into a server. Anything
/// else (tool filters, OAuth clients, token files, working folders, exposure)
/// changes what the server does, so the entry stays in its agent rather than
/// being moved without them.
fn harmless_keys(dialect: AgentMcpDialect) -> &'static [&'static str] {
    match dialect {
        AgentMcpDialect::McpJson | AgentMcpDialect::PiJson => MCP_JSON_HARMLESS_KEYS,
        AgentMcpDialect::PastedJson => &[
            "type",
            "transport",
            "enabled",
            "disabled",
            "timeout",
            "description",
            "autoApprove",
            "alwaysAllow",
        ],
        AgentMcpDialect::Gemini => &["type", "timeout", "description", "trust"],
        AgentMcpDialect::OpencodeV1 => &["type", "enabled", "timeout"],
        AgentMcpDialect::OpencodeV2 => &["type", "disabled", "timeout"],
        AgentMcpDialect::CodexToml => &[
            "enabled",
            "startup_timeout_sec",
            "startup_timeout_ms",
            "tool_timeout_sec",
        ],
        AgentMcpDialect::GrokToml => &[
            "type",
            "enabled",
            "startup_timeout_sec",
            "tool_timeout_sec",
            "tool_timeouts",
        ],
    }
}

fn read_keys(dialect: AgentMcpDialect) -> &'static [&'static str] {
    match dialect {
        AgentMcpDialect::McpJson | AgentMcpDialect::PastedJson | AgentMcpDialect::PiJson => {
            MCP_JSON_READ_KEYS
        }
        AgentMcpDialect::Gemini => &["command", "args", "env", "url", "httpUrl", "headers"],
        AgentMcpDialect::OpencodeV1 | AgentMcpDialect::OpencodeV2 => {
            &["command", "environment", "url", "headers"]
        }
        AgentMcpDialect::CodexToml => &["command", "args", "env", "url", "http_headers"],
        AgentMcpDialect::GrokToml => &["command", "args", "env", "url", "headers"],
    }
}

/// The fields of one entry that become a server.
enum ServerFields {
    Remote {
        url: String,
        headers: BTreeMap<String, String>,
    },
    Command {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
}

impl ServerFields {
    fn into_def(self, config_name: &str) -> HostServerDef {
        match self {
            Self::Remote { url, headers } => HostServerDef::Http {
                name: mcp_server_name_from_config_name(config_name, &url),
                url,
                headers,
                credential: None,
            },
            Self::Command { command, args, env } => HostServerDef::Command {
                name: mcp_server_name_from_config_name(
                    config_name,
                    &std::iter::once(command.as_str())
                        .chain(args.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                command,
                args,
                env,
            },
        }
    }

    /// Every value the harness may fill in from its environment or a command.
    fn values(&self) -> Vec<&str> {
        match self {
            Self::Remote { url, headers } => {
                let mut values = vec![url.as_str()];
                values.extend(headers.values().map(String::as_str));
                values
            }
            Self::Command { command, args, env } => {
                let mut values = vec![command.as_str()];
                values.extend(args.iter().map(String::as_str));
                values.extend(env.values().map(String::as_str));
                values
            }
        }
    }
}

/// A string map: absent, a bad value, or the map itself.
type StringMap = Result<Option<BTreeMap<String, String>>, ()>;

fn string_map(value: Option<&Value>) -> StringMap {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(entries)) => {
            let mut out = BTreeMap::new();
            for (key, item) in entries {
                let Some(text) = item.as_str() else {
                    return Err(());
                };
                out.insert(key.clone(), text.to_string());
            }
            Ok((!out.is_empty()).then_some(out))
        }
        Some(_) => Err(()),
    }
}

fn string_list(value: Option<&Value>) -> Result<Vec<String>, ()> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => Ok(items
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect()),
        _ => Err(()),
    }
}

fn remote_fields(url: Option<&Value>, headers: Option<&Value>) -> Option<ServerFields> {
    let url = url?.as_str()?;
    let headers = string_map(headers).ok()?.unwrap_or_default();
    Some(ServerFields::Remote {
        url: url.to_string(),
        headers,
    })
}

fn command_fields(
    command: Option<&Value>,
    args: Option<&Value>,
    env: Option<&Value>,
) -> Option<ServerFields> {
    let command = command?.as_str()?;
    let args = string_list(args).ok()?;
    let env = string_map(env).ok()?.unwrap_or_default();
    Some(ServerFields::Command {
        command: command.to_string(),
        args,
        env,
    })
}

/// Values the harness fills in from its environment or a command when it
/// starts: `${VAR}` (Claude, Cursor's `${env:VAR}`, Pi), OpenCode's
/// `{env:VAR}` / `{file:path}`, Gemini's `$VAR`, Pi's `!command`.
fn substitutes(value: &str, dialect: AgentMcpDialect) -> bool {
    let braced = |open: &str| {
        value
            .match_indices(open)
            .any(|(at, open)| value[at + open.len()..].contains('}'))
    };
    braced("${")
        || braced("{env:")
        || braced("{file:")
        || (dialect == AgentMcpDialect::Gemini
            && value.match_indices('$').any(|(at, _)| {
                value[at + 1..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
            }))
        || (dialect == AgentMcpDialect::PiJson && value.starts_with('!'))
}

/// Only pasted configs read other clients' spellings; agent files keep their
/// agents' documented ones.
fn is_streamable_http(kind: Option<&Value>, dialect: AgentMcpDialect) -> bool {
    let Some(kind) = kind.and_then(Value::as_str) else {
        return true;
    };
    kind == "http"
        || kind == "streamable-http"
        || (dialect == AgentMcpDialect::PastedJson
            && (kind == "streamableHttp" || kind == "streamable_http"))
}

fn kind_is(kind: Option<&Value>, kinds: &[&str]) -> bool {
    kind.and_then(Value::as_str)
        .is_some_and(|kind| kinds.contains(&kind))
}

fn mcp_json_fields(entry: &Map<String, Value>, dialect: AgentMcpDialect) -> Option<ServerFields> {
    let kind = entry.get("type").or_else(|| entry.get("transport"));
    if let Some(command) = entry.get("command").filter(|value| value.is_string()) {
        // `local` is Copilot's name for stdio.
        return if kind.is_none() || kind_is(kind, &["stdio", "local"]) {
            command_fields(Some(command), entry.get("args"), entry.get("env"))
        } else {
            None
        };
    }
    if let Some(http_url) = entry.get("httpUrl").filter(|value| !value.is_null()) {
        // Untyped `httpUrl` keeps Gemini's precedence over `url` (pasted
        // Gemini configs). Outside Gemini, a typed entry that also has `url`
        // is left in its agent, which would connect to that url.
        let reads_http_url = kind.is_none()
            || (is_streamable_http(kind, dialect)
                && (dialect == AgentMcpDialect::Gemini
                    || entry.get("url").or(entry.get("serverUrl")).is_none()));
        return reads_http_url
            .then(|| remote_fields(Some(http_url), entry.get("headers")))
            .flatten();
    }
    // Gemini reads a bare `url` as SSE; Autonomics's servers speak streamable
    // HTTP only.
    if dialect == AgentMcpDialect::Gemini && !kind_is(kind, &["http"]) {
        return None;
    }
    // Cline and Roo/Kilo, whose configs carry per-tool approvals, also read a
    // bare `url` as SSE.
    if dialect == AgentMcpDialect::PastedJson
        && kind.is_none()
        && PER_TOOL_APPROVAL_KEYS
            .iter()
            .any(|key| entry.contains_key(*key))
    {
        return None;
    }
    if !is_streamable_http(kind, dialect) {
        return None;
    }
    remote_fields(
        entry.get("url").or(entry.get("serverUrl")),
        entry.get("headers"),
    )
}

fn open_code_fields(entry: &Map<String, Value>) -> Option<ServerFields> {
    if kind_is(entry.get("type"), &["remote"]) {
        return remote_fields(entry.get("url"), entry.get("headers"));
    }
    let command = string_list(entry.get("command")).ok()?;
    if !kind_is(entry.get("type"), &["local"]) || command.is_empty() {
        return None;
    }
    let mut parts = command.into_iter();
    let program = parts.next()?;
    let args: Vec<String> = parts.collect();
    let env = string_map(entry.get("environment"))
        .ok()?
        .unwrap_or_default();
    Some(ServerFields::Command {
        command: program,
        args,
        env,
    })
}

fn toml_fields(entry: &Map<String, Value>, dialect: AgentMcpDialect) -> Option<ServerFields> {
    if let Some(command) = entry.get("command").filter(|value| value.is_string()) {
        let kind = entry.get("type");
        return if kind.is_none() || kind_is(kind, &["stdio"]) {
            command_fields(Some(command), entry.get("args"), entry.get("env"))
        } else {
            None
        };
    }
    if !is_streamable_http(entry.get("type"), dialect) {
        return None;
    }
    remote_fields(
        entry.get("url"),
        entry.get(if dialect == AgentMcpDialect::CodexToml {
            "http_headers"
        } else {
            "headers"
        }),
    )
}

fn carries_every_key(entry: &Map<String, Value>, dialect: AgentMcpDialect) -> bool {
    entry.iter().all(|(key, value)| {
        read_keys(dialect).contains(&key.as_str())
            || harmless_keys(dialect).contains(&key.as_str())
            // Copilot writes `tools: ["*"]` for "every tool".
            || (key == "tools"
                && value
                    .as_array()
                    .is_some_and(|tools| tools.len() == 1 && tools[0] == "*"))
    })
}

fn entry_fields(entry: &Map<String, Value>, dialect: AgentMcpDialect) -> Option<ServerFields> {
    if !carries_every_key(entry, dialect) {
        return None;
    }
    match dialect {
        AgentMcpDialect::OpencodeV1 | AgentMcpDialect::OpencodeV2 => open_code_fields(entry),
        AgentMcpDialect::CodexToml | AgentMcpDialect::GrokToml => toml_fields(entry, dialect),
        _ => mcp_json_fields(entry, dialect),
    }
}

/// Whether the harness keeps the entry but does not start it.
pub fn agent_mcp_config_entry_disabled(
    entry: &Map<String, Value>,
    dialect: AgentMcpDialect,
) -> bool {
    if dialect == AgentMcpDialect::OpencodeV2 {
        entry.get("disabled").and_then(Value::as_bool) == Some(true)
    } else {
        entry.get("enabled").and_then(Value::as_bool) == Some(false)
            || entry.get("disabled").and_then(Value::as_bool) == Some(true)
    }
}

/// Whether a raw entry restricts which tools the server exposes.
pub fn has_mcp_entry_tool_restriction(entry: &Map<String, Value>) -> bool {
    let non_empty_or_invalid = |key: &str| -> bool {
        match entry.get(key) {
            None | Some(Value::Null) => false,
            Some(Value::Array(items)) => !items.is_empty(),
            Some(_) => true,
        }
    };
    let is_set = |key: &str| entry.get(key).is_some_and(|value| !value.is_null());
    non_empty_or_invalid("disabledTools")
        || non_empty_or_invalid("disabled_tools")
        || non_empty_or_invalid("disallowedTools")
        || non_empty_or_invalid("excludeTools")
        || is_set("enabledTools")
        || is_set("enabled_tools")
        || is_set("allowedTools")
        || is_set("includeTools")
        || entry
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|tools| !(tools.len() == 1 && tools[0] == "*"))
}

/// One server entry as an agent's own config (or a pasted config) spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpConfigEntry {
    /// The entry's key in the agent's config, as written there.
    pub config_name: String,
    pub server: HostServerDef,
    /// The harness keeps the entry but does not start it.
    pub disabled: bool,
}

/// Read one entry; `None` when Autonomics cannot carry it faithfully (SSE, a
/// key Autonomics would drop, a value the harness substitutes, a bad value),
/// so it stays in its agent.
pub fn agent_mcp_config_entry(
    config_name: &str,
    raw: &Value,
    dialect: AgentMcpDialect,
) -> Option<AgentMcpConfigEntry> {
    let entry = raw.as_object()?;
    let fields = entry_fields(entry, dialect)?;
    if fields
        .values()
        .iter()
        .any(|value| substitutes(value, dialect))
    {
        return None;
    }
    let server = validate_server_def(&fields.into_def(config_name)).ok()?;
    Some(AgentMcpConfigEntry {
        config_name: config_name.to_string(),
        server,
        disabled: agent_mcp_config_entry_disabled(entry, dialect),
    })
}

/// An Autonomics-owned stdio bridge entry, even with user-added flags or tool
/// filters Autonomics refuses to import.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawBridgeEntry {
    pub env: Option<BTreeMap<String, String>>,
    pub disabled: bool,
    pub restricted: bool,
}

fn string_entries(value: Option<&Value>) -> Option<BTreeMap<String, String>> {
    let entries = value.and_then(Value::as_object)?;
    let out: BTreeMap<String, String> = entries
        .iter()
        .filter_map(|(key, item)| Some((key.clone(), item.as_str()?.to_string())))
        .collect();
    (!out.is_empty()).then_some(out)
}

/// Whether the words name Autonomics's own `autonomics mcp connect` / `exec`
/// bridge command: a launcher named `autonomics` (any folder, an optional
/// suffix, `.cmd`/`.exe`), then `mcp`, then `connect` or `exec`.
pub fn has_bridge_words(words: &[&str]) -> bool {
    words.iter().enumerate().any(|(index, word)| {
        is_autonomics_launcher(word)
            && words
                .get(index + 1)
                .is_some_and(|next| next.eq_ignore_ascii_case("mcp"))
            && words.get(index + 2).is_some_and(|next| {
                next.eq_ignore_ascii_case("connect") || next.eq_ignore_ascii_case("exec")
            })
    })
}

fn is_autonomics_launcher(word: &str) -> bool {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let base = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".cmd"))
        .unwrap_or(base);
    let (name, suffix) = base.split_once('-').unwrap_or((base, ""));
    name.eq_ignore_ascii_case("autonomics") && suffix.bytes().all(|b| b.is_ascii_lowercase())
}

/// Whether the server runs Autonomics's own `autonomics mcp connect` / `exec`
/// bridge command.
pub fn has_bridge_command(server: &HostServerDef) -> bool {
    let HostServerDef::Command { command, args, .. } = server else {
        return false;
    };
    let words: Vec<&str> = std::iter::once(command.as_str())
        .chain(args.iter().map(String::as_str))
        .collect();
    has_bridge_words(&words)
}

/// An entry Autonomics keeps in an agent's file itself: the `autonomics mcp
/// connect` / `exec` bridge, possibly behind `cmd /c`, which pins
/// Autonomics's state folder. Never listed as the agent's own.
pub fn is_autonomics_owned_server(server: &HostServerDef) -> bool {
    match server {
        HostServerDef::Http { .. } => false,
        HostServerDef::Command { env, .. } => {
            env.contains_key(INSTANCE_ENV) || has_bridge_command(server)
        }
    }
}

/// Recognizes an Autonomics-owned stdio bridge entry even when the user added
/// fields Autonomics will not import (such as `disabledTools`), so delivery
/// can keep its disable/filter intact.
pub fn raw_bridge_entry(raw: &Value, dialect: AgentMcpDialect) -> Option<RawBridgeEntry> {
    let entry = raw.as_object()?;
    let (words, env): (Vec<String>, Option<BTreeMap<String, String>>) = match dialect {
        AgentMcpDialect::OpencodeV1 | AgentMcpDialect::OpencodeV2 => {
            let command = entry
                .get("command")
                .and_then(Value::as_array)
                .filter(|parts| !parts.is_empty() && parts.iter().all(Value::is_string))?;
            if !kind_is(entry.get("type"), &["local"]) {
                return None;
            }
            (
                command
                    .iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect(),
                string_entries(entry.get("environment")),
            )
        }
        _ => {
            let kind = entry.get("type").or_else(|| entry.get("transport"));
            let valid_type = if matches!(
                dialect,
                AgentMcpDialect::CodexToml | AgentMcpDialect::GrokToml
            ) {
                kind.is_none() || kind_is(kind, &["stdio"])
            } else {
                kind.is_none() || kind_is(kind, &["stdio", "local"])
            };
            let command = entry.get("command").and_then(Value::as_str)?;
            if !valid_type || command.trim().is_empty() {
                return None;
            }
            let mut words = vec![command.to_string()];
            words.extend(
                entry
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
            );
            (words, string_entries(entry.get("env")))
        }
    };
    let owned = env
        .as_ref()
        .is_some_and(|env| env.contains_key(INSTANCE_ENV))
        || has_bridge_words(&words.iter().map(String::as_str).collect::<Vec<_>>());
    if !owned {
        return None;
    }
    Some(RawBridgeEntry {
        env,
        disabled: agent_mcp_config_entry_disabled(entry, dialect),
        restricted: has_mcp_entry_tool_restriction(entry),
    })
}

// ─── Names ─────────────────────────────────────────────────────────────────

/// Autonomics's server names are narrower than agents' keys (`my.server`,
/// `My Server`).
pub fn mcp_server_name_from_config_name(config_name: &str, fallback_detail: &str) -> String {
    if is_mcp_server_name(config_name) {
        return config_name.to_string();
    }
    let cleaned: String = config_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches(|ch: char| !(ch.is_ascii_alphanumeric()));
    let cleaned = trimmed_end(cleaned, '-');
    let cleaned: String = cleaned.chars().take(64).collect();
    if is_mcp_server_name(&cleaned) {
        cleaned
    } else {
        name_from_detail(fallback_detail)
    }
}

fn trimmed_end(text: &str, dash: char) -> &str {
    text.trim_end_matches(dash)
}

/// Words a package or host name carries that say nothing about which tool it is.
const NAME_NOISE: &[&str] = &[
    "mcp", "server", "servers", "api", "www", "app", "com", "io", "dev", "ai",
];

fn meaningful(words: &[&str]) -> String {
    words
        .iter()
        .map(|word| {
            word.to_lowercase()
                .chars()
                .filter(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
                .collect::<String>()
        })
        .filter(|word| !word.is_empty() && !NAME_NOISE.contains(&word.as_str()))
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .take(64)
        .collect()
}

/// A short name from a URL's host or a command's package: `mcp.notion.com` → `notion`.
pub fn name_from_detail(detail: &str) -> String {
    let name = match url::Url::parse(detail) {
        Ok(url) => meaningful(&url.host_str().unwrap_or("").split('.').collect::<Vec<_>>()),
        Err(_) => {
            let parts: Vec<&str> = detail.split_whitespace().collect();
            let pkg = parts
                .iter()
                .enumerate()
                .find(|(index, part)| *index > 0 && !part.starts_with('-'))
                .map(|(_, part)| *part)
                .or_else(|| parts.first().copied())
                .unwrap_or("");
            // The package's own name, else its scope (`@sentry/mcp-server` →
            // `sentry`); never its version.
            let (scope, base) = match pkg.strip_prefix('@') {
                Some(rest) => match rest.split_once('/') {
                    Some((scope, base)) => (Some(scope), base),
                    None => (None, ""),
                },
                None => (None, pkg),
            };
            let base = base.split('@').next().unwrap_or(base);
            let words: Vec<&str> = base.split(['-', '_', '.']).collect();
            let named = meaningful(&words);
            if named.is_empty() {
                meaningful(&[scope.unwrap_or("")])
            } else {
                named
            }
        }
    };
    if is_mcp_server_name(&name) {
        name
    } else {
        "tool".to_string()
    }
}

/// `name`, or the first of `name-2`, `name-3`… that nothing in `taken` uses.
pub fn free_server_name(name: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(name) {
        return name.to_string();
    }
    (2..)
        .map(|n| {
            let suffix = format!("-{n}");
            format!(
                "{}{}",
                name.chars()
                    .take(64usize.saturating_sub(suffix.len()))
                    .collect::<String>(),
                suffix
            )
        })
        .find(|candidate| !taken.contains(candidate))
        .unwrap_or_else(|| name.to_string())
}

/// One server across agents: the same name and the whole definition (URL or
/// command line, headers, environment). Two copies that differ anywhere are
/// two rows, so moving one never drops the other.
pub fn agent_mcp_server_merge_key(config_name: &str, server: &HostServerDef) -> String {
    let sorted = |map: &BTreeMap<String, String>| -> BTreeMap<String, String> { map.clone() };
    match server {
        HostServerDef::Http { url, headers, .. } => {
            serde_json::json!([config_name, "url", url, sorted(headers)]).to_string()
        }
        HostServerDef::Command {
            command, args, env, ..
        } => serde_json::json!([config_name, "command", command, args, sorted(env)]).to_string(),
    }
}

// ─── Reading files ─────────────────────────────────────────────────────────

/// Where a read server came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpConfigSource {
    pub agent: McpConfigAgent,
    pub path: PathBuf,
    pub format: ConfigFormat,
    pub scope: ConfigScope,
    /// The key path of the entry itself in the file.
    pub key_path: Vec<String>,
    pub project_path: Option<String>,
    pub disabled: bool,
}

/// One server read from an agent's own config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpConfigServer {
    pub config_name: String,
    pub server: HostServerDef,
    pub source: AgentMcpConfigSource,
}

/// A name an agent's file holds, whether or not Autonomics can read its entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpConfigName {
    pub name: String,
    pub scope: ConfigScope,
    /// Claude's per-folder servers in its user file.
    pub project_path: Option<String>,
    /// Switched off by a file-wide list (an entry's own flag shows on its server).
    pub disabled: bool,
}

/// An Autonomics-owned bridge entry found in an agent's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMcpBridgeEntry {
    pub config_name: String,
    pub env: Option<BTreeMap<String, String>>,
    pub project_path: Option<String>,
    pub disabled: bool,
    pub restricted: bool,
}

/// What one read of an agent's files found.
#[derive(Debug, Default)]
pub struct NamesRead {
    pub names: Vec<AgentMcpConfigName>,
    pub bridges: Vec<AgentMcpBridgeEntry>,
    /// Names a read folder's block switches off whatever file defines them
    /// (Claude's `/mcp disable`).
    pub folder_disabled: HashSet<String>,
}

fn read_location_text(location: &AgentMcpConfigLocation) -> Option<String> {
    // Autonomics only publishes user-level configs, never project configs; so
    // only a user-level path recovers a held copy.
    match read_agent_config_text(&location.path, location.scope == ConfigScope::User) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(path = %location.path.display(), %error, "couldn't read agent MCP config");
            None
        }
    }
}

fn servers_in_blocks(
    location: &AgentMcpConfigLocation,
    blocks: &[AgentMcpServerBlock],
    parsed: &Map<String, Value>,
    with_owned: bool,
) -> Vec<AgentMcpConfigServer> {
    let root = Value::Object(parsed.clone());
    blocks
        .iter()
        .flat_map(|block| {
            let servers = value_at_key_path(&root, &block.path).and_then(Value::as_object);
            servers.into_iter().flat_map(move |servers| {
                servers.iter().filter_map(move |(name, raw)| {
                    let entry = agent_mcp_config_entry(name, raw, block.dialect)?;
                    if (!with_owned && is_autonomics_owned_server(&entry.server))
                        || block.restricted_names.contains(name)
                    {
                        return None;
                    }
                    Some(AgentMcpConfigServer {
                        source: AgentMcpConfigSource {
                            agent: location.agent,
                            path: location.path.clone(),
                            format: location.format,
                            scope: location.scope,
                            key_path: block
                                .path
                                .iter()
                                .cloned()
                                .chain(std::iter::once(name.clone()))
                                .collect(),
                            project_path: block.project_path.clone(),
                            disabled: entry.disabled || block.disabled_names.contains(name),
                        },
                        config_name: entry.config_name,
                        server: entry.server,
                    })
                })
            })
        })
        .collect()
}

/// Every server in one file's text that Autonomics can carry; `None` when the
/// file does not parse.
pub fn agent_mcp_config_servers_in(
    location: &AgentMcpConfigLocation,
    text: &str,
    skip_project: &dyn Fn(&str) -> bool,
    with_owned: bool,
) -> Option<Vec<AgentMcpConfigServer>> {
    let parsed = parse_agent_mcp_config_text(text, location.format)?;
    let blocks = agent_mcp_server_blocks(location, &parsed, skip_project);
    Some(servers_in_blocks(location, &blocks, &parsed, with_owned))
}

fn read_location(
    location: &AgentMcpConfigLocation,
    skip_project: &dyn Fn(&str) -> bool,
    with_owned: bool,
) -> Vec<AgentMcpConfigServer> {
    let Some(text) = read_location_text(location) else {
        return Vec::new();
    };
    let Some(servers) = agent_mcp_config_servers_in(location, &text, skip_project, with_owned)
    else {
        tracing::warn!(path = %location.path.display(), "doesn't parse; its servers aren't listed");
        return Vec::new();
    };
    servers
}

/// The servers one agent loads from its own config: its user files, and with
/// `project` that repo's files too. Autonomics's own bridge entries are left
/// out unless `with_owned`.
pub fn read_agent_mcp_servers(
    agent: McpConfigAgent,
    context: &AgentMcpConfigContext<'_>,
    project: Option<&Path>,
    skip_project: &dyn Fn(&str) -> bool,
    with_owned: bool,
) -> Vec<AgentMcpConfigServer> {
    agent_mcp_config_locations(agent, context, project)
        .into_iter()
        .flat_map(|location| read_location(&location, skip_project, with_owned))
        .collect()
}

/// The servers the agent's own files in `project`'s repo define; its user
/// files go unread.
pub fn read_agent_project_mcp_servers(
    agent: McpConfigAgent,
    project: &Path,
) -> Vec<AgentMcpConfigServer> {
    agent_mcp_project_config_locations(agent, project)
        .into_iter()
        .flat_map(|location| read_location(&location, &|_| false, false))
        .collect()
}

/// Every server name the agent's own files in `project`'s repo define, whether
/// or not Autonomics can carry the entry (`${VAR}`, SSE entries).
pub fn read_agent_project_mcp_server_names(
    agent: McpConfigAgent,
    project: &Path,
) -> HashSet<String> {
    let mut names = HashSet::new();
    for location in agent_mcp_project_config_locations(agent, project) {
        let Some(text) = read_location_text(&location) else {
            continue;
        };
        let Some(parsed) = parse_agent_mcp_config_text(&text, location.format) else {
            continue;
        };
        let root = Value::Object(parsed.clone());
        for block in agent_mcp_server_blocks(&location, &parsed, &|_| false) {
            let Some(servers) = value_at_key_path(&root, &block.path).and_then(Value::as_object)
            else {
                continue;
            };
            for (name, raw) in servers {
                let ours = agent_mcp_config_entry(name, raw, block.dialect)
                    .is_some_and(|entry| is_autonomics_owned_server(&entry.server));
                if !ours {
                    names.insert(name.clone());
                }
            }
        }
    }
    names
}

/// Every server name one agent's config holds, whether or not Autonomics could
/// carry the entry (a name the agent already uses is taken even when its entry
/// has fields Autonomics cannot read), and the servers it can carry with
/// Autonomics's own bridge entries, from one read of each file.
pub fn read_agent_mcp_server_names(
    agent: McpConfigAgent,
    context: &AgentMcpConfigContext<'_>,
    project: Option<&Path>,
    skip_project: &dyn Fn(&str) -> bool,
) -> NamesRead {
    let mut read = NamesRead::default();
    for location in agent_mcp_config_locations(agent, context, project) {
        let Some(text) = read_location_text(&location) else {
            continue;
        };
        let Some(parsed) = parse_agent_mcp_config_text(&text, location.format) else {
            tracing::warn!(path = %location.path.display(), "doesn't parse; its servers aren't listed");
            continue;
        };
        let root = Value::Object(parsed.clone());
        for block in agent_mcp_server_blocks(&location, &parsed, skip_project) {
            let Some(servers) = value_at_key_path(&root, &block.path).and_then(Value::as_object)
            else {
                continue;
            };
            for (name, raw) in servers {
                let entry = raw.as_object();
                read.names.push(AgentMcpConfigName {
                    name: name.clone(),
                    scope: location.scope,
                    project_path: block.project_path.clone(),
                    // Parsed config is plain data, so its own flags are read in place.
                    disabled: block.disabled_names.contains(name)
                        || entry.is_some_and(|entry| {
                            agent_mcp_config_entry_disabled(entry, block.dialect)
                        }),
                });
                if let Some(bridge) = raw_bridge_entry(raw, block.dialect) {
                    read.bridges.push(AgentMcpBridgeEntry {
                        config_name: name.clone(),
                        env: bridge.env,
                        project_path: block.project_path.clone(),
                        disabled: bridge.disabled || block.disabled_names.contains(name),
                        restricted: bridge.restricted || block.restricted_names.contains(name),
                    });
                }
            }
            if block.project_path.is_some() {
                read.folder_disabled
                    .extend(block.disabled_names.iter().cloned());
            }
        }
    }
    read
}

/// "In your agents": every agent's user-level servers (Claude's per-project
/// ones included), one row per name and URL or command. The first agent in
/// Autonomics's order names the row's config.
pub fn discover_agent_mcp_servers(
    context: &AgentMcpConfigContext<'_>,
    skip_project: &dyn Fn(&str) -> bool,
) -> Vec<DiscoveredMcpServer> {
    let mut rows: Vec<(String, DiscoveredMcpServer)> = Vec::new();
    for agent in MCP_CONFIG_AGENTS {
        for found in read_agent_mcp_servers(agent, context, None, skip_project, false) {
            let merge_key = agent_mcp_server_merge_key(&found.config_name, &found.server);
            match rows.iter_mut().find(|(key, _)| *key == merge_key) {
                Some((_, row)) => {
                    if !row
                        .agents
                        .contains(&found.source.agent.as_str().to_string())
                    {
                        row.agents.push(found.source.agent.as_str().to_string());
                    }
                    if !row.files.contains(&found.source.path.display().to_string()) {
                        row.files.push(found.source.path.display().to_string());
                    }
                    if let Some(project) = &found.source.project_path
                        && !row.project_names.contains(project)
                    {
                        row.project_names.push(project.clone());
                    }
                }
                None => rows.push((
                    merge_key.clone(),
                    DiscoveredMcpServer {
                        key: discovery_key(&merge_key),
                        name: found.server.name().to_string(),
                        detail: found.server.detail(),
                        transport: found.server.transport(),
                        agents: vec![found.source.agent.as_str().to_string()],
                        files: vec![found.source.path.display().to_string()],
                        project_names: found.source.project_path.iter().cloned().collect(),
                        // Only a user's own files are read here; a repo's own
                        // files are never listed for moving.
                        movable: true,
                    },
                )),
            }
        }
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Opaque and stable while the agents' entries keep their name and URL or command.
pub fn discovery_key(merge_key: &str) -> String {
    use base64::Engine;
    let digest = sha2::Sha256::digest(merge_key.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(digest)
        .chars()
        .take(22)
        .collect()
}

/// What an agent loads from its own files, for deciding which of Autonomics's
/// servers it is given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentOwnMcpConfig {
    /// Names the agent's files hold here, readable entries or not.
    pub names: Vec<String>,
    /// Host-list servers Autonomics's own bridge entries in its files already serve.
    pub bridged: Vec<String>,
    /// Bridged host servers whose file entry is disabled.
    pub disabled_bridged: Vec<String>,
    /// Bridged host servers whose file entry restricts tools (and is not disabled).
    pub restricted_bridged: Vec<String>,
    /// Each entry here, Autonomics's own bridges among them.
    pub entries: Vec<AgentMcpConfigName>,
    /// Names of Autonomics's own bridge entries here.
    pub autonomics_owned: HashSet<String>,
    /// Names switched off in this folder whatever file defines them.
    pub folder_disabled: HashSet<String>,
}

/// A path as a comparison key: absolute, `.` and `..` resolved.
pub fn compare_key(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out.display().to_string()
}

/// What `preset`'s harness loads from its own user files and `cwd`'s (none of
/// a folder's with a `None` `cwd`). A harness Autonomics reads no config for
/// answers with nothing taken.
pub fn agent_own_mcp_config(
    preset: &str,
    home_dir: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&str>,
    state_dir: &Path,
) -> AgentOwnMcpConfig {
    let Some(config_agent) = McpConfigAgent::for_preset(preset) else {
        return AgentOwnMcpConfig::default();
    };
    let context = AgentMcpConfigContext { home_dir, env };
    let normalized_cwd = cwd.map(|cwd| compare_key(Path::new(cwd)));
    let in_folder = |project_path: &Option<String>| -> bool {
        project_path.as_ref().is_none_or(|project_path| {
            normalized_cwd
                .as_ref()
                .is_some_and(|cwd| compare_key(Path::new(project_path)) == *cwd)
        })
    };
    // Every name the agent's files hold is taken, even one whose entry
    // Autonomics cannot read: Codex would merge a same-named server into it.
    // The agent loads Autonomics's own bridge entries too: one this Autonomics
    // keeps for a server already serves it, so the session is not given it a
    // second time. Claude's user file holds a block per folder it ever
    // opened; only this one's is read.
    let read = read_agent_mcp_server_names(
        config_agent,
        &context,
        cwd.map(Path::new),
        &|project_path| !in_folder(&Some(project_path.to_string())),
    );
    let mut config = AgentOwnMcpConfig::default();
    for bridge in &read.bridges {
        if !in_folder(&bridge.project_path) {
            continue;
        }
        config.autonomics_owned.insert(bridge.config_name.clone());
        let host_name =
            host_server_name_of_entry(&bridge.config_name, bridge.env.as_ref(), state_dir);
        if let Some(host_name) = host_name.filter(|host_name| *host_name != bridge.config_name) {
            config.bridged.push(host_name.clone());
            if bridge.disabled || read.folder_disabled.contains(&bridge.config_name) {
                config.disabled_bridged.push(host_name);
            } else if bridge.restricted {
                config.restricted_bridged.push(host_name);
            }
        }
    }
    config.entries = read
        .names
        .iter()
        .filter(|name| in_folder(&name.project_path))
        .cloned()
        .collect();
    config.names = config
        .entries
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    config.folder_disabled = read.folder_disabled;
    config
}

/// The agent's answer for [`agent_own_mcp_config`]: its own names and the
/// host servers its files already bridge.
pub fn agent_own_mcp_server_names(
    preset: &str,
    home_dir: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&str>,
    state_dir: &Path,
) -> Vec<String> {
    let config = agent_own_mcp_config(preset, home_dir, env, cwd, state_dir);
    let mut names: Vec<String> = config.names;
    for bridged in config.bridged {
        if !names.contains(&bridged) {
            names.push(bridged);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn context<'a>(home: &'a Path, env: &'a BTreeMap<String, String>) -> AgentMcpConfigContext<'a> {
        AgentMcpConfigContext {
            home_dir: home,
            env,
        }
    }

    fn no_skip(_: &str) -> bool {
        false
    }

    #[test]
    fn every_agent_reads_its_own_files_and_environment_relocates_them() {
        let home = Path::new("/home/u");
        let env = BTreeMap::new();
        let ctx = context(home, &env);
        let paths = |agent: McpConfigAgent| -> Vec<String> {
            agent_mcp_config_locations(agent, &ctx, Some(Path::new("/repo")))
                .into_iter()
                .map(|location| location.path.display().to_string())
                .collect()
        };
        assert_eq!(
            paths(McpConfigAgent::Claude),
            vec!["/home/u/.claude.json", "/repo/.mcp.json"]
        );
        assert_eq!(
            paths(McpConfigAgent::Codex),
            vec!["/home/u/.codex/config.toml", "/repo/.codex/config.toml"]
        );
        assert_eq!(
            paths(McpConfigAgent::Grok),
            vec!["/home/u/.grok/config.toml", "/repo/.grok/config.toml"]
        );
        assert_eq!(
            paths(McpConfigAgent::Cursor),
            vec!["/home/u/.cursor/mcp.json", "/repo/.cursor/mcp.json"]
        );
        assert_eq!(
            paths(McpConfigAgent::Droid),
            vec!["/home/u/.factory/mcp.json", "/repo/.factory/mcp.json"]
        );
        assert_eq!(
            paths(McpConfigAgent::Copilot),
            vec!["/home/u/.copilot/mcp-config.json"]
        );
        assert_eq!(
            paths(McpConfigAgent::Antigravity),
            vec!["/home/u/.gemini/config/mcp_config.json"]
        );
        assert_eq!(
            paths(McpConfigAgent::Freehand),
            vec!["/home/u/.freehand/config.json"]
        );
        assert_eq!(
            paths(McpConfigAgent::Opencode),
            vec![
                "/home/u/.config/opencode/opencode.json",
                "/home/u/.config/opencode/opencode.jsonc",
                "/repo/opencode.json",
                "/repo/.opencode/opencode.json",
                "/repo/opencode.jsonc",
                "/repo/.opencode/opencode.jsonc"
            ]
        );
        let moved = env_map(&[
            ("CODEX_HOME", "/elsewhere/codex"),
            ("GROK_HOME", "/elsewhere/grok"),
            ("CLAUDE_CONFIG_DIR", "/elsewhere/claude"),
            ("OPENCODE_CONFIG_DIR", "/elsewhere/oc"),
            ("FREEHAND_HOME", "/elsewhere/freehand"),
            ("XDG_CONFIG_HOME", "  "),
        ]);
        let ctx = context(home, &moved);
        assert_eq!(
            agent_mcp_config_locations(McpConfigAgent::Codex, &ctx, None)[0].path,
            PathBuf::from("/elsewhere/codex/config.toml")
        );
        assert_eq!(
            agent_mcp_config_locations(McpConfigAgent::Grok, &ctx, None)[0].path,
            PathBuf::from("/elsewhere/grok/config.toml")
        );
        assert_eq!(
            agent_mcp_config_locations(McpConfigAgent::Claude, &ctx, None)[0].path,
            PathBuf::from("/elsewhere/claude/.claude.json")
        );
        assert_eq!(
            agent_mcp_config_locations(McpConfigAgent::Opencode, &ctx, None)[0].path,
            PathBuf::from("/elsewhere/oc/opencode.json")
        );
        // Amp follows XDG; a blank override is no override.
        assert_eq!(
            agent_mcp_config_locations(McpConfigAgent::Amp, &ctx, None)[0].path,
            PathBuf::from("/home/u/.config/amp/settings.json")
        );
        assert_eq!(
            agent_mcp_config_locations(McpConfigAgent::Freehand, &ctx, None)[0].path,
            PathBuf::from("/elsewhere/freehand/config.json")
        );
    }

    #[test]
    fn a_preset_maps_to_the_harness_whose_files_it_reads() {
        assert_eq!(
            McpConfigAgent::for_preset("claude-code"),
            Some(McpConfigAgent::Claude)
        );
        assert_eq!(
            McpConfigAgent::for_preset("opencode2"),
            Some(McpConfigAgent::Opencode)
        );
        assert_eq!(
            McpConfigAgent::for_preset("codex"),
            Some(McpConfigAgent::Codex)
        );
        assert_eq!(
            McpConfigAgent::for_preset("freehand"),
            Some(McpConfigAgent::Freehand)
        );
        assert_eq!(McpConfigAgent::for_preset("kimi"), None);
        assert_eq!(McpConfigAgent::for_preset(""), None);
    }

    #[test]
    fn each_dialect_reads_its_documented_spelling() {
        use AgentMcpDialect::*;
        let read = |config: &str, raw: Value, dialect: AgentMcpDialect| {
            agent_mcp_config_entry(config, &raw, dialect)
        };
        // mcp-json: stdio, streamable HTTP, Copilot's `local`.
        let stdio = read(
            "fetch",
            serde_json::json!({"command": "npx", "args": ["-y", "fetch"], "env": {"A": "1"}}),
            McpJson,
        )
        .unwrap();
        assert_eq!(
            stdio.server,
            HostServerDef::Command {
                name: "fetch".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "fetch".into()],
                env: BTreeMap::from([("A".into(), "1".into())]),
            }
        );
        assert!(!stdio.disabled);
        let local = read(
            "gh",
            serde_json::json!({"type": "local", "command": "npx", "args": []}),
            McpJson,
        )
        .unwrap();
        assert_eq!(local.server.transport(), McpTransport::Stdio);
        let http = read(
            "Linear",
            serde_json::json!({"type": "http", "url": "https://mcp.linear.app/mcp", "headers": {"X-Key": "k"}}),
            McpJson,
        )
        .unwrap();
        assert_eq!(
            http.server,
            HostServerDef::Http {
                name: "Linear".into(),
                url: "https://mcp.linear.app/mcp".into(),
                headers: BTreeMap::from([("X-Key".into(), "k".into())]),
                credential: None,
            }
        );
        assert!(
            read(
                "x",
                serde_json::json!({"type": "sse", "url": "https://x.test/sse"}),
                McpJson
            )
            .is_none(),
            "SSE stays in its agent"
        );
        // A key Autonomics would drop keeps the entry in its agent; a pasted
        // config reads other clients' spellings and per-tool approvals.
        assert!(
            read(
                "x",
                serde_json::json!({"url": "https://x.test", "disabledTools": ["a"]}),
                McpJson
            )
            .is_none()
        );
        let pasted = read(
            "x",
            serde_json::json!({"type": "streamableHttp", "url": "https://x.test", "alwaysAllow": ["a"]}),
            PastedJson,
        )
        .unwrap();
        assert_eq!(pasted.server.detail(), "https://x.test");
        assert!(
            read(
                "x",
                serde_json::json!({"url": "https://x.test", "autoApprove": ["a"]}),
                PastedJson
            )
            .is_none(),
            "a bare url beside per-tool approvals is SSE"
        );
        // Gemini: a bare `url` is SSE, `httpUrl` is streamable HTTP.
        assert!(read("x", serde_json::json!({"url": "https://x.test"}), Gemini).is_none());
        assert_eq!(
            read(
                "x",
                serde_json::json!({"httpUrl": "https://x.test", "trust": true}),
                Gemini
            )
            .unwrap()
            .server
            .detail(),
            "https://x.test"
        );
        // OpenCode: `local` with the command as one array; `remote` by url.
        let oc = read(
            "x",
            serde_json::json!({"type": "local", "command": ["npx", "-y", "srv"], "environment": {"E": "1"}}),
            OpencodeV1,
        )
        .unwrap();
        assert_eq!(
            oc.server,
            HostServerDef::Command {
                name: "x".into(),
                command: "npx".into(),
                args: vec!["-y".into(), "srv".into()],
                env: BTreeMap::from([("E".into(), "1".into())]),
            }
        );
        assert!(
            read(
                "x",
                serde_json::json!({"type": "local", "command": []}),
                OpencodeV1
            )
            .is_none()
        );
        assert_eq!(
            read(
                "x",
                serde_json::json!({"type": "remote", "url": "https://x.test/mcp"}),
                OpencodeV2
            )
            .unwrap()
            .server
            .transport(),
            McpTransport::Http
        );
        // TOML tables.
        assert_eq!(
            read(
                "x",
                serde_json::json!({"command": "uvx", "args": ["srv"], "startup_timeout_sec": 20}),
                CodexToml
            )
            .unwrap()
            .server
            .detail(),
            "uvx srv"
        );
        let codex_http = read(
            "x",
            serde_json::json!({"url": "https://x.test", "http_headers": {"Authorization": "Bearer t"}}),
            CodexToml,
        )
        .unwrap();
        assert_eq!(
            codex_http.server,
            HostServerDef::Http {
                name: "x".into(),
                url: "https://x.test".into(),
                headers: BTreeMap::from([("Authorization".into(), "Bearer t".into())]),
                credential: None,
            }
        );
        // A per-tool timeout table is harmless: the entry is carried.
        assert!(
            read(
                "x",
                serde_json::json!({"command": "uvx", "tool_timeouts": {"a": 1}}),
                GrokToml
            )
            .is_some()
        );
        // Values the harness substitutes stay in the agent.
        assert!(
            read(
                "x",
                serde_json::json!({"command": "npx", "env": {"T": "${TOKEN}"}}),
                McpJson
            )
            .is_none()
        );
        assert!(
            read(
                "x",
                serde_json::json!({"url": "https://x.test/{env:BASE}"}),
                OpencodeV2
            )
            .is_none()
        );
        assert!(read("x", serde_json::json!({"url": "https://$HOST"}), Gemini).is_none());
        assert!(
            read(
                "x",
                serde_json::json!({"command": "!openssl rand -hex 8"}),
                PiJson
            )
            .is_none()
        );
        // Disabled flags.
        assert!(
            read(
                "x",
                serde_json::json!({"command": "npx", "enabled": false}),
                McpJson
            )
            .unwrap()
            .disabled
        );
        assert!(
            read(
                "x",
                serde_json::json!({"type": "local", "command": ["npx"], "disabled": true}),
                OpencodeV2
            )
            .unwrap()
            .disabled
        );
        assert!(
            !read(
                "x",
                serde_json::json!({"type": "local", "command": ["npx"], "disabled": false}),
                OpencodeV2
            )
            .unwrap()
            .disabled
        );
        // A bad value.
        assert!(
            read(
                "x",
                serde_json::json!({"command": "npx", "args": "nope"}),
                McpJson
            )
            .is_none()
        );
        assert!(
            read(
                "x",
                serde_json::json!({"url": "https://user:pw@x.test"}),
                McpJson
            )
            .is_none(),
            "a URL with embedded credentials is refused"
        );
    }

    #[test]
    fn tool_restrictions_and_disabled_flags_are_read_from_raw_entries() {
        assert!(has_mcp_entry_tool_restriction(
            serde_json::json!({"disabledTools": ["a"]})
                .as_object()
                .unwrap()
        ));
        assert!(has_mcp_entry_tool_restriction(
            serde_json::json!({"tools": ["a", "b"]})
                .as_object()
                .unwrap()
        ));
        // A `tools` value that is not a list is no restriction: it fails the
        // entry instead, as a key Autonomics would not carry.
        assert!(!has_mcp_entry_tool_restriction(
            serde_json::json!({"tools": "bad"}).as_object().unwrap()
        ));
        assert!(!has_mcp_entry_tool_restriction(
            serde_json::json!({"tools": ["*"]}).as_object().unwrap()
        ));
        assert!(!has_mcp_entry_tool_restriction(
            serde_json::json!({"disabledTools": []})
                .as_object()
                .unwrap()
        ));
        assert!(has_mcp_entry_tool_restriction(
            serde_json::json!({"excludeTools": ["a"]})
                .as_object()
                .unwrap()
        ));
        assert!(has_mcp_entry_tool_restriction(
            serde_json::json!({"enabledTools": []}).as_object().unwrap()
        ));
    }

    #[test]
    fn a_bridge_entry_is_recognized_with_its_filters_intact() {
        let owned = serde_json::json!({
            "command": "/usr/bin/autonomics",
            "args": ["mcp", "connect", "abcd1234", "--agent", "grok"],
            "env": {"AUTONOMICS_STATE_DIR": "/state"},
            "disabledTools": ["x"]
        });
        let bridge = raw_bridge_entry(&owned, AgentMcpDialect::McpJson).unwrap();
        assert_eq!(
            bridge.env.as_ref().and_then(|env| env.get(INSTANCE_ENV)),
            Some(&"/state".to_string())
        );
        assert!(bridge.restricted);
        assert!(!bridge.disabled);
        // Behind `cmd /c`, and spelled either way.
        assert!(raw_bridge_entry(
            &serde_json::json!({"command": "cmd", "args": ["/c", "C:\\autonomics.cmd", "mcp", "connect", "id"]}),
            AgentMcpDialect::McpJson
        )
        .is_some());
        assert!(raw_bridge_entry(
            &serde_json::json!({"type": "local", "command": ["npx", "autonomics-dev", "mcp", "exec", "id"]}),
            AgentMcpDialect::OpencodeV2
        )
        .is_some());
        // Anyone else's server, or a non-stdio type.
        assert!(
            raw_bridge_entry(
                &serde_json::json!({"command": "npx", "args": ["-y", "srv"]}),
                AgentMcpDialect::McpJson
            )
            .is_none()
        );
        assert!(
            raw_bridge_entry(
                &serde_json::json!({"command": "autonomics", "args": ["mcp", "list"]}),
                AgentMcpDialect::McpJson
            )
            .is_none()
        );
        assert!(raw_bridge_entry(
            &serde_json::json!({"type": "http", "command": "autonomics", "args": ["mcp", "connect"]}),
            AgentMcpDialect::McpJson
        )
        .is_none());
        assert!(has_bridge_words(&["/x/AUTONOMICS.exe", "MCP", "Connect"]));
        assert!(!has_bridge_words(&["notautonomics", "mcp", "connect"]));
        assert!(!has_bridge_words(&["autonomics-Dev", "mcp", "run"]));
        // With the filter the user added it is no longer carried as a server…
        assert!(
            agent_mcp_config_entry("linear-autonomics-abc123", &owned, AgentMcpDialect::McpJson,)
                .is_none()
        );
        // …without it, it is Autonomics's own.
        let mut clean = owned.clone();
        clean.as_object_mut().unwrap().remove("disabledTools");
        let server =
            agent_mcp_config_entry("linear-autonomics-abc123", &clean, AgentMcpDialect::McpJson)
                .unwrap();
        assert!(is_autonomics_owned_server(&server.server));
        assert!(has_bridge_command(&server.server));
        // Pinned to an Autonomics state folder, it is Autonomics's whatever it runs.
        assert!(is_autonomics_owned_server(&HostServerDef::Command {
            name: "x".into(),
            command: "npx".into(),
            args: vec![],
            env: BTreeMap::from([(INSTANCE_ENV.to_string(), "/state".into())]),
        }));
        assert!(!is_autonomics_owned_server(&HostServerDef::Command {
            name: "x".into(),
            command: "npx".into(),
            args: vec![],
            env: BTreeMap::new(),
        }));
    }

    #[test]
    fn files_parse_as_jsonc_or_toml_and_an_empty_file_holds_nothing() {
        assert_eq!(
            parse_agent_mcp_config_text(
                "{ // a comment\n \"mcpServers\": {, }, \"a\": 1, }",
                ConfigFormat::Json
            )
            .unwrap()["a"],
            Value::from(1)
        );
        assert!(
            parse_agent_mcp_config_text("", ConfigFormat::Json)
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_agent_mcp_config_text("\u{feff}{}", ConfigFormat::Json)
                .unwrap()
                .is_empty()
        );
        assert!(parse_agent_mcp_config_text("{", ConfigFormat::Json).is_none());
        let toml = parse_agent_mcp_config_text(
            "enabled = true\n[mcp_servers.x]\ncommand = \"npx\"\nargs = [\"-y\"]\n[mcp_servers.y]\nurl = \"https://y.test\"\n",
            ConfigFormat::Toml,
        )
        .unwrap();
        assert_eq!(toml["enabled"], Value::Bool(true));
        assert_eq!(toml["mcp_servers"]["x"]["args"][0], "-y");
        assert!(parse_agent_mcp_config_text("[a", ConfigFormat::Toml).is_none());
        assert!(parse_agent_mcp_config_text("= 1", ConfigFormat::Toml).is_none());
        let root = Value::Object(toml);
        assert_eq!(
            value_at_key_path(&root, &["mcp_servers".to_string(), "y".into()])
                .and_then(|server| server.get("url")),
            Some(&Value::String("https://y.test".into()))
        );
        assert!(value_at_key_path(&root, &["nope".into()]).is_none());
    }

    #[test]
    fn opencode_nests_servers_under_mcp_servers_only_in_2x() {
        let location = |scope| AgentMcpConfigLocation {
            agent: McpConfigAgent::Opencode,
            path: PathBuf::from("opencode.json"),
            format: ConfigFormat::Json,
            scope,
        };
        let blocks = |text: &str| {
            let parsed = parse_agent_mcp_config_text(text, ConfigFormat::Json).unwrap();
            agent_mcp_server_blocks(&location(ConfigScope::User), &parsed, &no_skip)
        };
        assert_eq!(
            blocks(r#"{"mcp": {"servers": {"x": {"type": "local", "command": ["npx"]}}}}"#)[0]
                .dialect,
            AgentMcpDialect::OpencodeV2
        );
        // A 1.x server named "servers" still carries its own `type`.
        assert_eq!(
            blocks(r#"{"mcp": {"servers": {"type": "local", "command": ["npx"]}}}"#)[0].dialect,
            AgentMcpDialect::OpencodeV1
        );
        assert_eq!(
            blocks(r#"{"mcp": {"x": {"type": "remote", "url": "https://x.test"}}}"#)[0].dialect,
            AgentMcpDialect::OpencodeV1
        );
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn claude_user_file_holds_a_block_per_project_and_only_this_folder_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        write(
            &home.join(".claude.json"),
            r#"{
              "mcpServers": {"global": {"command": "npx", "args": ["-y", "g"]}},
              "projects": {
                "/repo/a": {
                  "mcpServers": {"local-a": {"url": "https://a.test"}, "sse-a": {"type": "sse", "url": "https://a.test/sse"}},
                  "disabledMcpServers": ["local-a"]
                },
                "/repo/b": {"mcpServers": {"local-b": {"command": "npx"}}}
              }
            }"#,
        );
        let env = BTreeMap::new();
        let ctx = context(home, &env);
        let cwd = Path::new("/repo/a");
        let read =
            read_agent_mcp_server_names(McpConfigAgent::Claude, &ctx, Some(cwd), &|project| {
                project != "/repo/a"
            });
        let names: Vec<&str> = read.names.iter().map(|name| name.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["global", "local-a", "sse-a"],
            "every name is taken, readable or not"
        );
        assert!(read.names[1].disabled);
        assert_eq!(read.names[1].project_path.as_deref(), Some("/repo/a"));
        assert_eq!(read.names[1].scope, ConfigScope::User);
        assert_eq!(read.folder_disabled, HashSet::from(["local-a".to_string()]));
        // Only servers Autonomics can carry are listed.
        let servers = read_agent_mcp_servers(
            McpConfigAgent::Claude,
            &ctx,
            Some(cwd),
            &|project| project != "/repo/a",
            false,
        );
        let listed: Vec<&str> = servers
            .iter()
            .map(|server| server.config_name.as_str())
            .collect();
        assert_eq!(listed, vec!["global", "local-a"]);
        assert_eq!(
            servers[1].source.key_path,
            vec!["projects", "/repo/a", "mcpServers", "local-a"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        );
        assert!(servers[1].source.disabled);
        // Another folder's servers are not this one's.
        let elsewhere = read_agent_mcp_server_names(
            McpConfigAgent::Claude,
            &ctx,
            Some(Path::new("/repo/b")),
            &|project| project != "/repo/b",
        );
        let names: Vec<&str> = elsewhere
            .names
            .iter()
            .map(|name| name.name.as_str())
            .collect();
        assert_eq!(names, vec!["global", "local-b"]);
        assert!(elsewhere.folder_disabled.is_empty());
        // With no folder, no project block is read.
        let nowhere = read_agent_mcp_server_names(McpConfigAgent::Claude, &ctx, None, &|_| true);
        assert_eq!(nowhere.names.len(), 1);
        // A project file of its own.
        let repo = dir.path().join("repo");
        write(
            &repo.join(".mcp.json"),
            r#"{"mcpServers": {"repo-one": {"command": "uvx", "args": ["srv"]}}}"#,
        );
        let project = read_agent_project_mcp_servers(McpConfigAgent::Claude, &repo);
        assert_eq!(project[0].config_name, "repo-one");
        assert_eq!(project[0].source.scope, ConfigScope::Project);
        assert_eq!(
            read_agent_project_mcp_server_names(McpConfigAgent::Claude, &repo),
            HashSet::from(["repo-one".to_string()])
        );
    }

    #[test]
    fn codex_and_grok_read_toml_tables_with_their_switches() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        write(
            &home.join(".codex").join("config.toml"),
            "[mcp_servers.x]\ncommand = \"npx\"\nargs = [\"-y\", \"x\"]\n[mcp_servers.y]\nurl = \"https://y.test\"\nhttp_headers = { Authorization = \"Bearer t\" }\n",
        );
        // In TOML a top-level key must come before the first table.
        write(
            &home.join(".grok").join("config.toml"),
            "disabled_mcp_servers = [\"off\"]\ndisabled_mcp_tools = { limited = [\"a\"] }\n[mcp_servers.on]\ncommand = \"npx\"\n[mcp_servers.off]\ncommand = \"npx\"\n[mcp_servers.limited]\ncommand = \"npx\"\n",
        );
        let env = BTreeMap::new();
        let ctx = context(home, &env);
        let servers = read_agent_mcp_servers(McpConfigAgent::Codex, &ctx, None, &no_skip, false);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[1].config_name, "y");
        assert_eq!(servers[1].server.detail(), "https://y.test");
        let servers = read_agent_mcp_servers(McpConfigAgent::Grok, &ctx, None, &no_skip, false);
        let mut listed: Vec<&str> = servers
            .iter()
            .map(|server| server.config_name.as_str())
            .collect();
        listed.sort();
        assert_eq!(
            listed,
            vec!["off", "on"],
            "a tool-limited entry is never imported"
        );
        let off = servers
            .iter()
            .find(|server| server.config_name == "off")
            .unwrap();
        assert!(off.source.disabled);
        let read = read_agent_mcp_server_names(McpConfigAgent::Grok, &ctx, None, &no_skip);
        // Every name is taken; none of these entries is one of Autonomics's bridges.
        let mut names: Vec<&str> = read.names.iter().map(|name| name.name.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["limited", "off", "on"]);
        assert!(
            read.names
                .iter()
                .filter(|name| name.disabled)
                .map(|name| name.name.as_str())
                .eq(["off"])
        );
        assert!(read.bridges.is_empty());
        // A file that does not parse lists nothing and fails nothing.
        write(&home.join(".cursor").join("mcp.json"), "{not json");
        assert!(
            read_agent_mcp_servers(McpConfigAgent::Cursor, &ctx, None, &no_skip, false).is_empty()
        );
    }

    #[test]
    fn an_agents_own_config_takes_every_name_and_the_servers_its_bridges_serve() {
        use crate::mcp::file_entry::entry_name;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let state = Path::new("/state");
        let file = home.join(".cursor").join("mcp.json");
        let bridge = |name: &str, extra: &str| {
            format!(
                "\"{}\": {{\"command\": \"/usr/bin/autonomics\", \"args\": [\"mcp\", \"connect\", \"id\", \"--agent\", \"cursor\"], \"env\": {{\"AUTONOMICS_STATE_DIR\": \"/state\"}}{extra}}}",
                entry_name(name, state)
            )
        };
        write(
            &file,
            &format!(
                r#"{{"mcpServers": {{
                  // the user's own
                  "mine": {{"command": "npx"}},
                  "${{KEEP}}": {{"command": "npx", "env": {{"A": "${{A}}"}}}},
                  {},
                  {},
                  {},
                  "another-autonomics-000000": {{"command": "autonomics", "args": ["mcp", "connect", "id"], "env": {{"AUTONOMICS_STATE_DIR": "/elsewhere"}}}}
                }}}}"#,
                bridge("linear", ""),
                bridge("off", r#", "disabled": true"#),
                bridge("limited", r#", "disabledTools": ["x"]"#)
            ),
        );
        let env = BTreeMap::new();
        let config = agent_own_mcp_config("cursor", home, &env, Some("/anywhere"), state);
        let names: HashSet<&str> = config.names.iter().map(String::as_str).collect();
        // Every name is taken, even one whose entry Autonomics cannot carry;
        // Autonomics's own bridges are not the user's.
        assert!(names.contains("mine"));
        assert!(names.contains("${KEEP}"));
        assert_eq!(config.names.len(), 6);
        // Every bridged host server is bridged, switched off or not.
        let mut bridged = config.bridged.clone();
        bridged.sort();
        assert_eq!(bridged, vec!["limited", "linear", "off"]);
        assert_eq!(config.disabled_bridged, vec!["off"]);
        assert_eq!(config.restricted_bridged, vec!["limited"]);
        // Every bridge entry is Autonomics's own, whichever install it pins.
        assert_eq!(config.autonomics_owned.len(), 4);
        let mut taken: Vec<String> =
            agent_own_mcp_server_names("cursor", home, &env, Some("/anywhere"), state);
        taken.sort();
        // The agent's own names, plus the host servers its files bridge.
        let mut expected: Vec<String> = config.names.clone();
        expected.extend(config.bridged.iter().cloned());
        expected.sort();
        assert_eq!(taken, expected);
        // A harness Autonomics reads no config for takes nothing.
        assert!(
            agent_own_mcp_config("kimi", home, &env, Some("/anywhere"), state)
                .names
                .is_empty()
        );
    }

    #[test]
    fn discovery_merges_one_server_across_agents_and_keeps_two_copies_apart() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        write(
            &home.join(".cursor").join("mcp.json"),
            r#"{"mcpServers": {"linear": {"url": "https://mcp.linear.app/mcp"}, "copy": {"command": "npx", "args": ["-y", "a"]}}}"#,
        );
        write(
            &home.join(".claude.json"),
            r#"{"mcpServers": {"linear": {"url": "https://mcp.linear.app/mcp"}, "copy": {"command": "npx", "args": ["-y", "b"]}}}"#,
        );
        let env = BTreeMap::new();
        let ctx = context(home, &env);
        let rows = discover_agent_mcp_servers(&ctx, &no_skip);
        let by_name = |name: &str| {
            rows.iter()
                .filter(|row| row.name == name)
                .collect::<Vec<_>>()
        };
        let linear = by_name("linear");
        assert_eq!(linear.len(), 1);
        assert_eq!(linear[0].agents, vec!["claude", "cursor"]);
        assert_eq!(linear[0].files.len(), 2);
        assert_eq!(linear[0].detail, "https://mcp.linear.app/mcp");
        assert_eq!(linear[0].transport, McpTransport::Http);
        assert_eq!(linear[0].key.len(), 22);
        // Two copies that differ are two rows, so moving one never drops the other.
        let copies = by_name("copy");
        assert_eq!(copies.len(), 2);
        assert_ne!(copies[0].key, copies[1].key);
        assert_eq!(copies[0].agents.len(), 1);
        assert!(rows.iter().all(|row| row.movable));
    }
}

#[test]
fn names_narrow_to_what_the_list_accepts_and_fall_back_to_the_detail() {
    assert_eq!(mcp_server_name_from_config_name("linear", "x"), "linear");
    assert_eq!(
        mcp_server_name_from_config_name("my.server", "x"),
        "my-server"
    );
    assert_eq!(
        mcp_server_name_from_config_name("My Server", "x"),
        "My-Server"
    );
    assert_eq!(mcp_server_name_from_config_name("-lead-", "x"), "lead");
    assert_eq!(
        mcp_server_name_from_config_name("我的", "https://mcp.notion.com/mcp"),
        "notion"
    );
    assert_eq!(
        mcp_server_name_from_config_name("...", "npx -y @sentry/mcp-server@2"),
        "sentry"
    );
    assert_eq!(name_from_detail("npx -y @scope/mcp-server"), "scope");
    assert_eq!(name_from_detail("https://mcp.linear.app/mcp"), "linear");
    assert_eq!(
        name_from_detail("npx -y @modelcontextprotocol/server-everything"),
        "everything"
    );
    // The first non-flag word after the program is the package.
    assert_eq!(name_from_detail("docker run ghcr.io/x/y-mcp:1"), "run");
    assert_eq!(name_from_detail("??"), "tool");

    let mut taken = HashSet::from(["linear".to_string(), "linear-2".to_string()]);
    assert_eq!(free_server_name("linear", &taken), "linear-3");
    taken.insert("linear-3".into());
    assert_eq!(free_server_name("other", &taken), "other");
    let long = "l".repeat(64);
    taken.insert(long.clone());
    let freed = free_server_name(&long, &taken);
    assert!(freed.len() <= 64 && freed.ends_with("-2") && !taken.contains(&freed));
}
