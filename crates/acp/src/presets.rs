//! Built-in external ACP harness presets and local executable detection.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::types::HarnessPreset;

struct PresetSpec {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    command: &'static str,
    args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    env_remove: &'static [&'static str],
}

const PRESETS: &[PresetSpec] = &[
    PresetSpec {
        id: "claude-code",
        name: "Claude Code (ACP)",
        description: "Official Claude Agent ACP adapter (`claude-agent-acp`) speaking ACP v1.",
        command: "claude-agent-acp",
        args: &[],
        env: &[("CLAUDE_AGENT_ACP_PROTOCOL", "v1")],
        env_remove: &["CLAUDECODE"],
    },
    PresetSpec {
        id: "codex",
        name: "Codex (ACP)",
        description: "OpenAI Codex CLI via the ACP bridge (`codex-acp`).",
        command: "codex-acp",
        args: &[],
        env: &[],
        env_remove: &[],
    },
    PresetSpec {
        id: "dsh",
        name: "DeepSeek Harness (dsh)",
        description: "DeepSeek CLI harness running in ACP stdio profile mode.",
        command: "dsh",
        args: &["--profile", "acp"],
        env: &[],
        env_remove: &["DSH_PERMISSION_MODE"],
    },
    PresetSpec {
        id: "opencode",
        name: "OpenCode (ACP)",
        description: "OpenCode agent running its built-in ACP stdio server.",
        command: "opencode",
        args: &["acp"],
        env: &[],
        env_remove: &[],
    },
    PresetSpec {
        id: "gemini",
        name: "Gemini CLI (ACP)",
        description: "Google Gemini CLI running with experimental ACP mode.",
        command: "gemini",
        args: &["--experimental-acp"],
        env: &[],
        env_remove: &[],
    },
];

/// Return the curated preset list enriched with live PATH detection.
pub fn builtin_presets() -> Vec<HarnessPreset> {
    PRESETS
        .iter()
        .map(|spec| {
            let resolved = resolve_executable(spec.command);
            HarnessPreset {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                description: spec.description.to_string(),
                command: spec.command.to_string(),
                args: spec.args.iter().map(|s| (*s).to_string()).collect(),
                env: spec
                    .env
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect::<BTreeMap<_, _>>(),
                env_remove: spec.env_remove.iter().map(|s| (*s).to_string()).collect(),
                detected: resolved.is_some(),
                resolved_path: resolved.map(|p| p.display().to_string()),
            }
        })
        .collect()
}

/// Check whether `command` points to an executable file directly or via `PATH`.
pub fn resolve_executable(command: &str) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    if path.components().count() > 1 || path.is_absolute() {
        return is_executable_file(path).then(|| path.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(trimmed);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && (meta.permissions().mode() & 0o111 != 0),
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_unique_ids_and_non_empty_commands() {
        let presets = builtin_presets();
        assert!(presets.len() >= 5);
        let mut ids = std::collections::HashSet::new();
        for preset in &presets {
            assert!(ids.insert(preset.id.as_str()));
            assert!(!preset.command.is_empty());
        }
    }

    #[test]
    fn resolve_executable_finds_sh_and_rejects_missing() {
        #[cfg(unix)]
        assert!(resolve_executable("sh").is_some());
        assert!(resolve_executable("nonexistent-binary-acp-xyz-99999").is_none());
        assert!(resolve_executable("   ").is_none());
    }
}
