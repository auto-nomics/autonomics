//! Types shared by the skill modules: source kinds, scan roots, discovered
//! skills, and `SKILL.md` frontmatter.
//!
//! These are the Rust shapes of Orca's `shared/skills/discovery/skills.ts`
//! (`SkillSourceKind`, `SkillProvider`, `DiscoveredSkill`,
//! `SkillDiscoverySource`, `SkillFrontmatterSummary`) and
//! `shared/skills/discovery/skill-metadata.ts` (`FrontmatterValue`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Which of a harness's skill folders a skill was found in (Orca
/// `SkillSourceKind`, `shared/skills/discovery/skills.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillSourceKind {
    /// A user-wide root under the home folder.
    Home,
    /// A project root under the workspace.
    Repo,
    /// A harness's own built-in skills (Cursor writes its under
    /// `skills-cursor`; a `.system` folder inside a home root is one too).
    Bundled,
    /// The skills of a plugin the harness loads.
    Plugin,
}

impl SkillSourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Repo => "repo",
            Self::Bundled => "bundled",
            Self::Plugin => "plugin",
        }
    }
}

/// Whose skills a root is: the shared canonical scope (`None`), or the agent
/// that owns the folder (Orca `SkillDiscoverySource.owner`).
pub type SkillSourceOwner = Option<String>;

/// A relocated owner home is read only by its owner, and the default one only
/// by agents that read the owner's folders; absent means both (Orca
/// `SkillDiscoverySource.readers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillReaders {
    Owner,
    Borrowers,
}

/// Why a root contributed no skills (Orca `SkillDiscoverySource.skippedReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkippedReason {
    /// Confirmed absent on disk.
    Missing,
    /// A repository on a remote host this scan cannot read.
    RemoteRepo,
    /// Unanswered: the root could not be read, so its skills are unknown
    /// rather than absent.
    Unavailable,
}

/// The tag a root gives the skills found in it (Orca `SkillProvider`). Claude
/// has a tag of its own; every other agent shares `agent-skills`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillProviderTag {
    Codex,
    /// Claude Code's own folder (Orca's `claude` tag, under our preset id).
    ClaudeCode,
    /// The shared canonical `.agents/skills` roots.
    AgentSkills,
}

impl SkillProviderTag {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::ClaudeCode => "claude-code",
            Self::AgentSkills => "agent-skills",
        }
    }

    /// The tags of a provider's roots: Claude's own tag for Claude, the shared
    /// one for every other agent (Orca `skillProvidersFor`,
    /// `main/skills/discovery/skill-discovery-sources.ts`).
    pub fn for_provider(provider_id: &str) -> &'static [SkillProviderTag] {
        if provider_id == "claude-code" {
            &[Self::ClaudeCode]
        } else {
            &[Self::AgentSkills]
        }
    }
}

/// One skill folder a scan reads (Orca `SkillScanRoot`, which is
/// `SkillDiscoverySource` before the scan answers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillScanRoot {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    pub source_kind: SkillSourceKind,
    /// The plugin namespace the skills under this root are invoked under.
    pub plugin_name: Option<String>,
    pub providers: Vec<SkillProviderTag>,
    /// Agent that owns this root; `None` is the explicit shared-skills scope.
    pub owner: SkillSourceOwner,
    pub readers: Option<SkillReaders>,
}

/// One skill folder after the scan: what it holds, or why it holds nothing
/// (Orca `SkillDiscoverySource`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillScanSource {
    pub id: String,
    pub label: String,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub path: PathBuf,
    pub source_kind: SkillSourceKind,
    /// Claude plugin namespace for the skills under this root.
    #[serde(default)]
    pub plugin_name: Option<String>,
    pub providers: Vec<SkillProviderTag>,
    /// Agent that owns this root; `None` is the shared-skills scope.
    #[serde(default)]
    pub owner: SkillSourceOwner,
    #[serde(default)]
    pub readers: Option<SkillReaders>,
    pub exists: bool,
    /// Unavailable means unanswered, so skills are unknown rather than absent.
    #[serde(default)]
    pub skipped_reason: Option<SkippedReason>,
}

impl SkillScanSource {
    /// The part of a source [`super::profiles::reads_skill_source`] reads.
    pub fn info(&self) -> SkillSourceInfo<'_> {
        SkillSourceInfo {
            owner: self.owner.as_deref(),
            source_kind: self.source_kind,
            readers: self.readers,
        }
    }
}

/// The fields of a source that decide per-agent visibility (Orca passes
/// `Pick<SkillDiscoverySource, 'owner' | 'sourceKind' | 'readers'>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillSourceInfo<'a> {
    pub owner: Option<&'a str>,
    pub source_kind: SkillSourceKind,
    pub readers: Option<SkillReaders>,
}

/// How far a skill sits from the user: a home root, a workspace root, or a
/// folder a session links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillScope {
    Global,
    Workspace,
    Linked,
}

/// One skill found on disk (Orca `DiscoveredSkill`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct DiscoveredSkill {
    /// `stablePathId` of the canonical `SKILL.md`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub providers: Vec<SkillProviderTag>,
    pub source_kind: SkillSourceKind,
    pub source_label: String,
    /// Claude plugin namespace: Claude invokes the skill as `/<plugin>:<folder>`.
    #[serde(default)]
    pub plugin_name: Option<String>,
    /// The first root that found it.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub root_path: PathBuf,
    /// Every root that found it, so a symlinked skill keeps every agent that
    /// reaches it through any of them.
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub root_paths: Vec<PathBuf>,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub directory_path: PathBuf,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skill_file_path: PathBuf,
    pub scope: SkillScope,
    /// Preset ids of the harnesses whose profile reads this skill.
    #[serde(default)]
    pub visible_to: Vec<String>,
    /// `SKILL.md` modification time in milliseconds since the epoch.
    #[serde(default)]
    pub updated_at: Option<u64>,
}

/// What a whole scan found (Orca `SkillDiscoveryResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillDiscoveryResult {
    pub skills: Vec<DiscoveredSkill>,
    pub sources: Vec<SkillScanSource>,
    pub scanned_at: i64,
}

/// One frontmatter value: a scalar, or the items of a block sequence (Orca
/// `FrontmatterValue`, `shared/skills/discovery/skill-metadata.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(untagged)]
pub enum FrontmatterValue {
    Scalar(String),
    List(Vec<String>),
}

impl FrontmatterValue {
    pub fn as_scalar(&self) -> Option<&str> {
        match self {
            Self::Scalar(value) => Some(value),
            Self::List(_) => None,
        }
    }
}

/// The front matter of a `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Frontmatter {
    /// The declared `name`, when it is a non-blank scalar.
    #[serde(default)]
    pub name: Option<String>,
    /// The declared `description`, when it is a non-blank scalar.
    #[serde(default)]
    pub description: Option<String>,
    /// Every top-level key in the front matter, including `name` and
    /// `description`.
    pub metadata: BTreeMap<String, FrontmatterValue>,
    /// Whether the file opens with a `---` block at all.
    pub has_frontmatter: bool,
}

/// The name and description a `SKILL.md` yields for display: what the front
/// matter declares, else the first heading and paragraph of the body (Orca
/// `SkillFrontmatterSummary`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillSummary {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}
