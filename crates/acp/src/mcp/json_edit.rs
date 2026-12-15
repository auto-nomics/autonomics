//! Text-preserving edits of a JSON-with-comments file (Orca
//! `agent-configs/json-property-insertion.ts` and
//! `json-property-removal.ts`, which use `jsonc-parser`'s offset-aware tree).
//!
//! A harness's MCP file is the user's: an edit adds or removes exactly the
//! properties that are Autonomics's, so indentation, comments, key order and
//! every other byte stay as written, and what is added can be taken back
//! byte for byte.

use std::collections::HashSet;

/// One node of a parsed document, with where it is in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonNode {
    pub kind: JsonKind,
    /// Byte offset of the node's first character.
    pub offset: usize,
    pub length: usize,
    /// A property's key text, or a string's text.
    pub value: Option<String>,
    /// An object's properties, an array's items, or a property's key and value.
    pub children: Vec<JsonNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonKind {
    Object,
    Array,
    Property,
    String,
    Number,
    Literal,
}

impl JsonNode {
    /// The value of a property node.
    pub fn value_node(&self) -> Option<&JsonNode> {
        (self.kind == JsonKind::Property)
            .then(|| self.children.get(1))
            .flatten()
    }
}

/// Parse a JSONC document into a tree whose offsets address the original text.
/// `None` when it does not parse.
pub fn parse_tree(text: &str) -> Option<JsonNode> {
    // Comments and trailing commas become spaces, one byte for one, so every
    // offset in the stripped text is an offset in the original.
    let stripped = crate::jsonc::strip_jsonc(text).ok()?;
    let bytes = stripped.as_bytes();
    let mut parser = Parser { bytes, at: 0 };
    parser.whitespace();
    let node = parser.value()?;
    parser.whitespace();
    (parser.at == bytes.len()).then_some(node)
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn whitespace(&mut self) {
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }

    fn value(&mut self) -> Option<JsonNode> {
        self.whitespace();
        let offset = self.at;
        let byte = *self.bytes.get(self.at)?;
        let mut node = match byte {
            b'{' => {
                self.at += 1;
                let mut children = Vec::new();
                loop {
                    self.whitespace();
                    if self.bytes.get(self.at) == Some(&b'}') {
                        self.at += 1;
                        break;
                    }
                    children.push(self.property()?);
                    self.whitespace();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {}
                        _ => return None,
                    }
                }
                JsonNode {
                    kind: JsonKind::Object,
                    offset,
                    length: self.at - offset,
                    value: None,
                    children,
                }
            }
            b'[' => {
                self.at += 1;
                let mut children = Vec::new();
                loop {
                    self.whitespace();
                    if self.bytes.get(self.at) == Some(&b']') {
                        self.at += 1;
                        break;
                    }
                    children.push(self.value()?);
                    self.whitespace();
                    match self.bytes.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {}
                        _ => return None,
                    }
                }
                JsonNode {
                    kind: JsonKind::Array,
                    offset,
                    length: self.at - offset,
                    value: None,
                    children,
                }
            }
            b'"' => {
                let text = self.string()?;
                JsonNode {
                    kind: JsonKind::String,
                    offset,
                    length: self.at - offset,
                    value: Some(text),
                    children: Vec::new(),
                }
            }
            b't' | b'f' | b'n' => {
                let literal = match byte {
                    b't' => "true",
                    b'f' => "false",
                    _ => "null",
                };
                stripped_at(self.bytes, self.at)
                    .starts_with(literal)
                    .then_some(())?;
                self.at += literal.len();
                JsonNode {
                    kind: JsonKind::Literal,
                    offset,
                    length: self.at - offset,
                    value: Some(literal.to_string()),
                    children: Vec::new(),
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = self.at;
                if self.bytes.get(self.at) == Some(&b'-') {
                    self.at += 1;
                }
                let digits = |at: &mut usize| {
                    while self.bytes.get(*at).is_some_and(|b| b.is_ascii_digit()) {
                        *at += 1;
                    }
                };
                digits(&mut self.at);
                if self.bytes.get(self.at) == Some(&b'.') {
                    self.at += 1;
                    digits(&mut self.at);
                }
                if matches!(self.bytes.get(self.at), Some(b'e') | Some(b'E')) {
                    self.at += 1;
                    if matches!(self.bytes.get(self.at), Some(b'+') | Some(b'-')) {
                        self.at += 1;
                    }
                    digits(&mut self.at);
                }
                (self.at > start).then_some(())?;
                JsonNode {
                    kind: JsonKind::Number,
                    offset,
                    length: self.at - offset,
                    value: Some(stripped_at(self.bytes, start)[..self.at - start].to_string()),
                    children: Vec::new(),
                }
            }
            _ => return None,
        };
        node.length = self.at - offset;
        Some(node)
    }

    fn string(&mut self) -> Option<String> {
        if self.bytes.get(self.at) != Some(&b'"') {
            return None;
        }
        let start = self.at + 1;
        self.at += 1;
        while let Some(byte) = self.bytes.get(self.at) {
            match byte {
                b'\\' => self.at += 2,
                b'"' => {
                    let raw = stripped_at(self.bytes, start);
                    let text = raw[..self.at - start].to_string();
                    self.at += 1;
                    return serde_json::from_str::<String>(&format!("\"{text}\"")).ok();
                }
                _ => self.at += 1,
            }
        }
        None
    }

    fn property(&mut self) -> Option<JsonNode> {
        self.whitespace();
        let offset = self.at;
        let key = JsonNode {
            kind: JsonKind::String,
            offset,
            length: 0,
            value: self.string(),
            children: Vec::new(),
        };
        let key_end = self.at;
        let mut key = key;
        key.length = key_end - offset;
        self.whitespace();
        if self.bytes.get(self.at) != Some(&b':') {
            return None;
        }
        self.at += 1;
        let value = self.value()?;
        Some(JsonNode {
            kind: JsonKind::Property,
            offset,
            length: value.offset + value.length - offset,
            value: key.value.clone(),
            children: vec![key, value],
        })
    }
}

fn stripped_at(bytes: &[u8], at: usize) -> &str {
    std::str::from_utf8(&bytes[at..]).unwrap_or("")
}

/// Match JSONC value parsing: the last property with a name is the active one.
pub fn find_active_node<'a>(tree: Option<&'a JsonNode>, path: &[&str]) -> Option<&'a JsonNode> {
    let mut node = tree;
    for key in path {
        node = node?
            .children
            .iter()
            .rev()
            .find(|property| property.value.as_deref() == Some(*key))?
            .value_node();
    }
    node
}

/// The offset of the first character after spaces and comments from `index`.
pub fn skip_trivia(text: &str, index: usize) -> usize {
    let bytes = text.as_bytes();
    let mut at = index;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte.is_ascii_whitespace() {
            at += 1;
        } else if byte == b'/' && bytes.get(at + 1) == Some(&b'/') {
            at = text[at..]
                .find('\n')
                .map_or(bytes.len(), |found| at + found);
        } else if byte == b'/' && bytes.get(at + 1) == Some(&b'*') {
            at = text[at + 2..]
                .find("*/")
                .map_or(bytes.len(), |found| at + found + 4);
        } else {
            break;
        }
    }
    at
}

/// Widens `[start, end)` to its whole lines when nothing else shares them.
fn whole_lines(text: &str, start: usize, end: usize) -> (usize, usize) {
    let line_start = text[..start].rfind('\n').map_or(0, |found| found + 1);
    let line_end = text[end..]
        .find('\n')
        .map_or(text.len(), |found| end + found + 1);
    let before = text[line_start..start].trim();
    let after = text[end..line_end].trim();
    if before.is_empty() && after.is_empty() {
        (line_start, line_end)
    } else {
        (start, end)
    }
}

/// Removes `node`, an object property or array item, with one separating
/// comma, keeping the comments around it. `previous`: its preceding sibling,
/// whose comma goes when `node` is last.
pub fn remove_node(text: &str, node: &JsonNode, previous: Option<&JsonNode>) -> String {
    let bytes = text.as_bytes();
    let start = node.offset;
    let end = node.offset + node.length;
    let after_value = skip_trivia(text, end);
    if bytes.get(after_value) == Some(&b',') || previous.is_none() {
        let comma = if bytes.get(after_value) == Some(&b',') {
            after_value
        } else {
            usize::MAX
        };
        // A comment between the value and its comma stays; only the comma goes.
        let comment_before_comma = comma != usize::MAX && !text[end..comma].trim().is_empty();
        let (from, line_end) = whole_lines(
            text,
            start,
            if comma == usize::MAX || comment_before_comma {
                end
            } else {
                comma + 1
            },
        );
        let mut to = line_end;
        // Inline, the text around it keeps one space, not two.
        while from == start && matches!(bytes.get(to), Some(b' ') | Some(b'\t')) {
            to += 1;
        }
        if comment_before_comma {
            return format!(
                "{}{}{}",
                &text[..from],
                &text[to..comma],
                &text[comma + 1..]
            );
        }
        return format!("{}{}", &text[..from], &text[to..]);
    }
    // The last property: its comma is the one after the previous property.
    let previous = previous.expect("checked above");
    let comma = skip_trivia(text, previous.offset + previous.length);
    if bytes.get(comma) != Some(&b',') {
        return text.to_string();
    }
    if text[comma + 1..start].trim().is_empty() {
        return format!("{}{}", &text[..comma], &text[end..]);
    }
    let (from, to) = whole_lines(text, start, end);
    format!(
        "{}{}{}",
        &text[..comma],
        &text[comma + 1..from],
        &text[to..]
    )
}

/// Removes the object properties named in `names` under `path`, taking their
/// whole lines when they have them to themselves.
pub fn remove_properties(text: &str, path: &[&str], names: &[&str]) -> String {
    if names.is_empty() {
        return text.to_string();
    }
    let Some(tree) = parse_tree(text) else {
        return text.to_string();
    };
    let Some(object) = find_active_node(Some(&tree), path) else {
        return text.to_string();
    };
    if object.kind != JsonKind::Object {
        return text.to_string();
    }
    let siblings = &object.children;
    // Keep shadowed user values; only the last property is the one the reader
    // inspected.
    let mut wanted: HashSet<&str> = names.iter().copied().collect();
    let mut removing: Vec<usize> = Vec::new();
    for index in (0..siblings.len()).rev() {
        if wanted.is_empty() {
            break;
        }
        let key = siblings[index].value.as_deref().unwrap_or("");
        if wanted.remove(key) {
            removing.push(index);
        }
    }
    // Last first, so every offset still to be used lies before the text
    // already cut.
    let mut next = text.to_string();
    for index in removing {
        next = remove_node(
            &next,
            &siblings[index],
            index.checked_sub(1).map(|at| &siblings[at]),
        );
    }
    next
}

/// Removes the property at `path` only while its value is `{}` with nothing
/// inside, not even a comment.
pub fn remove_empty_object_property(text: &str, path: &[&str]) -> String {
    if path.is_empty() {
        return text.to_string();
    }
    let Some(tree) = parse_tree(text) else {
        return text.to_string();
    };
    let Some(value) = find_active_node(Some(&tree), path) else {
        return text.to_string();
    };
    if value.kind != JsonKind::Object
        || !text[value.offset + 1..value.offset + value.length - 1]
            .trim()
            .is_empty()
    {
        return text.to_string();
    }
    // The property is the value's parent: find it by its span.
    let property = find_property_of(Some(&tree), value);
    let Some((property, previous)) = property else {
        return text.to_string();
    };
    remove_node(text, property, previous)
}

/// The property node wrapping `value`, and its preceding sibling.
fn find_property_of<'a>(
    tree: Option<&'a JsonNode>,
    value: &JsonNode,
) -> Option<(&'a JsonNode, Option<&'a JsonNode>)> {
    let node = tree?;
    if node.kind == JsonKind::Property
        && node
            .value_node()
            .is_some_and(|inner| inner.offset == value.offset && inner.length == value.length)
    {
        return Some((node, None));
    }
    for (index, child) in node.children.iter().enumerate() {
        if let Some(found) = find_property_of(Some(child), value) {
            return Some((found.0, found.1));
        }
        if child.kind == JsonKind::Property
            && child
                .value_node()
                .is_some_and(|inner| inner.offset == value.offset && inner.length == value.length)
        {
            return Some((child, index.checked_sub(1).map(|at| &node.children[at])));
        }
    }
    None
}

fn line_indent(text: &str, offset: usize) -> String {
    let line_start = text[..offset].rfind('\n').map_or(0, |found| found + 1);
    text[line_start..offset]
        .chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect()
}

/// A JSON value whose object keys keep the order they were written in
/// (`JSON.stringify`'s), for text that is compared with what a file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonText {
    /// A scalar, already JSON (a string, a number, `true`, `null`).
    Raw(String),
    Array(Vec<JsonText>),
    Object(Vec<(String, JsonText)>),
}

impl JsonText {
    pub fn string(text: impl Into<String>) -> Self {
        Self::Raw(serde_json::to_string(&text.into()).unwrap_or_default())
    }

    /// The value as JSON, indented by `unit` per level (`JSON.stringify(value,
    /// null, unit)`).
    pub fn render(&self, unit: &str) -> String {
        self.render_at(unit, "")
    }

    fn render_at(&self, unit: &str, indent: &str) -> String {
        let inner = format!("{indent}{unit}");
        match self {
            Self::Raw(raw) => raw.clone(),
            Self::Array(items) if items.is_empty() => "[]".to_string(),
            Self::Array(items) => format!(
                "[\n{inner}{}\n{indent}]",
                items
                    .iter()
                    .map(|item| item.render_at(unit, &inner))
                    .collect::<Vec<_>>()
                    .join(&format!(",\n{inner}"))
            ),
            Self::Object(fields) if fields.is_empty() => "{}".to_string(),
            Self::Object(fields) => format!(
                "{{\n{inner}{}\n{indent}}}",
                fields
                    .iter()
                    .map(|(key, value)| {
                        format!(
                            "{}: {}",
                            serde_json::to_string(key).unwrap_or_default(),
                            value.render_at(unit, &inner)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(&format!(",\n{inner}"))
            ),
        }
    }

    /// The value as `serde_json` sees it.
    pub fn to_value(&self) -> serde_json::Value {
        match self {
            Self::Raw(raw) => serde_json::from_str(raw).unwrap_or(serde_json::Value::Null),
            Self::Array(items) => {
                serde_json::Value::Array(items.iter().map(|item| item.to_value()).collect())
            }
            Self::Object(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_value()))
                    .collect(),
            ),
        }
    }
}

/// `value` as JSON, indented by `unit` per level.
pub fn pretty_json(value: &serde_json::Value, unit: &str) -> String {
    use serde_json::Value;
    match value {
        Value::Object(map) if !map.is_empty() => {
            let inner: Vec<String> = map
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{}{}: {}",
                        unit,
                        serde_json::to_string(key).unwrap_or_default(),
                        pretty_json(value, unit)
                    )
                })
                .collect();
            format!("{{\n{}\n}}", inner.join(",\n"))
        }
        Value::Array(items) if !items.is_empty() => {
            let inner: Vec<String> = items
                .iter()
                .map(|value| format!("{unit}{}", pretty_json(value, unit)))
                .collect();
            format!("[\n{}\n]", inner.join(",\n"))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Adds each `(name, value)` in order as the last properties of the object at
/// `path`, indented like their siblings. Only the new text goes in, so
/// [`remove_properties`] takes back exactly these bytes. `None` when there is
/// no object at `path`.
pub fn insert_properties(
    text: &str,
    path: &[&str],
    properties: &[(&str, JsonText)],
) -> Option<String> {
    let tree = parse_tree(text)?;
    let object = find_active_node(Some(&tree), path)?;
    if object.kind != JsonKind::Object {
        return None;
    }
    if properties.is_empty() {
        return Some(text.to_string());
    }
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let outer = line_indent(text, object.offset);
    let last = object.children.last();
    let indent = match last {
        Some(last) => line_indent(text, last.offset),
        None => format!("{outer}  "),
    };
    let unit = if indent.len() > outer.len() {
        indent[outer.len()..].to_string()
    } else {
        "  ".to_string()
    };
    let property: Vec<String> = properties
        .iter()
        .map(|(name, value)| {
            format!(
                "{}: {}",
                serde_json::to_string(name).unwrap_or_default(),
                value
                    .render(&unit)
                    .split('\n')
                    .collect::<Vec<_>>()
                    .join(&format!("{eol}{indent}"))
            )
        })
        .collect();
    let property = property.join(&format!(",{eol}{indent}"));
    let Some(last) = last else {
        // An empty object: the properties go on their own lines before `}`,
        // after any comment inside.
        let close = object.offset + object.length - 1;
        let inside = text[object.offset + 1..close].trim_end();
        return Some(format!(
            "{}{inside}{eol}{indent}{property}{eol}{outer}{}",
            &text[..object.offset + 1],
            &text[close..]
        ));
    };
    let end = last.offset + last.length;
    let after = skip_trivia(text, end);
    Some(if text.as_bytes().get(after) == Some(&b',') {
        // A trailing comma the user left stays where it is; the new property
        // follows it.
        format!(
            "{}{eol}{indent}{property}{}",
            &text[..after + 1],
            &text[after + 1..]
        )
    } else {
        format!("{},{eol}{indent}{property}{}", &text[..end], &text[end..])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tree_addresses_the_original_text() {
        let text = "{\n  // a\n  \"a\": 1,\n  \"b\": [true, null, \"x\\\"y\"],\n  \"a\": 2,\n}";
        let tree = parse_tree(text).unwrap();
        assert_eq!(tree.kind, JsonKind::Object);
        assert_eq!(tree.length, text.len());
        assert_eq!(tree.children.len(), 3);
        assert_eq!(
            &text[tree.children[0].offset..tree.children[0].offset + tree.children[0].length],
            "\"a\": 1"
        );
        let active = find_active_node(Some(&tree), &["a"]).unwrap();
        assert_eq!(active.value.as_deref(), Some("2"));
        let item = find_active_node(Some(&tree), &["b"]).unwrap();
        assert_eq!(item.children[2].value.as_deref(), Some("x\"y"));
        assert_eq!(find_active_node(Some(&tree), &["nope"]), None);
        assert!(parse_tree("{not json").is_none());
        assert!(parse_tree("{\"a\": 1} trailing").is_none());
        assert_eq!(skip_trivia("  /* c */ 1", 0), 10);
    }

    #[test]
    fn added_properties_take_their_siblings_indentation_and_come_back_out() {
        let text =
            "{\n  \"mcpServers\": {\n    \"mine\": { \"command\": \"npx\" }, // kept\n  }\n}\n";
        let with = insert_properties(
            text,
            &["mcpServers"],
            &[(
                "linear-autonomics-abc123",
                JsonText::Object(vec![
                    ("command".into(), JsonText::string("/usr/bin/autonomics")),
                    (
                        "args".into(),
                        JsonText::Array(vec![JsonText::string("mcp"), JsonText::string("connect")]),
                    ),
                    (
                        "env".into(),
                        JsonText::Object(vec![(
                            "AUTONOMICS_STATE_DIR".into(),
                            JsonText::string("/state"),
                        )]),
                    ),
                ]),
            )],
        )
        .unwrap();
        // As Orca's: a new property follows the last one's comma, so a
        // comment that ended that line now ends the new one. Keys keep their order.
        assert_eq!(
            with,
            "{\n  \"mcpServers\": {\n    \"mine\": { \"command\": \"npx\" },\n    \"linear-autonomics-abc123\": {\n      \"command\": \"/usr/bin/autonomics\",\n      \"args\": [\n        \"mcp\",\n        \"connect\"\n      ],\n      \"env\": {\n        \"AUTONOMICS_STATE_DIR\": \"/state\"\n      }\n    } // kept\n  }\n}\n"
        );
        // Taken back: `mine` is the last property again, so its comma goes
        // with the one that was removed (as Orca's). Without a comment in
        // between, the file is exactly as it was.
        assert_eq!(
            remove_properties(&with, &["mcpServers"], &["linear-autonomics-abc123"]),
            "{\n  \"mcpServers\": {\n    \"mine\": { \"command\": \"npx\" } // kept\n  }\n}\n"
        );
        let plain = "{\n  \"mcpServers\": {\n    \"mine\": { \"command\": \"npx\" }\n  }\n}\n";
        let with = insert_properties(
            plain,
            &["mcpServers"],
            &[("linear-autonomics-abc123", JsonText::Object(vec![]))],
        )
        .unwrap();
        assert_eq!(
            remove_properties(&with, &["mcpServers"], &["linear-autonomics-abc123"]),
            plain
        );
        // A trailing comma the user left stays where it is.
        let trailing = "{\n  \"mcpServers\": {\n    \"mine\": {},\n  }\n}";
        let with = insert_properties(
            trailing,
            &["mcpServers"],
            &[("x", JsonText::Raw("1".into()))],
        )
        .unwrap();
        assert_eq!(
            with,
            "{\n  \"mcpServers\": {\n    \"mine\": {},\n    \"x\": 1\n  }\n}"
        );
        // Removing the last property takes the comma before it, which was the
        // user's trailing one (as Orca's).
        assert_eq!(
            remove_properties(&with, &["mcpServers"], &["x"]),
            "{\n  \"mcpServers\": {\n    \"mine\": {}\n  }\n}"
        );
        // An empty object, with a comment inside, and with nothing.
        let empty = "{\n  \"mcpServers\": {\n    // nothing yet\n  }\n}";
        let with =
            insert_properties(empty, &["mcpServers"], &[("x", JsonText::Object(vec![]))]).unwrap();
        assert_eq!(
            with,
            "{\n  \"mcpServers\": {\n    // nothing yet\n    \"x\": {}\n  }\n}"
        );
        let bare = "{\"mcpServers\": {}}";
        let with = insert_properties(
            bare,
            &["mcpServers"],
            &[
                ("x", JsonText::Raw("true".into())),
                ("y", JsonText::Raw("null".into())),
            ],
        )
        .unwrap();
        // A property-less object nests one unit in from its line's start.
        assert_eq!(
            with,
            "{\"mcpServers\": {\n  \"x\": true,\n  \"y\": null\n}}"
        );
        // Each property's line goes, the newline before the first stays (as Orca's).
        assert_eq!(
            remove_properties(&with, &["mcpServers"], &["x", "y"]),
            "{\"mcpServers\": {\n}}"
        );
        assert_eq!(
            remove_empty_object_property("{\"mcpServers\": {\n}}", &["mcpServers"]),
            "{}"
        );
        // Inline and first properties.
        assert_eq!(
            insert_properties("{\"a\":1}", &[], &[("b", JsonText::Raw("2".into()))]).unwrap(),
            "{\"a\":1,\n\"b\": 2}"
        );
        assert_eq!(
            insert_properties("{}", &[], &[("b", JsonText::Raw("2".into()))]).unwrap(),
            "{\n  \"b\": 2\n}"
        );
        // CRLF files keep their endings.
        let crlf = "{\r\n  \"a\": 1\r\n}";
        assert_eq!(
            insert_properties(crlf, &[], &[("b", JsonText::Raw("2".into()))]).unwrap(),
            "{\r\n  \"a\": 1,\r\n  \"b\": 2\r\n}"
        );
        // No object there: nothing to add to.
        assert_eq!(
            insert_properties("{\"a\": 1}", &["a"], &[("b", JsonText::Raw("2".into()))]),
            None
        );
        assert_eq!(insert_properties("{\"a\": 1}", &["nope"], &[]), None);
    }

    #[test]
    fn removal_keeps_comments_and_shadows() {
        // Only the active property goes; a shadowed one stays.
        assert_eq!(
            remove_properties("{\"a\": 1, \"a\": 2, \"b\": 3}", &[], &["a"]),
            "{\"a\": 1, \"b\": 3}"
        );
        // The first, a middle and the last property.
        assert_eq!(
            remove_properties("{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}", &[], &["a"]),
            "{\n  \"b\": 2,\n  \"c\": 3\n}"
        );
        assert_eq!(
            remove_properties("{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}", &[], &["b"]),
            "{\n  \"a\": 1,\n  \"c\": 3\n}"
        );
        assert_eq!(
            remove_properties("{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}", &[], &["c"]),
            "{\n  \"a\": 1,\n  \"b\": 2\n}"
        );
        // Inline values keep one space, not two.
        assert_eq!(
            remove_properties("{\"a\": 1, \"b\": 2, \"c\": 3}", &[], &["b"]),
            "{\"a\": 1, \"c\": 3}"
        );
        // A comment between a value and its comma stays; only the comma goes.
        let commented = "{\n  \"a\": 1, // why\n  \"b\": 2\n}";
        assert_eq!(
            remove_properties(commented, &[], &["a"]),
            "{\n  // why\n  \"b\": 2\n}"
        );
        // A comment between the comma and what goes: the comma goes with it,
        // since what is left is now the last property (as Orca's).
        assert_eq!(
            remove_properties("{\n  \"a\": 1, // kept\n  \"b\": 2\n}", &[], &["b"]),
            "{\n  \"a\": 1 // kept\n}"
        );
        assert_eq!(
            remove_properties("{\n  \"a\": 1,\n  \"b\": 2\n}", &[], &["b"]),
            "{\n  \"a\": 1\n}"
        );
        // A string built with its order, read back as a value.
        let ordered = JsonText::Object(vec![
            ("z".into(), JsonText::Raw("1".into())),
            ("a".into(), JsonText::string("x")),
        ]);
        assert_eq!(ordered.render(""), "{\n\"z\": 1,\n\"a\": \"x\"\n}");
        assert_eq!(ordered.to_value(), json!({"a": "x", "z": 1}));
        // The whole line goes when the property has it to itself; what is
        // left of the object is only whitespace, which an emptied table's
        // removal then treats as empty.
        assert_eq!(
            remove_properties(
                "{\n  \"x\": {\n    \"b\": 2\n  },\n  \"a\": 1\n}",
                &["x"],
                &["b"]
            ),
            "{\n  \"x\": {\n  },\n  \"a\": 1\n}"
        );
        assert_eq!(
            remove_empty_object_property("{\n  \"x\": {\n  },\n  \"a\": 1\n}", &["x"]),
            "{\n  \"a\": 1\n}"
        );
        // A missing property, or an unparsable file, is left as it is.
        assert_eq!(
            remove_properties("{\"a\": 1}", &[], &["nope"]),
            "{\"a\": 1}"
        );
        assert_eq!(remove_properties("{oops", &[], &["a"]), "{oops");
        // An emptied table goes when nothing, not even a comment, is left in it.
        let emptied = "{\n  \"mcpServers\": {},\n  \"other\": 1\n}";
        assert_eq!(
            remove_empty_object_property(emptied, &["mcpServers"]),
            "{\n  \"other\": 1\n}"
        );
        let with_comment = "{\n  \"mcpServers\": {\n    // nothing\n  },\n  \"other\": 1\n}";
        assert_eq!(
            remove_empty_object_property(with_comment, &["mcpServers"]),
            with_comment
        );
        assert_eq!(
            remove_empty_object_property("{\n  \"mcpServers\": {\"a\": 1}\n}", &["mcpServers"]),
            "{\n  \"mcpServers\": {\"a\": 1}\n}"
        );
        assert_eq!(
            remove_empty_object_property("{\"other\": 1}", &["mcpServers"]),
            "{\"other\": 1}"
        );
    }
}
