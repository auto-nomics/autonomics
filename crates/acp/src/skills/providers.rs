//! Skill providers: the folder each harness reads installed skills from.
//!
//! Port of Orca's install-provider table
//! (`shared/skills/installation/skill-install-providers.ts`), its install
//! destinations (`main/skills/providers/skill-provider-destinations.ts`) and
//! the environment relocations of a provider's home
//! (`main/skills/providers/skill-provider-runtime-roots.ts`). The WSL probes
//! of the same files are not ported: there is no WSL runtime here.
//!
//! A provider with segments of its own (`claude-code`: `.claude/skills`) reads
//! a private root; every other provider reads the canonical `.agents/skills`
//! root, global under the home folder and per project under the workspace.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::error::{AcpError, Result};

/// An install provider: one harness's skill folders (Orca
/// `SkillInstallProviderEntry`). `claude` is our `claude-code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillProvider {
    pub id: &'static str,
    pub display_name: &'static str,
    /// Global (home) skill root segments under the home folder; `None` means
    /// the provider reads the canonical `.agents/skills` root.
    pub global_segments: Option<&'static [&'static str]>,
    /// Workspace skill root segments under the project folder; `None` means it
    /// reads the project's canonical `.agents/skills` root.
    pub workspace_segments: Option<&'static [&'static str]>,
    /// Env var relocating the agent's home (skills in `<home>/skills`).
    pub home_env: Option<&'static str>,
}

const CANONICAL_SEGMENTS: &[&str] = &[".agents", "skills"];

/// The segments of the shared canonical root.
pub fn canonical_segments() -> &'static [&'static str] {
    CANONICAL_SEGMENTS
}

/// The canonical root under a scope root (Orca: `join(scopeRoot, '.agents', 'skills')`).
pub fn canonical_skills_root(scope_root: &Path) -> PathBuf {
    scope_root.join(".agents").join("skills")
}

/// The install-provider table, in Orca's order. The order matters: it is the
/// order placements are made in, and the first claim of a root wins a
/// collision. Ids that are Orca agents without an ACP preset (`continue`,
/// `trae`, `zcode`, `openclaude`, `crush`, `rovo`, `prime-agent`, `codebuff`,
/// `freebuff`, `jcode`, `reasonix`) are kept so the table stays Orca's; they
/// are reached only when a caller names them.
pub fn skill_providers() -> &'static [SkillProvider] {
    const NULL: Option<&[&str]> = None;
    const PROVIDERS: &[SkillProvider] = &[
        SkillProvider {
            id: "codex",
            display_name: "Codex",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "claude-code",
            display_name: "Claude Code",
            global_segments: Some(&[".claude", "skills"]),
            workspace_segments: Some(&[".claude", "skills"]),
            home_env: Some("CLAUDE_CONFIG_DIR"),
        },
        // Project skills use the canonical root; only global scope needs a separate placement.
        SkillProvider {
            id: "cursor",
            display_name: "Cursor",
            global_segments: Some(&[".cursor", "skills"]),
            workspace_segments: NULL,
            home_env: None,
        },
        // Gemini CLI also reads ~/.agents/skills and warns when ~/.gemini/skills repeats a name.
        SkillProvider {
            id: "gemini",
            display_name: "Gemini CLI",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        // Droid also reads .agents/skills and warns when .factory/skills repeats a name.
        SkillProvider {
            id: "droid",
            display_name: "Droid",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "continue",
            display_name: "Continue",
            global_segments: Some(&[".continue", "skills"]),
            workspace_segments: Some(&[".continue", "skills"]),
            home_env: None,
        },
        SkillProvider {
            id: "trae",
            display_name: "Trae",
            global_segments: Some(&[".trae-cn", "skills"]),
            workspace_segments: Some(&[".trae", "skills"]),
            home_env: None,
        },
        SkillProvider {
            id: "grok",
            display_name: "Grok",
            global_segments: Some(&[".grok", "skills"]),
            workspace_segments: Some(&[".grok", "skills"]),
            home_env: Some("GROK_HOME"),
        },
        SkillProvider {
            id: "aug",
            display_name: "Augment",
            global_segments: Some(&[".augment", "skills"]),
            workspace_segments: Some(&[".augment", "skills"]),
            home_env: None,
        },
        SkillProvider {
            id: "muse",
            display_name: "Muse",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "zcode",
            display_name: "ZCode",
            global_segments: Some(&[".zcode", "skills"]),
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "codebuddy",
            display_name: "CodeBuddy",
            global_segments: Some(&[".codebuddy", "skills"]),
            workspace_segments: Some(&[".codebuddy", "skills"]),
            home_env: None,
        },
        SkillProvider {
            id: "kiro",
            display_name: "Kiro",
            global_segments: Some(&[".kiro", "skills"]),
            workspace_segments: Some(&[".kiro", "skills"]),
            home_env: Some("KIRO_HOME"),
        },
        SkillProvider {
            id: "antigravity",
            display_name: "Antigravity",
            global_segments: Some(&[".gemini", "config", "skills"]),
            workspace_segments: NULL,
            home_env: None,
        },
        // Install into OpenClaude's own roots; the skill-source owner uses a separate mapping.
        SkillProvider {
            id: "openclaude",
            display_name: "OpenClaude",
            global_segments: Some(&[".openclaude", "skills"]),
            workspace_segments: Some(&[".openclaude", "skills"]),
            home_env: Some("OPENCLAUDE_CONFIG_DIR"),
        },
        SkillProvider {
            id: "autohand",
            display_name: "Autohand Code",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "goose",
            display_name: "Goose",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "crush",
            display_name: "Crush",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "command-code",
            display_name: "Command Code",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "mistral-vibe",
            display_name: "Mistral Vibe",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "qwen-code",
            display_name: "Qwen Code",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "rovo",
            display_name: "Rovo Dev",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "openclaw",
            display_name: "OpenClaw",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "devin",
            display_name: "Devin",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "opencode",
            display_name: "OpenCode",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "pi",
            display_name: "Pi",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "amp",
            display_name: "Amp",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "kilo",
            display_name: "Kilo Code",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "cline",
            display_name: "Cline",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "kimi",
            display_name: "Kimi",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "copilot",
            display_name: "GitHub Copilot",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "opencode2",
            display_name: "OpenCode 2",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "mimo-code",
            display_name: "MiMo Code",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "minimax-code",
            display_name: "MiniMax Code",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "omp",
            display_name: "OMP",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "prime-agent",
            display_name: "Prime Agent",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "qoder",
            display_name: "Qoder",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "qoder-cn",
            display_name: "Qoder CN",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "codebuff",
            display_name: "Codebuff",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "freebuff",
            display_name: "Freebuff",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "ante",
            display_name: "Ante",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "jcode",
            display_name: "Jcode",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "dsh",
            display_name: "DeepSeek Harness",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        SkillProvider {
            id: "reasonix",
            display_name: "Reasonix",
            global_segments: NULL,
            workspace_segments: NULL,
            home_env: None,
        },
        // Freehand reads `$FREEHAND_HOME/skills` (default `~/.freehand/skills`)
        // for user skills and `<repo>/.agents/skills` + `<repo>/.freehand/skills`
        // for project skills.
        SkillProvider {
            id: "freehand",
            display_name: "Freehand",
            global_segments: Some(&[".freehand", "skills"]),
            workspace_segments: NULL,
            home_env: Some("FREEHAND_HOME"),
        },
    ];
    PROVIDERS
}

/// Whether `value` names an install provider (Orca `isSkillInstallProviderId`).
pub fn is_skill_install_provider_id(value: &str) -> bool {
    skill_providers()
        .iter()
        .any(|provider| provider.id == value)
}

/// The install provider of a harness preset; `None` for a preset Orca keeps
/// no skill folders for (`hermes`, `junie`, `glm-acp-agent`) or an unknown id.
pub fn provider_for(preset: &str) -> Option<&'static SkillProvider> {
    skill_providers()
        .iter()
        .find(|provider| provider.id == preset)
}

/// Whether a provider reads the canonical `.agents/skills` root in a scope.
fn reads_canonical(segments: Option<&'static [&'static str]>) -> bool {
    segments.is_none()
}

impl SkillProvider {
    /// Global (home) skill root: the canonical root, the provider's own
    /// segments under `home`, or — when the provider's `home_env` names a
    /// usable absolute folder — `<that folder>/skills` (Orca
    /// `resolveEnvironmentSkillProviderRoots`, which applies
    /// `isUsableProviderHome` before relocating). `None` only for an empty
    /// `home`.
    pub fn global_root(&self, home: &Path, env: &BTreeMap<String, String>) -> Option<PathBuf> {
        if home.as_os_str().is_empty() {
            return None;
        }
        if let Some(variable) = self.home_env
            && let Some(relocated) = relocated_provider_root(variable, home, env)
        {
            return Some(relocated);
        }
        Some(match self.global_segments {
            Some(segments) => join_segments(home, segments),
            None => canonical_skills_root(home),
        })
    }

    /// Workspace skill root under `cwd`. `None` when the provider shares the
    /// canonical `<cwd>/.agents/skills` root: the caller uses
    /// [`canonical_skills_root`] then, so a `None` here never means "no root".
    pub fn workspace_root(&self, cwd: &Path) -> Option<PathBuf> {
        self.workspace_segments
            .map(|segments| join_segments(cwd, segments))
    }

    /// The global root with no environment relocation applied.
    pub fn default_global_root(&self, home: &Path) -> PathBuf {
        match self.global_segments {
            Some(segments) => join_segments(home, segments),
            None => canonical_skills_root(home),
        }
    }

    /// Whether the provider reads the canonical root for `global` scope
    /// (`true`) or workspace scope.
    pub fn reads_canonical_root(&self, global: bool) -> bool {
        reads_canonical(if global {
            self.global_segments
        } else {
            self.workspace_segments
        })
    }
}

fn join_segments(base: &Path, segments: &[&str]) -> PathBuf {
    segments
        .iter()
        .fold(base.to_path_buf(), |path, segment| path.join(segment))
}

/// Upper bound on a provider root read from the environment (Orca
/// `PROVIDER_ROOT_MAX_LENGTH`).
const PROVIDER_ROOT_MAX_LENGTH: usize = 32_768;

/// A provider root read from the environment: trimmed, non-empty, within the
/// length bound, NUL-free and absolute, then lexically resolved (Orca
/// `normalizedRoot`).
pub fn normalized_provider_root(value: &str) -> Option<PathBuf> {
    let candidate = value.trim();
    if candidate.is_empty()
        || candidate.chars().count() > PROVIDER_ROOT_MAX_LENGTH
        || candidate.contains('\0')
    {
        return None;
    }
    let path = Path::new(candidate);
    if !path.is_absolute() {
        return None;
    }
    Some(lexical_resolve(path))
}

/// Kiro's root/home/ancestor rejection, applied to every provider home so
/// unrelated top-level folders cannot become skill roots (Orca
/// `isUsableProviderHome`): `/` is refused, so are `home` itself and every
/// ancestor of `home`.
pub fn is_usable_provider_home(path: &Path, home: &Path) -> bool {
    if path.parent() == Some(path) {
        return false;
    }
    let path = lexical_resolve(path);
    let home = lexical_resolve(home);
    let to_user_home = relative_path(&path, &home);
    to_user_home.is_absolute() || to_user_home.components().next() == Some(Component::ParentDir)
}

/// The provider roots the environment relocates (Orca
/// `resolveEnvironmentSkillProviderRoots`): for every provider with a
/// `home_env`, `<env home>/skills` when that home is usable against `home`.
pub fn resolve_environment_skill_provider_roots(
    home: &Path,
    env: &BTreeMap<String, String>,
) -> BTreeMap<&'static str, PathBuf> {
    let mut roots = BTreeMap::new();
    for provider in skill_providers() {
        if let Some(variable) = provider.home_env
            && let Some(relocated) = relocated_provider_root(variable, home, env)
        {
            roots.insert(provider.id, relocated);
        }
    }
    roots
}

fn relocated_provider_root(
    variable: &str,
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let value = env.get(variable)?;
    let relocated = normalized_provider_root(value)?;
    is_usable_provider_home(&relocated, home).then(|| relocated.join("skills"))
}

/// The skills root of an agent whose whole home an env var relocates:
/// `<HERMES_HOME>/skills`, `<DSH_HOME>/skills` (Orca
/// `resolveEnvironmentHomeSkillsRoot`; these are not install providers).
pub fn resolve_environment_home_skills_root(
    variable: &str,
    env: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let value = env.get(variable)?;
    normalized_provider_root(value).map(|home| home.join("skills"))
}

/// The Hermes home when `HERMES_HOME` is unset: `~/.hermes` everywhere but
/// Windows, where installs land in `%LOCALAPPDATA%\hermes` unless only the
/// dotfolder exists (Orca `resolveDefaultHermesHome`,
/// `main/hermes/hermes-default-home.ts`).
pub fn resolve_default_hermes_home(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    let dotfolder_home = home.join(".hermes");
    if !cfg!(windows) {
        return dotfolder_home;
    }
    let Some(local_app_data) = env
        .get("LOCALAPPDATA")
        .and_then(|value| normalized_provider_root(value))
    else {
        return dotfolder_home;
    };
    let local_app_data_home = local_app_data.join("hermes");
    let directory_exists =
        |candidate: &Path| std::fs::metadata(candidate).is_ok_and(|meta| meta.is_dir());
    if !directory_exists(&local_app_data_home) && directory_exists(&dotfolder_home) {
        dotfolder_home
    } else {
        local_app_data_home
    }
}

/// Hermes's skills root: `<HERMES_HOME>/skills`, else under its default home
/// (Orca `resolveDefaultHermesSkillsRoot` plus the `HERMES_HOME` read in
/// `buildSkillDiscoverySources`).
pub fn resolve_hermes_skills_root(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    resolve_environment_home_skills_root("HERMES_HOME", env)
        .unwrap_or_else(|| resolve_default_hermes_home(home, env).join("skills"))
}

/// The XDG config folder: `$XDG_CONFIG_HOME` when set, else `~/.config`
/// (Orca's `resolveOpenCodeConfigDirectory` /
/// `resolveXdgAppConfigDirectory`, `shared/agent-launch/…`, which the sparse
/// checkout lacks; the shape is read off their call sites).
pub fn resolve_xdg_config_home(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    let custom = env
        .get("XDG_CONFIG_HOME")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    match custom {
        Some(config) => PathBuf::from(config),
        None => home.join(".config"),
    }
}

/// Lexically resolve a path as Node's `path.resolve` does on an absolute
/// path: `.` segments drop and `..` climbs, without touching the filesystem.
pub fn lexical_resolve(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Node's `path.relative(from, to)` for two absolute, resolved paths: `""`
/// when equal, `..` segments up to the common ancestor, else — on Windows,
/// for two drives — an absolute path.
pub fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    let shared = from
        .iter()
        .zip(to.iter())
        .take_while(|(left, right)| left == right)
        .count();
    if let (Some(Component::Prefix(_)), Some(Component::Prefix(_))) = (from.first(), to.first())
        && shared == 0
    {
        return to.iter().collect();
    }
    let mut out = PathBuf::new();
    for _ in &from[shared..] {
        out.push("..");
    }
    out.extend(to[shared..].iter().copied());
    out
}

/// Normalize a path for comparison: lexically resolved, lowercased on
/// Windows (Orca `normalizedPath` in `skill-provider-destinations.ts`).
pub fn normalized_skill_path(path: &Path) -> PathBuf {
    let resolved = lexical_resolve(path);
    if cfg!(windows) {
        PathBuf::from(resolved.to_string_lossy().to_lowercase())
    } else {
        resolved
    }
}

/// Whether two paths name the same skill path on the process's own filesystem
/// (Orca `skillPathsEqual` with `nativeSkillPathSemantics`,
/// `shared/skills/paths/skill-path-containment.ts`).
pub fn skill_paths_equal(left: &Path, right: &Path) -> bool {
    normalized_skill_path(left) == normalized_skill_path(right)
}

/// One install destination (Orca `SkillProviderDestination`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillProviderDestination {
    pub provider: &'static str,
    /// The destination is the scope's canonical `.agents/skills` root.
    pub reads_canonical_root: bool,
    pub root_path: PathBuf,
}

/// Where each requested provider takes an install in a scope (Orca
/// `resolveSkillProviderDestinations`).
///
/// `scope_root` is the home folder for a global install and the workspace
/// folder for a workspace one; `provider_root_overrides` relocates global
/// roots ([`resolve_environment_skill_provider_roots`]) and is ignored for
/// workspace scope. Providers are answered in table order whatever order they
/// are requested in. Two providers overridden onto one private root is a
/// [`AcpError::Conflict`] (`skill-install-provider-root-collision`).
pub fn resolve_skill_provider_destinations(
    scope_root: &Path,
    global: bool,
    providers: &[String],
    provider_root_overrides: &BTreeMap<&'static str, PathBuf>,
) -> Result<Vec<SkillProviderDestination>> {
    if scope_root.as_os_str().is_empty() {
        return Err(AcpError::InvalidConfig(
            "skill-install-workspace-required: a workspace folder is required for a workspace install".into(),
        ));
    }
    for provider in providers {
        if !is_skill_install_provider_id(provider) {
            return Err(AcpError::InvalidConfig(format!(
                "skill-install-provider-unknown: `{provider}` is not a skill install provider"
            )));
        }
    }
    let canonical_root = canonical_skills_root(scope_root);
    let mut destinations = Vec::new();
    let mut claimed_placement_roots = Vec::new();
    for provider in skill_providers() {
        if !providers.iter().any(|id| id == provider.id) {
            continue;
        }
        let segments = if global {
            provider.global_segments
        } else {
            provider.workspace_segments
        };
        let overridden_root = if global {
            provider_root_overrides.get(provider.id)
        } else {
            None
        };
        let root_path = match overridden_root {
            Some(root) => root.clone(),
            None => match segments {
                Some(segments) => join_segments(scope_root, segments),
                None => canonical_root.clone(),
            },
        };
        let reads_canonical_root =
            normalized_skill_path(&root_path) == normalized_skill_path(&canonical_root);
        if !reads_canonical_root {
            let normalized_root = normalized_skill_path(&root_path);
            if claimed_placement_roots.contains(&normalized_root) {
                return Err(AcpError::Conflict(
                    "skill-install-provider-root-collision: two providers share one skill root"
                        .into(),
                ));
            }
            claimed_placement_roots.push(normalized_root);
        }
        destinations.push(SkillProviderDestination {
            provider: provider.id,
            reads_canonical_root,
            root_path,
        });
    }
    Ok(destinations)
}

/// The tags a discovery root gives its skills (Orca `skillProvidersFor`).
pub fn skill_providers_for(provider_id: &str) -> &'static [crate::skills::types::SkillProviderTag] {
    crate::skills::types::SkillProviderTag::for_provider(provider_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn ids() -> Vec<&'static str> {
        skill_providers()
            .iter()
            .map(|provider| provider.id)
            .collect()
    }

    #[test]
    fn table_keeps_orcas_order_with_our_claude_code_id() {
        assert_eq!(
            ids(),
            vec![
                "codex",
                "claude-code",
                "cursor",
                "gemini",
                "droid",
                "continue",
                "trae",
                "grok",
                "aug",
                "muse",
                "zcode",
                "codebuddy",
                "kiro",
                "antigravity",
                "openclaude",
                "autohand",
                "goose",
                "crush",
                "command-code",
                "mistral-vibe",
                "qwen-code",
                "rovo",
                "openclaw",
                "devin",
                "opencode",
                "pi",
                "amp",
                "kilo",
                "cline",
                "kimi",
                "copilot",
                "opencode2",
                "mimo-code",
                "minimax-code",
                "omp",
                "prime-agent",
                "qoder",
                "qoder-cn",
                "codebuff",
                "freebuff",
                "ante",
                "jcode",
                "dsh",
                "reasonix",
                "freehand",
            ]
        );
        assert!(provider_for("claude").is_none());
        assert!(provider_for("hermes").is_none());
        assert!(provider_for("junie").is_none());
        assert!(provider_for("glm-acp-agent").is_none());
        assert!(is_skill_install_provider_id("claude-code"));
        assert!(!is_skill_install_provider_id("claude"));
    }

    #[test]
    fn private_and_canonical_roots_of_every_provider() {
        let home = Path::new("/home/u");
        let cwd = Path::new("/repo");
        let empty: BTreeMap<String, String> = BTreeMap::new();
        for provider in skill_providers() {
            match provider.id {
                "claude-code" => {
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.claude/skills"))
                    );
                    assert_eq!(
                        provider.workspace_root(cwd),
                        Some(PathBuf::from("/repo/.claude/skills"))
                    );
                    assert!(!provider.reads_canonical_root(true));
                    assert!(!provider.reads_canonical_root(false));
                }
                "cursor" => {
                    // Cursor's project skills use the canonical root.
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.cursor/skills"))
                    );
                    assert_eq!(provider.workspace_root(cwd), None);
                    assert!(!provider.reads_canonical_root(true));
                    assert!(provider.reads_canonical_root(false));
                }
                "trae" => {
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.trae-cn/skills"))
                    );
                    assert_eq!(
                        provider.workspace_root(cwd),
                        Some(PathBuf::from("/repo/.trae/skills"))
                    );
                }
                "antigravity" => {
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.gemini/config/skills"))
                    );
                    assert_eq!(provider.workspace_root(cwd), None);
                }
                "grok" | "aug" | "continue" | "codebuddy" | "kiro" | "openclaude" => {
                    let folder = match provider.id {
                        "grok" => ".grok",
                        "aug" => ".augment",
                        "continue" => ".continue",
                        "codebuddy" => ".codebuddy",
                        "kiro" => ".kiro",
                        _ => ".openclaude",
                    };
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from(format!("/home/u/{folder}/skills")))
                    );
                    assert_eq!(
                        provider.workspace_root(cwd),
                        Some(PathBuf::from(format!("/repo/{folder}/skills")))
                    );
                }
                "zcode" => {
                    assert_eq!(provider.workspace_root(cwd), None);
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.zcode/skills"))
                    );
                }
                "freehand" => {
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.freehand/skills"))
                    );
                    assert_eq!(provider.workspace_root(cwd), None);
                    assert!(!provider.reads_canonical_root(true));
                    assert!(provider.reads_canonical_root(false));
                }
                _ => {
                    // Every other provider reads the canonical roots only.
                    assert_eq!(
                        provider.global_root(home, &empty),
                        Some(PathBuf::from("/home/u/.agents/skills")),
                        "{}",
                        provider.id
                    );
                    assert_eq!(provider.workspace_root(cwd), None, "{}", provider.id);
                    assert!(provider.reads_canonical_root(true), "{}", provider.id);
                    assert!(provider.reads_canonical_root(false), "{}", provider.id);
                }
            }
        }
        assert_eq!(
            provider_for("claude-code")
                .unwrap()
                .global_root(Path::new(""), &empty),
            None
        );
    }

    #[test]
    fn home_env_relocates_the_global_root_but_never_the_workspace_one() {
        let home = Path::new("/home/u");
        let cwd = Path::new("/repo");

        let claude = provider_for("claude-code").unwrap();
        let relocated = env(&[("CLAUDE_CONFIG_DIR", "/mnt/claude-account")]);
        assert_eq!(
            claude.global_root(home, &relocated),
            Some(PathBuf::from("/mnt/claude-account/skills"))
        );
        // Orca's override is `<home>/skills`, wherever the table's segments point.
        assert_eq!(claude.workspace_root(cwd), Some(cwd.join(".claude/skills")));
        assert_eq!(
            claude.default_global_root(home),
            home.join(".claude/skills")
        );

        let grok = provider_for("grok").unwrap();
        assert_eq!(
            grok.global_root(home, &env(&[("GROK_HOME", "/mnt/grok")])),
            Some(PathBuf::from("/mnt/grok/skills"))
        );
        let kiro = provider_for("kiro").unwrap();
        assert_eq!(
            kiro.global_root(home, &env(&[("KIRO_HOME", " /mnt/kiro ")])),
            Some(PathBuf::from("/mnt/kiro/skills"))
        );
        let openclaude = provider_for("openclaude").unwrap();
        assert_eq!(
            openclaude.global_root(home, &env(&[("OPENCLAUDE_CONFIG_DIR", "/mnt/oc")])),
            Some(PathBuf::from("/mnt/oc/skills"))
        );
        let freehand = provider_for("freehand").unwrap();
        assert_eq!(
            freehand.global_root(home, &env(&[("FREEHAND_HOME", "/mnt/freehand")])),
            Some(PathBuf::from("/mnt/freehand/skills"))
        );
        assert_eq!(freehand.workspace_root(cwd), None);
        assert_eq!(
            freehand.default_global_root(home),
            home.join(".freehand/skills")
        );

        // A provider without a homeEnv ignores every variable.
        assert_eq!(
            provider_for("codex")
                .unwrap()
                .global_root(home, &env(&[("CODEX_HOME", "/mnt/codex")])),
            Some(home.join(".agents/skills"))
        );

        assert_eq!(
            resolve_environment_skill_provider_roots(
                home,
                &env(&[
                    ("CLAUDE_CONFIG_DIR", "/mnt/claude-account"),
                    ("GROK_HOME", "/home/u/.grok"),
                    ("KIRO_HOME", "/"),
                    ("OPENCLAUDE_CONFIG_DIR", "relative/oc")
                ])
            ),
            BTreeMap::from([
                ("claude-code", PathBuf::from("/mnt/claude-account/skills")),
                ("grok", PathBuf::from("/home/u/.grok/skills")),
            ])
        );
    }

    #[test]
    fn unusable_provider_homes_are_refused() {
        let home = Path::new("/home/u");
        assert!(is_usable_provider_home(Path::new("/mnt/elsewhere"), home));
        assert!(is_usable_provider_home(
            Path::new("/home/u/.claude-account"),
            home
        ));
        assert!(!is_usable_provider_home(Path::new("/home/u"), home));
        assert!(!is_usable_provider_home(Path::new("/home"), home));
        assert!(!is_usable_provider_home(Path::new("/"), home));
        // A sibling branch of the tree is a usable home.
        assert!(is_usable_provider_home(Path::new("/other"), home));

        let relocated = env(&[("CLAUDE_CONFIG_DIR", "/")]);
        assert_eq!(
            provider_for("claude-code")
                .unwrap()
                .global_root(home, &relocated),
            Some(home.join(".claude/skills")),
            "the root folder is never a provider home"
        );
        let relocated = env(&[("CLAUDE_CONFIG_DIR", "/home/u")]);
        assert_eq!(
            provider_for("claude-code")
                .unwrap()
                .global_root(home, &relocated),
            Some(home.join(".claude/skills")),
            "nor is the user's home itself"
        );
        let relocated = env(&[("CLAUDE_CONFIG_DIR", "/home")]);
        assert_eq!(
            provider_for("claude-code")
                .unwrap()
                .global_root(home, &relocated),
            Some(home.join(".claude/skills")),
            "nor an ancestor of it"
        );
        for value in ["", "  ", "relative/claude", "/mnt/nul\0"] {
            assert_eq!(
                normalized_provider_root(value),
                None,
                "`{value:?}` is not a provider root"
            );
        }
        assert_eq!(
            normalized_provider_root(" /mnt/a/../b/./c "),
            Some(PathBuf::from("/mnt/b/c"))
        );
    }

    #[test]
    fn hermes_and_dsh_homes_follow_their_env_vars() {
        let home = Path::new("/home/u");
        let empty: BTreeMap<String, String> = BTreeMap::new();
        assert_eq!(
            resolve_environment_home_skills_root("HERMES_HOME", &empty),
            None
        );
        assert_eq!(
            resolve_environment_home_skills_root("DSH_HOME", &env(&[("DSH_HOME", "/mnt/dsh")])),
            Some(PathBuf::from("/mnt/dsh/skills"))
        );
        // An unusable home still relocates an agent home: Orca applies the guard to install providers only.
        assert_eq!(
            resolve_environment_home_skills_root("DSH_HOME", &env(&[("DSH_HOME", "/")])),
            Some(PathBuf::from("/skills"))
        );
        assert_eq!(
            resolve_default_hermes_home(home, &empty),
            home.join(".hermes")
        );
        assert_eq!(
            resolve_hermes_skills_root(home, &empty),
            home.join(".hermes/skills")
        );
        assert_eq!(
            resolve_hermes_skills_root(home, &env(&[("HERMES_HOME", "/mnt/hermes")])),
            PathBuf::from("/mnt/hermes/skills")
        );
    }

    #[test]
    fn xdg_config_home_and_path_helpers() {
        let home = Path::new("/home/u");
        assert_eq!(
            resolve_xdg_config_home(home, &BTreeMap::new()),
            home.join(".config")
        );
        assert_eq!(
            resolve_xdg_config_home(home, &env(&[("XDG_CONFIG_HOME", "  ")])),
            home.join(".config")
        );
        assert_eq!(
            resolve_xdg_config_home(home, &env(&[("XDG_CONFIG_HOME", "/mnt/xdg")])),
            PathBuf::from("/mnt/xdg")
        );

        assert_eq!(
            relative_path(home, Path::new("/home/u/.claude")),
            PathBuf::from(".claude")
        );
        assert_eq!(
            relative_path(Path::new("/home/u/.claude"), home),
            PathBuf::from("..")
        );
        assert_eq!(
            relative_path(
                Path::new("/home/u/.claude/skills"),
                Path::new("/home/u/other")
            ),
            PathBuf::from("../../other")
        );
        assert_eq!(relative_path(home, home), PathBuf::new());
        assert_eq!(
            relative_path(home, Path::new("/mnt/x")),
            PathBuf::from("../../mnt/x")
        );
        assert_eq!(
            relative_path(Path::new("/mnt"), Path::new("/mnt/a/b")),
            PathBuf::from("a/b")
        );
        assert!(skill_paths_equal(
            Path::new("/home/u/.agents/skills/../skills/./x"),
            Path::new("/home/u/.agents/skills/x")
        ));
    }

    #[test]
    fn destinations_follow_the_table_order_and_claim_private_roots_once() {
        let home = Path::new("/home/u");
        let request = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
        let destinations = resolve_skill_provider_destinations(
            home,
            true,
            &request(&["gemini", "claude-code", "codex", "cursor"]),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            destinations
                .iter()
                .map(|destination| (
                    destination.provider,
                    destination.reads_canonical_root,
                    destination.root_path.clone()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("codex", true, home.join(".agents/skills")),
                ("claude-code", false, home.join(".claude/skills")),
                ("cursor", false, home.join(".cursor/skills")),
                ("gemini", true, home.join(".agents/skills")),
            ]
        );

        // Workspace scope: Cursor reads the project's canonical root.
        let destinations = resolve_skill_provider_destinations(
            Path::new("/repo"),
            false,
            &request(&["cursor", "claude-code"]),
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            destinations
                .iter()
                .map(|destination| (destination.provider, destination.root_path.clone()))
                .collect::<Vec<_>>(),
            vec![
                ("claude-code", PathBuf::from("/repo/.claude/skills")),
                ("cursor", PathBuf::from("/repo/.agents/skills")),
            ]
        );

        // The environment override applies to global scope only.
        let overrides = BTreeMap::from([("claude-code", PathBuf::from("/mnt/claude/skills"))]);
        let destinations =
            resolve_skill_provider_destinations(home, true, &request(&["claude-code"]), &overrides)
                .unwrap();
        assert_eq!(
            destinations[0].root_path,
            PathBuf::from("/mnt/claude/skills")
        );

        assert!(matches!(
            resolve_skill_provider_destinations(
                home,
                true,
                &request(&["claude-code", "openclaude"]),
                &BTreeMap::from([
                    ("claude-code", PathBuf::from("/mnt/shared/skills")),
                    ("openclaude", PathBuf::from("/mnt/shared/skills")),
                ])
            ),
            Err(crate::error::AcpError::Conflict(_))
        ));
        assert!(matches!(
            resolve_skill_provider_destinations(
                Path::new(""),
                false,
                &request(&["codex"]),
                &BTreeMap::new()
            ),
            Err(crate::error::AcpError::InvalidConfig(_))
        ));
        assert!(matches!(
            resolve_skill_provider_destinations(
                home,
                true,
                &request(&["not-a-provider"]),
                &BTreeMap::new()
            ),
            Err(crate::error::AcpError::InvalidConfig(_))
        ));
        assert!(
            resolve_skill_provider_destinations(home, true, &[], &BTreeMap::new())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            skill_providers_for("claude-code"),
            &[crate::skills::types::SkillProviderTag::ClaudeCode]
        );
        assert_eq!(
            skill_providers_for("codex"),
            &[crate::skills::types::SkillProviderTag::AgentSkills]
        );
    }
}
