//! Reading the front matter and the summary of a `SKILL.md`.
//!
//! Port of Orca's `shared/skills/discovery/skill-metadata.ts`
//! (`parseYamlFrontmatter`, `stripQuotePair`, `summarizeSkillMarkdown`,
//! `declaredSkillMetadata`) and of `readSkillSummary`
//! (`main/skills/discovery/skill-discovery-summary.ts`). The front matter is
//! read with a line grammar rather than a YAML library, as Orca does: it takes
//! top-level scalars (quoted, plain, folded and block), sequences of scalars,
//! and inline `#` comments. A nested mapping (`metadata:` with keys under it)
//! reads as an empty scalar, because its keys are indented.

use std::collections::BTreeMap;
use std::path::Path;

use super::types::{Frontmatter, FrontmatterValue, SkillSummary};

/// The most `SKILL.md` bytes read (Orca `MAX_MARKDOWN_BYTES`).
pub const MAX_MARKDOWN_BYTES: u64 = 256 * 1024;

/// Whether `c` is whitespace to a JavaScript `\s`: WhiteSpace plus the line
/// separators, including a byte-order mark but not U+0085.
fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn js_trim(value: &str) -> &str {
    value.trim_matches(is_js_space)
}

/// Characters a JavaScript `.` does not match.
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `key: value` on a top-level line (Orca `/^([A-Za-z0-9_-]+):\s*(.*)$/`);
/// `None` for every other line.
fn split_key_line(line: &str) -> Option<(&str, &str)> {
    if line.contains(is_line_terminator) {
        return None;
    }
    let (key, rest) = line.split_once(':')?;
    if key.is_empty()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    let value = rest.trim_start_matches(is_js_space);
    Some((key, value))
}

/// A blank or comment line (Orca `/^\s*(?:#.*)?$/`; a JavaScript `.` stops at
/// a line terminator, so a stray carriage return keeps it from matching).
fn is_blank_or_comment(line: &str) -> bool {
    let rest = line.trim_start_matches(is_js_space);
    rest.is_empty() || (rest.starts_with('#') && !rest.contains(is_line_terminator))
}

/// A sequence item (Orca `/^\s*-(?:\s(.*))?$/`): a dash that stands alone or
/// is followed by one whitespace character, so `--flag` stays a scalar.
fn sequence_item(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(is_js_space);
    let rest = rest.strip_prefix('-')?;
    match rest.chars().next() {
        None => Some(""),
        Some(c) if is_js_space(c) => {
            let item = &rest[c.len_utf8()..];
            (!item.contains(is_line_terminator)).then_some(item)
        }
        Some(_) => None,
    }
}

/// Whether a trimmed line opens a nested mapping (`author: x` under
/// `metadata:`; Orca `NESTED_MAPPING_KEY`).
fn is_nested_mapping_key(trimmed: &str) -> bool {
    match trimmed.split_once(':') {
        Some((key, rest)) => {
            !key.is_empty()
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                && (rest.is_empty() || rest.starts_with(is_js_space))
        }
        None => false,
    }
}

/// A block scalar header (Orca `BLOCK_SCALAR_HEADER`): `|` or `>`, an optional
/// indentation indicator and chomping indicator in either order, and an
/// optional comment. Answers the indentation indicator.
fn block_scalar_header(value: &str) -> Option<usize> {
    let mut chars = value.chars();
    if !matches!(chars.next(), Some('|' | '>')) {
        return None;
    }
    let mut rest = chars.as_str();
    let mut indicator = 0;
    match rest.chars().next() {
        Some(digit @ '1'..='9') => {
            indicator = digit.to_digit(10)? as usize;
            rest = &rest[1..];
            if matches!(rest.chars().next(), Some('+' | '-')) {
                rest = &rest[1..];
            }
        }
        Some('+' | '-') => {
            rest = &rest[1..];
            if let Some(digit @ '1'..='9') = rest.chars().next() {
                indicator = digit.to_digit(10)? as usize;
                rest = &rest[1..];
            }
        }
        _ => {}
    }
    // `(?:\s+#.*)?$`: nothing else, or whitespace then a comment.
    let comment = rest.trim_start_matches(is_js_space);
    if comment.len() == rest.len() {
        // No whitespace before this char: only an empty rest passes.
        return rest.is_empty().then_some(indicator);
    }
    if !comment.starts_with('#') || comment.contains(is_line_terminator) {
        return None;
    }
    Some(indicator)
}

/// Index of the first `\s#` — a plain scalar ends at an inline comment.
fn inline_comment_start(scalar: &str) -> Option<usize> {
    let mut chars = scalar.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if is_js_space(c)
            && let Some(&(_, '#')) = chars.peek()
        {
            return Some(index);
        }
    }
    None
}

/// An indented continuation line of a scalar (Orca `/^\s+[^\s#]/`).
fn is_scalar_continuation(line: &str) -> bool {
    let trimmed = line.trim_start_matches(is_js_space);
    trimmed.len() < line.len() && trimmed.chars().next().is_some_and(|c| c != '#')
}

/// Orca's `parseYamlFrontmatter`: every top-level key of a front matter
/// block. Later keys override earlier ones, as a JavaScript record does.
pub fn parse_yaml_frontmatter(raw: &str) -> BTreeMap<String, FrontmatterValue> {
    let normalized = raw.replace("\r\n", "\n");
    let normalized = normalized.strip_suffix('\r').unwrap_or(&normalized);
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut data: BTreeMap<String, FrontmatterValue> = BTreeMap::new();
    let mut index = 0;
    while index < lines.len() {
        let Some((key, first_value)) = split_key_line(lines[index]) else {
            index += 1;
            continue;
        };
        let mut value = js_trim(first_value).to_string();
        if value.is_empty() || value.starts_with('#') {
            let mut items = Vec::new();
            index += 1;
            // YAML allows blank and comment lines between a key and its next-line value.
            while index < lines.len() && is_blank_or_comment(lines[index]) {
                index += 1;
            }
            while index < lines.len() {
                let Some(item) = sequence_item(lines[index]) else {
                    break;
                };
                items.push(strip_quote_pair(item).to_string());
                index += 1;
            }
            if !items.is_empty() {
                data.insert(key.to_string(), FrontmatterValue::List(items));
                continue;
            }
            let nested = index >= lines.len()
                || !lines[index].starts_with(is_js_space)
                || is_nested_mapping_key(js_trim(lines[index]));
            if nested {
                data.insert(key.to_string(), FrontmatterValue::Scalar(String::new()));
                continue;
            }
            value = js_trim(lines[index]).to_string();
        }

        if let Some(indicator) = block_scalar_header(&value) {
            let mut block: Vec<&str> = Vec::new();
            // YAML takes the body indent from the indicator, else from the first non-blank line.
            // The body ends at a column-0 line or a less-indented comment; other less-indented
            // lines are invalid YAML and stay in the body so a mistyped indent never empties the
            // description.
            let mut body_indent = indicator;
            index += 1;
            while index < lines.len() {
                let line = lines[index];
                let trimmed = line.trim_start_matches(is_js_space);
                // `search(/\S/)`: the column of the first non-blank character, or
                // nothing for a blank line.
                let indent = (!trimmed.is_empty()).then_some(line.len() - trimmed.len());
                if let Some(indent) = indent {
                    if body_indent == 0 {
                        body_indent = indent;
                    }
                    if indent == 0 || (indent < body_indent && trimmed.starts_with('#')) {
                        break;
                    }
                }
                block.push(line);
                index += 1;
            }
            let joined = block.join(" ");
            let collapsed = collapse_whitespace(&joined);
            data.insert(key.to_string(), FrontmatterValue::Scalar(collapsed));
            continue;
        }

        // YAML folds a scalar's more-indented continuation lines into one value; a plain scalar
        // ends at an inline ' #' comment. A double-quoted value keeps its line breaks so the
        // YAML escape rules can tell a plain break from an escaped one.
        let is_plain_scalar = !value.starts_with(['"', '\'']);
        let quoted = value.starts_with('"');
        let mut folded: Vec<String> = Vec::new();
        let mut segment = Some(value);
        loop {
            let Some(current) = segment.take() else {
                break;
            };
            let comment_at = if is_plain_scalar {
                inline_comment_start(&current)
            } else {
                None
            };
            match comment_at {
                Some(at) => folded.push(current[..at].to_string()),
                None => folded.push(current),
            }
            index += 1;
            segment = if comment_at.is_none()
                && index < lines.len()
                && is_scalar_continuation(lines[index])
            {
                Some(js_trim(lines[index]).to_string())
            } else {
                None
            };
        }
        let joined = folded.join(if quoted { "\n" } else { " " });
        data.insert(
            key.to_string(),
            FrontmatterValue::Scalar(strip_quote_pair(&joined)),
        );
    }
    data
}

fn collapse_whitespace(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_space = false;
    for c in value.chars() {
        if is_js_space(c) {
            in_space = true;
        } else {
            if in_space && !out.is_empty() {
                out.push(' ');
            }
            in_space = false;
            out.push(c);
        }
    }
    out
}

/// Orca's `stripQuotePair`: a quoted scalar loses its quotes and escapes; a
/// multi-line value becomes one line.
fn strip_quote_pair(value: &str) -> String {
    let trimmed = js_trim(value);
    if let Some(inner) = double_quoted_scalar(trimmed) {
        return decode_double_quoted(inner)
            .unwrap_or_else(|| unescape_malformed_double_quoted(inner));
    }
    if let Some(inner) = single_quoted_scalar(trimmed) {
        return unescape_single_quoted(inner);
    }
    // A lone quote is both the first and the last character, as with JavaScript's
    // `startsWith`/`endsWith`: `slice(1, -1)` of `"` is empty.
    match (trimmed.chars().next(), trimmed.chars().last()) {
        // Malformed quoting (e.g. 'Don't do this') keeps the lenient outer-quote strip.
        (Some('"'), Some('"')) => return unescape_malformed_double_quoted(inner_text(trimmed)),
        (Some('\''), Some('\'')) => return unescape_single_quoted(inner_text(trimmed)),
        _ => {}
    }
    trimmed.replace('\n', " ")
}

/// `value.slice(1, -1)`: the text between a value's first and last character.
fn inner_text(value: &str) -> &str {
    if value.len() <= 1 {
        ""
    } else {
        &value[1..value.len() - 1]
    }
}

/// Orca `DOUBLE_QUOTED_SCALAR`: `"…"` whose content has no bare quote and no
/// bare backslash (anything else, line breaks included), optionally followed
/// by a comment. Answers the content.
fn double_quoted_scalar(trimmed: &str) -> Option<&str> {
    let inner_start = trimmed.starts_with('"').then_some(1)?;
    let bytes = trimmed.as_bytes();
    let mut at = inner_start;
    while at < bytes.len() {
        match bytes[at] {
            // `\\[\s\S]`: a backslash and the character after it.
            b'\\' => at += 2,
            b'"' => break,
            _ => at += 1,
        }
    }
    if at >= bytes.len() || bytes[at] != b'"' {
        return None;
    }
    let after = &trimmed[at + 1..];
    if after.is_empty() {
        return Some(&trimmed[inner_start..at]);
    }
    // `(?:\s+#[\s\S]*)?`: whitespace, then a comment.
    let comment = after.trim_start_matches(is_js_space);
    (comment.len() < after.len() && comment.starts_with('#')).then(|| &trimmed[inner_start..at])
}

/// Orca `SINGLE_QUOTED_SCALAR`: `'…'` where a literal apostrophe is doubled.
fn single_quoted_scalar(trimmed: &str) -> Option<&str> {
    let inner_start = trimmed.starts_with('\'').then_some(1)?;
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let mut at = inner_start;
    while at < chars.len() {
        if chars[at].1 == '\'' {
            // `''` is an escaped apostrophe.
            if chars.get(at + 1).is_some_and(|(_, c)| *c == '\'') {
                at += 2;
                continue;
            }
            break;
        }
        at += 1;
    }
    let (close, _) = *chars.get(at)?;
    let after = &trimmed[close + 1..];
    if !after.is_empty() {
        let comment = after.trim_start_matches(is_js_space);
        if comment.len() == after.len() || !comment.starts_with('#') {
            return None;
        }
    }
    Some(&trimmed[inner_start..close])
}

/// The lenient read of a double-quoted value: line breaks become spaces and
/// only `\"` and `\\` are escapes (Orca `unescapeMalformedDoubleQuoted`).
fn unescape_malformed_double_quoted(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => out.push(' '),
            '\\' => match chars.peek() {
                Some(next @ ('"' | '\\')) => {
                    out.push(*next);
                    chars.next();
                }
                _ => out.push('\\'),
            },
            other => out.push(other),
        }
    }
    out
}

/// `''` inside single quotes is an apostrophe (Orca `unescapeSingleQuoted`).
fn unescape_single_quoted(inner: &str) -> String {
    inner.replace("''", "'")
}

/// YAML 1.2 double-quoted escapes, as the `yaml` package's `resolveAsScalar`
/// reads them (Orca `decodeDoubleQuoted`): `\x`, `\u` and `\U` for non-ASCII
/// text, `\"` and `\\`, and an escaped line break that folds to nothing.
/// `None` at the first escape YAML rejects, so the caller takes the lenient
/// read and keeps unknown, out-of-range and cut-off escapes verbatim.
fn decode_double_quoted(inner: &str) -> Option<String> {
    let chars: Vec<char> = inner.chars().collect();
    let mut out = String::with_capacity(inner.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        if c != '\\' {
            // A plain line break folds to a space.
            out.push(if c == '\n' { ' ' } else { c });
            continue;
        }
        let next = *chars.get(at)?;
        at += 1;
        match next {
            '0' => out.push('\0'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            't' | '\t' => out.push('\t'),
            'n' => out.push('\n'),
            'v' => out.push('\u{b}'),
            'f' => out.push('\u{c}'),
            'r' => out.push('\r'),
            'e' => out.push('\u{1b}'),
            ' ' => out.push(' '),
            '"' => out.push('"'),
            '/' => out.push('/'),
            '\\' => out.push('\\'),
            'N' => out.push('\u{85}'),
            '_' => out.push('\u{a0}'),
            'L' => out.push('\u{2028}'),
            'P' => out.push('\u{2029}'),
            // An escaped line break folds to nothing; the next line's indentation goes with it.
            '\n' => {
                while matches!(chars.get(at), Some(' ' | '\t')) {
                    at += 1;
                }
            }
            'x' | 'u' | 'U' => {
                let width = match next {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let digits: String = chars.get(at..at + width)?.iter().collect();
                at += width;
                let value = u32::from_str_radix(&digits, 16).ok()?;
                // Beyond the Unicode range or inside the surrogate block.
                if value > 0x10_ffff || (0xd800..=0xdfff).contains(&value) {
                    return None;
                }
                out.push(char::from_u32(value)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Where the front matter block of a `SKILL.md` starts and ends (Orca's
/// `/^---\s*\n([\s\S]*?)\n---\s*(?:\n|$)/`): the range of its text, and where
/// the body begins.
///
/// The opener's `\s*\n` takes the last line break of the whitespace after
/// `---`, backing up to an earlier one when the rest then fails to match, as
/// the regex engine does; the lazy body takes the first closing fence.
fn frontmatter_bounds(text: &str) -> Option<(usize, usize, usize)> {
    let rest = text.strip_prefix("---")?;
    let whitespace_end = rest
        .char_indices()
        .find(|(_, c)| !is_js_space(*c))
        .map_or(rest.len(), |(index, _)| index);
    let opening = &rest[..whitespace_end];
    let mut break_at = opening.rfind('\n')?;
    loop {
        let content_start = 3 + break_at + 1;
        if let Some((end, body_start)) = closing_fence(text, content_start) {
            return Some((content_start, end, body_start));
        }
        match opening[..break_at].rfind('\n') {
            Some(earlier) => break_at = earlier,
            None => return None,
        }
    }
}

/// The first `\n---\s*(?:\n|$)` at or after `from`: where the front matter
/// text ends (at its line break) and where the body starts.
fn closing_fence(text: &str, from: usize) -> Option<(usize, usize)> {
    let mut from = from;
    loop {
        let found = text[from..].find("\n---")? + from;
        let after = found + 4;
        let run_end = text[after..]
            .char_indices()
            .find(|(_, c)| !is_js_space(*c))
            .map_or(text.len(), |(index, _)| after + index);
        // The closing fence ends the file, or its trailing whitespace holds
        // one more line break; the body follows the last one.
        if run_end == text.len() {
            return Some((found, text.len()));
        }
        if let Some(break_at) = text[after..run_end].rfind('\n') {
            return Some((found, after + break_at + 1));
        }
        from = found + 1;
    }
}

/// The front matter a `SKILL.md` declares: `name` and `description` when each
/// is a non-blank scalar, and every top-level key with its value.
pub fn parse_skill_frontmatter(markdown: &str) -> Frontmatter {
    let normalized = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let Some((start, end, _)) = frontmatter_bounds(normalized) else {
        return Frontmatter::default();
    };
    let metadata = parse_yaml_frontmatter(&normalized[start..end]);
    let declared = |key: &str| match metadata.get(key) {
        Some(FrontmatterValue::Scalar(value)) if !value.trim().is_empty() => {
            Some(value.trim().to_string())
        }
        _ => None,
    };
    Frontmatter {
        name: declared("name"),
        description: declared("description"),
        metadata,
        has_frontmatter: true,
    }
}

/// Orca's `summarizeSkillMarkdown`: what the front matter declares, else the
/// first heading and the first paragraph of the body outside fenced code. A
/// skill without either reads `None` for it, never arbitrary text.
pub fn summarize_skill_markdown(markdown: &str) -> SkillSummary {
    let normalized = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let (frontmatter, body) = match frontmatter_bounds(normalized) {
        Some((start, end, body_start)) => (
            parse_yaml_frontmatter(&normalized[start..end]),
            &normalized[body_start..],
        ),
        None => (BTreeMap::new(), normalized),
    };
    let declared = |key: &str| match frontmatter.get(key) {
        Some(FrontmatterValue::Scalar(value)) if !value.trim().is_empty() => {
            Some(value.trim().to_string())
        }
        _ => None,
    };
    let declared_name = declared("name");
    let declared_description = declared("description");
    let fallback = read_body_fallbacks(
        body,
        declared_name.is_none(),
        declared_description.is_none(),
    );
    SkillSummary {
        name: declared_name.or(fallback.heading),
        description: declared_description.or(fallback.paragraph),
    }
}

/// The name and description a `SKILL.md` declares in front matter; `None`
/// when either is missing, so arbitrary text never stands in for them (Orca
/// `declaredSkillMetadata`).
pub fn declared_skill_metadata(markdown: &str) -> Option<(String, String)> {
    let normalized = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let (start, end, _) = frontmatter_bounds(normalized)?;
    let frontmatter = parse_yaml_frontmatter(&normalized[start..end]);
    let declared = |key: &str| match frontmatter.get(key) {
        Some(FrontmatterValue::Scalar(value)) if !value.trim().is_empty() => Some(value.trim()),
        _ => None,
    };
    Some((
        declared("name")?.to_string(),
        declared("description")?.to_string(),
    ))
}

/// Reads `SKILL.md` and its summary: up to [`MAX_MARKDOWN_BYTES`], never
/// more (Orca `readSkillSummary`, minus the Orca-bundled-skill name lookup).
/// Answers `None` when the file cannot be read. The number is the file's
/// modification time in milliseconds since the epoch.
pub fn read_skill_summary(path: &Path) -> Option<(SkillSummary, Option<u64>)> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let updated_at = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_millis().min(u128::from(u64::MAX)) as u64);
    let mut content = Vec::new();
    let mut reader = file.take(MAX_MARKDOWN_BYTES);
    reader.read_to_end(&mut content).ok()?;
    let text = String::from_utf8_lossy(&content);
    Some((summarize_skill_markdown(&text), updated_at))
}

struct BodyFallbacks {
    heading: Option<String>,
    paragraph: Option<String>,
}

/// Orca `createMarkdownFenceTracker`: which lines open and close fenced code
/// blocks. A fence is up to three spaces in, and three or more backticks or
/// tildes; a backtick fence's info string holds no backtick. A fence line the
/// tracker ignores (list-nested, four or more spaces in) is not tracked.
struct FenceTracker {
    open: Option<(char, usize)>,
}

impl FenceTracker {
    fn new() -> Self {
        Self { open: None }
    }

    fn is_inside(&self) -> bool {
        self.open.is_some()
    }

    /// Consume one line; `true` when the line is a fence line (opening or
    /// closing) and so part of a code block.
    fn consume(&mut self, line: &str) -> bool {
        let mut indent = 0;
        let mut rest = line;
        for c in line.chars() {
            match c {
                ' ' => indent += 1,
                '\t' => indent += 4,
                _ => break,
            }
            rest = &rest[c.len_utf8()..];
        }
        let first = rest.chars().next();
        if let Some((fence, length)) = self.open {
            if indent <= 3
                && first == Some(fence)
                && rest.chars().take_while(|c| *c == fence).count() >= length
                && rest
                    .trim_start_matches(fence)
                    .trim_matches(is_js_space)
                    .is_empty()
            {
                self.open = None;
                return true;
            }
            return false;
        }
        if indent >= 4 {
            return false;
        }
        let Some(fence @ ('`' | '~')) = first else {
            return false;
        };
        let length = rest.chars().take_while(|c| *c == fence).count();
        if length < 3 {
            return false;
        }
        let info = &rest[fence.len_utf8() * length..];
        if fence == '`' && info.contains('`') {
            return false;
        }
        self.open = Some((fence, length));
        true
    }
}

/// The index just past the line terminator ending at `from` (`\n`, `\r\n`, or
/// a lone `\r`), or the end of the text.
fn skip_line_break(body: &str, line_end: usize) -> usize {
    let bytes = body.as_bytes();
    match bytes.get(line_end) {
        Some(b'\r') if bytes.get(line_end + 1) == Some(&b'\n') => line_end + 2,
        Some(b'\r') | Some(b'\n') => line_end + 1,
        _ => line_end,
    }
}

fn line_end(body: &str, line_start: usize) -> usize {
    body[line_start..]
        .find(['\n', '\r'])
        .map_or(body.len(), |at| line_start + at)
}

/// Orca `readBodyFallbacks`: the first heading and the first paragraph
/// outside fenced code, read in one pass that stops once each requested one
/// is found. A heading is `# text`; the paragraph runs to the next blank
/// line, heading, fence line, or just past 240 characters.
fn read_body_fallbacks(body: &str, wants_heading: bool, wants_paragraph: bool) -> BodyFallbacks {
    let mut fence = FenceTracker::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut heading = None;
    let mut paragraph_done = !wants_paragraph;
    let mut line_start = 0;
    while !paragraph_done || (wants_heading && heading.is_none()) {
        let end = line_end(body, line_start);
        let line = &body[line_start..end];
        let fenced = fence.consume(line) || fence.is_inside();
        if wants_heading && heading.is_none() && !fenced && line.starts_with('#') {
            let after_hash = &line[1..];
            let skipped = after_hash.trim_start_matches(is_js_space);
            // `^#\s+(.+)$`: whitespace after the hash, then text.
            heading = (skipped.len() < after_hash.len() && !skipped.is_empty())
                .then(|| skipped.trim().to_string())
                .filter(|text| !text.is_empty());
        }
        if !paragraph_done {
            let trimmed = if fenced { "" } else { js_trim(line) };
            if trimmed.is_empty()
                || trimmed.starts_with('#')
                || trimmed.starts_with("```")
                || trimmed.starts_with("~~~")
            {
                // Fence lines the tracker ignores (list-nested, 4+ spaces) still end the paragraph.
                paragraph_done = !paragraph.is_empty();
            } else {
                paragraph.push(trimmed);
                let length: usize = paragraph
                    .iter()
                    .map(|part| part.encode_utf16().count() + 1)
                    .sum::<usize>()
                    .saturating_sub(1);
                paragraph_done = length > 240;
            }
        }
        if end >= body.len() {
            break;
        }
        line_start = skip_line_break(body, end);
    }
    BodyFallbacks {
        heading,
        paragraph: (!paragraph.is_empty()).then(|| paragraph.join(" ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(markdown: &str) -> (Option<String>, Option<String>) {
        let summary = summarize_skill_markdown(markdown);
        (summary.name, summary.description)
    }

    fn skill_description(quoted: &str) -> Option<String> {
        summarize_skill_markdown(&format!(
            "---\nname: quote-build\ndescription: {quoted}\n---\n"
        ))
        .description
    }

    #[test]
    fn quoted_scalars_follow_yaml_escapes_or_stay_verbatim() {
        assert_eq!(
            skill_description(r#""Say \"build the quote,\" or pass C:\\jobs.""#).as_deref(),
            Some("Say \"build the quote,\" or pass C:\\jobs.")
        );
        assert_eq!(
            skill_description(r#""R\xE9sum\xE9 helper \u2014 tabs\there \U0001F600""#).as_deref(),
            Some("Résumé helper — tabs\there 😀")
        );
        assert_eq!(
            skill_description(r#""Match \d+ in C:\q \xZZ \U00110000 tail \x4""#).as_deref(),
            Some("Match \\d+ in C:\\q \\xZZ \\U00110000 tail \\x4")
        );
        // PyYAML's escaped line breaks join with nothing; plain ones fold to a space.
        assert_eq!(
            skill_description("\"R\\xE9\\\n  sum\\xE9 builder, then\\\n  \\ exports\"").as_deref(),
            Some("Résumé builder, then exports")
        );
        assert_eq!(
            skill_description("'Routes to that format''s skill.'").as_deref(),
            Some("Routes to that format's skill.")
        );
    }

    #[test]
    fn wrapped_scalars_fold_and_still_read_the_next_key() {
        for description in [
            "Show a chart inline\n  as an HTML page. Use when\n  a visual helps.",
            "\"Show a chart inline\n  as an HTML page. Use when\n  a visual helps.\"",
        ] {
            assert_eq!(
                summary(
                    &[
                        "---",
                        &format!("description: {description}"),
                        "name: wrapped",
                        "---"
                    ]
                    .join("\n")
                ),
                (
                    Some("wrapped".into()),
                    Some("Show a chart inline as an HTML page. Use when a visual helps.".into())
                )
            );
        }
    }

    #[test]
    fn plain_scalars_end_at_inline_comments_but_quotes_keep_hashes() {
        assert_eq!(
            summary(
                &[
                    "---",
                    "description: Show a chart inline",
                    "  as an HTML page. # internal note",
                    "name: wrapped",
                    "---"
                ]
                .join("\n")
            ),
            (
                Some("wrapped".into()),
                Some("Show a chart inline as an HTML page.".into())
            )
        );
        assert_eq!(
            skill_description("\"Show a chart inline\n  for issue #12 # not a comment\"")
                .as_deref(),
            Some("Show a chart inline for issue #12 # not a comment")
        );
    }

    #[test]
    fn frontmatter_line_grammar() {
        let cases: Vec<(&[&str], Option<(&str, &str)>)> = vec![
            (
                &[
                    "name: deploy-helper # internal CI name",
                    "description: C# and F# helper # trailing note",
                ],
                Some(("deploy-helper", "C# and F# helper")),
            ),
            (
                &[
                    "name: \"deploy-helper\" # quoted note",
                    "description: 'Routes to that format''s skill.' # v2",
                ],
                Some(("deploy-helper", "Routes to that format's skill.")),
            ),
            (
                &["name: lenient-quotes", "description: 'Don't do this'"],
                Some(("lenient-quotes", "Don't do this")),
            ),
            (
                &[
                    "name: block-skill",
                    "description: >- # folded block",
                    "  Runs checks.",
                ],
                Some(("block-skill", "Runs checks.")),
            ),
            (
                &[
                    "name: checks",
                    "description:",
                    "  >- # note",
                    "   Runs checks.",
                    "   Twice.",
                ],
                Some(("checks", "Runs checks. Twice.")),
            ),
            (
                &["name: checks", "description:", "  >-", "   Runs checks."],
                Some(("checks", "Runs checks.")),
            ),
            (
                &[
                    "name: checks",
                    "description:",
                    "  | # note",
                    "   Runs checks.",
                ],
                Some(("checks", "Runs checks.")),
            ),
            (
                &["name: checks", "description:", "  |", "   Runs checks."],
                Some(("checks", "Runs checks.")),
            ),
            (
                &[
                    "description:",
                    "  >- # note",
                    "   Runs checks.",
                    "name: checks",
                ],
                Some(("checks", "Runs checks.")),
            ),
            (
                &["name: checks", "description:", "  >-", " Runs checks."],
                Some(("checks", "Runs checks.")),
            ),
            (
                &[
                    "description: | # note",
                    "",
                    " Runs checks.",
                    " Twice.",
                    "name: checks",
                ],
                Some(("checks", "Runs checks. Twice.")),
            ),
            (
                &[
                    "name: checks",
                    "description: >2-",
                    "   Runs checks.",
                    "  Twice.",
                ],
                Some(("checks", "Runs checks. Twice.")),
            ),
            (
                &[
                    "description: >-",
                    "   Runs checks.",
                    "  # note",
                    "name: checks",
                ],
                Some(("checks", "Runs checks.")),
            ),
            (
                &["name: checks", "description: >4-", "  Runs checks."],
                Some(("checks", "Runs checks.")),
            ),
            (
                &[
                    "name: checks",
                    "description: |",
                    "    Runs checks.",
                    "  Twice.",
                ],
                Some(("checks", "Runs checks. Twice.")),
            ),
            (
                &[
                    "name: next-line-scalar",
                    "description: # maintainer note",
                    "  Runs checks.",
                ],
                Some(("next-line-scalar", "Runs checks.")),
            ),
            (
                &[
                    "name: comment-before-scalar",
                    "description: # maintainer note",
                    "  # additional note",
                    "  Runs checks.",
                ],
                Some(("comment-before-scalar", "Runs checks.")),
            ),
            (
                &[
                    "name: url-scalar",
                    "description: # maintainer note",
                    "  https://example.com/docs",
                ],
                Some(("url-scalar", "https://example.com/docs")),
            ),
            (
                &[
                    "name: list-value",
                    "description: # maintainer note",
                    "  - item",
                ],
                None,
            ),
            (
                &["name: list-after-blank", "description:", "", "  - item"],
                None,
            ),
            (
                &[
                    "name: list-after-comments",
                    "description: # c",
                    "  # more",
                    "  - item",
                ],
                None,
            ),
            (
                &[
                    "name: cli-flags",
                    "description:",
                    "  --strict mode validates",
                    "  schemas.",
                ],
                Some(("cli-flags", "--strict mode validates schemas.")),
            ),
            (
                &["name: bare-dash", "description:", "  -", "    item"],
                None,
            ),
            (&["name: comment-only", "description: # TODO"], None),
        ];
        for (lines, expected) in cases {
            let markdown = ["---", lines.join("\n").as_str(), "---"].join("\n");
            assert_eq!(
                declared_skill_metadata(&markdown),
                expected.map(|(name, description)| (name.to_string(), description.to_string())),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn body_fallbacks_skip_code_fences() {
        assert_eq!(
            summary(
                "```bash\n# Run staging deploy\npnpm deploy:staging\n```\n\n# Deploy Helper\n\nDeploys the current branch to staging after running smoke tests."
            ),
            (
                Some("Deploy Helper".into()),
                Some("Deploys the current branch to staging after running smoke tests.".into())
            )
        );
        assert_eq!(
            summary(
                "# Lint Check\n\n~~~sh\npnpm lint\n~~~\n\nRuns the repository linter and reports formatting issues."
            ),
            (
                Some("Lint Check".into()),
                Some("Runs the repository linter and reports formatting issues.".into())
            )
        );
        assert_eq!(summary("```bash\n# Not a heading\npnpm test"), (None, None));
        assert_eq!(
            summary("# Release Notes\n\n```bash\nNot a description."),
            (Some("Release Notes".into()), None)
        );
        assert_eq!(
            summary("1. Run:\n    ```bash\n    pnpm x\n    ```\n\nMore.")
                .1
                .as_deref(),
            Some("1. Run:")
        );
        assert_eq!(
            summary("# Title\rBody"),
            (Some("Title".into()), Some("Body".into()))
        );
        // A paragraph stops just past 240 characters; later lines are not read.
        let lines: Vec<String> = (0..8)
            .map(|i| format!("line{i:02} {}", "x".repeat(42)))
            .collect();
        let description = summary(&lines.join("\n")).1.unwrap();
        assert_eq!(description, lines[..5].join(" "));
        assert!(!description.contains("line05"));
    }

    #[test]
    fn frontmatter_block_and_public_shapes() {
        let markdown = "---\nname: demo\ndescription: Shows a chart\nmetadata:\n  author: x\ncompatibility: require tools\nallowed-tools:\n  - Bash\n  - Read\ntags: [a, b]\n---\n# Ignored heading\n";
        let frontmatter = parse_skill_frontmatter(markdown);
        assert!(frontmatter.has_frontmatter);
        assert_eq!(frontmatter.name.as_deref(), Some("demo"));
        assert_eq!(frontmatter.description.as_deref(), Some("Shows a chart"));
        assert_eq!(
            frontmatter.metadata,
            BTreeMap::from([
                ("name".to_string(), FrontmatterValue::Scalar("demo".into())),
                (
                    "description".to_string(),
                    FrontmatterValue::Scalar("Shows a chart".into())
                ),
                // A nested mapping reads as an empty scalar: its keys are indented.
                (
                    "metadata".to_string(),
                    FrontmatterValue::Scalar(String::new())
                ),
                (
                    "compatibility".to_string(),
                    FrontmatterValue::Scalar("require tools".into())
                ),
                (
                    "allowed-tools".to_string(),
                    FrontmatterValue::List(vec!["Bash".into(), "Read".into()])
                ),
                (
                    "tags".to_string(),
                    FrontmatterValue::Scalar("[a, b]".into())
                ),
            ])
        );
        // No front matter: nothing declared, and the body's heading names it.
        let bare = parse_skill_frontmatter("# Demo\n\nDoes things.");
        assert!(!bare.has_frontmatter);
        assert_eq!(bare.name, None);
        assert_eq!(
            summary("# Demo\n\nDoes things."),
            (Some("Demo".into()), Some("Does things.".into()))
        );
        // A leading byte-order mark is skipped; CRLF front matter reads the same.
        assert_eq!(
            summary("\u{feff}---\r\nname: crlf\r\ndescription: CRLF text\r\n---\r\nbody"),
            (Some("crlf".into()), Some("CRLF text".into()))
        );
        // `---` must open the file on its own line and close at a line start.
        assert!(!parse_skill_frontmatter("text\n---\nname: x\n---\n").has_frontmatter);
        assert!(!parse_skill_frontmatter("--- name: x\n---\n").has_frontmatter);
        assert!(!parse_skill_frontmatter("---\n---\nname: x").has_frontmatter);
        assert!(parse_skill_frontmatter("---\n\n---\nname: x").has_frontmatter);
        assert!(!parse_skill_frontmatter("---\nname: x").has_frontmatter);
        // The closing fence ends the file or sits on a line of its own.
        assert!(!parse_skill_frontmatter("---\nname: x\n--- trailing\n").has_frontmatter);
        assert_eq!(
            parse_skill_frontmatter("---\nname: x\n---   \nbody")
                .name
                .as_deref(),
            Some("x")
        );
        assert!(!parse_skill_frontmatter("---\nname: x\n----").has_frontmatter);
        // A list value is not a scalar name or description.
        assert_eq!(
            declared_skill_metadata("---\nname:\n  - a\ndescription: d\n---\n"),
            None
        );
    }

    #[test]
    fn reads_a_skill_file_with_its_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("SKILL.md");
        std::fs::write(
            &path,
            "---\nname: on-disk\ndescription: Read from disk\n---\n",
        )
        .unwrap();
        let (parsed, updated_at) = read_skill_summary(&path).unwrap();
        assert_eq!(parsed.name.as_deref(), Some("on-disk"));
        assert_eq!(parsed.description.as_deref(), Some("Read from disk"));
        assert!(updated_at.is_some_and(|at| at > 1_600_000_000_000));
        assert!(read_skill_summary(&dir.path().join("missing/SKILL.md")).is_none());
        // A file larger than the cap is read only up to the cap, as Orca reads it: a cut
        // inside the front matter loses it, and the body fallback answers instead.
        let big = dir.path().join("big").join("SKILL.md");
        std::fs::create_dir_all(big.parent().unwrap()).unwrap();
        let filler = "x".repeat(MAX_MARKDOWN_BYTES as usize + 10);
        std::fs::write(
            &big,
            format!("---\nname: big\ndescription: {filler}\n---\n"),
        )
        .unwrap();
        let (parsed, _) = read_skill_summary(&big).unwrap();
        assert_eq!(parsed.name, None);
        assert!(
            parsed
                .description
                .unwrap()
                .starts_with("--- name: big description: x")
        );
    }
}
