//! A small YAML reader for the one harness settings file Autonomics must
//! read (OMP's `config.yml`), which holds a few mappings, lists and scalars.
//!
//! It is deliberately not a general YAML implementation: block mappings and
//! sequences by indentation, flow `[a, b]` / `{k: v}`, single- and
//! double-quoted scalars, `#` comments, `|`/`>` block scalars and the usual
//! null/boolean/number literals. Anything else is an error, and the caller
//! then treats the file as unreadable rather than guessing.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for YamlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for YamlError {}

struct Line {
    indent: usize,
    text: String,
    number: usize,
}

const BLANK_INDENT: usize = usize::MAX;

fn err(line: usize, message: impl Into<String>) -> YamlError {
    YamlError {
        line,
        message: message.into(),
    }
}

fn is_blank(line: &Line) -> bool {
    line.text.is_empty()
}

/// Whether a line opens a sequence item (`-` alone, or `- ` then its content).
fn is_item(line: &Line) -> bool {
    line.text == "-"
        || line
            .text
            .strip_prefix('-')
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// The indent of an item's content on its `- ` line.
fn item_content(line: &Line) -> String {
    line.text
        .strip_prefix('-')
        .map(|rest| rest.trim_start().to_string())
        .unwrap_or_default()
}

fn item_content_indent(line: &Line) -> usize {
    line.indent + (line.text.len() - item_content(line).len())
}

fn skip_blanks(lines: &[Line], at: &mut usize) {
    while *at < lines.len() && is_blank(&lines[*at]) {
        *at += 1;
    }
}

/// `text` up to a `#` comment: a `#` at the start or after whitespace, outside quotes.
fn strip_comment(text: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (index, ch) in text.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single
                && !in_double
                && (index == 0 || text[..index].ends_with(char::is_whitespace)) =>
            {
                return &text[..index];
            }
            _ => {}
        }
    }
    text
}

fn unescape_double(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn parse_scalar(raw: &str, line: usize) -> Result<Value, YamlError> {
    let text = raw.trim();
    if text.is_empty() || matches!(text, "~" | "null" | "Null" | "NULL") {
        return Ok(Value::Null);
    }
    if let Some(inner) = text.strip_prefix('"') {
        return inner.strip_suffix('"').map_or_else(
            || Err(err(line, "unterminated double-quoted scalar")),
            |inner| Ok(Value::String(unescape_double(inner))),
        );
    }
    if let Some(inner) = text.strip_prefix('\'') {
        return inner.strip_suffix('\'').map_or_else(
            || Err(err(line, "unterminated single-quoted scalar")),
            |inner| Ok(Value::String(inner.replace("''", "'"))),
        );
    }
    match text {
        "true" | "True" | "TRUE" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(Value::Bool(false)),
        _ => {}
    }
    if let Ok(number) = text.parse::<i64>() {
        return Ok(Value::from(number));
    }
    if text.chars().any(|ch| ch.is_ascii_digit()) && !text.contains(char::is_whitespace) {
        if let Ok(number) = text.parse::<f64>() {
            return Ok(serde_json::Number::from_f64(number).map_or(Value::Null, Value::Number));
        }
    }
    Ok(Value::String(text.to_string()))
}

/// Split `inner` (the text between `[` `]` or `{` `}`) on top-level commas.
fn split_flow(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut current = String::new();
    for ch in inner.chars() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                current.push(ch);
            }
            '"' if !in_single => {
                in_double = !in_double;
                current.push(ch);
            }
            '[' | '{' if !in_single && !in_double => {
                depth += 1;
                current.push(ch);
            }
            ']' | '}' if !in_single && !in_double => depth = depth.saturating_sub(1),
            ',' if depth == 0 && !in_single && !in_double => {
                parts.push(std::mem::take(&mut current))
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

/// Split `key: value` at the first `:` outside quotes that ends the text or is
/// followed by whitespace.
fn split_key_value(text: &str) -> Option<(String, String)> {
    let mut in_single = false;
    let mut in_double = false;
    for (index, ch) in text.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            ':' if !in_single && !in_double => {
                let rest = &text[index + 1..];
                if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                    return Some((text[..index].to_string(), rest.to_string()));
                }
            }
            _ => {}
        }
    }
    None
}

fn clean_key(key: &str) -> String {
    let key = key.trim();
    key.strip_prefix('"')
        .and_then(|key| key.strip_suffix('"'))
        .or_else(|| {
            key.strip_prefix('\'')
                .and_then(|key| key.strip_suffix('\''))
        })
        .unwrap_or(key)
        .to_string()
}

fn parse_flow(text: &str, line: usize) -> Result<Value, YamlError> {
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('[') {
        let inner = inner
            .strip_suffix(']')
            .ok_or_else(|| err(line, "unterminated flow sequence"))?;
        return Ok(Value::Array(
            split_flow(inner)
                .into_iter()
                .map(|part| parse_flow(&part, line))
                .collect::<Result<_, _>>()?,
        ));
    }
    if let Some(inner) = text.strip_prefix('{') {
        let inner = inner
            .strip_suffix('}')
            .ok_or_else(|| err(line, "unterminated flow mapping"))?;
        let mut map = Map::new();
        for part in split_flow(inner) {
            let Some((key, value)) = split_key_value(&part) else {
                return Err(err(line, "a flow mapping needs `key: value`"));
            };
            map.insert(clean_key(&key), parse_flow(&value, line)?);
        }
        return Ok(Value::Object(map));
    }
    parse_scalar(text, line)
}

/// The lines of a `|` or `>` block scalar, with their shared indentation removed.
fn block_scalar(
    lines: &[Line],
    at: &mut usize,
    key_indent: usize,
    header: &str,
) -> Result<Value, YamlError> {
    let folded = header.starts_with('>');
    let strip = header.contains('-');
    let mut body: Vec<(usize, String)> = Vec::new();
    let mut content_indent = None;
    while *at < lines.len() {
        let line = &lines[*at];
        if is_blank(line) {
            body.push((0, String::new()));
            *at += 1;
            continue;
        }
        if line.indent <= key_indent {
            break;
        }
        let indent = *content_indent.get_or_insert(line.indent);
        if line.indent < indent {
            return Err(err(
                line.number,
                "a block scalar line is less indented than the first",
            ));
        }
        body.push((line.indent - indent, line.text.clone()));
        *at += 1;
    }
    // Trailing blank lines belong to the scalar only with the keep indicator.
    if !header.contains('+') {
        while body.last().is_some_and(|(_, text)| text.is_empty()) {
            body.pop();
        }
    }
    let mut out = String::new();
    for (index, (indent, text)) in body.iter().enumerate() {
        if index > 0 {
            let previous_blank = index > 0 && body[index - 1].1.is_empty();
            if !folded || previous_blank || *indent > 0 {
                out.push('\n');
            } else if !text.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
        }
        out.push_str(&" ".repeat(*indent));
        out.push_str(text);
    }
    if !strip {
        out.push('\n');
    }
    Ok(Value::String(out))
}

/// Parse the value that follows a `key:` with nothing on its line.
fn nested_value(lines: &[Line], at: &mut usize, key_indent: usize) -> Result<Value, YamlError> {
    skip_blanks(lines, at);
    let Some(next) = lines.get(*at) else {
        return Ok(Value::Null);
    };
    if next.indent > key_indent {
        return parse_block(lines, at, next.indent);
    }
    // A sequence may sit at its key's own indentation.
    if next.indent == key_indent && is_item(next) {
        return parse_block(lines, at, key_indent);
    }
    Ok(Value::Null)
}

fn insert_entry(
    map: &mut Map<String, Value>,
    key: String,
    value: Value,
    line: usize,
) -> Result<(), YamlError> {
    if map
        .insert(key.clone(), value)
        .is_some_and(|earlier| !earlier.is_null())
    {
        return Err(err(line, format!("`{key}` is given twice")));
    }
    Ok(())
}

/// Read one `key: value` and the block under it into `map`.
fn mapping_entry(
    lines: &[Line],
    at: &mut usize,
    map: &mut Map<String, Value>,
    key: &str,
    value: &str,
    indent: usize,
    number: usize,
) -> Result<(), YamlError> {
    let value = value.trim();
    let parsed = if value.is_empty() {
        nested_value(lines, at, indent)?
    } else if value.starts_with('|') || value.starts_with('>') {
        block_scalar(lines, at, indent, value)?
    } else {
        parse_flow(value, number)?
    };
    insert_entry(map, clean_key(key), parsed, number)
}

/// The block that starts at `lines[at]`: a mapping or a sequence indented
/// `indent`, or null when there is nothing there.
fn parse_block(lines: &[Line], at: &mut usize, indent: usize) -> Result<Value, YamlError> {
    skip_blanks(lines, at);
    let Some(first) = lines.get(*at) else {
        return Ok(Value::Null);
    };
    if first.indent < indent {
        return Ok(Value::Null);
    }
    let indent = first.indent;
    if !is_item(first) {
        return parse_mapping(lines, at, indent);
    }
    let mut items = Vec::new();
    loop {
        skip_blanks(lines, at);
        let Some(line) = lines.get(*at) else {
            break;
        };
        if line.indent < indent {
            break;
        }
        if line.indent > indent {
            return Err(err(line.number, "unexpected indentation"));
        }
        if !is_item(line) {
            break;
        }
        let content = item_content(line);
        let content_indent = item_content_indent(line);
        let number = line.number;
        *at += 1;
        if content.is_empty() {
            items.push(nested_value(lines, at, indent)?);
        } else if let Some((key, value)) = split_key_value(&content) {
            // A mapping that starts on the `- ` line; its other keys line up
            // under the first.
            let mut map = Map::new();
            mapping_entry(lines, at, &mut map, &key, &value, content_indent, number)?;
            skip_blanks(lines, at);
            if lines
                .get(*at)
                .is_some_and(|next| next.indent == content_indent && !is_item(next))
            {
                let more = parse_mapping(lines, at, content_indent)?;
                if let Value::Object(more) = more {
                    for (key, value) in more {
                        insert_entry(&mut map, key, value, number)?;
                    }
                }
            }
            items.push(Value::Object(map));
        } else {
            items.push(parse_flow(&content, number)?);
        }
    }
    Ok(Value::Array(items))
}

fn parse_mapping(lines: &[Line], at: &mut usize, indent: usize) -> Result<Value, YamlError> {
    let mut map = Map::new();
    loop {
        skip_blanks(lines, at);
        let Some(line) = lines.get(*at) else {
            break;
        };
        if line.indent < indent {
            break;
        }
        if line.indent > indent {
            return Err(err(line.number, "unexpected indentation"));
        }
        let Some((key, value)) = split_key_value(&line.text) else {
            return Err(err(
                line.number,
                format!("expected `key: value`, found `{}`", line.text),
            ));
        };
        let number = line.number;
        *at += 1;
        mapping_entry(lines, at, &mut map, &key, &value, indent, number)?;
    }
    Ok(Value::Object(map))
}

/// Read a YAML document. An empty document (or one of comments only) is `{}`.
pub fn parse_yaml(text: &str) -> Result<Map<String, Value>, YamlError> {
    let mut lines: Vec<Line> = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let raw = if number == 0 {
            raw.strip_prefix('\u{feff}').unwrap_or(raw)
        } else {
            raw
        };
        let trimmed_start = raw.trim_start();
        // Document markers; a `---` may carry the first key on its line.
        let body = trimmed_start
            .strip_prefix("---")
            .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            .map(|rest| {
                let marker_at = raw.len() - trimmed_start.len();
                format!("{}{}", &" ".repeat(marker_at + 3), rest)
            })
            .unwrap_or_else(|| raw.to_string());
        if trimmed_start.starts_with("...") || trimmed_start.starts_with('#') {
            continue;
        }
        let stripped = strip_comment(&body);
        let trimmed_end = stripped.trim_end();
        let indent = trimmed_end.len() - trimmed_end.trim_start().len();
        let text = trimmed_end.trim_start().to_string();
        lines.push(Line {
            indent: if text.is_empty() {
                BLANK_INDENT
            } else {
                indent
            },
            text,
            number: number + 1,
        });
    }
    let mut at = 0;
    skip_blanks(&lines, &mut at);
    if at >= lines.len() {
        return Ok(Map::new());
    }
    let indent = lines[at].indent;
    match parse_block(&lines, &mut at, indent)? {
        Value::Object(map) => Ok(map),
        other => Ok(Map::from_iter([("value".to_string(), other)])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_shapes_an_omp_settings_file_has() {
        let text = r#"
# OMP settings
theme: dark
model:
  provider: anthropic
  id: sonnet
disabledProviders:
  - native
disabledExtensions: ["mcp:legacy", 'mcp:other']
mcp:
  enableProjectConfig: false
timeout: 30
retries: 3.5
debug: true
quiet: no
notes: |
  first
    kept
  second
summary: >
  folded one
  folded two

empty:
list_at_key_indent:
- a
- b
mcp.enableProjectConfig: true
url: https://example.test/a#b
quoted: "a: b # c"
servers:
  - name: one
    url: https://one.test
  - name: two
    command: npx
    args:
      - -y
      - srv
"#;
        let doc = parse_yaml(text).unwrap();
        let root = Value::Object(doc);
        assert_eq!(root["theme"], json!("dark"));
        assert_eq!(
            root["model"],
            json!({"provider": "anthropic", "id": "sonnet"})
        );
        assert_eq!(root["disabledProviders"], json!(["native"]));
        assert_eq!(
            root["disabledExtensions"],
            json!(["mcp:legacy", "mcp:other"])
        );
        assert_eq!(root["mcp"]["enableProjectConfig"], json!(false));
        assert_eq!(root["timeout"], json!(30));
        assert_eq!(root["retries"], json!(3.5));
        assert_eq!(root["debug"], json!(true));
        assert_eq!(root["url"], json!("https://example.test/a#b"));
        assert_eq!(root["quoted"], json!("a: b # c"));
        assert_eq!(root["notes"], json!("first\n  kept\nsecond\n"));
        assert_eq!(root["summary"], json!("folded one folded two\n"));
        assert_eq!(root["empty"], Value::Null);
        assert_eq!(root["list_at_key_indent"], json!(["a", "b"]));
        assert_eq!(root["mcp.enableProjectConfig"], json!(true));
        assert_eq!(
            root["servers"],
            json!([
                {"name": "one", "url": "https://one.test"},
                {"name": "two", "command": "npx", "args": ["-y", "srv"]}
            ])
        );
        assert!(parse_yaml("").unwrap().is_empty());
        assert!(parse_yaml("# only a comment\n").unwrap().is_empty());
        assert_eq!(parse_yaml("---\ntheme: x\n").unwrap()["theme"], json!("x"));
    }

    #[test]
    fn a_malformed_document_is_an_error() {
        assert!(parse_yaml("key value without colon").is_err());
        assert!(parse_yaml("a: [1, 2").is_err());
        assert!(parse_yaml("a:\n  b: 1\n   c: 2").is_err());
        assert!(parse_yaml("a: 1\na: 2").is_err());
    }
}
