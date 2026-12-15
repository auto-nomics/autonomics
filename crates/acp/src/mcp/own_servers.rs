//! Harnesses whose ACP server skips its own MCP config, or used to: a session
//! is sent the servers the harness's own files define, read as the harness's
//! terminal reads them (Orca `omp/omp-mcp-servers.ts` and
//! `antigravity/antigravity-own-mcp-servers.ts`).
//!
//! - **OMP** connects only to the servers the client sends, so a session sends
//!   the ones its own `mcp.json` files define. Before 18.12.6 one server that
//!   fails to connect fails `session/new`, so none are sent there.
//! - **Antigravity** before 1.5.26 gave its own sign-in config entries zero
//!   tools, so an older `agy acp` is handed the enabled HTTP/SSE servers from
//!   its `config/mcp_config.json`. From 1.5.26 it loads them itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::mcp::agent_configs::{
    AgentMcpConfigContext, ConfigFormat, McpConfigAgent, agent_mcp_config_locations,
    parse_agent_mcp_config_text, value_at_key_path,
};
use crate::mcp::config_file::read_agent_config_text;
use crate::mcp::types::{McpEnvPair, McpServerSpec};
use crate::mcp::yaml_lite::parse_yaml;
use crate::version::has_reached;

pub const OMP_TOLERATES_FAILED_MCP_SERVERS: &str = "18.12.6";
pub const AGY_LOADS_OWN_HTTP_MCP_SERVERS: &str = "1.5.26";

/// Which harness's own MCP files a preset's sessions read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnMcpLoader {
    Omp,
    Antigravity,
}

pub fn own_mcp_loader_for(preset: &str) -> Option<OwnMcpLoader> {
    match preset {
        "omp" => Some(OwnMcpLoader::Omp),
        "antigravity" => Some(OwnMcpLoader::Antigravity),
        _ => None,
    }
}

/// The harness's own servers to pass at session open; `None` when the harness
/// reads none of its own.
///
/// `version` is the launched CLI's; a loader that needs it (both do) reads
/// nothing without one, since its gate cannot be decided.
pub fn read_own_mcp_servers(
    preset: &str,
    cwd: &Path,
    env: &BTreeMap<String, String>,
    home_dir: &Path,
    version: Option<&str>,
) -> Option<Vec<McpServerSpec>> {
    match own_mcp_loader_for(preset)? {
        OwnMcpLoader::Omp => Some(read_omp_mcp_servers(cwd, env, home_dir, version)),
        OwnMcpLoader::Antigravity => {
            Some(read_antigravity_own_http_servers(env, home_dir, version))
        }
    }
}

// ─── OMP ───────────────────────────────────────────────────────────────────

/// OMP takes a named profile's folder; its name has nothing a path could use.
pub fn normalized_omp_profile(value: Option<&str>) -> Option<String> {
    let profile = value?.trim();
    (!profile.is_empty()
        && !profile.contains(['/', '\\'])
        && profile != "."
        && profile != ".."
        && !profile.contains('\0'))
    .then(|| profile.to_string())
}

/// OMP's agent directory: a named profile's folder under its own home, else
/// `PI_CODING_AGENT_DIR`, else `~/.omp/agent`.
pub fn omp_agent_dir(env: &BTreeMap<String, String>, home_dir: &Path) -> PathBuf {
    let setting = |name: &str| {
        env.get(name)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    match normalized_omp_profile(setting("OMP_PROFILE").or_else(|| setting("PI_PROFILE"))) {
        Some(profile) => setting("PI_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".omp"))
            .join("profiles")
            .join(profile)
            .join("agent"),
        None => setting("PI_CODING_AGENT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".omp").join("agent")),
    }
}

fn record(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// Missing or malformed: OMP skips it too.
fn read_json_object(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(record)
        .unwrap_or_default()
}

/// `None` when OMP itself would refuse to start: its settings file exists but
/// cannot be read or parsed.
fn read_omp_settings(agent_dir: &Path) -> Option<Map<String, Value>> {
    for name in ["config.yml", "config.yaml"] {
        match std::fs::read_to_string(agent_dir.join(name)) {
            Ok(text) => return parse_yaml(&text).ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(Map::new())
}

fn strings(value: Option<&Value>) -> Vec<String> {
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

fn string_record(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(key, item)| Some((key.clone(), item.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// OMP's string forms of `enabled`; anything else counts as unset.
fn omp_flag(value: Option<&Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(Value::String(text)) => match text.to_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// OMP's `${VAR}` and `${VAR:-default}`; an unset plain `${VAR}` stays literal.
fn expand_env(value: &Value, env: &BTreeMap<String, String>) -> Value {
    fn expand(text: &str, env: &BTreeMap<String, String>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            match after.find('}') {
                Some(close) => {
                    let body = &after[..close];
                    let (name, fallback) = match body.split_once(":-") {
                        Some((name, fallback)) => (name, Some(fallback)),
                        None => (body, None),
                    };
                    let found = if name.contains(':') || name.is_empty() {
                        None
                    } else {
                        env.get(name).map(String::as_str)
                    };
                    match (found, fallback) {
                        // An unset plain `${VAR}` stays literal; with a default
                        // an empty value takes it too.
                        (Some(found), None) => out.push_str(found),
                        (Some(found), Some(_)) if !found.is_empty() => out.push_str(found),
                        (_, Some(fallback)) => out.push_str(fallback),
                        (None, None) => {
                            out.push_str("${");
                            out.push_str(body);
                            out.push('}');
                        }
                    }
                    rest = &after[close + 1..];
                }
                None => {
                    out.push_str("${");
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }
    match value {
        Value::String(text) => Value::String(expand(text, env)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| expand_env(item, env)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), expand_env(item, env)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn pairs(map: &BTreeMap<String, String>) -> Vec<McpEnvPair> {
    map.iter()
        .map(|(name, value)| McpEnvPair {
            name: name.clone(),
            value: value.clone(),
        })
        .collect()
}

fn omp_server_source(name: &str, entry: &Map<String, Value>) -> Option<McpServerSpec> {
    // ACP has no working directory for a server, which would then start in the
    // chat's folder.
    if entry.get("cwd").is_some() {
        return None;
    }
    let kind = entry.get("type").and_then(Value::as_str);
    match (
        entry.get("command").and_then(Value::as_str),
        entry.get("url").and_then(Value::as_str),
        kind,
    ) {
        (Some(command), _, kind) if !command.is_empty() && matches!(kind, None | Some("stdio")) => {
            Some(McpServerSpec::Stdio {
                name: name.to_string(),
                command: command.to_string(),
                args: strings(entry.get("args")),
                env: pairs(&string_record(entry.get("env").unwrap_or(&Value::Null))),
            })
        }
        (_, Some(url), kind)
            if !url.is_empty() && matches!(kind, None | Some("http") | Some("sse")) =>
        {
            Some(McpServerSpec::Url {
                transport: kind.unwrap_or("http").to_string(),
                name: name.to_string(),
                url: url.to_string(),
                headers: pairs(&string_record(entry.get("headers").unwrap_or(&Value::Null))),
            })
        }
        _ => None,
    }
}

/// The servers OMP's own `mcp.json` files define, in OMP's own order.
pub fn read_omp_mcp_servers(
    cwd: &Path,
    env: &BTreeMap<String, String>,
    home_dir: &Path,
    version: Option<&str>,
) -> Vec<McpServerSpec> {
    // Before 18.12.6 one server failing to connect fails session/new, so the
    // chat would not open: none are sent there, or without a version.
    if !version.is_some_and(|version| has_reached(version, OMP_TOLERATES_FAILED_MCP_SERVERS)) {
        return Vec::new();
    }
    let agent_dir = omp_agent_dir(env, home_dir);
    let settings = read_omp_settings(&agent_dir);
    let user = read_json_object(&agent_dir.join("mcp.json"));
    let user_dot = read_json_object(&agent_dir.join(".mcp.json"));
    let project = [
        read_json_object(&cwd.join(".omp").join("mcp.json")),
        read_json_object(&cwd.join(".omp").join(".mcp.json")),
    ];
    // Without the user's settings, an opt-out of project servers cannot be honoured.
    let Some(settings) = settings else {
        return Vec::new();
    };
    if strings(settings.get("disabledProviders"))
        .iter()
        .any(|p| p == "native")
    {
        return Vec::new();
    }
    let disabled_extensions: std::collections::BTreeSet<String> =
        strings(settings.get("disabledExtensions"))
            .into_iter()
            .collect();
    let project_enabled = settings
        .get("mcp")
        .and_then(|mcp| mcp.get("enableProjectConfig"))
        .or_else(|| settings.get("mcp.enableProjectConfig"))
        .is_none_or(|flag| flag != &Value::Bool(false));
    let disabled: std::collections::BTreeSet<String> =
        strings(user.get("disabledServers")).into_iter().collect();
    let forced: std::collections::BTreeSet<String> =
        strings(user.get("enabledServers")).into_iter().collect();
    // OMP points PI_CODING_AGENT_DIR at a named profile's folder before it reads these files.
    let mut expansion_env = env.clone();
    expansion_env.insert(
        "PI_CODING_AGENT_DIR".to_string(),
        agent_dir.display().to_string(),
    );
    let mut claimed = std::collections::BTreeSet::new();
    let mut servers = Vec::new();
    // OMP's order: project files before user files, and the first entry of a name owns it.
    let files: Vec<&Map<String, Value>> = if project_enabled {
        vec![&project[0], &project[1], &user, &user_dot]
    } else {
        vec![&user, &user_dot]
    };
    for file in files {
        let entries = record(file.get("mcpServers").cloned().unwrap_or_default());
        for (name, raw) in &entries {
            if claimed.contains(name) || disabled_extensions.contains(&format!("mcp:{name}")) {
                continue;
            }
            claimed.insert(name.clone());
            let entry = record(expand_env(raw, &expansion_env));
            if disabled.contains(name)
                || (omp_flag(entry.get("enabled")) == Some(false) && !forced.contains(name))
            {
                continue;
            }
            if let Some(server) = omp_server_source(name, &entry) {
                servers.push(server);
            }
        }
    }
    servers
}

// ─── Antigravity ───────────────────────────────────────────────────────────

/// A headers map: absent, unreadable (a non-string value), or the map itself.
fn parse_string_headers(value: Option<&Value>) -> Option<Option<BTreeMap<String, String>>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::Object(headers)) => {
            let mut out = BTreeMap::new();
            for (key, item) in headers {
                // One value that is not a string makes the whole entry unreadable.
                out.insert(key.clone(), item.as_str()?.to_string());
            }
            Some((!out.is_empty()).then_some(out))
        }
        Some(_) => None,
    }
}

fn parse_http_mcp_entry(name: &str, raw: &Value) -> Option<McpServerSpec> {
    let entry = raw.as_object()?;
    if name.trim().is_empty()
        || entry.get("disabled").and_then(Value::as_bool) == Some(true)
        || entry.get("enabled") == Some(&Value::Bool(false))
    {
        return None;
    }
    // Never forward an unfiltered session copy that would re-enable user-restricted tools.
    if crate::mcp::agent_configs::has_mcp_entry_tool_restriction(entry) {
        return None;
    }
    if entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| !command.trim().is_empty())
    {
        return None;
    }
    let raw_type = entry
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| entry.get("transport").and_then(Value::as_str));
    let transport = match raw_type {
        Some("sse") => "sse",
        None | Some("http") | Some("streamable-http") => "http",
        _ => return None,
    };
    let raw_url = [entry.get("url"), entry.get("serverUrl")]
        .into_iter()
        .flatten()
        .find_map(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())?;
    let parsed = url::Url::parse(raw_url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let headers = parse_string_headers(entry.get("headers"))?;
    Some(McpServerSpec::Url {
        transport: transport.to_string(),
        name: name.to_string(),
        url: raw_url.to_string(),
        headers: pairs(&headers.unwrap_or_default()),
    })
}

/// The enabled HTTP/SSE servers in Antigravity's own `config/mcp_config.json`.
pub fn read_antigravity_own_http_servers(
    env: &BTreeMap<String, String>,
    home_dir: &Path,
    version: Option<&str>,
) -> Vec<McpServerSpec> {
    // From 1.5.26 `agy acp` loads its own HTTP servers with their stored OAuth
    // tokens and keeps a forwarded same-named server as a second, renamed copy.
    if version.is_none_or(|version| has_reached(version, AGY_LOADS_OWN_HTTP_MCP_SERVERS)) {
        return Vec::new();
    }
    read_antigravity_own_http_servers_for_env(env, home_dir)
}

/// As [`read_antigravity_own_http_servers`] without the version gate, for the
/// session's `/mcp` rows.
pub fn read_antigravity_own_http_servers_for_env(
    env: &BTreeMap<String, String>,
    home_dir: &Path,
) -> Vec<McpServerSpec> {
    let context = AgentMcpConfigContext { home_dir, env };
    let Some(location) = agent_mcp_config_locations(McpConfigAgent::Antigravity, &context, None)
        .into_iter()
        .next()
    else {
        return Vec::new();
    };
    let Ok(Some(text)) = read_agent_config_text(&location.path, true) else {
        return Vec::new();
    };
    let Some(parsed) = parse_agent_mcp_config_text(&text, ConfigFormat::Json) else {
        tracing::warn!(
            path = %location.path.display(),
            "doesn't parse; its MCP servers aren't forwarded"
        );
        return Vec::new();
    };
    let root = Value::Object(parsed);
    let Some(servers) =
        value_at_key_path(&root, &["mcpServers".to_string()]).and_then(Value::as_object)
    else {
        return Vec::new();
    };
    servers
        .iter()
        .filter_map(|(name, raw)| parse_http_mcp_entry(name, raw))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const NEW: &str = "18.12.6";

    #[test]
    fn omp_reads_its_files_in_its_order_and_honours_its_switches() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cwd = dir.path().join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        let agent = home.join(".omp").join("agent");
        write(
            &agent.join("config.yml"),
            "disabledProviders: []\ndisabledExtensions: [\"mcp:legacy\"]\nmcp:\n  enableProjectConfig: true\n",
        );
        write(
            &agent.join("mcp.json"),
            &format!(
                "{}",
                json!({
                    "disabledServers": ["quiet"],
                    "enabledServers": ["pinned"],
                    "mcpServers": {
                        "user": {"command": "npx", "args": ["-y", "user"], "env": {"HOME_DIR": "${PI_CODING_AGENT_DIR}", "SET": "${SET:-x}", "UNSET": "${UNSET}"}},
                        "quiet": {"command": "npx"},
                        "pinned": {"command": "npx", "enabled": false},
                        "off": {"command": "npx", "enabled": "0"},
                        "cwd": {"command": "npx", "cwd": "/x"},
                        "remote": {"url": "https://r.test", "type": "sse", "headers": {"X": "1"}},
                        "legacy": {"command": "npx"},
                        "both": {"command": "user-side"}
                    }
                })
            ),
        );
        write(
            &cwd.join(".omp").join(".mcp.json"),
            &format!(
                "{}",
                json!({"mcpServers": {"both": {"command": "project-side"}, "proj": {"url": "https://p.test"}}})
            ),
        );
        let env = env(&[("SET", "s")]);
        let servers = read_omp_mcp_servers(&cwd, &env, home, Some(NEW));
        let names: Vec<&str> = servers.iter().map(|server| server.name()).collect();
        // Project files before user files; the first entry of a name owns it.
        // `pinned` is forced on by `enabledServers` despite its own flag.
        assert_eq!(names, vec!["both", "proj", "pinned", "remote", "user"]);
        match &servers[0] {
            McpServerSpec::Stdio { command, .. } => assert_eq!(command, "project-side"),
            other => panic!("{other:?}"),
        }
        let user = servers
            .iter()
            .find(|server| server.name() == "user")
            .unwrap();
        match user {
            McpServerSpec::Stdio { env, .. } => {
                let env: BTreeMap<&str, &str> = env
                    .iter()
                    .map(|pair| (pair.name.as_str(), pair.value.as_str()))
                    .collect();
                assert_eq!(
                    env["HOME_DIR"],
                    agent.display().to_string(),
                    "expansion sees PI_CODING_AGENT_DIR pointed at the profile"
                );
                assert_eq!(env["SET"], "s");
                assert_eq!(env["UNSET"], "${UNSET}");
            }
            other => panic!("{other:?}"),
        }
        // A server off for a project is not sent there.
        write(
            &agent.join("config.yml"),
            "mcp.enableProjectConfig: false\n",
        );
        let servers = read_omp_mcp_servers(&cwd, &env, home, Some(NEW));
        let names: Vec<&str> = servers.iter().map(|server| server.name()).collect();
        // This settings file names no disabled extension, so `legacy` returns.
        assert_eq!(names, vec!["both", "legacy", "pinned", "remote", "user"]);
        // Without the version nothing is read; so with `native` disabled, or a
        // settings file OMP cannot parse.
        assert!(read_omp_mcp_servers(&cwd, &env, home, Some("18.12.5")).is_empty());
        assert!(read_omp_mcp_servers(&cwd, &env, home, None).is_empty());
        write(&agent.join("config.yml"), "disabledProviders: [native]\n");
        assert!(read_omp_mcp_servers(&cwd, &env, home, Some(NEW)).is_empty());
        write(&agent.join("config.yml"), "a: [unclosed\n");
        assert!(read_omp_mcp_servers(&cwd, &env, home, Some(NEW)).is_empty());
        write(&agent.join("config.yml"), "");
        assert_eq!(
            read_omp_mcp_servers(&cwd, &env, home, Some(NEW)).len(),
            6,
            "an empty settings file enables project servers"
        );
    }

    #[test]
    fn omp_agent_dir_follows_its_profile_and_overrides() {
        let home = Path::new("/home/u");
        assert_eq!(
            omp_agent_dir(&BTreeMap::new(), home),
            PathBuf::from("/home/u/.omp/agent")
        );
        assert_eq!(
            omp_agent_dir(&env(&[("PI_CODING_AGENT_DIR", "/elsewhere/agent")]), home),
            PathBuf::from("/elsewhere/agent")
        );
        // A named profile's folder wins over PI_CODING_AGENT_DIR.
        assert_eq!(
            omp_agent_dir(
                &env(&[
                    ("OMP_PROFILE", "work"),
                    ("PI_CODING_AGENT_DIR", "/elsewhere/agent"),
                    ("PI_CONFIG_DIR", "/cfg")
                ]),
                home
            ),
            PathBuf::from("/cfg/profiles/work/agent")
        );
        assert_eq!(
            omp_agent_dir(&env(&[("PI_PROFILE", "lab")]), home),
            PathBuf::from("/home/u/.omp/profiles/lab/agent")
        );
        // A name with path separators in it is no profile.
        assert_eq!(
            omp_agent_dir(&env(&[("OMP_PROFILE", "../x")]), home),
            PathBuf::from("/home/u/.omp/agent")
        );
    }

    #[test]
    fn antigravity_forwards_only_enabled_unrestricted_http_servers_before_1_5_26() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        write(
            &home.join(".gemini").join("config").join("mcp_config.json"),
            &format!(
                "{}",
                json!({"mcpServers": {
                    "web": {"url": "https://web.test/mcp", "headers": {"X-Key": "k"}},
                    "stream": {"serverUrl": "https://s.test", "transport": "streamable-http"},
                    "old": {"type": "sse", "url": "https://old.test/sse"},
                    "off": {"url": "https://off.test", "disabled": true},
                    "cmd": {"command": "npx"},
                    "limited": {"url": "https://l.test", "disabledTools": ["a"]},
                    "weird": {"url": "https://w.test", "type": "stdio"},
                    "bad": {"url": "https://b.test", "headers": {"X": 1}},
                    "ftp": {"url": "ftp://f.test"}
                }})
            ),
        );
        let servers = read_antigravity_own_http_servers(&BTreeMap::new(), home, Some("1.5.25"));
        let listed: Vec<(&str, &str)> = servers
            .iter()
            .map(|server| match server {
                McpServerSpec::Url {
                    transport, name, ..
                } => (name.as_str(), transport.as_str()),
                _ => panic!("not a URL server"),
            })
            .collect();
        // JSON objects read back sorted by name; the order of a file's entries
        // does not matter to the server.
        assert_eq!(
            listed,
            vec![("old", "sse"), ("stream", "http"), ("web", "http")]
        );
        // From 1.5.26 agy loads its own, and without a version the gate is unknown.
        assert!(
            read_antigravity_own_http_servers(&BTreeMap::new(), home, Some("1.5.26")).is_empty()
        );
        assert!(read_antigravity_own_http_servers(&BTreeMap::new(), home, None).is_empty());
        assert_eq!(
            read_own_mcp_servers("antigravity", home, &BTreeMap::new(), home, None),
            Some(Vec::new())
        );
        assert_eq!(
            read_own_mcp_servers("codex", home, &BTreeMap::new(), home, None),
            None
        );
    }

    #[test]
    fn omp_env_expansion_matches_omps_forms() {
        let env = env(&[("A", "a"), ("EMPTY", "")]);
        let expand = |text: &str| expand_env(&Value::String(text.to_string()), &env);
        assert_eq!(expand("${A}"), Value::String("a".into()));
        assert_eq!(expand("${B:-d}"), Value::String("d".into()));
        assert_eq!(
            expand("${EMPTY:-d}"),
            Value::String("d".into()),
            "an empty value takes the default"
        );
        assert_eq!(expand("${A:-d}"), Value::String("a".into()));
        assert_eq!(expand("${B} ${A}"), Value::String("${B} a".into()));
        assert_eq!(expand("no refs"), Value::String("no refs".into()));
        assert_eq!(
            expand_env(&json!({"k": ["${A}", 1]}), &env),
            json!({"k": ["a", 1]})
        );
    }
}
