//! Linked skills: the skills of projects a session links, the index it is
//! given for them, and a skill home's own skills mapped into each harness's
//! skill folders.
//!
//! Port of Orca's `main/native-chat/native-chat-skill-roots.ts`
//! (`linkedSkillsSection` and its index), `main/bots/bot-turn-linked-skills.ts`
//! (the mid-session replacement), `bot-turn-memory-update.ts`
//! (`botTurnFingerprint`), `bot-skill-projects.ts` (admitted skills and the
//! folder of links), and the own-skills linking of `bot-own-skills.ts` and
//! `bot-own-skills-dir-link.ts` (the tracked copies are in `home_copies`).
//!
//! Adaptation: Autonomics has no Orca "bots", so the bot home — a folder with
//! `skills/<name>/SKILL.md` — is an explicit path ([`link_skill_home`]), and
//! the flag that made Orca copy instead of link for Antigravity on Windows
//! is the `copies` argument.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{AcpError, Result};

use super::discovery::{find_skill_files, skill_directory_max_depth};
use super::frontmatter::{MAX_MARKDOWN_BYTES, declared_skill_metadata};
use super::fsutil::{FolderState, PathState, inspect_path, make_symlink, real_folder_under_root};
use super::home_copies::{
    CopyOutcome, prune_orphaned_copies, read_entries, recover_pending_backups,
    sync_agent_skills_folder, write_entries,
};
use super::launch::SkillRoot;
use super::providers::lexical_resolve;
use super::types::SkillSourceKind;

/// Codex budgets its skill list at 2% of context; the whole index stays well
/// under that (Orca `INDEX_MAX_CHARS`).
pub const INDEX_MAX_CHARS: usize = 12_000;

/// The folder under a skill home that holds its own skills (Orca
/// `BOT_OWN_SKILLS_FOLDER`).
pub const OWN_SKILLS_FOLDER: &str = "skills";

/// The agent skill folders a skill home's skills are mapped into, in order
/// (Orca `BOT_AGENT_SKILLS_FOLDERS`: `.claude/skills`, `.agents/skills`).
pub const AGENT_SKILLS_FOLDERS: &[(&str, &[&str])] = &[
    ("claude-code", &[".claude", "skills"]),
    ("agents", &[".agents", "skills"]),
];

/// One admitted skill of a linked project (Orca `LinkedProjectSkill`), with
/// the real folder its link in the skills folder points to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct LinkedProjectSkill {
    pub name: String,
    pub description: String,
    /// The `SKILL.md` with links resolved, so an agent that reads it from the
    /// index finds it.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skill_file: PathBuf,
    /// The real skill folder.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub folder: PathBuf,
}

/// A project a session links for skills (Orca `LinkedSkillProject`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct LinkedSkillProject {
    pub name: String,
    /// The project's skills folder, read in place: `<project>/.agents/skills`,
    /// else `<project>/.claude/skills`.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skills_root: PathBuf,
    /// Its admitted skills, for the index and the folder of links.
    #[serde(default)]
    pub skills: Vec<LinkedProjectSkill>,
}

impl LinkedSkillProject {
    pub fn new(name: impl Into<String>, skills_root: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            skills_root: skills_root.into(),
            skills: Vec::new(),
        }
    }

    /// Whether two listings name the same project (Orca compares object
    /// identity).
    pub fn same(&self, other: &LinkedSkillProject) -> bool {
        self.name == other.name && self.skills_root == other.skills_root
    }
}

fn one_line(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_space = false;
    for c in value.chars() {
        if c.is_whitespace() {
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

/// A skill folder's `SKILL.md`, admitted (Orca `admittedSkill`): a real file
/// — one that is itself a link could be any file — that declares its name
/// and description. Answers name, description (each on one line) and the real
/// folder.
pub fn admitted_skill(skill_file: &Path) -> Option<(String, String, PathBuf)> {
    let meta = std::fs::symlink_metadata(skill_file).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let folder = std::fs::canonicalize(skill_file.parent()?).ok()?;
    let mut content = Vec::new();
    let read = std::fs::File::open(folder.join("SKILL.md"))
        .and_then(|file| {
            use std::io::Read;
            file.take(MAX_MARKDOWN_BYTES).read_to_end(&mut content)
        })
        .is_ok();
    if !read {
        return None;
    }
    let (name, description) = declared_skill_metadata(&String::from_utf8_lossy(&content))?;
    Some((one_line(&name), one_line(&description), folder))
}

/// The skills a folder holds, read in place (Orca `scanSkillsFolder`): four
/// folders deep, one entry per real skill folder, by name.
pub fn scan_skills_folder(skills_dir: &Path) -> Vec<LinkedProjectSkill> {
    let files = find_skill_files(
        skills_dir,
        skill_directory_max_depth(SkillSourceKind::Repo),
        &Default::default(),
    )
    .unwrap_or_default();
    let mut by_folder: BTreeMap<PathBuf, LinkedProjectSkill> = BTreeMap::new();
    for skill_file in files {
        if let Some((name, description, folder)) = admitted_skill(&skill_file)
            && !by_folder.contains_key(&folder)
        {
            by_folder.insert(
                folder.clone(),
                LinkedProjectSkill {
                    name,
                    description,
                    skill_file: folder.join("SKILL.md"),
                    folder,
                },
            );
        }
    }
    let mut skills: Vec<LinkedProjectSkill> = by_folder.into_values().collect();
    skills.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    skills
}

/// A project's skills read in place for a running session's list (Orca
/// `linkedSkillListing` around `scanSkillProject`): no folder is touched.
pub fn scan_linked_skill_project(name: &str, skills_root: &Path) -> LinkedSkillProject {
    let mut project = LinkedSkillProject::new(name, skills_root);
    project.skills = scan_skills_folder(skills_root);
    project
}

/// The project's skills from `.agents/skills`, else `.claude/skills`; `None`
/// when it has none (Orca `scanSkillProject`).
pub fn scan_skill_project(name: &str, repo_path: &Path) -> Option<LinkedSkillProject> {
    for folder in [".agents", ".claude"] {
        let skills_dir = repo_path.join(folder).join("skills");
        let skills = scan_skills_folder(&skills_dir);
        if !skills.is_empty() {
            return Some(LinkedSkillProject {
                name: name.to_string(),
                skills_root: skills_dir,
                skills,
            });
        }
    }
    None
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The index of skills the harness did not load (Orca `skillIndex`): one
/// line per project and per skill, cut at [`INDEX_MAX_CHARS`] with a count of
/// what is left out.
fn skill_index(projects: &[LinkedSkillProject]) -> Vec<String> {
    let head = "These are not loaded as your skills. When one fits, read its SKILL.md first:";
    let mut lines = vec![head.to_string()];
    let mut size = utf16_len(head);
    let fits = |size: usize, line: &str| size + utf16_len(line) < INDEX_MAX_CHARS;
    for (project_index, project) in projects.iter().enumerate() {
        let header = format!("- {}:", project.name);
        if !fits(size, &header) {
            lines.push(format!(
                "- {} more projects not listed",
                projects.len() - project_index
            ));
            break;
        }
        lines.push(header.clone());
        size += utf16_len(&header) + 1;
        for (index, skill) in project.skills.iter().enumerate() {
            let line = format!(
                "  - {}: {} → {}",
                skill.name,
                skill.description,
                skill.skill_file.display()
            );
            if !fits(size, &line) {
                lines.push(format!(
                    "  - {} more not listed",
                    project.skills.len() - index
                ));
                size += 30;
                break;
            }
            lines.push(line.clone());
            size += utf16_len(&line) + 1;
        }
    }
    lines
}

/// How the session uses its linked skills: a heading, one line naming every
/// project, and — for the projects its harness did not load — an index of
/// their skills (Orca `linkedSkillsSection`). `None` without any project.
pub fn linked_skills_section(
    projects: &[LinkedSkillProject],
    unloaded: &[LinkedSkillProject],
) -> Option<String> {
    linked_skills_section_with(projects, unloaded, false)
}

/// [`linked_skills_section`] with the names of the skills the harness did
/// load added when `named` is set (Orca's third argument).
pub fn linked_skills_section_with(
    projects: &[LinkedSkillProject],
    unloaded: &[LinkedSkillProject],
    named: bool,
) -> Option<String> {
    if projects.is_empty() {
        return None;
    }
    let names = projects
        .iter()
        .map(|project| project.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut parts = vec![
        "## Skills from linked projects".to_string(),
        String::new(),
        format!(
            "Skills from {names}: use them to plan and drive that project's work; code work still goes to a worker in that project, which has them too; name the skill in the spec."
        ),
    ];
    if named {
        parts.push(String::new());
        parts.extend(
            projects
                .iter()
                .filter(|project| !unloaded.iter().any(|unloaded| unloaded.same(project)))
                .map(|project| {
                    format!(
                        "- {}: {}",
                        project.name,
                        project
                            .skills
                            .iter()
                            .map(|skill| skill.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }),
        );
    }
    if !unloaded.is_empty() {
        parts.push(String::new());
        parts.extend(skill_index(unloaded));
    }
    Some(parts.join("\n"))
}

/// SHA-256 of a text, the fingerprint a session keeps for what it was given
/// (Orca `botTurnFingerprint`; no text hashes as the empty string).
pub fn turn_fingerprint(text: Option<&str>) -> String {
    let digest = Sha256::digest(text.unwrap_or_default().as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The key of a linked-project set: sorted ids, with the sorted disabled
/// skill names when any (Orca `linkedProjectsKey`); `None` for no known set.
pub fn linked_projects_key(
    ids: Option<&[String]>,
    disabled_skills: Option<&BTreeSet<String>>,
) -> Option<String> {
    let ids = ids?;
    let mut sorted_ids = ids.to_vec();
    sorted_ids.sort();
    match disabled_skills.filter(|disabled| !disabled.is_empty()) {
        Some(disabled) => Some(format!(
            "{{\"ids\":{},\"disabled\":{}}}",
            serde_json::to_string(&sorted_ids).unwrap_or_default(),
            serde_json::to_string(&disabled.iter().collect::<Vec<_>>()).unwrap_or_default()
        )),
        None => Some(serde_json::to_string(&sorted_ids).unwrap_or_default()),
    }
}

/// A fingerprint of the linked listing — names, roots and every skill — that
/// stays the same across reorderings, so a session can tell whether to
/// recompute what it was given. Orca keys this step on project ids alone
/// ([`linked_projects_key`]); the content is folded in here because a
/// listing is all a caller holds.
pub fn linked_skills_fingerprint(projects: &[LinkedSkillProject]) -> String {
    let mut rows: Vec<String> = projects
        .iter()
        .map(|project| {
            let mut skills: Vec<String> = project
                .skills
                .iter()
                .map(|skill| {
                    format!(
                        "{}\u{1}{}\u{1}{}",
                        skill.name,
                        skill.description,
                        skill.skill_file.display()
                    )
                })
                .collect();
            skills.sort();
            format!(
                "{}\u{1}{}\n{}",
                project.name,
                project.skills_root.display(),
                skills.join("\n")
            )
        })
        .collect();
    rows.sort();
    turn_fingerprint(Some(&rows.join("\u{2}")))
}

/// The linked-skills replacement a session still needs (Orca
/// `linkedSkillsUpdate`): `None` when what it was given matches what it
/// should have now, else the replacement text — the new list under a notice
/// that it replaces any earlier one, or a notice that there are none now.
/// `previous` is the earlier text or its fingerprint; `None` means unknown,
/// so the next turn sends it.
pub fn linked_skills_delta(previous: Option<&str>, current: Option<&str>) -> Option<String> {
    let skills = turn_fingerprint(current);
    let unchanged = previous
        .is_some_and(|previous| previous == skills || turn_fingerprint(Some(previous)) == skills);
    if unchanged {
        return None;
    }
    Some(match current {
        Some(current) => format!("{COPY_SKILLS}\n\n{current}"),
        None => COPY_NO_SKILLS.to_string(),
    })
}

const COPY_SKILLS: &str =
    "[The skills from your linked projects, as they are now; this replaces any earlier list.]";
const COPY_NO_SKILLS: &str =
    "[You have no skills from linked projects now; any earlier list of them no longer applies.]";

fn safe_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_run = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('-');
            in_run = true;
        }
    }
    if out.is_empty() {
        "project".to_string()
    } else {
        out
    }
}

/// Each skill folder's link name in the linked-skills folder, unique across
/// the session's projects even where the filesystem ignores case, so
/// `deploy` and `Deploy` both get a link (Orca `skillLinks`).
fn skill_links(projects: &[LinkedSkillProject]) -> Vec<(String, PathBuf)> {
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut links: Vec<(String, PathBuf)> = Vec::new();
    for skill in projects.iter().flat_map(|project| &project.skills) {
        let base = safe_name(
            &skill
                .folder
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        );
        let mut link = base.clone();
        let mut n = 2;
        while taken.contains(&link.to_lowercase()) {
            link = format!("{base}-{n}");
            n += 1;
        }
        taken.insert(link.to_lowercase());
        links.push((link, skill.folder.clone()));
    }
    links
}

/// Make a skills folder hold exactly these links, in place, so an agent
/// watching it sees the change; anything there that is not a link is left
/// alone (Orca `syncLinks`).
fn sync_links(skills_dir: &Path, links: &[(String, PathBuf)]) -> io::Result<()> {
    std::fs::create_dir_all(skills_dir)?;
    let mut present: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(skills_dir)?.filter_map(|entry| entry.ok()) {
        if !entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = skills_dir.join(&name);
        let keeps = links
            .iter()
            .find(|(link, _)| *link == name)
            .and_then(|(_, target)| Some(std::fs::canonicalize(&path).ok()? == *target))
            .unwrap_or(false);
        if keeps {
            present.insert(name);
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    for (link, target) in links {
        if present.contains(link) {
            continue;
        }
        let path = skills_dir.join(link);
        match make_symlink(target, &path, true) {
            Ok(()) => {}
            // Taken counts only when it is this link (another process made it); anything
            // else there is left alone, and the sync fails so the chat gets the list instead.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if std::fs::canonicalize(&path).ok().as_ref() != Some(target) {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// A session's linked-skills folder brought up to date (Orca
/// `linkedSkillProjects`): a link per admitted skill under `skills/` — for
/// plugin-folder harnesses, Codex and OpenCode — and `.claude/skills/` — for
/// Claude, as an added directory — and none of the projects' settings,
/// plugins, commands or instructions. Kept in place, so a running harness
/// loads a linked project's skills, and drops an unlinked one's, without a
/// restart.
pub fn sync_linked_skills_folder(folder: &Path, projects: &[LinkedSkillProject]) -> io::Result<()> {
    let links = skill_links(projects);
    sync_links(&folder.join("skills"), &links)?;
    sync_links(&folder.join(".claude").join("skills"), &links)
}

/// The skill root a session's harness loads for a linked-skills folder
/// (Orca `LinkedSkills.root`): its skills are links, which Grok skips.
pub fn linked_skills_root(name: impl Into<String>, folder: &Path) -> SkillRoot {
    SkillRoot::linked(name, folder)
}

/// One of a skill home's own skills: a real folder right under `skills/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct OwnSkill {
    pub name: String,
    pub description: String,
    /// The folder's name under `skills/`.
    pub entry: String,
    /// The real folder.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub folder: PathBuf,
}

/// How a harness's skills folder under the skill home reaches `skills/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillHomeFolderMode {
    /// The whole folder is a link to `skills/`: a skill added later appears
    /// with no further call.
    LinkedToSkills,
    /// A real folder holding one link per skill.
    PerSkillLinks,
    /// A real folder holding a tracked copy per skill.
    TrackedCopies,
    /// A real folder nothing was added to: not this home's to change.
    RealFolder,
}

/// One harness skills folder under a skill home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillHomeFolder {
    /// `claude-code` for `.claude/skills`, `agents` for `.agents/skills`.
    pub name: String,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub path: PathBuf,
    pub mode: SkillHomeFolderMode,
}

/// An entry left alone because it is not one of this home's links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillHomeKept {
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub path: PathBuf,
    pub reason: String,
}

/// What [`link_skill_home`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillHomeLinks {
    /// `<home>/skills`, resolved.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skills_dir: PathBuf,
    /// The harness skills folders and how each reaches `skills/`.
    pub folders: Vec<SkillHomeFolder>,
    /// The home's own skills.
    pub skills: Vec<OwnSkill>,
    /// Folder links and skill links made.
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub linked: Vec<PathBuf>,
    /// Skill links removed because their skill is gone.
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub removed: Vec<PathBuf>,
    /// Tracked copies made or refreshed.
    #[cfg_attr(feature = "schema", schema(value_type = Vec<String>))]
    pub copied: Vec<PathBuf>,
    /// Entries left alone because they are not this home's.
    pub kept: Vec<SkillHomeKept>,
}

fn storage(context: &str, error: io::Error) -> AcpError {
    AcpError::Storage(format!("{context}: {error}"))
}

/// Whether `link` is a link to exactly `target` (Orca `linksTo`): its text
/// resolved against its own folder, without following anything else.
pub fn links_to(link: &Path, target: &Path) -> bool {
    let Ok(raw) = std::fs::read_link(link) else {
        return false;
    };
    let resolved = lexical_resolve(&link.parent().unwrap_or(Path::new(".")).join(raw));
    let target = lexical_resolve(target);
    if cfg!(windows) {
        resolved.to_string_lossy().to_lowercase() == target.to_string_lossy().to_lowercase()
    } else {
        resolved == target
    }
}

/// Make a skill link; one that exists already is no error, anything else is
/// logged and answers `false` (Orca `createSkillLink`).
fn create_skill_link(source: &Path, target: &Path, folder: &str, entry: &str) -> bool {
    match make_symlink(source, target, true) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => {
            tracing::warn!(
                target: "acp::skills",
                "a skill link could not be made: {folder}/{entry}: {error}"
            );
            false
        }
    }
}

/// `skills/`'s own skills: real folders right under it (never links) holding
/// an admitted `SKILL.md`, by name (Orca `ownSkillEntries`).
fn own_skill_entries(home: &Path, real_home: &Path) -> Vec<OwnSkill> {
    if real_folder_under_root(home, real_home, &[OWN_SKILLS_FOLDER]) != FolderState::Real {
        return Vec::new();
    }
    let skills_dir = real_home.join(OWN_SKILLS_FOLDER);
    let mut skills: Vec<OwnSkill> = std::fs::read_dir(&skills_dir)
        .map(|read| {
            read.filter_map(|entry| entry.ok())
                .filter(|entry| {
                    entry.file_type().is_ok_and(|kind| kind.is_dir())
                        && !entry.file_name().to_string_lossy().starts_with('.')
                })
                .filter_map(|entry| {
                    let entry_name = entry.file_name().to_string_lossy().into_owned();
                    let (name, description, folder) =
                        admitted_skill(&skills_dir.join(&entry_name).join("SKILL.md"))?;
                    Some(OwnSkill {
                        name,
                        description,
                        entry: entry_name,
                        folder,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    skills.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    skills
}

/// Remove the links [`create_skill_link`] made in `target_dir` whose
/// `skills/<entry>` is gone. Only a link pointing at exactly that folder is
/// this home's; any other file, folder or link is left alone (Orca
/// `pruneDanglingSkillLinks`).
fn prune_dangling_skill_links(
    real_home: &Path,
    target_dir: &Path,
    active_keys: &BTreeSet<String>,
) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    let entries = match std::fs::read_dir(target_dir) {
        Ok(read) => read.filter_map(|entry| entry.ok()).collect::<Vec<_>>(),
        Err(_) => return removed,
    };
    for entry in entries {
        if !entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if active_keys.contains(&name) {
            continue;
        }
        let target = target_dir.join(&name);
        let source = real_home.join(OWN_SKILLS_FOLDER).join(&name);
        if !links_to(&target, &source) {
            continue;
        }
        if matches!(inspect_path(&source), PathState::Missing)
            && let Err(error) = std::fs::remove_file(&target)
        {
            tracing::warn!(
                target: "acp::skills",
                "a dangling skill link could not be removed: {}: {error}",
                target.display()
            );
            continue;
        }
        removed.push(target);
    }
    removed
}

/// Empty a real skills folder that holds nothing but this home's per-skill
/// links, so a folder link can take its place (Orca `clearPerSkillLinksDir`).
fn clear_per_skill_links_dir(dir: &Path, skills_dir: &Path) -> bool {
    let outcome = std::fs::read_dir(dir).and_then(|read| {
        let entries: Vec<_> = read.filter_map(|entry| entry.ok()).collect();
        for entry in &entries {
            if !entry.file_type().is_ok_and(|kind| kind.is_symlink())
                || !links_to(
                    &dir.join(entry.file_name()),
                    &skills_dir.join(entry.file_name()),
                )
            {
                return Ok(false);
            }
        }
        for entry in &entries {
            std::fs::remove_file(dir.join(entry.file_name()))?;
        }
        std::fs::remove_dir(dir)?;
        Ok(true)
    });
    outcome.unwrap_or(false)
}

struct DirLinkOptions {
    can_link: bool,
    use_copies: bool,
    keep_real: bool,
}

struct DirLink {
    state: FolderState,
    /// The folder now is a link to `skills/`.
    linked: bool,
    /// The link was made by this call.
    created: bool,
}

/// Link a harness skills folder directly to `skills/`, migrating a per-skill
/// link folder cleanly (Orca `syncSkillsDirLink`). Answers the folder's state
/// and whether it now is that link.
fn sync_skills_dir_link(
    home: &Path,
    real_home: &Path,
    segments: &[&str],
    options: &DirLinkOptions,
) -> DirLink {
    let dir = segments
        .iter()
        .fold(real_home.to_path_buf(), |path, segment| path.join(segment));
    let skills_dir = real_home.join(OWN_SKILLS_FOLDER);
    let parent = real_folder_under_root(home, real_home, &segments[..segments.len() - 1]);
    let mut state = if parent == FolderState::Real {
        real_folder_under_root(home, real_home, segments)
    } else {
        parent
    };
    // Already a link to `skills/`: kept, unless copies are wanted in its place.
    if parent == FolderState::Real && state == FolderState::Other && links_to(&dir, &skills_dir) {
        if !options.use_copies {
            return DirLink {
                state,
                linked: true,
                created: false,
            };
        }
        return match std::fs::remove_file(&dir) {
            Ok(()) => DirLink {
                state: FolderState::Missing,
                linked: false,
                created: false,
            },
            Err(_) => DirLink {
                state,
                linked: false,
                created: false,
            },
        };
    }
    if !options.can_link || options.use_copies {
        return DirLink {
            state,
            linked: false,
            created: false,
        };
    }
    if state == FolderState::Real
        && !options.keep_real
        && clear_per_skill_links_dir(&dir, &skills_dir)
    {
        state = FolderState::Missing;
    }
    if state == FolderState::Missing {
        if let Some(parent_dir) = dir.parent()
            && std::fs::create_dir_all(parent_dir).is_err()
        {
            return DirLink {
                state,
                linked: false,
                created: false,
            };
        }
        let created = create_skill_link(&skills_dir, &dir, &segments.join("/"), ".");
        let linked = created || links_to(&dir, &skills_dir);
        return DirLink {
            state: if linked {
                state
            } else {
                real_folder_under_root(home, real_home, segments)
            },
            linked,
            created,
        };
    }
    DirLink {
        state,
        linked: false,
        created: false,
    }
}

/// One link pass per skill home at a time (Orca `coalescedLink`, serialized
/// here rather than coalesced).
static HOME_LINK_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

/// Map a skill home's own skills — `skills/<name>/SKILL.md` — into each
/// harness's skills folder, `.claude/skills` and `.agents/skills`, so running
/// sessions see skills added or removed without a restart; and bring the
/// folders up to date with `skills/` on every call (Orca `linkBotOwnSkills`).
///
/// Each harness folder is linked as a whole to `skills/` when it can be: a
/// real folder holding other things stays real and takes one link per skill
/// instead, a link someone else put there is left alone, and `skills/` that
/// is not a real folder changes nothing. With `copies`, `.agents/skills`
/// holds a tracked copy per skill instead of a link (Orca's mode for
/// Antigravity on Windows); a copy is replaced only while it is still as
/// published, and a copy the user changed is theirs to keep.
pub fn link_skill_home(home: &Path, copies: bool) -> Result<SkillHomeLinks> {
    let _serialized = HOME_LINK_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let real_home = std::fs::canonicalize(home)
        .map_err(|error| AcpError::NotFound(format!("skill home {}: {error}", home.display())))?;
    let skills_dir = real_home.join(OWN_SKILLS_FOLDER);
    let skills_state = real_folder_under_root(home, &real_home, &[OWN_SKILLS_FOLDER]);
    let skills = if skills_state == FolderState::Real {
        own_skill_entries(home, &real_home)
    } else {
        Vec::new()
    };
    if skills_state == FolderState::Missing {
        std::fs::create_dir_all(&skills_dir).map_err(|error| storage("skills folder", error))?;
    }
    // An unreadable manifest is not an error: it only keeps copies from being made.
    let mut recorded = read_entries(home, &real_home).ok();
    let active_keys: BTreeSet<String> = skills.iter().map(|skill| skill.entry.clone()).collect();
    let mut manifest_dirty = false;
    let mut report = SkillHomeLinks {
        skills_dir: skills_dir.clone(),
        skills: skills.clone(),
        ..SkillHomeLinks::default()
    };

    for (found, segments) in AGENT_SKILLS_FOLDERS {
        let is_agents = *found == "agents";
        let target_dir = segments
            .iter()
            .fold(real_home.clone(), |path, segment| path.join(segment));
        let recorded_non_empty = recorded.as_ref().is_some_and(|entries| !entries.is_empty());
        if is_agents
            && let Some(entries) = recorded.as_mut()
            && recorded_non_empty
        {
            manifest_dirty |= recover_pending_backups(&real_home, &target_dir, entries);
            let (removed, changed) =
                prune_orphaned_copies(&real_home, &target_dir, entries, &active_keys);
            manifest_dirty |= changed;
            report.removed.extend(removed);
        }
        let DirLink {
            state,
            linked: dir_linked,
            created: dir_created,
        } = sync_skills_dir_link(
            home,
            &real_home,
            segments,
            &DirLinkOptions {
                can_link: skills_state != FolderState::Other,
                use_copies: is_agents && copies,
                keep_real: is_agents && recorded_non_empty,
            },
        );
        if !dir_linked && state == FolderState::Real {
            report.removed.extend(prune_dangling_skill_links(
                &real_home,
                &target_dir,
                &active_keys,
            ));
        }
        if dir_linked || skills.is_empty() || state == FolderState::Other {
            if dir_created {
                report.linked.push(target_dir.clone());
            }
            report.folders.push(SkillHomeFolder {
                name: (*found).to_string(),
                path: target_dir,
                mode: if dir_linked {
                    SkillHomeFolderMode::LinkedToSkills
                } else {
                    SkillHomeFolderMode::RealFolder
                },
            });
            continue;
        }
        if state == FolderState::Missing {
            std::fs::create_dir_all(&target_dir)
                .map_err(|error| storage("skills folder", error))?;
        }
        let mode = if is_agents && copies {
            SkillHomeFolderMode::TrackedCopies
        } else {
            SkillHomeFolderMode::PerSkillLinks
        };
        // `.agents/skills` is synced through the copy manifest even for links, so a copy
        // recorded by an earlier run is handled as what it is.
        match (is_agents, recorded.as_mut()) {
            (true, Some(entries)) => {
                let (outcomes, changed) = sync_agent_skills_folder(
                    &real_home,
                    &target_dir,
                    &skills,
                    entries,
                    copies,
                    &|source, target, entry| create_skill_link(source, target, found, entry),
                );
                manifest_dirty |= changed;
                for (entry, outcome) in outcomes {
                    let path = target_dir.join(entry);
                    match outcome {
                        CopyOutcome::Linked => report.linked.push(path),
                        CopyOutcome::Copied | CopyOutcome::Refreshed => report.copied.push(path),
                        CopyOutcome::Unchanged => {}
                        CopyOutcome::Kept(reason) => {
                            report.kept.push(SkillHomeKept { path, reason })
                        }
                    }
                }
            }
            (true, None) if copies => report.kept.push(SkillHomeKept {
                path: target_dir.clone(),
                reason: "copy manifest unreadable".into(),
            }),
            _ => {
                for skill in &skills {
                    link_own_skill(&real_home, &target_dir, found, skill, &mut report);
                }
            }
        }
        report.folders.push(SkillHomeFolder {
            name: (*found).to_string(),
            path: target_dir,
            mode,
        });
    }
    if manifest_dirty && let Some(entries) = &recorded {
        write_entries(home, &real_home, entries)
            .map_err(|error| storage("skill copies manifest", error))?;
    }
    Ok(report)
}

fn link_own_skill(
    real_home: &Path,
    target_dir: &Path,
    found: &str,
    skill: &OwnSkill,
    report: &mut SkillHomeLinks,
) {
    let source = real_home.join(OWN_SKILLS_FOLDER).join(&skill.entry);
    let target = target_dir.join(&skill.entry);
    if create_skill_link(&source, &target, found, &skill.entry) {
        report.linked.push(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill_doc(name: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: Skill {name}\n---\n{body}\n")
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn skill(name: &str, description: &str, file: &str) -> LinkedProjectSkill {
        LinkedProjectSkill {
            name: name.into(),
            description: description.into(),
            skill_file: PathBuf::from(file),
            folder: PathBuf::from(format!("/real/{name}")),
        }
    }

    fn project(name: &str, skills: Vec<LinkedProjectSkill>) -> LinkedSkillProject {
        LinkedSkillProject {
            name: name.into(),
            skills_root: PathBuf::from(format!("/repos/{name}/.agents/skills")),
            skills,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    const HOW: &str = "use them to plan and drive that project's work; code work still goes to a worker in that project, which has them too; name the skill in the spec.";
    const INDEX_HEAD: &str =
        "These are not loaded as your skills. When one fits, read its SKILL.md first:";

    #[test]
    fn index_lists_unloaded_projects_under_a_12000_character_budget() {
        let api = project(
            "api",
            vec![skill(
                "deploy",
                "Deploys the service",
                "/real/deploy/SKILL.md",
            )],
        );
        let web = project(
            "web",
            vec![skill("lint", "Lints the site", "/real/lint/SKILL.md")],
        );
        assert!(linked_skills_section(&[], &[]).is_none());
        assert!(linked_skills_section_with(&[], &[], true).is_none());
        let section =
            linked_skills_section(&[api.clone(), web.clone()], std::slice::from_ref(&web)).unwrap();
        assert_eq!(
            section,
            [
                "## Skills from linked projects",
                "",
                &format!("Skills from api, web: {HOW}"),
                "",
                INDEX_HEAD,
                "- web:",
                "  - lint: Lints the site → /real/lint/SKILL.md",
            ]
            .join("\n")
        );
        // `named` adds the skills the harness did load, leaving out the unloaded projects.
        assert_eq!(
            linked_skills_section_with(
                &[api.clone(), web.clone()],
                std::slice::from_ref(&web),
                true
            )
            .unwrap(),
            [
                "## Skills from linked projects",
                "",
                &format!("Skills from api, web: {HOW}"),
                "",
                "- api: deploy",
                "",
                INDEX_HEAD,
                "- web:",
                "  - lint: Lints the site → /real/lint/SKILL.md",
            ]
            .join("\n")
        );
        // A listing is matched by name and root, not identity.
        assert!(web.same(&web.clone()));
        assert_eq!(
            linked_skills_section(std::slice::from_ref(&api), &[]).unwrap(),
            [
                "## Skills from linked projects",
                "",
                &format!("Skills from api: {HOW}")
            ]
            .join("\n")
        );

        // The index stops at the budget and counts the skills it left out.
        let many = project(
            "big",
            (0..200)
                .map(|index| {
                    skill(
                        &format!("s{index}"),
                        &"x".repeat(200),
                        &format!("/real/s{index}/SKILL.md"),
                    )
                })
                .collect(),
        );
        let index = skill_index(std::slice::from_ref(&many));
        let listed = index
            .iter()
            .filter(|line| line.starts_with("  - s"))
            .count();
        assert!((40..=60).contains(&listed), "{listed}");
        assert_eq!(
            index.last().unwrap(),
            &format!("  - {} more not listed", 200 - listed)
        );
        // The budget caps the index, not the heading and the line that names the projects.
        let index_only = skill_index(std::slice::from_ref(&many)).join("\n");
        assert!(
            utf16_len(&index_only) <= INDEX_MAX_CHARS + 30,
            "{}",
            utf16_len(&index_only)
        );
        assert!(
            utf16_len(
                &linked_skills_section(std::slice::from_ref(&many), std::slice::from_ref(&many))
                    .unwrap()
            ) > INDEX_MAX_CHARS
        );

        // A project header that no longer fits counts the projects left out.
        let mut size = utf16_len(INDEX_HEAD);
        let mut projects: Vec<LinkedSkillProject> = Vec::new();
        while size + 12 < INDEX_MAX_CHARS - 2000 {
            let project = LinkedSkillProject::new(format!("p{}", projects.len()), "/r");
            size += utf16_len(&format!("- {}:", project.name)) + 1;
            projects.push(project);
        }
        // One skill line that leaves eleven characters: too few for the next project header.
        let fixed = utf16_len("  - k:  → /f");
        let last = projects.len() - 1;
        projects[last].skills.push(skill(
            "k",
            &"y".repeat(INDEX_MAX_CHARS - 12 - size - fixed),
            "/f",
        ));
        projects.push(LinkedSkillProject::new("overflow", "/o"));
        projects.push(LinkedSkillProject::new("overflow2", "/o"));
        let index = skill_index(&projects);
        assert_eq!(index.last().unwrap(), "- 2 more projects not listed");
        assert!(index.iter().any(|line| line.starts_with("  - k: ")));
        assert!(!index.iter().any(|line| line.contains("overflow")));
        // A skill line that no longer fits counts the skills left out.
        // A skill line that no longer fits counts the skills left out.
        let solo_header = utf16_len("- solo:") + 1;
        let solo = project(
            "solo",
            vec![
                skill(
                    "k",
                    &"y".repeat(INDEX_MAX_CHARS - 12 - utf16_len(INDEX_HEAD) - solo_header - fixed),
                    "/f",
                ),
                skill("after", "d", "/a"),
            ],
        );
        let index = skill_index(std::slice::from_ref(&solo));
        assert!(index.iter().any(|line| line.starts_with("  - k: ")));
        assert_eq!(index.last().unwrap(), "  - 1 more not listed");
        // As in Orca, the notice line is always added and counts a flat 30 against what follows,
        // so the index may pass the budget by no more than that line.
        let over = utf16_len(&index.join("\n")) as i64 - INDEX_MAX_CHARS as i64;
        assert!((0..=30).contains(&over), "{over}");
    }

    #[test]
    fn fingerprint_and_delta_follow_orcas_turn_update() {
        assert_eq!(turn_fingerprint(None), turn_fingerprint(Some("")));
        assert_eq!(
            turn_fingerprint(Some("abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let a = project("a", vec![skill("x", "d", "/x/SKILL.md")]);
        let b = project("b", vec![skill("y", "d", "/y/SKILL.md")]);
        assert_eq!(
            linked_skills_fingerprint(&[a.clone(), b.clone()]),
            linked_skills_fingerprint(&[b.clone(), a.clone()]),
            "stable across reorderings"
        );
        let mut reordered_skills = a.clone();
        reordered_skills
            .skills
            .insert(0, skill("w", "d", "/w/SKILL.md"));
        assert_ne!(
            linked_skills_fingerprint(std::slice::from_ref(&a)),
            linked_skills_fingerprint(&[reordered_skills])
        );
        let mut changed = a.clone();
        changed.skills[0].description = "changed".into();
        assert_ne!(
            linked_skills_fingerprint(std::slice::from_ref(&a)),
            linked_skills_fingerprint(&[changed])
        );
        assert_ne!(
            linked_skills_fingerprint(std::slice::from_ref(&a)),
            linked_skills_fingerprint(&[a.clone(), b.clone()])
        );
        assert_eq!(linked_skills_fingerprint(&[]), turn_fingerprint(Some("")));

        assert_eq!(linked_projects_key(None, None), None);
        assert_eq!(
            linked_projects_key(Some(&["b".into(), "a".into()]), None).unwrap(),
            "[\"a\",\"b\"]"
        );
        assert_eq!(
            linked_projects_key(
                Some(&["b".into(), "a".into()]),
                Some(&["z".into(), "y".into()].into_iter().collect())
            )
            .unwrap(),
            "{\"ids\":[\"a\",\"b\"],\"disabled\":[\"y\",\"z\"]}"
        );
        assert_eq!(
            linked_projects_key(Some(&["a".into()]), Some(&BTreeSet::new())).unwrap(),
            "[\"a\"]",
            "an empty disabled set adds nothing"
        );

        let current = "## Skills from linked projects\n\n- a: x";
        // Unknown before: always sent, whatever now.
        assert_eq!(
            linked_skills_delta(None, Some(current)).unwrap(),
            format!("{COPY_SKILLS}\n\n{current}")
        );
        assert_eq!(linked_skills_delta(None, None).unwrap(), COPY_NO_SKILLS);
        // Unchanged: nothing to send, whether the earlier value was the text or its fingerprint.
        assert_eq!(linked_skills_delta(Some(current), Some(current)), None);
        assert_eq!(
            linked_skills_delta(Some(&turn_fingerprint(Some(current))), Some(current)),
            None
        );
        // Changed: the replacement.
        assert_eq!(
            linked_skills_delta(Some("older"), Some(current)).unwrap(),
            format!("{COPY_SKILLS}\n\n{current}")
        );
        assert_eq!(
            linked_skills_delta(Some(current), None).unwrap(),
            COPY_NO_SKILLS
        );
    }

    #[cfg(unix)]
    #[test]
    fn admitted_skills_scan_in_place_and_the_folder_holds_their_links() {
        let base = tempfile::tempdir().unwrap();
        let repo = base.path().join("team-repo");
        let skills = repo.join(".claude").join("skills");
        write(
            &skills.join("ref-oss").join("SKILL.md"),
            "---\nname: ref-oss\ndescription: Look at   reference\n  repos\n---\n",
        );
        write(
            &skills.join("ref-oss").join("refs").join("SKILL.md"),
            "---\nname: nested\ndescription: d\n---\n",
        );
        write(&skills.join("not-askill").join("README.md"), "no skill");
        write(&skills.join("unnamed").join("SKILL.md"), "# No name\n");
        write(
            &base.path().join("outside").join("SKILL.md"),
            "---\nname: outside\ndescription: linked in\n---\n",
        );
        std::os::unix::fs::symlink(base.path().join("outside"), skills.join("outside")).unwrap();
        std::fs::create_dir_all(skills.join("linked-skill")).unwrap();
        std::os::unix::fs::symlink(
            base.path().join("outside").join("SKILL.md"),
            skills.join("linked-skill").join("SKILL.md"),
        )
        .unwrap();
        let listed = scan_skill_project("team-repo", &repo).unwrap();
        assert_eq!(listed.skills_root, skills);
        let real = |path: &Path| std::fs::canonicalize(path).unwrap().display().to_string();
        assert_eq!(
            listed
                .skills
                .iter()
                .map(|skill| format!(
                    "{}|{}|{}",
                    skill.name,
                    skill.description,
                    skill.folder.display()
                ))
                .collect::<Vec<_>>(),
            vec![
                // A skill reached through a link out of the project is still listed, in place.
                format!("nested|d|{}", real(&skills.join("ref-oss/refs"))),
                format!("outside|linked in|{}", real(&base.path().join("outside"))),
                format!(
                    "ref-oss|Look at reference repos|{}",
                    real(&skills.join("ref-oss"))
                ),
            ],
            "a SKILL.md that is itself a link, a folder without one, and one without a name never count"
        );
        assert!(scan_skill_project("empty", &base.path().join("nowhere")).is_none());
        assert_eq!(
            scan_linked_skill_project("x", &repo.join(".agents/skills"))
                .skills
                .len(),
            0
        );
        // `.agents/skills` is preferred over `.claude/skills` when it has skills.
        write(
            &repo.join(".agents/skills/first/SKILL.md"),
            "---\nname: first\ndescription: d\n---\n",
        );
        assert_eq!(
            scan_skill_project("team-repo", &repo).unwrap().skills_root,
            repo.join(".agents/skills")
        );

        // The skills folder gets one link per skill, in both shapes.
        let mut other = project("other", vec![skill("Deploy", "d", "/real/Deploy/SKILL.md")]);
        other.skills[0].folder = base.path().join("real").join("Deploy");
        write(
            &other.skills[0].folder.join("SKILL.md"),
            "---\nname: Deploy\ndescription: d\n---\n",
        );
        let mut lower = other.clone();
        lower.skills = vec![skill("deploy", "d", "/real/deploy/SKILL.md")];
        lower.skills[0].folder = base.path().join("real").join("deploy");
        write(
            &lower.skills[0].folder.join("SKILL.md"),
            "---\nname: deploy\ndescription: d\n---\n",
        );
        let folder = base.path().join("linked");
        std::fs::create_dir_all(folder.join("skills")).unwrap();
        write(&folder.join("skills").join("user-file.txt"), "kept");
        std::os::unix::fs::symlink(
            base.path().join("nowhere"),
            folder.join("skills").join("stale"),
        )
        .unwrap();
        let all = vec![listed.clone(), other.clone(), lower.clone()];
        sync_linked_skills_folder(&folder, &all).unwrap();
        for dir in [folder.join("skills"), folder.join(".claude").join("skills")] {
            // A link is named after the skill's folder, uniquely.
            let mut expected = vec!["Deploy", "deploy-2", "outside", "ref-oss", "refs"];
            if dir == folder.join("skills") {
                expected.push("user-file.txt");
            }
            assert_eq!(names(&dir), expected);
            assert_eq!(
                std::fs::canonicalize(dir.join("Deploy")).unwrap(),
                std::fs::canonicalize(base.path().join("real").join("Deploy")).unwrap()
            );
            assert_eq!(
                std::fs::canonicalize(dir.join("deploy-2")).unwrap(),
                std::fs::canonicalize(base.path().join("real").join("deploy")).unwrap()
            );
            assert_eq!(
                std::fs::canonicalize(dir.join("ref-oss")).unwrap(),
                std::fs::canonicalize(skills.join("ref-oss")).unwrap()
            );
            if dir == folder.join("skills") {
                assert_eq!(
                    std::fs::read_to_string(dir.join("user-file.txt")).unwrap(),
                    "kept",
                    "not a link: left alone"
                );
            }
        }
        // A second sync changes nothing; an unlinked project's links go.
        sync_linked_skills_folder(&folder, &all).unwrap();
        assert_eq!(names(&folder.join("skills")).len(), 6);
        sync_linked_skills_folder(&folder, std::slice::from_ref(&other)).unwrap();
        assert_eq!(
            names(&folder.join("skills")),
            vec!["Deploy", "user-file.txt"]
        );
        assert_eq!(
            names(&folder.join(".claude").join("skills")),
            vec!["Deploy"]
        );
        let root = linked_skills_root("team", &folder);
        assert!(root.links_out);
        assert_eq!(root.skills_root, folder.join("skills"));
        assert_eq!(root.plugin_dir, folder);
        assert_eq!(safe_name("a b/c"), "a-b-c");
        assert_eq!(
            safe_name("///"),
            "-",
            "a run of unsafe characters is one dash"
        );
        assert_eq!(safe_name(""), "project");
        assert_eq!(safe_name("///"), safe_name("/"));
        assert_eq!(safe_name("ok.name_1-2"), "ok.name_1-2");
        assert!(links_to(
            &folder.join("skills/Deploy"),
            &base.path().join("real").join("Deploy")
        ));
        assert!(!links_to(
            &folder.join("skills/Deploy"),
            &base.path().join("real").join("deploy")
        ));
        assert!(!links_to(
            &folder.join("skills/user-file.txt"),
            &base.path().join("real").join("Deploy")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_fresh_home_links_both_folders_and_a_new_skill_appears_alone() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("fresh-home");
        std::fs::create_dir_all(&home).unwrap();
        // No skills yet: `skills/` is made and both folders link to it.
        let report = link_skill_home(&home, false).unwrap();
        let real = std::fs::canonicalize(&home).unwrap();
        assert!(report.skills.is_empty());
        assert_eq!(
            report.linked,
            vec![home.join(".claude/skills"), home.join(".agents/skills")]
        );
        assert!(report.removed.is_empty() && report.copied.is_empty() && report.kept.is_empty());
        assert_eq!(report.skills_dir, real.join("skills"));
        for path in [home.join(".claude/skills"), home.join(".agents/skills")] {
            assert!(
                std::fs::symlink_metadata(&path)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "{}",
                path.display()
            );
            assert_eq!(std::fs::canonicalize(&path).unwrap(), real.join("skills"));
            assert!(
                report.folders.iter().any(|folder| folder.path == path
                    && folder.mode == SkillHomeFolderMode::LinkedToSkills)
            );
        }
        assert!(
            !home.join(".autonomics").exists(),
            "no manifest without copies"
        );
        // A skill written afterwards shows up under both folders with no further call.
        write(
            &home.join("skills").join("mid-chat").join("SKILL.md"),
            &skill_doc("mid-chat", "Added live."),
        );
        assert!(home.join(".claude/skills/mid-chat/SKILL.md").exists());
        assert!(home.join(".agents/skills/mid-chat/SKILL.md").exists());
        // Re-running is idempotent: the folder links stay as they are.
        let report = link_skill_home(&home, false).unwrap();
        assert!(report.linked.is_empty());
        assert_eq!(report.skills[0].name, "mid-chat");
        assert_eq!(report.skills[0].entry, "mid-chat");
        assert!(
            report
                .folders
                .iter()
                .all(|folder| folder.mode == SkillHomeFolderMode::LinkedToSkills)
        );
        assert!(home.join(".claude/skills/mid-chat/SKILL.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn per_skill_links_are_pruned_and_a_users_own_entries_are_never_touched() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("bot-home");
        std::fs::create_dir_all(&home).unwrap();
        let real = std::fs::canonicalize(&home).unwrap();
        for skill in ["kept", "gone", "last"] {
            write(
                &home.join("skills").join(skill).join("SKILL.md"),
                &skill_doc(skill, ""),
            );
        }
        // Legacy real agent folders: the user's dangling link and a real folder stay.
        std::fs::create_dir_all(home.join(".claude").join("skills")).unwrap();
        std::os::unix::fs::symlink(
            base.path().join("nowhere"),
            home.join(".claude/skills/theirs"),
        )
        .unwrap();
        write(
            &home.join(".agents/skills/own/SKILL.md"),
            &skill_doc("own", ""),
        );
        let report = link_skill_home(&home, false).unwrap();
        assert_eq!(
            report
                .skills
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            vec!["gone", "kept", "last"]
        );
        for folder in [".claude/skills", ".agents/skills"] {
            assert!(
                report
                    .folders
                    .iter()
                    .any(|f| f.path == home.join(folder)
                        && f.mode == SkillHomeFolderMode::PerSkillLinks),
                "{folder}"
            );
            for skill in ["gone", "kept", "last"] {
                assert_eq!(
                    std::fs::canonicalize(home.join(folder).join(skill)).unwrap(),
                    real.join("skills").join(skill)
                );
            }
        }
        assert_eq!(report.linked.len(), 6);
        // A skill removed from `skills/` loses its links; the user's entries stay.
        std::fs::remove_dir_all(home.join("skills").join("gone")).unwrap();
        let report = link_skill_home(&home, false).unwrap();
        assert_eq!(report.removed.len(), 2, "{:?}", report.removed);
        for folder in [".claude/skills", ".agents/skills"] {
            assert!(std::fs::symlink_metadata(home.join(folder).join("gone")).is_err());
            assert!(
                std::fs::symlink_metadata(home.join(folder).join("kept"))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
        assert!(
            std::fs::symlink_metadata(home.join(".claude/skills/theirs"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "someone else's dangling link is not ours to remove"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(".agents/skills/own/SKILL.md")).unwrap(),
            skill_doc("own", "")
        );
        // With no skills left, every own link goes and only the user's entries remain.
        std::fs::remove_dir_all(home.join("skills")).unwrap();
        link_skill_home(&home, false).unwrap();
        assert_eq!(names(&home.join(".claude/skills")), vec!["theirs"]);
        assert_eq!(names(&home.join(".agents/skills")), vec!["own"]);
    }

    #[cfg(unix)]
    #[test]
    fn per_skill_link_folders_migrate_to_folder_links_and_legacy_real_folders_stay() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("migrated-home");
        std::fs::create_dir_all(&home).unwrap();
        let real = std::fs::canonicalize(&home).unwrap();
        for skill in ["alpha", "beta"] {
            write(
                &home.join("skills").join(skill).join("SKILL.md"),
                &skill_doc(skill, ""),
            );
        }
        for folder in [".claude/skills", ".agents/skills"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
            for skill in ["alpha", "beta", "deleted"] {
                std::os::unix::fs::symlink(
                    real.join("skills").join(skill),
                    home.join(folder).join(skill),
                )
                .unwrap();
            }
        }
        let report = link_skill_home(&home, false).unwrap();
        assert_eq!(
            report.linked,
            vec![home.join(".claude/skills"), home.join(".agents/skills")]
        );
        for folder in [".claude/skills", ".agents/skills"] {
            assert_eq!(
                std::fs::canonicalize(home.join(folder)).unwrap(),
                real.join("skills")
            );
            assert!(home.join(folder).join("alpha/SKILL.md").exists());
            assert!(home.join(folder).join("beta/SKILL.md").exists());
        }
        write(
            &home.join("skills").join("gamma").join("SKILL.md"),
            &skill_doc("gamma", ""),
        );
        assert!(home.join(".claude/skills/gamma/SKILL.md").exists());

        // A legacy real folder with the user's own skill keeps its shape; the other is linked.
        let legacy = base.path().join("legacy-home");
        std::fs::create_dir_all(&legacy).unwrap();
        let real_legacy = std::fs::canonicalize(&legacy).unwrap();
        write(
            &legacy.join("skills").join("shared-skill").join("SKILL.md"),
            &skill_doc("shared-skill", ""),
        );
        write(
            &legacy.join(".claude/skills/legacy-only/SKILL.md"),
            &skill_doc("legacy-only", ""),
        );
        let report = link_skill_home(&legacy, false).unwrap();
        assert!(
            report
                .folders
                .iter()
                .any(|f| f.path == legacy.join(".claude/skills")
                    && f.mode == SkillHomeFolderMode::PerSkillLinks)
        );
        assert!(
            report
                .folders
                .iter()
                .any(|f| f.path == legacy.join(".agents/skills")
                    && f.mode == SkillHomeFolderMode::LinkedToSkills)
        );
        assert!(
            !std::fs::symlink_metadata(legacy.join(".claude/skills"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(legacy.join(".claude/skills/legacy-only/SKILL.md")).unwrap(),
            skill_doc("legacy-only", "")
        );
        assert!(
            std::fs::symlink_metadata(legacy.join(".claude/skills/shared-skill"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::canonicalize(legacy.join(".agents/skills")).unwrap(),
            real_legacy.join("skills")
        );

        // A `skills/` that is not a real folder changes nothing.
        let other = base.path().join("other-home");
        std::fs::create_dir_all(&other).unwrap();
        std::os::unix::fs::symlink(base.path().join("elsewhere"), other.join("skills")).unwrap();
        let report = link_skill_home(&other, false).unwrap();
        assert!(report.skills.is_empty() && report.linked.is_empty());
        assert!(
            report
                .folders
                .iter()
                .all(|f| f.mode == SkillHomeFolderMode::RealFolder)
        );
        assert!(!other.join(".claude").exists());
        // A harness folder someone else linked is left alone.
        std::fs::remove_file(other.join("skills")).unwrap();
        std::fs::create_dir_all(other.join("skills")).unwrap();
        std::os::unix::fs::symlink(base.path().join("elsewhere"), other.join(".agents")).unwrap();
        let report = link_skill_home(&other, false).unwrap();
        assert!(
            !report
                .folders
                .iter()
                .any(|f| f.path == other.join(".agents/skills")
                    && f.mode == SkillHomeFolderMode::LinkedToSkills)
        );
        assert!(links_to(
            &other.join(".agents"),
            &base.path().join("elsewhere")
        ));
        assert!(link_skill_home(&base.path().join("missing-home"), false).is_err());
    }

    #[cfg(unix)]
    mod copies {
        use super::*;
        use std::os::unix::fs::MetadataExt;

        const MANIFEST: &str = ".autonomics/skill-copies.json";

        fn manifest_of(home: &Path) -> crate::skills::home_copies::CopyEntries {
            crate::skills::home_copies::read_entries(home, &std::fs::canonicalize(home).unwrap())
                .unwrap()
        }

        fn set_pending(home: &Path, entry: &str, backup: &str) {
            let real = std::fs::canonicalize(home).unwrap();
            let mut entries = manifest_of(home);
            let record = entries.get_mut(entry).unwrap();
            record.previous_digest = None;
            record.pending_backup = Some(backup.to_string());
            crate::skills::home_copies::write_entries(home, &real, &entries).unwrap();
        }

        fn is_link(path: &Path) -> bool {
            std::fs::symlink_metadata(path)
                .unwrap()
                .file_type()
                .is_symlink()
        }

        fn inode(path: &Path) -> (u64, u64) {
            let meta = std::fs::metadata(path).unwrap();
            (meta.dev(), meta.ino())
        }

        fn is_root() -> bool {
            // SAFETY: `getuid` has no preconditions.
            unsafe { libc::getuid() == 0 }
        }

        #[test]
        fn copies_land_in_the_agents_folder_only_and_are_left_alone_when_unchanged() {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage\n---\nSteps.\n",
            );
            write(
                &home.join("skills/triage/references/guide.md"),
                "Guide v1\n",
            );
            let report = link_skill_home(&home, true).unwrap();
            let real = std::fs::canonicalize(&home).unwrap();
            let agents = home.join(".agents/skills");
            assert!(!is_link(&agents) && agents.is_dir());
            assert!(!is_link(&agents.join("triage")) && agents.join("triage").is_dir());
            assert_eq!(
                std::fs::read_to_string(agents.join("triage/references/guide.md")).unwrap(),
                "Guide v1\n"
            );
            assert!(is_link(&home.join(".claude/skills")));
            assert_eq!(
                std::fs::canonicalize(home.join(".claude/skills")).unwrap(),
                real.join("skills")
            );
            assert_eq!(
                std::fs::read_to_string(home.join(".claude/skills/triage/SKILL.md")).unwrap(),
                "---\nname: triage\ndescription: Skill triage\n---\nSteps.\n"
            );
            assert_eq!(report.copied, vec![agents.join("triage")]);
            assert_eq!(report.linked, vec![home.join(".claude/skills")]);
            assert!(report.kept.is_empty() && report.removed.is_empty());
            assert!(
                report
                    .folders
                    .iter()
                    .any(|f| f.name == "agents" && f.mode == SkillHomeFolderMode::TrackedCopies)
            );
            assert!(
                report
                    .folders
                    .iter()
                    .any(|f| f.name == "claude-code"
                        && f.mode == SkillHomeFolderMode::LinkedToSkills)
            );
            let manifest = manifest_of(&home);
            assert_eq!(manifest.len(), 1);
            assert_eq!(manifest["triage"].digest.len(), 64);
            // A second launch does not rewrite the copy.
            let before = inode(&agents.join("triage"));
            let report = link_skill_home(&home, true).unwrap();
            assert_eq!(inode(&agents.join("triage")), before);
            assert!(report.copied.is_empty() && report.kept.is_empty() && report.linked.is_empty());
            // Links are still what the Claude folder is.
            assert!(is_link(&home.join(".claude/skills")));
        }

        #[test]
        fn a_link_to_the_source_gives_way_to_a_copy_but_never_a_users_folder_or_an_outside_link() {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            std::fs::create_dir_all(&home).unwrap();
            let real = std::fs::canonicalize(&home).unwrap();
            let agents = home.join(".agents/skills");
            write(
                &home.join("skills/triage/SKILL.md"),
                &skill_doc("triage", ""),
            );
            write(
                &home.join("skills/user-owned/SKILL.md"),
                &skill_doc("user-owned", "From skills/."),
            );
            write(
                &home.join("skills/external/SKILL.md"),
                &skill_doc("external", "From skills."),
            );
            write(
                &base.path().join("outside/external/SKILL.md"),
                &skill_doc("external", "From outside."),
            );
            // A legacy real `.agents/skills` holding a per-skill link, a user folder, and an outside link.
            std::fs::create_dir_all(&agents).unwrap();
            std::os::unix::fs::symlink(real.join("skills/triage"), agents.join("triage")).unwrap();
            write(
                &agents.join("user-owned/SKILL.md"),
                "---\nname: user-owned\ndescription: Manual local copy\n---\n",
            );
            std::os::unix::fs::symlink(
                base.path().join("outside/external"),
                agents.join("external"),
            )
            .unwrap();
            let report = link_skill_home(&home, true).unwrap();
            assert!(!is_link(&agents.join("triage")));
            assert_eq!(
                std::fs::read_to_string(agents.join("user-owned/SKILL.md")).unwrap(),
                "---\nname: user-owned\ndescription: Manual local copy\n---\n"
            );
            assert!(is_link(&agents.join("external")));
            assert_eq!(
                std::fs::canonicalize(agents.join("external")).unwrap(),
                std::fs::canonicalize(base.path().join("outside/external")).unwrap()
            );
            assert_eq!(report.copied, vec![agents.join("triage")]);
            let kept: Vec<&str> = report
                .kept
                .iter()
                .map(|kept| kept.reason.as_str())
                .collect();
            // An outside link with no record is merely skipped; a folder is someone's own.
            assert_eq!(kept, vec!["skipped", "user-owned"], "{:?}", report.kept);
            assert_eq!(manifest_of(&home).len(), 1, "only the copy is tracked");
            // The Claude folder took its link; nothing was linked under `.agents/skills`.
            assert_eq!(report.linked, vec![home.join(".claude/skills")]);

            // Switching from a folder link to copies materializes real copies.
            let switched = base.path().join("switched-home");
            write(
                &switched.join("skills/triage/SKILL.md"),
                &skill_doc("triage", ""),
            );
            link_skill_home(&switched, false).unwrap();
            assert!(is_link(&switched.join(".agents/skills")));
            link_skill_home(&switched, true).unwrap();
            assert!(!is_link(&switched.join(".agents/skills")));
            assert!(!is_link(&switched.join(".agents/skills/triage")));
            assert_eq!(
                std::fs::read_to_string(switched.join(".agents/skills/triage/SKILL.md")).unwrap(),
                skill_doc("triage", "")
            );
            assert!(is_link(&switched.join(".claude/skills")));
            assert_eq!(
                std::fs::read_to_string(switched.join("skills/triage/SKILL.md")).unwrap(),
                skill_doc("triage", ""),
                "the source is never touched"
            );
            // And back: the folder of copies gives way to a folder link once copies are off.
            let report = link_skill_home(&switched, false).unwrap();
            assert!(report.kept.is_empty());
            // With tracked copies present the real folder is kept and its copy stays in place.
            assert!(!is_link(&switched.join(".agents/skills")));
        }

        #[test]
        fn pristine_copies_refresh_gone_skills_prune_and_user_files_stay() {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            let agents = home.join(".agents/skills");
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v1\n---\nv1\n",
            );
            write(&home.join("skills/triage/old.txt"), "old");
            write(
                &home.join("skills/notes/SKILL.md"),
                "---\nname: notes\ndescription: Skill notes v1\n---\nv1\n",
            );
            let report = link_skill_home(&home, true).unwrap();
            assert_eq!(report.copied.len(), 2);
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v2\n---\nv2\n",
            );
            std::fs::remove_file(home.join("skills/triage/old.txt")).unwrap();
            write(&home.join("skills/triage/new.txt"), "new");
            // Any user-added file must preserve the folder on refresh and prune.
            write(&agents.join("notes/._notes.md"), "keep me");
            write(
                &home.join("skills/notes/SKILL.md"),
                "---\nname: notes\ndescription: Skill notes v2\n---\nv2\n",
            );
            let report = link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(agents.join("triage/SKILL.md")).unwrap(),
                "---\nname: triage\ndescription: Skill triage v2\n---\nv2\n"
            );
            assert_eq!(
                std::fs::read_to_string(agents.join("triage/new.txt")).unwrap(),
                "new"
            );
            assert!(!agents.join("triage/old.txt").exists());
            assert_eq!(
                std::fs::read_to_string(agents.join("notes/._notes.md")).unwrap(),
                "keep me"
            );
            assert_eq!(
                std::fs::read_to_string(agents.join("notes/SKILL.md")).unwrap(),
                "---\nname: notes\ndescription: Skill notes v1\n---\nv1\n",
                "a copy the user added a file to is theirs: never replaced"
            );
            assert!(manifest_of(&home).contains_key("triage"));
            assert!(
                !manifest_of(&home).contains_key("notes"),
                "and no longer tracked"
            );
            assert_eq!(report.copied, vec![agents.join("triage")]);

            std::fs::remove_dir_all(home.join("skills")).unwrap();
            let report = link_skill_home(&home, true).unwrap();
            assert!(
                !agents.join("triage").exists(),
                "a pristine copy whose source is gone is pruned"
            );
            assert_eq!(report.removed, vec![agents.join("triage")]);
            assert_eq!(
                std::fs::read_to_string(agents.join("notes/._notes.md")).unwrap(),
                "keep me"
            );
            assert!(
                std::fs::symlink_metadata(home.join(MANIFEST)).is_err(),
                "an empty manifest is removed"
            );
            assert!(agents.is_dir());
        }

        #[test]
        fn an_unavailable_manifest_blocks_copies_until_it_is_available_again() {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v1\n---\nv1\n",
            );
            // Block the manifest folder with a plain file.
            write(&home.join(".autonomics"), "not-a-dir");
            let report = link_skill_home(&home, true).unwrap();
            assert!(std::fs::symlink_metadata(home.join(".agents/skills/triage")).is_err());
            assert!(
                report
                    .kept
                    .iter()
                    .any(|kept| kept.path == home.join(".agents/skills")
                        && kept.reason == "copy manifest unreadable")
            );
            std::fs::remove_file(home.join(".autonomics")).unwrap();
            link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(home.join(".agents/skills/triage/SKILL.md")).unwrap(),
                "---\nname: triage\ndescription: Skill triage v1\n---\nv1\n"
            );
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v2\n---\nv2\n",
            );
            link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(home.join(".agents/skills/triage/SKILL.md")).unwrap(),
                "---\nname: triage\ndescription: Skill triage v2\n---\nv2\n"
            );
        }

        #[test]
        fn links_inside_a_skill_are_never_copied_depth_is_bounded_and_manifest_names_are_contained()
        {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            let agents = home.join(".agents/skills");
            write(&base.path().join("secret/token.txt"), "top-secret");
            write(
                &home.join("skills/triage/SKILL.md"),
                &skill_doc("triage", ""),
            );
            std::os::unix::fs::symlink(
                base.path().join("secret"),
                home.join("skills/triage/linked-dir"),
            )
            .unwrap();
            // Depth exactly at the bound is copied completely; one level deeper is refused.
            let exact: Vec<String> = (0..16).map(|index| format!("d{index}")).collect();
            let deep_path = |skill: &str, extra: &[&str]| {
                let mut path = home.join("skills").join(skill);
                for segment in exact
                    .iter()
                    .map(String::as_str)
                    .chain(extra.iter().copied())
                {
                    path.push(segment);
                }
                path
            };
            write(&deep_path("triage", &[]).join("leaf.txt"), "at-limit");
            write(
                &home.join("skills/too-deep/SKILL.md"),
                &skill_doc("too-deep", ""),
            );
            write(
                &deep_path("too-deep", &["extra"]).join("leaf.txt"),
                "past-limit",
            );
            link_skill_home(&home, true).unwrap();
            assert!(std::fs::symlink_metadata(agents.join("triage/linked-dir")).is_err());
            assert_eq!(
                std::fs::read_to_string(
                    agents
                        .join("triage")
                        .join(exact.iter().collect::<PathBuf>())
                        .join("leaf.txt")
                )
                .unwrap(),
                "at-limit"
            );
            assert!(std::fs::symlink_metadata(agents.join("too-deep")).is_err());
            assert!(!manifest_of(&home).contains_key("too-deep"));
            // A recorded name with a traversal in it never reaches outside the skills folder.
            write(&home.join("keep/SKILL.md"), &skill_doc("keep", ""));
            let raw = std::fs::read_to_string(home.join(MANIFEST)).unwrap();
            let injected = raw.replace(
                "\"entries\": {",
                &format!(
                    "\"entries\": {{\n    \"../../keep\": {{ \"digest\": \"{}\" }},",
                    "0".repeat(64)
                ),
            );
            assert_ne!(raw, injected);
            std::fs::write(home.join(MANIFEST), injected).unwrap();
            link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(home.join("keep/SKILL.md")).unwrap(),
                skill_doc("keep", "")
            );
        }

        #[test]
        fn oversized_skills_are_refused_without_stopping_their_neighbors() {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            let agents = home.join(".agents/skills");
            write(
                &home.join("skills/ok-skill/SKILL.md"),
                &skill_doc("ok-skill", ""),
            );
            // Exceeds the file count: SKILL.md plus 512 assets.
            write(
                &home.join("skills/too-many/SKILL.md"),
                &skill_doc("too-many", ""),
            );
            for index in 0..512 {
                write(
                    &home.join(format!("skills/too-many/assets/f{index}.txt")),
                    "x",
                );
            }
            // Exceeds the single-file bound.
            write(
                &home.join("skills/too-big/SKILL.md"),
                &skill_doc("too-big", ""),
            );
            write(
                &home.join("skills/too-big/blob.bin"),
                &"b".repeat(4 * 1024 * 1024 + 1),
            );
            link_skill_home(&home, true).unwrap();
            assert!(agents.join("ok-skill/SKILL.md").exists());
            assert!(!agents.join("too-many").exists());
            assert!(!agents.join("too-big").exists());
            let mut listed = names(&agents);
            listed.sort();
            assert_eq!(listed, vec!["ok-skill"], "no leftover staging directories");
            // A user dropping oversized content into a managed copy preserves it, tracking stays,
            // and removing it reconciles cleanly.
            for index in 0..512 {
                write(
                    &home.join(format!(".agents/skills/ok-skill/node_modules/m{index}.js")),
                    "0",
                );
            }
            write(
                &home.join("skills/ok-skill/SKILL.md"),
                "---\nname: ok-skill\ndescription: Skill ok-skill\n---\nv2\n",
            );
            link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(agents.join("ok-skill/SKILL.md")).unwrap(),
                skill_doc("ok-skill", "")
            );
            assert!(
                manifest_of(&home).contains_key("ok-skill"),
                "tracking is retained on an over-limit destination"
            );
            std::fs::remove_dir_all(agents.join("ok-skill/node_modules")).unwrap();
            link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(agents.join("ok-skill/SKILL.md")).unwrap(),
                "---\nname: ok-skill\ndescription: Skill ok-skill\n---\nv2\n"
            );
        }

        #[test]
        fn a_crash_between_the_two_renames_is_recovered_on_the_next_launch() {
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            let agents = home.join(".agents/skills");
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v1\n---\nv1\n",
            );
            link_skill_home(&home, true).unwrap();
            // The copy was displaced to its backup and the swap never happened.
            let backup = crate::skills::home_copies::backup_name("triage");
            std::fs::rename(agents.join("triage"), agents.join(&backup)).unwrap();
            set_pending(&home, "triage", &backup);
            link_skill_home(&home, true).unwrap();
            assert!(!agents.join(&backup).exists());
            assert_eq!(
                std::fs::read_to_string(agents.join("triage/SKILL.md")).unwrap(),
                "---\nname: triage\ndescription: Skill triage v1\n---\nv1\n"
            );
            assert!(manifest_of(&home)["triage"].pending_backup.is_none());
            // Both exist: the published copy is kept and a displaced one with edits of its own
            // is preserved, no longer tracked.
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v2\n---\nv2\n",
            );
            link_skill_home(&home, true).unwrap();
            let displaced_digest = manifest_of(&home)["triage"].digest.clone();
            write(
                &home.join("skills/triage/SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v3\n---\nv3\n",
            );
            link_skill_home(&home, true).unwrap();
            let digest = manifest_of(&home)["triage"].digest.clone();
            assert_ne!(digest, displaced_digest);
            // A crash after the publish but before retirement, with a backup someone edited.
            let backup = crate::skills::home_copies::backup_name("triage");
            write(
                &agents.join(&backup).join("SKILL.md"),
                "---\nname: triage\ndescription: Skill triage v2\n---\nedited after publish\n",
            );
            let mut entries = manifest_of(&home);
            let record = entries.get_mut("triage").unwrap();
            record.previous_digest = Some(displaced_digest.clone());
            record.pending_backup = Some(backup.clone());
            crate::skills::home_copies::write_entries(
                &home,
                &std::fs::canonicalize(&home).unwrap(),
                &entries,
            )
            .unwrap();
            link_skill_home(&home, true).unwrap();
            assert!(
                agents.join(&backup).exists(),
                "a backup with local edits is preserved beside an intact published copy"
            );
            assert_eq!(
                std::fs::read_to_string(agents.join("triage/SKILL.md")).unwrap(),
                "---\nname: triage\ndescription: Skill triage v3\n---\nv3\n"
            );
            let record = &manifest_of(&home)["triage"];
            assert!(record.pending_backup.is_none(), "{record:?}");
            assert_eq!(record.digest, digest);
            // A backup that is a tree the record vouches for — the published copy, or the
            // displaced one — is retired.
            for content in [
                "---\nname: triage\ndescription: Skill triage v3\n---\nv3\n",
                "---\nname: triage\ndescription: Skill triage v2\n---\nv2\n",
            ] {
                let backup = crate::skills::home_copies::backup_name("triage");
                write(&agents.join(&backup).join("SKILL.md"), content);
                let mut entries = manifest_of(&home);
                let record = entries.get_mut("triage").unwrap();
                record.previous_digest = Some(displaced_digest.clone());
                record.pending_backup = Some(backup.clone());
                crate::skills::home_copies::write_entries(
                    &home,
                    &std::fs::canonicalize(&home).unwrap(),
                    &entries,
                )
                .unwrap();
                link_skill_home(&home, true).unwrap();
                assert!(!agents.join(&backup).exists(), "retired: {content:?}");
                let record = &manifest_of(&home)["triage"];
                assert!(
                    record.pending_backup.is_none() && record.digest == digest,
                    "{record:?}"
                );
            }
            // Whatever backups remain are hidden from skill walks.
            for name in names(&agents) {
                assert!(
                    crate::skills::discovery::is_skill_staging_entry_name(&name)
                        || name == "triage",
                    "{name}"
                );
            }
        }

        #[cfg(unix)]
        #[test]
        fn an_unreadable_manifest_does_not_erase_tracking() {
            if is_root() {
                return;
            }
            use std::os::unix::fs::PermissionsExt;
            let base = tempfile::tempdir().unwrap();
            let home = base.path().join("bot-home");
            let agents = home.join(".agents/skills");
            write(
                &home.join("skills/second/SKILL.md"),
                &skill_doc("second", ""),
            );
            link_skill_home(&home, true).unwrap();
            let manifest = home.join(MANIFEST);
            write(&home.join("skills/third/SKILL.md"), &skill_doc("third", ""));
            std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();
            let report = link_skill_home(&home, true).unwrap();
            std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert!(
                !agents.join("third").exists(),
                "nothing is published untracked"
            );
            assert!(
                report
                    .kept
                    .iter()
                    .any(|kept| kept.reason == "copy manifest unreadable")
            );
            let preserved: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
            assert_eq!(preserved["version"], 1);
            assert_eq!(
                preserved["entries"]["second"]["digest"]
                    .as_str()
                    .unwrap()
                    .len(),
                64
            );
            assert!(preserved["entries"].get("third").is_none());
            // An unreadable source SKILL.md never deletes its working copy.
            let source = home.join("skills/second/SKILL.md");
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o000)).unwrap();
            link_skill_home(&home, true).unwrap();
            assert_eq!(
                std::fs::read_to_string(agents.join("second/SKILL.md")).unwrap(),
                skill_doc("second", "")
            );
        }
    }
}
