//! JSON-with-comments reading, as agent config files are written.
//!
//! Agents keep their MCP config as JSON with comments and trailing commas
//! (Cursor's and Droid's `mcp.json`, OpenCode's `opencode.jsonc`, Copilot's
//! `mcp-config.json`) or as inline JSON in an environment variable
//! (OpenCode's `OPENCODE_CONFIG_CONTENT`). Orca reads them through
//! `jsonc-parser`; this is the equivalent read: comments and trailing commas
//! are dropped, a byte-order mark is skipped, and an empty document is an
//! empty object (agy leaves an empty `mcp_config.json` behind).
//!
//! Text-preserving edits of these files live in [`crate::mcp::file_sync`],
//! which parses the same grammar with offsets.

use serde_json::Value;

/// Why a JSONC document did not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsoncError {
    pub message: String,
    /// Byte offset in the original text.
    pub offset: usize,
}

impl std::fmt::Display for JsoncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (at byte {})", self.message, self.offset)
    }
}

impl std::error::Error for JsoncError {}

/// Read a JSONC document. An empty or whitespace-only document reads as `{}`.
pub fn parse_jsonc(text: &str) -> Result<Value, JsoncError> {
    match parse_jsonc_optional(text)? {
        Some(value) => Ok(value),
        None => Ok(serde_json::Map::new().into()),
    }
}

/// Like [`parse_jsonc`], but an empty document is `None` rather than `{}`.
pub fn parse_jsonc_optional(text: &str) -> Result<Option<Value>, JsoncError> {
    let stripped = strip_jsonc(text)?;
    if stripped.trim().is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(&stripped).map_err(|err| {
        // serde_json reports a line/column; the text keeps its byte offsets,
        // so the column maps straight back onto the original.
        let offset = byte_offset_of(&stripped, err.line(), err.column());
        JsoncError {
            message: err.to_string(),
            offset,
        }
    })?;
    Ok(Some(value))
}

/// `text` with comments and trailing commas removed.
///
/// Removed bytes become spaces (newlines stay newlines), so every remaining
/// byte keeps its offset — an error position or a later text edit can be
/// mapped back onto the file the user wrote.
pub fn strip_jsonc(text: &str) -> Result<String, JsoncError> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    // A byte-order mark is skipped, not copied: serde_json rejects it.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        out.extend_from_slice(b"   ");
        index = 3;
    }
    let mut pending_commas: Vec<usize> = Vec::new();
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'"' => {
                // A string may hold any of the syntax characters.
                let start = index;
                index += 1;
                while index < bytes.len() {
                    match bytes[index] {
                        b'\\' => index += 2,
                        b'"' => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                if index > bytes.len() {
                    return Err(JsoncError {
                        message: "unterminated string".into(),
                        offset: start,
                    });
                }
                pending_commas.clear();
                out.extend_from_slice(&bytes[start..index]);
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                let start = index;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
                out.extend(std::iter::repeat_n(b' ', index - start));
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                let start = index;
                index += 2;
                while index < bytes.len()
                    && !(bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/'))
                {
                    index += 1;
                }
                if index >= bytes.len() {
                    return Err(JsoncError {
                        message: "unterminated block comment".into(),
                        offset: start,
                    });
                }
                index += 2;
                // Newlines inside a block comment are kept, so line numbers hold.
                for &commented in &bytes[start..index] {
                    out.push(if commented == b'\n' { b'\n' } else { b' ' });
                }
            }
            b',' => {
                // A trailing comma is one followed (past whitespace and
                // comments) by the close of the collection it is in.
                pending_commas.push(out.len());
                out.push(b',');
                index += 1;
            }
            b']' | b'}' => {
                for &comma in &pending_commas {
                    out[comma] = b' ';
                }
                pending_commas.clear();
                out.push(byte);
                index += 1;
            }
            _ => {
                if !byte.is_ascii_whitespace() {
                    // Anything but a value separator ends the "trailing" run:
                    // `[1, 2,]` keeps the first comma, drops the last.
                    pending_commas.clear();
                }
                out.push(byte);
                index += 1;
            }
        }
    }
    if !pending_commas.is_empty() {
        return Err(JsoncError {
            message: "unexpected end of JSON input".into(),
            offset: pending_commas[0],
        });
    }
    // `strip_jsonc` only replaces bytes one-for-one with ASCII, so the
    // result is valid UTF-8 whenever the input was.
    Ok(String::from_utf8(out)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}

/// serde_json's 1-based line and column, as a byte offset into `text`.
fn byte_offset_of(text: &str, line: usize, column: usize) -> usize {
    let mut offset = 0;
    for (number, current) in text.lines().enumerate() {
        if number + 1 == line {
            return offset + column.saturating_sub(1);
        }
        offset += current.len() + 1;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_comments_trailing_commas_and_empty_documents() {
        let value = parse_jsonc(
            r#"{
                // Cursor writes comments here.
                "mcpServers": {
                    /* block
                       comment */ "linear": { "command": "npx", /* inner */ "args": ["-y", "x"], },
                },
            }"#,
        )
        .unwrap();
        assert_eq!(value["mcpServers"]["linear"]["args"], json!(["-y", "x"]));

        assert_eq!(parse_jsonc("").unwrap(), json!({}));
        assert_eq!(parse_jsonc("  \n\t").unwrap(), json!({}));
        assert_eq!(parse_jsonc_optional("").unwrap(), None);
        assert_eq!(
            parse_jsonc("\u{feff}{\"a\": 1}").unwrap(),
            json!({ "a": 1 })
        );
        assert_eq!(parse_jsonc("[1, 2, ]").unwrap(), json!([1, 2]));
    }

    #[test]
    fn keeps_syntax_characters_inside_strings() {
        let value = parse_jsonc(
            r#"{"url": "https://x.test/a,b", "note": "not // a comment", "q": "a\"}\\) with , ] and }"}"#,
        )
        .unwrap();
        assert_eq!(value["url"], json!("https://x.test/a,b"));
        assert_eq!(value["note"], json!("not // a comment"));
    }

    #[test]
    fn reports_unterminated_input() {
        let err = parse_jsonc("{\"a\": 1,").unwrap_err();
        assert_eq!(err.message, "unexpected end of JSON input");
        assert_eq!(err.offset, "{\"a\": 1".len());
        assert!(parse_jsonc("{\"a\": /* open").is_err());
        assert!(parse_jsonc("{\"a\": \"open").is_err());
        // A syntax error carries the offset of the offending byte.
        let err = parse_jsonc("{\n  \"a\": x\n}").unwrap_err();
        assert_eq!(err.offset, "{\n  \"a\": ".len());
    }
}
