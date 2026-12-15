//! A server paste, read on the host (Orca `shared/bot-tool-paste.ts` and
//! `shared/mcp/mcp-add-command-paste.ts`): a URL, a start command, an
//! `mcpServers` block or `claude`/`codex mcp add` lines, read the way each
//! CLI reads its own arguments. A paste that names no server is an error in
//! words a client shows as is.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::mcp::agent_configs::{AgentMcpDialect, agent_mcp_config_entry};
use crate::mcp::types::{HostServerDef, McpSecretRow, McpServerInput};

/// Why a paste is no server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteError {
    pub code: PasteErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteErrorCode {
    /// Nothing in it names a server.
    Invalid,
    /// It names one Autonomics cannot carry (an OAuth client of the agent's own).
    Unsupported,
}

impl PasteError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: PasteErrorCode::Invalid,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PasteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for PasteError {}

const NOT_CONFIG: &str =
    "Paste a server URL or start command, or enter the configuration in Edit details.";
const BAD_URL: &str = "Use an HTTP or HTTPS URL without embedded credentials.";
const BAD_COMMAND: &str = "Use a single start command with balanced quotes, or enter the details manually. Shell expressions are not supported.";

fn env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn header_line(token: &str) -> bool {
    match token.split_once(':') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|ch| {
                    ch.is_ascii_alphanumeric()
                        || matches!(
                            ch,
                            '!' | '#'
                                | '$'
                                | '%'
                                | '&'
                                | '\''
                                | '*'
                                | '+'
                                | '.'
                                | '^'
                                | '_'
                                | '`'
                                | '|'
                                | '~'
                                | '-'
                        )
                })
        }
        None => false,
    }
}

fn url_like(token: &str) -> bool {
    token.to_ascii_lowercase().starts_with("http://")
        || token.to_ascii_lowercase().starts_with("https://")
}

/// A pre-registered OAuth client of the agent's own: Autonomics signs in with
/// its own client.
fn is_oauth_client_flag(flag: &str) -> bool {
    matches!(flag, "--client-id" | "--client-secret" | "--callback-port")
}

/// The `mcp add` words a pasted line starts with; `None` when it is no such line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpAddCommandKind {
    Claude,
    ClaudeJson,
    Codex,
}

pub fn mcp_add_command_kind(tokens: &[String]) -> Option<McpAddCommandKind> {
    let [cli, mcp, verb, ..] = tokens else {
        return None;
    };
    if mcp != "mcp" || (cli != "claude" && cli != "codex") {
        return None;
    }
    match (cli.as_str(), verb.as_str()) {
        (_, "add") => Some(if cli == "claude" {
            McpAddCommandKind::Claude
        } else {
            McpAddCommandKind::Codex
        }),
        ("claude", "add-json") => Some(McpAddCommandKind::ClaudeJson),
        _ => None,
    }
}

/// Split `--flag=value` (or `-f=value`) into its two halves.
fn split_flag(token: &str) -> (&str, Option<&str>) {
    if !token.starts_with('-') {
        return (token, None);
    }
    match token.split_once('=') {
        Some((flag, inline)) => (flag, Some(inline)),
        None => (token, None),
    }
}

struct Reader<'a> {
    tokens: &'a [String],
    index: usize,
}

impl<'a> Reader<'a> {
    fn token(&self) -> Option<&'a str> {
        self.tokens.get(self.index).map(String::as_str)
    }

    /// The non-empty value of the flag just read: its inline `=value` or else
    /// the next word.
    fn value(&mut self, inline: Option<&str>, flag: &str) -> Result<String, PasteError> {
        let value = match inline {
            Some(inline) => inline.to_string(),
            None => self
                .tokens
                .get(self.index + 1)
                .ok_or_else(|| PasteError::invalid(BAD_COMMAND))?
                .clone(),
        };
        if value.is_empty() {
            return Err(PasteError::invalid(BAD_COMMAND));
        }
        self.index += if inline.is_some() { 1 } else { 2 };
        let _ = flag;
        Ok(value)
    }

    /// Every value up to the next flag, as Claude's `-e` and `-H` take them.
    fn values(
        &mut self,
        inline: Option<&str>,
        matches: impl Fn(&str) -> bool,
    ) -> Result<Vec<String>, PasteError> {
        let first = self.value(inline, "")?;
        if inline.is_some() {
            return Ok(vec![first]);
        }
        // `value` already stepped past the first word.
        let mut taken = vec![first];
        while let Some(next) = self.token()
            && matches(next)
        {
            taken.push(next.to_string());
            self.index += 1;
        }
        Ok(taken)
    }
}

fn assignment(token: &str) -> Result<(String, String), PasteError> {
    token
        .split_once('=')
        .filter(|(name, _)| env_assignment(token) && !name.is_empty())
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .ok_or_else(|| PasteError::invalid(BAD_COMMAND))
}

fn header(token: &str) -> Result<(String, String), PasteError> {
    match token.split_once(':') {
        Some((name, value)) if header_line(token) => {
            Ok((name.to_string(), value.trim().to_string()))
        }
        _ => Err(PasteError::invalid(BAD_COMMAND)),
    }
}

/// Read one entry the way the `mcp-json` family spells it.
fn entry(name: Option<&str>, raw: Map<String, Value>) -> Result<McpServerInput, PasteError> {
    let Some(name) = name else {
        return Err(PasteError::invalid(BAD_COMMAND));
    };
    let read = agent_mcp_config_entry(name, &Value::Object(raw), AgentMcpDialect::McpJson)
        .ok_or_else(|| PasteError {
            code: PasteErrorCode::Unsupported,
            message:
                "This entry has fields Autonomics cannot carry; enter the server in Edit details."
                    .into(),
        })?;
    Ok(input_of(&read.server))
}

fn rows(map: &BTreeMap<String, String>) -> Vec<McpSecretRow> {
    map.iter()
        .map(|(key, value)| McpSecretRow {
            key: key.clone(),
            value: Some(value.clone()),
            keep: None,
        })
        .collect()
}

/// An editor-shaped input from a server definition.
pub fn input_of(server: &HostServerDef) -> McpServerInput {
    match server {
        HostServerDef::Http {
            name, url, headers, ..
        } => McpServerInput::Http {
            name: name.clone(),
            url: url.clone(),
            headers: rows(headers),
        },
        HostServerDef::Command {
            name,
            command,
            args,
            env,
        } => McpServerInput::Command {
            name: name.clone(),
            command: command.clone(),
            args: args.clone(),
            env: rows(env),
        },
    }
}

// Claude's `-e` and `-H` take every value up to the next flag, so the command
// follows `--`.
fn parse_claude_add(tokens: &[String]) -> Result<McpServerInput, PasteError> {
    let mut positional: Vec<String> = Vec::new();
    let mut env = BTreeMap::new();
    let mut headers = BTreeMap::new();
    let mut transport: Option<String> = None;
    let mut reader = Reader { tokens, index: 0 };
    while let Some(token) = reader.token() {
        if token == "--" {
            positional.extend(tokens[reader.index + 1..].iter().cloned());
            break;
        }
        // Once a command is named, later words are its own arguments; a URL
        // takes no arguments.
        let remote_target = match &transport {
            None => positional.get(1).is_some_and(|word| url_like(word)),
            Some(transport) => transport != "stdio",
        };
        if (positional.len() >= 2 && !remote_target) || !token.starts_with('-') {
            positional.push(token.to_string());
            reader.index += 1;
            continue;
        }
        let (flag, inline) = split_flag(token);
        match flag {
            "-t" | "--transport" => transport = Some(reader.value(inline, flag)?),
            "-s" | "--scope" => {
                reader.value(inline, flag)?;
            }
            "-e" | "--env" => {
                for word in reader.values(inline, env_assignment)? {
                    let (key, item) = assignment(&word)?;
                    env.insert(key, item);
                }
            }
            "-H" | "--header" => {
                for word in reader.values(inline, |next| header_line(next) && !url_like(next))? {
                    let (key, item) = header(&word)?;
                    headers.insert(key, item);
                }
            }
            _ => {
                return Err(PasteError {
                    code: if is_oauth_client_flag(flag) {
                        PasteErrorCode::Unsupported
                    } else {
                        PasteErrorCode::Invalid
                    },
                    message: if is_oauth_client_flag(flag) {
                        "A pre-registered OAuth client of the agent's own cannot be pasted; Autonomics signs in with its own client.".into()
                    } else {
                        BAD_COMMAND.into()
                    },
                });
            }
        }
    }
    let mut parts = positional.into_iter();
    let name = parts.next();
    let Some(target) = parts.next() else {
        return Err(PasteError::invalid(BAD_COMMAND));
    };
    let args: Vec<String> = parts.collect();
    let remote = match &transport {
        None => url_like(&target),
        Some(transport) => transport != "stdio",
    };
    if remote {
        if !args.is_empty() || !env.is_empty() {
            return Err(PasteError::invalid(BAD_COMMAND));
        }
        let mut raw = Map::new();
        raw.insert(
            "type".into(),
            Value::String(transport.unwrap_or_else(|| "http".into())),
        );
        raw.insert("url".into(), Value::String(target));
        if !headers.is_empty() {
            raw.insert(
                "headers".into(),
                serde_json::to_value(&headers).unwrap_or(Value::Null),
            );
        }
        return entry(name.as_deref(), raw);
    }
    if !headers.is_empty() {
        return Err(PasteError::invalid(BAD_COMMAND));
    }
    let mut raw = Map::new();
    raw.insert("type".into(), Value::String("stdio".into()));
    raw.insert("command".into(), Value::String(target));
    raw.insert(
        "args".into(),
        serde_json::to_value(&args).unwrap_or(Value::Null),
    );
    if !env.is_empty() {
        raw.insert(
            "env".into(),
            serde_json::to_value(&env).unwrap_or(Value::Null),
        );
    }
    entry(name.as_deref(), raw)
}

fn parse_claude_add_json(tokens: &[String]) -> Result<McpServerInput, PasteError> {
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if token == "--" {
            positional.extend(tokens[index + 1..].iter().cloned());
            break;
        }
        if !token.starts_with('-') {
            positional.push(token.to_string());
            index += 1;
            continue;
        }
        let (flag, inline) = split_flag(token);
        match flag {
            "-s" | "--scope" => {
                let mut reader = Reader { tokens, index };
                reader.value(inline, flag)?;
                index = reader.index;
            }
            _ => {
                return Err(PasteError {
                    code: if is_oauth_client_flag(flag) {
                        PasteErrorCode::Unsupported
                    } else {
                        PasteErrorCode::Invalid
                    },
                    message: BAD_COMMAND.into(),
                });
            }
        }
    }
    let mut parts = positional.into_iter();
    let name = parts.next();
    let json = parts.next();
    if parts.next().is_some() {
        return Err(PasteError::invalid(BAD_COMMAND));
    }
    let Some(json) = json else {
        return Err(PasteError::invalid(BAD_COMMAND));
    };
    let raw = crate::jsonc::parse_jsonc(&json).map_err(|_| PasteError::invalid(BAD_COMMAND))?;
    let Value::Object(raw) = raw else {
        return Err(PasteError::invalid(BAD_COMMAND));
    };
    entry(name.as_deref(), raw)
}

// Codex: `codex mcp add <name> [--env K=V]... (--url <url> | -- <command> [args]...)`.
fn parse_codex_add(tokens: &[String]) -> Result<McpServerInput, PasteError> {
    let mut name: Option<String> = None;
    let mut url: Option<String> = None;
    let mut env = BTreeMap::new();
    let mut reader = Reader { tokens, index: 0 };
    while let Some(token) = reader.token() {
        if token == "--" {
            let rest = &tokens[reader.index + 1..];
            let Some(command) = rest.first() else {
                return Err(PasteError::invalid(BAD_COMMAND));
            };
            if url.is_some() {
                return Err(PasteError::invalid(BAD_COMMAND));
            }
            let mut raw = Map::new();
            raw.insert("command".into(), Value::String(command.clone()));
            raw.insert(
                "args".into(),
                serde_json::to_value(&rest[1..]).unwrap_or(Value::Null),
            );
            if !env.is_empty() {
                raw.insert(
                    "env".into(),
                    serde_json::to_value(&env).unwrap_or(Value::Null),
                );
            }
            return entry(name.as_deref(), raw);
        }
        let (flag, inline) = split_flag(token);
        if flag == "--env" {
            let (key, item) = assignment(&reader.value(inline, flag)?)?;
            env.insert(key, item);
        } else if flag == "--url" {
            url = Some(reader.value(inline, flag)?);
        } else if flag == "--bearer-token-env-var" {
            // The token comes from Codex's own environment, which Autonomics cannot carry.
            return Err(PasteError {
                code: PasteErrorCode::Unsupported,
                message: "A server whose token comes from Codex's own environment cannot be pasted; enter its URL and key instead.".into(),
            });
        } else if !token.starts_with('-') && name.is_none() {
            name = Some(token.to_string());
            reader.index += 1;
        } else {
            return Err(PasteError::invalid(BAD_COMMAND));
        }
    }
    let Some(url) = url else {
        return Err(PasteError::invalid(BAD_COMMAND));
    };
    if !env.is_empty() {
        return Err(PasteError::invalid(BAD_COMMAND));
    }
    let mut raw = Map::new();
    raw.insert("type".into(), Value::String("http".into()));
    raw.insert("url".into(), Value::String(url));
    entry(name.as_deref(), raw)
}

/// The server one `mcp add` line saves; `tokens` are the whole line's shell words.
pub fn parse_mcp_add_command(tokens: &[String]) -> Result<McpServerInput, PasteError> {
    match mcp_add_command_kind(tokens) {
        Some(McpAddCommandKind::Claude) => parse_claude_add(&tokens[3..]),
        Some(McpAddCommandKind::ClaudeJson) => parse_claude_add_json(&tokens[3..]),
        Some(McpAddCommandKind::Codex) => parse_codex_add(&tokens[3..]),
        None => Err(PasteError::invalid(BAD_COMMAND)),
    }
}

/// The servers a pasted configuration names: an `mcpServers` block, a copied
/// `"name": {…}` fragment, or one entry.
fn pasted_config_servers(text: &str) -> Option<Vec<McpServerInput>> {
    let wrapped = if text.starts_with('"') {
        format!("{{{text}}}")
    } else {
        text.to_string()
    };
    let Value::Object(root) = crate::jsonc::parse_jsonc(&wrapped).ok()? else {
        return None;
    };
    let read = |name: &str, entry: &Value| {
        agent_mcp_config_entry(name, entry, AgentMcpDialect::PastedJson)
            .map(|read| input_of(&read.server))
    };
    if let Some(block) = root.get("mcpServers").or_else(|| root.get("servers")) {
        let Value::Object(block) = block else {
            return None;
        };
        return Some(
            block
                .iter()
                .filter_map(|(name, entry)| read(name, entry))
                .collect(),
        );
    }
    if let Some(single) = read("", &Value::Object(root.clone())) {
        return Some(vec![single]);
    }
    Some(
        root.iter()
            .filter_map(|(name, entry)| read(name, entry))
            .collect(),
    )
}

/// The pasted lines with each trailing-backslash continuation joined where a
/// POSIX shell joins it: not after an escaping backslash, inside single
/// quotes or on a whole-line `#` comment.
fn join_line_continuations(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text
        .split("\r\n")
        .flat_map(|line| line.split('\n'))
        .collect();
    let mut joined = Vec::new();
    let mut pending = String::new();
    let mut quote: Option<char> = None;
    for (index, line) in lines.iter().enumerate() {
        if pending.is_empty() && line.trim_start().starts_with('#') {
            joined.push((*line).to_string());
            continue;
        }
        let mut continues = false;
        if line.ends_with('\\') {
            let chars: Vec<char> = line.chars().collect();
            let mut at = 0;
            while at < chars.len() {
                let ch = chars[at];
                if quote == Some('\'') {
                    if ch == '\'' {
                        quote = None;
                    }
                } else if ch == '\\' {
                    if at == chars.len() - 1 {
                        continues = lines.get(index + 1).is_some();
                    } else {
                        at += 1;
                    }
                } else if Some(ch) == quote {
                    quote = None;
                } else if quote.is_none() && (ch == '\'' || ch == '"') {
                    quote = Some(ch);
                }
                at += 1;
            }
        }
        if continues {
            pending.push_str(&line[..line.len() - 1]);
            continue;
        }
        joined.push(format!("{pending}{line}"));
        pending.clear();
        quote = None;
    }
    joined
}

/// Whether a line holds a `$NAME` the shell would fill in: anywhere outside
/// single quotes, respecting double quotes and escapes.
fn expands_variable(line: &str) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let mut quote: Option<char> = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '\\' && index + 1 < chars.len() {
            index += 2;
            continue;
        }
        if quote == Some('"') {
            if ch == '"' {
                quote = None;
            } else if ch == '$'
                && chars
                    .get(index + 1)
                    .is_some_and(|next| next.is_ascii_alphabetic() || *next == '_')
            {
                return true;
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '$' if chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_alphabetic() || *next == '_') =>
            {
                return true;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// Split one line into shell words: single quotes keep all, double quotes
/// with backslash escapes, and a backslash outside quotes escapes the next
/// character. A shell expression is refused, not guessed at.
fn tokenize(line: &str) -> Result<Vec<String>, PasteError> {
    let bad = || PasteError::invalid(BAD_COMMAND);
    let chars: Vec<char> = line.chars().collect();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut index = 0;
    let mut started = false;
    while index < chars.len() {
        let ch = chars[index];
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if quote == Some('"') {
            match ch {
                '"' => quote = None,
                '\\' => {
                    let next = chars.get(index + 1).copied().ok_or_else(bad)?;
                    match next {
                        '$' | '`' | '"' | '\\' | '\n' => {
                            if next != '\n' {
                                word.push(next);
                            }
                        }
                        _ => word.push(ch),
                    }
                    index += 1;
                }
                '$' => return Err(bad()),
                _ => word.push(ch),
            }
        } else {
            match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    started = true;
                }
                '\\' => {
                    word.push(chars.get(index + 1).copied().ok_or_else(bad)?);
                    started = true;
                    index += 1;
                }
                ch if ch.is_whitespace() => {
                    if started || !word.is_empty() {
                        words.push(std::mem::take(&mut word));
                    }
                    started = false;
                }
                // What a shell would read as its own syntax: an expression, a
                // glob, a redirection, or a home directory at a word's start.
                '|' | '&' | ';' | '<' | '>' | '(' | ')' | '`' | '$' | '*' | '?' => {
                    return Err(bad());
                }
                '~' if !started => return Err(bad()),
                // A word that starts with `#` begins a comment.
                '#' if !started => break,
                _ => {
                    word.push(ch);
                    started = true;
                }
            }
        }
        index += 1;
    }
    if quote.is_some() {
        return Err(bad());
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    Ok(words)
}

/// The leading `NAME=value` words of a start command, then the program and its arguments.
fn leading_env(tokens: &[String]) -> (BTreeMap<String, String>, Vec<String>) {
    let mut env = BTreeMap::new();
    let mut rest = Vec::new();
    let mut in_env = true;
    for token in tokens {
        if in_env
            && env_assignment(token)
            && let Some((name, value)) = token.split_once('=')
        {
            env.insert(name.to_string(), value.to_string());
        } else {
            in_env = false;
            rest.push(token.clone());
        }
    }
    (env, rest)
}

/// One line of a paste that is not a configuration: a URL, an `mcp add` line,
/// or a start command.
fn line_server(line: &str) -> Result<McpServerInput, PasteError> {
    // An `mcp add` line describes a server (often by its URL); it is not one.
    let is_add_line = line.starts_with("claude mcp ") || line.starts_with("codex mcp ");
    if !is_add_line && (url_like(line) || line.contains("://")) {
        let def = HostServerDef::Http {
            name: crate::mcp::agent_configs::name_from_detail(line),
            url: line.to_string(),
            headers: BTreeMap::new(),
            credential: None,
        };
        crate::mcp::types::validate_server_def(&def)
            .map(|def| input_of(&def))
            .map_err(|_| PasteError::invalid(BAD_URL))
    } else {
        let tokens = tokenize(line)?;
        if tokens.is_empty() {
            return Err(PasteError::invalid(NOT_CONFIG));
        }
        if let Some(kind) = mcp_add_command_kind(&tokens)
            && let name_at = match kind {
                McpAddCommandKind::ClaudeJson => 4,
                _ => 3,
            }
            && let Some(flag) = tokens[name_at..]
                .iter()
                .find(|token| token.starts_with('-'))
            && is_oauth_client_flag(flag.split('=').next().unwrap_or(""))
        {
            return Err(PasteError {
                code: PasteErrorCode::Unsupported,
                message: "A pre-registered OAuth client of the agent's own cannot be pasted; Autonomics signs in with its own client.".into(),
            });
        }
        if mcp_add_command_kind(&tokens).is_some() {
            return parse_mcp_add_command(&tokens);
        }
        let (env, rest) = leading_env(&tokens);
        let Some(command) = rest.first() else {
            return Err(PasteError::invalid(BAD_COMMAND));
        };
        let def = HostServerDef::Command {
            name: crate::mcp::agent_configs::name_from_detail(&rest.join(" ")),
            command: command.clone(),
            args: rest[1..].to_vec(),
            env,
        };
        crate::mcp::types::validate_server_def(&def)
            .map(|def| input_of(&def))
            .map_err(|_| PasteError::invalid(BAD_COMMAND))
    }
}

/// The servers a paste names. `name`: the name a client gave a single one.
pub fn mcp_servers_of_paste(
    source: &str,
    name: Option<&str>,
) -> Result<Vec<McpServerInput>, PasteError> {
    let text = source.trim();
    if text.is_empty() {
        return Err(PasteError::invalid(NOT_CONFIG));
    }
    if text.starts_with('{') || text.starts_with('[') {
        let servers = pasted_config_servers(text)
            .filter(|servers| !servers.is_empty())
            .ok_or_else(|| PasteError::invalid(NOT_CONFIG))?;
        let mut servers = servers;
        apply_name(&mut servers, name);
        return Ok(servers);
    }
    // A copied `"name": {…}` fragment is the inside of an mcpServers block.
    if text.starts_with('"') && text.contains(':') {
        if let Some(mut servers) = pasted_config_servers(text).filter(|servers| !servers.is_empty())
        {
            apply_name(&mut servers, name);
            return Ok(servers);
        }
    }
    let mut servers = Vec::new();
    for line in join_line_continuations(text) {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if expands_variable(&line) {
            return Err(PasteError::invalid(BAD_COMMAND));
        }
        servers.push(line_server(line.trim())?);
    }
    if servers.is_empty() {
        return Err(PasteError::invalid(NOT_CONFIG));
    }
    apply_name(&mut servers, name);
    Ok(servers)
}

fn apply_name(servers: &mut [McpServerInput], name: Option<&str>) {
    if let (Some(name), [server]) = (name, servers) {
        let renamed = match server {
            McpServerInput::Http { url, headers, .. } => McpServerInput::Http {
                name: name.to_string(),
                url: url.clone(),
                headers: headers.clone(),
            },
            McpServerInput::Command {
                command, args, env, ..
            } => McpServerInput::Command {
                name: name.to_string(),
                command: command.clone(),
                args: args.clone(),
                env: env.clone(),
            },
        };
        *server = renamed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::types::McpTransport;

    fn names(servers: &[McpServerInput]) -> Vec<&str> {
        servers.iter().map(|server| server.name()).collect()
    }

    #[test]
    fn a_url_and_a_start_command_each_read_as_one_server() {
        let [server] = mcp_servers_of_paste(" https://mcp.notion.com/mcp ", None)
            .unwrap()
            .try_into()
            .unwrap();
        assert!(matches!(
            server,
            McpServerInput::Http { ref url, .. } if url == "https://mcp.notion.com/mcp"
        ));
        assert_eq!(server.name(), "notion");
        // A URL with embedded credentials is refused in words.
        assert_eq!(
            mcp_servers_of_paste("https://user:pw@mcp.notion.com/mcp", None)
                .unwrap_err()
                .message,
            BAD_URL
        );
        let [server] = mcp_servers_of_paste(
            "FOUNDRY_KEY=abc npx -y @factory-ai/mcp-server --port 8080",
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let McpServerInput::Command {
            name,
            command,
            args,
            env,
        } = &server
        else {
            panic!("{server:?}");
        };
        assert_eq!(command, "npx");
        assert_eq!(args, &["-y", "@factory-ai/mcp-server", "--port", "8080"]);
        assert_eq!(
            env.iter()
                .map(|row| (row.key.as_str(), row.value.as_deref()))
                .collect::<Vec<_>>(),
            vec![("FOUNDRY_KEY", Some("abc"))]
        );
        // As Orca's: the scope `@factory-ai` reads `factoryai`.
        assert_eq!(name, "factoryai");
        // A client's name is taken by a single server.
        let [named] = mcp_servers_of_paste("uvx mcp-server-thing", Some("given"))
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(named.name(), "given");
        // Several lines are several servers; comments and continuations are not.
        let servers = mcp_servers_of_paste(
            "# two servers\nuvx srv-one \\\n  --verbose\nhttps://mcp.example.test/mcp\n",
            None,
        )
        .unwrap();
        // `mcp` is noise in a host name; a package keeps its hyphens.
        assert_eq!(names(&servers), vec!["srv-one", "example-test"]);
        let McpServerInput::Command { args, .. } = &servers[0] else {
            panic!("{servers:?}");
        };
        assert_eq!(args, &["srv-one", "--verbose"]);
    }

    #[test]
    fn shell_expressions_are_refused_not_guessed_at() {
        for bad in [
            "FOUNDRY_KEY=$KEY npx -y server",
            "npx -y \"server\" && echo done",
            "npx -y server | tee log",
            "npx -y `cat name`",
            "npx -y server >out",
            "npx -y 'unbalanced",
            "cat *.json",
        ] {
            assert_eq!(
                mcp_servers_of_paste(bad, None).unwrap_err().message,
                BAD_COMMAND,
                "{bad}"
            );
        }
        // Quotes and escapes are read as a shell reads them.
        let [quoted] = mcp_servers_of_paste(
            "docker run -e TOKEN='a b c' ghcr.io/x/y \"--label=a\\\"b\"",
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let McpServerInput::Command { args, .. } = &quoted else {
            panic!("{quoted:?}");
        };
        assert_eq!(
            args,
            &["run", "-e", "TOKEN=a b c", "ghcr.io/x/y", "--label=a\"b"]
        );
    }

    #[test]
    fn mcp_add_lines_are_read_as_each_cli_reads_its_arguments() {
        let [server] = mcp_servers_of_paste(
            // As each CLI reads its arguments: a header with a space in it is one word.
            "claude mcp add linear --transport http https://mcp.linear.app/mcp --header 'Authorization: Bearer sk-1' --header 'X-Other: keep'",
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let McpServerInput::Http {
            name, url, headers, ..
        } = &server
        else {
            panic!("{server:?}");
        };
        assert_eq!(name, "linear");
        assert_eq!(url, "https://mcp.linear.app/mcp");
        assert_eq!(
            headers
                .iter()
                .map(|row| (row.key.as_str(), row.value.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("Authorization", Some("Bearer sk-1")),
                ("X-Other", Some("keep"))
            ]
        );
        // `-e` takes every assignment up to the next flag; the command follows `--`.
        let [server] = mcp_servers_of_paste(
            "claude mcp add context7 -e API_KEY=abc -e REGION=us -- npx -y @upstash/context7-mcp --port 2",
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        let McpServerInput::Command {
            name,
            command,
            args,
            env,
        } = &server
        else {
            panic!("{server:?}");
        };
        assert_eq!(name, "context7");
        assert_eq!(command, "npx");
        assert_eq!(args, &["-y", "@upstash/context7-mcp", "--port", "2"]);
        assert_eq!(env.len(), 2);
        // A stdio command without `--`: once a command is named, later words are its arguments.
        let [server] = mcp_servers_of_paste(
            "claude mcp add ctx7 -t stdio npx -y @upstash/context7-mcp",
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(matches!(server, McpServerInput::Command { .. }));
        // `add-json` with a JSONC payload.
        let [server] = mcp_servers_of_paste(
            r#"claude mcp add-json docs -s project '{"type":"http","url":"https://docs.example.test/mcp",}'"#,
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(
            matches!(server, McpServerInput::Http { ref url, .. } if url == "https://docs.example.test/mcp")
        );
        // Codex: `--url`, or a command after `--`.
        let [server] = mcp_servers_of_paste(
            "codex mcp add linear --url https://mcp.linear.app/mcp",
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert!(matches!(server, McpServerInput::Http { .. }));
        let [server] = mcp_servers_of_paste("codex mcp add ctx --env K=V -- uvx server", None)
            .unwrap()
            .try_into()
            .unwrap();
        let McpServerInput::Command { env, args, .. } = &server else {
            panic!("{server:?}");
        };
        assert_eq!(env[0].key, "K");
        assert_eq!(args, &["server"]);
        // What Autonomics cannot carry says so.
        let error = mcp_servers_of_paste(
            "codex mcp add linear --url https://mcp.linear.app/mcp --bearer-token-env-var LINEAR_TOKEN",
            None,
        )
        .unwrap_err();
        assert_eq!(error.code, PasteErrorCode::Unsupported);
        assert_eq!(
            mcp_servers_of_paste("claude mcp add x --client-id abc -- npx srv", None)
                .unwrap_err()
                .code,
            PasteErrorCode::Unsupported
        );
        for invalid in [
            "claude mcp add",
            "claude mcp add only-name",
            "claude mcp add x --transport sse https://x.test/sse",
            "claude mcp add x --header a:b -- npx srv",
            "claude mcp add x https://x.test extra-arg",
            "claude mcp add x --unknown-flag y",
            "codex mcp add x",
            "codex mcp add --url https://x.test",
        ] {
            assert!(mcp_servers_of_paste(invalid, None).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_pasted_configuration_names_its_servers() {
        let servers = mcp_servers_of_paste(
            r#"{
                // from a teammate
                "mcpServers": {
                    "fetch": {"command": "uvx", "args": ["mcp-server-fetch"], "env": {"A": "1"}},
                    "linear": {"type": "http", "url": "https://mcp.linear.app/mcp", "headers": {"Authorization": "Bearer k"}},
                    "odd": {"url": "https://x.test", "disabledTools": ["a"]}
                },
            }"#,
            None,
        )
        .unwrap();
        assert_eq!(names(&servers), vec!["fetch", "linear"]);
        assert!(matches!(servers[0], McpServerInput::Command { .. }));
        // A copied fragment of the block.
        let [server] = mcp_servers_of_paste(
            r#""linear": {"type": "http", "url": "https://mcp.linear.app/mcp"}"#,
            None,
        )
        .unwrap()
        .try_into()
        .unwrap();
        assert_eq!(server.name(), "linear");
        // One entry alone, and a `servers` block.
        let [server] = mcp_servers_of_paste(r#"{"command": "npx", "args": ["-y", "srv"]}"#, None)
            .unwrap()
            .try_into()
            .unwrap();
        assert!(matches!(server, McpServerInput::Command { .. }));
        let servers =
            mcp_servers_of_paste(r#"{"servers": {"a": {"url": "https://a.test"}}}"#, None).unwrap();
        assert_eq!(names(&servers), vec!["a"]);
        // Pasted configs read other clients' spellings.
        let servers = mcp_servers_of_paste(
            r#"{"mcpServers": {"c": {"type": "streamableHttp", "url": "https://c.test", "alwaysAllow": ["x"]}}}"#,
            None,
        )
        .unwrap();
        assert_eq!(names(&servers), vec!["c"]);
        // A list is no configuration, and nothing is no server.
        assert_eq!(
            mcp_servers_of_paste("[1, 2]", None).unwrap_err().message,
            NOT_CONFIG
        );
        assert_eq!(
            mcp_servers_of_paste("{not json", None).unwrap_err().message,
            NOT_CONFIG
        );
        assert_eq!(
            mcp_servers_of_paste("   ", None).unwrap_err().message,
            NOT_CONFIG
        );
        // A word is a start command when it reads as one; a shell expression is not.
        let [plain] = mcp_servers_of_paste("just some words # a trailing comment", None)
            .unwrap()
            .try_into()
            .unwrap();
        // As Orca's: a start command is named for the package, its second word.
        assert_eq!(plain.name(), "some");
        assert_eq!(
            mcp_servers_of_paste("not a << server", None)
                .unwrap_err()
                .message,
            BAD_COMMAND
        );
    }

    #[test]
    fn an_input_round_trips_through_a_definition() {
        let def = HostServerDef::Command {
            name: "x".into(),
            command: "npx".into(),
            args: vec!["-y".into()],
            env: BTreeMap::from([("K".to_string(), "v".to_string())]),
        };
        let input = input_of(&def);
        let McpServerInput::Command { env, .. } = &input else {
            panic!();
        };
        assert_eq!(env[0].keep, None);
        assert_eq!(def.transport(), McpTransport::Stdio);
    }
}
