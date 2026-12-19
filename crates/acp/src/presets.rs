//! Complete catalog of built-in external ACP harnesses modeled after Orca's
//! ACP launch registry (`stablyai/orca`) and the official ACP Registry.
//!
//! Covers all 37 ACP-capable harnesses across Flagship, Coding, and Ecosystem
//! tiers, including:
//! - Exact CLI flags, environment variables, and env-scrub rules verified by Orca.
//! - Per-harness extra install directory scanning (`~/.opencode/bin`,
//!   `~/.kimi-code/bin`, `~/.kilo/bin`, `~/.mimocode/bin`, `~/.grok/bin`,
//!   `~/.hermes/bin`, `~/.qoder-cn/bin`, `~/.local/bin`, `/usr/local/bin`).
//! - Automatic `npx`/`uvx` fallback runner detection when a native adapter
//!   binary is not installed globally.
//! - Per-harness ACP permission-mode wire mapping (`PermissionWireMap`) so
//!   server-enforced modes (Copilot `allow_all`, Droid autonomy, Goose, Kimi,
//!   Qwen, Devin, CodeBuddy, Hermes, Antigravity) stay aligned with Autonomics's
//!   permission policy.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::types::{
    AuthMethodView, HarnessInput, HarnessPreset, PermissionMode, PresetAvailability, PresetCategory,
};

/// Wire-level permission mode synchronization rule for harnesses that enforce
/// their own server-side permission config option or mode.
#[derive(Debug, Clone, Copy)]
pub struct PermissionWireMap {
    /// Preferred config option category (`"permissions"` or `"mode"`).
    pub category: &'static str,
    /// Explicit config option ID (e.g. `"allow_all"` for Copilot).
    pub config_id: Option<&'static str>,
    pub ask: &'static str,
    pub auto_allow_workspace: &'static str,
    pub auto_allow_all: &'static str,
}

impl PermissionWireMap {
    pub fn value_for(&self, mode: PermissionMode) -> &'static str {
        match mode {
            PermissionMode::Ask => self.ask,
            PermissionMode::AutoAllowWorkspace => self.auto_allow_workspace,
            PermissionMode::AutoAllowAll => self.auto_allow_all,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PresetSpec {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    category: PresetCategory,
    command: &'static str,
    command_aliases: &'static [&'static str],
    args: &'static [&'static str],
    /// Optional host CLI to check for adapter presets (e.g. `claude` for
    /// `claude-agent-acp`, `codex` for `codex-acp`, `pi` for `pi-acp`).
    host_cli: Option<&'static str>,
    /// Fallback runner when the native executable is absent (e.g. `npx`).
    fallback_command: Option<&'static str>,
    fallback_args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    env_remove: &'static [&'static str],
    /// Home-relative directories (e.g. `".opencode/bin"`) searched after `PATH`.
    home_bin_dirs: &'static [&'static str],
    install_hint: Option<&'static str>,
    permission_wire: Option<PermissionWireMap>,
}

const PRESETS: &[PresetSpec] = &[
    // ── Flagship harnesses ───────────────────────────────────────────
    PresetSpec {
        id: "claude-code",
        name: "Claude Code",
        description: "Anthropic Claude Code via official ACP adapter (`claude-agent-acp`).",
        category: PresetCategory::Flagship,
        command: "claude-agent-acp",
        command_aliases: &[],
        args: &[],
        host_cli: Some("claude"),
        fallback_command: Some("npx"),
        fallback_args: &[],
        env: &[("CLAUDE_AGENT_ACP_PROTOCOL", "v1")],
        env_remove: &["CLAUDECODE"],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @agentclientprotocol/claude-agent-acp"),
        permission_wire: None,
    },
    PresetSpec {
        id: "codex",
        name: "Codex",
        description: "OpenAI Codex CLI via official ACP adapter (`codex-acp`).",
        category: PresetCategory::Flagship,
        command: "codex-acp",
        command_aliases: &[],
        args: &[],
        host_cli: Some("codex"),
        fallback_command: Some("npx"),
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @agentclientprotocol/codex-acp"),
        permission_wire: None,
    },
    PresetSpec {
        id: "gemini",
        name: "Gemini CLI",
        description: "Google's official Gemini CLI in native ACP mode (`gemini --acp`).",
        category: PresetCategory::Flagship,
        command: "gemini",
        command_aliases: &[],
        args: &["--acp", "--approval-mode", "default"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &[
            "-y",
            "@google/gemini-cli",
            "--acp",
            "--approval-mode",
            "default",
        ],
        env: &[("NO_BROWSER", "true")],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @google/gemini-cli"),
        permission_wire: None,
    },
    PresetSpec {
        id: "opencode",
        name: "OpenCode",
        description: "Open-source coding agent speaking native ACP (`opencode acp`).",
        category: PresetCategory::Flagship,
        command: "opencode",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[
            ("OPENCODE_CLIENT", "acp"),
            ("OPENCODE_ENABLE_QUESTION_TOOL", "false"),
        ],
        env_remove: &[],
        home_bin_dirs: &[".opencode/bin", ".local/bin"],
        install_hint: Some("curl -fsSL https://opencode.ai/install | bash"),
        permission_wire: None,
    },
    PresetSpec {
        id: "opencode2",
        name: "OpenCode 2",
        description: "OpenCode 2.x release line (`opencode2 acp`).",
        category: PresetCategory::Flagship,
        command: "opencode2",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[
            ("OPENCODE_CLIENT", "acp"),
            ("OPENCODE_ENABLE_QUESTION_TOOL", "false"),
        ],
        env_remove: &[],
        home_bin_dirs: &[".opencode/bin", ".local/bin"],
        install_hint: Some("Install OpenCode 2.x"),
        permission_wire: None,
    },
    PresetSpec {
        id: "grok",
        name: "Grok Build",
        description: "xAI's Grok Build CLI speaking ACP stdio (`grok agent stdio`).",
        category: PresetCategory::Flagship,
        command: "grok",
        command_aliases: &[],
        args: &["agent", "stdio"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@xai-official/grok", "agent", "stdio"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".grok/bin", ".local/bin"],
        install_hint: Some("npm i -g @xai-official/grok"),
        permission_wire: None,
    },
    PresetSpec {
        id: "cursor",
        name: "Cursor",
        description: "Cursor CLI coding agent in native ACP mode (`cursor-agent acp`).",
        category: PresetCategory::Flagship,
        command: "cursor-agent",
        command_aliases: &[],
        args: &["--disable-auto-update", "acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("curl https://cursor.com/install -fsS | bash"),
        permission_wire: None,
    },
    PresetSpec {
        id: "copilot",
        name: "GitHub Copilot",
        description: "GitHub Copilot CLI in ACP mode (`copilot --acp`, >=1.0.88).",
        category: PresetCategory::Flagship,
        command: "copilot",
        command_aliases: &[],
        args: &["--acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@github/copilot", "--acp"],
        env: &[],
        env_remove: &["COPILOT_ALLOW_ALL", "COPILOT_ASSISTED_APPROVAL"],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @github/copilot"),
        permission_wire: Some(PermissionWireMap {
            category: "permissions",
            config_id: Some("allow_all"),
            ask: "off",
            auto_allow_workspace: "auto",
            auto_allow_all: "on",
        }),
    },
    PresetSpec {
        id: "antigravity",
        name: "Google Antigravity",
        description: "Google Antigravity CLI (`agy acp`) with Google OAuth / API key / ADC auth.",
        category: PresetCategory::Flagship,
        command: "agy",
        command_aliases: &["antigravity"],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Google Antigravity CLI (`agy`)"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "default",
            auto_allow_workspace: "accept-edits",
            auto_allow_all: "auto",
        }),
    },
    PresetSpec {
        id: "dsh",
        name: "DeepSeek Harness (dsh)",
        description: "DeepSeek CLI harness running in ACP stdio profile (`dsh --profile acp`).",
        category: PresetCategory::Flagship,
        command: "dsh",
        command_aliases: &[],
        args: &["--profile", "acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@deepseek-ai/dsh", "--profile", "acp"],
        env: &[],
        env_remove: &["DSH_PERMISSION_MODE"],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @deepseek-ai/dsh"),
        permission_wire: None,
    },
    // ── Coding harnesses (all remaining Orca ACP agents + adapters) ──
    PresetSpec {
        id: "kimi",
        name: "Kimi Code",
        description: "Moonshot AI's Kimi Code agent in native ACP mode (`kimi acp`).",
        category: PresetCategory::Coding,
        command: "kimi",
        command_aliases: &["kimi-code"],
        args: &["acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@moonshot-ai/kimi-code", "acp"],
        env: &[("KIMI_CODE_NO_AUTO_UPDATE", "1")],
        env_remove: &[],
        home_bin_dirs: &[".kimi-code/bin", ".local/bin"],
        install_hint: Some("npm i -g @moonshot-ai/kimi-code"),
        // Kimi's ACP wire values swap yolo/auto: `yolo` still asks on risky
        // commands, while `auto` never asks (verified from Orca).
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "default",
            auto_allow_workspace: "yolo",
            auto_allow_all: "auto",
        }),
    },
    PresetSpec {
        id: "qwen-code",
        name: "Qwen Code",
        description: "Alibaba's Qwen Code CLI speaking native ACP (`qwen --acp`).",
        category: PresetCategory::Coding,
        command: "qwen",
        command_aliases: &["qwen-code"],
        args: &["--acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@qwen-code/qwen-code", "--acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @qwen-code/qwen-code"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "default",
            auto_allow_workspace: "auto-edit",
            auto_allow_all: "yolo",
        }),
    },
    PresetSpec {
        id: "kiro",
        name: "Kiro CLI",
        description: "Kiro coding agent v3 engine over ACP (`kiro-cli acp --agent-engine v3`).",
        category: PresetCategory::Coding,
        command: "kiro-cli",
        command_aliases: &[],
        args: &["acp", "--agent-engine", "v3", "--auth-method", "cli"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Kiro CLI >= 3.1.0 (`kiro-cli`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "droid",
        name: "Factory Droid",
        description: "Factory AI Droid CLI in ACP output mode (`droid exec --output-format acp`).",
        category: PresetCategory::Coding,
        command: "droid",
        command_aliases: &[],
        args: &["exec", "--output-format", "acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "droid", "exec", "--output-format", "acp"],
        env: &[
            ("DROID_DISABLE_AUTO_UPDATE", "true"),
            ("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
        ],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Factory Droid CLI >= 0.236.0"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "normal",
            auto_allow_workspace: "auto-medium",
            auto_allow_all: "auto-high",
        }),
    },
    PresetSpec {
        id: "devin",
        name: "Devin CLI",
        description: "Cognition Devin CLI in-process ACP server (`devin acp`).",
        category: PresetCategory::Coding,
        command: "devin",
        command_aliases: &[],
        args: &["acp", "--process-model", "in-process"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Devin CLI (`devin`)"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "ask",
            auto_allow_workspace: "accept-edits",
            auto_allow_all: "bypass",
        }),
    },
    PresetSpec {
        id: "cline",
        name: "Cline",
        description: "Cline autonomous coding CLI in local ACP mode (`cline --acp`).",
        category: PresetCategory::Coding,
        command: "cline",
        command_aliases: &[],
        args: &["--acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "cline", "--acp"],
        env: &[("CLINE_SESSION_BACKEND_MODE", "local")],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g cline"),
        permission_wire: None,
    },
    PresetSpec {
        id: "goose",
        name: "Goose",
        description: "Block's open-source extensible automation agent (`goose acp`).",
        category: PresetCategory::Coding,
        command: "goose",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Goose CLI >= 1.42.0"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "approve",
            auto_allow_workspace: "smart_approve",
            auto_allow_all: "auto",
        }),
    },
    PresetSpec {
        id: "aug",
        name: "Auggie CLI",
        description: "Augment Code's Auggie agent (`auggie --acp`, >=1.2.0).",
        category: PresetCategory::Coding,
        command: "auggie",
        command_aliases: &[],
        args: &["--acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@augmentcode/auggie", "--acp"],
        env: &[("AUGMENT_DISABLE_AUTO_UPDATE", "1")],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @augmentcode/auggie"),
        permission_wire: None,
    },
    PresetSpec {
        id: "hermes",
        name: "Hermes Agent",
        description: "Hermes coding & research agent over ACP (`hermes acp`, >=0.23.0).",
        category: PresetCategory::Coding,
        command: "hermes",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin", ".hermes/bin"],
        install_hint: Some("Install Hermes Agent >= 0.23.0"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "ask",
            auto_allow_workspace: "workspace_session",
            auto_allow_all: "session",
        }),
    },
    PresetSpec {
        id: "omp",
        name: "OMP (oh-my-pi)",
        description: "OMP agent from omp.sh speaking native ACP (`omp acp`).",
        category: PresetCategory::Coding,
        command: "omp",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[("PI_NO_PTY", "1")],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install OMP >= 17.0.5"),
        permission_wire: None,
    },
    PresetSpec {
        id: "pi",
        name: "Pi ACP",
        description: "Pi coding agent (`pi.dev`) via official `pi-acp` adapter.",
        category: PresetCategory::Coding,
        command: "pi-acp",
        command_aliases: &[],
        args: &[],
        host_cli: Some("pi"),
        fallback_command: Some("npx"),
        fallback_args: &["-y", "pi-acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g pi-acp"),
        permission_wire: None,
    },
    PresetSpec {
        id: "amp",
        name: "Amp",
        description: "Amp frontier coding agent via `amp-acp` wrapper.",
        category: PresetCategory::Coding,
        command: "amp-acp",
        command_aliases: &[],
        args: &[],
        host_cli: Some("amp"),
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install amp-acp from github.com/tao12345666333/amp-acp"),
        permission_wire: None,
    },
    PresetSpec {
        id: "kilo",
        name: "Kilocode",
        description: "Open-source Kilocode agent (`kilo acp`).",
        category: PresetCategory::Coding,
        command: "kilo",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@kilocode/cli", "acp"],
        env: &[("KILO_ENABLE_QUESTION_TOOL", "false")],
        env_remove: &[],
        home_bin_dirs: &[".kilo/bin", ".local/bin"],
        install_hint: Some("npm i -g @kilocode/cli"),
        permission_wire: None,
    },
    PresetSpec {
        id: "mimo-code",
        name: "MiMo Code",
        description: "MiMo Code CLI speaking ACP (`mimo acp`).",
        category: PresetCategory::Coding,
        command: "mimo",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@mimo-ai/cli", "acp"],
        env: &[("MIMOCODE_ENABLE_QUESTION_TOOL", "false")],
        env_remove: &[],
        home_bin_dirs: &[".mimocode/bin", ".local/bin"],
        install_hint: Some("Install MiMo Code CLI (`mimo`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "codebuddy",
        name: "CodeBuddy",
        description: "Tencent Cloud CodeBuddy CLI in ACP mode (`codebuddy --acp`).",
        category: PresetCategory::Coding,
        command: "codebuddy",
        command_aliases: &[],
        args: &["--acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@tencent-ai/codebuddy-code", "--acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @tencent-ai/codebuddy-code"),
        permission_wire: Some(PermissionWireMap {
            category: "mode",
            config_id: None,
            ask: "default",
            auto_allow_workspace: "acceptEdits",
            auto_allow_all: "fullAccess",
        }),
    },
    PresetSpec {
        id: "qoder",
        name: "Qoder CLI",
        description: "Qoder agentic coding CLI (`qodercli --acp`).",
        category: PresetCategory::Coding,
        command: "qodercli",
        command_aliases: &["qoder"],
        args: &["--acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@qoder-ai/qodercli", "--acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @qoder-ai/qodercli"),
        permission_wire: None,
    },
    PresetSpec {
        id: "freehand",
        name: "Freehand",
        description: "Microsoft's minimalist bash-native coding agent in native ACP mode (`freehand acp`).",
        category: PresetCategory::Coding,
        command: "freehand",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: Some("uvx"),
        fallback_args: &["--from", "freehand-ai", "freehand", "acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("uv tool install freehand-ai"),
        permission_wire: None,
    },
    PresetSpec {
        id: "qoder-cn",
        name: "Qoder CLI China",
        description: "Qoder CLI China edition (`qoderclicn --acp`).",
        category: PresetCategory::Coding,
        command: "qoderclicn",
        command_aliases: &[],
        args: &["--acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin", ".qoder-cn/bin", ".qoder-cn/entry"],
        install_hint: Some("Install Qoder CLI China (`qoderclicn`)"),
        permission_wire: None,
    },
    // ── Ecosystem & ACP Registry harnesses ───────────────────────────
    PresetSpec {
        id: "mistral-vibe",
        name: "Mistral Vibe",
        description: "Mistral's open-source coding assistant (`vibe-acp`).",
        category: PresetCategory::Ecosystem,
        command: "vibe-acp",
        command_aliases: &[],
        args: &[],
        host_cli: Some("vibe"),
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Mistral Vibe (`vibe-acp`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "muse",
        name: "Muse Code",
        description: "Meta's Muse Spark coding agent (`muse acp`).",
        category: PresetCategory::Ecosystem,
        command: "muse",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[("MUSE_EXPERIMENTAL_ACP", "on")],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Muse CLI (`muse`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "minimax-code",
        name: "MiniMax Code",
        description: "MiniMax AI coding agent with ACP support (`@minimax-ai/code-acp`).",
        category: PresetCategory::Ecosystem,
        command: "minimax-code",
        command_aliases: &["mcode"],
        args: &["acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "@minimax-ai/code-acp", "acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g @minimax-ai/code-acp"),
        permission_wire: None,
    },
    PresetSpec {
        id: "autohand",
        name: "Autohand Code",
        description: "Autohand Code CLI with native ACP support (`autohand --acp`).",
        category: PresetCategory::Ecosystem,
        command: "autohand",
        command_aliases: &[],
        args: &["--acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Autohand Code (`autohand`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "command-code",
        name: "Command Code",
        description: "Command Code agent over ACP (`cmd acp`).",
        category: PresetCategory::Ecosystem,
        command: "command-code",
        command_aliases: &["cmd"],
        args: &["acp"],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "command-code", "acp"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Command Code CLI"),
        permission_wire: None,
    },
    PresetSpec {
        id: "openclaw",
        name: "OpenClaw",
        description: "OpenClaw ACP gateway bridge (`openclaw acp`).",
        category: PresetCategory::Ecosystem,
        command: "openclaw",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install OpenClaw CLI (`openclaw`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "ante",
        name: "Ante",
        description: "Antigma Labs Ante CLI in ACP mode (`ante acp`).",
        category: PresetCategory::Ecosystem,
        command: "ante",
        command_aliases: &[],
        args: &["acp"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install Ante CLI (`ante`)"),
        permission_wire: None,
    },
    PresetSpec {
        id: "junie",
        name: "JetBrains Junie",
        description: "JetBrains Junie AI coding agent (`junie --acp=true`).",
        category: PresetCategory::Ecosystem,
        command: "junie",
        command_aliases: &[],
        args: &["--acp=true"],
        host_cli: None,
        fallback_command: None,
        fallback_args: &[],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("Install JetBrains Junie ACP release"),
        permission_wire: None,
    },
    PresetSpec {
        id: "glm-acp-agent",
        name: "GLM Agent",
        description: "Zhipu GLM Coding Plan ACP agent (`glm-acp-agent`).",
        category: PresetCategory::Ecosystem,
        command: "glm-acp-agent",
        command_aliases: &[],
        args: &[],
        host_cli: None,
        fallback_command: Some("npx"),
        fallback_args: &["-y", "glm-acp-agent"],
        env: &[],
        env_remove: &[],
        home_bin_dirs: &[".local/bin"],
        install_hint: Some("npm i -g glm-acp-agent"),
        permission_wire: None,
    },
];

/// Return the curated 37-harness preset catalog enriched with live local
/// binary & fallback runner detection.
pub fn builtin_presets() -> Vec<HarnessPreset> {
    PRESETS.iter().map(materialize_preset).collect()
}

fn materialize_preset(spec: &PresetSpec) -> HarnessPreset {
    let extra_dirs = extra_dirs_for(spec.home_bin_dirs);
    let mut resolved = resolve_executable_in_dirs(spec.command, &extra_dirs);
    let mut active_command = spec.command;
    if resolved.is_none() {
        for alias in spec.command_aliases {
            if let Some(found) = resolve_executable_in_dirs(alias, &extra_dirs) {
                resolved = Some(found);
                active_command = alias;
                break;
            }
        }
    }

    let host_cli_detected = spec
        .host_cli
        .is_some_and(|cli| resolve_executable_in_dirs(cli, &extra_dirs).is_some());

    let fallback_resolved = spec
        .fallback_command
        .and_then(|cmd| resolve_executable_in_dirs(cmd, &extra_dirs));

    let (availability, detected, resolved_path) = if let Some(path) = resolved {
        (
            PresetAvailability::Native,
            true,
            Some(path.display().to_string()),
        )
    } else if let Some(runner_path) = &fallback_resolved {
        (
            PresetAvailability::Fallback,
            false,
            Some(runner_path.display().to_string()),
        )
    } else {
        (PresetAvailability::Unavailable, false, None)
    };

    HarnessPreset {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        description: spec.description.to_string(),
        category: spec.category,
        command: active_command.to_string(),
        args: spec.args.iter().map(|s| (*s).to_string()).collect(),
        fallback_command: spec.fallback_command.map(ToOwned::to_owned),
        native_deployable: crate::vendor_native::known_preset(spec.id),
        fallback_deployable: fallback_resolved.is_some()
            || spec
                .fallback_command
                .and_then(crate::adapter_version::AdapterRunner::from_command)
                .is_some_and(crate::runners::RunnerManager::supported),
        fallback_args: match crate::adapter_version::builtin_adapter(spec.id) {
            Some((package, version)) => vec!["-y".into(), format!("{package}@{version}")],
            None => spec
                .fallback_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect(),
        },
        env: spec
            .env
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect::<BTreeMap<_, _>>(),
        env_remove: spec.env_remove.iter().map(|s| (*s).to_string()).collect(),
        detected,
        availability,
        host_cli_detected,
        resolved_path,
        install_hint: spec.install_hint.map(ToOwned::to_owned),
        supports_wire_permission_modes: spec.permission_wire.is_some(),
    }
}

/// Build a ready-to-save [`HarnessInput`] from a built-in preset, preferring
/// the native executable when installed or the fallback (`npx`/`uvx`) runner
/// when `use_fallback` is true.
pub fn preset_to_harness_input(preset: &HarnessPreset, use_fallback: bool) -> HarnessInput {
    let (command, args) = if use_fallback && let Some(fb_cmd) = &preset.fallback_command {
        (fb_cmd.clone(), preset.fallback_args.clone())
    } else {
        (preset.command.clone(), preset.args.clone())
    };
    let category_tag = match preset.category {
        PresetCategory::Flagship => "flagship",
        PresetCategory::Coding => "coding",
        PresetCategory::Ecosystem => "ecosystem",
    };
    HarnessInput {
        name: preset.name.clone(),
        preset: Some(preset.id.clone()),
        command,
        args,
        env: preset.env.clone(),
        env_remove: preset.env_remove.clone(),
        default_cwd: None,
        auth_method: None,
        permission_mode: PermissionMode::Ask,
        description: Some(preset.description.clone()),
        tags: vec![category_tag.to_string()],
        attach_mcp: true,
        mcp_access: crate::types::McpAccessMode::ReadOnly,
        enabled: true,
    }
}

/// How a harness takes the MCP servers a session is given (Orca
/// `AcpLaunchSpec`'s MCP fields).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpPresetPolicy {
    /// Its ACP server ignores a session's MCP servers: its sessions start
    /// without Autonomics's, and are told why.
    pub bot_tools_off: Option<&'static str>,
    /// It rejects a stdio server whose `command` is not an absolute path, so
    /// the path Autonomics finds is sent and one nothing finds is left out.
    pub absolute_mcp_commands: bool,
    /// Its terminal CLI reads only its own MCP file; once the user allows it,
    /// Autonomics keeps its servers there and sends them to ACP sessions
    /// directly instead (the synced file bridges stay silent).
    pub direct_bridged_mcp: bool,
}

pub fn mcp_policy(preset: &str) -> McpPresetPolicy {
    let (bot_tools_off, absolute_mcp_commands, direct_bridged_mcp) = match preset {
        "cline" => (
            Some("Cline doesn't load the tools Autonomics passes to its chats"),
            false,
            false,
        ),
        "devin" => (
            Some("Devin doesn't load the tools Autonomics passes to its chats"),
            false,
            false,
        ),
        "aug" => (
            Some("Auggie doesn't load the tools Autonomics passes to its chats"),
            false,
            false,
        ),
        "dsh" | "qoder-cn" => (None, true, false),
        "antigravity" => (None, false, true),
        _ => (None, false, false),
    };
    McpPresetPolicy {
        bot_tools_off,
        absolute_mcp_commands,
        direct_bridged_mcp,
    }
}

/// Look up the wire-level permission-mode mapping for a preset slug (if any).
pub fn permission_wire_map_for(preset: Option<&str>) -> Option<PermissionWireMap> {
    let id = preset?;
    PRESETS
        .iter()
        .find(|spec| spec.id == id)
        .and_then(|spec| spec.permission_wire)
}

/// Resolve an automatic `authenticate` method ID for harnesses like Grok that
/// select `xai.api_key` vs `cached_token` based on advertised methods & env.
pub fn default_auth_method_for(
    preset: Option<&str>,
    advertised: &[AuthMethodView],
    env: &BTreeMap<String, String>,
) -> Option<String> {
    let has = |id: &str| advertised.iter().any(|m| m.id == id);
    match preset {
        Some("grok") => {
            let has_key = env
                .get("XAI_API_KEY")
                .cloned()
                .or_else(|| std::env::var("XAI_API_KEY").ok())
                .is_some_and(|v| !v.trim().is_empty());
            if has_key && has("xai.api_key") {
                Some("xai.api_key".to_string())
            } else if has("cached_token") {
                Some("cached_token".to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Extra install directories to search for a given preset slug (plus universal
/// fallbacks like `~/.local/bin` and `/usr/local/bin`).
pub fn extra_install_dirs_for_preset(preset: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(id) = preset
        && let Some(spec) = PRESETS.iter().find(|s| s.id == id)
    {
        dirs.extend(extra_dirs_for(spec.home_bin_dirs));
    }
    if let Some(home) = home_dir() {
        for rel in [
            ".local/bin",
            ".opencode/bin",
            ".grok/bin",
            ".kimi-code/bin",
            ".kilo/bin",
            ".mimocode/bin",
            ".hermes/bin",
            ".qoder-cn/bin",
            ".qoder-cn/entry",
        ] {
            let candidate = home.join(rel);
            if !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from(
            "/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin",
        ));
    }
    #[cfg(unix)]
    {
        let usr_local = PathBuf::from("/usr/local/bin");
        if !dirs.contains(&usr_local) {
            dirs.push(usr_local);
        }
    }
    dirs
}

/// Check whether `command` points to an executable directly, via `PATH`, or in
/// standard per-harness install directories.
pub fn resolve_executable(command: &str) -> Option<PathBuf> {
    resolve_executable_in_dirs(command, &extra_install_dirs_for_preset(None))
}

/// Like [`resolve_executable`], checking `PATH` first and then `extra_dirs`.
pub fn resolve_executable_in_dirs(command: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_tilde(trimmed);
    if expanded.components().count() > 1 || expanded.is_absolute() {
        return is_executable_file(&expanded).then_some(expanded);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(trimmed);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    for dir in extra_dirs {
        let candidate = dir.join(trimmed);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Expand leading `~` or `~/` to `$HOME`.
pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(home) = home_dir()
    {
        return home;
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn extra_dirs_for(rel_dirs: &[&str]) -> Vec<PathBuf> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    rel_dirs.iter().map(|rel| home.join(rel)).collect()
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
    fn presets_cover_orca_catalog_with_unique_ids() {
        let presets = builtin_presets();
        assert!(
            presets.len() >= 35,
            "expected full Orca ACP preset catalog, got {}",
            presets.len()
        );
        let mut ids = std::collections::HashSet::new();
        for preset in &presets {
            assert!(ids.insert(preset.id.as_str()), "duplicate id {}", preset.id);
            assert!(!preset.command.is_empty());
        }
        // Spot-check key Orca ACP presets
        for expected in [
            "claude-code",
            "codex",
            "gemini",
            "opencode",
            "opencode2",
            "grok",
            "cursor",
            "copilot",
            "antigravity",
            "dsh",
            "kimi",
            "qwen-code",
            "kiro",
            "droid",
            "devin",
            "cline",
            "goose",
            "aug",
            "hermes",
            "omp",
            "pi",
            "amp",
            "kilo",
            "mimo-code",
            "codebuddy",
            "qoder",
            "qoder-cn",
            "freehand",
            "mistral-vibe",
            "muse",
            "minimax-code",
        ] {
            assert!(ids.contains(expected), "missing preset `{expected}`");
        }
    }

    #[test]
    fn permission_wire_maps_match_orca_specs() {
        let copilot = permission_wire_map_for(Some("copilot")).unwrap();
        assert_eq!(copilot.config_id, Some("allow_all"));
        assert_eq!(copilot.value_for(PermissionMode::Ask), "off");
        assert_eq!(
            copilot.value_for(PermissionMode::AutoAllowWorkspace),
            "auto"
        );
        assert_eq!(copilot.value_for(PermissionMode::AutoAllowAll), "on");

        let kimi = permission_wire_map_for(Some("kimi")).unwrap();
        assert_eq!(kimi.value_for(PermissionMode::AutoAllowWorkspace), "yolo");
        assert_eq!(kimi.value_for(PermissionMode::AutoAllowAll), "auto");
    }

    #[test]
    fn mcp_policies_match_orca_launch_specs() {
        assert!(mcp_policy("cline").bot_tools_off.is_some());
        assert!(mcp_policy("devin").bot_tools_off.is_some());
        assert!(mcp_policy("aug").bot_tools_off.is_some());
        assert!(mcp_policy("codex").bot_tools_off.is_none());
        assert!(mcp_policy("dsh").absolute_mcp_commands);
        assert!(mcp_policy("qoder-cn").absolute_mcp_commands);
        assert!(!mcp_policy("qoder").absolute_mcp_commands);
        assert!(mcp_policy("antigravity").direct_bridged_mcp);
        assert!(!mcp_policy("cursor").direct_bridged_mcp);
    }

    #[test]
    fn freehand_preset_spec_matches_cli_contract() {
        let presets = builtin_presets();
        let freehand = presets
            .iter()
            .find(|preset| preset.id == "freehand")
            .expect("missing freehand preset");
        assert_eq!(freehand.name, "Freehand");
        assert_eq!(freehand.category, PresetCategory::Coding);
        assert_eq!(freehand.command, "freehand");
        assert_eq!(freehand.args, vec!["acp"]);
        assert_eq!(freehand.fallback_command.as_deref(), Some("uvx"));
        assert_eq!(
            freehand.fallback_args,
            vec!["--from", "freehand-ai", "freehand", "acp"]
        );
        assert_eq!(
            freehand.install_hint.as_deref(),
            Some("uv tool install freehand-ai")
        );
        assert!(!freehand.supports_wire_permission_modes);
        assert!(mcp_policy("freehand").bot_tools_off.is_none());
    }

    #[test]
    fn resolve_executable_finds_sh_and_rejects_missing() {
        #[cfg(unix)]
        assert!(resolve_executable("sh").is_some());
        assert!(resolve_executable("nonexistent-binary-acp-xyz-99999").is_none());
        assert!(resolve_executable("   ").is_none());
    }
}
