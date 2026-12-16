//! Skill discovery: which folders are scanned, how deep, what is ignored,
//! and what a scan finds.
//!
//! Port of Orca's `main/skills/discovery/*` (`skill-discovery-sources.ts`,
//! `skill-native-discovery.ts`, `skill-root-file-walk.ts`,
//! `skill-directory-read-ahead.ts`, `skill-discovery-classification.ts`,
//! `skill-relocated-home-roots.ts`, `skill-root-unreadable.ts`,
//! `skill-discovery-summary.ts`, `skill-summary-shared-reads.ts`,
//! `skill-scan-coalescer.ts`) and `shared/skills/discovery/
//! skill-discovery-depth.ts`. The WSL half of Orca's discovery, its scan
//! coalescer's shed budget, and its bundled-skill renames are not ported.
//!
//! Adaptations, each marked where it applies:
//! a bot's linked-skills folder is an explicit [`SkillScanRequest::extra_roots`]
//! entry; an unreadable root is recorded as [`crate::skills::types::SkippedReason::Unavailable`]
//! where a fresh Orca scan reads it as empty; `stablePathId` is SHA-256, not
//! SHA-1, and the display collation is case-insensitive only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::dialect::{invoke_name, invoke_prefix};
use crate::types::{AvailableCommand, CommandKind, CommandSource};

use super::frontmatter::read_skill_summary;
use super::plugins::stable_path_id;
use super::profiles::{is_skill_folder_owner_others_read, visible_to};
use super::providers::{
    resolve_environment_home_skills_root, resolve_environment_skill_provider_roots,
    resolve_hermes_skills_root, resolve_xdg_config_home,
};
use super::types::{
    DiscoveredSkill, Frontmatter, SkillDiscoveryResult, SkillProviderTag, SkillReaders,
    SkillScanRoot, SkillScanSource, SkillScope, SkillSourceKind, SkillSummary,
};

/// The file that makes a folder a skill (Orca `SKILL_FILE_NAME`).
pub const SKILL_FILE_NAME: &str = "SKILL.md";

/// Segments a `SKILL.md` may sit below its root (Orca `SKILL_FILE_MAX_DEPTH`,
/// `PLUGIN_SKILL_FILE_MAX_DEPTH`): native walkers count directories, so the
/// folder depth is one less.
pub const SKILL_FILE_MAX_DEPTH: usize = 5;
pub const PLUGIN_SKILL_FILE_MAX_DEPTH: usize = 10;

/// How deep below a root a `SKILL.md` is looked for.
pub fn skill_file_max_depth(kind: SkillSourceKind) -> usize {
    if kind == SkillSourceKind::Plugin {
        PLUGIN_SKILL_FILE_MAX_DEPTH
    } else {
        SKILL_FILE_MAX_DEPTH
    }
}

/// How deep below a root a skill folder is looked for.
pub fn skill_directory_max_depth(kind: SkillSourceKind) -> usize {
    skill_file_max_depth(kind) - 1
}

/// Share fixed home-root scans across workspace panes to bound repeated
/// filesystem walks (Orca `SKILL_ROOT_SCAN_TTL_MS`).
pub const SKILL_ROOT_SCAN_TTL_MS: u64 = 10_000;
/// The cache must hold whole scans or evict itself (Orca
/// `MAX_CACHED_SKILL_ROOTS`).
pub const MAX_CACHED_SKILL_ROOTS: usize = 1_024;
/// Cap logged root ids as repos grow (Orca `MAX_LOGGED_ROOT_IDS`).
pub const MAX_LOGGED_ROOT_IDS: usize = 12;
/// Unavailable roots are unknown, not empty; retain last answers briefly
/// without pinning permanently dead roots (Orca
/// `LAST_KNOWN_ROOT_SCAN_RETENTION_MS`).
pub const LAST_KNOWN_ROOT_SCAN_RETENTION_MS: u64 = 5 * 60_000;
/// A home on an unresponsive mount must not hold up every other root (Orca
/// `SAME_FOLDER_CHECK_TIMEOUT_MS`).
const SAME_FOLDER_CHECK_TIMEOUT: Duration = Duration::from_secs(1);

/// An entry of a skills folder that an in-flight transaction owns, so a walk
/// skips it and an in-flight skill cannot appear twice (Orca
/// `isSkillStagingEntryName`, whose `.*.orca-*` shape is quoted in
/// `main/bots/bot-skill-copy-prepare.ts`; the helper itself is outside the
/// sparse checkout). This module's own transactions stage under
/// `.*.autonomics-*`, which is skipped for the same reason.
pub fn is_skill_staging_entry_name(name: &str) -> bool {
    name.starts_with('.') && (name.contains(".orca-") || name.contains(".autonomics-"))
}

/// Folder names Claude's folder sync scratches in, which a walk never enters
/// (Orca `CLAUDE_SYNC_SCRATCH_DIRECTORY_NAMES`). The list lives in
/// `main/skills/filesystem/skill-transaction-staging-names.ts`, outside the
/// sparse checkout, so it is empty here: nothing is skipped in its place.
pub const CLAUDE_SYNC_SCRATCH_DIRECTORY_NAMES: &[&str] = &[];

/// Whether a walk enters a Claude folder-sync scratch directory.
pub fn is_claude_sync_scratch_directory(name: &str) -> bool {
    CLAUDE_SYNC_SCRATCH_DIRECTORY_NAMES.contains(&name)
}

/// Codex's own walk skips hidden folders; stopping at a skill folder skips its
/// references and scripts (Orca `SkillFileWalkOptions`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkillFileWalkOptions {
    pub skip_hidden_directories: bool,
    pub stop_at_skill_directories: bool,
    /// Fail with [`SkillRootUnreadable`] when the root fails to list for any
    /// reason but absence.
    pub reject_unreadable_root: bool,
}

/// A root that exists but cannot be read holds unknown skills, not none
/// (Orca `SkillRootUnreadableError`).
#[derive(Debug)]
pub struct SkillRootUnreadable(pub io::Error);

impl std::fmt::Display for SkillRootUnreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Skill root could not be read: {}", self.0)
    }
}

/// Confirmed absence: `ENOENT` and `ENOTDIR` (Orca `isDefinitiveAbsence`).
fn is_definitive_absence(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Whether `child` sits at most `max_depth` segments below `root` (Orca
/// `isWithinDepth`): `..cache` is a valid child name, only a real parent
/// traversal escapes.
fn is_within_depth(root: &Path, child: &Path, max_depth: usize) -> bool {
    let relative = match lexical_relative(root, child) {
        Some(relative) => relative,
        None => return false,
    };
    let depth = relative
        .components()
        .filter(|component| matches!(component, Component::Normal(_)))
        .count();
    depth <= max_depth
}

/// The components of `child` below `root` when `root` is a lexical prefix of
/// it; `None` otherwise (a parent traversal or another root).
fn lexical_relative(root: &Path, child: &Path) -> Option<PathBuf> {
    let mut relative = PathBuf::new();
    let mut child_components = child.components().peekable();
    for component in root.components() {
        if child_components.next() != Some(component) {
            return None;
        }
    }
    // A `..` at the tail of the child escapes the root.
    if child_components.clone().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    for component in child_components {
        if matches!(component, Component::CurDir) {
            continue;
        }
        relative.push(component);
    }
    Some(relative)
}

/// One directory entry, by its own type (a link is a link).
struct Entry {
    name: String,
    kind: std::fs::FileType,
}

fn holds_skill_file(entries: &[Entry]) -> bool {
    entries
        .iter()
        .any(|entry| entry.name == SKILL_FILE_NAME && !entry.kind.is_dir())
}

fn enters_directory(name: &str, options: &SkillFileWalkOptions) -> bool {
    !(name == SKILL_FILE_NAME
        || is_skill_staging_entry_name(name)
        || is_claude_sync_scratch_directory(name)
        || (options.skip_hidden_directories && name.starts_with('.')))
}

/// Entry indexes of the plain child directories a walk enters.
fn entered_child_indexes(
    root: &Path,
    max_depth: usize,
    dir_path: &Path,
    entries: &[Entry],
    options: &SkillFileWalkOptions,
) -> Vec<usize> {
    if options.stop_at_skill_directories && holds_skill_file(entries) {
        return Vec::new();
    }
    let mut indexes = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !entry.kind.is_dir() || !enters_directory(&entry.name, options) {
            continue;
        }
        // Directory entry names add one segment, so siblings share the depth verdict.
        if !is_within_depth(root, &dir_path.join(&entry.name), max_depth) {
            return Vec::new();
        }
        indexes.push(index);
    }
    indexes
}

fn visit(
    root: &Path,
    max_depth: usize,
    dir_path: &Path,
    is_root: bool,
    options: &SkillFileWalkOptions,
    visited: &mut HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) -> Result<(), SkillRootUnreadable> {
    let resolved = match std::fs::canonicalize(dir_path) {
        Ok(resolved) => resolved,
        // A path that cannot be resolved is not walked.
        Err(_) => return Ok(()),
    };
    if !visited.insert(resolved) {
        return Ok(());
    }
    let entries = match std::fs::read_dir(dir_path) {
        Ok(read) => read
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let kind = entry.file_type().ok()?;
                Some(Entry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    kind,
                })
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            // Only the root can fail strictly; child failures keep reading as empty.
            if is_root && options.reject_unreadable_root && !is_definitive_absence(&error) {
                return Err(SkillRootUnreadable(error));
            }
            return Ok(());
        }
    };
    let child_indexes: HashSet<usize> =
        entered_child_indexes(root, max_depth, dir_path, &entries, options)
            .into_iter()
            .collect();
    let leaf = options.stop_at_skill_directories && holds_skill_file(&entries);
    for (index, entry) in entries.iter().enumerate() {
        // Hide transaction siblings so in-flight skills cannot appear twice or be deleted again.
        if is_skill_staging_entry_name(&entry.name) {
            continue;
        }
        let entry_path = dir_path.join(&entry.name);
        if entry.name == SKILL_FILE_NAME {
            if entry.kind.is_file() {
                out.push(entry_path);
                continue;
            }
            if entry.kind.is_symlink() {
                // Broken links are not valid skill files.
                if std::fs::metadata(&entry_path).is_ok_and(|meta| meta.is_file()) {
                    out.push(entry_path);
                }
            }
            continue;
        }
        if entry.kind.is_dir() {
            if child_indexes.contains(&index) {
                visit(root, max_depth, &entry_path, false, options, visited, out)?;
            }
            continue;
        }
        if !leaf
            && entry.kind.is_symlink()
            && enters_directory(&entry.name, options)
            && is_within_depth(root, &entry_path, max_depth)
            // Follow provider directory links but guard realpaths against cycles.
            && std::fs::metadata(&entry_path).is_ok_and(|meta| meta.is_dir())
        {
            visit(root, max_depth, &entry_path, false, options, visited, out)?;
        }
    }
    Ok(())
}

/// Every `SKILL.md` under `root` whose folder sits at most `max_depth`
/// segments deep (Orca `findSkillFiles`, whose depth counts directories; a
/// scan passes [`skill_directory_max_depth`]). A real folder is walked once
/// whatever lexical paths reach it, the first one to claim it. Hidden folders
/// are entered, a folder that holds a
/// `SKILL.md` is walked through for nested ones unless
/// [`SkillFileWalkOptions::stop_at_skill_directories`] is set, linked folders
/// are followed with a realpath cycle guard, and a linked `SKILL.md` counts
/// when it resolves to a file.
pub fn find_skill_files(
    root: &Path,
    max_depth: usize,
    options: &SkillFileWalkOptions,
) -> Result<Vec<PathBuf>, SkillRootUnreadable> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    visit(root, max_depth, root, true, options, &mut visited, &mut out)?;
    Ok(out)
}

/// Confirmed absence reads as absent (`Ok(false)`); any other failed root
/// read is unreadable only when `reject_unreadable` (Orca `skillRootExists`).
fn skill_root_exists(
    root_path: &Path,
    reject_unreadable: bool,
) -> Result<bool, SkillRootUnreadable> {
    match std::fs::metadata(root_path) {
        Ok(_) => Ok(true),
        Err(error) if is_definitive_absence(&error) => Ok(false),
        Err(error) if reject_unreadable => Err(SkillRootUnreadable(error)),
        Err(_) => Ok(false),
    }
}

// Home folders these agents also read; they install into the canonical `~/.agents/skills` root
// (Orca `HOME_SKILL_FOLDERS`): owner, label, segments.
const HOME_SKILL_FOLDERS: &[(&str, &str, &[&str])] = &[
    ("gemini", "Gemini CLI home", &[".gemini", "skills"]),
    ("droid", "Droid home", &[".factory", "skills"]),
    ("pi", "Pi home", &[".pi", "agent", "skills"]),
    ("omp", "OMP home", &[".omp", "agent", "skills"]),
    ("qoder", "Qoder home", &[".qoder", "skills"]),
    (
        "prime-agent",
        "Prime Agent home",
        &[".prime", "agent", "skills"],
    ),
    ("copilot", "Copilot home", &[".copilot", "skills"]),
];

// Project folders these agents also read; they install into the canonical `.agents/skills` root
// (Orca `PROJECT_SKILL_FOLDERS`): owner, folder, tags.
const PROJECT_SKILL_FOLDERS: &[(&str, &str, &[SkillProviderTag])] = &[
    ("codex", ".codex", &[SkillProviderTag::Codex]),
    ("cursor", ".cursor", &[SkillProviderTag::AgentSkills]),
    ("droid", ".factory", &[SkillProviderTag::AgentSkills]),
    ("copilot", ".github", &[SkillProviderTag::AgentSkills]),
    ("qoder", ".qoder", &[SkillProviderTag::AgentSkills]),
    ("opencode", ".opencode", &[SkillProviderTag::AgentSkills]),
    (
        "prime-agent",
        ".prime/agent",
        &[SkillProviderTag::AgentSkills],
    ),
    ("omp", ".omp", &[SkillProviderTag::AgentSkills]),
    ("dsh", ".dsh", &[SkillProviderTag::AgentSkills]),
    ("freehand", ".freehand", &[SkillProviderTag::AgentSkills]),
];

fn source(
    id: &str,
    label: &str,
    path: PathBuf,
    source_kind: SkillSourceKind,
    providers: &[SkillProviderTag],
    owner: Option<&str>,
) -> SkillScanRoot {
    SkillScanRoot {
        id: id.to_string(),
        label: label.to_string(),
        path,
        source_kind,
        plugin_name: None,
        providers: providers.to_vec(),
        owner: owner.map(ToOwned::to_owned),
        readers: None,
    }
}

/// The provider home roots: every provider with segments of its own, at its
/// default path or relocated by its `home_env`. A relocated home that other
/// agents borrow (Claude's and Grok's are) is read by its owner alone, and the
/// default one is kept for the borrowers (Orca `providerHomeSources`).
fn provider_home_sources(
    home: &Path,
    overrides: &BTreeMap<&'static str, PathBuf>,
) -> Vec<SkillScanRoot> {
    let mut roots = Vec::new();
    for provider in super::providers::skill_providers() {
        let Some(segments) = provider.global_segments else {
            continue;
        };
        let id = format!("home-{}", provider.id);
        let label = format!("{} home", provider.display_name);
        let providers = SkillProviderTag::for_provider(provider.id);
        let default_path = segments
            .iter()
            .fold(home.to_path_buf(), |path, segment| path.join(segment));
        let relocated = match overrides.get(provider.id) {
            Some(relocated) if *relocated != default_path => relocated.clone(),
            _ => {
                roots.push(source(
                    &id,
                    &label,
                    default_path,
                    SkillSourceKind::Home,
                    providers,
                    Some(provider.id),
                ));
                continue;
            }
        };
        if !is_skill_folder_owner_others_read(provider.id) {
            roots.push(source(
                &id,
                &label,
                relocated,
                SkillSourceKind::Home,
                providers,
                Some(provider.id),
            ));
            continue;
        }
        // Agents that read this owner's folders join them to the user's home, whatever its override says.
        let mut owner = source(
            &id,
            &label,
            relocated,
            SkillSourceKind::Home,
            providers,
            Some(provider.id),
        );
        owner.readers = Some(SkillReaders::Owner);
        let mut borrowers = source(
            &format!("{id}-default"),
            &format!("{label} (default)"),
            default_path,
            SkillSourceKind::Home,
            providers,
            Some(provider.id),
        );
        borrowers.readers = Some(SkillReaders::Borrowers);
        roots.push(owner);
        roots.push(borrowers);
    }
    roots
}

/// The provider workspace roots of a project (Orca `providerRepoSources`).
fn provider_repo_sources(repo_path: &Path, repo_label: &str) -> Vec<SkillScanRoot> {
    super::providers::skill_providers()
        .iter()
        .filter_map(|provider| {
            let segments = provider.workspace_segments?;
            Some(source(
                &format!("repo-{}-{}", provider.id, stable_path_id(repo_path)),
                &format!("{} {}", repo_label, segments[0]),
                segments
                    .iter()
                    .fold(repo_path.to_path_buf(), |path, segment| path.join(segment)),
                SkillSourceKind::Repo,
                SkillProviderTag::for_provider(provider.id),
                Some(provider.id),
            ))
        })
        .collect()
}

/// A linked skills folder's roots (Orca `linkedSkillsFolderSources`): the
/// same links in both of its shapes — Claude loads `.claude/skills` as an
/// added directory, every other agent `skills/`. A folder that holds skills
/// directly, without either, is read as one root that every harness reading
/// shared roots sees (Orca only knows the first shape; this is the same
/// scan of a folder a caller already has).
pub fn linked_skills_folder_sources(folder: &Path) -> Vec<SkillScanRoot> {
    let id = stable_path_id(folder);
    if folder.join("skills").is_dir() || folder.join(".claude").join("skills").is_dir() {
        return vec![
            source(
                &format!("linked-claude-code-{id}"),
                "Linked projects",
                folder.join(".claude").join("skills"),
                SkillSourceKind::Repo,
                &[SkillProviderTag::ClaudeCode],
                Some("claude-code"),
            ),
            source(
                &format!("linked-agents-{id}"),
                "Linked projects",
                folder.join("skills"),
                SkillSourceKind::Repo,
                &[SkillProviderTag::Codex, SkillProviderTag::AgentSkills],
                None,
            ),
        ];
    }
    vec![source(
        &format!("linked-agents-{id}"),
        "Linked projects",
        folder.to_path_buf(),
        SkillSourceKind::Repo,
        &[SkillProviderTag::Codex, SkillProviderTag::AgentSkills],
        None,
    )]
}

/// Every skill folder a scan reads for a user and, optionally, a workspace
/// (Orca `buildSkillDiscoverySources`), in its order: Codex's legacy home, the
/// canonical home root, the Codex plugin cache, the provider homes, the other
/// agents' home folders, DSH, Muse, OpenCode, Hermes, Cursor's built-ins and
/// the Antigravity CLI's folder; then, per workspace, the canonical root, the
/// provider project roots and the other agents' project folders; then each
/// linked folder.
pub fn build_skill_discovery_sources(
    home: &Path,
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
    linked_folders: &[PathBuf],
) -> Vec<SkillScanRoot> {
    let agent_skills: &[SkillProviderTag] = &[SkillProviderTag::AgentSkills];
    let overrides = resolve_environment_skill_provider_roots(home, env);
    // HERMES_HOME, DSH_HOME and XDG_CONFIG_HOME are read from this process's environment view.
    let hermes_skills_root = resolve_hermes_skills_root(home, env);
    let dsh_skills_root = resolve_environment_home_skills_root("DSH_HOME", env)
        .unwrap_or_else(|| home.join(".dsh").join("skills"));
    let xdg_config = resolve_xdg_config_home(home, env);

    let mut roots = vec![
        // Codex reads `.agents/skills` today; this legacy home still holds older installs.
        source(
            "home-codex",
            "Codex home",
            home.join(".codex").join("skills"),
            SkillSourceKind::Home,
            &[SkillProviderTag::Codex],
            Some("codex"),
        ),
        source(
            "home-agents",
            "Agent skills home",
            home.join(".agents").join("skills"),
            SkillSourceKind::Home,
            agent_skills,
            None,
        ),
        source(
            "codex-plugin-cache",
            "Codex plugin cache",
            home.join(".codex").join("plugins").join("cache"),
            SkillSourceKind::Plugin,
            &[SkillProviderTag::Codex, SkillProviderTag::AgentSkills],
            Some("codex"),
        ),
    ];
    // Provider home roots also receive global npx installs; canonical roots alone miss them.
    roots.extend(provider_home_sources(home, &overrides));
    for (owner, label, segments) in HOME_SKILL_FOLDERS {
        roots.push(source(
            &format!("home-{owner}"),
            label,
            segments
                .iter()
                .fold(home.to_path_buf(), |path, segment| path.join(segment)),
            SkillSourceKind::Home,
            agent_skills,
            Some(owner),
        ));
    }
    roots.push(source(
        "home-dsh",
        "DSH home",
        dsh_skills_root,
        SkillSourceKind::Home,
        agent_skills,
        Some("dsh"),
    ));
    roots.push(source(
        "home-muse",
        "Muse home",
        xdg_config.join("muse").join("skills"),
        SkillSourceKind::Home,
        agent_skills,
        Some("muse"),
    ));
    roots.push(source(
        "home-opencode",
        "OpenCode home",
        xdg_config.join("opencode").join("skills"),
        SkillSourceKind::Home,
        agent_skills,
        Some("opencode"),
    ));
    roots.push(source(
        "home-hermes",
        "Hermes home",
        hermes_skills_root,
        SkillSourceKind::Home,
        agent_skills,
        Some("hermes"),
    ));
    // Cursor writes its own built-in skills here; they cannot be deleted like a user's.
    roots.push(source(
        "home-cursor-builtin",
        "Cursor",
        home.join(".cursor").join("skills-cursor"),
        SkillSourceKind::Bundled,
        agent_skills,
        Some("cursor"),
    ));
    // Antigravity also reads its CLI's skill folder beside the `config/skills` install root.
    roots.push(source(
        "home-antigravity-cli",
        "Antigravity CLI home",
        home.join(".gemini").join("antigravity-cli").join("skills"),
        SkillSourceKind::Home,
        agent_skills,
        Some("antigravity"),
    ));

    if let Some(repo_path) = cwd {
        let repo_label = format!("Repo {}", base_name(repo_path));
        roots.push(source(
            &format!("repo-agents-{}", stable_path_id(repo_path)),
            &format!("{repo_label} .agents"),
            repo_path.join(".agents").join("skills"),
            SkillSourceKind::Repo,
            agent_skills,
            None,
        ));
        roots.extend(provider_repo_sources(repo_path, &repo_label));
        for (owner, folder, providers) in PROJECT_SKILL_FOLDERS {
            roots.push(source(
                &format!("repo-{owner}-{}", stable_path_id(repo_path)),
                &format!("{repo_label} {folder}"),
                repo_path.join(folder).join("skills"),
                SkillSourceKind::Repo,
                providers,
                Some(owner),
            ));
        }
    }
    for folder in linked_folders {
        roots.extend(linked_skills_folder_sources(folder));
    }
    roots
}

fn base_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The scope a root's skills sit in: linked folders are linked, project
/// roots are the workspace's, everything else is the user's.
fn scope_of_root(root: &SkillScanRoot) -> SkillScope {
    if root.id.starts_with("linked-") {
        SkillScope::Linked
    } else if root.source_kind == SkillSourceKind::Repo {
        SkillScope::Workspace
    } else {
        SkillScope::Global
    }
}

/// A relocated home that links back to the default one (a managed Claude
/// account's `skills`) is one folder: scan it once, for the owner and the
/// agents that borrow it (Orca `withoutLinkedDefaultHomes`). Unanswered
/// realpaths stay apart.
pub async fn without_linked_default_homes(roots: Vec<SkillScanRoot>) -> Vec<SkillScanRoot> {
    if !roots
        .iter()
        .any(|root| root.readers == Some(SkillReaders::Borrowers))
    {
        return roots;
    }
    let real = |path: PathBuf| async move {
        tokio::time::timeout(
            SAME_FOLDER_CHECK_TIMEOUT,
            tokio::task::spawn_blocking(move || std::fs::canonicalize(path).ok()),
        )
        .await
        .ok()
        .and_then(|resolved| resolved.ok().flatten())
    };
    let mut linked: HashSet<usize> = HashSet::new();
    for (fallback_index, fallback) in roots.iter().enumerate() {
        if fallback.readers != Some(SkillReaders::Borrowers) {
            continue;
        }
        let Some(owner_index) = roots.iter().position(|root| {
            root.readers == Some(SkillReaders::Owner) && root.owner == fallback.owner
        }) else {
            continue;
        };
        let (relocated, default) = tokio::join!(
            real(roots[owner_index].path.clone()),
            real(roots[fallback_index].path.clone())
        );
        if let (Some(relocated), Some(default)) = (relocated, default)
            && relocated == default
        {
            linked.insert(fallback_index);
            linked.insert(owner_index);
        }
    }
    roots
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut root)| {
            if !linked.contains(&index) {
                return Some(root);
            }
            if root.readers == Some(SkillReaders::Borrowers) {
                return None;
            }
            root.readers = None;
            Some(root)
        })
        .collect()
}

/// A skill under a home root's `.system` folder is a harness's own (Orca
/// `sourceKindForSkill`).
fn source_kind_for_skill(root: &SkillScanRoot, skill_file_path: &Path) -> SkillSourceKind {
    if root.source_kind == SkillSourceKind::Home
        && lexical_relative(&root.path, skill_file_path).is_some_and(|relative| {
            relative
                .components()
                .next()
                .is_some_and(|component| component.as_os_str() == ".system")
        })
    {
        return SkillSourceKind::Bundled;
    }
    root.source_kind
}

fn source_label_for_skill(root: &SkillScanRoot, source_kind: SkillSourceKind) -> String {
    if source_kind == SkillSourceKind::Bundled {
        format!("{} bundled", root.label)
    } else {
        root.label.clone()
    }
}

/// One skill as a root scan found it, before canonical dedup (Orca
/// `ScannedSkill`).
#[derive(Debug, Clone)]
struct ScannedSkill {
    canonical_skill_file: PathBuf,
    name: String,
    description: Option<String>,
    providers: Vec<SkillProviderTag>,
    source_kind: SkillSourceKind,
    source_label: String,
    plugin_name: Option<String>,
    root_path: PathBuf,
    directory_path: PathBuf,
    skill_file_path: PathBuf,
    updated_at: Option<u64>,
}

#[derive(Debug)]
struct RootScan {
    exists: bool,
    skills: Vec<ScannedSkill>,
    unavailable: bool,
}

/// Reads each `SKILL.md` once per discovery, however many roots reach it, and
/// reads a file through its own path when the canonical read fails (Orca
/// `readSharedSkillSummary`).
type SummaryReads = HashMap<PathBuf, Option<(SkillSummary, Option<u64>)>>;

fn shared_summary(
    reads: &mut SummaryReads,
    canonical: &Path,
    skill_file: &Path,
) -> Option<(SkillSummary, Option<u64>)> {
    if let Some(cached) = reads.get(canonical) {
        if let Some(cached) = cached {
            return Some(cached.clone());
        }
    } else {
        let read = read_skill_summary(canonical);
        reads.insert(canonical.to_path_buf(), read.clone());
        if let Some(read) = read {
            return Some(read);
        }
    }
    if skill_file == canonical {
        None
    } else {
        read_skill_summary(skill_file)
    }
}

fn scan_root(root: &SkillScanRoot, files: Vec<PathBuf>) -> Vec<ScannedSkill> {
    let mut reads: SummaryReads = HashMap::new();
    files
        .into_iter()
        .filter_map(|skill_file_path| {
            // Canonicalize on the scanning host so symlinked roots cannot duplicate rows.
            let canonical =
                std::fs::canonicalize(&skill_file_path).unwrap_or_else(|_| skill_file_path.clone());
            let directory_path = skill_file_path.parent()?.to_path_buf();
            let (summary, updated_at) = shared_summary(&mut reads, &canonical, &skill_file_path)?;
            let source_kind = source_kind_for_skill(root, &skill_file_path);
            Some(ScannedSkill {
                name: summary
                    .name
                    .clone()
                    .unwrap_or_else(|| base_name(&directory_path)),
                description: summary.description.clone(),
                providers: root.providers.clone(),
                source_label: source_label_for_skill(root, source_kind),
                source_kind,
                plugin_name: root.plugin_name.clone(),
                root_path: root.path.clone(),
                directory_path,
                skill_file_path,
                updated_at,
                canonical_skill_file: canonical,
            })
        })
        .collect()
}

/// Case-insensitive order, a stand-in for `Intl.Collator` with `sensitivity:
/// 'base'` (which also folds accents; nothing here does).
fn collator_key(text: &str) -> String {
    text.to_lowercase()
}

/// Deduplicate canonical files but retain every contributing root for
/// per-agent visibility (Orca `mergeScannedSkill`).
fn merge_scanned_skill(
    seen: &mut HashMap<PathBuf, DiscoveredSkill>,
    scope: SkillScope,
    skill: &ScannedSkill,
) {
    match seen.get_mut(&skill.canonical_skill_file) {
        None => {
            seen.insert(
                skill.canonical_skill_file.clone(),
                DiscoveredSkill {
                    id: stable_path_id(&skill.canonical_skill_file),
                    name: skill.name.clone(),
                    description: skill.description.clone(),
                    providers: skill.providers.clone(),
                    source_kind: skill.source_kind,
                    source_label: skill.source_label.clone(),
                    plugin_name: skill.plugin_name.clone(),
                    root_path: skill.root_path.clone(),
                    root_paths: vec![skill.root_path.clone()],
                    directory_path: skill.directory_path.clone(),
                    skill_file_path: skill.skill_file_path.clone(),
                    scope,
                    visible_to: Vec::new(),
                    updated_at: skill.updated_at,
                },
            );
        }
        Some(existing) => {
            if !existing.root_paths.contains(&skill.root_path) {
                existing.root_paths.push(skill.root_path.clone());
            }
            // Merge all provider tags for visibility.
            for tag in &skill.providers {
                if !existing.providers.contains(tag) {
                    existing.providers.push(*tag);
                }
            }
        }
    }
}

/// Name, then source label, then file path (Orca `sortDiscoveredSkills`).
fn sort_discovered_skills(skills: &mut [DiscoveredSkill]) {
    skills.sort_by(|left, right| {
        collator_key(&left.name)
            .cmp(&collator_key(&right.name))
            .then_with(|| collator_key(&left.source_label).cmp(&collator_key(&right.source_label)))
            .then_with(|| left.skill_file_path.cmp(&right.skill_file_path))
    });
}

/// Label order (Orca `sortSkillDiscoverySources`).
fn sort_skill_discovery_sources(sources: &mut [SkillScanSource]) {
    sources.sort_by_key(|source| collator_key(&source.label));
}

struct CachedRoot {
    at: Instant,
    scan: Arc<RootScan>,
}

/// Shared root scans with a short TTL, and the last answer of each present
/// root for when it turns unreadable (Orca's `rootScans` coalescer and
/// `lastKnownRootScans`). Calls are serialized by [`SCAN_GATE`], so
/// concurrent callers dedupe through the cache instead of racing a walk.
#[derive(Default)]
struct ScanCache {
    fresh: Mutex<HashMap<String, CachedRoot>>,
    last_known: Mutex<HashMap<String, (Instant, Arc<Vec<ScannedSkill>>)>>,
}

impl ScanCache {
    fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn fresh(&self, key: &str) -> Option<Arc<RootScan>> {
        let mut fresh = Self::lock(&self.fresh);
        let cached = fresh.get(key)?;
        if cached.at.elapsed().as_millis() as u64 > SKILL_ROOT_SCAN_TTL_MS {
            fresh.remove(key);
            return None;
        }
        Some(cached.scan.clone())
    }

    fn insert(&self, key: String, scan: Arc<RootScan>) {
        let mut fresh = Self::lock(&self.fresh);
        fresh.retain(|_, cached| cached.at.elapsed().as_millis() as u64 <= SKILL_ROOT_SCAN_TTL_MS);
        while fresh.len() >= MAX_CACHED_SKILL_ROOTS {
            let oldest = fresh
                .iter()
                .min_by_key(|(_, cached)| cached.at)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(oldest) => {
                    fresh.remove(&oldest);
                }
                None => break,
            }
        }
        fresh.insert(
            key,
            CachedRoot {
                at: Instant::now(),
                scan,
            },
        );
    }

    fn last_known(&self, key: &str) -> Option<Arc<Vec<ScannedSkill>>> {
        let last_known = Self::lock(&self.last_known);
        let (at, skills) = last_known.get(key)?;
        if at.elapsed().as_millis() as u64 > LAST_KNOWN_ROOT_SCAN_RETENTION_MS {
            return None;
        }
        Some(skills.clone())
    }

    /// Confirmed absence invalidates retained skills, or a later stall would
    /// resurrect deleted entries.
    fn record(&self, key: &str, scan: &RootScan) {
        let mut last_known = Self::lock(&self.last_known);
        if !scan.exists {
            last_known.remove(key);
            return;
        }
        let skills = Arc::new(scan.skills.clone());
        last_known.insert(key.to_string(), (Instant::now(), skills));
        while last_known.len() > MAX_CACHED_SKILL_ROOTS {
            let oldest = last_known
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(oldest) => {
                    last_known.remove(&oldest);
                }
                None => break,
            }
        }
    }

    fn clear(&self) {
        Self::lock(&self.fresh).clear();
        // Mutation invalidates retained pre-mutation answers too.
        Self::lock(&self.last_known).clear();
    }
}

static SCAN_CACHE: LazyLock<ScanCache> = LazyLock::new(ScanCache::default);
static SCAN_GATE: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Invalidate the shared root scans after skill mutations (Orca
/// `clearSkillRootScanCache` / `clearSkillDiscoveryCaches`).
pub fn clear_skill_scan_cache() {
    SCAN_CACHE.clear();
}

fn root_scan_key(root: &SkillScanRoot) -> String {
    // A path can belong to home and repo roots with different depth; key by sourceKind too.
    format!("{}\u{0}{}", root.source_kind.as_str(), root.path.display())
}

/// One root's answer, shared through the cache. An unreadable root never
/// fails the scan: it answers its last known skills and is marked
/// unavailable, so an empty list never falsely implies an uninstall. Where a
/// fresh Orca scan reads a root whose listing fails as present and empty, it
/// is marked unavailable here as well, so callers can tell the two apart.
async fn scan_root_shared(root: &SkillScanRoot, refresh: bool) -> Arc<RootScan> {
    let key = root_scan_key(root);
    if !refresh && let Some(fresh) = SCAN_CACHE.fresh(&key) {
        return fresh;
    }
    // Only a root still serving retained skills reads strictly, so a permanently unreadable
    // root cannot leave install checks unverifiable.
    let retained = SCAN_CACHE.last_known(&key);
    let strict = retained.as_ref().is_some_and(|skills| !skills.is_empty());
    let fallback = retained.clone();
    let scan = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || {
            scan_root_once(&root, strict, retained.unwrap_or_default())
        })
        .await
        .unwrap_or_else(|_| RootScan {
            exists: true,
            skills: fallback.as_deref().cloned().unwrap_or_default(),
            unavailable: true,
        })
    };
    let scan = Arc::new(scan);
    if !scan.unavailable {
        SCAN_CACHE.record(&key, &scan);
        SCAN_CACHE.insert(key, scan.clone());
    }
    scan
}

fn scan_root_once(
    root: &SkillScanRoot,
    strict: bool,
    retained: Arc<Vec<ScannedSkill>>,
) -> RootScan {
    match skill_root_exists(&root.path, strict) {
        Ok(false) => RootScan {
            exists: false,
            skills: Vec::new(),
            unavailable: false,
        },
        Ok(true) => {
            // Orca's walk takes the folder depth; the file it finds is one deeper.
            let max_depth = skill_directory_max_depth(root.source_kind);
            let options = SkillFileWalkOptions {
                reject_unreadable_root: true,
                ..SkillFileWalkOptions::default()
            };
            match find_skill_files(&root.path, max_depth, &options) {
                Ok(files) => RootScan {
                    exists: true,
                    skills: scan_root(root, files),
                    unavailable: false,
                },
                Err(_) => RootScan {
                    exists: true,
                    skills: Arc::unwrap_or_clone(retained),
                    unavailable: true,
                },
            }
        }
        Err(_) => RootScan {
            exists: true,
            skills: Arc::unwrap_or_clone(retained),
            unavailable: true,
        },
    }
}

/// What to scan (Orca `discoverSkills` arguments, narrowed to a host scan):
/// the user's home, an optional workspace whose project roots and plugin
/// inventory are read, the child-process environment view that relocates
/// agent homes, the linked skills folders of a session, and the harnesses the
/// caller asks about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillScanRequest {
    /// The user's home folder.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub home: PathBuf,
    /// The workspace folder; `None` scans the home roots alone.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Option<String>))]
    pub cwd: Option<PathBuf>,
    /// The environment the harness runs with.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Linked skills folders (a folder holding `skills/` and `.claude/skills/`
    /// links to linked projects' skills), scanned after the other roots.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub extra_roots: Vec<PathBuf>,
    /// The harnesses to compute [`DiscoveredSkill::visible_to`] for; empty
    /// means every harness with a profile.
    #[serde(default)]
    pub presets: Vec<String>,
}

/// Scan the skill folders for a session (Orca `discoverSkills`): every root
/// is read, an unreadable one is recorded on its source, skills reached
/// through several roots are merged by their canonical `SKILL.md`, and each
/// skill lists the harnesses whose profile reads it.
pub async fn scan_skills(req: &SkillScanRequest) -> SkillDiscoveryResult {
    scan_skills_with(req, false).await
}

/// [`scan_skills`] with the shared root scans bypassed (`refresh`), as Orca's
/// `refresh` flag does after known disk changes.
pub async fn scan_skills_with(req: &SkillScanRequest, refresh: bool) -> SkillDiscoveryResult {
    let started = Instant::now();
    let _serialized = SCAN_GATE.lock().await;
    let mut roots =
        build_skill_discovery_sources(&req.home, req.cwd.as_deref(), &req.env, &req.extra_roots);
    // Plugin inventory belongs to explicit workspaces.
    if let Some(cwd) = &req.cwd {
        let home = req.home.clone();
        let cwd = cwd.clone();
        roots.extend(
            tokio::task::spawn_blocking(move || discover_plugin_skill_sources(&home, &cwd))
                .await
                .unwrap_or_default(),
        );
    }
    let roots = without_linked_default_homes(roots).await;
    let scans =
        futures::future::join_all(roots.iter().map(|root| scan_root_shared(root, refresh))).await;

    let sources: Vec<SkillScanSource> = roots
        .iter()
        .zip(scans.iter())
        .map(|(root, scan)| SkillScanSource {
            id: root.id.clone(),
            label: root.label.clone(),
            path: root.path.clone(),
            source_kind: root.source_kind,
            plugin_name: root.plugin_name.clone(),
            providers: root.providers.clone(),
            owner: root.owner.clone(),
            readers: root.readers,
            exists: scan.exists,
            skipped_reason: if scan.unavailable {
                Some(super::types::SkippedReason::Unavailable)
            } else if !scan.exists {
                Some(super::types::SkippedReason::Missing)
            } else {
                None
            },
        })
        .collect();
    let scopes: Vec<SkillScope> = roots.iter().map(scope_of_root).collect();
    let mut seen: HashMap<PathBuf, DiscoveredSkill> = HashMap::new();
    for (scope, scan) in scopes.iter().zip(scans.iter()) {
        for skill in &scan.skills {
            merge_scanned_skill(&mut seen, *scope, skill);
        }
    }
    let mut skills: Vec<DiscoveredSkill> = seen.into_values().collect();
    for skill in &mut skills {
        skill.visible_to = visible_to(skill, &sources, &req.presets);
    }
    sort_discovered_skills(&mut skills);
    let mut sources = sources;
    sort_skill_discovery_sources(&mut sources);

    // Log filesystem work only, using hashed root ids rather than private labels/paths.
    let present: Vec<&str> = roots
        .iter()
        .zip(scans.iter())
        .filter(|(_, scan)| scan.exists)
        .map(|(root, _)| root.id.as_str())
        .collect();
    tracing::info!(
        target: "acp::skills",
        "scan roots={} present={} skills={} ms={} ids={}",
        roots.len(),
        present.len(),
        skills.len(),
        started.elapsed().as_millis(),
        present
            .iter()
            .take(MAX_LOGGED_ROOT_IDS)
            .copied()
            .collect::<Vec<_>>()
            .join(",")
    );
    SkillDiscoveryResult {
        skills,
        sources,
        scanned_at: chrono::Utc::now().timestamp_millis(),
    }
}

pub use super::frontmatter::{
    declared_skill_metadata, parse_skill_frontmatter, summarize_skill_markdown,
};
pub use super::plugins::discover_plugin_skill_sources;

/// The skills a harness can invoke, as the scanned half of its command list:
/// kind `Skill`, source `Scanned`, each with the harness's invoke prefix and
/// its `skill:` name where it expands only that form. A harness with no
/// profile has no folder scan and gets nothing.
pub fn scanned_commands(preset: &str, skills: &[DiscoveredSkill]) -> Vec<AvailableCommand> {
    skills
        .iter()
        .filter(|skill| skill.visible_to.iter().any(|reader| reader == preset))
        .map(|skill| AvailableCommand {
            name: skill.name.clone(),
            kind: CommandKind::Skill,
            source: CommandSource::Scanned,
            invoke_prefix: invoke_prefix(Some(preset)).to_string(),
            invoke_name: invoke_name(Some(preset), &skill.name, CommandKind::Skill),
            description: skill.description.clone(),
            input_hint: None,
            builtin: false,
        })
        .collect()
}

/// Why a skill cannot be deleted (Orca `SkillDeleteBlockReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillDeleteBlockReason {
    Bundled,
    Plugin,
    Unowned,
    Missing,
    Stale,
}

impl SkillDeleteBlockReason {
    /// The English default of each reason (Orca `SKILL_DELETE_BLOCK_MESSAGES`;
    /// Orca's own name is replaced by the harness's).
    pub fn message(&self) -> &'static str {
        match self {
            Self::Bundled => "Bundled with the harness — it would be restored",
            Self::Plugin => "Installed by a plugin — remove the plugin instead",
            Self::Unowned => {
                "This skill lives outside the managed skill folders — delete it where it is stored"
            }
            Self::Missing => "This skill is no longer on disk",
            Self::Stale => "This skill changed since the list was loaded — refresh and try again",
        }
    }
}

/// Advisory: a user's own skill can be deleted, a bundled or plugin one
/// cannot (Orca `skillDeletionEligibility`). First-root-wins classification
/// can hide plugin ownership through symlinks, so the host rechecks all
/// placements before removing anything.
pub fn skill_deletion_eligibility(kind: SkillSourceKind) -> Result<(), SkillDeleteBlockReason> {
    match kind {
        SkillSourceKind::Bundled => Err(SkillDeleteBlockReason::Bundled),
        SkillSourceKind::Plugin => Err(SkillDeleteBlockReason::Plugin),
        SkillSourceKind::Home | SkillSourceKind::Repo => Ok(()),
    }
}

/// Whether a skill of `kind` is deletable (Orca `isSkillDeletable`).
pub fn is_skill_deletable(kind: SkillSourceKind) -> bool {
    skill_deletion_eligibility(kind).is_ok()
}

/// The maximum number of skills one delete request names (Orca
/// `MAX_SKILL_DELETE_BATCH`).
pub const MAX_SKILL_DELETE_BATCH: usize = 512;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::types::SkippedReason;

    /// Every harness whose profile reads a shared root.
    const SHARED_READERS: [&str; 15] = [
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
        "dsh",
    ];

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn skill_doc(name: &str, description: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\n")
    }

    fn names(skills: &[DiscoveredSkill]) -> Vec<&str> {
        skills.iter().map(|skill| skill.name.as_str()).collect()
    }

    fn source_of<'a>(sources: &'a [SkillScanSource], id: &str) -> &'a SkillScanSource {
        sources
            .iter()
            .find(|source| source.id == id)
            .unwrap_or_else(|| panic!("no source {id}"))
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn is_root() -> bool {
        // SAFETY: `getuid` has no preconditions.
        unsafe { libc::getuid() == 0 }
    }

    /// The scan cache is process-wide: tests that read or clear it take turns.
    static CACHE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn cache_guard() -> tokio::sync::MutexGuard<'static, ()> {
        CACHE_TEST_LOCK.lock().await
    }

    #[test]
    fn root_list_follows_orcas_order_and_relocations() {
        let home = Path::new("/home/u");
        let cwd = Path::new("/w/repo");
        let linked = PathBuf::from("/bot/linked");
        let roots = build_skill_discovery_sources(
            home,
            Some(cwd),
            &BTreeMap::new(),
            std::slice::from_ref(&linked),
        );
        let repo = stable_path_id(cwd);
        let link = stable_path_id(&linked);
        let ids: Vec<String> = roots.iter().map(|root| root.id.clone()).collect();
        let expected: Vec<String> = [
            "home-codex",
            "home-agents",
            "codex-plugin-cache",
            "home-claude-code",
            "home-cursor",
            "home-continue",
            "home-trae",
            "home-grok",
            "home-aug",
            "home-zcode",
            "home-codebuddy",
            "home-kiro",
            "home-antigravity",
            "home-openclaude",
            "home-freehand",
            "home-gemini",
            "home-droid",
            "home-pi",
            "home-omp",
            "home-qoder",
            "home-prime-agent",
            "home-copilot",
            "home-dsh",
            "home-muse",
            "home-opencode",
            "home-hermes",
            "home-cursor-builtin",
            "home-antigravity-cli",
        ]
        .iter()
        .map(|id| (*id).to_string())
        .chain(
            [
                "repo-agents",
                "repo-claude-code",
                "repo-continue",
                "repo-trae",
                "repo-grok",
                "repo-aug",
                "repo-codebuddy",
                "repo-kiro",
                "repo-openclaude",
                "repo-codex",
                "repo-cursor",
                "repo-droid",
                "repo-copilot",
                "repo-qoder",
                "repo-opencode",
                "repo-prime-agent",
                "repo-omp",
                "repo-dsh",
                "repo-freehand",
            ]
            .iter()
            .map(|id| format!("{id}-{repo}")),
        )
        .chain(["linked-agents"].iter().map(|id| format!("{id}-{link}")))
        .collect();
        assert_eq!(ids, expected);
        let root = |id: String| {
            roots
                .iter()
                .find(|root| root.id == id)
                .unwrap_or_else(|| panic!("{id}"))
                .clone()
        };
        assert_eq!(
            root("home-claude-code".into()).path,
            home.join(".claude/skills")
        );
        assert_eq!(
            root("home-antigravity".into()).path,
            home.join(".gemini/config/skills")
        );
        assert_eq!(root("home-pi".into()).path, home.join(".pi/agent/skills"));
        assert_eq!(
            root("home-cursor-builtin".into()).path,
            home.join(".cursor/skills-cursor")
        );
        assert_eq!(
            root("home-cursor-builtin".into()).source_kind,
            SkillSourceKind::Bundled
        );
        assert_eq!(
            root("home-antigravity-cli".into()).path,
            home.join(".gemini/antigravity-cli/skills")
        );
        assert_eq!(
            root("home-opencode".into()).path,
            home.join(".config/opencode/skills")
        );
        assert_eq!(
            root("home-muse".into()).path,
            home.join(".config/muse/skills")
        );
        assert_eq!(root("home-dsh".into()).path, home.join(".dsh/skills"));
        assert_eq!(root("home-hermes".into()).path, home.join(".hermes/skills"));
        assert_eq!(
            root("home-freehand".into()).path,
            home.join(".freehand/skills")
        );
        assert_eq!(
            root(format!("repo-freehand-{repo}")).path,
            cwd.join(".freehand/skills")
        );
        assert_eq!(root("home-codex".into()).path, home.join(".codex/skills"));
        assert_eq!(
            root("codex-plugin-cache".into()).path,
            home.join(".codex/plugins/cache")
        );
        assert_eq!(
            root(format!("repo-prime-agent-{repo}")).path,
            cwd.join(".prime/agent/skills")
        );
        assert_eq!(
            root(format!("repo-copilot-{repo}")).path,
            cwd.join(".github/skills")
        );
        assert_eq!(
            root(format!("repo-trae-{repo}")).path,
            cwd.join(".trae/skills")
        );
        assert_eq!(
            root(format!("repo-cursor-{repo}")).label,
            "Repo repo .cursor"
        );
        assert_eq!(
            root(format!("repo-cursor-{repo}")).owner.as_deref(),
            Some("cursor")
        );
        assert_eq!(
            root(format!("repo-cursor-{repo}")).providers,
            vec![SkillProviderTag::AgentSkills]
        );
        assert_eq!(
            root("home-claude-code".into()).providers,
            vec![SkillProviderTag::ClaudeCode]
        );
        let agents = root("home-agents".into());
        assert_eq!(
            (agents.owner.clone(), agents.source_kind),
            (None, SkillSourceKind::Home)
        );
        assert_eq!(root("home-claude-code".into()).label, "Claude Code home");
        // A folder holding skills directly, with neither of Orca's shapes, is one root.
        assert_eq!(root(format!("linked-agents-{link}")).path, linked);
        assert_eq!(linked_skills_folder_sources(&linked).len(), 1);
        assert_eq!(
            root(format!("linked-agents-{link}")).providers,
            vec![SkillProviderTag::Codex, SkillProviderTag::AgentSkills]
        );
        assert_eq!(root(format!("linked-agents-{link}")).owner, None);
        assert_eq!(
            root(format!("linked-agents-{link}")).providers,
            vec![SkillProviderTag::Codex, SkillProviderTag::AgentSkills]
        );
        // Orca's linked skills folder, with `skills/` links in it, is read through both shapes.
        let shaped = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(shaped.path().join("skills")).unwrap();
        let shaped_roots = linked_skills_folder_sources(shaped.path());
        assert_eq!(shaped_roots.len(), 2);
        assert_eq!(shaped_roots[0].path, shaped.path().join(".claude/skills"));
        assert_eq!(shaped_roots[0].owner.as_deref(), Some("claude-code"));
        assert_eq!(shaped_roots[1].path, shaped.path().join("skills"));
        assert_eq!(shaped_roots[1].owner, None);

        // A relocated home others borrow splits into an owner root and a borrowers default.
        let relocated = env(&[
            ("CLAUDE_CONFIG_DIR", "/mnt/account"),
            ("DSH_HOME", "/mnt/dsh"),
            ("XDG_CONFIG_HOME", "/mnt/xdg"),
            ("HERMES_HOME", "/mnt/hermes"),
        ]);
        let roots = build_skill_discovery_sources(home, None, &relocated, &[]);
        let ids: Vec<&str> = roots.iter().map(|root| root.id.as_str()).collect();
        assert_eq!(
            &ids[3..6],
            [
                "home-claude-code",
                "home-claude-code-default",
                "home-cursor"
            ]
        );
        let owner = root_of(&roots, "home-claude-code");
        assert_eq!(owner.path, PathBuf::from("/mnt/account/skills"));
        assert_eq!(owner.readers, Some(SkillReaders::Owner));
        let borrowers = root_of(&roots, "home-claude-code-default");
        assert_eq!(borrowers.path, home.join(".claude/skills"));
        assert_eq!(borrowers.readers, Some(SkillReaders::Borrowers));
        assert_eq!(borrowers.label, "Claude Code home (default)");
        assert_eq!(
            root_of(&roots, "home-dsh").path,
            PathBuf::from("/mnt/dsh/skills")
        );
        assert_eq!(
            root_of(&roots, "home-opencode").path,
            PathBuf::from("/mnt/xdg/opencode/skills")
        );
        assert_eq!(
            root_of(&roots, "home-muse").path,
            PathBuf::from("/mnt/xdg/muse/skills")
        );
        assert_eq!(
            root_of(&roots, "home-hermes").path,
            PathBuf::from("/mnt/hermes/skills")
        );

        // A relocated home nobody borrows is kept alone; the default folder is not scanned.
        let roots =
            build_skill_discovery_sources(home, None, &env(&[("KIRO_HOME", "/mnt/kiro")]), &[]);
        assert_eq!(
            root_of(&roots, "home-kiro").path,
            PathBuf::from("/mnt/kiro/skills")
        );
        assert!(!roots.iter().any(|root| root.id == "home-kiro-default"));
        assert_eq!(root_of(&roots, "home-kiro").readers, None);

        // No workspace: no project roots.
        let roots = build_skill_discovery_sources(home, None, &BTreeMap::new(), &[]);
        assert_eq!(roots.len(), 28);
        assert!(!roots.iter().any(|root| root.id.starts_with("repo-")));
        assert!(
            build_skill_discovery_sources(home, None, &BTreeMap::new(), &[])
                .iter()
                .all(|root| root.plugin_name.is_none())
        );
    }

    fn root_of<'a>(roots: &'a [SkillScanRoot], id: &str) -> &'a SkillScanRoot {
        roots.iter().find(|root| root.id == id).unwrap()
    }

    #[tokio::test]
    async fn same_folder_relocation_is_scanned_once_for_everyone() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        std::fs::create_dir_all(home.join(".claude").join("skills")).unwrap();
        let account = base.path().join("account");
        std::fs::create_dir_all(&account).unwrap();
        let roots = || {
            build_skill_discovery_sources(
                &home,
                None,
                &env(&[("CLAUDE_CONFIG_DIR", account.to_str().unwrap())]),
                &[],
            )
        };
        // Apart while the relocated home is its own folder.
        let folded = without_linked_default_homes(roots()).await;
        let claude: Vec<_> = folded
            .iter()
            .filter(|root| root.owner.as_deref() == Some("claude-code"))
            .collect();
        assert_eq!(
            claude
                .iter()
                .map(|root| (root.id.as_str(), root.readers))
                .collect::<Vec<_>>(),
            vec![
                ("home-claude-code", Some(SkillReaders::Owner)),
                ("home-claude-code-default", Some(SkillReaders::Borrowers)),
            ]
        );
        assert_eq!(folded.len(), roots().len());

        #[cfg(unix)]
        {
            // A relocated home that links back to the default one is one folder.
            std::os::unix::fs::symlink(home.join(".claude").join("skills"), account.join("skills"))
                .unwrap();
            let folded = without_linked_default_homes(roots()).await;
            let claude: Vec<_> = folded
                .iter()
                .filter(|root| root.owner.as_deref() == Some("claude-code"))
                .collect();
            assert_eq!(
                claude
                    .iter()
                    .map(|root| (root.id.as_str(), root.readers))
                    .collect::<Vec<_>>(),
                vec![("home-claude-code", None)]
            );
            assert_eq!(folded.len(), roots().len() - 1);
            // Without a borrowers root nothing is folded.
            assert_eq!(without_linked_default_homes(vec![]).await.len(), 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn walk_depth_ignores_links_and_staging_entries() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        write(&root.join("a").join("SKILL.md"), "a");
        write(&root.join("b").join("c").join("SKILL.md"), "b/c");
        write(
            &root
                .join("d1")
                .join("d2")
                .join("d3")
                .join("d4")
                .join("SKILL.md"),
            "depth 5",
        );
        write(
            &root
                .join("d1")
                .join("d2")
                .join("d3")
                .join("d4")
                .join("d5")
                .join("SKILL.md"),
            "depth 6",
        );
        write(
            &root.join(".hidden").join("SKILL.md"),
            "hidden folder is scanned",
        );
        write(
            &root.join(".git").join("refs").join("SKILL.md"),
            "hidden nested too",
        );
        write(
            &root.join(".demo.autonomics-stage-1-x").join("SKILL.md"),
            "staging",
        );
        write(&root.join(".demo.orca-old-1-2").join("SKILL.md"), "staging");
        write(&root.join("nested").join("SKILL.md"), "a skill");
        write(
            &root.join("nested").join("refs").join("SKILL.md"),
            "a nested skill inside a skill",
        );
        std::fs::create_dir_all(root.join("e")).unwrap();
        std::fs::create_dir_all(root.join("f")).unwrap();
        std::os::unix::fs::symlink(
            root.join("a").join("SKILL.md"),
            root.join("e").join("SKILL.md"),
        )
        .unwrap();
        std::os::unix::fs::symlink(root.join("nowhere"), root.join("f").join("SKILL.md")).unwrap();
        std::os::unix::fs::symlink(root.join("b"), root.join("linked-dir")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("cycle")).unwrap();
        std::fs::create_dir_all(root.join("loop")).unwrap();
        std::os::unix::fs::symlink(root.join("loop"), root.join("loop").join("loop")).unwrap();
        let relative = |files: &[PathBuf]| {
            let mut paths: Vec<String> = files
                .iter()
                .map(|path| {
                    path.strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            paths.sort();
            paths
        };
        // Whichever of `b` and its link claims the real folder first names the skill.
        let through = |paths: &[String]| {
            let own = paths.iter().any(|path| path == "b/c/SKILL.md");
            let link = paths.iter().any(|path| path == "linked-dir/c/SKILL.md");
            assert_ne!(own, link, "exactly one lexical path claims b/c: {paths:?}");
            if own {
                "b/c/SKILL.md"
            } else {
                "linked-dir/c/SKILL.md"
            }
            .to_string()
        };
        let depth = skill_directory_max_depth(SkillSourceKind::Home);
        let paths =
            relative(&find_skill_files(&root, depth, &SkillFileWalkOptions::default()).unwrap());
        let expected = |paths: &[String], tail: &[&str]| {
            [
                ".git/refs/SKILL.md",
                ".hidden/SKILL.md",
                "a/SKILL.md",
                &through(paths),
                "d1/d2/d3/d4/SKILL.md",
                "e/SKILL.md",
            ]
            .into_iter()
            .chain(tail.iter().copied())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>()
        };
        let sorted = |mut paths: Vec<String>| {
            paths.sort();
            paths
        };
        assert_eq!(
            paths,
            sorted(expected(
                &paths,
                &["nested/SKILL.md", "nested/refs/SKILL.md"]
            ))
        );
        // Stopping at a skill folder skips its references and scripts.
        let paths = relative(
            &find_skill_files(
                &root,
                depth,
                &SkillFileWalkOptions {
                    stop_at_skill_directories: true,
                    ..SkillFileWalkOptions::default()
                },
            )
            .unwrap(),
        );
        assert_eq!(paths, sorted(expected(&paths, &["nested/SKILL.md"])));
        let paths = relative(
            &find_skill_files(
                &root,
                depth,
                &SkillFileWalkOptions {
                    skip_hidden_directories: true,
                    ..SkillFileWalkOptions::default()
                },
            )
            .unwrap(),
        );
        assert_eq!(
            paths,
            sorted(
                expected(&paths, &["nested/SKILL.md", "nested/refs/SKILL.md"])
                    .into_iter()
                    .filter(|path| !path.starts_with('.'))
                    .collect::<Vec<_>>(),
            ),
            "hidden folders are not entered"
        );
        // One folder deeper than the walk takes is not entered.
        assert!(!paths.contains(&"d1/d2/d3/d4/d5/SKILL.md".to_string()));
        // A missing root is empty, not an error, even strictly.
        assert!(
            find_skill_files(
                &root.join("missing"),
                5,
                &SkillFileWalkOptions {
                    reject_unreadable_root: true,
                    ..SkillFileWalkOptions::default()
                }
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn depth_and_staging_helpers() {
        let root = Path::new("/r");
        assert!(is_within_depth(
            root,
            &root.join("a/b/c/d/SKILL.md"),
            SKILL_FILE_MAX_DEPTH
        ));
        assert!(!is_within_depth(
            root,
            &root.join("a/b/c/d/e/SKILL.md"),
            SKILL_FILE_MAX_DEPTH
        ));
        let depth = skill_directory_max_depth(SkillSourceKind::Home);
        assert!(is_within_depth(root, &root.join("a/b/c/d"), depth));
        assert!(!is_within_depth(root, &root.join("a/b/c/d/e"), depth));
        assert!(is_within_depth(root, root, 0));
        assert!(!is_within_depth(&root.join("a"), &root.join("b"), 5));
        assert_eq!(skill_file_max_depth(SkillSourceKind::Plugin), 10);
        assert_eq!(skill_file_max_depth(SkillSourceKind::Repo), 5);
        assert_eq!(skill_directory_max_depth(SkillSourceKind::Home), 4);
        assert!(is_skill_staging_entry_name(".x.autonomics-stage-1-abc"));
        assert!(is_skill_staging_entry_name(".x.orca-old-1-2"));
        assert!(!is_skill_staging_entry_name("x.autonomics-stage"));
        assert!(!is_skill_staging_entry_name(".agents"));
        assert!(!is_claude_sync_scratch_directory("anything"));
        assert_eq!(MAX_SKILL_DELETE_BATCH, 512);
        assert!(
            SkillDeleteBlockReason::Unowned
                .message()
                .contains("outside")
        );
        assert!(is_skill_deletable(SkillSourceKind::Home));
        assert!(is_skill_deletable(SkillSourceKind::Repo));
        assert!(!is_skill_deletable(SkillSourceKind::Bundled));
        assert!(!is_skill_deletable(SkillSourceKind::Plugin));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scan_merges_symlinked_duplicates_and_classifies_each_skill() {
        let _turn = cache_guard().await;
        clear_skill_scan_cache();
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        let cwd = base.path().join("repo");
        let agents = home.join(".agents").join("skills");
        write(
            &agents.join("deploy").join("SKILL.md"),
            &skill_doc("deploy-helper", "Deploys things"),
        );
        write(
            &agents.join("plain").join("SKILL.md"),
            "# Plain\n\nNo front matter here.\n",
        );
        write(&agents.join("bare").join("SKILL.md"), "Just text.");
        write(
            &agents
                .join(".system")
                .join("codex-builtin")
                .join("SKILL.md"),
            &skill_doc("codex-builtin", "Bundled"),
        );
        write(
            &home
                .join(".claude")
                .join("skills")
                .join("claude-only")
                .join("SKILL.md"),
            &skill_doc("claude-only", "Claude's own"),
        );
        write(
            &home
                .join(".cursor")
                .join("skills-cursor")
                .join("cursor-builtin")
                .join("SKILL.md"),
            &skill_doc("cursor-builtin", "Cursor's own"),
        );
        write(
            &home
                .join(".kiro")
                .join("skills")
                .join("kiro-only")
                .join("SKILL.md"),
            &skill_doc("kiro-only", "Kiro only"),
        );
        write(
            &home
                .join(".hermes")
                .join("skills")
                .join("hermes-only")
                .join("SKILL.md"),
            &skill_doc("hermes-only", "Hermes only"),
        );
        write(
            &cwd.join(".agents")
                .join("skills")
                .join("team")
                .join("SKILL.md"),
            &skill_doc("team", "Project skill"),
        );
        write(
            &cwd.join(".claude")
                .join("skills")
                .join("copilot-sees")
                .join("SKILL.md"),
            &skill_doc("copilot-sees", "Claude project skill"),
        );
        write(
            &cwd.join(".github")
                .join("skills")
                .join("gh")
                .join("SKILL.md"),
            &skill_doc("gh", "Copilot project folder"),
        );
        let linked = base.path().join("linked");
        write(
            &linked.join("skills").join("ref-oss").join("SKILL.md"),
            &skill_doc("ref-oss", "Look at reference repos"),
        );
        // A provider root linking the canonical skill: one skill, two roots.
        std::os::unix::fs::symlink(
            agents.join("deploy"),
            home.join(".claude").join("skills").join("deploy"),
        )
        .unwrap();
        // A skill folder reached through a link in the shared root.
        std::os::unix::fs::symlink(
            home.join(".claude").join("skills").join("claude-only"),
            agents.join("claude-only"),
        )
        .unwrap();
        let req = SkillScanRequest {
            home: home.clone(),
            cwd: Some(cwd.clone()),
            env: BTreeMap::new(),
            extra_roots: vec![linked.clone()],
            presets: vec![],
        };
        let result = scan_skills_with(&req, true).await;
        let by_name = |name: &str| {
            result
                .skills
                .iter()
                .find(|skill| skill.name == name)
                .unwrap_or_else(|| panic!("no skill {name}: {:?}", names(&result.skills)))
        };
        assert_eq!(
            names(&result.skills),
            vec![
                "bare",
                "claude-only",
                "codex-builtin",
                "copilot-sees",
                "cursor-builtin",
                "deploy-helper",
                "gh",
                "hermes-only",
                "kiro-only",
                "Plain",
                "ref-oss",
                "team",
            ]
        );
        let deploy = by_name("deploy-helper");
        assert_eq!(deploy.description.as_deref(), Some("Deploys things"));
        assert_eq!(
            deploy.root_paths,
            vec![home.join(".agents/skills"), home.join(".claude/skills")],
            "the first root to find it is kept, and every other root beside it"
        );
        assert_eq!(deploy.root_path, home.join(".agents/skills"));
        assert_eq!(
            deploy.providers,
            vec![SkillProviderTag::AgentSkills, SkillProviderTag::ClaudeCode]
        );
        assert_eq!(deploy.scope, SkillScope::Global);
        assert_eq!(deploy.source_kind, SkillSourceKind::Home);
        assert_eq!(deploy.source_label, "Agent skills home");
        assert_eq!(deploy.directory_path, agents.join("deploy"));
        assert_eq!(
            deploy.id,
            stable_path_id(&std::fs::canonicalize(&deploy.skill_file_path).unwrap())
        );
        assert!(deploy.updated_at.is_some());
        // Harnesses in profile-table order, which puts Claude second.
        let everyone: Vec<String> = ["codex", "claude-code"]
            .iter()
            .chain(SHARED_READERS.iter().filter(|id| **id != "codex"))
            .map(|id| (*id).to_string())
            .collect();
        assert_eq!(deploy.visible_to, everyone);

        // A name falls back to the body's heading, else to the folder; text never stands in.
        assert_eq!(
            by_name("Plain").description.as_deref(),
            Some("No front matter here.")
        );
        // With neither a heading nor a front matter, the folder names it and the body's
        // first line describes it.
        let bare = by_name("bare");
        assert_eq!(
            (bare.name.as_str(), bare.description.as_deref()),
            ("bare", Some("Just text."))
        );
        assert_eq!(bare.skill_file_path, agents.join("bare/SKILL.md"));

        // `.system` inside a home root is a bundled skill; so is Cursor's own folder.
        let builtin = by_name("codex-builtin");
        assert_eq!(builtin.source_kind, SkillSourceKind::Bundled);
        assert_eq!(builtin.source_label, "Agent skills home bundled");
        assert_eq!(
            builtin.visible_to,
            SHARED_READERS
                .iter()
                .map(|id| (*id).to_string())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            by_name("cursor-builtin").source_kind,
            SkillSourceKind::Bundled
        );
        assert_eq!(by_name("cursor-builtin").source_label, "Cursor bundled");
        assert_eq!(
            by_name("cursor-builtin").visible_to,
            vec!["cursor".to_string()]
        );

        // Per-agent visibility, through any root that reaches the skill.
        assert_eq!(by_name("claude-only").visible_to, everyone);
        assert_eq!(
            by_name("claude-only").root_paths,
            vec![home.join(".agents/skills"), home.join(".claude/skills")]
        );
        assert_eq!(by_name("kiro-only").visible_to, vec!["kiro".to_string()]);
        assert_eq!(
            by_name("hermes-only").visible_to,
            vec!["hermes".to_string()]
        );
        let shared_repo: Vec<String> = SHARED_READERS
            .iter()
            .copied()
            .chain(std::iter::once("freehand"))
            .map(ToOwned::to_owned)
            .collect();
        assert_eq!(by_name("team").scope, SkillScope::Workspace);
        assert_eq!(by_name("team").visible_to, shared_repo);
        assert_eq!(by_name("team").source_label, "Repo repo .agents");
        assert_eq!(
            by_name("copilot-sees").visible_to,
            [
                "claude-code",
                "openclaude",
                "opencode",
                "cursor",
                "opencode2",
                "copilot",
                "aug",
                "omp"
            ]
            .iter()
            .map(|id| (*id).to_string())
            .collect::<Vec<_>>(),
            "Claude, its folder borrowers (OpenCode, Cursor, Auggie) and its project-folder borrowers (Copilot, OMP)"
        );
        assert_eq!(by_name("gh").visible_to, vec!["copilot".to_string()]);
        let ref_oss = by_name("ref-oss");
        assert_eq!(ref_oss.scope, SkillScope::Linked);
        assert_eq!(ref_oss.visible_to, shared_repo);

        // Sources: order by label, each with its answer.
        let labels: Vec<String> = result
            .sources
            .iter()
            .map(|source| source.label.clone())
            .collect();
        let mut sorted_labels = labels.clone();
        sorted_labels.sort_by_key(|label| collator_key(label));
        assert_eq!(labels, sorted_labels);
        assert_eq!(result.sources.len(), 28 + 19 + 2);
        let canonical = source_of(&result.sources, "home-agents");
        assert!(canonical.exists && canonical.skipped_reason.is_none());
        assert_eq!(canonical.owner, None);
        assert_eq!(canonical.providers, vec![SkillProviderTag::AgentSkills]);
        assert!(source_of(&result.sources, "home-kiro").exists);
        let dsh_repo = source_of(
            &result.sources,
            &format!("repo-dsh-{}", stable_path_id(&cwd)),
        );
        assert_eq!(
            (dsh_repo.exists, dsh_repo.skipped_reason),
            (false, Some(SkippedReason::Missing))
        );
        assert_eq!(
            source_of(&result.sources, "home-codex").skipped_reason,
            Some(SkippedReason::Missing)
        );
        assert_eq!(
            source_of(&result.sources, "home-dsh").path,
            home.join(".dsh/skills")
        );
        assert_eq!(
            source_of(&result.sources, "codex-plugin-cache").source_kind,
            SkillSourceKind::Plugin
        );
        assert!(
            !result
                .sources
                .iter()
                .any(|source| source.source_kind == SkillSourceKind::Plugin && source.exists),
            "no plugins installed"
        );
        assert!(result.scanned_at > 1_600_000_000_000);

        // The preset filter narrows visible_to to the harnesses asked about.
        let narrowed = scan_skills_with(
            &SkillScanRequest {
                presets: vec!["claude-code".into(), "kimi".into(), "amp".into()],
                ..req.clone()
            },
            false,
        )
        .await;
        assert_eq!(
            narrowed
                .skills
                .iter()
                .find(|skill| skill.name == "deploy-helper")
                .unwrap()
                .visible_to,
            vec!["claude-code".to_string()]
        );
        assert_eq!(
            narrowed
                .skills
                .iter()
                .find(|skill| skill.name == "team")
                .unwrap()
                .visible_to,
            Vec::<String>::new()
        );

        // Scanned commands carry each harness's invoke syntax.
        let commands = scanned_commands("omp", &result.skills);
        assert!(
            commands
                .iter()
                .all(|command| command.kind == CommandKind::Skill
                    && command.source == CommandSource::Scanned
                    && !command.builtin)
        );
        let invocation = |preset: &str, name: &str| {
            scanned_commands(preset, &result.skills)
                .iter()
                .find(|command| command.name == name)
                .map(AvailableCommand::invocation)
        };
        assert_eq!(
            invocation("omp", "codex-builtin").as_deref(),
            Some("/skill:codex-builtin")
        );
        assert_eq!(
            invocation("codex", "deploy-helper").as_deref(),
            Some("$deploy-helper")
        );
        assert_eq!(
            invocation("claude-code", "deploy-helper").as_deref(),
            Some("/deploy-helper")
        );
        assert_eq!(
            invocation("aug", "claude-only").as_deref(),
            Some("/skill:claude-only")
        );
        assert_eq!(invocation("cursor", "gh"), None);
        assert_eq!(invocation("hermes", "deploy-helper"), None);
        assert!(scanned_commands("kimi", &result.skills).is_empty());
        assert!(scanned_commands("amp", &result.skills).is_empty());
        for id in super::super::profiles::scanned_profile_ids() {
            assert_eq!(
                super::super::profiles::skill_profile_for(id)
                    .unwrap()
                    .skill_prefix,
                invoke_prefix(Some(id)),
                "{id}"
            );
        }

        // Without a workspace, the project roots are not scanned.
        let home_only = scan_skills_with(
            &SkillScanRequest {
                cwd: None,
                ..req.clone()
            },
            true,
        )
        .await;
        assert!(
            home_only
                .skills
                .iter()
                .all(|skill| skill.scope != SkillScope::Workspace)
        );
        assert!(
            home_only
                .sources
                .iter()
                .all(|source| !source.id.starts_with("repo-"))
        );
        assert_eq!(home_only.sources.len(), 28 + 2);
        clear_skill_scan_cache();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_roots_are_recorded_and_never_fail_the_scan() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = cache_guard().await;
        clear_skill_scan_cache();
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        let cwd = base.path().join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        // A root that cannot be stat'ed for a reason other than absence reads as missing on a
        // fresh scan, as in Orca's non-strict mode.
        std::fs::create_dir_all(home.join(".kiro")).unwrap();
        std::os::unix::fs::symlink(
            home.join(".kiro").join("skills"),
            home.join(".kiro").join("skills"),
        )
        .unwrap();
        write(
            &home
                .join(".agents")
                .join("skills")
                .join("kept")
                .join("SKILL.md"),
            &skill_doc("kept", "Kept"),
        );
        let codex = home.join(".codex").join("skills");
        write(
            &codex.join("hidden").join("SKILL.md"),
            &skill_doc("hidden", "Hidden"),
        );
        write(
            &home
                .join(".claude")
                .join("skills")
                .join("broken")
                .join("SKILL.md"),
            "exists",
        );
        let req = SkillScanRequest {
            home: home.clone(),
            cwd: Some(cwd),
            env: BTreeMap::new(),
            extra_roots: vec![],
            presets: vec![],
        };
        if is_root() {
            return;
        }
        let first = scan_skills_with(&req, true).await;
        assert_eq!(
            source_of(&first.sources, "home-kiro").skipped_reason,
            Some(SkippedReason::Missing)
        );
        assert!(!source_of(&first.sources, "home-kiro").exists);
        assert!(names(&first.skills).contains(&"hidden"));

        // A present root whose listing fails is unavailable: unknown, not empty. Its last
        // answer is served meanwhile, so an empty list never falsely implies an uninstall.
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o000)).unwrap();
        let second = scan_skills_with(&req, true).await;
        let source = source_of(&second.sources, "home-codex");
        assert!(source.exists);
        assert_eq!(source.skipped_reason, Some(SkippedReason::Unavailable));
        assert!(
            names(&second.skills).contains(&"hidden"),
            "the last known answer is served"
        );

        // A stat failure other than absence reads strictly once the root served skills.
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(home.join(".codex"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let third = scan_skills_with(&req, true).await;
        assert_eq!(
            source_of(&third.sources, "home-codex").skipped_reason,
            Some(SkippedReason::Unavailable)
        );
        assert!(names(&third.skills).contains(&"hidden"));

        // Confirmed absence is a missing root, and its retained answer goes with it.
        std::fs::set_permissions(home.join(".codex"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::remove_dir_all(codex).unwrap();
        std::fs::remove_dir_all(home.join(".claude").join("skills").join("broken")).unwrap();
        let fourth = scan_skills_with(&req, true).await;
        assert_eq!(
            source_of(&fourth.sources, "home-codex").skipped_reason,
            Some(SkippedReason::Missing)
        );
        assert!(!names(&fourth.skills).contains(&"hidden"));
        // The cache answers a repeated scan without re-reading.
        let cached = scan_skills_with(&req, false).await;
        assert_eq!(names(&cached.skills), names(&fourth.skills));
        clear_skill_scan_cache();
    }

    #[tokio::test]
    async fn a_skill_file_that_cannot_be_read_is_left_out() {
        let _turn = cache_guard().await;
        clear_skill_scan_cache();
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        let agents = home.join(".agents").join("skills");
        write(
            &agents.join("fine").join("SKILL.md"),
            &skill_doc("fine", "Fine"),
        );
        write(
            &agents.join("unreadable").join("SKILL.md"),
            &skill_doc("unreadable", "No"),
        );
        #[cfg(unix)]
        if !is_root() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                agents.join("unreadable").join("SKILL.md"),
                std::fs::Permissions::from_mode(0o000),
            )
            .unwrap();
        }
        let result = scan_skills(&SkillScanRequest {
            home,
            cwd: None,
            env: BTreeMap::new(),
            extra_roots: vec![],
            presets: vec![],
        })
        .await;
        assert!(names(&result.skills).contains(&"fine"));
        if !is_root() {
            assert!(!names(&result.skills).contains(&"unreadable"));
        }
        clear_skill_scan_cache();
    }
}
