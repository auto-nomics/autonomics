//! Install and uninstall skills for harnesses, with a ledger of what was
//! installed.
//!
//! The contracts are Orca's `shared/skills/installation/skill-install-contract.ts`
//! (scopes, providers, the preview's current-state classes, placement
//! topologies and statuses), `skill-install-failure.ts` (error codes),
//! `shared/skills/packages/skill-package-manifest.ts` (name and path rules,
//! links refused, size bounds, a `SKILL.md` required),
//! `shared/skills/paths/skill-path-containment.ts` (a path strictly inside a
//! root) and `shared/skills/deletion/*` (only what is managed is removed;
//! bundled and plugin skills are never). Orca's main-side file operations are
//! not in the sparse checkout; the transaction here is built from those
//! contracts: stage beside the destination, publish by rename, place
//! symlinks or copies for each provider that keeps a private root, and
//! record everything in a ledger under `ledger_dir`, with a write-ahead
//! journal that [`recover_stale_staging`] undoes or completes at startup.
//!
//! Orca installs `skills` packages (`application/vnd.orca.skill+tar+gzip`
//! with a signed manifest). This module takes plain sources instead: a
//! folder, a `.tar.gz`/`.zip` archive holding a `SKILL.md`, or a GitHub
//! repository — the "local-file" ingress, widened — and applies the package
//! rules to what it extracts.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{AcpError, Result};

pub(crate) mod system;

use super::discovery::is_skill_staging_entry_name;
use super::frontmatter::parse_skill_frontmatter;
use super::fsutil::{
    PathState, SKILL_TREE_LIMITS, TreeWalkFailure, copy_tree, digest_tree, inspect_path,
    make_symlink, remove_tree, write_file_atomic,
};
use super::home_copies::{backup_name, stage_name};
use super::linked::links_to;
use super::plugins::stable_path_id;
use super::providers::{
    SkillProviderDestination, canonical_skills_root, resolve_environment_skill_provider_roots,
    resolve_skill_provider_destinations,
};

/// A skill name: 1–64 characters, a lowercase letter or digit first, then
/// lowercase letters, digits and dashes (Orca `SKILL_NAME_PATTERN`).
pub fn is_valid_skill_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    match bytes.first() {
        Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit() => {}
        _ => return false,
    }
    bytes.len() <= 64
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && !is_windows_reserved_segment(name)
}

/// Orca `WINDOWS_RESERVED_SEGMENT`: `con`, `prn`, `aux`, `nul`, `com1`–`com9`,
/// `lpt1`–`lpt9`, with or without an extension.
fn is_windows_reserved_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default();
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// Most bytes one packaged path may take (Orca's manifest schema bound).
pub const SKILL_PACKAGE_MAX_PATH_BYTES: usize = 1024;
/// Most segments below a skill folder a file may sit (Orca's segment bound).
pub const SKILL_PACKAGE_MAX_PATH_SEGMENTS: usize = 16;
/// Most files in one skill (Orca `files.max(512)`).
pub const SKILL_PACKAGE_MAX_FILES: usize = 512;
/// Most bytes in one file of a skill (Orca `size.max(4 MiB)`).
pub const SKILL_PACKAGE_MAX_SINGLE_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Most bytes in one skill, files together (Orca `totalBytes` bound).
pub const SKILL_PACKAGE_MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// Most bytes in a compressed archive (Orca `compressedBytes.max(40 MiB)`).
pub const SKILL_PACKAGE_MAX_COMPRESSED_BYTES: u64 = 40 * 1024 * 1024;

/// A path inside a skill that no filesystem can hold safely (Orca
/// `validateSkillPackagePath`, which also requires the name to be in NFC;
/// no normalization crate is at hand, so composed text is taken as it is).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSkillPackagePath;

impl std::fmt::Display for InvalidSkillPackagePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "skill-package-path-invalid")
    }
}

/// The separators this platform writes in a relative path, as the `/` a
/// packaged path uses.
fn portable_relative_path(path: &str) -> String {
    if std::path::MAIN_SEPARATOR == '/' {
        path.to_string()
    } else {
        path.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

/// Check one path of a skill: relative, `/`-separated, at most 16 named
/// segments of at most 255 bytes, no control character, none of `:*?"<>|`,
/// no segment ending in a space or a dot, no Windows-reserved name (Orca
/// `validateSkillPackagePath`). This is the zip-slip guard: an absolute path,
/// a `..`, or a backslash drive path is refused.
pub fn validate_skill_package_path(path: &str) -> std::result::Result<(), InvalidSkillPackagePath> {
    if path.len() > SKILL_PACKAGE_MAX_PATH_BYTES {
        return Err(InvalidSkillPackagePath);
    }
    if path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return Err(InvalidSkillPackagePath);
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() > SKILL_PACKAGE_MAX_PATH_SEGMENTS
        || segments
            .iter()
            .any(|segment| segment.is_empty() || *segment == "." || *segment == "..")
    {
        return Err(InvalidSkillPackagePath);
    }
    for segment in segments {
        if segment.len() > 255
            || segment.chars().any(|c| (c as u32) <= 0x1f)
            || segment.contains([':', '*', '?', '"', '<', '>', '|'])
            || segment.ends_with([' ', '.'])
            || is_windows_reserved_segment(segment)
        {
            return Err(InvalidSkillPackagePath);
        }
    }
    Ok(())
}

/// Why two packaged paths cannot coexist on a case-insensitive filesystem:
/// the same folded file, or a file where another path needs a folder (Orca
/// `rejectSkillPackagePathCollisions`). Paths must already be valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillPackageCollision {
    CaseCollision,
    PathCollision,
}

impl std::fmt::Display for SkillPackageCollision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CaseCollision => write!(f, "skill-package-case-collision"),
            Self::PathCollision => write!(f, "skill-package-path-collision"),
        }
    }
}

pub fn reject_skill_package_path_collisions(
    paths: &[String],
) -> std::result::Result<(), SkillPackageCollision> {
    // Why: with '/' as NUL (never in a valid path), a file sorts directly before its own children.
    let mut folded: Vec<String> = paths
        .iter()
        .map(|path| path.to_lowercase().replace('/', "\0"))
        .collect();
    folded.sort();
    for pair in folded.windows(2) {
        if pair[0] == pair[1] {
            return Err(SkillPackageCollision::CaseCollision);
        }
        if pair[1].starts_with(&format!("{}\0", pair[0])) {
            return Err(SkillPackageCollision::PathCollision);
        }
    }
    Ok(())
}

/// Whether `path` sits strictly below `root`; the root itself is not inside
/// (Orca `skillPathInside`).
pub fn skill_path_inside(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .is_ok_and(|relative| !relative.as_os_str().is_empty())
}

/// Where a skill is installed for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillScope {
    Global,
    Workspace {
        #[cfg_attr(feature = "schema", schema(value_type = String))]
        cwd: PathBuf,
    },
}

impl SkillScope {
    /// Whether this is the user-wide scope.
    pub fn is_global(&self) -> bool {
        matches!(self, Self::Global)
    }

    /// The folder whose `.agents/skills` is the canonical root: the home for
    /// a global install, the workspace otherwise.
    pub fn root(&self, home: &Path) -> PathBuf {
        match self {
            Self::Global => home.to_path_buf(),
            Self::Workspace { cwd } => cwd.clone(),
        }
    }

    /// Identifies the destination in the ledger (Orca `destinationIdentity`):
    /// a digest of the scope's root, so two workspaces are told apart.
    pub fn identity(&self, home: &Path) -> String {
        let root = super::providers::lexical_resolve(&self.root(home));
        let key = if cfg!(windows) {
            root.to_string_lossy().to_lowercase()
        } else {
            root.display().to_string()
        };
        stable_path_id(Path::new(&key))
    }
}

/// What to install from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillInstallSource {
    /// A versioned package shipped with Autonomics.
    System { id: String, version: String },
    /// A folder holding a `SKILL.md`.
    LocalDir {
        #[cfg_attr(feature = "schema", schema(value_type = String))]
        path: PathBuf,
    },
    /// A `.tar.gz`, `.tgz`, `.tar` or `.zip` archive holding a `SKILL.md` at
    /// its root, or in a single top-level folder.
    Archive {
        #[cfg_attr(feature = "schema", schema(value_type = String))]
        path: PathBuf,
    },
    /// A GitHub repository: `owner/repo`, an `https://github.com/…` URL, or
    /// such a URL with `/tree/<reference>/<path>`. `path` picks a folder of
    /// the repository and `reference` a branch, tag or commit; the default
    /// branch and the root otherwise.
    GitHub {
        repo: String,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        reference: Option<String>,
    },
}

/// An install request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct InstallSkillRequest {
    pub source: SkillInstallSource,
    pub scope: SkillScope,
    /// The harnesses to install for, by preset id, in the provider table's
    /// order whatever order they are named in. Empty installs into the
    /// canonical root alone.
    #[serde(default)]
    pub providers: Vec<String>,
    /// The user's home folder.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub home: PathBuf,
    /// The environment the harnesses run with, which relocates their homes.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Where the ledger of installed skills and the recovery journal live.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub ledger_dir: PathBuf,
    /// Private roots get an independent copy of the skill instead of a link
    /// to the canonical one (Orca's `independent-copy` topology).
    #[serde(default)]
    pub copies: bool,
}

/// How a provider reaches an installed skill (Orca's placement topologies:
/// `canonical-copy`, `provider-alias`, `independent-copy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum PlacementMode {
    /// The skill itself, in the canonical `.agents/skills` root.
    Canonical,
    /// A link in the provider's root to the canonical skill.
    Symlink,
    /// A copy of the skill in the provider's root.
    Copy,
}

/// One provider's placement of an installed skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillPlacement {
    pub provider: String,
    /// The provider's skill root the placement sits in.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub root_path: PathBuf,
    /// The skill folder itself.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skill_path: PathBuf,
    pub mode: PlacementMode,
}

/// A provider the skill could not be placed for, and why (Orca's provider
/// placement `state: 'conflict' | 'missing'`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillPlacementSkip {
    pub provider: String,
    pub reason: String,
}

/// How an install ended (Orca `SkillInstallResult.status`, narrowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum SkillInstallStatus {
    /// The skill was not there before.
    Installed,
    /// A managed, unmodified skill was replaced.
    Updated,
    /// The same content was already installed.
    Unchanged,
    /// Some providers could not be placed for.
    Partial,
}

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct SkillInstallOutcome {
    pub name: String,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub canonical_path: PathBuf,
    pub placements: Vec<SkillPlacement>,
    /// Providers whose placement failed and was rolled back.
    pub rolled_back: Vec<String>,
    pub status: SkillInstallStatus,
    /// Providers skipped because something of the user's is in the way.
    pub skipped: Vec<SkillPlacementSkip>,
}

/// What to do about a skill already at the destination (Orca
/// `conflictResolution`). `ReplaceUnmodified` is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum ConflictResolution {
    /// Replace a skill this ledger installed and the user has not changed;
    /// refuse any other.
    #[default]
    ReplaceUnmodified,
    /// Replace whatever is there, the user's own edits included.
    ReplaceAndDiscardLocal,
    /// Refuse to change anything already installed.
    Cancel,
}

/// What is at the destination before an install (Orca `currentState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub enum InstallState {
    /// Nothing.
    Missing,
    /// A managed install with the incoming content already.
    Unchanged,
    /// A managed install the user has not changed, with other content.
    CleanUpdate,
    /// A managed install the user changed since.
    Modified,
    /// Something there that this ledger did not install.
    Unowned,
    /// A link pointing outside the skill roots.
    ExternalLink,
    /// Something of another skill's occupying this skill's name.
    NameCollision,
}

impl InstallState {
    /// Orca's conflict kinds for the states that are one.
    pub fn conflict(&self) -> Option<&'static str> {
        match self {
            Self::Modified => Some("modified"),
            Self::Unowned => Some("unowned"),
            Self::ExternalLink => Some("external-link"),
            Self::NameCollision => Some("name-collision"),
            _ => None,
        }
    }
}

/// One recorded placement, with what proves a copy or link is still ours.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct RecordedPlacement {
    pub provider: String,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub root_path: PathBuf,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub skill_path: PathBuf,
    pub mode: PlacementMode,
    /// The digest of the tree as placed, for a canonical copy or a copy.
    #[serde(default)]
    pub digest: Option<String>,
}

/// The ledger's record of one managed install (Orca `ManagedSkillInstall`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ManagedSkillInstall {
    pub name: String,
    pub scope: SkillScope,
    pub destination_identity: String,
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub canonical_path: PathBuf,
    pub placements: Vec<RecordedPlacement>,
    /// The digest of the canonical tree as installed.
    pub digest: String,
    #[serde(default)]
    pub description: Option<String>,
    pub source: SkillInstallSource,
    /// RFC 3339 UTC.
    pub installed_at: String,
    /// The install that wrote this record; a journal with the same id was
    /// committed.
    pub operation_id: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Ledger {
    version: u8,
    installs: Vec<ManagedSkillInstall>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    system_skills: BTreeMap<String, BTreeMap<String, super::system::SystemSkillState>>,
}

const LEDGER_VERSION: u8 = 1;
const LEDGER_FILE: &str = "installs.json";
const JOURNAL_DIR: &str = "journal";
const EXTRACT_DIR: &str = "extract";

fn storage(context: &str, error: impl std::fmt::Display) -> AcpError {
    AcpError::Storage(format!("{context}: {error}"))
}

fn invalid(code: &str, detail: impl std::fmt::Display) -> AcpError {
    AcpError::InvalidConfig(format!("{code}: {detail}"))
}

/// The path of the ledger file under `ledger_dir`.
pub fn ledger_path(ledger_dir: &Path) -> PathBuf {
    ledger_dir.join(LEDGER_FILE)
}

fn read_ledger(ledger_dir: &Path) -> Result<Ledger> {
    let path = ledger_path(ledger_dir);
    match std::fs::read(&path) {
        Ok(bytes) if bytes.is_empty() => Ok(Ledger {
            version: LEDGER_VERSION,
            ..Ledger::default()
        }),
        Ok(bytes) => {
            let ledger: Ledger = serde_json::from_slice(&bytes)
                .map_err(|error| storage("skill-install-ledger-unreadable", error))?;
            if ledger.version != LEDGER_VERSION {
                return Err(storage(
                    "skill-install-ledger-unreadable",
                    format!("unsupported version {}", ledger.version),
                ));
            }
            Ok(ledger)
        }
        Err(error) if super::fsutil::is_definitive_absence(&error) => Ok(Ledger {
            version: LEDGER_VERSION,
            ..Ledger::default()
        }),
        Err(error) => Err(storage("skill-install-ledger-unreadable", error)),
    }
}

fn write_ledger(ledger_dir: &Path, ledger: &Ledger) -> Result<()> {
    let mut payload = serde_json::to_string_pretty(ledger)
        .map_err(|error| storage("skill-install-ledger", error))?;
    payload.push('\n');
    write_file_atomic(&ledger_path(ledger_dir), payload.as_bytes())
        .map_err(|error| storage("skill-install-ledger", error))
}

/// Every skill the ledger records as installed, newest last (Orca's
/// `ManagedSkillInstall` list).
pub fn list_installed(ledger_dir: &Path) -> Result<Vec<ManagedSkillInstall>> {
    Ok(read_ledger(ledger_dir)?.installs)
}

/// One install's ledger record, if any.
pub fn find_installed(
    ledger_dir: &Path,
    name: &str,
    scope: &SkillScope,
    home: &Path,
) -> Result<Option<ManagedSkillInstall>> {
    let identity = scope.identity(home);
    Ok(read_ledger(ledger_dir)?
        .installs
        .into_iter()
        .find(|install| install.name == name && install.destination_identity == identity))
}

/// One step of a write-ahead journal: what an in-flight install has done to
/// the filesystem so far, so a crash leaves nothing half-installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JournalStep {
    /// A staged tree is on disk at `path`.
    Staged { path: PathBuf },
    /// The real tree at `from` was moved aside to `backup`.
    Displaced { from: PathBuf, backup: PathBuf },
    /// A link that stood at `path` was removed; nothing can bring it back.
    RemovedLink { path: PathBuf },
    /// A placement `path` was made in `mode`, a tree of `digest` for a copy.
    Placed {
        path: PathBuf,
        mode: PlacementMode,
        digest: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    id: String,
    name: String,
    destination_identity: String,
    canonical_path: PathBuf,
    started_at: i64,
    steps: Vec<JournalStep>,
}

/// A provider lock per ledger: two installs in one ledger take turns, and a
/// caller that finds one busy is told so (Orca `skill-install-busy`).
static LEDGER_LOCKS: LazyLock<Mutex<BTreeMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

async fn lock_ledger(ledger_dir: &Path) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let lock = {
        let mut locks = LEDGER_LOCKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(ledger_dir.to_path_buf())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.try_lock_owned()
        .map_err(|_| AcpError::Busy("skill-install-busy".to_string()))
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The package path rules, applied to a folder installed from as it is:
/// every file below `dir` must sit where a package could carry it, and no
/// two may collide where case is ignored (Orca validates a package's manifest
/// before extracting it; a folder is the same content unarchived).
fn check_folder_paths(dir: &Path) -> Result<()> {
    let mut paths = Vec::new();
    for entry in walkdir::WalkDir::new(dir).follow_links(false) {
        let entry = entry.map_err(|error| invalid("skill-package-path-invalid", error))?;
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(dir)
            .map_err(|_| invalid("skill-package-path-invalid", entry.path().display()))?;
        let path = portable_relative_path(&relative.to_string_lossy());
        validate_skill_package_path(&path)
            .map_err(|InvalidSkillPackagePath| invalid("skill-package-path-invalid", &path))?;
        paths.push(path);
    }
    reject_skill_package_path_collisions(&paths)
        .map_err(|collision| invalid(&collision.to_string(), dir.display()))
}

/// The identity a `SKILL.md` gives its folder: the declared `name` and
/// `description`, else the folder's own name; the name must be a valid one
/// (Orca `validateSkillPackageName`). A `SKILL.md` that is itself a link
/// could be any file, so it never counts.
fn read_skill_identity(dir: &Path) -> Result<(String, Option<String>)> {
    let skill_file = dir.join("SKILL.md");
    match inspect_path(&skill_file) {
        PathState::Present(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
        PathState::Present(_) => return Err(invalid("skill-package-link", "SKILL.md is a link")),
        _ => {
            return Err(invalid(
                "skill-package-skill-markdown-required",
                dir.display(),
            ));
        }
    }
    let mut content = Vec::new();
    std::fs::File::open(&skill_file)
        .and_then(|mut file| file.read_to_end(&mut content))
        .map_err(|error| storage("skill-package-skill-markdown-required", error))?;
    let frontmatter = parse_skill_frontmatter(&String::from_utf8_lossy(&content));
    let name = match frontmatter.name {
        Some(name) => name,
        None => dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    if !is_valid_skill_name(&name) {
        return Err(invalid("skill-package-skill-name-invalid", name));
    }
    Ok((name, frontmatter.description))
}

/// What sits at the canonical path, against the ledger and the incoming
/// digest (Orca's preview classification).
fn classify_install(
    canonical_path: &Path,
    existing: Option<&ManagedSkillInstall>,
    incoming_digest: &str,
) -> InstallState {
    match inspect_path(canonical_path) {
        PathState::Missing => InstallState::Missing,
        PathState::Unreadable => match existing {
            Some(_) => InstallState::Modified,
            None => InstallState::Unowned,
        },
        PathState::Present(meta) if meta.file_type().is_symlink() => InstallState::ExternalLink,
        PathState::Present(meta) if !meta.is_dir() => InstallState::Unowned,
        PathState::Present(_) => {
            let on_disk = digest_tree(canonical_path, false, &SKILL_TREE_LIMITS).ok();
            match existing {
                Some(existing) => {
                    let Some(on_disk) = on_disk else {
                        return InstallState::Modified;
                    };
                    if on_disk.digest == existing.digest {
                        if on_disk.digest == incoming_digest {
                            InstallState::Unchanged
                        } else {
                            InstallState::CleanUpdate
                        }
                    } else {
                        InstallState::Modified
                    }
                }
                None => {
                    // Something of another skill's that merely occupies the name.
                    match read_skill_identity(canonical_path) {
                        Ok((declared, _))
                            if declared
                                != canonical_path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default() =>
                        {
                            InstallState::NameCollision
                        }
                        _ => InstallState::Unowned,
                    }
                }
            }
        }
    }
}

/// What an install will meet at the destination (Orca's `SkillInstallPreview`).
pub fn install_state(
    req: &InstallSkillRequest,
    incoming_digest: &str,
    name: &str,
) -> Result<InstallState> {
    let scope_root = req.scope.root(&req.home);
    let canonical_path = canonical_skills_root(&scope_root).join(name);
    let existing = find_installed(&req.ledger_dir, name, &req.scope, &req.home)?;
    Ok(classify_install(
        &canonical_path,
        existing.as_ref(),
        incoming_digest,
    ))
}

/// Where an archive was extracted to, and the folder in it that is the skill.
struct Extracted {
    dir: PathBuf,
    /// The extraction folder, removed when this is dropped.
    cleanup: Vec<PathBuf>,
    /// The scratch folder every extraction goes under; removed once empty.
    scratch: PathBuf,
}

impl Drop for Extracted {
    fn drop(&mut self) {
        for path in &self.cleanup {
            let _ = remove_tree(path);
        }
        // Only once nothing else is being extracted into it.
        let _ = std::fs::remove_dir(&self.scratch);
    }
}

/// Check one archive member before anything is written: its path is valid
/// and distinct from the others, it is a plain file or folder, and it is
/// within the size bounds.
struct MemberCheck {
    files: Vec<String>,
    entries: usize,
    total_bytes: u64,
}

impl MemberCheck {
    fn new() -> Self {
        Self {
            files: Vec::new(),
            entries: 0,
            total_bytes: 0,
        }
    }

    fn file(&mut self, path: &str, size: u64) -> Result<()> {
        validate_skill_package_path(path)
            .map_err(|InvalidSkillPackagePath| invalid("skill-package-path-invalid", path))?;
        self.entries += 1;
        if self.entries > 4 * SKILL_PACKAGE_MAX_FILES {
            return Err(invalid(
                "skill-package-total-size-limit",
                "too many entries",
            ));
        }
        if size > SKILL_PACKAGE_MAX_SINGLE_FILE_BYTES {
            return Err(invalid(
                "skill-package-total-size-limit",
                format!("{path} is over the single-file bound"),
            ));
        }
        self.total_bytes = self.total_bytes.saturating_add(size);
        if self.files.len() >= SKILL_PACKAGE_MAX_FILES {
            return Err(invalid("skill-package-total-size-limit", "too many files"));
        }
        if self.total_bytes > SKILL_PACKAGE_MAX_TOTAL_BYTES {
            return Err(invalid(
                "skill-package-total-size-limit",
                "over the total bound",
            ));
        }
        self.files.push(path.to_string());
        Ok(())
    }

    fn folder(&mut self, path: &str) -> Result<()> {
        validate_skill_package_path(path)
            .map_err(|InvalidSkillPackagePath| invalid("skill-package-path-invalid", path))?;
        self.entries += 1;
        if self.entries > 4 * SKILL_PACKAGE_MAX_FILES {
            return Err(invalid(
                "skill-package-total-size-limit",
                "too many entries",
            ));
        }
        Ok(())
    }

    /// A `SKILL.md` at the root, or in the single top-level folder a
    /// repository archive wraps everything in (Orca `parseSkillPackageManifest`
    /// requires the file; the folder is this module's archive shape).
    ///
    /// With `require_skill_markdown` set, the skill must be the whole archive;
    /// when a folder of it will be picked instead, only the collisions are
    /// checked here and the folder's own `SKILL.md` when it is read.
    fn finish(&self, require_skill_markdown: bool) -> Result<()> {
        let at_root = !require_skill_markdown || self.files.iter().any(|path| path == "SKILL.md");
        let tops: std::collections::BTreeSet<String> = self
            .files
            .iter()
            .filter_map(|path| path.split('/').next().map(ToOwned::to_owned))
            .collect();
        let in_one_folder = !require_skill_markdown
            || (tops.len() == 1
                && tops.iter().any(|top| {
                    self.files
                        .iter()
                        .any(|path| path == &format!("{top}/SKILL.md"))
                }));
        if !at_root && !in_one_folder {
            return Err(invalid(
                "skill-package-skill-markdown-required",
                "no SKILL.md at the archive root, nor in a single top-level folder",
            ));
        }
        reject_skill_package_path_collisions(&self.files)
            .map_err(|collision| invalid(&collision.to_string(), ""))
    }
}

fn write_member(root: &Path, path: &str, bytes: &[u8], executable: bool) -> Result<()> {
    let target = root.join(path);
    // Defense in depth behind `validate_skill_package_path`: never write outside the root.
    if !skill_path_inside(root, &target) {
        return Err(invalid("skill-package-path-invalid", path));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| storage("skill-package-extract", error))?;
    }
    std::fs::write(&target, bytes).map_err(|error| storage("skill-package-extract", error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))
            .map_err(|error| storage("skill-package-extract", error))?;
    }
    #[cfg(not(unix))]
    {
        let _ = executable;
    }
    Ok(())
}

fn is_zip(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase),
        Some(ref extension) if extension == "zip"
    )
}

fn is_tar(path: &Path) -> bool {
    let stem = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lower = stem.to_ascii_lowercase();
    lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".tar")
}

fn read_bounded(file: &Path, max: u64) -> Result<Vec<u8>> {
    let bytes = std::fs::File::open(file)
        .and_then(|file| {
            let mut bytes = Vec::new();
            file.take(max + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        })
        .map_err(|error| storage("skill-package-archive", error))?;
    if bytes.len() as u64 > max {
        return Err(invalid(
            "skill-package-total-size-limit",
            "compressed archive over the bound",
        ));
    }
    Ok(bytes)
}

fn extract_tar(archive: &Path, root: &Path, require_skill_markdown: bool) -> Result<()> {
    let gzip = archive
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|name| name.ends_with(".gz") || name.ends_with(".tgz"));
    let bytes = read_bounded(archive, SKILL_PACKAGE_MAX_COMPRESSED_BYTES)?;
    let open = || -> io::Result<Box<dyn io::Read>> {
        let cursor: Box<dyn io::Read> = Box::new(io::Cursor::new(bytes.clone()));
        Ok(if gzip {
            Box::new(flate2::read::GzDecoder::new(cursor))
        } else {
            cursor
        })
    };
    for pass in 0..2 {
        let mut tar =
            tar::Archive::new(open().map_err(|error| storage("skill-package-archive", error))?);
        let mut check = MemberCheck::new();
        let mut entries = tar
            .entries()
            .map_err(|error| storage("skill-package-archive", error))?;
        while let Some(mut entry) = entries
            .next()
            .transpose()
            .map_err(|error| storage("skill-package-archive", error))?
        {
            let header = entry.header();
            // Read everything the header says before the entry is read through.
            let kind = header.entry_type();
            let size = header
                .size()
                .map_err(|error| storage("skill-package-archive", error))?;
            let executable = header.mode().map(|mode| mode & 0o111 != 0).unwrap_or(false);
            let raw = entry.path_bytes();
            let path = String::from_utf8(raw.into_owned())
                .map_err(|_| invalid("skill-package-path-invalid", "not UTF-8"))?;
            let path = path.trim_end_matches('/').to_string();
            // A PAX global header is archive metadata (GitHub writes one), not a file; the
            // crate surfaces it as an entry.
            if kind == tar::EntryType::XGlobalHeader {
                continue;
            }
            match kind {
                tar::EntryType::Symlink | tar::EntryType::Link => {
                    // A link member could point anywhere, out of the skill included.
                    return Err(invalid("skill-package-link", path));
                }
                tar::EntryType::Directory => {
                    if !path.is_empty() && path != "." {
                        check.folder(&path)?;
                    }
                    if pass == 1 && !path.is_empty() && path != "." {
                        validate_skill_package_path(&path).map_err(|InvalidSkillPackagePath| {
                            invalid("skill-package-path-invalid", &path)
                        })?;
                        std::fs::create_dir_all(root.join(&path))
                            .or_else(|error| {
                                if error.kind() == io::ErrorKind::AlreadyExists {
                                    Ok(())
                                } else {
                                    Err(error)
                                }
                            })
                            .map_err(|error| storage("skill-package-extract", error))?;
                    }
                }
                tar::EntryType::Regular
                | tar::EntryType::Continuous
                | tar::EntryType::GNUSparse => {
                    check.file(&path, size)?;
                    if pass == 1 {
                        let mut bytes = Vec::with_capacity(size.min(1 << 20) as usize);
                        entry
                            .read_to_end(&mut bytes)
                            .map_err(|error| storage("skill-package-archive", error))?;
                        if bytes.len() as u64 != size {
                            return Err(storage(
                                "skill-package-archive",
                                "member shorter than its header",
                            ));
                        }
                        write_member(root, &path, &bytes, executable)?;
                    }
                }
                _ => return Err(invalid("skill-package-path-invalid", path)),
            }
        }
        if pass == 0 {
            check.finish(require_skill_markdown)?;
        }
    }
    Ok(())
}

fn extract_zip(archive: &Path, root: &Path, require_skill_markdown: bool) -> Result<()> {
    let file =
        std::fs::File::open(archive).map_err(|error| storage("skill-package-archive", error))?;
    if file
        .metadata()
        .map_err(|error| storage("skill-package-archive", error))?
        .len()
        > SKILL_PACKAGE_MAX_COMPRESSED_BYTES
    {
        return Err(invalid(
            "skill-package-total-size-limit",
            "compressed archive over the bound",
        ));
    }
    let members = || -> Result<Vec<(String, u64, bool, bool)>> {
        let mut zip = zip::ZipArchive::new(
            std::fs::File::open(archive)
                .map_err(|error| storage("skill-package-archive", error))?,
        )
        .map_err(|error| storage("skill-package-archive", error))?;
        let mut members = Vec::new();
        for index in 0..zip.len() {
            let member = zip
                .by_index(index)
                .map_err(|error| storage("skill-package-archive", error))?;
            let name = member
                .name()
                .map_err(|error| storage("skill-package-archive", error))?
                .into_owned();
            let (name, directory) = match name.strip_suffix('/') {
                Some(stripped) => (stripped.to_string(), true),
                None => (name, false),
            };
            if member.is_symlink() {
                return Err(invalid("skill-package-link", name));
            }
            members.push((
                name,
                member.size(),
                directory,
                member.unix_mode().is_some_and(|mode| mode & 0o111 != 0),
            ));
        }
        Ok(members)
    };
    let members = members()?;
    let mut check = MemberCheck::new();
    for (name, size, directory, _) in &members {
        if *directory {
            if !name.is_empty() {
                check.folder(name)?;
            }
        } else {
            check.file(name, *size)?;
        }
    }
    check.finish(require_skill_markdown)?;
    let mut zip = zip::ZipArchive::new(
        std::fs::File::open(archive).map_err(|error| storage("skill-package-archive", error))?,
    )
    .map_err(|error| storage("skill-package-archive", error))?;
    // Members were listed in archive order, so each index is its own.
    for (index, (name, _, directory, executable)) in members.iter().enumerate() {
        if *directory {
            if !name.is_empty() {
                std::fs::create_dir_all(root.join(name))
                    .map_err(|error| storage("skill-package-extract", error))?;
            }
            continue;
        }
        let mut member = zip
            .by_index(index)
            .map_err(|error| storage("skill-package-archive", error))?;
        let mut bytes = Vec::with_capacity(member.size().min(1 << 20) as usize);
        member
            .by_ref()
            .take(SKILL_PACKAGE_MAX_SINGLE_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| storage("skill-package-archive", error))?;
        if bytes.len() as u64 > SKILL_PACKAGE_MAX_SINGLE_FILE_BYTES {
            return Err(invalid("skill-package-total-size-limit", name));
        }
        write_member(root, name, &bytes, *executable)?;
    }
    Ok(())
}

/// Extract an archive into its own empty folder under `ledger_dir`, after
/// every member passed the package checks; a failing archive leaves nothing.
#[allow(clippy::fn_params_excessive_bools)]
fn extract_archive(
    archive: &Path,
    ledger_dir: &Path,
    require_skill_markdown: bool,
) -> Result<Extracted> {
    let root = ledger_dir
        .join(EXTRACT_DIR)
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&root).map_err(|error| storage("skill-package-extract", error))?;
    let scratch = root.parent().unwrap().to_path_buf();
    let outcome = if is_zip(archive) {
        extract_zip(archive, &root, require_skill_markdown)
    } else if is_tar(archive) {
        extract_tar(archive, &root, require_skill_markdown)
    } else {
        Err(invalid(
            "skill-package-archive-unsupported",
            archive.display(),
        ))
    };
    match outcome {
        Ok(()) => Ok(Extracted {
            dir: root.clone(),
            cleanup: vec![root],
            scratch,
        }),
        Err(error) => {
            let _ = remove_tree(&root);
            let _ = std::fs::remove_dir(&scratch);
            Err(error)
        }
    }
}

/// The single top-level folder of an extracted tree, when it has exactly one.
fn single_top_level_folder(extracted: &Extracted) -> Option<PathBuf> {
    let mut top: Vec<PathBuf> = std::fs::read_dir(&extracted.dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            !is_skill_staging_entry_name(
                &path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )
        })
        .collect();
    top.sort();
    match top.as_slice() {
        [only] if only.is_dir() => Some(only.clone()),
        _ => None,
    }
}

/// The folder of an extracted tree that is the skill: `sub` when named —
/// relative to the repository root, so below the folder a repository archive
/// wraps everything in — else the root when it holds a `SKILL.md`, else that
/// single top-level folder.
fn select_skill_folder(extracted: &Extracted, sub: Option<&str>) -> Result<PathBuf> {
    let top = single_top_level_folder(extracted);
    if let Some(sub) = sub {
        let sub = portable_relative_path(sub.trim_matches('/'));
        validate_skill_package_path(&sub)
            .map_err(|InvalidSkillPackagePath| invalid("skill-package-path-invalid", &sub))?;
        let candidate = match &top {
            Some(top) if !extracted.dir.join(&sub).is_dir() => top.join(&sub),
            _ => extracted.dir.join(&sub),
        };
        if !candidate.is_dir() {
            return Err(invalid(
                "skill-package-skill-markdown-required",
                candidate.display(),
            ));
        }
        return Ok(candidate);
    }
    if extracted.dir.join("SKILL.md").is_file() {
        return Ok(extracted.dir.clone());
    }
    match top {
        Some(top) if top.join("SKILL.md").is_file() => Ok(top),
        _ => Err(invalid(
            "skill-package-skill-markdown-required",
            extracted.dir.display(),
        )),
    }
}

/// Parse a GitHub source into a repository and its archive URL.
fn github_archive_url(
    repo: &str,
    path: Option<&str>,
    reference: Option<&str>,
) -> Result<(String, Option<String>, String)> {
    let mut repo = repo.trim().to_string();
    let mut inline_path: Option<String> = None;
    let mut inline_reference: Option<String> = None;
    if let Ok(url) = url::Url::parse(&repo)
        && matches!(url.host_str(), Some("github.com") | Some("www.github.com"))
    {
        let segments: Vec<&str> = url
            .path_segments()
            .map(|segments| segments.filter(|segment| !segment.is_empty()).collect())
            .unwrap_or_default();
        if segments.len() >= 2 {
            let mut name = segments[1].to_string();
            if name.ends_with(".git") {
                name.truncate(name.len() - 4);
            }
            repo = format!("{}/{}", segments[0], name);
            match segments.get(2).copied() {
                // `…/tree/<reference>/<path>`: a folder of the repository at a ref.
                Some("tree") if segments.len() >= 4 => {
                    inline_reference = Some(segments[3].to_string());
                    if segments.len() > 4 {
                        inline_path = Some(segments[4..].join("/"));
                    }
                }
                _ => {}
            }
        } else {
            return Err(invalid("skill-download-repository-invalid", repo));
        }
    } else {
        let mut parts = repo.split('/');
        let owner = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let mut name = name.to_string();
        if name.ends_with(".git") {
            name.truncate(name.len() - 4);
        }
        if owner.is_empty() || name.is_empty() || parts.next().is_some() || repo.contains("://") {
            return Err(invalid("skill-download-repository-invalid", repo));
        }
        repo = format!("{owner}/{name}");
    }
    let reference = reference
        .map(ToOwned::to_owned)
        .or(inline_reference)
        .unwrap_or_else(|| "HEAD".to_string());
    let path = path.map(ToOwned::to_owned).or(inline_path);
    let url = format!("https://github.com/{repo}/archive/{reference}.tar.gz");
    Ok((url, path, reference))
}

/// Download a GitHub repository archive, within the compressed-size bound.
async fn download_github_archive(url: &str) -> Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| storage("skill-download-failed", error))?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| storage("skill-download-failed", error))?;
    if !response.status().is_success() {
        return Err(storage(
            "skill-download-failed",
            format!("{} answered {}", url, response.status()),
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| storage("skill-download-failed", error))?
    {
        if bytes.len() as u64 + chunk.len() as u64 > SKILL_PACKAGE_MAX_COMPRESSED_BYTES {
            return Err(invalid(
                "skill-package-total-size-limit",
                "download over the bound",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err(storage("skill-download-failed", "empty archive"));
    }
    Ok(bytes)
}

/// Install a skill (Orca `skills.install.v1`): validate it, publish it into
/// the scope's canonical `.agents/skills` root, place it for every provider
/// that keeps a private root, and record all of it in the ledger.
///
/// The install is transactional. Everything is staged beside its destination
/// and published by rename; a failure before the ledger is written rolls the
/// filesystem back and answers `Err`; a provider placement that fails is
/// rolled back on its own and named in `rolled_back`, the rest staying. A
/// skill the user owns or has changed at the destination is refused with
/// [`AcpError::Conflict`] unless the policy allows discarding it
/// ([`install_skill_resolving`]); the default replaces only an unmodified
/// managed install.
pub async fn install_skill(req: &InstallSkillRequest) -> Result<SkillInstallOutcome> {
    install_skill_resolving(req, ConflictResolution::default()).await
}

/// [`install_skill`] under an explicit [`ConflictResolution`].
pub async fn install_skill_resolving(
    req: &InstallSkillRequest,
    resolution: ConflictResolution,
) -> Result<SkillInstallOutcome> {
    let guard = lock_ledger(&req.ledger_dir).await?;
    let req = req.clone();
    // The network half stays on the async runtime; the filesystem work blocks.
    let extracted: Option<(Extracted, Option<String>)> = match &req.source {
        SkillInstallSource::GitHub {
            repo,
            path,
            reference,
        } => {
            let (url, inline_path, _reference) =
                github_archive_url(repo, path.as_deref(), reference.as_deref())?;
            let bytes = download_github_archive(&url).await?;
            let ledger_dir = req.ledger_dir.clone();
            // With a folder of the repository to pick, the skill need not be the whole archive.
            let require_skill_markdown = inline_path.is_none();
            let archive = ledger_dir
                .join(EXTRACT_DIR)
                .join(format!("{}.tar.gz", uuid::Uuid::new_v4()));
            let extracted = tokio::task::spawn_blocking(move || -> Result<Extracted> {
                std::fs::create_dir_all(archive.parent().unwrap())
                    .map_err(|error| storage("skill-package-extract", error))?;
                std::fs::write(&archive, &bytes)
                    .map_err(|error| storage("skill-package-extract", error))?;
                let extracted = extract_archive(&archive, &ledger_dir, require_skill_markdown)?;
                let _ = std::fs::remove_file(&archive);
                Ok(extracted)
            })
            .await
            .map_err(|error| storage("skill-install-failed", error))??;
            Some((
                extracted,
                inline_path.filter(|path: &String| !path.is_empty()),
            ))
        }
        SkillInstallSource::Archive { path } => {
            let (archive, ledger_dir) = (path.clone(), req.ledger_dir.clone());
            let extracted =
                tokio::task::spawn_blocking(move || extract_archive(&archive, &ledger_dir, true))
                    .await
                    .map_err(|error| storage("skill-install-failed", error))??;
            Some((extracted, None))
        }
        SkillInstallSource::LocalDir { .. } | SkillInstallSource::System { .. } => None,
    };
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        install_sync(&req, resolution, extracted)
    })
    .await
    .map_err(|error| storage("skill-install-failed", error))?
}

/// Undo what journal `steps` did, last one first; answers what was removed.
/// A tree is removed only while it is provably the one the step made: a
/// link still pointing at the canonical skill, a copy with its recorded
/// digest, or a staging tree or backup by its staging name.
fn undo_steps(steps: &[JournalStep], canonical_path: &Path) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for step in steps.iter().rev() {
        match step {
            JournalStep::Placed { path, mode, digest } => match mode {
                PlacementMode::Symlink => {
                    if links_to(path, canonical_path) && std::fs::remove_file(path).is_ok() {
                        removed.push(path.clone());
                    }
                }
                PlacementMode::Canonical | PlacementMode::Copy => {
                    if tree_is(path, digest.as_deref()) && remove_tree(path).is_ok() {
                        removed.push(path.clone());
                    }
                }
            },
            // Nothing can bring a removed link back.
            JournalStep::RemovedLink { .. } => {}
            JournalStep::Displaced { from, backup } => {
                if matches!(inspect_path(from), PathState::Missing) {
                    if std::fs::rename(backup, from).is_ok() {
                        removed.push(backup.clone());
                    }
                } else if is_ours_to_remove(backup) && remove_tree(backup).is_ok() {
                    removed.push(backup.clone());
                }
            }
            JournalStep::Staged { path } => {
                if is_ours_to_remove(path) && remove_tree(path).is_ok() {
                    removed.push(path.clone());
                }
            }
        }
    }
    removed
}

/// What a committed journal leaves to clean: its staging trees and the
/// backups it displaced managed trees to.
fn finalize_steps(journal: &Journal) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for step in &journal.steps {
        let leftover = match step {
            JournalStep::Staged { path } | JournalStep::RemovedLink { path } => Some(path),
            JournalStep::Displaced { backup, .. } => Some(backup),
            JournalStep::Placed { .. } => None,
        };
        if let Some(leftover) = leftover
            && is_ours_to_remove(leftover)
            && remove_tree(leftover).is_ok()
        {
            removed.push(leftover.clone());
        }
    }
    removed
}

/// Whether the real folder at `path` still hashes to `digest`.
fn tree_is(path: &Path, digest: Option<&str>) -> bool {
    digest.is_some_and(|digest| {
        matches!(digest_tree(path, false, &SKILL_TREE_LIMITS), Ok(tree) if tree.digest == digest)
    })
}

/// A path this module may remove on its own word: one it staged, or a
/// backup it displaced a managed tree to, by their staging names.
fn is_ours_to_remove(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| is_skill_staging_entry_name(&name.to_string_lossy()))
}

fn journal_file(ledger_dir: &Path, id: &str) -> PathBuf {
    ledger_dir.join(JOURNAL_DIR).join(format!("{id}.json"))
}

fn write_journal(ledger_dir: &Path, journal: &Journal) -> Result<()> {
    let mut payload = serde_json::to_string_pretty(journal)
        .map_err(|error| storage("skill-install-journal", error))?;
    payload.push('\n');
    write_file_atomic(&journal_file(ledger_dir, &journal.id), payload.as_bytes())
        .map_err(|error| storage("skill-install-journal", error))
}

/// Record one journal step on disk before the next thing moves.
fn step(ledger_dir: &Path, journal: &mut Journal, step: JournalStep) -> Result<()> {
    journal.steps.push(step);
    write_journal(ledger_dir, journal)
}

/// Make one provider's placement, or answer why it could not; whatever it
/// had done by then is put back and the journal forgets it, so a failed
/// placement leaves nothing of its own behind.
#[allow(clippy::too_many_arguments)]
fn place_private(
    req: &InstallSkillRequest,
    dest: &SkillProviderDestination,
    name: &str,
    canonical_path: &Path,
    source: &Path,
    previous: Option<&RecordedPlacement>,
    journal: &mut Journal,
) -> std::result::Result<RecordedPlacement, String> {
    let mark = journal.steps.len();
    let outcome = place_private_inner(req, dest, name, canonical_path, source, previous, journal);
    if let Err(reason) = &outcome {
        let undone = undo_steps(&journal.steps[mark..], canonical_path);
        journal.steps.truncate(mark);
        let _ = write_journal(&req.ledger_dir, journal);
        tracing::warn!(
            target: "acp::skills",
            "skill placement for {} not made ({reason}); rolled back {} step(s)",
            dest.provider,
            undone.len()
        );
    }
    outcome
}

fn place_private_inner(
    req: &InstallSkillRequest,
    dest: &SkillProviderDestination,
    name: &str,
    canonical_path: &Path,
    source: &Path,
    previous: Option<&RecordedPlacement>,
    journal: &mut Journal,
) -> std::result::Result<RecordedPlacement, String> {
    let root = &dest.root_path;
    let path = root.join(name);
    let copies = req.copies;
    // What is there now decides whether the placement may be made at all.
    match inspect_path(&path) {
        PathState::Missing => {}
        PathState::Present(meta) if meta.file_type().is_symlink() => {
            if !copies && links_to(&path, canonical_path) {
                return Ok(RecordedPlacement {
                    provider: dest.provider.to_string(),
                    root_path: root.clone(),
                    skill_path: path,
                    mode: PlacementMode::Symlink,
                    digest: None,
                });
            }
            // Only a link the ledger recorded as this provider's is replaced; any
            // other is someone's.
            if matches!(req.source, SkillInstallSource::System { .. })
                || !previous.is_some_and(|previous| previous.mode == PlacementMode::Symlink)
            {
                return Err("skill-placement-conflict-external-link".to_string());
            }
            std::fs::remove_file(&path).map_err(|error| error.to_string())?;
            journal
                .steps
                .push(JournalStep::RemovedLink { path: path.clone() });
            write_journal(&req.ledger_dir, journal).map_err(|error| error.to_string())?;
        }
        PathState::Present(meta) if meta.is_dir() => {
            // A copy is replaced only while it is still as published.
            let ours = copies
                && previous.is_some_and(|previous| {
                    previous.mode == PlacementMode::Copy
                        && tree_is(&path, previous.digest.as_deref())
                });
            if !ours {
                return Err("skill-placement-conflict-unowned".to_string());
            }
            let backup = root.join(backup_name(name));
            std::fs::rename(&path, &backup).map_err(|error| error.to_string())?;
            step(
                &req.ledger_dir,
                journal,
                JournalStep::Displaced {
                    from: path.clone(),
                    backup,
                },
            )
            .map_err(|error| error.to_string())?;
        }
        PathState::Present(_) => return Err("skill-placement-conflict-unowned".to_string()),
        PathState::Unreadable => return Err("skill-placement-conflict-unreadable".to_string()),
    }
    std::fs::create_dir_all(root).map_err(|error| error.to_string())?;
    if copies {
        let staged = root.join(stage_name(name));
        let copied = copy_tree(source, &staged, &SKILL_TREE_LIMITS)
            .map_err(|failure| format!("skill-package-total-size-limit: {failure:?}"))?;
        step(
            &req.ledger_dir,
            journal,
            JournalStep::Staged {
                path: staged.clone(),
            },
        )
        .map_err(|error| error.to_string())?;
        std::fs::rename(&staged, &path).map_err(|error| error.to_string())?;
        journal.steps.pop();
        step(
            &req.ledger_dir,
            journal,
            JournalStep::Placed {
                path: path.clone(),
                mode: PlacementMode::Copy,
                digest: Some(copied.digest.clone()),
            },
        )
        .map_err(|error| error.to_string())?;
        Ok(RecordedPlacement {
            provider: dest.provider.to_string(),
            root_path: root.clone(),
            skill_path: path,
            mode: PlacementMode::Copy,
            digest: Some(copied.digest),
        })
    } else {
        step(
            &req.ledger_dir,
            journal,
            JournalStep::Placed {
                path: path.clone(),
                mode: PlacementMode::Symlink,
                digest: None,
            },
        )
        .map_err(|error| error.to_string())?;
        make_symlink(canonical_path, &path, true).map_err(|error| error.to_string())?;
        Ok(RecordedPlacement {
            provider: dest.provider.to_string(),
            root_path: root.clone(),
            skill_path: path,
            mode: PlacementMode::Symlink,
            digest: None,
        })
    }
}

/// What the filesystem half of an install produced.
struct Placed {
    recorded: Vec<RecordedPlacement>,
    skipped: Vec<SkillPlacementSkip>,
    rolled_back: Vec<String>,
    /// Trees displaced by this install, to remove once the ledger is written.
    backups: Vec<PathBuf>,
}

/// Stage the skill beside the canonical root, publish it by rename, and
/// place it for each provider with a private root.
#[allow(clippy::too_many_arguments)]
fn install_transaction(
    req: &InstallSkillRequest,
    state: InstallState,
    name: &str,
    source_dir: &Path,
    digest: &str,
    destinations: &[SkillProviderDestination],
    canonical_root: &Path,
    canonical_path: &Path,
    previous: Option<&ManagedSkillInstall>,
    journal: &mut Journal,
) -> Result<Placed> {
    let mut placed = Placed {
        recorded: Vec::new(),
        skipped: Vec::new(),
        rolled_back: Vec::new(),
        backups: Vec::new(),
    };
    std::fs::create_dir_all(canonical_root)
        .map_err(|error| storage("skill-install-stage", error))?;
    if state != InstallState::Unchanged {
        match inspect_path(canonical_path) {
            PathState::Missing => {}
            PathState::Present(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                let backup = canonical_root.join(backup_name(name));
                step(
                    &req.ledger_dir,
                    journal,
                    JournalStep::Displaced {
                        from: canonical_path.to_path_buf(),
                        backup: backup.clone(),
                    },
                )?;
                std::fs::rename(canonical_path, &backup)
                    .map_err(|error| storage("skill-install-stage", error))?;
                placed.backups.push(backup);
            }
            // A link or file at the canonical path was refused unless discarding was allowed.
            PathState::Present(_) => {
                remove_tree(canonical_path)
                    .map_err(|error| storage("skill-install-stage", error))?;
                step(
                    &req.ledger_dir,
                    journal,
                    JournalStep::RemovedLink {
                        path: canonical_path.to_path_buf(),
                    },
                )?;
            }
            PathState::Unreadable => {
                return Err(AcpError::Conflict(
                    "skill-install-conflict-unreadable".to_string(),
                ));
            }
        }
        let staged = canonical_root.join(stage_name(name));
        copy_tree(source_dir, &staged, &SKILL_TREE_LIMITS).map_err(|failure| match failure {
            TreeWalkFailure::Limit => invalid("skill-package-total-size-limit", name),
            other => storage("skill-install-stage", other),
        })?;
        step(
            &req.ledger_dir,
            journal,
            JournalStep::Staged {
                path: staged.clone(),
            },
        )?;
        step(
            &req.ledger_dir,
            journal,
            JournalStep::Placed {
                path: canonical_path.to_path_buf(),
                mode: PlacementMode::Canonical,
                digest: Some(digest.to_string()),
            },
        )?;
        std::fs::rename(&staged, canonical_path)
            .map_err(|error| storage("skill-install-stage", error))?;
    }
    for dest in destinations {
        if dest.reads_canonical_root {
            placed.recorded.push(RecordedPlacement {
                provider: dest.provider.to_string(),
                root_path: dest.root_path.clone(),
                skill_path: canonical_path.to_path_buf(),
                mode: PlacementMode::Canonical,
                digest: Some(digest.to_string()),
            });
            continue;
        }
        let previous_placement = previous.and_then(|record| {
            record
                .placements
                .iter()
                .find(|placement| {
                    placement.provider == dest.provider
                        && placement.skill_path == dest.root_path.join(name)
                })
                .cloned()
        });
        match place_private(
            req,
            dest,
            name,
            canonical_path,
            source_dir,
            previous_placement.as_ref(),
            journal,
        ) {
            Ok(recorded) => placed.recorded.push(recorded),
            Err(reason) => {
                if reason.starts_with("skill-placement-conflict") {
                    placed.skipped.push(SkillPlacementSkip {
                        provider: dest.provider.to_string(),
                        reason,
                    });
                } else {
                    placed.rolled_back.push(dest.provider.to_string());
                }
            }
        }
    }
    Ok(placed)
}

fn stage_system_markdown(ledger_dir: &Path, markdown: &str) -> Result<tempfile::TempDir> {
    let scratch = ledger_dir.join(EXTRACT_DIR);
    std::fs::create_dir_all(&scratch).map_err(|error| storage("skill-system-stage", error))?;
    let dir =
        tempfile::tempdir_in(scratch).map_err(|error| storage("skill-system-stage", error))?;
    std::fs::write(dir.path().join("SKILL.md"), markdown)
        .map_err(|error| storage("skill-system-stage", error))?;
    Ok(dir)
}

fn install_sync(
    req: &InstallSkillRequest,
    resolution: ConflictResolution,
    extracted: Option<(Extracted, Option<String>)>,
) -> Result<SkillInstallOutcome> {
    let scope_root = req.scope.root(&req.home);
    if !scope_root.is_absolute() {
        return Err(invalid(
            "skill-install-workspace-required",
            format!(
                "the destination folder {} must be absolute",
                scope_root.display()
            ),
        ));
    }
    let destinations = resolve_skill_provider_destinations(
        &scope_root,
        req.scope.is_global(),
        &req.providers,
        &resolve_environment_skill_provider_roots(&req.home, &req.env),
    )?;
    let embedded = match &req.source {
        SkillInstallSource::System { id, version } => {
            if req.scope.is_global() || resolution != ConflictResolution::ReplaceUnmodified {
                return Err(invalid(
                    "skill-system-scope",
                    "expected a workspace and safe replacement",
                ));
            }
            let markdown = super::system::package_markdown(id, version)
                .ok_or_else(|| invalid("skill-system-unknown", id))?;
            Some(stage_system_markdown(&req.ledger_dir, markdown)?)
        }
        _ => None,
    };
    let source_dir: PathBuf = match (&req.source, &extracted) {
        (SkillInstallSource::LocalDir { path }, _) => {
            check_folder_paths(path)?;
            path.clone()
        }
        (SkillInstallSource::System { .. }, _) => embedded.as_ref().unwrap().path().to_path_buf(),
        (_, Some((extracted, sub))) => select_skill_folder(extracted, sub.as_deref())?,
        _ => {
            return Err(invalid(
                "skill-install-ingress-invalid",
                "the archive was not extracted",
            ));
        }
    };
    let digest = match digest_tree(&source_dir, false, &SKILL_TREE_LIMITS) {
        Ok(digest) => digest,
        // A link inside the skill could lead anywhere, out of the skill included.
        Err(TreeWalkFailure::Invalid) => {
            return Err(invalid("skill-package-link", source_dir.display()));
        }
        Err(TreeWalkFailure::Limit) => {
            return Err(invalid(
                "skill-package-total-size-limit",
                source_dir.display(),
            ));
        }
        Err(TreeWalkFailure::Unreadable) => {
            return Err(storage(
                "skill-install-source-unreadable",
                source_dir.display(),
            ));
        }
    };
    let (name, description) = read_skill_identity(&source_dir)?;
    let canonical_root = canonical_skills_root(&scope_root);
    let canonical_path = canonical_root.join(&name);
    let identity = req.scope.identity(&req.home);
    let mut ledger = read_ledger(&req.ledger_dir)?;
    let existing = ledger
        .installs
        .iter()
        .position(|install| install.name == name && install.destination_identity == identity);
    let previous = existing.map(|index| ledger.installs[index].clone());
    let system = matches!(&req.source, SkillInstallSource::System { .. });
    if previous
        .as_ref()
        .is_some_and(|record| matches!(&record.source, SkillInstallSource::System { .. }) != system)
    {
        return Err(AcpError::Conflict(
            "skill-install-conflict-ownership".into(),
        ));
    }
    if let SkillInstallSource::System { id, .. } = &req.source
        && *id != name
    {
        return Err(invalid("skill-system-name-mismatch", name));
    }
    let state = classify_install(&canonical_path, previous.as_ref(), &digest.digest);
    match (state, resolution) {
        (InstallState::Missing, _) => {}
        (InstallState::Unchanged, _) => {}
        (InstallState::CleanUpdate, ConflictResolution::Cancel) => {
            return Err(AcpError::Conflict(
                "skill-install-conflict-clean-update".to_string(),
            ));
        }
        (InstallState::CleanUpdate, _) => {}
        (conflict, ConflictResolution::ReplaceAndDiscardLocal) => {
            tracing::info!(
                target: "acp::skills",
                "discarding the {conflict:?} skill at {} as asked",
                canonical_path.display()
            );
        }
        (conflict, _) => {
            return Err(AcpError::Conflict(format!(
                "skill-install-conflict-{}",
                conflict.conflict().unwrap_or_default()
            )));
        }
    }
    let operation_id = uuid::Uuid::new_v4().to_string();
    let mut journal = Journal {
        id: operation_id.clone(),
        name: name.clone(),
        destination_identity: identity.clone(),
        canonical_path: canonical_path.clone(),
        started_at: chrono::Utc::now().timestamp_millis(),
        steps: Vec::new(),
    };
    std::fs::create_dir_all(req.ledger_dir.join(JOURNAL_DIR))
        .map_err(|error| storage("skill-install-journal", error))?;
    write_journal(&req.ledger_dir, &journal)?;
    let placed = match install_transaction(
        req,
        state,
        &name,
        &source_dir,
        &digest.digest,
        &destinations,
        &canonical_root,
        &canonical_path,
        previous.as_ref(),
        &mut journal,
    ) {
        Ok(placed) => placed,
        Err(error) => {
            // Nothing is left half-installed: every step the journal has goes back.
            undo_steps(&journal.steps, &canonical_path);
            let _ = std::fs::remove_file(journal_file(&req.ledger_dir, &journal.id));
            return Err(error);
        }
    };
    let status = if placed.skipped.is_empty() && placed.rolled_back.is_empty() {
        match state {
            InstallState::Missing => SkillInstallStatus::Installed,
            InstallState::Unchanged => SkillInstallStatus::Unchanged,
            _ => SkillInstallStatus::Updated,
        }
    } else {
        SkillInstallStatus::Partial
    };
    let record = ManagedSkillInstall {
        name: name.clone(),
        scope: req.scope.clone(),
        destination_identity: identity,
        canonical_path: canonical_path.clone(),
        placements: placed.recorded.clone(),
        digest: digest.digest.clone(),
        description: description.clone(),
        source: req.source.clone(),
        installed_at: now_rfc3339(),
        operation_id,
    };
    // The ledger is the commit point: a journal whose id it records is completed, not undone.
    match existing {
        Some(index) => ledger.installs[index] = record,
        None => ledger.installs.push(record),
    }
    write_ledger(&req.ledger_dir, &ledger)?;
    let _ = std::fs::remove_file(journal_file(&req.ledger_dir, &journal.id));
    let _ = std::fs::remove_dir(req.ledger_dir.join(JOURNAL_DIR));
    for backup in &placed.backups {
        if is_ours_to_remove(backup)
            && let Err(error) = remove_tree(backup)
        {
            tracing::warn!(
                target: "acp::skills",
                "displaced skill could not be removed; preserving it: {error}"
            );
        }
    }
    Ok(SkillInstallOutcome {
        name,
        canonical_path,
        placements: placed
            .recorded
            .into_iter()
            .map(|recorded| SkillPlacement {
                provider: recorded.provider,
                root_path: recorded.root_path,
                skill_path: recorded.skill_path,
                mode: recorded.mode,
            })
            .collect(),
        rolled_back: placed.rolled_back,
        status,
        skipped: placed.skipped,
    })
}

/// Remove an installed skill (Orca `skills.remove.v1`): only what the ledger
/// recorded is removed, and only while it is still as it was placed — a link
/// still pointing at the canonical skill, a copy with its recorded digest.
/// A placement the user replaced or changed is left alone; a changed copy or
/// canonical skill is refused with [`AcpError::Conflict`] unless the policy
/// allows discarding it ([`uninstall_skill_resolving`]). A skill the ledger
/// never installed is [`AcpError::NotFound`], so a user's own same-named
/// skill is never touched. Answers the paths removed, placements first.
pub async fn uninstall_skill(
    name: &str,
    scope: &SkillScope,
    ledger_dir: &Path,
) -> Result<Vec<PathBuf>> {
    uninstall_skill_resolving(name, scope, ledger_dir, ConflictResolution::default()).await
}

/// [`uninstall_skill`] under an explicit [`ConflictResolution`]; `Cancel`
/// and `ReplaceUnmodified` both refuse a changed skill.
pub async fn uninstall_skill_resolving(
    name: &str,
    scope: &SkillScope,
    ledger_dir: &Path,
    resolution: ConflictResolution,
) -> Result<Vec<PathBuf>> {
    let guard = lock_ledger(ledger_dir).await?;
    let (name, scope, ledger_dir) = (name.to_string(), scope.clone(), ledger_dir.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        uninstall_sync(&name, &scope, &ledger_dir, resolution)
    })
    .await
    .map_err(|error| storage("skill-remove-failed", error))?
}

fn uninstall_sync(
    name: &str,
    scope: &SkillScope,
    ledger_dir: &Path,
    resolution: ConflictResolution,
) -> Result<Vec<PathBuf>> {
    let mut ledger = read_ledger(ledger_dir)?;
    let index = ledger
        .installs
        .iter()
        .position(|install| install.name == name && install.scope == *scope)
        .ok_or_else(|| AcpError::NotFound(format!("skill-remove-not-installed: {name}")))?;
    let record = ledger.installs[index].clone();
    if matches!(record.source, SkillInstallSource::System { .. }) {
        return Err(AcpError::Conflict(
            "Disable the system skill in its workspace to remove it.".into(),
        ));
    }
    let discard = resolution == ConflictResolution::ReplaceAndDiscardLocal;
    let mut removed = Vec::new();
    // Everything is checked before anything is removed, so a refused removal removes nothing:
    // the placements the ledger recorded, then the canonical skill itself, whatever providers
    // were asked for.
    let mut candidates: Vec<(PathBuf, PlacementMode, String)> = Vec::new();
    let mut seen: Vec<(PathBuf, PlacementMode)> = Vec::new();
    for placement in record.placements.iter().rev() {
        if placement.mode == PlacementMode::Canonical
            || seen.contains(&(placement.skill_path.clone(), placement.mode))
        {
            continue;
        }
        seen.push((placement.skill_path.clone(), placement.mode));
        candidates.push((
            placement.skill_path.clone(),
            placement.mode,
            placement.digest.clone().unwrap_or_default(),
        ));
    }
    candidates.push((
        record.canonical_path.clone(),
        PlacementMode::Canonical,
        record.digest.clone(),
    ));
    let mut removals: Vec<(PathBuf, PlacementMode, String)> = Vec::new();
    for (path, mode, recorded_digest) in candidates {
        match mode {
            PlacementMode::Symlink => match inspect_path(&path) {
                PathState::Missing => {}
                // Only a link still pointing at the canonical skill is ours.
                PathState::Present(meta) if meta.file_type().is_symlink() => {
                    if links_to(&path, &record.canonical_path) {
                        removals.push((path, PlacementMode::Symlink, String::new()));
                    }
                }
                PathState::Present(_) | PathState::Unreadable => {}
            },
            PlacementMode::Canonical | PlacementMode::Copy => {
                let digest = if recorded_digest.is_empty() {
                    record.digest.clone()
                } else {
                    recorded_digest
                };
                match inspect_path(&path) {
                    PathState::Missing => {}
                    PathState::Present(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                        if !tree_is(&path, Some(&digest)) && !discard {
                            return Err(AcpError::Conflict(format!(
                                "skill-remove-conflict-modified: {}",
                                path.display()
                            )));
                        }
                        removals.push((path, mode, digest));
                    }
                    PathState::Present(_) => {
                        return Err(AcpError::Conflict(format!(
                            "skill-remove-conflict-unowned: {}",
                            path.display()
                        )));
                    }
                    PathState::Unreadable => {
                        return Err(AcpError::Conflict(format!(
                            "skill-remove-conflict-unreadable: {}",
                            path.display()
                        )));
                    }
                }
            }
        }
    }
    for (path, mode, digest) in removals {
        // Re-checked right before the removal, as the plan was made a moment ago.
        let still_ours = match mode {
            PlacementMode::Symlink => links_to(&path, &record.canonical_path),
            PlacementMode::Canonical | PlacementMode::Copy => {
                discard || tree_is(&path, Some(&digest))
            }
        };
        if !still_ours {
            continue;
        }
        remove_tree(&path).map_err(|error| storage("skill-remove-failed", error))?;
        removed.push(path);
    }
    ledger.installs.remove(index);
    write_ledger(ledger_dir, &ledger)?;
    Ok(removed)
}

/// Sweep every root the ledger or a journal names for staging trees and
/// backups of a skill, which only this module makes.
fn sweep_staging(
    roots: impl IntoIterator<Item = PathBuf>,
    names: &std::collections::BTreeSet<String>,
) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for root in roots {
        let entries = match std::fs::read_dir(&root) {
            Ok(read) => read.filter_map(|entry| entry.ok()).collect::<Vec<_>>(),
            Err(_) => continue,
        };
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_skill_staging_entry_name(&name)
                || entry.file_type().is_ok_and(|kind| kind.is_symlink())
            {
                continue;
            }
            // `.<skill>.autonomics-…`: a staging tree or backup of a skill this ledger knows.
            let skill = names
                .iter()
                .any(|skill| name.starts_with(&format!(".{skill}.")))
                || names.is_empty();
            if skill && remove_tree(&entry.path()).is_ok() {
                removed.push(entry.path());
            }
        }
    }
    removed
}

/// Recover from an interrupted install or removal before any new one starts
/// (call it at startup): every journal still on disk is undone — its staged
/// trees removed, displaced trees put back, placements it made removed —
/// unless the ledger already records its install, in which case it is
/// completed instead; then the staging trees and backups left in the roots
/// the ledger names are swept away, and so is the extraction scratch.
/// Answers the paths removed.
pub fn recover_stale_staging(ledger_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    let journal_dir = ledger_dir.join(JOURNAL_DIR);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&journal_dir)
        .map(|read| {
            read.filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "json")
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let ledger = read_ledger(ledger_dir)?;
    let mut roots = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for file in &files {
        let journal: Journal = match std::fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        {
            Some(journal) => journal,
            None => {
                // Unreadable: nothing in it can be trusted to undo, so only the file goes.
                std::fs::remove_file(file)
                    .map_err(|error| storage("skill-install-recovery", error))?;
                continue;
            }
        };
        let committed = ledger
            .installs
            .iter()
            .any(|install| install.operation_id == journal.id)
            || ledger
                .system_skills
                .values()
                .flat_map(|skills| skills.values())
                .any(|state| state.revision.as_deref() == Some(journal.id.as_str()));
        if committed {
            removed.extend(finalize_steps(&journal));
        } else {
            removed.extend(undo_steps(&journal.steps, &journal.canonical_path));
        }
        names.insert(journal.name.clone());
        if let Some(root) = journal.canonical_path.parent() {
            roots.insert(root.to_path_buf());
        }
        std::fs::remove_file(file).map_err(|error| storage("skill-install-recovery", error))?;
    }
    for install in &ledger.installs {
        names.insert(install.name.clone());
        if let Some(root) = install.canonical_path.parent() {
            roots.insert(root.to_path_buf());
        }
        for placement in &install.placements {
            if !matches!(placement.mode, PlacementMode::Canonical) {
                roots.insert(placement.root_path.clone());
            }
        }
    }
    removed.extend(sweep_staging(roots, &names));
    // No install is in flight: the extraction scratch of any interrupted one is stale.
    let scratch = ledger_dir.join(EXTRACT_DIR);
    if scratch.is_dir()
        && let Ok(read) = std::fs::read_dir(&scratch)
    {
        for entry in read.filter_map(|entry| entry.ok()) {
            if remove_tree(&entry.path()).is_ok() {
                removed.push(entry.path());
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn skill_doc(name: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: Skill {name}\n---\n{body}\n")
    }

    /// A skill folder with a nested asset.
    fn make_skill(folder: &Path, name: &str, body: &str) -> PathBuf {
        write(&folder.join("SKILL.md"), &skill_doc(name, body));
        write(&folder.join("references").join("guide.md"), "Guide\n");
        folder.to_path_buf()
    }

    struct Fixture {
        base: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                base: tempfile::tempdir().unwrap(),
            }
        }

        fn home(&self) -> PathBuf {
            self.base.path().join("home")
        }

        fn ledger(&self) -> PathBuf {
            self.base.path().join("ledger")
        }

        fn request(&self, source: SkillInstallSource, providers: &[&str]) -> InstallSkillRequest {
            std::fs::create_dir_all(self.home()).unwrap();
            InstallSkillRequest {
                source,
                scope: SkillScope::Global,
                providers: providers.iter().map(|id| (*id).to_string()).collect(),
                home: self.home(),
                env: BTreeMap::new(),
                ledger_dir: self.ledger(),
                copies: false,
            }
        }
    }

    #[tokio::test]
    async fn installs_embedded_evidence_and_preserves_local_edits() {
        let fixture = Fixture::new();
        let skill = &crate::skills::system::SYSTEM_SKILLS[0];
        let mut request = fixture.request(
            SkillInstallSource::System {
                id: skill.id.into(),
                version: skill.version.into(),
            },
            &["codex", "claude-code"],
        );
        request.scope = SkillScope::Workspace {
            cwd: fixture.home(),
        };
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.status, SkillInstallStatus::Installed);
        assert_eq!(outcome.placements.len(), 2);
        let markdown = outcome.canonical_path.join("SKILL.md");
        assert_eq!(std::fs::read_to_string(&markdown).unwrap(), skill.markdown);
        assert_eq!(
            install_skill(&request).await.unwrap().status,
            SkillInstallStatus::Unchanged
        );

        std::fs::write(&markdown, "local edits").unwrap();
        assert!(matches!(
            install_skill(&request).await,
            Err(AcpError::Conflict(_))
        ));
        assert_eq!(std::fs::read_to_string(markdown).unwrap(), "local edits");
        assert_eq!(
            list_installed(&request.ledger_dir).unwrap()[0].source,
            request.source
        );
    }

    fn is_link(path: &Path) -> bool {
        std::fs::symlink_metadata(path)
            .unwrap()
            .file_type()
            .is_symlink()
    }

    fn tar_gz(path: &Path, members: &[(&str, &str)]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::default(),
        ));
        for (name, text) in members {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    /// A tar.gz whose member names are written raw, so a hostile archive can be built.
    fn raw_tar_gz(path: &Path, members: &[(&str, &str)]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::default(),
        ));
        for (name, text) in members {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            let bytes = name.as_bytes();
            header.as_gnu_mut().unwrap().name[..bytes.len()].copy_from_slice(bytes);
            header.set_cksum();
            tar.append(&header, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    fn tar_gz_with_symlink(path: &Path, link: &str, target: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::default(),
        ));
        let skill = skill_doc("packed", "");
        let mut header = tar::Header::new_gnu();
        header.set_size(skill.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "SKILL.md", skill.as_bytes())
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name(target).unwrap();
        header.set_cksum();
        tar.append(&header, &[][..]).unwrap();
        let _ = link;
        tar.into_inner().unwrap().finish().unwrap();
    }

    /// A zip; a member's mode of 0 leaves its permissions to the default.
    fn zip_file(path: &Path, members: &[(&str, &str, u32)], symlink: Option<(&str, &str)>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (name, text, mode) in members {
            let mut options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            if *mode != 0 {
                options = options.unix_permissions(*mode);
            }
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        if let Some((name, target)) = symlink {
            zip.add_symlink(name, target, zip::write::SimpleFileOptions::default())
                .unwrap();
        }
        zip.finish().unwrap();
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|read| {
                read.filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn a_repository_folder_is_found_below_the_archive_wrapper() {
        let base = tempfile::tempdir().unwrap();
        let tree = |folders: &[&str]| {
            let root = base.path().join(uuid::Uuid::new_v4().to_string());
            for folder in folders {
                write(&root.join(folder).join("SKILL.md"), &skill_doc("x", ""));
            }
            Extracted {
                dir: root,
                cleanup: Vec::new(),
                scratch: base.path().to_path_buf(),
            }
        };
        let wrapper = tree(&["repo-abc123/skills/deploy"]);
        write(
            &wrapper.dir.join("repo-abc123/SKILL.md"),
            &skill_doc("repo", ""),
        );
        assert_eq!(
            select_skill_folder(&wrapper, Some("skills/deploy")).unwrap(),
            wrapper.dir.join("repo-abc123/skills/deploy")
        );
        assert_eq!(
            select_skill_folder(&wrapper, Some("/skills/deploy/")).unwrap(),
            wrapper.dir.join("repo-abc123/skills/deploy")
        );
        assert_eq!(
            select_skill_folder(&wrapper, None).unwrap(),
            wrapper.dir.join("repo-abc123"),
            "the single top-level folder holds the skill"
        );
        let root = tree(&["skills/deploy"]);
        write(&root.dir.join("SKILL.md"), &skill_doc("root", ""));
        assert_eq!(
            select_skill_folder(&root, Some("skills/deploy")).unwrap(),
            root.dir.join("skills/deploy")
        );
        assert_eq!(select_skill_folder(&root, None).unwrap(), root.dir);
        let bare = tree(&["skills/deploy"]);
        assert_eq!(
            select_skill_folder(&bare, Some("skills/deploy")).unwrap(),
            bare.dir.join("skills/deploy")
        );
        for (extracted, sub) in [
            (&wrapper, Some("skills/missing")),
            (&wrapper, Some("../outside")),
            (&wrapper, Some("/absolute")),
            (&bare, None),
        ] {
            assert!(select_skill_folder(extracted, sub).is_err(), "{sub:?}");
        }
        let two = tree(&["a", "b"]);
        assert!(select_skill_folder(&two, None).is_err());
        assert!(select_skill_folder(&two, Some("a")).is_ok());
    }

    #[test]
    fn names_and_paths_follow_the_package_rules() {
        for name in ["a", "z9", "deploy-helper", "0-x", &"a".repeat(64)] {
            assert!(is_valid_skill_name(name), "{name}");
        }
        for name in [
            "",
            "A",
            "-a",
            "a_b",
            "a b",
            "a/b",
            "con",
            "nul.txt",
            "com1",
            "lpt9",
            &"a".repeat(65),
        ] {
            assert!(!is_valid_skill_name(name), "{name}");
        }
        for path in ["SKILL.md", "a/b/c.txt", "d_e-f.g", "ünïcode/文件.txt"] {
            assert_eq!(validate_skill_package_path(path), Ok(()), "{path}");
        }
        for path in [
            "/etc/passwd",
            "../x",
            "a/../b",
            "a/./b",
            "a//b",
            "a\\b",
            "a\0b",
            "a/",
            "a:x",
            "a*.txt",
            "a?.txt",
            "a\".txt",
            "a<.txt",
            "trail. ",
            "trail.",
            "CON",
            "aux.txt",
            "com1.txt",
            "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q/r.txt",
            &format!("a/{}", "x".repeat(256)),
            &format!("{}/b", "x".repeat(300)),
        ] {
            assert_eq!(
                validate_skill_package_path(path),
                Err(InvalidSkillPackagePath),
                "{path:?}"
            );
        }
        assert!(skill_path_inside(Path::new("/r"), Path::new("/r/a")));
        assert!(!skill_path_inside(Path::new("/r"), Path::new("/r")));
        assert!(!skill_path_inside(Path::new("/r"), Path::new("/r2")));
        assert_eq!(
            validate_skill_package_path("com0/lpt0"),
            Ok(()),
            "only 1-9 are reserved"
        );
        assert_eq!(
            reject_skill_package_path_collisions(&["a/b".into(), "A/c".into(), "d".into()]),
            Ok(())
        );
        assert_eq!(
            reject_skill_package_path_collisions(&["a/B".into(), "A/b".into()]),
            Err(SkillPackageCollision::CaseCollision)
        );
        assert_eq!(
            reject_skill_package_path_collisions(&["a/b".into(), "a".into()]),
            Err(SkillPackageCollision::PathCollision)
        );
        assert_eq!(
            SkillPackageCollision::CaseCollision.to_string(),
            "skill-package-case-collision"
        );
        assert_eq!(
            InvalidSkillPackagePath.to_string(),
            "skill-package-path-invalid"
        );
        let scope = SkillScope::Workspace {
            cwd: PathBuf::from("/w/repo"),
        };
        assert_eq!(scope.root(Path::new("/h")), PathBuf::from("/w/repo"));
        assert_eq!(
            SkillScope::Global.root(Path::new("/h")),
            PathBuf::from("/h")
        );
        assert_ne!(
            scope.identity(Path::new("/h")),
            SkillScope::Workspace {
                cwd: PathBuf::from("/w/other")
            }
            .identity(Path::new("/h"))
        );
        assert_eq!(
            scope.identity(Path::new("/h")),
            SkillScope::Workspace {
                cwd: PathBuf::from("/w/./repo")
            }
            .identity(Path::new("/h"))
        );
    }

    fn github(
        url: &str,
        path: Option<&str>,
        reference: Option<&str>,
    ) -> (String, Option<String>, String) {
        let (archive, inline, reference) = github_archive_url(url, path, reference).unwrap();
        (archive, inline, reference)
    }

    #[test]
    fn github_sources_resolve_to_an_archive_url() {
        assert_eq!(
            github("owner/repo", None, None),
            (
                "https://github.com/owner/repo/archive/HEAD.tar.gz".into(),
                None,
                "HEAD".into()
            )
        );
        assert_eq!(
            github("https://github.com/owner/repo.git", None, Some("v1.2.3")),
            (
                "https://github.com/owner/repo/archive/v1.2.3.tar.gz".into(),
                None,
                "v1.2.3".into()
            )
        );
        assert_eq!(
            github(
                "https://www.github.com/owner/repo/tree/main/skills/deploy",
                None,
                None
            ),
            (
                "https://github.com/owner/repo/archive/main.tar.gz".into(),
                Some("skills/deploy".into()),
                "main".into()
            )
        );
        assert_eq!(
            github("owner/repo", Some("skills/x"), Some("abc123")),
            (
                "https://github.com/owner/repo/archive/abc123.tar.gz".into(),
                Some("skills/x".into()),
                "abc123".into()
            )
        );
        for bad in [
            "",
            "owner",
            "owner/repo/extra",
            "https://gitlab.com/owner/repo",
            "https://github.com/only",
        ] {
            assert!(github_archive_url(bad, None, None).is_err(), "{bad}");
        }
        let error = github_archive_url("", None, None).unwrap_err();
        assert!(matches!(error, AcpError::InvalidConfig(_)));
    }

    #[tokio::test]
    async fn installs_from_a_folder_into_the_canonical_root_and_links_private_roots() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let source_dir = make_skill(
            &fixture.base.path().join("src").join("deploy-helper"),
            "deploy-helper",
            "Steps.",
        );
        let request = fixture.request(
            SkillInstallSource::LocalDir {
                path: source_dir.clone(),
            },
            &["gemini", "claude-code", "codex", "cursor"],
        );
        let outcome = install_skill(&request).await.unwrap();
        let canonical = home.join(".agents/skills/deploy-helper");
        assert_eq!(outcome.name, "deploy-helper");
        assert_eq!(outcome.canonical_path, canonical);
        assert_eq!(outcome.status, SkillInstallStatus::Installed);
        assert!(outcome.rolled_back.is_empty() && outcome.skipped.is_empty());
        assert_eq!(
            outcome
                .placements
                .iter()
                .map(|p| (p.provider.as_str(), p.mode))
                .collect::<Vec<_>>(),
            vec![
                ("codex", PlacementMode::Canonical),
                ("claude-code", PlacementMode::Symlink),
                ("cursor", PlacementMode::Symlink),
                ("gemini", PlacementMode::Canonical),
            ],
            "in the provider table's order, whatever order they were named in"
        );
        let claude = outcome
            .placements
            .iter()
            .find(|p| p.provider == "claude-code")
            .unwrap();
        assert_eq!(claude.root_path, home.join(".claude/skills"));
        assert_eq!(claude.skill_path, home.join(".claude/skills/deploy-helper"));
        assert_eq!(
            std::fs::read_to_string(canonical.join("references/guide.md")).unwrap(),
            "Guide\n"
        );
        assert!(is_link(&claude.skill_path));
        assert_eq!(
            std::fs::canonicalize(&claude.skill_path).unwrap(),
            std::fs::canonicalize(&canonical).unwrap()
        );
        assert_eq!(outcome.placements[0].root_path, home.join(".agents/skills"));
        assert_eq!(outcome.placements[0].skill_path, canonical);
        // Cursor keeps a private home root, and its project skills are the canonical root.
        assert!(is_link(&home.join(".cursor/skills/deploy-helper")));
        assert!(
            outcome
                .placements
                .iter()
                .all(
                    |placement| placement.root_path != home.join(".cursor").join("skills")
                        || placement.mode == PlacementMode::Symlink
                )
        );
        assert_eq!(
            std::fs::read_to_string(source_dir.join("SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "Steps."),
            "the source is read, not moved"
        );

        let installed = list_installed(&fixture.ledger()).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].placements.len(), 4);
        assert_eq!(installed[0].scope, SkillScope::Global);
        assert_eq!(
            installed[0].destination_identity,
            SkillScope::Global.identity(&home)
        );
        assert_eq!(installed[0].digest.len(), 64);
        assert_eq!(
            installed[0].description.as_deref(),
            Some("Skill deploy-helper")
        );
        assert_eq!(installed[0].source, request.source);
        assert_eq!(installed[0].operation_id.len(), 36);
        assert!(
            find_installed(
                &fixture.ledger(),
                "deploy-helper",
                &SkillScope::Global,
                &home
            )
            .unwrap()
            .is_some()
        );
        assert!(
            !fixture.ledger().join(JOURNAL_DIR).exists()
                || entries(&fixture.ledger().join(JOURNAL_DIR)).is_empty(),
            "the journal is gone once committed"
        );
        assert_eq!(
            entries(&home.join(".agents/skills")),
            vec!["deploy-helper"],
            "no staging or backup tree left"
        );

        // The same content again: unchanged, and a new provider is linked.
        let request = InstallSkillRequest {
            providers: vec!["aug".into()],
            ..request.clone()
        };
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.status, SkillInstallStatus::Unchanged);
        assert!(is_link(&home.join(".augment/skills/deploy-helper")));
        let installed = list_installed(&fixture.ledger()).unwrap();
        assert_eq!(installed.len(), 1, "one record per skill and scope");
        assert_eq!(
            installed[0]
                .placements
                .iter()
                .map(|p| p.provider.as_str())
                .collect::<Vec<_>>(),
            vec!["aug"]
        );

        // A clean update replaces the managed skill; the link follows.
        write(
            &source_dir.join("SKILL.md"),
            &skill_doc("deploy-helper", "Steps v2."),
        );
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.status, SkillInstallStatus::Updated);
        assert_eq!(
            std::fs::read_to_string(canonical.join("SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "Steps v2.")
        );
        assert!(home.join(".augment/skills/deploy-helper/SKILL.md").exists());
        assert_eq!(entries(&home.join(".agents/skills")), vec!["deploy-helper"]);
        // Nothing named for: the canonical root alone.
        let other = make_skill(&fixture.base.path().join("src").join("solo"), "solo", "");
        let outcome =
            install_skill(&fixture.request(SkillInstallSource::LocalDir { path: other }, &[]))
                .await
                .unwrap();
        assert_eq!(outcome.placements.len(), 0);
        assert!(home.join(".agents/skills/solo/SKILL.md").exists());
        assert_eq!(list_installed(&fixture.ledger()).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_workspace_install_reaches_the_project_roots() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.home()).unwrap();
        let workspace = fixture.base.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let source_dir = make_skill(&fixture.base.path().join("src").join("team"), "team", "");
        let request = InstallSkillRequest {
            source: SkillInstallSource::LocalDir {
                path: source_dir.clone(),
            },
            scope: SkillScope::Workspace {
                cwd: workspace.clone(),
            },
            providers: vec!["cursor".into(), "claude-code".into(), "codex".into()],
            home: fixture.home(),
            env: BTreeMap::new(),
            ledger_dir: fixture.ledger(),
            copies: false,
        };
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(
            outcome.canonical_path,
            workspace.join(".agents/skills/team")
        );
        assert!(workspace.join(".agents/skills/team/SKILL.md").exists());
        assert!(is_link(&workspace.join(".claude/skills/team")));
        // Cursor's project skills are the project's canonical root.
        let cursor = outcome
            .placements
            .iter()
            .find(|p| p.provider == "cursor")
            .unwrap();
        assert_eq!(
            (cursor.mode, cursor.root_path.clone()),
            (PlacementMode::Canonical, workspace.join(".agents/skills"))
        );
        assert!(!workspace.join(".cursor").exists());
        assert!(
            !fixture.home().join(".claude").exists(),
            "the home is not touched"
        );
        let installed = list_installed(&fixture.ledger()).unwrap();
        assert_eq!(
            installed[0].scope,
            SkillScope::Workspace {
                cwd: workspace.clone()
            }
        );
        // The same name installs separately in another workspace and in the home.
        install_skill(&fixture.request(
            SkillInstallSource::LocalDir {
                path: source_dir.clone(),
            },
            &["codex"],
        ))
        .await
        .unwrap();
        assert_eq!(list_installed(&fixture.ledger()).unwrap().len(), 2);
        assert!(fixture.home().join(".agents/skills/team/SKILL.md").exists());
        // A relative workspace is refused.
        let request = InstallSkillRequest {
            scope: SkillScope::Workspace {
                cwd: PathBuf::from("relative"),
            },
            ..request
        };
        assert!(matches!(
            install_skill(&request).await,
            Err(AcpError::InvalidConfig(_))
        ));
    }

    #[tokio::test]
    async fn installs_from_tar_gz_and_zip_archives() {
        let fixture = Fixture::new();
        let home = fixture.home();
        std::fs::create_dir_all(&home).unwrap();
        let archives = fixture.base.path().join("archives");
        // A tar.gz with a single top-level folder, as GitHub archives come.
        tar_gz(
            &archives.join("packed.tar.gz"),
            &[
                ("packed-abc123/SKILL.md", &skill_doc("packed", "")),
                ("packed-abc123/references/guide.md", "Guide\n"),
            ],
        );
        // A zip with the skill at its root, plus an executable and a folder entry.
        zip_file(
            &archives.join("zipped.zip"),
            &[
                ("SKILL.md", &skill_doc("zipped", ""), 0),
                ("scripts/run.sh", "#!/bin/sh\necho hi\n", 0o755),
            ],
            None,
        );
        for (file, name) in [("packed.tar.gz", "packed"), ("zipped.zip", "zipped")] {
            let request = fixture.request(
                SkillInstallSource::Archive {
                    path: archives.join(file),
                },
                &["claude-code"],
            );
            let outcome = install_skill(&request).await.unwrap();
            assert_eq!(outcome.name, name);
            assert!(
                home.join(format!(".agents/skills/{name}/SKILL.md"))
                    .exists()
            );
            assert!(is_link(&home.join(format!(".claude/skills/{name}"))));
        }
        assert_eq!(
            std::fs::read_to_string(home.join(".agents/skills/packed/references/guide.md"))
                .unwrap(),
            "Guide\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.join(".agents/skills/zipped/scripts/run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o111;
            assert_ne!(mode, 0, "the executable bit survives a zip");
        }
        // An archive without a SKILL.md, or a broken one, is refused and leaves nothing.
        tar_gz(&archives.join("noskill.tar.gz"), &[("README.md", "nope")]);
        zip_file(
            &archives.join("two.zip"),
            &[
                ("a/SKILL.md", &skill_doc("a", ""), 0),
                ("b/SKILL.md", &skill_doc("b", ""), 0),
            ],
            None,
        );
        write(&archives.join("broken.tar.gz"), "not an archive");
        let request = fixture.request(
            SkillInstallSource::Archive {
                path: archives.join("noskill.tar.gz"),
            },
            &[],
        );
        assert!(matches!(
            install_skill(&request).await,
            Err(AcpError::InvalidConfig(_))
        ));
        let request = InstallSkillRequest {
            source: SkillInstallSource::Archive {
                path: archives.join("two.zip"),
            },
            ..request
        };
        assert!(matches!(
            install_skill(&request).await,
            Err(AcpError::InvalidConfig(_))
        ));
        let request = InstallSkillRequest {
            source: SkillInstallSource::Archive {
                path: archives.join("broken.tar.gz"),
            },
            ..request
        };
        assert!(install_skill(&request).await.is_err());
        let request = InstallSkillRequest {
            source: SkillInstallSource::Archive {
                path: archives.join("missing.zip"),
            },
            ..request
        };
        assert!(install_skill(&request).await.is_err());
        // A sub-folder of a multi-skill archive can be picked... through the GitHub source only;
        // a plain archive holds one skill.
        assert_eq!(list_installed(&fixture.ledger()).unwrap().len(), 2);
        assert!(
            !fixture.ledger().join(EXTRACT_DIR).exists(),
            "extraction scratch is removed"
        );
        assert_eq!(
            entries(&home.join(".agents/skills")),
            vec!["packed", "zipped"]
        );
    }

    #[tokio::test]
    async fn archive_members_that_escape_the_root_are_refused() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.home()).unwrap();
        let archives = fixture.base.path().join("archives");
        raw_tar_gz(
            &archives.join("parent.tar.gz"),
            &[
                ("SKILL.md", &skill_doc("evil", "")),
                ("../../../outside.txt", "escaped"),
            ],
        );
        raw_tar_gz(
            &archives.join("absolute.tar.gz"),
            &[
                ("SKILL.md", &skill_doc("evil", "")),
                ("/tmp/absolute-escape.txt", "escaped"),
            ],
        );
        zip_file(
            &archives.join("parent.zip"),
            &[
                ("SKILL.md", &skill_doc("evil", ""), 0),
                ("../outside.zip.txt", "escaped", 0),
            ],
            None,
        );
        zip_file(
            &archives.join("absolute.zip"),
            &[
                ("SKILL.md", &skill_doc("evil", ""), 0),
                ("/tmp/absolute-escape.zip", "escaped", 0),
            ],
            None,
        );
        tar_gz_with_symlink(&archives.join("link.tar.gz"), "escape", "../../outside");
        zip_file(
            &archives.join("link.zip"),
            &[("SKILL.md", &skill_doc("evil", ""), 0)],
            Some(("escape", "../../../outside")),
        );
        raw_tar_gz(
            &archives.join("backslash.tar.gz"),
            &[
                ("SKILL.md", &skill_doc("evil", "")),
                ("..\\outside.txt", "escaped"),
            ],
        );
        for file in [
            "parent.tar.gz",
            "absolute.tar.gz",
            "parent.zip",
            "absolute.zip",
            "backslash.tar.gz",
        ] {
            let request = fixture.request(
                SkillInstallSource::Archive {
                    path: archives.join(file),
                },
                &["claude-code"],
            );
            let error = install_skill(&request).await.unwrap_err();
            assert!(
                matches!(error, AcpError::InvalidConfig(ref code) if code.starts_with("skill-package-path-invalid")),
                "{file}: {error}"
            );
        }
        for file in ["link.tar.gz", "link.zip"] {
            let request = fixture.request(
                SkillInstallSource::Archive {
                    path: archives.join(file),
                },
                &["claude-code"],
            );
            let error = install_skill(&request).await.unwrap_err();
            assert!(
                matches!(error, AcpError::InvalidConfig(ref code) if code.starts_with("skill-package-link")),
                "{file}: {error}"
            );
        }
        assert!(
            !fixture.home().join(".agents").exists(),
            "nothing was installed"
        );
        assert!(!fixture.base.path().join("outside.txt").exists());
        assert!(!fixture.base.path().join("outside.zip.txt").exists());
        assert!(list_installed(&fixture.ledger()).unwrap().is_empty());
        // Case and file/folder collisions are refused before anything is written.
        tar_gz(
            &archives.join("case.tar.gz"),
            &[("SKILL.md", "x"), ("A.txt", "a"), ("a.txt", "b")],
        );
        tar_gz(
            &archives.join("prefix.tar.gz"),
            &[("SKILL.md", "x"), ("a", "file"), ("a/b", "needs a folder")],
        );
        for (file, code) in [
            ("case.tar.gz", "skill-package-case-collision"),
            ("prefix.tar.gz", "skill-package-path-collision"),
        ] {
            let request = fixture.request(
                SkillInstallSource::Archive {
                    path: archives.join(file),
                },
                &[],
            );
            let error = install_skill(&request).await.unwrap_err();
            assert!(
                matches!(error, AcpError::InvalidConfig(ref message) if message.starts_with(code)),
                "{file}: {error}"
            );
        }
        // A skill folder with a link inside is refused, wherever the link points.
        let linked = fixture.base.path().join("src").join("linked");
        write(&linked.join("SKILL.md"), &skill_doc("linked", ""));
        #[cfg(unix)]
        std::os::unix::fs::symlink(fixture.base.path(), linked.join("escape")).unwrap();
        let request = fixture.request(SkillInstallSource::LocalDir { path: linked }, &[]);
        assert!(matches!(
            install_skill(&request).await,
            Err(AcpError::InvalidConfig(ref code)) if code.starts_with("skill-package-link")
        ));
        // A name that is not a valid skill name is refused.
        let bad = fixture.base.path().join("src").join("Bad_Name");
        write(
            &bad.join("SKILL.md"),
            "---\nname: Bad_Name\ndescription: d\n---\n",
        );
        assert!(
            install_skill(&fixture.request(SkillInstallSource::LocalDir { path: bad }, &[]))
                .await
                .is_err()
        );
        // A folder installed from as it is carries only paths a package could.
        let odd = fixture.base.path().join("src").join("odd");
        write(&odd.join("SKILL.md"), &skill_doc("odd", ""));
        write(&odd.join("refs").join("what:is this.md?"), "x");
        let error = install_skill(
            &fixture.request(SkillInstallSource::LocalDir { path: odd.clone() }, &[]),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, AcpError::InvalidConfig(ref code) if code.starts_with("skill-package-path-invalid")),
            "{error}"
        );
        std::fs::remove_file(odd.join("refs").join("what:is this.md?")).unwrap();
        write(&odd.join("refs/A.md"), "a");
        write(&odd.join("refs/a.md"), "b");
        let error =
            install_skill(&fixture.request(SkillInstallSource::LocalDir { path: odd }, &[]))
                .await
                .unwrap_err();
        assert!(
            matches!(error, AcpError::InvalidConfig(ref code) if code.starts_with("skill-package-case-collision")),
            "{error}"
        );
        assert!(!fixture.home().join(".agents").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_placement_is_rolled_back_on_its_own_and_the_rest_stay() {
        let fixture = Fixture::new();
        let home = fixture.home();
        std::fs::create_dir_all(&home).unwrap();
        // `.augment` is a plain file, so Auggie's root cannot be made.
        write(&home.join(".augment"), "blocked");
        let source_dir = make_skill(
            &fixture.base.path().join("src").join("deploy-helper"),
            "deploy-helper",
            "",
        );
        let request = fixture.request(
            SkillInstallSource::LocalDir { path: source_dir },
            &["codex", "claude-code", "aug", "kiro"],
        );
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.status, SkillInstallStatus::Partial);
        assert_eq!(outcome.rolled_back, vec!["aug".to_string()]);
        assert_eq!(outcome.skipped, Vec::<SkillPlacementSkip>::new());
        assert_eq!(
            outcome
                .placements
                .iter()
                .map(|p| p.provider.as_str())
                .collect::<Vec<_>>(),
            vec!["codex", "claude-code", "kiro"]
        );
        assert!(
            home.join(".agents/skills/deploy-helper/SKILL.md").exists(),
            "the canonical skill stays"
        );
        assert!(is_link(&home.join(".claude/skills/deploy-helper")));
        assert!(is_link(&home.join(".kiro/skills/deploy-helper")));
        assert_eq!(
            std::fs::read_to_string(home.join(".augment")).unwrap(),
            "blocked",
            "the user's file is untouched"
        );
        let installed = list_installed(&fixture.ledger()).unwrap();
        assert_eq!(
            installed[0].placements.len(),
            3,
            "only what stands is recorded"
        );

        // A provider root with something of the user's in the way is skipped, never replaced.
        std::fs::remove_file(home.join(".augment")).unwrap();
        write(
            &home.join(".augment/skills/deploy-helper/SKILL.md"),
            &skill_doc("theirs", ""),
        );
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.rolled_back, Vec::<String>::new());
        assert_eq!(outcome.skipped.len(), 1);
        assert_eq!(outcome.skipped[0].provider, "aug");
        assert_eq!(
            outcome.skipped[0].reason,
            "skill-placement-conflict-unowned"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(".augment/skills/deploy-helper/SKILL.md")).unwrap(),
            skill_doc("theirs", "")
        );
        // A link someone else put there is skipped too.
        std::fs::remove_dir_all(home.join(".augment")).unwrap();
        std::fs::create_dir_all(home.join(".augment/skills")).unwrap();
        std::os::unix::fs::symlink(
            fixture.base.path(),
            home.join(".augment/skills/deploy-helper"),
        )
        .unwrap();
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(
            outcome.skipped[0].reason,
            "skill-placement-conflict-external-link"
        );
        assert!(is_link(&home.join(".augment/skills/deploy-helper")));
        // A canonical step that cannot be made leaves nothing at all.
        let other = make_skill(&fixture.base.path().join("src").join("other"), "other", "");
        write(
            &home.join(".kiro/skills/.other.autonomics-stage-1-stale"),
            "stale",
        );
        let request = InstallSkillRequest {
            source: SkillInstallSource::LocalDir { path: other },
            scope: SkillScope::Workspace {
                cwd: fixture.base.path().join("ws"),
            },
            providers: vec!["kiro".into()],
            ..fixture.request(
                SkillInstallSource::LocalDir {
                    path: PathBuf::new(),
                },
                &[],
            )
        };
        std::fs::create_dir_all(fixture.base.path().join("ws").join(".agents")).unwrap();
        write(
            &fixture.base.path().join("ws").join(".agents/skills"),
            "a file where the canonical root should be",
        );
        let error = install_skill(&request).await.unwrap_err();
        assert!(matches!(error, AcpError::Storage(_)), "{error}");
        assert!(
            !fixture.base.path().join("ws").join(".kiro").exists(),
            "no placement outlived the failed install"
        );
        assert!(
            list_installed(&fixture.ledger())
                .unwrap()
                .iter()
                .all(|i| i.name != "other")
        );
        let journals = entries(&fixture.ledger().join(JOURNAL_DIR));
        assert!(journals.is_empty(), "{journals:?}");
    }

    #[tokio::test]
    async fn conflicts_refuse_what_the_user_owns_or_changed() {
        let fixture = Fixture::new();
        let home = fixture.home();
        std::fs::create_dir_all(&home).unwrap();
        // A skill of the user's own with the same name.
        write(
            &home.join(".agents/skills/deploy-helper/SKILL.md"),
            &skill_doc("deploy-helper", "The user's own."),
        );
        let source_dir = make_skill(
            &fixture.base.path().join("src").join("deploy-helper"),
            "deploy-helper",
            "",
        );
        let request = fixture.request(
            SkillInstallSource::LocalDir {
                path: source_dir.clone(),
            },
            &["claude-code"],
        );
        let error = install_skill(&request).await.unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref code) if code == "skill-install-conflict-unowned"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(".agents/skills/deploy-helper/SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "The user's own.")
        );
        assert!(!home.join(".claude").exists());
        assert_eq!(
            install_state(&request, "0000", "deploy-helper").unwrap(),
            InstallState::Unowned
        );
        // Discarding replaces it, as asked.
        let outcome = install_skill_resolving(&request, ConflictResolution::ReplaceAndDiscardLocal)
            .await
            .unwrap();
        assert_eq!(outcome.status, SkillInstallStatus::Updated);
        assert_eq!(
            std::fs::read_to_string(home.join(".agents/skills/deploy-helper/SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "")
        );
        assert_eq!(
            entries(&home.join(".agents/skills")),
            vec!["deploy-helper"],
            "the displaced folder is removed after commit"
        );
        // A skill the user changed since is refused, even with the content unchanged otherwise.
        write(
            &home.join(".agents/skills/deploy-helper/notes.txt"),
            "the user's note",
        );
        let error = install_skill(&request).await.unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref code) if code == "skill-install-conflict-modified"),
            "{error}"
        );
        assert_eq!(
            install_state(&request, "0000", "deploy-helper").unwrap(),
            InstallState::Modified
        );
        assert!(home.join(".agents/skills/deploy-helper/notes.txt").exists());
        // With `cancel`, even a clean update is refused; an identical one stays as it is.
        std::fs::remove_file(home.join(".agents/skills/deploy-helper/notes.txt")).unwrap();
        write(
            &source_dir.join("SKILL.md"),
            &skill_doc("deploy-helper", "v2"),
        );
        let error = install_skill_resolving(&request, ConflictResolution::Cancel)
            .await
            .unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref code) if code == "skill-install-conflict-clean-update"),
            "{error}"
        );
        assert_eq!(
            install_state(&request, "0000", "deploy-helper").unwrap(),
            InstallState::CleanUpdate
        );
        // A link where the canonical skill should be is an external link.
        let other = make_skill(
            &fixture.base.path().join("src").join("linked-skill"),
            "linked-skill",
            "",
        );
        std::os::unix::fs::symlink(
            fixture.base.path(),
            home.join(".agents/skills/linked-skill"),
        )
        .unwrap();
        let request = fixture.request(SkillInstallSource::LocalDir { path: other }, &[]);
        assert_eq!(
            install_state(&request, "0000", "linked-skill").unwrap(),
            InstallState::ExternalLink
        );
        let error = install_skill(&request).await.unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref code) if code == "skill-install-conflict-external-link"),
            "{error}"
        );
        // Something of another skill's that occupies the name.
        std::fs::remove_file(home.join(".agents/skills/linked-skill")).unwrap();
        write(
            &home.join(".agents/skills/linked-skill/SKILL.md"),
            &skill_doc("someone-else", ""),
        );
        assert_eq!(
            install_state(&request, "0000", "linked-skill").unwrap(),
            InstallState::NameCollision
        );
        let error = install_skill(&request).await.unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref code) if code == "skill-install-conflict-name-collision"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(".agents/skills/linked-skill/SKILL.md")).unwrap(),
            skill_doc("someone-else", "")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uninstall_removes_only_what_the_ledger_owns() {
        let fixture = Fixture::new();
        let home = fixture.home();
        std::fs::create_dir_all(&home).unwrap();
        let source_dir = make_skill(
            &fixture.base.path().join("src").join("deploy-helper"),
            "deploy-helper",
            "",
        );
        // The user's own skill of the same name in a root that is not managed for this install.
        write(
            &home.join(".cursor/skills/deploy-helper/SKILL.md"),
            &skill_doc("deploy-helper", "Mine."),
        );
        let request = fixture.request(
            SkillInstallSource::LocalDir { path: source_dir },
            &["codex", "claude-code"],
        );
        install_skill(&request).await.unwrap();
        assert!(home.join(".claude/skills/deploy-helper").exists());
        let removed = uninstall_skill("deploy-helper", &SkillScope::Global, &fixture.ledger())
            .await
            .unwrap();
        assert_eq!(
            removed
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
            vec![
                home.join(".claude/skills/deploy-helper")
                    .display()
                    .to_string(),
                home.join(".agents/skills/deploy-helper")
                    .display()
                    .to_string(),
            ]
        );
        assert!(!home.join(".claude/skills/deploy-helper").exists());
        assert!(!home.join(".agents/skills/deploy-helper").exists());
        assert_eq!(
            std::fs::read_to_string(home.join(".cursor/skills/deploy-helper/SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "Mine."),
            "the user's same-named skill is not this ledger's to remove"
        );
        assert!(list_installed(&fixture.ledger()).unwrap().is_empty());
        // What the ledger never installed is not found, and nothing is touched.
        let error = uninstall_skill("deploy-helper", &SkillScope::Global, &fixture.ledger())
            .await
            .unwrap_err();
        assert!(matches!(error, AcpError::NotFound(_)), "{error}");
        assert!(home.join(".cursor/skills/deploy-helper/SKILL.md").exists());
        let error = uninstall_skill(
            "deploy-helper",
            &SkillScope::Workspace {
                cwd: fixture.base.path().join("ws"),
            },
            &fixture.ledger(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AcpError::NotFound(_)), "{error}");
        // A placement the user replaced is left alone; the rest still goes.
        install_skill(&request).await.unwrap();
        std::fs::remove_file(home.join(".claude/skills/deploy-helper")).unwrap();
        write(
            &home.join(".claude/skills/deploy-helper/SKILL.md"),
            &skill_doc("deploy-helper", "Replaced by the user."),
        );
        let removed = uninstall_skill("deploy-helper", &SkillScope::Global, &fixture.ledger())
            .await
            .unwrap();
        assert_eq!(removed, vec![home.join(".agents/skills/deploy-helper")]);
        assert_eq!(
            std::fs::read_to_string(home.join(".claude/skills/deploy-helper/SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "Replaced by the user.")
        );
        // A managed skill the user changed is refused unless discarding is allowed.
        install_skill(&request).await.unwrap();
        write(
            &home.join(".agents/skills/deploy-helper/notes.txt"),
            "edited",
        );
        let error = uninstall_skill("deploy-helper", &SkillScope::Global, &fixture.ledger())
            .await
            .unwrap_err();
        assert!(
            matches!(error, AcpError::Conflict(ref code) if code.starts_with("skill-remove-conflict-modified")),
            "{error}"
        );
        assert!(home.join(".agents/skills/deploy-helper/notes.txt").exists());
        assert_eq!(
            list_installed(&fixture.ledger()).unwrap().len(),
            1,
            "still recorded while refused"
        );
        let removed = uninstall_skill_resolving(
            "deploy-helper",
            &SkillScope::Global,
            &fixture.ledger(),
            ConflictResolution::ReplaceAndDiscardLocal,
        )
        .await
        .unwrap();
        assert!(!home.join(".agents/skills/deploy-helper").exists());
        assert_eq!(
            removed,
            vec![home.join(".agents/skills/deploy-helper")],
            "the canonical skill goes even when no canonical provider was asked for"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn copies_are_independent_and_removed_only_while_pristine() {
        let fixture = Fixture::new();
        let home = fixture.home();
        std::fs::create_dir_all(&home).unwrap();
        let source_dir = make_skill(
            &fixture.base.path().join("src").join("deploy-helper"),
            "deploy-helper",
            "",
        );
        let request = InstallSkillRequest {
            copies: true,
            ..fixture.request(
                SkillInstallSource::LocalDir {
                    path: source_dir.clone(),
                },
                &["claude-code", "aug"],
            )
        };
        let outcome = install_skill(&request).await.unwrap();
        let claude = home.join(".claude/skills/deploy-helper");
        assert!(!is_link(&claude) && claude.is_dir());
        assert_eq!(
            outcome
                .placements
                .iter()
                .map(|p| p.mode)
                .collect::<Vec<_>>(),
            vec![PlacementMode::Copy, PlacementMode::Copy]
        );
        // An edit to the canonical skill is not a change to the copies.
        write(
            &home.join(".agents/skills/deploy-helper/notes.txt"),
            "edited",
        );
        let error = uninstall_skill("deploy-helper", &SkillScope::Global, &fixture.ledger())
            .await
            .unwrap_err();
        assert!(matches!(error, AcpError::Conflict(_)));
        assert!(
            claude.exists() && home.join(".augment/skills/deploy-helper").exists(),
            "nothing was removed"
        );
        std::fs::remove_file(home.join(".agents/skills/deploy-helper/notes.txt")).unwrap();
        let removed = uninstall_skill("deploy-helper", &SkillScope::Global, &fixture.ledger())
            .await
            .unwrap();
        assert_eq!(removed.len(), 3);
        assert!(!claude.exists() && !home.join(".agents/skills/deploy-helper").exists());
        // A clean update refreshes every copy.
        write(
            &source_dir.join("SKILL.md"),
            &skill_doc("deploy-helper", "v2"),
        );
        install_skill(&request).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(claude.join("SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "v2")
        );
        write(&claude.join("user.txt"), "the user's file in a copy");
        write(
            &source_dir.join("SKILL.md"),
            &skill_doc("deploy-helper", "v3"),
        );
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.status, SkillInstallStatus::Partial);
        assert_eq!(outcome.skipped[0].provider, "claude-code");
        assert_eq!(
            std::fs::read_to_string(claude.join("SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "v2"),
            "a copy the user changed is theirs to keep"
        );
        assert!(claude.join("user.txt").exists());
        assert_eq!(
            std::fs::read_to_string(home.join(".augment/skills/deploy-helper/SKILL.md")).unwrap(),
            skill_doc("deploy-helper", "v3")
        );
    }

    #[tokio::test]
    async fn an_interrupted_install_is_undone_at_startup() {
        let fixture = Fixture::new();
        let home = fixture.home();
        std::fs::create_dir_all(&home).unwrap();
        let source_dir = make_skill(
            &fixture.base.path().join("src").join("deploy-helper"),
            "deploy-helper",
            "",
        );
        let request = fixture.request(
            SkillInstallSource::LocalDir {
                path: source_dir.clone(),
            },
            &["codex", "claude-code"],
        );
        install_skill(&request).await.unwrap();
        let canonical = home.join(".agents/skills/deploy-helper");
        let original = std::fs::read_to_string(canonical.join("SKILL.md")).unwrap();
        write(
            &source_dir.join("SKILL.md"),
            &skill_doc("deploy-helper", "v2"),
        );

        // A crash after the old tree was displaced and the new one published, before the ledger.
        let staged = home.join(".agents/skills/.deploy-helper.autonomics-stage-1-a");
        let backup = home.join(".agents/skills/.deploy-helper.autonomics-old-1-b");
        write(&staged.join("SKILL.md"), &skill_doc("deploy-helper", "v2"));
        std::fs::rename(&canonical, &backup).unwrap();
        std::fs::rename(&staged, &canonical).unwrap();
        let link = home.join(".claude/skills/deploy-helper");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&canonical, &link).unwrap();
        let journal = Journal {
            id: uuid::Uuid::new_v4().to_string(),
            name: "deploy-helper".into(),
            destination_identity: SkillScope::Global.identity(&home),
            canonical_path: canonical.clone(),
            started_at: 0,
            steps: vec![
                JournalStep::Displaced {
                    from: canonical.clone(),
                    backup: backup.clone(),
                },
                JournalStep::Staged {
                    path: staged.clone(),
                },
                JournalStep::Placed {
                    path: canonical.clone(),
                    mode: PlacementMode::Canonical,
                    digest: Some(
                        digest_tree(&canonical, false, &SKILL_TREE_LIMITS)
                            .unwrap()
                            .digest,
                    ),
                },
                JournalStep::Placed {
                    path: link.clone(),
                    mode: PlacementMode::Symlink,
                    digest: None,
                },
            ],
        };
        std::fs::create_dir_all(fixture.ledger().join(JOURNAL_DIR)).unwrap();
        write_journal(&fixture.ledger(), &journal).unwrap();
        let removed = recover_stale_staging(&fixture.ledger()).unwrap();
        assert!(removed.contains(&backup) || !backup.exists());
        assert_eq!(
            std::fs::read_to_string(canonical.join("SKILL.md")).unwrap(),
            original,
            "the displaced tree is back"
        );
        assert!(!link.exists(), "the link of the undone install is gone");
        assert!(
            !fixture
                .ledger()
                .join(JOURNAL_DIR)
                .join(format!("{}.json", journal.id))
                .exists()
        );
        // A leftover staging tree in a root the ledger knows is swept.
        write(
            &home.join(".agents/skills/.deploy-helper.autonomics-stage-2-c"),
            "stale",
        );
        write(&home.join(".agents/skills/keep.txt"), "not ours");
        let removed = recover_stale_staging(&fixture.ledger()).unwrap();
        assert!(
            removed
                .iter()
                .any(|path| path.to_string_lossy().contains("stage-2-c"))
        );
        assert!(home.join(".agents/skills/keep.txt").exists());
        assert_eq!(
            entries(&home.join(".agents/skills")),
            vec!["deploy-helper", "keep.txt"]
        );
        // A journal whose install the ledger already records is completed, not undone.
        let committed_id = list_installed(&fixture.ledger()).unwrap()[0]
            .operation_id
            .clone();
        let displaced = home.join(".agents/skills/.deploy-helper.autonomics-old-3-d");
        write(&displaced.join("SKILL.md"), "old");
        let journal = Journal {
            id: committed_id,
            name: "deploy-helper".into(),
            destination_identity: SkillScope::Global.identity(&home),
            canonical_path: canonical.clone(),
            started_at: 0,
            steps: vec![JournalStep::Displaced {
                from: canonical.clone(),
                backup: displaced.clone(),
            }],
        };
        write_journal(&fixture.ledger(), &journal).unwrap();
        let removed = recover_stale_staging(&fixture.ledger()).unwrap();
        assert!(removed.contains(&displaced));
        assert!(canonical.exists());
        // An unreadable journal costs only its file.
        write(&fixture.ledger().join(JOURNAL_DIR).join("broken.json"), "{");
        assert!(recover_stale_staging(&fixture.ledger()).is_ok());
        assert!(entries(&fixture.ledger().join(JOURNAL_DIR)).is_empty());
        assert!(
            recover_stale_staging(&fixture.base.path().join("nowhere"))
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn two_installs_in_one_ledger_do_not_overlap() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.home()).unwrap();
        let first = make_skill(&fixture.base.path().join("src").join("first"), "first", "");
        let second = make_skill(
            &fixture.base.path().join("src").join("second"),
            "second",
            "",
        );
        let (a, b) = (
            fixture.request(SkillInstallSource::LocalDir { path: first }, &[]),
            fixture.request(SkillInstallSource::LocalDir { path: second }, &[]),
        );
        let guard = lock_ledger(&fixture.ledger()).await.unwrap();
        let error = install_skill(&a).await.unwrap_err();
        assert!(
            matches!(error, AcpError::Busy(ref code) if code == "skill-install-busy"),
            "{error}"
        );
        drop(guard);
        let (a, b) = (
            install_skill(&a).await.unwrap(),
            install_skill(&b).await.unwrap(),
        );
        assert_eq!(
            (a.name, b.name),
            ("first".to_string(), "second".to_string())
        );
        assert_eq!(list_installed(&fixture.ledger()).unwrap().len(), 2);
        // An unknown provider is refused before anything is written.
        let third = make_skill(&fixture.base.path().join("src").join("third"), "third", "");
        let request = fixture.request(
            SkillInstallSource::LocalDir { path: third },
            &["not-a-harness"],
        );
        assert!(matches!(
            install_skill(&request).await,
            Err(AcpError::InvalidConfig(_))
        ));
        assert_eq!(list_installed(&fixture.ledger()).unwrap().len(), 2);
    }

    /// Downloads from GitHub: run with `--ignored` when the network is at hand.
    #[tokio::test]
    #[ignore = "reaches the network"]
    async fn installs_a_skill_from_github() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.home()).unwrap();
        // `anthropics/skills` keeps its skills under `skills/`; `skill-creator` declares name and description.
        let request = fixture.request(
            SkillInstallSource::GitHub {
                repo: "https://github.com/anthropics/skills/tree/main/skills/skill-creator".into(),
                path: None,
                reference: None,
            },
            &["codex"],
        );
        let outcome = install_skill(&request).await.unwrap();
        assert_eq!(outcome.name, "skill-creator");
        assert!(
            fixture
                .home()
                .join(".agents/skills/skill-creator/SKILL.md")
                .exists()
        );
    }
}
