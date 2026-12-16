//! Standing instructions for external ACP harnesses.
//!
//! ACP has no standard channel for standing instructions — the persistent preamble Autonomics
//! wants in an agent's system prompt (an index of skills from linked projects, a notice that the
//! harness's tools are off) — so each harness takes them its own way. This module ports Orca's
//! matrix, `src/main/acp/launch/acp-instructions.ts`, with the helpers it calls:
//!
//! * [`instructions_delivery_for`] says which channel a preset takes, whether every start of the
//!   agent gives it the current text or a reopened conversation keeps the text it began with, and
//!   whether the channel leaves a file in the chat's folder.
//! * [`deliver_instructions`] runs the channel for one launch: what it adds to the child's
//!   arguments and environment, the `_meta` a new session opens with, and the private files it
//!   wrote. A harness that cannot take the text is an error, so a session never starts without
//!   its instructions.
//! * [`session_open_meta`] is what the session open sends as `_meta`, by the rules of Orca's
//!   `src/main/acp/launch/acp-session-meta.ts`.
//!
//! Everything a launch writes lives under `<data_dir>/acp-instructions*` or in the chat's folder,
//! readable only by this host's user, and every path comes in as a parameter: nothing here reads
//! the process environment. Where Orca's text says "Orca" in a user-visible or on-disk name (the
//! Kiro steering entry, Cline's rules file, DSH's plugin, the block markers, Cursor's rule) this
//! says "Autonomics"; the identifiers a harness requires (environment variables, CLI flags,
//! `_meta` keys) are kept as they are.

mod cursor_opening_rule;
mod folder_context;
mod fs_util;
mod instruction_files;
mod opencode;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::error::{AcpError, Result};
use folder_context::{remove_folder_context_file, write_folder_context_file};
use fs_util::{remove_recursive_force, storage_error, write_private};
use instruction_files::InstructionFiles;
use opencode::{
    open_code_source_config_directory, open_code_takes_config_dir_instructions,
    with_inline_instructions_file, write_instructions_config_dir,
};

pub use cursor_opening_rule::{OpeningRuleGuard, cursor_opening_rule};
pub use instruction_files::{
    make_instructions_folder, remove_tree_keeping_link_targets, session_file_name,
    write_instructions_file, write_instructions_folder,
};

/// How a harness takes standing instructions. One channel per preset; each names Orca's deliver
/// function in `src/main/acp/launch/acp-instructions.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstructionsChannel {
    /// `_meta.rules` on `session/new` (Grok, `deliverGrokInstructions`).
    MetaRules,
    /// `_meta.antigravity.systemPrompt.append` on `session/new`, once the harness's `initialize`
    /// advertised that it appends it (Antigravity, `deliverAntigravityInstructions`).
    MetaAntigravitySystemPrompt,
    /// `_meta.kiro.steering` on `session/new` (Kiro, `deliverKiroInstructions`).
    MetaKiroSteering,
    /// `--append-system-prompt=<file>` (OMP and Auggie, `deliverAppendSystemPromptInstructions`).
    AppendSystemPromptFileInline,
    /// `--append-system-prompt-file <file>` (Droid and Qoder CN,
    /// `deliverAppendSystemPromptFileInstructions`).
    AppendSystemPromptFile,
    /// The instructions file appended to the user's own inline instructions in the named
    /// environment variable (Kilo and MiMo Code, `inlineConfigInstructions`; OpenCode 1.x through
    /// [`Self::OpenCode`]).
    InlineConfig(&'static str),
    /// OpenCode and its 2.x alias: 1.x as the forks above, 2.x a private config folder
    /// (`deliverOpenCodeInstructions`).
    OpenCode,
    /// A rule in `cwd/.cursor/rules` placed only around the session open (Cursor,
    /// `deliverCursorInstructions`).
    CursorOpeningRule,
    /// A context file at `relative` in `cwd`, with the environment the agent needs to read it
    /// (Hermes, Kimi, Goose, Gemini CLI, Qwen Code, Cline, Devin and CodeBuddy's
    /// `deliver*Instructions`).
    FolderContextFile {
        relative: &'static str,
        env: &'static [(&'static str, &'static str)],
    },
    /// A private folder of `.github/instructions/<name>.instructions.md` passed through
    /// `COPILOT_CUSTOM_INSTRUCTIONS_DIRS` (Copilot, `deliverCopilotInstructions`).
    CopilotInstructionsFolder,
    /// A private folder with a Cordis `--patch` plugin (DSH, `deliverDshInstructions`).
    DshPatchPlugin,
}

/// A preset's channel, and how it lives with the session (Orca `AcpInstructionsDelivery` and
/// `instructionsInWorkspace`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstructionsDelivery {
    pub channel: InstructionsChannel,
    /// Every start of the agent gives it the current text, a reopened conversation included;
    /// otherwise a reopened one keeps the text it began with.
    pub each_start: bool,
    /// The channel leaves a file in the chat's own folder. Cursor's rule exists only while a
    /// session opens and is removed right after, so it does not count.
    pub in_workspace: bool,
}

/// What one launch is given to deliver the instructions through.
#[derive(Debug, Clone, Copy)]
pub struct InstructionsInput<'a> {
    pub session_id: &'a str,
    /// Non-empty instruction text.
    pub text: &'a str,
    /// The child's environment view (inherited values + launch additions − removed keys).
    pub env: &'a BTreeMap<String, String>,
    /// The folder the agent runs in.
    pub cwd: &'a Path,
    /// The launched CLI's version; `None` when it could not be read.
    pub version: Option<&'a str>,
    /// Autonomics state dir; instruction files go under `<data_dir>/acp-instructions*`.
    pub data_dir: &'a Path,
}

/// What a launch adds so the agent's own system prompt carries the instructions (Orca
/// `AcpInstructionsLaunch`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstructionsLaunch {
    /// Appended after the agent's own arguments.
    pub args: Vec<String>,
    /// Added to the child's environment.
    pub env: BTreeMap<String, String>,
    /// Keys to drop from the child's inherited environment, if any. No instruction channel of
    /// Orca's removes one.
    pub env_remove: Vec<String>,
    /// `_meta` to send on `session/new` (kept with the session), if the channel uses one.
    pub session_meta: Option<Map<String, Value>>,
    /// True for Antigravity: the lead must refuse to start when the harness's `initialize` did
    /// not advertise the capability (see [`antigravity_takes_system_prompt`]).
    pub takes_session_meta: bool,
    /// True for Cursor: the lead wraps the session open in [`cursor_opening_rule`].
    pub around_session_open: bool,
    /// Files this launch wrote inside `cwd` (informational, for the UI/diagnostics). Cursor's
    /// rule is named by [`OpeningRuleGuard::path`] while the open lasts, so it is not listed here.
    pub workspace_files: Vec<PathBuf>,
    /// Files and directories the lead removes once the child has exited or the launch was
    /// abandoned, with [`InstructionsLaunch::release`].
    pub release: Vec<PathBuf>,
}

impl InstructionsLaunch {
    /// Removes everything in [`Self::release`]: what the launch wrote for this child alone.
    /// Never fails, as Orca's `launch.release` does not.
    pub async fn release(&self) {
        for path in &self.release {
            remove_tree_keeping_link_targets(path).await;
        }
    }
}

/// The channel `preset` takes; `None` for a harness that has none, whose text the caller then
/// delivers as prompt context. Ports the `instructions` field of Orca's launch specs
/// (`src/main/acp/launch/acp-launch-registry.ts` and each harness's `*-acp-launch-spec.ts`).
/// Orca's `auggie` and `mimo` are the `aug` and `mimo-code` presets here.
pub fn instructions_delivery_for(preset: &str) -> Option<InstructionsDelivery> {
    use InstructionsChannel::*;
    let folder = |relative: &'static str, env: &'static [(&'static str, &'static str)]| {
        FolderContextFile { relative, env }
    };
    let (channel, each_start, in_workspace) = match preset {
        // Grok keeps them with the session, so a reopened conversation keeps the preamble it
        // began with, in a new process too (checked live on 1.0.92).
        "grok" => (MetaRules, false, false),
        // agy keeps them with the session, likewise (checked live on 1.5.20).
        "antigravity" => (MetaAntigravitySystemPrompt, false, false),
        // Every launch passes them in its environment, or a config folder, and they build every
        // request's system prompt.
        "opencode" | "opencode2" => (OpenCode, true, false),
        // OMP and Auggie, both built on Pi, read the file at every start.
        "omp" | "aug" => (AppendSystemPromptFileInline, true, false),
        // Kiro keeps steering sent on `session/new` with the session, so a reopen keeps the
        // preamble it began with.
        "kiro" => (MetaKiroSteering, false, false),
        // Both rebuild their system prompt at every start from the file each launch passes.
        "droid" | "qoder-cn" => (AppendSystemPromptFile, true, false),
        // Cursor reads its folder's rules once per process, at its first open, and keeps none
        // with the session, so every open places them; the rule is removed right after the open
        // rather than left in the workspace.
        "cursor" => (CursorOpeningRule, true, false),
        // Hermes builds its system prompt from the folder's `.hermes.md` at the first turn and
        // again at each compaction, so the file stays; every launch rewrites it with the
        // current text.
        "hermes" => (folder(".hermes.md", &[]), false, true),
        // Kimi builds its system prompt from the folder's AGENTS.md files at `session/new` and
        // keeps it across reopens and compactions.
        "kimi" => (folder(".kimi-code/AGENTS.md", &[]), false, true),
        // Goose takes no system prompt over ACP and rebuilds its own from the folder's
        // `.goosehints` before every model call (checked live on 1.60.2).
        "goose" => (folder(".goosehints", &[]), true, true),
        // Gemini ignores `_meta` and builds its context from the folder's GEMINI.md at every
        // start, a reopen and each compression included, but reads it only in a trusted folder.
        "gemini" => (
            folder("GEMINI.md", &[("GEMINI_CLI_TRUST_WORKSPACE", "true")]),
            true,
            true,
        ),
        // Qwen rebuilds its system prompt from the folder's QWEN.md at every start, reopens
        // included (checked live on 0.28.0).
        "qwen-code" => (folder("QWEN.md", &[]), true, true),
        // Cline rebuilds its system prompt from the folder's rules at every start, reopens
        // included (checked live on 3.0.75); `.cline/rules` sits beside the user's own
        // `.clinerules`.
        "cline" => (folder(".cline/rules/autonomics.md", &[]), true, true),
        // Devin reads the folder's AGENTS.local.md as an always-on rule at `session/new` and
        // keeps it with the session (checked live on 3000.14.30821).
        "devin" => (folder("AGENTS.local.md", &[]), false, true),
        // CodeBuddy rebuilds its system prompt from the folder's CODEBUDDY.local.md at every
        // start, reopens included (checked live on 2.185.0).
        "codebuddy" => (folder("CODEBUDDY.local.md", &[]), true, true),
        // Copilot rebuilds them at every start from its instruction sources.
        "copilot" => (CopilotInstructionsFolder, true, false),
        // DSH mounts them afresh through a per-launch `--patch` plugin.
        "dsh" => (DshPatchPlugin, true, false),
        // Each launch passes them in its environment, and they build every request's system prompt.
        "kilo" => (InlineConfig("KILO_CONFIG_CONTENT"), true, false),
        "mimo-code" => (InlineConfig("MIMOCODE_CONFIG_CONTENT"), true, false),
        _ => return None,
    };
    Some(InstructionsDelivery {
        channel,
        each_start,
        in_workspace,
    })
}

/// The harness's display name, as Orca's `acpAgentName` gives it for the refusal below.
fn agent_name(preset: &str) -> &str {
    match preset {
        "grok" => "Grok",
        "antigravity" => "Antigravity",
        "opencode" | "opencode2" => "OpenCode",
        "omp" => "OMP",
        "aug" => "Auggie",
        "kiro" => "Kiro",
        "droid" => "Droid",
        "qoder-cn" => "Qoder",
        "cursor" => "Cursor",
        "hermes" => "Hermes",
        "kimi" => "Kimi",
        "goose" => "Goose",
        "gemini" => "Gemini",
        "qwen-code" => "Qwen Code",
        "cline" => "Cline",
        "devin" => "Devin",
        "codebuddy" => "CodeBuddy",
        "copilot" => "Copilot",
        "dsh" => "DSH",
        "kilo" => "Kilo",
        "mimo-code" => "MiMo",
        other => other,
    }
}

/// Delivers `input.text` to `preset` for one launch. Ports Orca `acpLaunchInstructions`.
///
/// `Ok(None)` for empty text, or for a harness with no channel. A channel that cannot take the
/// text — OpenCode 1.x, Kilo or MiMo Code with inline config a rewrite would lose, Copilot with a
/// comma in its folder's path — is an error, so the session never starts without its
/// instructions.
pub async fn deliver_instructions(
    preset: &str,
    input: InstructionsInput<'_>,
) -> Result<Option<InstructionsLaunch>> {
    if input.text.is_empty() {
        return Ok(None);
    }
    let Some(delivery) = instructions_delivery_for(preset) else {
        return Ok(None);
    };
    match launch_channel(preset, &delivery.channel, &input).await? {
        Some(launch) => Ok(Some(launch)),
        None => Err(AcpError::InvalidConfig(format!(
            "{} cannot take this chat's standing instructions, so it did not start",
            agent_name(preset)
        ))),
    }
}

/// Runs one channel (Orca `AcpInstructionsDelivery.launch` with its `file`, `folder` and
/// `emptyFolder` writers); `Ok(None)` where Orca's deliver function returns `null`.
async fn launch_channel(
    preset: &str,
    channel: &InstructionsChannel,
    input: &InstructionsInput<'_>,
) -> Result<Option<InstructionsLaunch>> {
    let files = InstructionFiles::new(input.data_dir, input.session_id);
    match channel {
        InstructionsChannel::MetaRules => Ok(Some(deliver_grok_instructions(input.text))),
        InstructionsChannel::MetaAntigravitySystemPrompt => {
            deliver_antigravity_instructions(input).await.map(Some)
        }
        InstructionsChannel::MetaKiroSteering => Ok(Some(deliver_kiro_instructions(input.text))),
        InstructionsChannel::AppendSystemPromptFileInline => {
            deliver_append_system_prompt_instructions(input.text, &files)
                .await
                .map(Some)
        }
        InstructionsChannel::AppendSystemPromptFile => {
            deliver_append_system_prompt_file_instructions(input.text, &files)
                .await
                .map(Some)
        }
        InstructionsChannel::InlineConfig(variable) => {
            inline_config_instructions(variable, input, &files).await
        }
        InstructionsChannel::OpenCode => deliver_open_code_instructions(input, &files).await,
        InstructionsChannel::CursorOpeningRule => Ok(Some(deliver_cursor_instructions())),
        InstructionsChannel::FolderContextFile { relative, env } => {
            deliver_folder_context_instructions(input, context_file_owner(preset), relative, env)
                .await
                .map(Some)
        }
        InstructionsChannel::CopilotInstructionsFolder => {
            deliver_copilot_instructions(input, &files).await
        }
        InstructionsChannel::DshPatchPlugin => {
            deliver_dsh_instructions(input.text, &files).await.map(Some)
        }
    }
}

/// The agent name a context file's first line names (Orca's `agentName` argument).
fn context_file_owner(preset: &str) -> &str {
    match preset {
        "hermes" => "Hermes",
        "kimi" => "Kimi",
        "goose" => "Goose",
        // The Gemini CLI and Antigravity share the file, so they share the name: the one
        // removes what the other left.
        "gemini" | "antigravity" => "Gemini",
        "qwen-code" => "Qwen Code",
        "cline" => "Cline",
        "devin" => "Devin",
        "codebuddy" => "CodeBuddy",
        other => other,
    }
}

/// Ports Orca `deliverGrokInstructions`.
fn deliver_grok_instructions(text: &str) -> InstructionsLaunch {
    InstructionsLaunch {
        session_meta: Some(object(json!({ "rules": text }))),
        ..Default::default()
    }
}

/// Ports Orca `deliverAntigravityInstructions`.
async fn deliver_antigravity_instructions(
    input: &InstructionsInput<'_>,
) -> Result<InstructionsLaunch> {
    // agy also reads the folder's GEMINI.md, where a bot that ran on Gemini CLI before moving to
    // Antigravity left Autonomics's copy of these instructions.
    let _ = remove_folder_context_file(input.cwd, "GEMINI.md", "Gemini").await;
    Ok(InstructionsLaunch {
        session_meta: Some(object(json!({
            "antigravity": { "systemPrompt": { "append": input.text } }
        }))),
        takes_session_meta: true,
        ..Default::default()
    })
}

/// Ports Orca `deliverKiroInstructions`. Kiro keeps steering sent on `session/new` with the
/// session, so a reopen keeps the preamble it began with.
fn deliver_kiro_instructions(text: &str) -> InstructionsLaunch {
    InstructionsLaunch {
        session_meta: Some(object(json!({
            "kiro": { "steering": [{ "name": "autonomics", "inclusion": "always", "content": text }] }
        }))),
        ..Default::default()
    }
}

/// Ports Orca `deliverAppendSystemPromptInstructions`: OMP and Auggie, both built on Pi, read
/// the file; a path keeps the text out of the process list and clear of argument-length limits.
async fn deliver_append_system_prompt_instructions(
    text: &str,
    files: &InstructionFiles<'_>,
) -> Result<InstructionsLaunch> {
    let file = files.file(text).await?;
    Ok(InstructionsLaunch {
        args: vec![format!("--append-system-prompt={}", file.display())],
        ..Default::default()
    })
}

/// Ports Orca `deliverAppendSystemPromptFileInstructions` (Droid and Qoder CN rebuild their
/// system prompt at every start from the file each launch passes).
async fn deliver_append_system_prompt_file_instructions(
    text: &str,
    files: &InstructionFiles<'_>,
) -> Result<InstructionsLaunch> {
    let file = files.file(text).await?;
    Ok(InstructionsLaunch {
        args: vec![
            "--append-system-prompt-file".to_owned(),
            file.display().to_string(),
        ],
        ..Default::default()
    })
}

/// Ports Orca `inlineConfigInstructions`: appended to the user's own inline instructions in
/// `variable`, never replacing them.
async fn inline_config_instructions(
    variable: &'static str,
    input: &InstructionsInput<'_>,
    files: &InstructionFiles<'_>,
) -> Result<Option<InstructionsLaunch>> {
    let file = files.file(input.text).await?;
    let content = with_inline_instructions_file(
        input.env.get(variable).map(String::as_str),
        &file.display().to_string(),
    );
    Ok(content.map(|content| InstructionsLaunch {
        env: [(variable.to_owned(), content)].into_iter().collect(),
        ..Default::default()
    }))
}

/// Ports Orca `deliverOpenCodeInstructions`: 1.x as its forks; 2.x ignores inline instructions,
/// so they follow the user's own global `AGENTS.md` in a config folder that links the rest of
/// theirs.
async fn deliver_open_code_instructions(
    input: &InstructionsInput<'_>,
    files: &InstructionFiles<'_>,
) -> Result<Option<InstructionsLaunch>> {
    if !open_code_takes_config_dir_instructions(input.version) {
        return inline_config_instructions("OPENCODE_CONFIG_CONTENT", input, files).await;
    }
    let config_dir = files.empty_folder().await?;
    let source = open_code_source_config_directory(input.env);
    let written = write_instructions_config_dir(&config_dir, source.as_deref(), input.text).await;
    if let Err(error) = written {
        remove_tree_keeping_link_targets(&config_dir).await;
        return Err(error);
    }
    Ok(Some(InstructionsLaunch {
        env: [(
            "OPENCODE_CONFIG_DIR".to_owned(),
            config_dir.display().to_string(),
        )]
        .into_iter()
        .collect(),
        release: vec![config_dir],
        ..Default::default()
    }))
}

/// Ports Orca `deliverCursorInstructions`: every `session/new` and `session/load` opens with
/// what [`cursor_opening_rule`] places, and removes it right after.
fn deliver_cursor_instructions() -> InstructionsLaunch {
    InstructionsLaunch {
        around_session_open: true,
        ..Default::default()
    }
}

/// Ports the eight `deliver*Instructions` that write a folder context file.
async fn deliver_folder_context_instructions(
    input: &InstructionsInput<'_>,
    owner: &str,
    relative: &'static str,
    env: &'static [(&'static str, &'static str)],
) -> Result<InstructionsLaunch> {
    let (path, written) = write_folder_context_file(input.cwd, relative, owner, input.text).await?;
    Ok(InstructionsLaunch {
        env: env
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        workspace_files: if written { vec![path] } else { Vec::new() },
        ..Default::default()
    })
}

/// Ports Orca `deliverCopilotInstructions`: Copilot rebuilds them at every start from its
/// instruction sources, so each launch passes the folder. Only an instructions file applies at
/// once: an `AGENTS.md` there counts as nested and loads on demand.
async fn deliver_copilot_instructions(
    input: &InstructionsInput<'_>,
    files: &InstructionFiles<'_>,
) -> Result<Option<InstructionsLaunch>> {
    let dir = files
        .folder(
            ".github/instructions/autonomics.instructions.md",
            &format!("---\napplyTo: \"**\"\n---\n{}\n", input.text),
        )
        .await?;
    let dir = dir.to_string_lossy().into_owned();
    // The list is comma-separated, so a folder with a comma in its path would silently go unread.
    if dir.contains(',') {
        return Ok(None);
    }
    let inherited = input
        .env
        .get("COPILOT_CUSTOM_INSTRUCTIONS_DIRS")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    let value = match inherited {
        Some(inherited) => format!("{inherited},{dir}"),
        None => dir,
    };
    Ok(Some(InstructionsLaunch {
        env: [("COPILOT_CUSTOM_INSTRUCTIONS_DIRS".to_owned(), value)]
            .into_iter()
            .collect(),
        ..Default::default()
    }))
}

/// Ports Orca `deliverDshInstructions`: DSH mounts standing instructions via a per-launch
/// Cordis `--patch` plugin without modifying workspace files; `interpolate: false` keeps
/// `{{...}}` text literal (checked live on 0.2.2-rc.5).
async fn deliver_dsh_instructions(
    text: &str,
    files: &InstructionFiles<'_>,
) -> Result<InstructionsLaunch> {
    let dir = files.empty_folder().await?;
    let patch_path = dir.join("autonomics-instructions.patch.json");
    let plugin_path = dir.join("autonomics-instructions.mjs");
    let plugin = format!(
        "export const inject = ['systemPrompt']\nexport function apply(ctx) {{\n  ctx.systemPrompt.section({{ name: 'autonomics-instructions', order: 900, text: {}, interpolate: false }})\n}}\n",
        serde_json::to_string(text).unwrap_or_else(|_| Value::String(String::new()).to_string())
    );
    let patch = json!([{ "insert": [{ "id": "autonomics-instructions", "name": plugin_path }] }]);
    if let Err(error) = write_private(&plugin_path, plugin.as_bytes()) {
        let _ = remove_recursive_force(&dir);
        return Err(storage_error(error, &plugin_path));
    }
    if let Err(error) = write_private(&patch_path, patch.to_string().as_bytes()) {
        let _ = remove_recursive_force(&dir);
        return Err(storage_error(error, &patch_path));
    }
    Ok(InstructionsLaunch {
        args: vec!["--patch".to_owned(), patch_path.display().to_string()],
        release: vec![dir],
        ..Default::default()
    })
}

/// Whether the Antigravity server appends `_meta.antigravity.systemPrompt.append` to its system
/// prompt: its `initialize` says so in `agentCapabilities._meta`, with `append` exactly `true`.
/// Ports Orca `antigravityTakesSystemPrompt`.
pub fn antigravity_takes_system_prompt(agent_capabilities_meta: Option<&Value>) -> bool {
    agent_capabilities_meta
        .is_some_and(|meta| meta["antigravity"]["systemPrompt"]["append"].as_bool() == Some(true))
}

/// Orca `withoutAntigravitySystemPrompt`: agy persists `session/new`'s `systemPrompt.append` in
/// its DB, so resending it on reopen duplicates it and busts Gemini's prefix cache (#53195).
/// Given `_meta` with an `antigravity` object that has a `systemPrompt`, returns it without that
/// key — without the `antigravity` object too once nothing else is left in it, and `None` once
/// nothing is left at all. Any other `_meta` is returned as it is.
pub fn without_antigravity_system_prompt(
    meta: Option<Map<String, Value>>,
) -> Option<Map<String, Value>> {
    let mut meta = meta?;
    let Some(antigravity) = meta.get_mut("antigravity") else {
        return Some(meta);
    };
    let Value::Object(antigravity) = antigravity else {
        return Some(meta);
    };
    if antigravity.remove("systemPrompt").is_none() {
        return Some(meta);
    }
    if !antigravity.is_empty() {
        return Some(meta);
    }
    meta.remove("antigravity");
    (!meta.is_empty()).then_some(meta)
}

/// The `_meta` for a session open: the object to send as `params._meta`, or `None` to send
/// none. Ports Orca `acpSessionOpenFields` for an instructions launch.
///
/// * A new session (`resume == false`) opens with the launch's [`InstructionsLaunch::session_meta`].
/// * A reopen (`resume == true`) sends none of it. The launch's meta is kept with the session: agy
///   persists `systemPrompt.append` (so resending it would duplicate it and bust Gemini's prefix
///   cache), and Grok and Kiro keep what they were given at `session/new`. Orca sends only a
///   launch's resume-only meta on a reopen, which no instruction channel has.
/// * `session_meta_supported == false` means the harness's `initialize` did not advertise what a
///   `takes_session_meta` launch needs; such a launch gets no meta (and, per
///   [`deliver_instructions`], never starts). A launch that does not need the advertisement, such
///   as Grok's, keeps its meta either way.
pub fn session_open_meta(
    launch: Option<&InstructionsLaunch>,
    resume: bool,
    session_meta_supported: bool,
) -> Option<Value> {
    let launch = launch?;
    if launch.takes_session_meta && !session_meta_supported {
        return None;
    }
    if resume {
        return None;
    }
    launch.session_meta.clone().map(Value::Object)
}

/// A JSON object as the map the launch carries.
fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const PREAMBLE: &str = "You are a research agent.\n\n## Skills\n- linked-project-a";

    struct Fixture {
        data: tempfile::TempDir,
        cwd: tempfile::TempDir,
        env: BTreeMap<String, String>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                data: tempfile::tempdir().unwrap(),
                cwd: tempfile::tempdir().unwrap(),
                env: BTreeMap::new(),
            }
        }

        fn input<'a>(
            &'a self,
            session_id: &'a str,
            text: &'a str,
            version: Option<&'a str>,
        ) -> InstructionsInput<'a> {
            InstructionsInput {
                session_id,
                text,
                env: &self.env,
                cwd: self.cwd.path(),
                version,
                data_dir: self.data.path(),
            }
        }

        async fn deliver(&self, preset: &str, text: &str) -> Result<Option<InstructionsLaunch>> {
            deliver_instructions(preset, self.input("chat-1", text, None)).await
        }

        /// The private file of this chat's instructions, as a preset's channel wrote it.
        fn instruction_file(&self) -> PathBuf {
            self.data
                .path()
                .join("acp-instructions")
                .join(format!("{}.md", session_file_name("chat-1")))
        }
    }

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names_of(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(path)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    /// The message a harness that cannot take the text refuses the session with.
    fn refusal(preset: &str) -> String {
        format!(
            "{} cannot take this chat's standing instructions, so it did not start",
            agent_name(preset)
        )
    }

    fn assert_refusal(error: &AcpError, preset: &str) {
        let AcpError::InvalidConfig(message) = error else {
            panic!("{preset}: not a refusal: {error:?}");
        };
        assert_eq!(message.as_str(), refusal(preset));
    }

    #[test]
    fn what_the_launch_holds_across_awaits_is_send() {
        fn assert_send<T: Send>() {}
        fn assert_sync<T: Sync>() {}
        assert_send::<InstructionsLaunch>();
        assert_sync::<InstructionsLaunch>();
        assert_send::<OpeningRuleGuard>();
        // The future the lead awaits to place Cursor's rule, too.
        fn holds<T: Send>(_: T) {}
        holds(cursor_opening_rule(Path::new("/"), ""));
    }

    #[test]
    fn every_preset_in_the_matrix_maps_to_its_channel() {
        use InstructionsChannel::*;
        let folder = |relative: &'static str, env: &'static [(&'static str, &'static str)]| {
            FolderContextFile { relative, env }
        };
        let table = [
            ("grok", MetaRules, false, false),
            ("antigravity", MetaAntigravitySystemPrompt, false, false),
            ("opencode", OpenCode, true, false),
            ("opencode2", OpenCode, true, false),
            ("omp", AppendSystemPromptFileInline, true, false),
            ("aug", AppendSystemPromptFileInline, true, false),
            ("kiro", MetaKiroSteering, false, false),
            ("droid", AppendSystemPromptFile, true, false),
            ("qoder-cn", AppendSystemPromptFile, true, false),
            ("cursor", CursorOpeningRule, true, false),
            ("hermes", folder(".hermes.md", &[]), false, true),
            ("kimi", folder(".kimi-code/AGENTS.md", &[]), false, true),
            ("goose", folder(".goosehints", &[]), true, true),
            (
                "gemini",
                folder("GEMINI.md", &[("GEMINI_CLI_TRUST_WORKSPACE", "true")]),
                true,
                true,
            ),
            ("qwen-code", folder("QWEN.md", &[]), true, true),
            (
                "cline",
                folder(".cline/rules/autonomics.md", &[]),
                true,
                true,
            ),
            ("devin", folder("AGENTS.local.md", &[]), false, true),
            ("codebuddy", folder("CODEBUDDY.local.md", &[]), true, true),
            ("copilot", CopilotInstructionsFolder, true, false),
            ("dsh", DshPatchPlugin, true, false),
            ("kilo", InlineConfig("KILO_CONFIG_CONTENT"), true, false),
            (
                "mimo-code",
                InlineConfig("MIMOCODE_CONFIG_CONTENT"),
                true,
                false,
            ),
        ];
        for (preset, channel, each_start, in_workspace) in table {
            assert_eq!(
                instructions_delivery_for(preset),
                Some(InstructionsDelivery {
                    channel,
                    each_start,
                    in_workspace,
                }),
                "{preset}"
            );
        }
        // Presets outside the matrix have no channel: their text goes in as prompt context.
        for preset in [
            "claude-code",
            "codex",
            "freehand",
            "pi",
            "amp",
            "qoder",
            "mistral-vibe",
            "muse",
            "minimax-code",
            "autohand",
            "command-code",
            "openclaw",
            "ante",
            "junie",
            "glm-acp-agent",
            "auggie",
            "mimo",
            "GROK",
            "",
        ] {
            assert_eq!(instructions_delivery_for(preset), None, "{preset}");
        }
    }

    #[tokio::test]
    async fn nothing_is_delivered_without_text_or_a_channel() {
        let fx = Fixture::new();
        assert_eq!(fx.deliver("grok", "").await.unwrap(), None);
        for preset in ["claude-code", "codex", "glm-acp-agent", "nope"] {
            assert_eq!(
                fx.deliver(preset, PREAMBLE).await.unwrap(),
                None,
                "{preset}"
            );
        }
        assert!(names_of(fx.data.path()).is_empty());
        assert!(names_of(fx.cwd.path()).is_empty());
    }

    #[tokio::test]
    async fn grok_and_kiro_open_a_new_session_with_their_meta() {
        let fx = Fixture::new();
        let grok = fx.deliver("grok", "rules text").await.unwrap().unwrap();
        assert_eq!(
            grok,
            InstructionsLaunch {
                session_meta: Some(map(json!({ "rules": "rules text" }))),
                ..Default::default()
            }
        );
        let kiro = fx.deliver("kiro", "steering text").await.unwrap().unwrap();
        assert_eq!(
            kiro,
            InstructionsLaunch {
                session_meta: Some(map(json!({
                    "kiro": { "steering": [{ "name": "autonomics", "inclusion": "always", "content": "steering text" }] }
                }))),
                ..Default::default()
            }
        );
        // Nothing was written for either.
        assert!(names_of(fx.data.path()).is_empty());
    }

    #[tokio::test]
    async fn antigravity_appends_its_system_prompt_and_clears_a_gemini_leftover() {
        let fx = Fixture::new();
        let gemini = fx.cwd.path().join("GEMINI.md");
        // A bot that ran on Gemini CLI before moving to Antigravity left Autonomics's copy there.
        write_folder_context_file(fx.cwd.path(), "GEMINI.md", "Gemini", "old preamble")
            .await
            .unwrap();
        let launch = fx.deliver("antigravity", PREAMBLE).await.unwrap().unwrap();
        assert!(gemini.symlink_metadata().is_err());
        assert_eq!(
            launch,
            InstructionsLaunch {
                session_meta: Some(map(
                    json!({ "antigravity": { "systemPrompt": { "append": PREAMBLE } } })
                )),
                takes_session_meta: true,
                ..Default::default()
            }
        );

        // A user's own GEMINI.md keeps their text, with the block gone.
        std::fs::write(&gemini, "My rules.\n").unwrap();
        write_folder_context_file(fx.cwd.path(), "GEMINI.md", "Gemini", "old preamble")
            .await
            .unwrap();
        fx.deliver("antigravity", PREAMBLE).await.unwrap();
        assert_eq!(std::fs::read_to_string(&gemini).unwrap(), "My rules.\n");
        // One that cannot be taken apart is no reason not to start.
        std::fs::remove_file(&gemini).unwrap();
        std::fs::create_dir(&gemini).unwrap();
        assert!(fx.deliver("antigravity", PREAMBLE).await.unwrap().is_some());
        assert!(gemini.is_dir());
    }

    #[tokio::test]
    async fn omp_auggie_droid_and_qoder_cn_pass_a_private_file() {
        let fx = Fixture::new();
        let file = fx.instruction_file();
        for preset in ["omp", "aug"] {
            let launch = fx.deliver(preset, PREAMBLE).await.unwrap().unwrap();
            assert_eq!(
                launch,
                InstructionsLaunch {
                    args: vec![format!("--append-system-prompt={}", file.display())],
                    ..Default::default()
                },
                "{preset}"
            );
        }
        for preset in ["droid", "qoder-cn"] {
            let launch = fx.deliver(preset, PREAMBLE).await.unwrap().unwrap();
            assert_eq!(
                launch,
                InstructionsLaunch {
                    args: vec![
                        "--append-system-prompt-file".to_owned(),
                        file.display().to_string()
                    ],
                    ..Default::default()
                },
                "{preset}"
            );
        }
        // The text is out of the process list, in a file only this host's user can read.
        assert_eq!(
            file.parent(),
            Some(fx.data.path().join("acp-instructions").as_path())
        );
        assert_eq!(
            file.file_name(),
            Some(OsStr::new(&format!("{}.md", session_file_name("chat-1"))))
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), PREAMBLE);
        assert_eq!(mode_of(&file), 0o600);
        assert_eq!(
            names_of(fx.data.path()),
            vec!["acp-instructions".to_string()]
        );
    }

    #[tokio::test]
    async fn kilo_and_mimo_append_to_the_users_inline_instructions() {
        let mut fx = Fixture::new();
        fx.env.insert(
            "KILO_CONFIG_CONTENT".to_owned(),
            r#"{"model":"x","instructions":["/u/own.md"]}"#.to_owned(),
        );
        let file = fx.instruction_file().display().to_string();
        // The user's own instructions first, then this chat's file.
        let inline = json!({ "model": "x", "instructions": ["/u/own.md", file] }).to_string();
        let kilo = fx.deliver("kilo", PREAMBLE).await.unwrap().unwrap();
        assert_eq!(
            kilo,
            InstructionsLaunch {
                env: [("KILO_CONFIG_CONTENT".to_owned(), inline)]
                    .into_iter()
                    .collect(),
                ..Default::default()
            }
        );
        // Empty content is an empty config.
        fx.env
            .insert("MIMOCODE_CONFIG_CONTENT".to_owned(), String::new());
        let mimo = fx.deliver("mimo-code", PREAMBLE).await.unwrap().unwrap();
        assert_eq!(mimo.env.len(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(&mimo.env["MIMOCODE_CONFIG_CONTENT"]).unwrap(),
            json!({ "instructions": [file] })
        );
        for launch in [&kilo, &mimo] {
            assert!(launch.args.is_empty());
            assert!(launch.release.is_empty());
            assert!(launch.session_meta.is_none());
        }
        assert_eq!(
            std::fs::read_to_string(fx.instruction_file()).unwrap(),
            PREAMBLE
        );
    }

    #[tokio::test]
    async fn an_inline_config_that_cannot_take_the_file_refuses_the_session() {
        for (preset, variable, content, version) in [
            (
                "kilo",
                "KILO_CONFIG_CONTENT",
                "// my notes\n{\"instructions\": []}",
                None,
            ),
            (
                "kilo",
                "KILO_CONFIG_CONTENT",
                "{\"instructions\": \"own.md\"}",
                None,
            ),
            ("kilo", "KILO_CONFIG_CONTENT", "[]", None),
            ("kilo", "KILO_CONFIG_CONTENT", "{ not json", None),
            (
                "mimo-code",
                "MIMOCODE_CONFIG_CONTENT",
                "{\"instructions\": null}",
                None,
            ),
            (
                "opencode",
                "OPENCODE_CONFIG_CONTENT",
                "{\"instructions\": 3}",
                Some("1.20.0"),
            ),
            (
                "opencode2",
                "OPENCODE_CONFIG_CONTENT",
                "/* c */ {}",
                Some("1.20.0"),
            ),
        ] {
            let mut fx = Fixture::new();
            fx.env.insert(variable.to_owned(), content.to_owned());
            let error = deliver_instructions(preset, fx.input("chat-1", PREAMBLE, version))
                .await
                .unwrap_err();
            assert_refusal(&error, preset);
            // The user's own content was not rewritten.
            assert_eq!(fx.env[variable], content);
        }
    }

    #[tokio::test]
    async fn opencode_1x_takes_the_inline_channel() {
        for version in [None, Some("1.18.31"), Some("1.999.9")] {
            let mut fx = Fixture::new();
            fx.env.insert(
                "OPENCODE_CONFIG_CONTENT".to_owned(),
                r#"{"instructions":["/u/own.md"],"model":"x"}"#.to_owned(),
            );
            let file = fx.instruction_file().display().to_string();
            for preset in ["opencode", "opencode2"] {
                let launch = deliver_instructions(preset, fx.input("chat-1", PREAMBLE, version))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&launch.env["OPENCODE_CONFIG_CONTENT"]).unwrap(),
                    json!({ "model": "x", "instructions": ["/u/own.md", file] }),
                    "{preset} {version:?}"
                );
                assert_eq!(launch.env.len(), 1);
                assert!(launch.args.is_empty());
                assert!(launch.release.is_empty());
                assert!(launch.session_meta.is_none());
            }
        }
    }

    #[tokio::test]
    async fn opencode_2x_gets_a_private_config_folder_linked_to_the_users_own() {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join(".config").join("opencode");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("AGENTS.md"), "User global instructions.\n").unwrap();
        std::fs::write(source.join("opencode.json"), "{\"autoupdate\":false}").unwrap();
        let mut fx = Fixture::new();
        fx.env
            .insert("HOME".to_owned(), home.path().display().to_string());
        let chat = session_file_name("chat-1");
        let mut folders = Vec::new();
        for preset in ["opencode", "opencode2"] {
            let launch = deliver_instructions(preset, fx.input("chat-1", PREAMBLE, Some("2.4.3")))
                .await
                .unwrap()
                .unwrap();
            let config_dir = PathBuf::from(&launch.env["OPENCODE_CONFIG_DIR"]);
            assert_eq!(launch.env.len(), 1);
            assert_eq!(
                config_dir.parent(),
                Some(fx.data.path().join("acp-instructions-folders").as_path())
            );
            assert!(
                config_dir
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&format!("{chat}-"))),
                "{}",
                config_dir.display()
            );
            // The user's own global instructions, then the text.
            assert_eq!(
                std::fs::read_to_string(config_dir.join("AGENTS.md")).unwrap(),
                format!("User global instructions.\n\n{PREAMBLE}\n")
            );
            // Links to the rest of the user's own config.
            assert_eq!(
                std::fs::read_link(config_dir.join("opencode.json")).unwrap(),
                source.join("opencode.json")
            );
            assert_eq!(launch.args, Vec::<String>::new());
            assert!(launch.session_meta.is_none());
            assert_eq!(launch.release, vec![config_dir.clone()]);
            folders.push(config_dir);
        }
        // A new folder per launch.
        assert_ne!(folders[0], folders[1]);
        // Release takes the folders, never the user's files they link to.
        for folder in &folders {
            remove_tree_keeping_link_targets(folder).await;
            assert!(folder.symlink_metadata().is_err());
        }
        assert_eq!(
            names_of(&fx.data.path().join("acp-instructions-folders")).len(),
            0
        );
        assert_eq!(
            std::fs::read_to_string(source.join("AGENTS.md")).unwrap(),
            "User global instructions.\n"
        );
        assert_eq!(
            std::fs::read_to_string(source.join("opencode.json")).unwrap(),
            "{\"autoupdate\":false}"
        );

        // The user's own OPENCODE_CONFIG_DIR is the source.
        let own = tempfile::tempdir().unwrap();
        std::fs::write(own.path().join("AGENTS.md"), "From my own folder.\n").unwrap();
        fx.env.insert(
            "OPENCODE_CONFIG_DIR".to_owned(),
            own.path().display().to_string(),
        );
        let launch = deliver_instructions("opencode2", fx.input("chat-1", PREAMBLE, Some("2.0.0")))
            .await
            .unwrap()
            .unwrap();
        let config_dir = PathBuf::from(&launch.env["OPENCODE_CONFIG_DIR"]);
        assert_eq!(
            std::fs::read_to_string(config_dir.join("AGENTS.md")).unwrap(),
            format!("From my own folder.\n\n{PREAMBLE}\n")
        );
        launch.release().await;
        assert!(!config_dir.exists());
        assert!(own.path().join("AGENTS.md").is_file());
    }

    #[tokio::test]
    async fn copilot_gets_a_private_instructions_folder_comma_appended() {
        let mut fx = Fixture::new();
        let dir = fx
            .data
            .path()
            .join("acp-instructions")
            .join(session_file_name("chat-1"));
        let launch = fx.deliver("copilot", PREAMBLE).await.unwrap().unwrap();
        assert_eq!(
            launch,
            InstructionsLaunch {
                env: [(
                    "COPILOT_CUSTOM_INSTRUCTIONS_DIRS".to_owned(),
                    dir.display().to_string()
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            }
        );
        let file = dir
            .join(".github")
            .join("instructions")
            .join("autonomics.instructions.md");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("---\napplyTo: \"**\"\n---\n{PREAMBLE}\n")
        );
        assert_eq!(mode_of(&file), 0o600);

        // An inherited list is kept, and the folder comma-appended to it.
        fx.env.insert(
            "COPILOT_CUSTOM_INSTRUCTIONS_DIRS".to_owned(),
            " /inherited/one ".to_owned(),
        );
        let launch = fx.deliver("copilot", PREAMBLE).await.unwrap().unwrap();
        assert_eq!(
            launch.env["COPILOT_CUSTOM_INSTRUCTIONS_DIRS"],
            format!("/inherited/one,{}", dir.display())
        );
        assert!(launch.args.is_empty() && launch.release.is_empty());
    }

    #[tokio::test]
    async fn copilot_cannot_take_a_folder_whose_path_has_a_comma() {
        let root = tempfile::tempdir().unwrap();
        let with_comma = root.path().join("with,comma");
        std::fs::create_dir_all(&with_comma).unwrap();
        let fx = Fixture {
            data: tempfile::tempdir_in(&with_comma).unwrap(),
            cwd: tempfile::tempdir().unwrap(),
            env: BTreeMap::new(),
        };
        assert!(fx.data.path().to_string_lossy().contains(','));
        let error = fx.deliver("copilot", PREAMBLE).await.unwrap_err();
        assert_refusal(&error, "copilot");
        // Nothing was passed through the environment that would silently go unread.
        assert!(fx.env.is_empty());
    }

    #[tokio::test]
    async fn dsh_mounts_a_patch_plugin_that_keeps_the_text_literal() {
        let fx = Fixture::new();
        let text = "Line \"quoted\" `code` ${x}\nnext \\ slash\ttab <!-- a -->";
        let launch = fx.deliver("dsh", text).await.unwrap().unwrap();
        assert_eq!(launch.args.len(), 2);
        assert_eq!(launch.args[0], "--patch");
        let patch_path = PathBuf::from(&launch.args[1]);
        let dir = patch_path.parent().unwrap();
        assert_eq!(
            dir.parent(),
            Some(fx.data.path().join("acp-instructions-folders").as_path())
        );
        let plugin_path = dir.join("autonomics-instructions.mjs");
        assert_eq!(patch_path, dir.join("autonomics-instructions.patch.json"));
        assert_eq!(
            names_of(dir),
            vec![
                "autonomics-instructions.mjs",
                "autonomics-instructions.patch.json"
            ]
        );
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(&patch_path).unwrap()).unwrap(),
            json!([{ "insert": [{ "id": "autonomics-instructions", "name": plugin_path }] }])
        );
        let plugin = std::fs::read_to_string(&plugin_path).unwrap();
        let literal = plugin
            .strip_prefix("export const inject = ['systemPrompt']\nexport function apply(ctx) {\n  ctx.systemPrompt.section({ name: 'autonomics-instructions', order: 900, text: ")
            .unwrap();
        let literal = literal
            .strip_suffix(", interpolate: false })\n}\n")
            .unwrap();
        // The text is one JSON string literal that round-trips exactly.
        assert_eq!(serde_json::from_str::<String>(literal).unwrap(), text);
        assert_eq!(
            plugin,
            format!(
                "export const inject = ['systemPrompt']\nexport function apply(ctx) {{\n  ctx.systemPrompt.section({{ name: 'autonomics-instructions', order: 900, text: {}, interpolate: false }})\n}}\n",
                serde_json::to_string(text).unwrap()
            )
        );
        assert_eq!(mode_of(&plugin_path), 0o600);
        assert_eq!(mode_of(&patch_path), 0o600);
        assert_eq!(launch.release, vec![dir.to_path_buf()]);
        assert!(launch.session_meta.is_none());
        // Released with the child: the folder goes whole.
        launch.release().await;
        assert!(dir.symlink_metadata().is_err());
        assert!(names_of(&fx.data.path().join("acp-instructions-folders")).is_empty());
    }

    #[tokio::test]
    async fn cursor_takes_its_rule_only_around_the_session_open() {
        let fx = Fixture::new();
        let launch = fx.deliver("cursor", PREAMBLE).await.unwrap().unwrap();
        assert_eq!(
            launch,
            InstructionsLaunch {
                around_session_open: true,
                ..Default::default()
            }
        );
        // Nothing is placed until the open, and nothing is left after it.
        assert!(names_of(fx.cwd.path()).is_empty());
        assert!(names_of(fx.data.path()).is_empty());
        let guard = cursor_opening_rule(fx.cwd.path(), PREAMBLE).await.unwrap();
        let rule = std::fs::read_to_string(&guard.path).unwrap();
        assert!(rule.starts_with("---\ndescription: Autonomics standing instructions for this chat\nalwaysApply: true\n---\n"));
        assert!(rule.ends_with(&format!("{PREAMBLE}\n")));
        guard.undo().await;
        assert!(names_of(fx.cwd.path()).is_empty());
    }

    #[tokio::test]
    async fn folder_context_harnesses_get_their_file_and_its_environment() {
        let fx = Fixture::new();
        for (preset, relative, owner, env) in [
            ("hermes", ".hermes.md", "Hermes", vec![]),
            ("kimi", ".kimi-code/AGENTS.md", "Kimi", vec![]),
            ("goose", ".goosehints", "Goose", vec![]),
            (
                "gemini",
                "GEMINI.md",
                "Gemini",
                vec![("GEMINI_CLI_TRUST_WORKSPACE", "true")],
            ),
            ("qwen-code", "QWEN.md", "Qwen Code", vec![]),
            ("cline", ".cline/rules/autonomics.md", "Cline", vec![]),
            ("devin", "AGENTS.local.md", "Devin", vec![]),
            ("codebuddy", "CODEBUDDY.local.md", "CodeBuddy", vec![]),
        ] {
            let cwd = fx.cwd.path().join(preset);
            std::fs::create_dir_all(&cwd).unwrap();
            let launch = deliver_instructions(
                preset,
                InstructionsInput {
                    cwd: &cwd,
                    ..fx.input("chat-1", PREAMBLE, None)
                },
            )
            .await
            .unwrap()
            .unwrap();
            let path = cwd.join(relative);
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!(
                    "<!-- Autonomics writes this file for {owner} chats in this folder; edits are replaced. -->\n\n{PREAMBLE}\n"
                ),
                "{preset}"
            );
            assert_eq!(mode_of(&path), 0o600, "{preset}");
            assert_eq!(
                launch,
                InstructionsLaunch {
                    env: env
                        .iter()
                        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                        .collect(),
                    workspace_files: vec![path],
                    ..Default::default()
                },
                "{preset}"
            );
        }
        // Nothing of these went under the data dir.
        assert!(names_of(fx.data.path()).is_empty());
    }

    #[tokio::test]
    async fn a_kept_with_session_launch_sends_its_meta_to_a_new_session_only() {
        let fx = Fixture::new();
        let antigravity = fx.deliver("antigravity", PREAMBLE).await.unwrap().unwrap();
        // A new session's `_meta` carries exactly the text.
        assert_eq!(
            session_open_meta(Some(&antigravity), false, true),
            Some(json!({ "antigravity": { "systemPrompt": { "append": PREAMBLE } } }))
        );
        // agy persists it, so a reopen sends none.
        assert_eq!(session_open_meta(Some(&antigravity), true, true), None);
        // Not advertised: none, and the lead must refuse to start.
        assert_eq!(session_open_meta(Some(&antigravity), false, false), None);
        assert_eq!(session_open_meta(Some(&antigravity), true, false), None);

        // Grok and Kiro keep theirs with the session too; neither needs the advertisement.
        let grok = fx.deliver("grok", "rules").await.unwrap().unwrap();
        assert_eq!(
            session_open_meta(Some(&grok), false, true),
            Some(json!({ "rules": "rules" }))
        );
        assert_eq!(
            session_open_meta(Some(&grok), false, false),
            Some(json!({ "rules": "rules" }))
        );
        assert_eq!(session_open_meta(Some(&grok), true, true), None);
        let kiro = fx.deliver("kiro", "steer").await.unwrap().unwrap();
        assert_eq!(
            session_open_meta(Some(&kiro), false, true),
            Some(
                json!({ "kiro": { "steering": [{ "name": "autonomics", "inclusion": "always", "content": "steer" }] } })
            )
        );
        assert_eq!(session_open_meta(Some(&kiro), true, true), None);

        // A launch without meta has none to send.
        let omp = fx.deliver("omp", PREAMBLE).await.unwrap().unwrap();
        assert_eq!(session_open_meta(Some(&omp), false, true), None);
        assert_eq!(session_open_meta(None, false, true), None);
        assert_eq!(session_open_meta(None, true, false), None);
    }

    #[test]
    fn antigravity_advertises_its_appended_prompt_exactly() {
        let takes = |meta: Value| antigravity_takes_system_prompt(Some(&meta));
        assert!(takes(
            json!({ "antigravity": { "systemPrompt": { "append": true } } })
        ));
        // Sibling keys, of the capability object or of Antigravity's, are fine.
        assert!(takes(
            json!({ "antigravity": { "systemPrompt": { "append": true }, "other": 1 }, "x": {} })
        ));
        assert!(!takes(json!({})));
        assert!(!takes(json!({ "antigravity": {} })));
        assert!(!takes(json!({ "antigravity": { "systemPrompt": {} } })));
        assert!(!takes(
            json!({ "antigravity": { "systemPrompt": { "append": "true" } } })
        ));
        assert!(!takes(
            json!({ "antigravity": { "systemPrompt": { "append": 1 } } })
        ));
        assert!(!takes(
            json!({ "antigravity": { "systemPrompt": { "append": false } } })
        ));
        assert!(!takes(json!(null)));
        assert!(!takes(json!([])));
        assert!(!antigravity_takes_system_prompt(None));
    }

    #[test]
    fn an_appended_prompt_is_dropped_from_meta_on_a_reopen() {
        let meta = |value: Value| Some(map(value));
        // The rest of Antigravity's object stays.
        assert_eq!(
            without_antigravity_system_prompt(meta(json!({
                "extra": 1,
                "antigravity": { "systemPrompt": { "append": "HOST" }, "disabledTools": ["t1"] }
            }))),
            meta(json!({ "extra": 1, "antigravity": { "disabledTools": ["t1"] } }))
        );
        // An object left empty goes, and an empty meta with it.
        assert_eq!(
            without_antigravity_system_prompt(meta(
                json!({ "antigravity": { "systemPrompt": { "append": "HOST" } } })
            )),
            None
        );
        // Meta without an Antigravity system prompt is returned as it is.
        assert_eq!(
            without_antigravity_system_prompt(meta(json!({ "rules": "r" }))),
            meta(json!({ "rules": "r" }))
        );
        assert_eq!(
            without_antigravity_system_prompt(meta(json!({ "antigravity": { "other": true } }))),
            meta(json!({ "antigravity": { "other": true } }))
        );
        assert_eq!(without_antigravity_system_prompt(None), None);
    }
}
