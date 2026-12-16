//! Per-harness skill profiles: how a harness names its skills, whose skill
//! folders it also reads, and whether a folder scan stays authoritative
//! while it runs.
//!
//! Port of Orca's `NATIVE_CHAT_AGENT_PROFILES` and `readsSkillSource`
//! (`shared/native-chat/input/commands/native-chat-agent-profiles.ts`) and of
//! `isNativeChatSkillForAgent`
//! (`native-chat-skill-visibility.ts`). The command-side fields of the same
//! table (`textDrivenCommands`, `expandsSlashCommandsFromText`,
//! `resumesOwnGoal`) belong to the slash-command catalog, which lives in
//! [`crate::dialect`], and are not repeated here.

use super::types::{
    DiscoveredSkill, SkillProviderTag, SkillReaders, SkillScanSource, SkillSourceInfo,
    SkillSourceKind,
};

/// How one harness reads skills (Orca `NativeChatAgentProfile`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillProfile {
    /// What precedes a skill's name to invoke it: `$` for Codex, `/` elsewhere.
    pub skill_prefix: &'static str,
    /// The agent whose skill roots this harness reads as its own; it can
    /// differ from the harness (OpenClaude reads Claude's roots).
    pub skill_source_owner: &'static str,
    /// The harness reports and invokes each skill under this prefix, e.g.
    /// Pi's `skill:<name>`.
    pub skill_name_prefix: Option<&'static str>,
    /// Other agents whose own skill folders, though not their plugins, this
    /// harness also reads.
    pub reads_skill_folders_of: &'static [&'static str],
    /// Other agents whose project skill folders, but not home ones, this
    /// harness also reads.
    pub reads_project_skill_folders_of: &'static [&'static str],
    /// The harness never reads the shared `.agents/skills` roots.
    pub skips_shared_skill_folders: bool,
    /// The harness reads shared project `.agents/skills` roots, but not the
    /// home-level `~/.agents/skills` root (Freehand reads `$FREEHAND_HOME/skills`
    /// at home level and `.agents/skills` + `.freehand/skills` per project).
    pub skips_shared_home_skill_folders: bool,
    /// The harness lists some skills as plain commands, or none: keep folder
    /// scans for running sessions.
    pub keeps_scanned_skills: bool,
}

const NONE: &[&str] = &[];

const fn profile(prefix: &'static str, owner: &'static str) -> SkillProfile {
    SkillProfile {
        skill_prefix: prefix,
        skill_source_owner: owner,
        skill_name_prefix: None,
        reads_skill_folders_of: NONE,
        reads_project_skill_folders_of: NONE,
        skips_shared_skill_folders: false,
        skips_shared_home_skill_folders: false,
        keeps_scanned_skills: false,
    }
}

// Both lines read `.claude/skills` beside their own folders, and 2.x reports no skill as a command.
const OPENCODE_PROFILE: SkillProfile = SkillProfile {
    skill_prefix: "/",
    skill_source_owner: "opencode",
    skill_name_prefix: None,
    reads_skill_folders_of: &["claude-code"],
    reads_project_skill_folders_of: NONE,
    skips_shared_skill_folders: false,
    skips_shared_home_skill_folders: false,
    keeps_scanned_skills: true,
};

/// Every chat agent Orca lists, in its order, with its profile or `None`
/// (Orca `NATIVE_CHAT_AGENT_PROFILES`). `None` means no folder scan runs: the
/// agent reports its own skills at rest or cannot invoke them from a chat.
/// Orca's `claude` is our `claude-code`.
const PROFILES: &[(&str, Option<SkillProfile>)] = &[
    ("codex", Some(profile("$", "codex"))),
    // Claude Code loads `.claude` skill folders and plugins only; OpenClaude also reads ~/.agents/skills.
    (
        "claude-code",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "claude-code",
            skill_name_prefix: None,
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: true,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    ("openclaude", Some(profile("/", "claude-code"))),
    ("opencode", Some(OPENCODE_PROFILE)),
    // Cursor's ACP reports skills only once a session starts, so resting chats rely on the scan.
    (
        "cursor",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "cursor",
            skill_name_prefix: None,
            reads_skill_folders_of: &["claude-code", "codex", "grok"],
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    ("opencode2", Some(OPENCODE_PROFILE)),
    // agy reports its skills as commands; it also reads Gemini CLI's `~/.gemini/skills`.
    (
        "antigravity",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "antigravity",
            skill_name_prefix: None,
            reads_skill_folders_of: &["gemini"],
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: true,
        }),
    ),
    ("grok", Some(profile("/", "grok"))),
    // Pi expands only `/skill:<name>`; a bare `/<name>` reaches the model as text.
    (
        "pi",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "pi",
            skill_name_prefix: Some("skill:"),
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    // Copilot reads Claude's project skills, not its home ones, and reports skills only in a session.
    (
        "copilot",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "copilot",
            skill_name_prefix: None,
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: &["claude-code"],
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    // Auggie, built on Pi, expands only `/skill:<name>` and reports no skills; it reads `.claude` too.
    (
        "aug",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "aug",
            skill_name_prefix: Some("skill:"),
            reads_skill_folders_of: &["claude-code"],
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    // Hermes loads ~/.hermes/skills (project roots require explicit trust); its ACP advertises
    // built-ins only, so running chats keep the folder scan.
    (
        "hermes",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "hermes",
            skill_name_prefix: None,
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: true,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: true,
        }),
    ),
    // Both report their user and project skills as `skill:<name>`, at rest too.
    ("kimi", None),
    // Kiro loads `.kiro/skills` only (never `.agents/skills`) and reports skills once a session starts.
    (
        "kiro",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "kiro",
            skill_name_prefix: None,
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: true,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    // Goose reports its skills as commands, at rest too.
    ("goose", None),
    // Orca knows no skill folders of theirs; their sessions report what they load as commands.
    ("kilo", None),
    ("mimo-code", None),
    // OMP expands `/skill:<name>` from its own roots, `.agents/skills`, and project folders of
    // Claude, Codex, and OpenCode; once a session reports commands, that list stays authoritative.
    (
        "omp",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "omp",
            skill_name_prefix: Some("skill:"),
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: &["claude-code", "codex", "opencode"],
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: false,
        }),
    ),
    // No folder scan until Gemini's ACP is checked to load a picked skill.
    ("gemini", None),
    // Droid reports skills only once a session starts, so resting chats rely on the scan.
    ("droid", Some(profile("/", "droid"))),
    // Qwen lists its skills as commands once a session runs; Orca knows none of its skill folders.
    ("qwen-code", None),
    // Cline's ACP reports no commands and sends a `/word` to the model as text.
    ("cline", None),
    // Devin reports skills only once a session starts, so resting chats rely on the scan.
    ("devin", Some(profile("/", "devin"))),
    // CodeBuddy reports skills only once a session starts, so resting chats rely on the scan.
    ("codebuddy", Some(profile("/", "codebuddy"))),
    // DSH's ACP has no slash protocol, but its own pre-step expands a `/name` from the message text.
    (
        "dsh",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "dsh",
            skill_name_prefix: None,
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: false,
            keeps_scanned_skills: true,
        }),
    ),
    // Orca knows no Qoder CN skill folders yet; live sessions report their own commands.
    ("qoder-cn", None),
    // Freehand loads `$FREEHAND_HOME/skills` (default `~/.freehand/skills`) and
    // per-project `.agents/skills` + `.freehand/skills`; its ACP emits no
    // `available_commands_update`, so running chats keep the folder scan.
    (
        "freehand",
        Some(SkillProfile {
            skill_prefix: "/",
            skill_source_owner: "freehand",
            skill_name_prefix: None,
            reads_skill_folders_of: NONE,
            reads_project_skill_folders_of: NONE,
            skips_shared_skill_folders: false,
            skips_shared_home_skill_folders: true,
            keeps_scanned_skills: true,
        }),
    ),
];

/// The skill profile of a harness preset (Orca `getNativeChatAgentProfile`):
/// `None` when no folder scan runs for it — the agents Orca lists with a null
/// profile, and the presets it lists not at all (`amp`, `qoder`,
/// `mistral-vibe`, `muse`, `minimax-code`, `autohand`, `command-code`,
/// `openclaw`, `ante`, `junie`, `glm-acp-agent`).
pub fn skill_profile_for(preset: &str) -> Option<&'static SkillProfile> {
    PROFILES
        .iter()
        .find(|(id, _)| *id == preset)
        .and_then(|(_, profile)| profile.as_ref())
}

/// Every id in the profile table, with or without a profile.
pub fn profile_ids() -> Vec<&'static str> {
    PROFILES.iter().map(|(id, _)| *id).collect()
}

/// Every id that has a profile, in table order.
pub fn scanned_profile_ids() -> Vec<&'static str> {
    PROFILES
        .iter()
        .filter(|(_, profile)| profile.is_some())
        .map(|(id, _)| *id)
        .collect()
}

/// Whether `skill` under `source` reaches `profile`'s agent (Orca
/// `readsSkillSource`): shared roots unless the profile sets
/// `skipsSharedSkillFolders`, its own, and the skill folders of agents it
/// also reads — without their plugins or the skills they bundle.
pub fn reads_skill_source(
    profile: &SkillProfile,
    source: &SkillSourceInfo,
    skill_source_kind: SkillSourceKind,
) -> bool {
    let Some(owner) = source.owner else {
        if profile.skips_shared_skill_folders {
            return false;
        }
        return !(profile.skips_shared_home_skill_folders
            && source.source_kind == SkillSourceKind::Home);
    };
    if owner == profile.skill_source_owner {
        return source.readers != Some(SkillReaders::Borrowers);
    }
    let borrowed = profile.reads_skill_folders_of.contains(&owner)
        || (source.source_kind == SkillSourceKind::Repo
            && profile.reads_project_skill_folders_of.contains(&owner));
    borrowed
        && source.readers != Some(SkillReaders::Owner)
        && source.source_kind != SkillSourceKind::Plugin
        && skill_source_kind != SkillSourceKind::Bundled
}

/// Whether another agent reads `owner`'s home skill folders, so its default
/// home still matters when the owner's own is relocated (Orca
/// `isSkillFolderOwnerOthersRead`).
pub fn is_skill_folder_owner_others_read(owner: &str) -> bool {
    PROFILES.iter().any(|(_, profile)| {
        profile
            .as_ref()
            .is_some_and(|profile| profile.reads_skill_folders_of.contains(&owner))
    })
}

/// Whether `skill` reaches `preset`'s harness through any of the scan's
/// sources (Orca `isNativeChatSkillForAgent`).
///
/// Canonical dedup can hide alternate symlink roots, and two sources can share
/// a path (a project in the home folder); any one that grants visibility
/// counts, whatever the scan order. Without sources, only Codex is answered,
/// from the skill's provider tags.
pub fn skill_visible_to(
    preset: &str,
    skill: &DiscoveredSkill,
    sources: &[SkillScanSource],
) -> bool {
    let Some(profile) = skill_profile_for(preset) else {
        return false;
    };
    if sources.is_empty() {
        return preset == "codex"
            && (skill.providers.contains(&SkillProviderTag::Codex)
                || skill.providers.contains(&SkillProviderTag::AgentSkills));
    }
    let root_paths = if skill.root_paths.is_empty() {
        std::slice::from_ref(&skill.root_path)
    } else {
        &skill.root_paths[..]
    };
    root_paths.iter().any(|root_path| {
        sources.iter().any(|source| {
            source.path == *root_path
                && reads_skill_source(profile, &source.info(), skill.source_kind)
        })
    })
}

/// The presets in `presets` (every profile when empty) whose harness reads
/// `skill`: the value of [`DiscoveredSkill::visible_to`].
pub fn visible_to(
    skill: &DiscoveredSkill,
    sources: &[SkillScanSource],
    presets: &[String],
) -> Vec<String> {
    let candidates: Vec<&str> = if presets.is_empty() {
        scanned_profile_ids()
    } else {
        presets
            .iter()
            .map(String::as_str)
            .filter(|preset| skill_profile_for(preset).is_some())
            .collect()
    };
    candidates
        .into_iter()
        .filter(|preset| skill_visible_to(preset, skill, sources))
        .map(ToOwned::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::skills::types::{SkillReaders, SkillScope, SkillSourceInfo};

    fn info(
        owner: Option<&str>,
        source_kind: SkillSourceKind,
        readers: Option<SkillReaders>,
    ) -> SkillSourceInfo<'_> {
        SkillSourceInfo {
            owner,
            source_kind,
            readers,
        }
    }

    fn reads(preset: &str, source: &SkillSourceInfo, kind: SkillSourceKind) -> bool {
        reads_skill_source(skill_profile_for(preset).unwrap(), source, kind)
    }

    const HOME: SkillSourceKind = SkillSourceKind::Home;
    const REPO: SkillSourceKind = SkillSourceKind::Repo;

    #[test]
    fn every_harness_has_its_profile_or_none() {
        // The full per-harness matrix, in Orca's table order.
        let matrix: Vec<(&str, &str, &str, Option<&str>, &[&str], &[&str], bool, bool)> = vec![
            ("codex", "$", "codex", None, &[], &[], false, false),
            (
                "claude-code",
                "/",
                "claude-code",
                None,
                &[],
                &[],
                true,
                false,
            ),
            (
                "openclaude",
                "/",
                "claude-code",
                None,
                &[],
                &[],
                false,
                false,
            ),
            (
                "opencode",
                "/",
                "opencode",
                None,
                &["claude-code"],
                &[],
                false,
                true,
            ),
            (
                "cursor",
                "/",
                "cursor",
                None,
                &["claude-code", "codex", "grok"],
                &[],
                false,
                false,
            ),
            (
                "opencode2",
                "/",
                "opencode",
                None,
                &["claude-code"],
                &[],
                false,
                true,
            ),
            (
                "antigravity",
                "/",
                "antigravity",
                None,
                &["gemini"],
                &[],
                false,
                true,
            ),
            ("grok", "/", "grok", None, &[], &[], false, false),
            ("pi", "/", "pi", Some("skill:"), &[], &[], false, false),
            (
                "copilot",
                "/",
                "copilot",
                None,
                &[],
                &["claude-code"],
                false,
                false,
            ),
            (
                "aug",
                "/",
                "aug",
                Some("skill:"),
                &["claude-code"],
                &[],
                false,
                false,
            ),
            ("hermes", "/", "hermes", None, &[], &[], true, true),
            ("kiro", "/", "kiro", None, &[], &[], true, false),
            (
                "omp",
                "/",
                "omp",
                Some("skill:"),
                &[],
                &["claude-code", "codex", "opencode"],
                false,
                false,
            ),
            ("droid", "/", "droid", None, &[], &[], false, false),
            ("devin", "/", "devin", None, &[], &[], false, false),
            ("codebuddy", "/", "codebuddy", None, &[], &[], false, false),
            ("dsh", "/", "dsh", None, &[], &[], false, true),
            ("freehand", "/", "freehand", None, &[], &[], false, true),
        ];
        assert_eq!(
            profile_ids(),
            vec![
                "codex",
                "claude-code",
                "openclaude",
                "opencode",
                "cursor",
                "opencode2",
                "antigravity",
                "grok",
                "pi",
                "copilot",
                "aug",
                "hermes",
                "kimi",
                "kiro",
                "goose",
                "kilo",
                "mimo-code",
                "omp",
                "gemini",
                "droid",
                "qwen-code",
                "cline",
                "devin",
                "codebuddy",
                "dsh",
                "qoder-cn",
                "freehand",
            ]
        );
        for (id, prefix, owner, name_prefix, folders, project_folders, skips, keeps) in matrix {
            let profile = skill_profile_for(id).unwrap_or_else(|| panic!("{id} has a profile"));
            assert_eq!(profile.skill_prefix, prefix, "{id}");
            assert_eq!(profile.skill_source_owner, owner, "{id}");
            assert_eq!(profile.skill_name_prefix, name_prefix, "{id}");
            assert_eq!(profile.reads_skill_folders_of, folders, "{id}");
            assert_eq!(
                profile.reads_project_skill_folders_of, project_folders,
                "{id}"
            );
            assert_eq!(profile.skips_shared_skill_folders, skips, "{id}");
            assert_eq!(profile.keeps_scanned_skills, keeps, "{id}");
        }
        // Null profiles: no folder scan runs.
        for id in [
            "kimi",
            "goose",
            "kilo",
            "mimo-code",
            "gemini",
            "qwen-code",
            "cline",
            "qoder-cn",
        ] {
            assert!(skill_profile_for(id).is_none(), "{id}");
        }
        // Presets Orca's table does not list at all.
        for id in [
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
            "claude",
            "",
        ] {
            assert!(skill_profile_for(id).is_none(), "{id}");
        }
        // keepsScannedSkills agrees with the dialect module's list.
        for id in scanned_profile_ids() {
            assert_eq!(
                skill_profile_for(id).unwrap().keeps_scanned_skills,
                crate::dialect::keeps_scanned_skills(Some(id)),
                "{id}"
            );
        }
    }

    #[test]
    fn shared_roots_reach_everyone_but_the_skipper() {
        let shared = info(None, HOME, None);
        assert!(reads("codex", &shared, HOME));
        assert!(
            !reads("claude-code", &shared, HOME),
            "Claude loads .claude only"
        );
        assert!(
            reads("openclaude", &shared, HOME),
            "OpenClaude also reads ~/.agents/skills"
        );
        assert!(!reads("kiro", &shared, HOME));
        assert!(!reads("hermes", &shared, HOME));
        // DSH's harness expands a /name from the prompt text, so shared skills are offered.
        assert!(reads("dsh", &shared, HOME));
        assert!(reads("omp", &shared, HOME));
        assert!(reads("cursor", &shared, HOME));
        // Freehand skips home-level ~/.agents/skills, but reads project-level .agents/skills.
        assert!(!reads("freehand", &shared, HOME));
        assert!(reads("freehand", &info(None, REPO, None), REPO));
        assert!(reads("freehand", &info(Some("freehand"), HOME, None), HOME));
        assert!(reads("freehand", &info(Some("freehand"), REPO, None), REPO));
    }

    #[test]
    fn own_roots_reach_the_owner_and_its_borrowers() {
        let claude_home = info(Some("claude-code"), HOME, None);
        assert!(reads("claude-code", &claude_home, HOME));
        assert!(!reads("codex", &claude_home, HOME));
        // OpenCode and Auggie read Claude's home folder; Copilot only its project one.
        assert!(reads("opencode", &claude_home, HOME));
        assert!(reads("aug", &claude_home, HOME));
        assert!(!reads("copilot", &claude_home, HOME));
        assert!(reads("cursor", &claude_home, HOME));
        let claude_repo = info(Some("claude-code"), REPO, None);
        assert!(reads("copilot", &claude_repo, HOME));
        assert!(reads("omp", &claude_repo, HOME));
        assert!(reads("codex", &info(Some("codex"), HOME, None), HOME));
        assert!(reads("cursor", &info(Some("codex"), HOME, None), HOME));
        assert!(!reads("opencode", &info(Some("codex"), HOME, None), HOME));

        // A borrowed agent's plugin skills and built-ins never reach the borrower.
        assert!(!reads(
            "opencode",
            &info(Some("claude-code"), SkillSourceKind::Plugin, None),
            HOME
        ));
        assert!(!reads(
            "antigravity",
            &info(Some("gemini"), HOME, None),
            SkillSourceKind::Bundled
        ));
        assert!(reads(
            "antigravity",
            &info(Some("gemini"), REPO, None),
            HOME
        ));
    }

    #[test]
    fn relocated_homes_split_owner_from_borrowers() {
        let relocated = info(Some("claude-code"), HOME, Some(SkillReaders::Owner));
        assert!(reads("claude-code", &relocated, HOME));
        assert!(!reads("opencode", &relocated, HOME));
        assert!(!reads("cursor", &relocated, HOME));
        let default = info(Some("claude-code"), HOME, Some(SkillReaders::Borrowers));
        assert!(!reads("claude-code", &default, HOME));
        assert!(reads("opencode", &default, HOME));
        assert!(reads("aug", &default, HOME));
    }

    #[test]
    fn owners_others_read() {
        assert!(is_skill_folder_owner_others_read("claude-code"));
        assert!(is_skill_folder_owner_others_read("gemini"));
        assert!(is_skill_folder_owner_others_read("grok"));
        assert!(!is_skill_folder_owner_others_read("kiro"));
        // Cursor reads Codex's home folder; OpenCode is only in OMP's project-folder list.
        assert!(is_skill_folder_owner_others_read("codex"));
        assert!(
            !is_skill_folder_owner_others_read("opencode"),
            "project folders only"
        );
    }

    fn skill(root_paths: Vec<&str>, kind: SkillSourceKind) -> DiscoveredSkill {
        DiscoveredSkill {
            id: String::new(),
            name: "demo-save".into(),
            description: None,
            providers: vec![SkillProviderTag::AgentSkills],
            source_kind: kind,
            source_label: String::new(),
            plugin_name: None,
            root_path: root_paths[0].into(),
            root_paths: root_paths.iter().map(PathBuf::from).collect(),
            directory_path: PathBuf::new(),
            skill_file_path: PathBuf::new(),
            scope: SkillScope::Global,
            visible_to: Vec::new(),
            updated_at: None,
        }
    }

    fn source(path: &str, owner: Option<&str>, kind: SkillSourceKind) -> SkillScanSource {
        SkillScanSource {
            id: path.into(),
            label: path.into(),
            path: path.into(),
            source_kind: kind,
            plugin_name: None,
            providers: Vec::new(),
            owner: owner.map(ToOwned::to_owned),
            readers: None,
            exists: true,
            skipped_reason: None,
        }
    }

    #[test]
    fn visibility_needs_one_granting_root_among_all_of_them() {
        let sources = vec![
            source("/home/u/.agents/skills", None, HOME),
            source("/home/u/.claude/skills", Some("claude-code"), HOME),
            source("/home/u/.kiro/skills", Some("kiro"), HOME),
            source("/home/u/.omp/agent/skills", Some("omp"), HOME),
            source("/home/u/.hermes/skills", Some("hermes"), HOME),
            source("/repo/.omp/skills", Some("omp"), REPO),
            source("/repo/.claude/skills", Some("claude-code"), REPO),
            source("/bot/linked/skills", None, REPO),
        ];
        let agents_home = vec!["/home/u/.agents/skills"];
        // Shared .agents/skills is hidden from Claude and Kiro unless linked into their own root.
        assert!(!skill_visible_to(
            "claude-code",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        assert!(skill_visible_to(
            "claude-code",
            &skill(
                vec!["/home/u/.agents/skills", "/home/u/.claude/skills"],
                HOME
            ),
            &sources
        ));
        assert!(!skill_visible_to(
            "kiro",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        assert!(skill_visible_to(
            "kiro",
            &skill(vec!["/home/u/.kiro/skills"], HOME),
            &sources
        ));
        assert!(skill_visible_to(
            "dsh",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        // OMP: own, shared and borrowed project skills, never a home-only foreign root.
        assert!(skill_visible_to(
            "omp",
            &skill(vec!["/home/u/.omp/agent/skills"], HOME),
            &sources
        ));
        assert!(skill_visible_to(
            "omp",
            &skill(vec!["/repo/.omp/skills"], REPO),
            &sources
        ));
        assert!(skill_visible_to(
            "omp",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        assert!(skill_visible_to(
            "omp",
            &skill(vec!["/repo/.claude/skills"], REPO),
            &sources
        ));
        assert!(!skill_visible_to(
            "omp",
            &skill(vec!["/home/u/.claude/skills"], HOME),
            &sources
        ));
        // Hermes: home skills, not unlinked shared or bot roots.
        assert!(skill_visible_to(
            "hermes",
            &skill(vec!["/home/u/.hermes/skills"], HOME),
            &sources
        ));
        assert!(!skill_visible_to(
            "hermes",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        assert!(!skill_visible_to(
            "hermes",
            &skill(vec!["/bot/linked/skills"], REPO),
            &sources
        ));
        // No profile, no visibility.
        assert!(!skill_visible_to(
            "kimi",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        assert!(!skill_visible_to(
            "amp",
            &skill(agents_home.clone(), HOME),
            &sources
        ));
        // Without sources only Codex is answered, from the provider tags.
        assert!(skill_visible_to(
            "codex",
            &skill(agents_home.clone(), HOME),
            &[]
        ));
        assert!(!skill_visible_to(
            "cursor",
            &skill(agents_home.clone(), HOME),
            &[]
        ));
        let mut codex_only = skill(agents_home.clone(), HOME);
        codex_only.providers = vec![SkillProviderTag::Codex];
        assert!(skill_visible_to("codex", &codex_only, &[]));
        let mut untagged = skill(agents_home, HOME);
        untagged.providers = Vec::new();
        assert!(!skill_visible_to("codex", &untagged, &[]));

        let shared = skill(vec!["/home/u/.agents/skills"], HOME);
        assert_eq!(
            visible_to(&shared, &sources, &[]),
            vec![
                "codex",
                "openclaude",
                "opencode",
                "cursor",
                "opencode2",
                "antigravity",
                "grok",
                "pi",
                "copilot",
                "aug",
                "omp",
                "droid",
                "devin",
                "codebuddy",
                "dsh"
            ]
        );
        assert_eq!(
            visible_to(
                &shared,
                &sources,
                &["claude-code", "codex", "kimi", "amp"].map(String::from),
            ),
            vec!["codex"]
        );
    }
}
