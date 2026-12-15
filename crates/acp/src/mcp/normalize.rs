//! Schema normalization for Antigravity (Orca `mcp-antigravity-schema` and
//! `re2-pattern-syntax`).
//!
//! agy rejects a tool whose `inputSchema` has an `array` without `items`
//! (Gemini answers "items: missing field") and a toolbox holding a `pattern`
//! Go's RE2 cannot compile (lookarounds, backreferences). A relayed server
//! normalizes its `tools/list` answers, so a server written for other MCP
//! clients works there too.

use std::collections::HashSet;
use std::sync::OnceLock;

use serde_json::{Map, Value};

const MAX_SCHEMA_DEPTH: usize = 64;
const MAX_PATTERN_LENGTH: usize = 1 << 16;
/// What an array with no usable item schema gets.
const FALLBACK_ITEMS_TYPE: &str = "string";
const PRIMITIVE_ITEM_TYPES: &[&str] = &["string", "number", "integer", "boolean"];
const MAP_OF_SCHEMAS_KEYS: &[&str] = &[
    "properties",
    "patternProperties",
    "$defs",
    "definitions",
    "dependentSchemas",
];
const SINGLE_SCHEMA_KEYS: &[&str] = &[
    "additionalItems",
    "additionalProperties",
    "unevaluatedItems",
    "unevaluatedProperties",
    "contains",
    "propertyNames",
    "not",
    "if",
    "then",
    "else",
];
const ARRAY_OF_SCHEMAS_KEYS: &[&str] = &["anyOf", "oneOf", "allOf", "prefixItems"];
const CONSTRAINT_SCHEMA_KEYS: &[&str] = &[
    "type",
    "$ref",
    "$dynamicRef",
    "$recursiveRef",
    "anyOf",
    "oneOf",
    "allOf",
    "enum",
    "const",
    "properties",
    "patternProperties",
    "additionalProperties",
    "unevaluatedProperties",
    "propertyNames",
    "required",
    "minProperties",
    "maxProperties",
    "dependentRequired",
    "dependentSchemas",
    "dependencies",
    "items",
    "prefixItems",
    "additionalItems",
    "unevaluatedItems",
    "contains",
    "minItems",
    "maxItems",
    "uniqueItems",
    "minContains",
    "maxContains",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "format",
    "not",
    "if",
    "then",
    "else",
];

/// ══════════════════════════════════════════════════════════════════════
/// Go `regexp/syntax` acceptance (Orca `re2-pattern-syntax.ts`)
/// ══════════════════════════════════════════════════════════════════════

const MAX_REPEAT: i64 = 1000;
const PERL_CLASS_ESCAPES: &str = "dDsSwW";
const TOP_LEVEL_ESCAPES: &str = "AbBzdDsSwW";
const C_ESCAPES: &str = "afnrtv";
const GROUP_FLAGS: &str = "imsU";

fn unicode_class_names() -> &'static HashSet<String> {
    static NAMES: OnceLock<HashSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        r#"Any Assigned ASCII C Cc Cf Cn Co Cs L LC Ll Lm Lo Lt Lu M Mc Me Mn N Nd Nl No P Pc Pd Pe Pf Pi
          Po Ps S Sc Sk Sm So Z Zl Zp Zs Cased_Letter Close_Punctuation Combining_Mark
          Connector_Punctuation Control Currency_Symbol Dash_Punctuation Decimal_Number Enclosing_Mark
          Final_Punctuation Format Initial_Punctuation Letter Letter_Number Line_Separator
          Lowercase_Letter Mark Math_Symbol Modifier_Letter Modifier_Symbol Nonspacing_Mark Number
          Open_Punctuation Other Other_Letter Other_Number Other_Punctuation Other_Symbol
          Paragraph_Separator Private_Use Punctuation Separator Space_Separator Spacing_Mark Surrogate
          Symbol Titlecase_Letter Unassigned Uppercase_Letter cntrl digit punct Adlam Ahom
          Anatolian_Hieroglyphs Arabic Armenian Avestan Balinese Bamum Bassa_Vah Batak Bengali Beria_Erfe
          Bhaiksuki Bopomofo Brahmi Braille Buginese Buhid Canadian_Aboriginal Carian Caucasian_Albanian
          Chakma Cham Cherokee Chorasmian Common Coptic Cuneiform Cypriot Cypro_Minoan Cyrillic Deseret
          Devanagari Dives_Akuru Dogra Duployan Egyptian_Hieroglyphs Elbasan Elymaic Ethiopic Garay
          Georgian Glagolitic Gothic Grantha Greek Gujarati Gunjala_Gondi Gurmukhi Gurung_Khema Han Hangul
          Hanifi_Rohingya Hanunoo Hatran Hebrew Hiragana Imperial_Aramaic Inherited Inscriptional_Pahlavi
          Inscriptional_Parthian Javanese Kaithi Kannada Katakana Kawi Kayah_Li Kharoshthi
          Khitan_Small_Script Khmer Khojki Khudawadi Kirat_Rai Lao Latin Lepcha Limbu Linear_A Linear_B
          Lisu Lycian Lydian Mahajani Makasar Malayalam Mandaic Manichaean Marchen Masaram_Gondi
          Medefaidrin Meetei_Mayek Mende_Kikakui Meroitic_Cursive Meroitic_Hieroglyphs Miao Modi Mongolian
          Mro Multani Myanmar Nabataean Nag_Mundari Nandinagari New_Tai_Lue Newa Nko Nushu
          Nyiakeng_Puachue_Hmong Ogham Ol_Chiki Ol_Onal Old_Hungarian Old_Italic Old_North_Arabian
          Old_Permic Old_Persian Old_Sogdian Old_South_Arabian Old_Turkic Old_Uyghur Oriya Osage Osmanya
          Pahawh_Hmong Palmyrene Pau_Cin_Hau Phags-Pa Phoenician Psalter_Pahlavi Rejang Runic Samaritan
          Saurashtra Sharada Shavian Siddham Sidetic SignWriting Sinhala Sogdian Sora_Sompeng Soyombo
          Sundanese Sunuwar Syloti_Nagri Syriac Tagalog Tagbanwa Tai_Le Tai_Tham Tai_Viet Tai_Yo Takri
          Tamil Tangsa Tangut Telugu Thaana Thai Tibetan Tifinagh Tirhuta Todhri Tolong_Siki Toto
          Tulu_Tigalari Ugaritic Vai Vithkuqi Wancho Warang_Citi Yezidi Yi Zanabazar_Square"#
            .split_whitespace()
            // Orca's list spells it `Phags-Pa`; Go's canonical name has no hyphen either way.
            .map(canonical_class_name)
            .collect()
    })
}

fn posix_class_names() -> &'static HashSet<&'static str> {
    static NAMES: OnceLock<HashSet<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        "alnum alpha ascii blank cntrl digit graph lower print punct space upper word xdigit"
            .split_whitespace()
            .collect()
    })
}

/// Go regexp/syntax's `canonicalName`: drops `_`, `-` and spaces, then
/// upper-cases only the first letter.
fn canonical_class_name(name: &str) -> String {
    let compact: String = name
        .chars()
        .filter(|ch| !matches!(ch, '-' | '_' | ' '))
        .collect();
    let mut chars = compact.chars();
    match chars.next() {
        Some(first) => {
            let mut out: String = first.to_uppercase().collect();
            out.extend(chars.flat_map(char::to_lowercase));
            out
        }
        None => String::new(),
    }
}

fn is_digit(byte: Option<u8>) -> bool {
    byte.is_some_and(|b| b.is_ascii_digit())
}

fn is_octal(byte: Option<u8>) -> bool {
    byte.is_some_and(|b| (b'0'..=b'7').contains(&b))
}

fn is_ascii_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn is_hex_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Go 1.25+ `\p{…}` lookup, matched by Go's `canonicalName`.
fn is_unicode_class_name(name: &str) -> bool {
    unicode_class_names().contains(name)
        || (name.bytes().all(|b| (b' '..=b'~').contains(&b))
            && unicode_class_names().contains(&canonical_class_name(name)))
}

/// Index after the escape whose letter is at `i` (just past `\`), or `None`
/// when Go rejects it.
fn skip_escape(s: &[u8], i: usize) -> Option<usize> {
    let c = *s.get(i)?;
    if (c < 0x80 && !is_ascii_alnum(c)) || C_ESCAPES.as_bytes().contains(&c) {
        return Some(i + 1);
    }
    if c == b'0' || (b'1'..=b'7').contains(&c) && is_octal(s.get(i + 1).copied()) {
        let mut end = i + 1;
        while end < i + 3 && is_octal(s.get(end).copied()) {
            end += 1;
        }
        return Some(end);
    }
    if c != b'x' {
        return None;
    }
    if s.get(i + 1) != Some(&b'{') {
        let hex = s.get(i + 1..i + 3).unwrap_or_default();
        return (is_hex_digits(std::str::from_utf8(hex).unwrap_or("\0")) && i + 3 <= s.len())
            .then_some(i + 3);
    }
    let close = s[i + 2..]
        .iter()
        .position(|b| *b == b'}')
        .map(|at| at + i + 2);
    let hex = match close {
        Some(close) => std::str::from_utf8(&s[i + 2..close]).unwrap_or("\0"),
        None => "",
    };
    let value = u32::from_str_radix(hex, 16).ok();
    (is_hex_digits(hex) && value.is_some_and(|value| value <= 0x10ffff)).then_some(close? + 1)
}

/// Index after `\p`/`\P` whose name starts at `i`, or `None` when Go has no
/// such class.
fn skip_unicode_class(s: &[u8], i: usize) -> Option<usize> {
    if s.get(i) != Some(&b'{') {
        let letter = std::str::from_utf8(s.get(i..i + 1).unwrap_or_default()).ok()?;
        return (i < s.len() && is_unicode_class_name(letter)).then_some(i + 1);
    }
    let close = s[i + 1..]
        .iter()
        .position(|b| *b == b'}')
        .map(|at| at + i + 1);
    let start = if s.get(i + 1) == Some(&b'^') {
        i + 2
    } else {
        i + 1
    };
    let name = match close {
        Some(close) if close >= start => std::str::from_utf8(&s[start..close]).ok()?,
        _ => "",
    };
    (close.is_some() && is_unicode_class_name(name)).then_some(close? + 1)
}

fn skip_class_char(s: &[u8], at: usize) -> Option<usize> {
    if s.get(at) == Some(&b'\\') {
        skip_escape(s, at + 1)
    } else if at < s.len() {
        Some(at + 1)
    } else {
        None
    }
}

/// Index after the class whose body starts at `i` (just past `[`), or `None`
/// when Go rejects it. `last_posix_close` (last `:]` in `s`) keeps `[:`
/// lookups linear: past it Go reads `[:` as literals.
fn skip_class(s: &[u8], i: usize, last_posix_close: Option<usize>) -> Option<usize> {
    let mut at = if s.get(i) == Some(&b'^') { i + 1 } else { i };
    let mut first = true;
    while s.get(at).is_some() && (s[at] != b']' || first) {
        first = false;
        let posix_close = if s.get(at) == Some(&b'[')
            && s.get(at + 1) == Some(&b':')
            && last_posix_close.is_some_and(|last| at + 2 <= last)
        {
            s[at + 2..]
                .windows(2)
                .position(|pair| pair == b":]")
                .map(|found| found + at + 2)
        } else {
            None
        };
        if let Some(posix_close) = posix_close {
            let start = if s.get(at + 2) == Some(&b'^') {
                at + 3
            } else {
                at + 2
            };
            let name = std::str::from_utf8(&s[start..posix_close]).unwrap_or("");
            at = posix_class_names()
                .contains(name)
                .then_some(posix_close + 2)?;
            continue;
        }
        let escaped = if s.get(at) == Some(&b'\\') {
            s.get(at + 1).copied()
        } else {
            None
        };
        if escaped == Some(b'p') || escaped == Some(b'P') {
            at = skip_unicode_class(s, at + 2)?;
        } else if escaped.is_some_and(|e| PERL_CLASS_ESCAPES.as_bytes().contains(&e)) {
            at += 2;
        } else {
            at = skip_class_char(s, at)?;
            if s.get(at) == Some(&b'-') && at + 1 < s.len() && s.get(at + 1) != Some(&b']') {
                at = skip_class_char(s, at + 1)?;
            }
        }
    }
    (at < s.len()).then_some(at + 1)
}

/// Index after a `(?` group prefix starting at `i` and whether it opens a
/// group; `None` when invalid.
fn skip_group_prefix(s: &[u8], i: usize) -> Option<(usize, bool)> {
    let name_start = match s.get(i) {
        Some(b'<') => i + 1,
        Some(b'P') if s.get(i + 1) == Some(&b'<') => i + 2,
        _ => usize::MAX,
    };
    if name_start < s.len() {
        let close = s[name_start..]
            .iter()
            .position(|b| *b == b'>')
            .map(|at| at + name_start)?;
        let name = std::str::from_utf8(&s[name_start..close]).ok()?;
        // `^\w+$`: word characters only.
        let named = !name.is_empty()
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        return named.then_some((close + 1, true));
    }
    let mut negated = false;
    let mut saw_flag = false;
    let mut at = i;
    while at < s.len() {
        let c = s[at];
        if GROUP_FLAGS.as_bytes().contains(&c) {
            saw_flag = true;
        } else if c == b'-' && !negated {
            negated = true;
            saw_flag = false;
        } else if (c == b':' || c == b')') && (!negated || saw_flag) {
            return Some((at + 1, c == b':'));
        } else {
            return None;
        }
        at += 1;
    }
    None
}

/// End of the decimal at `at` (no leading zeros, like Go's `parseInt`), or `None`.
fn skip_int(s: &[u8], at: usize) -> Option<usize> {
    if !is_digit(s.get(at).copied()) || (s[at] == b'0' && is_digit(s.get(at + 1).copied())) {
        return None;
    }
    let mut at = at;
    while is_digit(s.get(at).copied()) {
        at += 1;
    }
    Some(at)
}

/// `{min}`, `{min,}` or `{min,max}` at `i` like Go's `parseRepeat` (max −1 =
/// unbounded); `None` when `{` is literal.
fn read_repeat(s: &[u8], i: usize) -> Option<(i64, i64, usize)> {
    let min_end = skip_int(s, i + 1)?;
    if s.get(min_end).is_some_and(|b| *b != b'}' && *b != b',') {
        return None;
    }
    let min = std::str::from_utf8(&s[i + 1..min_end]).ok()?.parse().ok()?;
    if s[min_end] == b'}' {
        return Some((min, min, min_end + 1));
    }
    if s.get(min_end + 1) == Some(&b'}') {
        return Some((min, -1, min_end + 2));
    }
    let max_end = skip_int(s, min_end + 1)?;
    if s.get(max_end) != Some(&b'}') {
        return None;
    }
    let max = std::str::from_utf8(&s[min_end + 1..max_end])
        .ok()?
        .parse()
        .ok()?;
    Some((min, max, max_end + 1))
}

/// Whether Go's `regexp.Compile` (RE2 syntax) accepts `s`; false for
/// lookarounds, backreferences and the like. Inverted class ranges (ECMAScript
/// rejects them too) and program size/height limits are not checked.
pub fn is_re2_compatible_pattern(pattern: &str) -> bool {
    let s = pattern.as_bytes();
    if pattern.len() > MAX_PATTERN_LENGTH {
        return false;
    }
    // Weight = product of nested `{n,m}` bounds, which Go caps at 1000
    // (repeatIsValid). `last` is the weight of the operand a repeat would
    // apply to (0 = none), `done` the max over earlier operands.
    let mut enclosing: Vec<i64> = Vec::new();
    let last_posix_close = s.windows(2).rposition(|pair| pair == b":]");
    let mut done = 0;
    let mut last = 0;
    let mut after_repeat = false;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        let repeat = if c == b'{' { read_repeat(s, i) } else { None };
        if repeat.is_some() || c == b'*' || c == b'+' || c == b'?' {
            if last == 0 || after_repeat {
                return false;
            }
            let mut end = i + 1;
            if let Some((min, max, repeat_end)) = repeat {
                if min > MAX_REPEAT || max > MAX_REPEAT || (max >= 0 && min > max) {
                    return false;
                }
                last = if max == 0 {
                    1
                } else {
                    last * (if max < 0 { min } else { max }).max(1)
                };
                if last > MAX_REPEAT {
                    return false;
                }
                end = repeat_end;
            }
            i = if s.get(end) == Some(&b'?') {
                end + 1
            } else {
                end
            };
            after_repeat = true;
            continue;
        }
        after_repeat = false;
        if c == b'(' {
            let prefix = if s.get(i + 1) == Some(&b'?') {
                let Some(prefix) = skip_group_prefix(s, i + 2) else {
                    return false;
                };
                prefix
            } else {
                (i + 1, true)
            };
            if prefix.1 {
                enclosing.push(done.max(last));
                done = 0;
                last = 0;
            }
            i = prefix.0;
            continue;
        }
        if c == b')' {
            let Some(outer) = enclosing.pop() else {
                return false;
            };
            last = done.max(last).max(1);
            done = outer;
            i += 1;
            continue;
        }
        if c == b'|' {
            done = done.max(last);
            last = 0;
            i += 1;
            continue;
        }
        let next: Option<usize>;
        if c == b'\\' && s.get(i + 1) == Some(&b'Q') {
            let close = s[i + 2..]
                .windows(2)
                .position(|pair| pair == b"\\E")
                .map(|at| at + i + 2);
            let to = close.map_or(s.len(), |close| close + 2);
            // An empty `\Q\E` (or an unterminated `\Q`) is no operand.
            if to - i == if close.is_none() { 2 } else { 4 } {
                i = to;
                continue;
            }
            next = Some(to);
        } else if c == b'\\' {
            let e = s.get(i + 1).copied();
            next = match e {
                Some(e) if TOP_LEVEL_ESCAPES.as_bytes().contains(&e) => Some(i + 2),
                Some(b'p') | Some(b'P') => skip_unicode_class(s, i + 2),
                _ => skip_escape(s, i + 1),
            };
        } else if c == b'[' {
            next = skip_class(s, i + 1, last_posix_close);
        } else {
            next = Some(i + 1);
        }
        let Some(next) = next else {
            return false;
        };
        done = done.max(last);
        last = 1;
        i = next;
    }
    enclosing.is_empty()
}

/// ══════════════════════════════════════════════════════════════════════
/// Schema normalization (Orca `mcp-antigravity-schema.ts`)
/// ══════════════════════════════════════════════════════════════════════

fn is_array_type(kind: &Value) -> bool {
    match kind {
        Value::String(text) => text.eq_ignore_ascii_case("array"),
        Value::Array(kinds) => kinds.iter().any(|kind| {
            kind.as_str()
                .is_some_and(|text| text.eq_ignore_ascii_case("array"))
        }),
        _ => false,
    }
}

fn has_constraint_key(schema: &Map<String, Value>) -> bool {
    schema
        .iter()
        .any(|(key, value)| CONSTRAINT_SCHEMA_KEYS.contains(&key.as_str()) && !value.is_null())
}

/// A JSON object (any object: parsed config is plain data by construction).
fn is_schema_object(value: &Value) -> bool {
    value.is_object()
}

fn fallback_items_from_tuple(tuple: Option<&Vec<Value>>) -> (Map<String, Value>, bool) {
    let Some(tuple) = tuple.filter(|tuple| !tuple.is_empty()) else {
        return (single_type(FALLBACK_ITEMS_TYPE), false);
    };
    if !tuple.iter().all(is_schema_object) {
        return (single_type(FALLBACK_ITEMS_TYPE), false);
    }
    if tuple.len() == 1 {
        let only = tuple[0].as_object().expect("checked to be an object");
        if has_constraint_key(only) {
            return (only.clone(), true);
        }
        let mut items = only.clone();
        items.insert("type".into(), Value::String(FALLBACK_ITEMS_TYPE.into()));
        return (items, true);
    }
    // Preserve homogeneous primitive tuples (e.g. `[number, number]` coordinates).
    let primitive = |value: &Value| {
        value
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| PRIMITIVE_ITEM_TYPES.contains(&kind.to_ascii_lowercase().as_str()))
            .map(|kind| kind.to_ascii_lowercase())
    };
    if let Some(first) = primitive(&tuple[0])
        && tuple
            .iter()
            .all(|value| primitive(value).as_deref() == Some(first.as_str()))
    {
        return (single_type(&first), false);
    }
    (single_type(FALLBACK_ITEMS_TYPE), false)
}

fn single_type(kind: &str) -> Map<String, Value> {
    Map::from_iter([("type".to_string(), Value::String(kind.to_string()))])
}

fn clamp_max_items(existing: Option<&Value>, limit: u64) -> u64 {
    match existing.and_then(Value::as_u64) {
        Some(value) => value.min(limit),
        None => limit,
    }
}

/// Normalizes `map` (a schema map by name) in place; whether anything changed.
fn normalize_map(map: &mut Map<String, Value>, keyword: &str, depth: usize) -> bool {
    let mut changed = false;
    // With `additionalProperties: false` this forbids keys the dropped regex
    // allowed; still better than agy refusing the whole toolbox.
    if keyword == "patternProperties" {
        let dropped: Vec<String> = map
            .keys()
            .filter(|key| !is_re2_compatible_pattern(key))
            .cloned()
            .collect();
        for key in dropped {
            map.remove(&key);
            changed = true;
        }
    }
    for value in map.values_mut() {
        if keyword == "dependencies" && !is_schema_object(value) {
            continue;
        }
        if let Some(next) = normalize_node(value, depth + 1) {
            *value = next;
            changed = true;
        }
    }
    changed
}

fn normalize_list(list: &mut Vec<Value>, depth: usize) -> bool {
    let mut changed = false;
    for value in list {
        if let Some(next) = normalize_node(value, depth + 1) {
            *value = next;
            changed = true;
        }
    }
    changed
}

/// `value` with its schema normalized, or `None` when nothing in it changes.
fn normalize_node(value: &Value, depth: usize) -> Option<Value> {
    if !is_schema_object(value) || depth >= MAX_SCHEMA_DEPTH {
        return None;
    }
    let mut out = value.clone();
    let changed = normalize_in_place(&mut out, depth);
    changed.then_some(out)
}

fn normalize_in_place(value: &mut Value, depth: usize) -> bool {
    let map = value.as_object_mut().expect("checked to be an object");
    let array_type = map.get("type").is_some_and(is_array_type);
    let current_items = map.get("items").cloned();
    let mut changed = false;

    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        let Some(field) = map.get(&key).cloned() else {
            continue;
        };
        let is_map_of_schemas =
            MAP_OF_SCHEMAS_KEYS.contains(&key.as_str()) || key == "dependencies";
        let is_single = SINGLE_SCHEMA_KEYS.contains(&key.as_str());
        let is_array = ARRAY_OF_SCHEMAS_KEYS.contains(&key.as_str());
        if key == "pattern" {
            if field
                .as_str()
                .is_some_and(|pattern| !is_re2_compatible_pattern(pattern))
            {
                map.remove("pattern");
                changed = true;
            }
        } else if is_map_of_schemas {
            if let Some(inner) = field.as_object() {
                let mut next = inner.clone();
                if normalize_map(&mut next, &key, depth) {
                    map.insert(key, Value::Object(next));
                    changed = true;
                }
            }
        } else if is_single {
            if let Some(next) = normalize_node(&field, depth + 1) {
                map.insert(key, next);
                changed = true;
            }
        } else if is_array && let Some(list) = field.as_array() {
            let mut next = list.clone();
            if normalize_list(&mut next, depth) {
                map.insert(key, Value::Array(next));
                changed = true;
            }
        }
    }

    let normalized_prefix = map.get("prefixItems").cloned();
    let prefix_list = normalized_prefix.as_ref().and_then(Value::as_array);
    if !array_type {
        if let Some(items) = &current_items {
            let next = if is_schema_object(items) {
                normalize_node(items, depth + 1)
            } else if let Some(list) = items.as_array() {
                let mut next = list.clone();
                normalize_list(&mut next, depth).then_some(Value::Array(next))
            } else {
                None
            };
            if let Some(next) = next {
                map.insert("items".into(), next);
                changed = true;
            }
        }
    } else if current_items.as_ref().is_some_and(is_schema_object) {
        let items = current_items.as_ref().expect("checked above");
        let next = normalize_node(items, depth + 1).unwrap_or_else(|| items.clone());
        let items_out = match next.as_object() {
            Some(inner) if !has_constraint_key(inner) => {
                let mut with_type = inner.clone();
                with_type.insert("type".into(), Value::String(FALLBACK_ITEMS_TYPE.into()));
                Value::Object(with_type)
            }
            _ => next,
        };
        if items_out != *items {
            map.insert("items".into(), items_out);
            changed = true;
        }
    } else if let Some(list) = current_items.as_ref().and_then(Value::as_array) {
        let mut tuple = list.clone();
        normalize_list(&mut tuple, depth);
        let (items, _) = fallback_items_from_tuple(Some(&tuple));
        map.insert("items".into(), Value::Object(items));
        if map.get("additionalItems") == Some(&Value::Bool(false)) {
            let max = clamp_max_items(map.get("maxItems"), list.len() as u64);
            map.insert("maxItems".into(), Value::from(max));
        }
        changed = true;
    } else {
        let (items, moved_single_prefix) = fallback_items_from_tuple(prefix_list);
        map.insert("items".into(), Value::Object(items));
        if moved_single_prefix {
            map.remove("prefixItems");
        }
        if current_items == Some(Value::Bool(false)) {
            let limit = prefix_list.map_or(0, |prefix| prefix.len() as u64);
            let max = clamp_max_items(map.get("maxItems"), limit);
            map.insert("maxItems".into(), Value::from(max));
        }
        changed = true;
    }
    changed
}

/// A `tools/list` result with every tool's `inputSchema` normalized, or `None`
/// when nothing in it changes (so the original bytes can pass as they are).
pub fn normalize_tools_list_result(result: &Value) -> Option<Value> {
    result.get("tools")?.as_array()?;
    let mut out = result.clone();
    let mut changed = false;
    for tool in out.get_mut("tools")?.as_array_mut()? {
        if !tool.is_object() || tool.get("inputSchema").is_none() {
            continue;
        }
        if let Some(next) = normalize_node(&tool["inputSchema"], 0) {
            tool["inputSchema"] = next;
            changed = true;
        }
    }
    changed.then_some(out)
}

/// Normalize one JSON schema.
pub fn normalize_schema(schema: &Value) -> Value {
    normalize_node(schema, 0).unwrap_or_else(|| schema.clone())
}

/// Whether a response body could hold anything to normalize: a quick byte
/// check before parsing (Orca `mayNeedSchemaNormalization`).
pub fn may_need_schema_normalization(body: &[u8]) -> bool {
    body.windows(5)
        .any(|window| window.eq_ignore_ascii_case(b"array"))
        || body
            .windows(7)
            .any(|window| window.eq_ignore_ascii_case(b"pattern"))
        || body
            .windows(4)
            .any(|window| window.eq_ignore_ascii_case(b"items"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn re2_accepts_what_go_compiles_and_refuses_the_rest() {
        for accepted in [
            "^[a-z]+$",
            "^\\d{3}-\\d{4}$",
            "^(abc|def)$",
            "^/api/v\\d+/",
            "^[\\p{L}\\p{N}_.-]+$",
            "^\\p{Greek}+$",
            "^\\x41\\x{1F600}$",
            "^(?i)case-insensitive$",
            "^(?P<name>x)$",
            "^(?<name>x)$",
            "^\\Qa.b\\Ec$",
            "^[[:alpha:][:digit:]]+$",
            "^a{2,5}b$",
            "(?:non-capturing)",
            "\\bword\\b",
            "trailing space is fine ",
        ] {
            assert!(
                is_re2_compatible_pattern(accepted),
                "should accept {accepted:?}"
            );
        }
        for refused in [
            "(?=lookahead)",
            "(?!negative)",
            "(?<=behind)",
            "\\1",
            "^x{1001}$",
            "^x{2,1}$",
            "^x{1000}{1000}$",
            "^a**$",
            "*leading",
            "^\\p{NotAClass}$",
            "^\\y$",
            "^(?P<>empty)$",
            "^(?",
            "^[]$",
            "^\\x{110000}$",
        ] {
            assert!(
                !is_re2_compatible_pattern(refused),
                "should refuse {refused:?}"
            );
        }
        assert!(
            !is_re2_compatible_pattern(&format!("^{}$", "a".repeat(MAX_PATTERN_LENGTH + 1))),
            "an over-long pattern is dropped"
        );
    }

    #[test]
    fn fills_missing_array_items() {
        // A bare array gets a string item schema.
        assert_eq!(
            normalize_schema(&json!({"type": "array"})),
            json!({"type": "array", "items": {"type": "string"}})
        );
        assert_eq!(
            normalize_schema(&json!({"type": ["ARRAY", "null"]})),
            json!({"type": ["ARRAY", "null"], "items": {"type": "string"}})
        );
        // An item schema with no constraint of its own gets one.
        assert_eq!(
            normalize_schema(&json!({"type": "array", "items": {"description": "a row"}})),
            json!({
                "type": "array",
                "items": {"description": "a row", "type": "string"}
            })
        );
        // A constrained item schema is kept, and normalized itself.
        assert_eq!(
            normalize_schema(&json!({"type": "array", "items": {"type": "array"}})),
            json!({"type": "array", "items": {"type": "array", "items": {"type": "string"}}})
        );
        // A tuple becomes one item schema; a homogeneous primitive tuple keeps its type.
        assert_eq!(
            normalize_schema(
                &json!({"type": "array", "items": [{"type": "string"}, {"type": "number"}]})
            ),
            json!({"type": "array", "items": {"type": "string"}})
        );
        assert_eq!(
            normalize_schema(
                &json!({"type": "array", "items": [{"type": "number"}, {"type": "number"}]})
            ),
            json!({"type": "array", "items": {"type": "number"}})
        );
        // `prefixItems` with one object moves it to `items`.
        assert_eq!(
            normalize_schema(
                &json!({"type": "array", "prefixItems": [{"type": "object"}], "items": false})
            ),
            json!({"type": "array", "items": {"type": "object"}, "maxItems": 1})
        );
        // `items: false` with no prefix allows nothing.
        assert_eq!(
            normalize_schema(&json!({"type": "array", "items": false})),
            json!({"type": "array", "items": {"type": "string"}, "maxItems": 0})
        );
        // `additionalItems: false` caps the tuple's length.
        assert_eq!(
            normalize_schema(&json!({
                "type": "array",
                "items": [{"type": "object"}, {"type": "object"}],
                "additionalItems": false,
                "maxItems": 9
            }))["maxItems"],
            json!(2)
        );
        // Not an array: `items` is only normalized as a subschema.
        assert_eq!(
            normalize_schema(&json!({"type": "object", "items": {"type": "array"}})),
            json!({"type": "object", "items": {"type": "array", "items": {"type": "string"}}})
        );
    }

    #[test]
    fn drops_patterns_go_cannot_compile() {
        let schema = json!({
            "type": "object",
            "properties": {
                "ok": {"type": "string", "pattern": "^[a-z]+$"},
                "lookaround": {"type": "string", "pattern": "(?=x)y"},
                "backreference": {"type": "string", "pattern": "(a)\\1"},
                "nested": {
                    "type": "array",
                    "items": {"type": "object", "properties": {"bad": {"pattern": "x(?<!y)z"}}}
                }
            },
            "patternProperties": {"^ok-\\d+$": {"type": "string"}, "(?=no)": {"type": "string"}}
        });
        let normalized = normalize_schema(&schema);
        let props = &normalized["properties"];
        assert_eq!(props["ok"]["pattern"], json!("^[a-z]+$"));
        assert!(props["lookaround"].get("pattern").is_none());
        assert!(props["backreference"].get("pattern").is_none());
        // Its item schema is a constrained object, so it is kept as it is, normalized inside.
        assert_eq!(props["nested"]["items"]["type"], json!("object"));
        assert!(
            props["nested"]["items"]["properties"]["bad"]
                .get("pattern")
                .is_none()
        );
        assert_eq!(props["nested"]["items"]["properties"]["bad"], json!({}));
        let pattern_props = normalized["patternProperties"].as_object().unwrap();
        assert_eq!(pattern_props.len(), 1);
        assert!(pattern_props.contains_key("^ok-\\d+$"));
    }

    #[test]
    fn a_tools_list_is_rewritten_only_when_something_changes() {
        let clean = json!({"tools": [{"name": "echo", "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}}}]});
        assert!(normalize_tools_list_result(&clean).is_none());
        let needs = json!({"tools": [
            {"name": "rows", "inputSchema": {"type": "object", "properties": {"rows": {"type": "array"}}}},
            {"name": "no-schema"},
            "broken"
        ]});
        let out = normalize_tools_list_result(&needs).unwrap();
        assert_eq!(
            out["tools"][0]["inputSchema"]["properties"]["rows"]["items"]["type"],
            json!("string")
        );
        assert_eq!(out["tools"][1], json!({"name": "no-schema"}));
        assert_eq!(out["tools"][2], json!("broken"));
        assert!(normalize_tools_list_result(&json!({"tools": "not a list"})).is_none());
        assert!(may_need_schema_normalization(b"{\"type\":\"ARRAY\"}"));
        assert!(!may_need_schema_normalization(b"{\"type\":\"string\"}"));
    }

    #[test]
    fn deep_schemas_stop_at_the_depth_limit() {
        let wrap = |inner: &Value| json!({"type": "object", "properties": {"next": inner}});
        let bare = json!({"type": "array"});
        let mut reachable = bare.clone();
        for _ in 0..60 {
            reachable = wrap(&reachable);
        }
        assert!(
            normalize_schema(&reachable)
                .to_string()
                .contains("\"items\":{\"type\":\"string\"}"),
            "an array within the depth limit is filled"
        );
        let mut too_deep = bare.clone();
        for _ in 0..70 {
            too_deep = wrap(&too_deep);
        }
        assert_eq!(
            normalize_schema(&too_deep),
            too_deep,
            "past the limit nothing is walked"
        );
    }
}
