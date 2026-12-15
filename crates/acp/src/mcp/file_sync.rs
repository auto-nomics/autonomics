//! Keeping Autonomics's servers in a harness's own MCP file (Orca
//! `agent-files/mcp-agent-file-sync.ts`, `mcp-agent-file-text.ts` and
//! `mcp-agent-file-ledger.ts`).
//!
//! Grok's, Cursor's and Droid's terminal CLIs read MCP servers only from
//! their own file, so once the user allows it per harness, Autonomics keeps
//! one `autonomics mcp connect` entry per server there (on for that
//! harness), and takes them back out when the server goes, is turned off for
//! the harness, or the consent is withdrawn. Entries another Autonomics or
//! the user owns are never touched.
//!
//! Blocking file operations: call `sync_agent_files` off the runtime thread.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;
use crate::mcp::agent_configs::{
    AgentMcpConfigContext, AgentMcpDialect, ConfigFormat, McpConfigAgent, agent_mcp_config_entry,
    agent_mcp_config_locations, parse_agent_mcp_config_text,
};
use crate::mcp::config_file::{
    AgentConfigRemoval, create_agent_config, is_crash_blanked, read_agent_config_backup_text,
    read_agent_config_text, remove_agent_config_if_unchanged, restore_held_agent_config,
    write_agent_config_if_unchanged,
};
use crate::mcp::credentials::write_private_file;
use crate::mcp::file_entry::{
    FileEntry, FileInstance, INSTANCE_ENV, entry_name, held_path, host_server_name_of_entry,
    toml_markers,
};
use crate::mcp::json_edit::{
    JsonText, insert_properties, remove_empty_object_property, remove_properties,
};
use crate::mcp::types::{MCP_FILE_AGENTS, McpFileAgent};
use crate::storage::HostMcpRecord;

/// A file that changes under every attempt is left for the next change to sync.
const ATTEMPTS: usize = 3;

/// The servers' table in each harness's file.
fn servers_key(agent: McpFileAgent) -> &'static str {
    match agent {
        McpFileAgent::Grok => "mcp_servers",
        _ => "mcpServers",
    }
}

fn format_is_toml(agent: McpFileAgent) -> bool {
    agent == McpFileAgent::Grok
}

fn format_of(agent: McpFileAgent) -> ConfigFormat {
    if format_is_toml(agent) {
        ConfigFormat::Toml
    } else {
        ConfigFormat::Json
    }
}

fn dialect_of(agent: McpFileAgent) -> AgentMcpDialect {
    if format_is_toml(agent) {
        AgentMcpDialect::GrokToml
    } else {
        AgentMcpDialect::McpJson
    }
}

/// This Autonomics's marker lines in a TOML file, when the file has them.
fn markers_of(agent: McpFileAgent, state_dir: &Path) -> Option<(String, String)> {
    format_is_toml(agent).then(|| toml_markers(state_dir))
}

/// How the entry is spelled in the harness's file: Droid wants its transport named.
pub fn file_value(agent: McpFileAgent, entry: &FileEntry) -> JsonText {
    let mut fields = Vec::new();
    if agent == McpFileAgent::Droid {
        fields.push(("type".to_string(), JsonText::string("stdio")));
    }
    fields.push((
        "command".to_string(),
        JsonText::string(entry.command.clone()),
    ));
    fields.push((
        "args".to_string(),
        JsonText::Array(
            entry
                .args
                .iter()
                .map(|arg| JsonText::string(arg.clone()))
                .collect(),
        ),
    ));
    fields.push((
        "env".to_string(),
        JsonText::Object(
            entry
                .env
                .iter()
                .map(|(key, value)| (key.clone(), JsonText::string(value.clone())))
                .collect(),
        ),
    ));
    JsonText::Object(fields)
}

/// The file's server names; `None` when the text doesn't parse as its format.
pub fn file_server_names(agent: McpFileAgent, text: &str) -> Option<HashSet<String>> {
    let parsed = parse_agent_mcp_config_text(text, format_of(agent))?;
    Some(
        parsed
            .get(servers_key(agent))
            .and_then(Value::as_object)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default(),
    )
}

/// The file's names that hold another Autonomics's bridge entry (one pinned
/// to another state folder).
pub fn other_instances_server_names(
    agent: McpFileAgent,
    text: &str,
    state_dir: &Path,
) -> HashSet<String> {
    // The names are read again below with the entries; this only fails on
    // a file that does not parse.
    if file_server_names(agent, text).is_none() {
        return HashSet::new();
    }
    let Some(parsed) = parse_agent_mcp_config_text(text, format_of(agent)) else {
        return HashSet::new();
    };
    let dialect = dialect_of(agent);
    let servers = parsed.get(servers_key(agent)).and_then(Value::as_object);
    let Some(servers) = servers else {
        return HashSet::new();
    };
    servers
        .iter()
        .filter_map(|(name, raw)| {
            let server = agent_mcp_config_entry(name, raw, dialect)?.server;
            let owned = match &server {
                crate::mcp::types::HostServerDef::Command { env, .. } => {
                    crate::mcp::agent_configs::has_bridge_command(&server)
                        || env.contains_key(INSTANCE_ENV)
                }
                _ => false,
            };
            let pinned = match &server {
                crate::mcp::types::HostServerDef::Command { env, .. } => {
                    env.get(INSTANCE_ENV).map(String::as_str)
                        != Some(state_dir.to_string_lossy().as_ref())
                }
                _ => false,
            };
            (owned && pinned).then(|| name.clone())
        })
        .collect()
}

/// Whether a JSON file holds any entry identifiable as this Autonomics's (when
/// no ledger record exists).
pub fn has_own_json_entries(agent: McpFileAgent, text: &str, state_dir: &Path) -> bool {
    if format_is_toml(agent) {
        return false;
    }
    let Some(parsed) = parse_agent_mcp_config_text(text, ConfigFormat::Json) else {
        return false;
    };
    let Some(servers) = parsed.get(servers_key(agent)).and_then(Value::as_object) else {
        return false;
    };
    servers.iter().any(|(name, raw)| {
        agent_mcp_config_entry(name, raw, AgentMcpDialect::McpJson).is_some_and(|entry| {
            crate::mcp::agent_configs::has_bridge_command(&entry.server)
                && entry.server.credential_id().is_none()
                && host_server_name_of_entry(name, env_of(&entry.server), state_dir).is_some()
        })
    })
}

fn env_of(server: &crate::mcp::types::HostServerDef) -> Option<&BTreeMap<String, String>> {
    match server {
        crate::mcp::types::HostServerDef::Command { env, .. } => Some(env),
        _ => None,
    }
}

/// `text` without this Autonomics's entries: its marker block in TOML; in
/// JSON each entry that still holds what the ledger says Autonomics wrote
/// (`owned`) or what it would write now (`recognized`), or when no ledger
/// exists entries identifiable as this Autonomics's, then the servers' table
/// when Autonomics added it and nothing else, not even a comment, is left in it.
pub fn without_own_entries(
    agent: McpFileAgent,
    state_dir: &Path,
    text: &str,
    owned: &BTreeMap<String, Value>,
    recognized: &BTreeMap<String, JsonText>,
    added_table: bool,
    unrecorded_state_dir: Option<&Path>,
) -> String {
    if let Some((start_marker, end_marker)) = markers_of(agent, state_dir) {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (start, stop) in marker_blocks(text, &start_marker, &end_marker) {
            out.push_str(&text[at..start]);
            at = stop;
        }
        out.push_str(&text[at..]);
        return out;
    }
    let Some(parsed) = parse_agent_mcp_config_text(text, ConfigFormat::Json) else {
        return text.to_string();
    };
    let Some(servers) = parsed.get(servers_key(agent)).and_then(Value::as_object) else {
        return text.to_string();
    };
    let key = servers_key(agent);
    let ours: Vec<&str> = servers
        .iter()
        .filter(|(name, value)| {
            owned.get(*name).is_some_and(|owned| owned == *value)
                || recognized
                    .get(*name)
                    .is_some_and(|recognized| &recognized.to_value() == *value)
                || unrecorded_state_dir.is_some_and(|state_dir| {
                    agent_mcp_config_entry(name, value, AgentMcpDialect::McpJson).is_some_and(
                        |entry| {
                            crate::mcp::agent_configs::has_bridge_command(&entry.server)
                                && host_server_name_of_entry(name, env_of(&entry.server), state_dir)
                                    .is_some()
                        },
                    )
                })
        })
        .map(|(name, _)| name.as_str())
        .collect();
    let next = remove_properties(text, &[key], &ours);
    if added_table {
        remove_empty_object_property(&next, &[key])
    } else {
        next
    }
}

/// The terminated marker blocks of this Autonomics in a TOML file: from its
/// start-marker line through its end-marker line.
fn marker_blocks(text: &str, start_marker: &str, end_marker: &str) -> Vec<(usize, usize)> {
    let mut blocks = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(start_marker) {
        let start = at + start;
        // A marker is a whole line.
        if start > 0 && !text[..start].ends_with('\n') {
            at = start + start_marker.len();
            continue;
        }
        let Some(end) = text[start..].find(end_marker) else {
            break;
        };
        let end_line = start + end;
        // Through the end of that line.
        let stop = text[end_line..]
            .find('\n')
            .map_or(text.len(), |found| end_line + found + 1);
        blocks.push((start, stop));
        at = stop;
    }
    blocks
}

fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// One entry as a TOML table.
fn toml_table(name: &str, entry: &FileEntry, eol: &str) -> String {
    let env = entry
        .env
        .iter()
        .map(|(key, value)| format!("{key} = {}", toml_string(value)))
        .collect::<Vec<_>>()
        .join(", ");
    [
        format!("[mcp_servers.{name}]"),
        format!("command = {}", toml_string(&entry.command)),
        format!(
            "args = [{}]",
            entry
                .args
                .iter()
                .map(|arg| toml_string(arg))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        format!("env = {{ {env} }}"),
    ]
    .join(eol)
}

/// Whether the file already has a servers' table (Orca's TOML block never adds one).
pub fn has_servers_table(agent: McpFileAgent, text: &str) -> bool {
    if format_is_toml(agent) {
        return true;
    }
    parse_agent_mcp_config_text(text, ConfigFormat::Json)
        .is_some_and(|parsed| parsed.contains_key(servers_key(agent)))
}

/// Nothing of the user's is in it, not even a comment: the file Autonomics
/// made can go.
pub fn is_empty_file(agent: McpFileAgent, text: &str) -> bool {
    if format_is_toml(agent) {
        text.trim().is_empty()
    } else {
        let trimmed = text.trim();
        trimmed == "{}"
            || (trimmed.starts_with('{')
                && trimmed.ends_with('}')
                && trimmed[1..trimmed.len() - 1].trim().is_empty())
    }
}

/// `base` (null: no file) with `entries` added, by name; entry names are TOML
/// bare keys. `None` when the JSON has no object to add them to.
pub fn with_own_entries(
    agent: McpFileAgent,
    state_dir: &Path,
    base: Option<&str>,
    entries: &BTreeMap<String, JsonText>,
) -> Option<String> {
    if format_is_toml(agent) {
        let text = base.unwrap_or("");
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        // The entries' names and commands are known here; their tables are
        // rebuilt from the values.
        let tables: Vec<String> = entries
            .iter()
            .map(|(name, value)| {
                let value = value.to_value();
                let command = value.get("command").and_then(Value::as_str).unwrap_or("");
                let args: Vec<String> = value
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let env: BTreeMap<String, String> = value
                    .get("env")
                    .and_then(Value::as_object)
                    .map(|map| {
                        map.iter()
                            .filter_map(|(key, item)| {
                                Some((key.clone(), item.as_str()?.to_string()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                toml_table(
                    name,
                    &FileEntry {
                        command: command.to_string(),
                        args,
                        env,
                    },
                    eol,
                )
            })
            .collect();
        let (start_marker, end_marker) = toml_markers(state_dir);
        let block = [
            start_marker,
            tables.join(&format!("{eol}{eol}")),
            end_marker,
        ]
        .join(eol);
        let lead = if text.is_empty() {
            String::new()
        } else if text.ends_with('\n') {
            eol.to_string()
        } else {
            format!("{eol}{eol}")
        };
        return Some(format!("{text}{lead}{block}{eol}"));
    }
    let key = servers_key(agent);
    let properties: Vec<(&str, JsonText)> = entries
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    match base {
        None => Some(format!(
            "{}\n",
            JsonText::Object(vec![(
                key.to_string(),
                JsonText::Object(
                    entries
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                )
            )])
            .render("  ")
        )),
        Some(base) if has_servers_table(agent, base) => {
            insert_properties(base, &[key], &properties)
        }
        Some(base) => insert_properties(
            base,
            &[],
            &[(
                key,
                JsonText::Object(
                    entries
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                ),
            )],
        ),
    }
}

/// What this Autonomics last wrote into a harness's MCP file, and the file as
/// it was before: enough to take exactly its own entries back out. An
/// unreadable ledger records nothing, so it can only ever leave an entry
/// behind, never take a user's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub agent: McpFileAgent,
    /// No file was there before Autonomics's first entry.
    pub created: bool,
    /// The JSON file had no servers' table before Autonomics added one.
    pub added_table: bool,
    /// The file without Autonomics's entries (null: no file), as of Autonomics's last write.
    #[serde(default)]
    pub before: Option<String>,
    /// The whole file as Autonomics last wrote it; while it still reads so, `before` is exact.
    pub written: String,
    /// Each entry's value as written, by name (JSON files, which have no markers).
    #[serde(default)]
    pub entries: BTreeMap<String, Value>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Ledger {
    version: u32,
    #[serde(default)]
    files: BTreeMap<String, FileRecord>,
}

/// The ledger beside the host's server list. It holds copies of the agents'
/// files, which can carry tokens, so it is owner-only and replaced whole.
pub struct FileLedger {
    path: PathBuf,
}

impl FileLedger {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("mcp").join("agent-files-ledger.json"),
        }
    }

    pub fn read(&self) -> BTreeMap<String, FileRecord> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<Ledger>(&text).ok())
            .filter(|ledger| ledger.version == 1)
            .map(|ledger| ledger.files)
            .unwrap_or_default()
    }

    pub fn set(&self, config_path: &str, record: Option<FileRecord>) -> Result<()> {
        let mut files = self.read();
        if files.get(config_path) == record.as_ref() {
            return Ok(());
        }
        match &record {
            Some(record) => {
                files.insert(config_path.to_string(), record.clone());
            }
            None => {
                if files.remove(config_path).is_none() {
                    return Ok(());
                }
            }
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| crate::error::AcpError::Storage(format!("create ledger dir: {e}")))?;
        }
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&Ledger { version: 1, files })
                .map_err(|e| crate::error::AcpError::Storage(e.to_string()))?
        );
        write_private_file(&self.path, text.as_bytes(), false)
    }
}

/// Unrecorded files already proven to have no orphaned entries for this
/// Autonomics this run.
fn checked_clean() -> &'static Mutex<HashSet<String>> {
    static CHECKED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    CHECKED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn mark_unrecorded_clean(key: &str) {
    let mut checked = checked_clean().lock().unwrap_or_else(|p| p.into_inner());
    if checked.len() >= 64 {
        checked.clear();
    }
    checked.insert(key.to_string());
}

/// Empty, whitespace, or a crash's NUL bytes.
fn is_blank(text: &str) -> bool {
    text.replace('\0', "").trim().is_empty()
}

/// The text the edit starts from; only the real bytes are compared when publishing.
fn edit_base(
    agent: McpFileAgent,
    current: Option<&str>,
    last_written: Option<&str>,
) -> Option<String> {
    let current = current?;
    if !is_blank(current) {
        return Some(current.to_string());
    }
    // A crash can leave a file holding only NULs (Orca #18766): Autonomics's
    // last write keeps the user's text in its `before`; without one it is as
    // if there were no file (empty text for TOML).
    if current.contains('\0') {
        return last_written
            .map(ToOwned::to_owned)
            .or_else(|| format_is_toml(agent).then(String::new));
    }
    // Whitespace still parses as TOML. An empty JSON file counts as none, so
    // servers the user removed by emptying it are never written back.
    format_is_toml(agent).then(|| current.to_string())
}

/// What a file sync reads and writes.
pub struct SyncDeps<'a> {
    pub instance: &'a FileInstance,
    pub home_dir: &'a Path,
    pub env: &'a BTreeMap<String, String>,
    /// Per harness: whether the user let Autonomics keep its servers in that
    /// harness's own MCP file.
    pub consent: &'a BTreeMap<String, bool>,
    pub records: &'a [HostMcpRecord],
    pub ledger: &'a FileLedger,
}

/// Sync now: the files of every harness the user allowed, one at a time.
/// Answers what it did, for the log. Blocking; run it off the runtime thread.
pub fn sync_agent_files(deps: &SyncDeps<'_>) -> Vec<String> {
    let mut log = Vec::new();
    let mut files = deps.ledger.read();
    for agent in MCP_FILE_AGENTS {
        let allowed = deps.consent.get(agent.as_str()).copied() == Some(true);
        if allowed && deps.instance.launcher.is_none() {
            log.push(format!(
                "[mcp-servers] Autonomics's CLI wasn't found, so {}'s MCP file is left as it is",
                agent.as_str()
            ));
            continue;
        }
        let launcher = deps
            .instance
            .launcher
            .as_ref()
            .map(|launcher| launcher.to_string_lossy().to_string())
            .unwrap_or_default();
        let shim = cfg!(windows)
            && launcher.rsplit(['/', '\\']).next().is_some_and(|name| {
                name.to_ascii_lowercase().ends_with(".cmd")
                    || name.to_ascii_lowercase().ends_with(".bat")
            });
        let mut wanted: BTreeMap<String, FileEntry> = BTreeMap::new();
        if allowed {
            for record in deps
                .records
                .iter()
                .filter(|record| !record.agents_off.iter().any(|off| off == agent.as_str()))
            {
                wanted.insert(
                    entry_name(&record.name, &deps.instance.state_dir),
                    deps.instance.entry(&record.id, agent.as_str(), shim),
                );
            }
        }
        // A file Autonomics wrote where the harness's home folder used to
        // point loses its entries too.
        let retired: Vec<String> = files
            .iter()
            .filter(|(path, record)| {
                record.agent == agent
                    && path.as_str() != agent_file_path(agent, deps).to_string_lossy()
            })
            .map(|(path, _)| path.clone())
            .collect();
        for path in &retired {
            let _ = sync_file(
                agent,
                Path::new(path),
                &BTreeMap::new(),
                deps,
                None,
                &mut log,
                &mut files,
            );
        }
        // Reuse a known record only if no other file operation has intervened.
        let current = if retired.is_empty() {
            files
                .get(&agent_file_path(agent, deps).to_string_lossy().to_string())
                .cloned()
        } else {
            None
        };
        let path = agent_file_path(agent, deps);
        let _ = sync_file(
            agent,
            &path,
            &wanted,
            deps,
            current.as_ref(),
            &mut log,
            &mut files,
        );
    }
    log
}

/// Where the harness's MCP file is on this host.
pub fn agent_file_path(agent: McpFileAgent, deps: &SyncDeps<'_>) -> PathBuf {
    agent_file_path_in(agent, deps.home_dir, deps.env)
}

pub fn agent_file_path_in(
    agent: McpFileAgent,
    home_dir: &Path,
    env: &BTreeMap<String, String>,
) -> PathBuf {
    let config_agent =
        McpConfigAgent::for_preset(agent.as_str()).expect("a file agent is a config agent");
    let context = AgentMcpConfigContext { home_dir, env };
    agent_mcp_config_locations(config_agent, &context, None)
        .into_iter()
        .next()
        .map(|location| location.path)
        .unwrap_or_else(|| home_dir.join(format!(".{}/mcp.json", agent.as_str())))
}

/// A file that changes under every attempt is left for the next change to sync.
fn sync_file(
    agent: McpFileAgent,
    path: &Path,
    wanted: &BTreeMap<String, FileEntry>,
    deps: &SyncDeps<'_>,
    current: Option<&FileRecord>,
    log: &mut Vec<String>,
    files: &mut BTreeMap<String, FileRecord>,
) -> std::result::Result<(), ()> {
    for attempt in 0..ATTEMPTS {
        let known = if attempt == 0 { current } else { None };
        match sync_file_once(agent, path, wanted, deps, known, log, files) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(()) => return Err(()),
        }
    }
    log.push(format!(
        "[mcp-servers] {} kept changing; it syncs again on the next change",
        path.display()
    ));
    Ok(())
}

/// False when the file changed while it was being written, so the caller
/// reads it again.
#[allow(clippy::too_many_arguments)]
fn sync_file_once(
    agent: McpFileAgent,
    path: &Path,
    wanted: &BTreeMap<String, FileEntry>,
    deps: &SyncDeps<'_>,
    current_record: Option<&FileRecord>,
    log: &mut Vec<String>,
    files: &mut BTreeMap<String, FileRecord>,
) -> std::result::Result<bool, ()> {
    let path_text = path.to_string_lossy().to_string();
    let record = current_record
        .cloned()
        .or_else(|| files.get(&path_text).cloned());
    let clean_key = format!("{}\0{}", deps.instance.state_dir.display(), path_text);
    if record.is_some() || !wanted.is_empty() {
        checked_clean()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&clean_key);
    }
    let held = held_path(path, &deps.instance.state_dir);
    if let Some(record) = &record {
        // A removal that stopped mid-way (a quit or crash) left the file
        // held: it goes back first.
        if restore_held_agent_config(&held, path).is_err() {
            return Ok(true);
        }
        let _ = record;
    }
    let nothing_to_do = record.is_none() && wanted.is_empty();
    if nothing_to_do
        && checked_clean()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&clean_key)
    {
        return Ok(true);
    }
    let current: Option<String> = match read_agent_config_text(path, true) {
        Ok(text) => text,
        Err(_) => return Ok(true),
    };
    // Without a record, the rolling `.bak` holds the only surviving copy of a
    // NUL-filled file's text.
    let last_written: Option<String> = record
        .as_ref()
        .map(|record| record.written.clone())
        .or_else(|| {
            current
                .as_deref()
                .is_some_and(is_crash_blanked)
                .then(|| read_agent_config_backup_text(path).ok().flatten())
                .flatten()
        });
    let base = edit_base(agent, current.as_deref(), last_written.as_deref());
    if nothing_to_do {
        let base_text = base.as_deref().unwrap_or("");
        let clean = base.is_none()
            || (if let Some((start_marker, _)) = markers_of(agent, &deps.instance.state_dir) {
                !base_text.contains(&start_marker)
            } else {
                !base_text.contains(INSTANCE_ENV)
                    && !has_own_json_entries(agent, base_text, &deps.instance.state_dir)
            });
        if clean {
            mark_unrecorded_clean(&clean_key);
            return Ok(true);
        }
    }
    let (start_marker, _) = toml_markers(&deps.instance.state_dir);
    let _ = start_marker;
    if base.is_some() && file_server_names(agent, base.as_deref().unwrap_or("")).is_none() {
        log.push(format!(
            "[mcp-servers] {} doesn't parse, so Autonomics leaves it as it is",
            path.display()
        ));
        return Ok(true);
    }
    let recognized: BTreeMap<String, JsonText> = wanted
        .iter()
        .map(|(name, entry)| (name.clone(), file_value(agent, entry)))
        .collect();
    // Untouched since Autonomics's last write, the file goes back to exactly
    // what it was; edited since, only Autonomics's own entries come out and
    // the user's edits stay.
    let before: Option<String> = match (&record, &base) {
        (Some(record), Some(base)) if *base == record.written => record.before.clone(),
        (_, base) => base.as_ref().map(|base| {
            without_own_entries(
                agent,
                &deps.instance.state_dir,
                base,
                &record
                    .as_ref()
                    .map(|record| record.entries.clone())
                    .unwrap_or_default(),
                &recognized,
                record
                    .as_ref()
                    .map(|record| record.added_table)
                    .unwrap_or(false),
                record
                    .is_none()
                    .then_some(deps.instance.state_dir.as_path()),
            )
        }),
    };
    let created = base.is_none()
        || record
            .as_ref()
            .map(|record| record.created)
            .unwrap_or(false);
    // Not knowing what was there (no file): nothing is taken.
    let taken: Option<HashSet<String>> = match &before {
        None => Some(HashSet::new()),
        Some(before) => file_server_names(agent, before),
    };
    // A name the user (or another Autonomics) already uses stays theirs, and
    // so does a server name the user keeps in the harness itself: that server
    // runs from there, not twice. Another Autonomics's bridge entry under the
    // bare name (an older build) doesn't count as the user's; a copy of this
    // Autonomics's own entry the user renamed does.
    let other_names = before
        .as_deref()
        .map(|before| other_instances_server_names(agent, before, &deps.instance.state_dir))
        .unwrap_or_default();
    let adding: BTreeMap<String, FileEntry> = wanted
        .iter()
        .filter(|(name, entry)| {
            let server_name =
                host_server_name_of_entry(name, Some(&entry.env), &deps.instance.state_dir)
                    .unwrap_or_else(|| (*name).clone());
            let entry_taken = taken.as_ref().is_some_and(|taken| taken.contains(*name));
            let server_taken = taken
                .as_ref()
                .is_some_and(|taken| taken.contains(&server_name));
            !entry_taken && (!server_taken || other_names.contains(&server_name))
        })
        .map(|(name, entry)| (name.clone(), entry.clone()))
        .collect();
    let adding_values: BTreeMap<String, JsonText> = adding
        .keys()
        .map(|name| {
            (
                name.clone(),
                recognized
                    .get(name)
                    .cloned()
                    .unwrap_or(JsonText::Object(vec![])),
            )
        })
        .collect();
    let added = if !adding.is_empty() {
        with_own_entries(
            agent,
            &deps.instance.state_dir,
            before.as_deref(),
            &adding_values,
        )
    } else {
        before.clone()
    };
    if taken.is_none() || (!adding.is_empty() && added.is_none()) {
        log.push(format!(
            "[mcp-servers] Autonomics's entries wouldn't fit {}, so it's left as it is",
            path.display()
        ));
        return Ok(true);
    }
    // A file Autonomics made goes once nothing of the user's is in it.
    let next = if added.is_some()
        && adding.is_empty()
        && created
        && is_empty_file(agent, added.as_deref().unwrap_or(""))
    {
        None
    } else {
        added
    };
    let removal =
        AgentConfigRemoval::for_target(path, if format_is_toml(agent) { "" } else { "{}\n" });
    if next != current && !publish(path, next.as_deref(), current.as_deref(), &removal) {
        return Ok(false);
    }
    let next_record = if next.is_some() && !adding.is_empty() {
        Some(FileRecord {
            agent,
            created,
            added_table: record
                .as_ref()
                .map(|record| record.added_table)
                .unwrap_or_else(|| {
                    before.is_none() || !has_servers_table(agent, before.as_deref().unwrap_or(""))
                }),
            before: before.clone(),
            written: next.clone().unwrap_or_default(),
            entries: adding
                .keys()
                .map(|name| {
                    (
                        name.clone(),
                        adding_values
                            .get(name)
                            .map(|value| value.to_value())
                            .unwrap_or(Value::Null),
                    )
                })
                .collect(),
        })
    } else {
        None
    };
    if deps.ledger.set(&path_text, next_record.clone()).is_err() {
        return Ok(true);
    }
    match &next_record {
        Some(record) => {
            files.insert(path_text, record.clone());
        }
        None => {
            files.remove(&path_text);
        }
    }
    Ok(true)
}

/// Writes `next` (None deletes the file) only while the file still holds `current`.
fn publish(
    path: &Path,
    next: Option<&str>,
    current: Option<&str>,
    removal: &AgentConfigRemoval,
) -> bool {
    match (current, next) {
        (None, next) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            create_agent_config(path, next.unwrap_or("")).unwrap_or(false)
        }
        (Some(current), None) => {
            remove_agent_config_if_unchanged(path, current, removal).unwrap_or(false)
        }
        (Some(current), Some(next)) => {
            write_agent_config_if_unchanged(path, next, current).unwrap_or(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::types::{McpTransport, McpWorkspaces};

    struct Setup {
        _dir: tempfile::TempDir,
        home: PathBuf,
        state: PathBuf,
        instance: FileInstance,
        env: BTreeMap<String, String>,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let state = dir.path().join("state");
        let instance = FileInstance {
            state_dir: state.clone(),
            launcher: Some(dir.path().join("autonomics")),
        };
        Setup {
            home,
            state,
            instance,
            env: BTreeMap::new(),
            _dir: dir,
        }
    }

    fn record(id: &str, name: &str, agents_off: &[&str]) -> HostMcpRecord {
        HostMcpRecord {
            id: id.into(),
            name: name.into(),
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            url: Some(format!("https://{name}.example.test/mcp")),
            credential_id: None,
            shared_process: false,
            enabled: true,
            agents_off: agents_off.iter().map(|off| (*off).to_string()).collect(),
            workspaces: McpWorkspaces::default(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn run(
        setup: &Setup,
        ledger: &FileLedger,
        consent: &BTreeMap<String, bool>,
        records: &[HostMcpRecord],
    ) -> Vec<String> {
        sync_agent_files(&SyncDeps {
            instance: &setup.instance,
            home_dir: &setup.home,
            env: &setup.env,
            consent,
            records,
            ledger,
        })
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn json_of(path: &Path) -> serde_json::Map<String, Value> {
        parse_agent_mcp_config_text(&std::fs::read_to_string(path).unwrap(), ConfigFormat::Json)
            .unwrap()
    }

    #[test]
    fn a_json_file_gains_what_is_on_for_the_harness_and_goes_back_exactly() {
        let setup = setup();
        let ledger = FileLedger::new(&setup.state);
        let file = setup.home.join(".cursor").join("mcp.json");
        let original = "{\n  // my servers\n  \"mcpServers\": {\n    \"mine\": { \"command\": \"npx\" }\n  }\n}\n";
        write(&file, original);
        let consent = BTreeMap::from([("cursor".to_string(), true)]);
        let name = entry_name("linear", &setup.state);
        let log = run(
            &setup,
            &ledger,
            &consent,
            &[
                record("srv-linear1", "linear", &[]),
                record("srv-off-one1", "off-one", &["cursor"]),
            ],
        );
        assert!(log.is_empty(), "{log:?}");
        let servers = json_of(&file)["mcpServers"].as_object().unwrap().clone();
        assert_eq!(servers.len(), 2, "the user's and the one on for Cursor");
        // Off for this harness: not written.
        assert!(!servers.contains_key(&entry_name("off-one", &setup.state)));
        let ours = &servers[&name];
        assert_eq!(
            ours,
            &json!({
                "command": setup.instance.launcher.as_ref().unwrap().to_string_lossy(),
                "args": ["mcp", "connect", "srv-linear1", "--agent", "cursor"],
                "env": { "AUTONOMICS_STATE_DIR": setup.state.to_string_lossy() }
            })
        );
        // The user's own entry and comment are untouched.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("// my servers"));
        assert!(text.contains("\"mine\": { \"command\": \"npx\" }"));
        assert!(ledger.read().contains_key(file.to_string_lossy().as_ref()));
        // The consent withdrawn: the file is exactly what it was.
        let consent = BTreeMap::from([("cursor".to_string(), false)]);
        run(
            &setup,
            &ledger,
            &consent,
            &[record("srv-linear1", "linear", &[])],
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        assert!(ledger.read().is_empty());
    }

    #[test]
    fn a_file_the_user_edited_keeps_their_edits_when_entries_come_out() {
        let setup = setup();
        let ledger = FileLedger::new(&setup.state);
        let file = setup.home.join(".cursor").join("mcp.json");
        write(
            &file,
            "{\"mcpServers\": {\"mine\": {\"command\": \"npx\"}}}\n",
        );
        let on = BTreeMap::from([("cursor".to_string(), true)]);
        let name = entry_name("linear", &setup.state);
        run(
            &setup,
            &ledger,
            &on,
            &[record("srv-linear1", "linear", &[])],
        );
        // The user adds a server of their own and reformats a little.
        let mut edited = std::fs::read_to_string(&file).unwrap();
        edited = edited.replace("\"mine\": {\"command\": \"npx\"}", "\"mine\": {\"command\": \"uvx\"}, // changed\n  \"theirs\": {\"url\": \"https://theirs.test\"}");
        write(&file, &edited);
        // The server leaves the list.
        run(&setup, &ledger, &on, &[]);
        let after = std::fs::read_to_string(&file).unwrap();
        let servers = json_of(&file)["mcpServers"].as_object().unwrap().clone();
        assert_eq!(servers.len(), 2, "the user's two stay: {servers:?}");
        assert_eq!(servers["mine"]["command"], "uvx");
        assert!(servers.contains_key("theirs"));
        assert!(
            !after.contains(&name),
            "Autonomics's entry is gone: {after}"
        );
        assert!(after.contains("// changed"));
    }

    #[test]
    fn grok_gets_a_marker_block_in_its_toml_file() {
        let setup = setup();
        let ledger = FileLedger::new(&setup.state);
        let file = setup.home.join(".grok").join("config.toml");
        let original = "model = \"grok-4\"\n";
        write(&file, original);
        let on = BTreeMap::from([("grok".to_string(), true)]);
        let name = entry_name("linear", &setup.state);
        let (start_marker, end_marker) = toml_markers(&setup.state);
        run(
            &setup,
            &ledger,
            &on,
            &[record("srv-linear1", "linear", &[])],
        );
        let text = std::fs::read_to_string(&file).unwrap();
        let launcher = setup.instance.launcher.as_ref().unwrap().to_string_lossy();
        let state = setup.state.to_string_lossy();
        assert_eq!(
            text,
            format!(
                "{original}\n{start_marker}\n[mcp_servers.{name}]\ncommand = \"{launcher}\"\nargs = [\"mcp\", \"connect\", \"srv-linear1\", \"--agent\", \"grok\"]\nenv = {{ AUTONOMICS_STATE_DIR = \"{state}\" }}\n{end_marker}\n"
            )
        );
        run(
            &setup,
            &ledger,
            &BTreeMap::from([("grok".to_string(), false)]),
            &[record("srv-linear1", "linear", &[])],
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn droid_names_the_transport_a_taken_name_stays_theirs_and_a_made_file_goes() {
        let setup = setup();
        let ledger = FileLedger::new(&setup.state);
        let file = setup.home.join(".factory").join("mcp.json");
        // No file was there: Autonomics makes one, then removes it when
        // nothing of the user's is in it.
        let on = BTreeMap::from([("droid".to_string(), true)]);
        let name = entry_name("linear", &setup.state);
        run(
            &setup,
            &ledger,
            &on,
            &[record("srv-linear1", "linear", &[])],
        );
        let servers = json_of(&file)["mcpServers"].as_object().unwrap().clone();
        assert_eq!(servers[&name]["type"], "stdio");
        assert!(
            ledger
                .read()
                .get(file.to_string_lossy().as_ref())
                .unwrap()
                .created
        );
        run(&setup, &ledger, &on, &[]);
        assert!(!file.exists(), "a file Autonomics made and emptied goes");
        // A name the user already uses stays theirs: nothing is written over it.
        write(
            &file,
            &format!("{{\"mcpServers\": {{\"{name}\": {{\"command\": \"uvx\"}}}}}}\n"),
        );
        let theirs = std::fs::read_to_string(&file).unwrap();
        let log = run(
            &setup,
            &ledger,
            &on,
            &[record("srv-linear1", "linear", &[])],
        );
        assert!(log.is_empty(), "{log:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), theirs);
        // An unparsable file is left as it is, and said so.
        write(&file, "{oops");
        let log = run(
            &setup,
            &ledger,
            &on,
            &[record("srv-linear1", "linear", &[])],
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{oops");
        assert!(
            log.iter().any(|line| line.contains("doesn't parse")),
            "{log:?}"
        );
    }

    #[test]
    fn a_ledger_holds_what_was_written_and_an_unreadable_one_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = FileLedger::new(dir.path());
        assert!(ledger.read().is_empty());
        let record = FileRecord {
            agent: McpFileAgent::Cursor,
            created: true,
            added_table: true,
            before: None,
            written: "{}\n".into(),
            entries: BTreeMap::from([("x".to_string(), json!({"command": "y"}))]),
        };
        ledger.set("/a", Some(record.clone())).unwrap();
        assert_eq!(ledger.read()["/a"], record);
        // Setting the same again writes nothing new.
        ledger.set("/a", Some(record.clone())).unwrap();
        assert_eq!(ledger.read().len(), 1);
        ledger.set("/a", None).unwrap();
        assert!(ledger.read().is_empty());
        ledger.set("/never-there", None).unwrap();
        // An unreadable ledger records nothing.
        std::fs::write(ledger.path.as_path(), "{not json").unwrap();
        assert!(ledger.read().is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&ledger.path, "{}").unwrap();
            ledger.set("/b", Some(record)).unwrap();
            let mode = std::fs::metadata(&ledger.path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "it holds copies of the agents' files");
        }
        // The text helpers.
        let setup = setup();
        assert!(is_empty_file(McpFileAgent::Cursor, "  {\n}  "));
        assert!(!is_empty_file(McpFileAgent::Cursor, "{\"a\": 1}"));
        assert!(is_empty_file(McpFileAgent::Grok, " \n"));
        assert!(has_servers_table(McpFileAgent::Grok, ""));
        assert!(!has_servers_table(McpFileAgent::Cursor, "{}"));
        assert_eq!(edit_base(McpFileAgent::Cursor, Some("  "), None), None);
        assert_eq!(
            edit_base(McpFileAgent::Cursor, Some("\0\0"), Some("kept")),
            Some("kept".into())
        );
        assert_eq!(
            edit_base(McpFileAgent::Grok, Some("\0"), None),
            Some(String::new())
        );
        assert_eq!(
            edit_base(McpFileAgent::Grok, Some("  "), None),
            Some("  ".into())
        );
        let entry = FileInstance {
            state_dir: setup.state.clone(),
            launcher: None,
        }
        .entry("srv-000001", "cursor", false);
        assert_eq!(
            file_value(McpFileAgent::Cursor, &entry).to_value(),
            json!({
                "command": "",
                "args": ["mcp", "connect", "srv-000001", "--agent", "cursor"],
                "env": { "AUTONOMICS_STATE_DIR": setup.state.to_string_lossy() }
            })
        );
        assert_eq!(toml_string("a\"b\\c\n\u{1}"), "\"a\\\"b\\\\c\\n\\u0001\"");
        assert_eq!(
            file_server_names(McpFileAgent::Grok, "[mcp_servers.x]\ncommand = \"npx\"").unwrap(),
            HashSet::from(["x".to_string()])
        );
        assert!(file_server_names(McpFileAgent::Cursor, "{oops").is_none());
    }

    use serde_json::json;
}
