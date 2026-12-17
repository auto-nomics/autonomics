//! Per-harness ACP dialect rules for skills and slash commands.
//!
//! ACP flattens an agent's slash commands and its skills into one
//! `available_commands_update` list and leaves it to each harness to say
//! which rows are skills — a `skill:` name prefix, a `_meta` field, a tag on
//! the description, an input hint. This is the Rust port of the parts of
//! Orca's `AcpDialect` that read that list (`skillDescription`,
//! `withheldCommands`, `builtinCommands`, `escapeContextCommands`), keyed by
//! harness preset.
//!
//! Everything here is pure: the session pump hands in the raw
//! `availableCommands` items and the preset slug, and gets back classified
//! [`AvailableCommand`] rows.

use std::collections::HashSet;

use serde_json::Value;

use crate::protocol::CompactionUpdate;
use crate::types::{AvailableCommand, CommandKind, CommandSource};

/// Dialect-level classification of a `/compact` text reply (Orca `AcpCompactionReply`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionReplyVerdict {
    Skipped { detail: String },
    Failed { detail: String },
}

/// Harnesses that expand a skill only under `/skill:<name>` (Pi, Auggie, OMP,
/// Kimi): a bare `/<name>` reaches the model as text.
const SKILL_NAME_PREFIX_AGENTS: &[&str] = &["pi", "aug", "omp", "kimi"];

/// Copilot marks a skill row by its argument hint.
const COPILOT_SKILL_INPUT_HINT: &str = "instructions for the skill";

/// Grok's `SkillScope` values: a skill row carries one, and a `SKILL.md` path.
const GROK_SKILL_SCOPES: &[&str] = &["local", "repo", "user", "server", "bundled", "plugin"];

/// Grok lists a skill or workflow that took a built-in's name with one of these.
const GROK_OTHER_ORIGIN_META: &[&str] = &["path", "scope", "workflowSource"];

/// agy lists a user's own `goal` beside its built-in and marks neither, so
/// only this exact row is the built-in.
const AGY_GOAL_DESCRIPTION: &str = "Run until the specified goal is completely finished.";

/// Commands a command-only prompt must never reach the harness with: each
/// would approve everything itself, switch away under the session's
/// transcript, or sign out an account every session on the host shares.
fn withheld_commands(preset: Option<&str>) -> &'static [&'static str] {
    match preset {
        Some("copilot") => &["allow-all", "permissions", "autopilot"],
        Some("codebuddy") => &["clear", "new", "fork", "branch"],
        Some("antigravity") => &["logout"],
        Some("devin") => &["ask", "plan", "code", "smart", "bypass", "login", "logout"],
        Some("goose") => &["clear"],
        Some("qwen-code") => &["compress", "clear", "reset", "new"],
        Some("hermes") => &["compress", "reset"],
        _ => &[],
    }
}

/// Whether a command-only prompt naming `name` must be refused before it is
/// dispatched (Orca's `isAcpWithheldCommand`). Matched case-insensitively.
pub fn is_withheld_command(preset: Option<&str>, name: &str) -> bool {
    let lowered = name.trim().to_lowercase();
    withheld_commands(preset).contains(&lowered.as_str())
}

/// The command a prompt that is only a slash command names (`/compact` →
/// `compact`, Codex's `$compact` → `compact`); `None` for any other text.
pub fn command_only_prompt(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let name = trimmed
        .strip_prefix('/')
        .or_else(|| trimmed.strip_prefix('$'))?;
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return None;
    }
    Some(name)
}

/// Whether `text` invokes `/compact` (or Codex `$compact`), with or without
/// trailing focus instructions (e.g. `/compact`, `/compact keep tests`).
pub fn is_compact_prompt(text: &str) -> bool {
    let trimmed = text.trim_start();
    let Some(rest) = trimmed
        .strip_prefix('/')
        .or_else(|| trimmed.strip_prefix('$'))
    else {
        return false;
    };
    let token_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    rest[..token_end].eq_ignore_ascii_case("compact")
}

/// Whether `usage_update` frames emitted during a `/compact` turn carry stale
/// pre-compaction totals (Orca's `dialect.compactionUsageIsStale`).
pub fn compaction_usage_is_stale(preset: Option<&str>) -> bool {
    preset == Some("antigravity")
}

/// Translate harness-specific compaction markers carried inside
/// `session_info_update._meta` into a standard [`CompactionUpdate`]
/// (Orca's `opencode-dialect.ts::compactionUpdate`).
pub fn dialect_compaction_update(
    preset: Option<&str>,
    session_info_meta: Option<&Value>,
) -> Option<CompactionUpdate> {
    let meta = session_info_meta?;
    let marker = match preset {
        Some("opencode") | Some("opencode2") | None => meta.get("opencode/compaction"),
        _ => meta.get("opencode/compaction"),
    }?;
    let status_raw = marker.get("status").and_then(Value::as_str)?;
    let compaction_id = marker
        .get("messageId")
        .or_else(|| marker.get("message_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    match status_raw {
        "started" => Some(CompactionUpdate {
            compaction_id,
            status: "in_progress".to_string(),
            error: None,
        }),
        "completed" => Some(CompactionUpdate {
            compaction_id,
            status: "completed".to_string(),
            error: None,
        }),
        "failed" => {
            let err_obj = marker.get("error");
            let err_type = err_obj.and_then(|e| e.get("type")).and_then(Value::as_str);
            let err_msg = err_obj
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if matches!(err_type, Some("aborted" | "compaction.interrupted")) {
                return Some(CompactionUpdate {
                    compaction_id,
                    status: "cancelled".to_string(),
                    error: None,
                });
            }
            let defect = err_type == Some("compaction.failed")
                && err_msg.is_some_and(|msg| msg.contains('\n'));
            Some(CompactionUpdate {
                compaction_id,
                status: "failed".to_string(),
                error: if defect {
                    None
                } else {
                    err_msg.map(ToOwned::to_owned)
                },
            })
        }
        _ => None,
    }
}

/// Inspect a `/compact` turn's plain-text reply for no-op ("Nothing to compact")
/// or failure wording (Orca's `omp-dialect.ts::compactionReply`).
pub fn classify_compaction_reply(
    _preset: Option<&str>,
    reply: &str,
) -> Option<CompactionReplyVerdict> {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let is_noop = lower.contains("nothing to compact") || lower.contains("already compacted");
    let is_failed =
        lower.contains("compaction failed") || lower.contains("does not take focus instructions");
    if is_failed {
        if is_noop {
            let detail = strip_leading_case_insensitive(trimmed, "compaction failed:")
                .unwrap_or(trimmed)
                .trim()
                .to_string();
            return Some(CompactionReplyVerdict::Skipped { detail });
        }
        return Some(CompactionReplyVerdict::Failed {
            detail: trimmed.to_string(),
        });
    }
    if is_noop && trimmed.len() <= 240 {
        return Some(CompactionReplyVerdict::Skipped {
            detail: trimmed.to_string(),
        });
    }
    None
}

fn strip_leading_case_insensitive<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() || !text.is_char_boundary(prefix.len()) {
        return None;
    }
    text[..prefix.len()]
        .eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Parse context token counts before and after compaction from a harness reply
/// such as OMP's `"Compaction complete. Tokens: 32639 -> 17109 (saved 15530)."`
/// (Orca's `omp-dialect.ts::compactionReplyTokens`).
pub fn parse_compaction_reply_tokens(_preset: Option<&str>, reply: &str) -> Option<(u64, u64)> {
    let trimmed = reply.trim();
    let rest = trimmed.strip_prefix("Compaction complete. Tokens:")?.trim();
    let (before_str, after_rest) = rest.split_once("->").or_else(|| rest.split_once('→'))?;
    let before = before_str.trim().parse::<u64>().ok()?;
    let after_token = after_rest.split_whitespace().next()?;
    let after = after_token
        .trim_end_matches(|c: char| !c.is_ascii_digit())
        .parse::<u64>()
        .ok()?;
    Some((before, after))
}

/// What precedes a command's name to invoke it: `$` for Codex, `/` elsewhere.
pub fn invoke_prefix(preset: Option<&str>) -> &'static str {
    if preset == Some("codex") { "$" } else { "/" }
}

/// What follows the prefix to invoke `name`: the name as reported, with the
/// `skill:` form added where the harness expands only that one.
pub fn invoke_name(preset: Option<&str>, name: &str, kind: CommandKind) -> String {
    if kind == CommandKind::Skill
        && preset.is_some_and(|preset| SKILL_NAME_PREFIX_AGENTS.contains(&preset))
        && !name.starts_with("skill:")
    {
        return format!("skill:{name}");
    }
    name.to_string()
}

/// The skill name without its `skill:` prefix, for matching a reported row
/// against a scanned skill folder.
fn bare_skill_name(name: &str) -> &str {
    name.strip_prefix("skill:").unwrap_or(name)
}

/// A row's description when it is one of the harness's skills; `None` for a
/// command (Orca's `dialect.skillDescription`). An empty description still
/// marks a skill where the harness reports one without text.
fn skill_description(preset: Option<&str>, item: &Value) -> Option<String> {
    let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
    let description = item
        .get("description")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    match preset {
        // OMP: skills arrive as `skill:<name>` when `skills.enableSkillCommands` is on.
        Some("omp") if name.starts_with("skill:") && name.len() > "skill:".len() => {
            Some(description.unwrap_or_default())
        }
        // Kimi: user and project skills arrive as `skill:<name>`; built-ins keep bare names.
        Some("kimi") if name.starts_with("skill:") => description,
        // As in Grok's SkillMeta::parse: a skill row has a SkillScope scope and a SKILL.md path.
        Some("grok") => {
            let meta = item.get("_meta")?;
            let scope_is_skill = meta
                .get("scope")
                .and_then(Value::as_str)
                .is_some_and(|scope| GROK_SKILL_SCOPES.contains(&scope));
            let has_path = meta.get("path").is_some_and(Value::is_string);
            if scope_is_skill && has_path {
                description
            } else {
                None
            }
        }
        Some("cursor") => description.and_then(|description| {
            let untagged = strip_cursor_skill_tag(&description)?;
            Some(untagged)
        }),
        Some("copilot") => {
            let hint = item
                .get("input")
                .and_then(|input| input.get("hint"))
                .and_then(Value::as_str);
            (hint == Some(COPILOT_SKILL_INPUT_HINT))
                .then_some(description)
                .flatten()
        }
        Some("kiro") => (item
            .get("_meta")
            .and_then(|meta| meta.get("kiro"))
            .and_then(|kiro| kiro.get("type"))
            .and_then(Value::as_str)
            == Some("skill"))
        .then_some(description)
        .flatten(),
        Some("codebuddy") => (item
            .get("_meta")
            .and_then(|meta| meta.get("type"))
            .and_then(Value::as_str)
            == Some("skill"))
        .then_some(description)
        .flatten(),
        // Droid's commands are all skills: its own, the user's and the project's.
        Some("droid") => description,
        _ => None,
    }
}

/// Cursor lists skills among its commands, tagging each skill's description
/// with its scope: `Do a thing (project skill)`, `Other (skill)`.
fn strip_cursor_skill_tag(description: &str) -> Option<String> {
    let open = description.rfind('(')?;
    let inner = &description[open + 1..];
    let inner = inner.strip_suffix(')')?;
    let scope_stripped = inner
        .strip_prefix("project ")
        .or_else(|| inner.strip_prefix("user "))
        .or_else(|| inner.strip_prefix("builtin "))
        .unwrap_or(inner);
    if scope_stripped != "skill" {
        return None;
    }
    let untagged = description[..open].trim_end();
    Some(untagged.to_string())
}

/// Whether the harness's ACP lists its skills as plain commands, or none at
/// all, so the skill folders on disk stay authoritative while it runs
/// (Orca's `keepsScannedSkills`).
pub fn keeps_scanned_skills(preset: Option<&str>) -> bool {
    matches!(
        preset,
        Some("opencode")
            | Some("opencode2")
            | Some("antigravity")
            | Some("hermes")
            | Some("dsh")
            | Some("freehand")
    )
}

/// Classify one raw `availableCommands` item the harness reported; `None`
/// when the item names no command.
///
/// Built-ins are marked by [`classify_reported_commands`], which needs the
/// whole list.
pub fn classify_available_command(preset: Option<&str>, item: &Value) -> Option<AvailableCommand> {
    let name = item.get("name").and_then(Value::as_str)?;
    if name.is_empty() {
        return None;
    }
    let skill = skill_description(preset, item);
    let kind = if skill.is_some() {
        CommandKind::Skill
    } else {
        CommandKind::Command
    };
    Some(AvailableCommand {
        name: name.to_string(),
        kind,
        source: CommandSource::Reported,
        invoke_prefix: invoke_prefix(preset).to_string(),
        invoke_name: invoke_name(preset, name, kind),
        description: skill.or_else(|| {
            item.get("description")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        }),
        input_hint: item
            .get("input")
            .and_then(|input| input.get("hint"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        builtin: false,
    })
}

/// Classify the whole `available_commands_update` list, marking each
/// harness's own built-ins (Orca's `dialect.builtinCommands`).
pub fn classify_reported_commands(
    preset: Option<&str>,
    items: &[Value],
    initialize_meta: Option<&Value>,
) -> Vec<AvailableCommand> {
    let mut commands: Vec<AvailableCommand> = items
        .iter()
        .filter_map(|item| classify_available_command(preset, item))
        .collect();
    match preset {
        Some("grok") => {
            // Initialize lists only built-ins; a skill or workflow that takes
            // a session-gated built-in's name carries other origin metadata.
            let builtins: HashSet<&str> = initialize_meta
                .filter(|meta| meta.get("grokShell").and_then(Value::as_bool) == Some(true))
                .and_then(|meta| meta.get("availableCommands"))
                .and_then(Value::as_array)
                .map(|listed| {
                    listed
                        .iter()
                        .filter_map(|command| command.get("name").and_then(Value::as_str))
                        .collect()
                })
                .unwrap_or_default();
            for (command, item) in commands.iter_mut().zip(items) {
                let other_origin = item.get("_meta").is_some_and(|meta| {
                    GROK_OTHER_ORIGIN_META
                        .iter()
                        .any(|key| meta.get(key).is_some_and(|value| !value.is_null()))
                });
                command.builtin = builtins.contains(command.name.as_str()) && !other_origin;
            }
        }
        Some("antigravity") => {
            let goals = commands
                .iter()
                .filter(|command| command.name == "goal")
                .count();
            for command in &mut commands {
                command.builtin = command.name == "goal"
                    && command.description.as_deref() == Some(AGY_GOAL_DESCRIPTION)
                    && goals == 1;
            }
        }
        _ => {}
    }
    commands
}

/// The session's command list: what the harness reported, with the skills
/// found on disk added for a harness that keeps scanned skills.
///
/// A harness that reports its skills marks each one, so its report is the
/// whole list; OpenCode, Antigravity, Hermes and DSH list skills as plain
/// commands or not at all, so the folder scan stays and a reported row and a
/// scanned folder that name the same skill are one row.
pub fn merge_scanned_skills(
    preset: Option<&str>,
    reported: &[AvailableCommand],
    scanned: &[AvailableCommand],
) -> Vec<AvailableCommand> {
    if !keeps_scanned_skills(preset) {
        return reported.to_vec();
    }
    let mut seen: HashSet<String> = reported
        .iter()
        .map(|command| bare_skill_name(&command.name).to_string())
        .collect();
    let mut merged = reported.to_vec();
    for skill in scanned {
        if seen.insert(bare_skill_name(&skill.name).to_string()) {
            merged.push(skill.clone());
        }
    }
    merged
}

/// Whether `rest` (the text after a `/`) is a command name: one or more
/// characters that are neither whitespace nor `/`, ending at whitespace or
/// the end of the text.
fn is_command_name_run(rest: &str) -> bool {
    let mut run = 0;
    for ch in rest.chars() {
        if ch == '/' {
            return false;
        }
        if ch.is_whitespace() || ch == '\u{85}' {
            break;
        }
        run += 1;
    }
    run > 0
}

/// Neutralize the slash commands in context Autonomics adds to a prompt, for
/// a harness that runs a `/name` from message text (agy).
///
/// A zero-width space after the slash names no command and agy drops it
/// before the model reads the prompt. The name runs to the next whitespace,
/// so a path (`/usr/bin/env`) and a second slash (`//`) are left alone
/// (Orca's `escapeContextCommands`).
pub fn escape_context_commands(preset: Option<&str>, text: &str) -> String {
    if preset != Some("antigravity") || !text.contains('/') {
        return text.to_string();
    }
    let is_space = |ch: char| ch.is_whitespace() || ch == '\u{85}';
    let mut out = String::with_capacity(text.len() + 8);
    let mut at_boundary = true;
    for (index, ch) in text.char_indices() {
        if ch == '/' && at_boundary && is_command_name_run(&text[index + 1..]) {
            out.push('/');
            out.push('\u{200b}');
        } else {
            out.push(ch);
        }
        at_boundary = is_space(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(preset: &str, item: Value) -> AvailableCommand {
        classify_available_command(Some(preset), &item).unwrap()
    }

    #[test]
    fn every_harness_marks_skills_its_own_way() {
        // OMP and Kimi: a `skill:` name prefix.
        let omp = row(
            "omp",
            json!({"name": "skill:probe", "description": "Probe"}),
        );
        assert_eq!(omp.kind, CommandKind::Skill);
        assert_eq!(omp.description.as_deref(), Some("Probe"));
        // OMP reports a skill without a description as an empty one.
        let bare = row("omp", json!({"name": "skill:probe"}));
        assert_eq!(bare.kind, CommandKind::Skill);
        assert_eq!(bare.description.as_deref(), Some(""));
        assert_eq!(
            row("omp", json!({"name": "compact"})).kind,
            CommandKind::Command
        );
        assert_eq!(
            row("kimi", json!({"name": "skill:probe"})).kind,
            CommandKind::Command,
            "Kimi without a description is a command"
        );
        assert_eq!(
            row("kimi", json!({"name": "compact", "description": "Compact"})).kind,
            CommandKind::Command
        );

        // Grok: a SkillScope `scope` and a string `path`.
        let grok = row(
            "grok",
            json!({"name": "probe", "description": "Probe", "_meta": {"scope": "repo", "path": "/x/SKILL.md"}}),
        );
        assert_eq!(grok.kind, CommandKind::Skill);
        assert_eq!(
            row(
                "grok",
                json!({"name": "wf", "_meta": {"workflowSource": "x"}})
            )
            .kind,
            CommandKind::Command
        );
        assert_eq!(
            row(
                "grok",
                json!({"name": "x", "_meta": {"scope": "workflow", "path": "p"}})
            )
            .kind,
            CommandKind::Command
        );

        // Cursor: a scope tag on the description.
        let cursor = row(
            "cursor",
            json!({"name": "probe", "description": "Probe (project skill)"}),
        );
        assert_eq!(cursor.kind, CommandKind::Skill);
        assert_eq!(cursor.description.as_deref(), Some("Probe"));
        assert_eq!(
            row("cursor", json!({"name": "probe", "description": "Probe"})).kind,
            CommandKind::Command
        );

        // Copilot: the argument hint.
        let copilot = row(
            "copilot",
            json!({"name": "probe", "description": "Probe", "input": {"hint": "instructions for the skill"}}),
        );
        assert_eq!(copilot.kind, CommandKind::Skill);
        assert_eq!(
            row("copilot", json!({"name": "probe", "description": "Probe"})).kind,
            CommandKind::Command
        );

        // Kiro and CodeBuddy: `_meta` type markers.
        assert_eq!(
            row(
                "kiro",
                json!({"name": "probe", "description": "P", "_meta": {"kiro": {"type": "skill"}}})
            )
            .kind,
            CommandKind::Skill
        );
        assert_eq!(
            row(
                "codebuddy",
                json!({"name": "probe", "description": "P", "_meta": {"type": "skill"}})
            )
            .kind,
            CommandKind::Skill
        );
        assert_eq!(
            row(
                "codebuddy",
                json!({"name": "build", "description": "P", "_meta": {"type": "builtin"}})
            )
            .kind,
            CommandKind::Command
        );

        // Droid: every described command is a skill.
        assert_eq!(
            row("droid", json!({"name": "probe", "description": "Probe"})).kind,
            CommandKind::Skill
        );

        // Claude and Codex report no skills as commands.
        assert_eq!(
            row(
                "claude-code",
                json!({"name": "compact", "description": "Compact"})
            )
            .kind,
            CommandKind::Command
        );
    }

    #[test]
    fn invoke_text_follows_each_harness_syntax() {
        let omp = row("omp", json!({"name": "skill:probe"}));
        assert_eq!(omp.invocation(), "/skill:probe");
        let aug = row("aug", json!({"name": "probe", "description": "d"}));
        // Auggie reports no skills; a row is only ever a command.
        assert_eq!(aug.invocation(), "/probe");
        let codex = row("codex", json!({"name": "probe", "description": "d"}));
        assert_eq!(codex.invocation(), "$probe");
        let claude = row("claude-code", json!({"name": "compact"}));
        assert_eq!(claude.invocation(), "/compact");
        assert!(classify_available_command(Some("codex"), &json!({"description": "x"})).is_none());
    }

    #[test]
    fn grok_marks_only_its_advertised_builtins() {
        let initialize = json!({
            "grokShell": true,
            "availableCommands": [{"name": "goal"}, {"name": "help"}]
        });
        let items = [
            json!({"name": "goal", "description": "Goal"}),
            json!({"name": "help", "description": "Help", "_meta": {"scope": "user", "path": "/p/SKILL.md"}}),
            json!({"name": "other", "description": "Other"}),
        ];
        let commands = classify_reported_commands(Some("grok"), &items, Some(&initialize));
        assert!(commands[0].builtin);
        assert!(
            !commands[1].builtin,
            "a skill named like a built-in is not one"
        );
        assert!(!commands[2].builtin);
        assert!(
            classify_reported_commands(Some("grok"), &items, None)
                .iter()
                .all(|command| !command.builtin)
        );
    }

    #[test]
    fn antigravity_goal_builtin_needs_its_exact_row() {
        let items = [
            json!({"name": "goal", "description": "Run until the specified goal is completely finished."}),
        ];
        assert!(classify_reported_commands(Some("antigravity"), &items, None)[0].builtin);
        let namesake = [
            items[0].clone(),
            json!({"name": "goal", "description": "A user's own goal"}),
        ];
        assert!(
            classify_reported_commands(Some("antigravity"), &namesake, None)
                .iter()
                .all(|command| !command.builtin)
        );
    }

    #[test]
    fn scanned_skills_join_only_a_list_that_keeps_them() {
        let reported = vec![row(
            "opencode",
            json!({"name": "review", "description": "d"}),
        )];
        let scanned = vec![
            AvailableCommand {
                name: "review".into(),
                kind: CommandKind::Skill,
                source: CommandSource::Scanned,
                invoke_prefix: "/".into(),
                invoke_name: "review".into(),
                description: None,
                input_hint: None,
                builtin: false,
            },
            AvailableCommand {
                name: "deploy".into(),
                kind: CommandKind::Skill,
                source: CommandSource::Scanned,
                invoke_prefix: "/".into(),
                invoke_name: "deploy".into(),
                description: None,
                input_hint: None,
                builtin: false,
            },
        ];
        let merged = merge_scanned_skills(Some("opencode"), &reported, &scanned);
        assert_eq!(
            merged.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["review", "deploy"]
        );
        // A harness that marks its skills reports the whole list.
        assert_eq!(
            merge_scanned_skills(Some("kimi"), &reported, &scanned).len(),
            1
        );
        // `skill:<name>` and a bare folder name are one skill; the rest of the scan stays.
        let prefixed = vec![row(
            "antigravity",
            json!({"name": "skill:deploy", "description": "d"}),
        )];
        let merged = merge_scanned_skills(Some("antigravity"), &prefixed, &scanned);
        assert_eq!(
            merged.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["skill:deploy", "review"]
        );
        // Freehand's ACP reports no commands, so scanned skills stay authoritative.
        let freehand_merged = merge_scanned_skills(Some("freehand"), &[], &scanned);
        assert_eq!(
            freehand_merged
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            vec!["review", "deploy"]
        );
    }

    #[test]
    fn withheld_commands_are_refused_case_insensitively() {
        assert!(is_withheld_command(Some("copilot"), "Allow-All"));
        assert!(is_withheld_command(Some("antigravity"), "logout"));
        assert!(is_withheld_command(Some("devin"), "bypass"));
        assert!(!is_withheld_command(Some("copilot"), "review"));
        assert!(!is_withheld_command(None, "logout"));
        assert!(!is_withheld_command(Some("claude-code"), "compact"));

        assert_eq!(command_only_prompt("  /compact "), Some("compact"));
        assert_eq!(command_only_prompt("$plan"), Some("plan"));
        assert_eq!(command_only_prompt("/compact now"), None);
        assert_eq!(command_only_prompt("please /compact"), None);
        assert_eq!(command_only_prompt("/"), None);
    }

    #[test]
    fn antigravity_context_slashes_are_escaped_and_paths_are_not() {
        let escaped = escape_context_commands(
            Some("antigravity"),
            "- probe: reads /compact and /usr/bin/env; see //double and a/b",
        );
        assert_eq!(
            escaped,
            "- probe: reads /\u{200b}compact and /usr/bin/env; see //double and a/b"
        );
        assert_eq!(
            escape_context_commands(Some("codex"), "runs /compact"),
            "runs /compact"
        );
    }

    #[test]
    fn compact_prompt_and_dialect_helpers_match_orca() {
        assert!(is_compact_prompt("/compact"));
        assert!(is_compact_prompt("  /compact focus on tests "));
        assert!(is_compact_prompt("$compact"));
        assert!(is_compact_prompt("/COMPACT"));
        assert!(!is_compact_prompt("/compaction"));
        assert!(!is_compact_prompt("please /compact"));

        assert!(compaction_usage_is_stale(Some("antigravity")));
        assert!(!compaction_usage_is_stale(Some("claude-code")));

        assert_eq!(
            classify_compaction_reply(Some("omp"), "Compaction failed: Nothing to compact"),
            Some(CompactionReplyVerdict::Skipped {
                detail: "Nothing to compact".into()
            })
        );
        assert_eq!(
            classify_compaction_reply(Some("omp"), "Compaction failed: upstream timeout"),
            Some(CompactionReplyVerdict::Failed {
                detail: "Compaction failed: upstream timeout".into()
            })
        );
        assert_eq!(
            parse_compaction_reply_tokens(
                Some("omp"),
                "Compaction complete. Tokens: 32639 -> 17109 (saved 15530)."
            ),
            Some((32639, 17109))
        );

        let opencode_started = dialect_compaction_update(
            Some("opencode"),
            Some(&json!({
                "opencode/compaction": {
                    "status": "started",
                    "messageId": "msg-1",
                    "reason": "manual"
                }
            })),
        )
        .unwrap();
        assert_eq!(opencode_started.compaction_id.as_deref(), Some("msg-1"));
        assert_eq!(opencode_started.status, "in_progress");

        let opencode_cancelled = dialect_compaction_update(
            Some("opencode"),
            Some(&json!({
                "opencode/compaction": {
                    "status": "failed",
                    "messageId": "msg-1",
                    "reason": "manual",
                    "error": { "type": "aborted", "message": "user stopped" }
                }
            })),
        )
        .unwrap();
        assert_eq!(opencode_cancelled.status, "cancelled");
    }
}
