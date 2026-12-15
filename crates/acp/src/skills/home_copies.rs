//! Tracked copies of a skill home's own skills under `.agents/skills`, for a
//! harness that skips links (Orca's copies for Antigravity on Windows).
//!
//! Port of Orca's `main/bots/bot-skill-copy-*.ts`: the manifest and its
//! digest checks (`-manifest.ts`), staging (`-stage.ts`), inspection of one
//! copy (`-prepare.ts`), the atomic swap (`-commit.ts`), containment and
//! orphan pruning (`-staging-guard.ts`), crash recovery (`-recovery.ts`) and
//! the per-folder sync (`bot-own-skill-copies.ts`). The stat-fingerprint
//! fast path (`-stat-cache.ts`) and the write-ahead batching are not ported:
//! every tree is digested in full, and each replacement writes its own
//! write-ahead record, which keeps the same safety with simpler bookkeeping.
//! A backup that cannot be proven pristine is left on disk untracked rather
//! than carried as a `cleanupBackups` record.
//!
//! Adaptation: the manifest lives in `<home>/.autonomics/skill-copies.json`
//! where Orca keeps `<home>/.orca/bot-skill-copies.json`, and backups and
//! staging folders are named `.<entry>.autonomics-old-…` / `…-stage-…` where
//! Orca's carry `.orca-` — the shape skill walkers skip
//! ([`super::discovery::is_skill_staging_entry_name`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::fsutil::{
    FolderState, PathState, SKILL_TREE_LIMITS, TreeWalkFailure, copy_tree, digest_tree,
    inspect_path, is_definitive_absence, is_real_contained_dir, real_folder_under_root,
    remove_tree, write_file_atomic,
};
use super::linked::{OwnSkill, links_to};

/// Where the copy manifest lives, under the skill home.
pub const COPIES_MANIFEST_DIR: &str = ".autonomics";
const COPIES_MANIFEST_FILE: &str = "skill-copies.json";
const COPIES_MANIFEST_VERSION: u8 = 1;
const BACKUP_MARKER: &str = ".autonomics-old-";
const STAGE_MARKER: &str = ".autonomics-stage-";

/// One recorded copy (Orca `ManagedSkillCopyEntry`, without stat caches and
/// cleanup records): the digest of the tree as published, the digest it
/// displaced while a replacement is in flight, and the backup that holds the
/// displaced tree until the swap completes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CopyEntry {
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_backup: Option<String>,
}

impl CopyEntry {
    /// Whether a tree with this digest is one this record vouches for (Orca
    /// `matchesManagedCopyDigest`).
    pub fn matches(&self, digest: &str) -> bool {
        digest == self.digest || self.previous_digest.as_deref() == Some(digest)
    }
}

/// Recorded copies by folder name under the agent skills folder.
pub type CopyEntries = BTreeMap<String, CopyEntry>;

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u8,
    entries: CopyEntries,
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A folder name the manifest may record (Orca `isValidSkillEntryName`).
fn is_valid_entry_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
}

/// A backup name this module gave a copy of `entry` (Orca `isValidBackupName`):
/// `.<entry>.autonomics-old-<pid>-<uuid>`, matched without regard to case.
fn is_valid_backup_name(backup: &str, entry: &str) -> bool {
    let prefix = format!(".{entry}{BACKUP_MARKER}").to_lowercase();
    if backup.len() <= prefix.len() || !backup.to_lowercase().starts_with(&prefix) {
        return false;
    }
    let suffix = &backup[prefix.len()..];
    let Some((pid, unique)) = suffix.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && !unique.is_empty()
        && unique
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn parse_entry(name: &str, value: &serde_json::Value) -> Option<CopyEntry> {
    if let Some(digest) = value.as_str() {
        return is_sha256_hex(digest).then(|| CopyEntry {
            digest: digest.to_string(),
            ..CopyEntry::default()
        });
    }
    let record = value.as_object()?;
    let digest = record.get("digest")?.as_str()?;
    if !is_sha256_hex(digest) {
        return None;
    }
    let mut entry = CopyEntry {
        digest: digest.to_string(),
        ..CopyEntry::default()
    };
    if let Some(previous) = record
        .get("previous_digest")
        .filter(|value| !value.is_null())
    {
        let previous = previous
            .as_str()
            .filter(|previous| is_sha256_hex(previous))?;
        entry.previous_digest = Some(previous.to_string());
    }
    if let Some(pending) = record
        .get("pending_backup")
        .filter(|value| !value.is_null())
    {
        let pending = pending.as_str()?;
        if !is_valid_backup_name(pending, name) {
            return None;
        }
        entry.pending_backup = Some(pending.to_string());
    }
    Some(entry)
}

/// Read the manifest. Only confirmed absence yields an empty map; a read or
/// permission failure answers `Err`, so callers never overwrite existing
/// tracking records (Orca `readManagedSkillCopies`). A record with a
/// traversal in its name is dropped rather than trusted.
pub fn read_entries(home: &Path, real_home: &Path) -> Result<CopyEntries, ()> {
    match inspect_path(&home.join(COPIES_MANIFEST_DIR)) {
        PathState::Missing => return Ok(CopyEntries::new()),
        PathState::Unreadable => return Err(()),
        PathState::Present(_) => {}
    }
    if real_folder_under_root(home, real_home, &[COPIES_MANIFEST_DIR]) != FolderState::Real {
        return Err(());
    }
    let path = real_home
        .join(COPIES_MANIFEST_DIR)
        .join(COPIES_MANIFEST_FILE);
    match inspect_path(&path) {
        PathState::Missing => return Ok(CopyEntries::new()),
        PathState::Unreadable => return Err(()),
        PathState::Present(meta) if !meta.is_file() => return Err(()),
        PathState::Present(_) => {}
    }
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if is_definitive_absence(&error) => return Ok(CopyEntries::new()),
        Err(_) => return Err(()),
    };
    let manifest: serde_json::Value = serde_json::from_str(&raw).map_err(|_| ())?;
    if manifest.get("version").and_then(serde_json::Value::as_u64)
        != Some(u64::from(COPIES_MANIFEST_VERSION))
    {
        return Err(());
    }
    let records = manifest
        .get("entries")
        .and_then(serde_json::Value::as_object)
        .ok_or(())?;
    let mut entries = CopyEntries::new();
    for (name, value) in records {
        if is_valid_entry_name(name)
            && let Some(entry) = parse_entry(name, value)
        {
            entries.insert(name.clone(), entry);
        }
    }
    Ok(entries)
}

/// Write the manifest, sorted and pretty; an empty map removes the file
/// (Orca `writeManagedSkillCopies`). Publishing untracked copies is refused
/// when the manifest folder is not one this module can record into.
pub fn write_entries(home: &Path, real_home: &Path, entries: &CopyEntries) -> io::Result<()> {
    let state = real_folder_under_root(home, real_home, &[COPIES_MANIFEST_DIR]);
    let path = real_home
        .join(COPIES_MANIFEST_DIR)
        .join(COPIES_MANIFEST_FILE);
    if entries.is_empty() {
        if state == FolderState::Real
            && let PathState::Present(meta) = inspect_path(&path)
            && meta.is_file()
        {
            std::fs::remove_file(&path)?;
        }
        return Ok(());
    }
    if state == FolderState::Other {
        return Err(io::Error::other("skill-copies-manifest-unavailable"));
    }
    if state == FolderState::Missing {
        std::fs::create_dir_all(real_home.join(COPIES_MANIFEST_DIR))?;
    }
    let manifest = Manifest {
        version: COPIES_MANIFEST_VERSION,
        entries: entries.clone(),
    };
    let mut payload = serde_json::to_string_pretty(&manifest)?;
    payload.push('\n');
    write_file_atomic(&path, payload.as_bytes())
}

/// The name of the backup a replaced copy is displaced to (Orca
/// `skillCopyBackupName`).
pub fn backup_name(entry: &str) -> String {
    format!(
        ".{entry}{BACKUP_MARKER}{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    )
}

/// The name a staged copy is written under before it takes its place; it has
/// the staging shape skill walkers skip.
pub fn stage_name(entry: &str) -> String {
    format!(
        ".{entry}{STAGE_MARKER}{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyIntegrity {
    Pristine,
    Modified,
    Unreadable,
}

/// Full SHA-256 verification, never a stat fingerprint, as required before a
/// destructive removal (Orca `verifyPristineSkillTree`).
pub fn verify_pristine(dir: &Path, entry: &CopyEntry) -> CopyIntegrity {
    match digest_tree(dir, false, &SKILL_TREE_LIMITS) {
        Err(TreeWalkFailure::Unreadable) => CopyIntegrity::Unreadable,
        Err(_) => CopyIntegrity::Modified,
        Ok(digest) if entry.matches(&digest.digest) => CopyIntegrity::Pristine,
        Ok(_) => CopyIntegrity::Modified,
    }
}

fn clear_pending(entries: &mut CopyEntries, entry: &str) {
    if let Some(record) = entries.get_mut(entry) {
        record.pending_backup = None;
    }
}

/// Whether the agent skills folder is a real folder of the home: a directory
/// that is not a link (Orca `verifyRealAgentSkillsDir`, by folder state
/// where Orca checks the identity it started with).
fn agents_folder_intact(real_home: &Path, agents_dir: &Path) -> bool {
    real_folder_under_root(real_home, real_home, &[".agents", "skills"]) == FolderState::Real
        && matches!(inspect_path(agents_dir), PathState::Present(meta) if meta.is_dir() && !meta.file_type().is_symlink())
}

/// Recover displaced backups from crashes, failed restores or interrupted
/// deletes (Orca `recoverPendingSkillCopyBackups`). A pending backup is kept
/// only when its restoration failed or a modified backup conflicts with the
/// published copy. Answers whether the manifest changed.
pub fn recover_pending_backups(
    real_home: &Path,
    agents_dir: &Path,
    entries: &mut CopyEntries,
) -> bool {
    let pending: Vec<String> = entries
        .iter()
        .filter(|(_, record)| record.pending_backup.is_some())
        .map(|(entry, _)| entry.clone())
        .collect();
    if pending.is_empty() {
        return false;
    }
    let parent = real_home.join(".agents").join("skills");
    let parent_state = inspect_path(&parent);
    if matches!(parent_state, PathState::Unreadable) {
        return false;
    }
    let mut changed = false;
    if matches!(parent_state, PathState::Missing) {
        for entry in pending {
            clear_pending(entries, &entry);
            changed = true;
        }
        return changed;
    }
    if !agents_folder_intact(real_home, agents_dir) {
        return false;
    }
    for entry in pending {
        let Some(record) = entries.get(&entry).cloned() else {
            continue;
        };
        let backup = agents_dir.join(record.pending_backup.as_deref().unwrap_or_default());
        let dest = agents_dir.join(&entry);
        let (backup_state, dest_state) = (inspect_path(&backup), inspect_path(&dest));
        if matches!(backup_state, PathState::Unreadable)
            || matches!(dest_state, PathState::Unreadable)
        {
            continue;
        }
        if !matches!(&backup_state, PathState::Present(meta) if is_real_contained_dir(&backup, meta))
        {
            clear_pending(entries, &entry);
            changed = true;
            continue;
        }
        match dest_state {
            // The swap never happened: put the displaced copy back.
            PathState::Missing => match std::fs::rename(&backup, &dest) {
                Ok(()) => {
                    clear_pending(entries, &entry);
                    changed = true;
                }
                Err(error) => tracing::warn!(
                    target: "acp::skills",
                    "skill copy backup could not be restored: {error}"
                ),
            },
            // Both exist: retire the backup only after a full digest proves it pristine.
            _ => match verify_pristine(&backup, &record) {
                CopyIntegrity::Pristine => {
                    if remove_tree(&backup).is_ok() {
                        clear_pending(entries, &entry);
                        changed = true;
                    }
                }
                CopyIntegrity::Modified => {
                    // The displaced copy has local edits: keep it only while the published one
                    // is not intact.
                    let published_intact = record
                        .previous_digest
                        .as_deref()
                        .is_some_and(|previous| previous != record.digest)
                        && matches!(&dest_state, PathState::Present(meta) if is_real_contained_dir(&dest, meta))
                        && verify_pristine(
                            &dest,
                            &CopyEntry {
                                digest: record.digest.clone(),
                                ..CopyEntry::default()
                            },
                        ) == CopyIntegrity::Pristine;
                    if published_intact {
                        tracing::warn!(
                            target: "acp::skills",
                            "displaced skill copy backup has local edits; preserving it untracked: {entry}"
                        );
                        clear_pending(entries, &entry);
                        changed = true;
                    }
                }
                CopyIntegrity::Unreadable => {}
            },
        }
    }
    changed
}

/// Whether the source skill of `entry` is confirmed absent from `skills/`
/// (Orca `isSourceSkillConfirmedAbsent`).
fn source_confirmed_absent(real_home: &Path, entry: &str) -> bool {
    let source = real_home.join("skills").join(entry);
    match inspect_path(&source) {
        PathState::Missing => true,
        PathState::Unreadable => false,
        PathState::Present(meta) => {
            !meta.is_dir()
                || meta.file_type().is_symlink()
                || matches!(inspect_path(&source.join("SKILL.md")), PathState::Missing)
        }
    }
}

/// Remove tracked copies whose source skill is confirmed absent from
/// `skills/`, and drop the tracking of ones the user has made their own.
/// Tracking is retained on unreadable or locked folders, so later launches
/// retry (Orca `pruneOrphanedSkillCopies`). Answers the copies removed, and
/// whether the manifest changed.
pub fn prune_orphaned_copies(
    real_home: &Path,
    agents_dir: &Path,
    entries: &mut CopyEntries,
    active_keys: &BTreeSet<String>,
) -> (Vec<PathBuf>, bool) {
    let mut removed = Vec::new();
    let mut changed = false;
    let parent = real_home.join(".agents").join("skills");
    let parent_state = inspect_path(&parent);
    if matches!(parent_state, PathState::Unreadable) {
        return (removed, false);
    }
    let parent_identity = agents_folder_intact(real_home, agents_dir);
    let mut candidates: Vec<(String, CopyEntry)> = Vec::new();
    for (entry, record) in entries.clone() {
        if record.pending_backup.is_some() || active_keys.contains(&entry) {
            continue;
        }
        if !source_confirmed_absent(real_home, &entry) {
            continue;
        }
        if !parent_identity {
            if matches!(parent_state, PathState::Missing) {
                changed |= entries.remove(&entry).is_some();
            }
            continue;
        }
        let dest = agents_dir.join(&entry);
        match inspect_path(&dest) {
            PathState::Unreadable => continue,
            PathState::Missing => {
                changed |= entries.remove(&entry).is_some();
            }
            PathState::Present(meta) => {
                let pristine = is_real_contained_dir(&dest, &meta)
                    && matches!(
                        digest_tree(&dest, false, &SKILL_TREE_LIMITS),
                        Ok(digest) if record.matches(&digest.digest)
                    );
                if pristine {
                    candidates.push((entry, record));
                } else {
                    // A copy the user changed is theirs now: left alone and no longer tracked.
                    changed |= entries.remove(&entry).is_some();
                }
            }
        }
    }
    if candidates.is_empty() {
        if changed {
            let _ = write_entries(real_home, real_home, entries);
        }
        return (removed, changed);
    }
    // Write-ahead: every removal is recorded before anything moves.
    for (entry, _) in &candidates {
        if let Some(record) = entries.get_mut(entry) {
            record.pending_backup = Some(backup_name(entry));
        }
    }
    if write_entries(real_home, real_home, entries).is_err() {
        for (entry, record) in candidates {
            entries.insert(entry, record);
        }
        return (removed, changed);
    }
    for (entry, record) in candidates {
        let Some(backup) = entries
            .get(&entry)
            .and_then(|record| record.pending_backup.clone())
        else {
            continue;
        };
        let dest = agents_dir.join(&entry);
        let trash = agents_dir.join(&backup);
        if std::fs::rename(&dest, &trash).is_err() {
            entries.insert(entry, record);
            changed = true;
            continue;
        }
        // `trash` was proven pristine before the removal started; a failure there never
        // restores a half-deleted tree.
        match verify_pristine(&trash, &record) {
            CopyIntegrity::Pristine => {
                changed |= entries.remove(&entry).is_some();
                if remove_tree(&trash).is_ok() {
                    removed.push(dest);
                } else {
                    tracing::warn!(
                        target: "acp::skills",
                        "retired skill copy could not be removed; preserving it untracked: {entry}"
                    );
                }
            }
            displaced => {
                if std::fs::rename(&trash, &dest).is_ok() {
                    if displaced == CopyIntegrity::Unreadable {
                        entries.insert(entry, record);
                    } else {
                        entries.remove(&entry);
                    }
                    changed = true;
                }
            }
        }
    }
    if changed {
        let _ = write_entries(real_home, real_home, entries);
    }
    (removed, changed)
}

/// What became of one skill under the agent skills folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyOutcome {
    /// A link to `skills/<entry>` was made.
    Linked,
    /// A copy was published where nothing was tracked before.
    Copied,
    /// A tracked copy was replaced with the current source.
    Refreshed,
    /// The tracked copy already matches the source.
    Unchanged,
    /// Nothing was done; the reason says why the folder was left alone.
    Kept(String),
}

impl CopyOutcome {
    fn kept(reason: &str) -> Self {
        Self::Kept(reason.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Nothing is at the destination.
    Missing,
    /// A link to the source gives way to a copy.
    ReplaceLink,
    /// A tracked, still pristine copy is replaced.
    ReplaceCopy,
    /// The tracked copy already matches the source.
    Unchanged,
}

/// A destination inspected, with the copy to publish staged beside it (Orca
/// `PrepareManagedCopyResult`).
struct Prepared {
    mode: Mode,
    /// The live digest of the copy being replaced.
    live_digest: Option<String>,
    /// The staged tree and its digest, when one is to be published.
    staged: Option<(PathBuf, String)>,
}

fn map_source_failure(failure: TreeWalkFailure) -> CopyOutcome {
    match failure {
        TreeWalkFailure::Unreadable => CopyOutcome::kept("unreadable"),
        TreeWalkFailure::Limit => CopyOutcome::kept("limit-exceeded"),
        TreeWalkFailure::Invalid => CopyOutcome::kept("skipped"),
    }
}

/// Inspect one destination and stage a copy when needed, without touching
/// the manifest (Orca `prepareManagedSkillCopy`, without its stat caches).
/// A destination the user may own is never touched: only a copy this module
/// recorded, still pristine, is replaced.
fn prepare(
    real_home: &Path,
    agents_dir: &Path,
    source: &Path,
    dest: &Path,
    entry: &str,
    recorded: Option<&CopyEntry>,
    create_if_missing: bool,
) -> Result<Prepared, CopyOutcome> {
    if !agents_folder_intact(real_home, agents_dir) {
        return Err(CopyOutcome::kept("skills folder is not a real folder"));
    }
    let untracked = CopyOutcome::kept(if recorded.is_some() {
        "user-owned"
    } else {
        "skipped"
    });
    let mut live_digest = None;
    let mode = match inspect_path(dest) {
        PathState::Unreadable => return Err(CopyOutcome::kept("unreadable")),
        PathState::Missing => {
            if !create_if_missing {
                return Err(CopyOutcome::kept("missing"));
            }
            Mode::Missing
        }
        // An existing link to the source gives way to a copy; any other link is someone's.
        PathState::Present(meta) if meta.file_type().is_symlink() => {
            if !create_if_missing {
                return Err(untracked);
            }
            match std::fs::canonicalize(dest) {
                Ok(resolved) if resolved == source => Mode::ReplaceLink,
                _ => return Err(untracked),
            }
        }
        PathState::Present(meta) if meta.is_dir() => {
            let Some(record) = recorded else {
                return Err(CopyOutcome::kept("user-owned"));
            };
            if !is_real_contained_dir(dest, &meta) {
                return Err(CopyOutcome::kept("user-owned"));
            }
            let current = match digest_tree(dest, false, &SKILL_TREE_LIMITS) {
                // A user-added link makes the copy theirs.
                Err(TreeWalkFailure::Invalid) => return Err(CopyOutcome::kept("user-owned")),
                Err(failure) => return Err(map_source_failure(failure)),
                Ok(digest) => digest,
            };
            if !record.matches(&current.digest) {
                return Err(CopyOutcome::kept("user-owned"));
            }
            // An unreadable source never deletes its working copy; a source past the limits
            // leaves the copy as it is.
            let source_digest = match digest_tree(source, true, &SKILL_TREE_LIMITS) {
                Err(failure) => return Err(map_source_failure(failure)),
                Ok(digest) => digest,
            };
            if source_digest.digest == current.digest {
                return Ok(Prepared {
                    mode: Mode::Unchanged,
                    live_digest: None,
                    staged: None,
                });
            }
            live_digest = Some(current.digest);
            Mode::ReplaceCopy
        }
        PathState::Present(_) => return Err(untracked),
    };
    // Stage beside the destination, on its filesystem, under a name walkers skip.
    let staged = agents_dir.join(stage_name(entry));
    match copy_tree(source, &staged, &SKILL_TREE_LIMITS) {
        Ok(copied) => Ok(Prepared {
            mode,
            live_digest,
            staged: Some((staged, copied.digest)),
        }),
        Err(TreeWalkFailure::Limit) => Err(CopyOutcome::kept("limit-exceeded")),
        Err(_) => Err(CopyOutcome::kept("skipped")),
    }
}

/// Remove a link only when it still points exactly at `expected` (Orca
/// `removeVerifiedLink`); a link already gone counts as removed.
fn remove_verified_link(path: &Path, expected: &Path) -> bool {
    match inspect_path(path) {
        PathState::Present(meta) if meta.file_type().is_symlink() && links_to(path, expected) => {}
        PathState::Missing => return true,
        _ => return false,
    }
    std::fs::remove_file(path).is_ok()
}

/// Publish a staged copy with a write-ahead record and an atomic swap (Orca
/// `swapStagedSkillCopy`). `Err` leaves the staged tree for the caller to
/// remove and the manifest restored, unless a backup is still pending.
fn publish(
    real_home: &Path,
    agents_dir: &Path,
    entry: &str,
    source: &Path,
    dest: &Path,
    prepared: Prepared,
    recorded: Option<CopyEntry>,
    entries: &mut CopyEntries,
) -> Result<CopyOutcome, ()> {
    if prepared.mode == Mode::Unchanged {
        return Ok(CopyOutcome::Unchanged);
    }
    let Some((staged, digest)) = prepared.staged else {
        return Err(());
    };
    if prepared.mode == Mode::ReplaceCopy {
        // Displace the pristine copy to a backup the manifest names first, so a crash
        // between the two renames finds it again.
        let previous = recorded.clone().ok_or(())?;
        let live_digest = prepared
            .live_digest
            .clone()
            .unwrap_or_else(|| previous.digest.clone());
        let backup = backup_name(entry);
        let backup_path = agents_dir.join(&backup);
        entries.insert(
            entry.to_string(),
            CopyEntry {
                digest: digest.clone(),
                previous_digest: Some(live_digest.clone()),
                pending_backup: Some(backup),
            },
        );
        write_entries(real_home, real_home, entries).map_err(|_| {
            entries.insert(entry.to_string(), previous.clone());
        })?;
        if std::fs::rename(dest, &backup_path).is_err() {
            entries.insert(entry.to_string(), previous.clone());
            return Err(());
        }
        match verify_pristine(&backup_path, &previous) {
            CopyIntegrity::Pristine => {}
            displaced => {
                if std::fs::rename(&backup_path, dest).is_ok() {
                    if displaced == CopyIntegrity::Unreadable {
                        entries.insert(entry.to_string(), previous.clone());
                    } else {
                        entries.remove(entry);
                    }
                }
                return Err(());
            }
        }
        if std::fs::rename(&staged, dest).is_err() {
            if std::fs::rename(&backup_path, dest).is_ok() {
                entries.insert(entry.to_string(), previous);
            }
            return Err(());
        }
        // Re-verify right before retirement, so a late save through an open handle is never deleted.
        if verify_pristine(
            &backup_path,
            &CopyEntry {
                digest: live_digest,
                ..CopyEntry::default()
            },
        ) == CopyIntegrity::Pristine
            && remove_tree(&backup_path).is_err()
        {
            tracing::warn!(
                target: "acp::skills",
                "displaced skill copy backup could not be retired; preserving it untracked: {entry}"
            );
        }
        entries.insert(
            entry.to_string(),
            CopyEntry {
                digest,
                ..CopyEntry::default()
            },
        );
        return Ok(CopyOutcome::Refreshed);
    }
    if prepared.mode == Mode::ReplaceLink && !remove_verified_link(dest, source) {
        return Err(());
    }
    if std::fs::rename(&staged, dest).is_err() {
        return Err(());
    }
    entries.insert(
        entry.to_string(),
        CopyEntry {
            digest,
            ..CopyEntry::default()
        },
    );
    Ok(if prepared.mode == Mode::ReplaceLink {
        CopyOutcome::Refreshed
    } else {
        CopyOutcome::Copied
    })
}

/// Bring `.agents/skills` in step with the home's own skills (Orca
/// `syncManagedAgentSkillsFolder`): a link per skill unless the folder holds
/// copies; with copies, each destination is inspected, staged and published
/// with a write-ahead record. `entries` is the manifest as read, updated in
/// place. Answers each skill's outcome, and whether the manifest needs
/// writing.
pub fn sync_agent_skills_folder(
    real_home: &Path,
    agents_dir: &Path,
    skills: &[OwnSkill],
    entries: &mut CopyEntries,
    copy_folder: bool,
    create_link: &dyn Fn(&Path, &Path, &str) -> bool,
) -> (Vec<(String, CopyOutcome)>, bool) {
    let mut outcomes: Vec<(String, CopyOutcome)> = Vec::new();
    let mut manifest_dirty = false;
    let mut missing_links: Vec<(PathBuf, PathBuf, String)> = Vec::new();
    for skill in skills {
        let source = real_home.join("skills").join(&skill.entry);
        let target = agents_dir.join(&skill.entry);
        let recorded = entries.get(&skill.entry).cloned();
        if recorded
            .as_ref()
            .is_some_and(|record| record.pending_backup.is_some())
        {
            outcomes.push((
                skill.entry.clone(),
                CopyOutcome::kept("replacement in flight"),
            ));
            continue;
        }
        if !copy_folder && recorded.is_none() {
            outcomes.push((
                skill.entry.clone(),
                if create_link(&source, &target, &skill.entry) {
                    CopyOutcome::Linked
                } else {
                    CopyOutcome::kept("link not made")
                },
            ));
            continue;
        }
        let prepared = prepare(
            real_home,
            agents_dir,
            &source,
            &target,
            &skill.entry,
            recorded.as_ref(),
            copy_folder,
        );
        let prepared = match prepared {
            // The source is gone: tracking is dropped and, once everything else is placed, a link
            // may take the copy's place.
            Err(CopyOutcome::Kept(reason)) if reason == "missing" => {
                manifest_dirty |= entries.remove(&skill.entry).is_some();
                missing_links.push((source, target, skill.entry.clone()));
                continue;
            }
            // A copy the user made their own is no longer tracked.
            Err(CopyOutcome::Kept(reason)) if reason == "user-owned" => {
                manifest_dirty |= entries.remove(&skill.entry).is_some();
                outcomes.push((skill.entry.clone(), CopyOutcome::kept("user-owned")));
                continue;
            }
            Err(outcome) => {
                outcomes.push((skill.entry.clone(), outcome));
                continue;
            }
            Ok(prepared) => prepared,
        };
        let staged = prepared.staged.as_ref().map(|(path, _)| path.clone());
        let outcome = publish(
            real_home,
            agents_dir,
            &skill.entry,
            &source,
            &target,
            prepared,
            recorded,
            entries,
        );
        let outcome = match outcome {
            Ok(outcome) => outcome,
            // Whatever stopped the swap, its staged tree goes.
            Err(()) => {
                if let Some(staged) = staged {
                    let _ = remove_tree(&staged);
                }
                CopyOutcome::kept("not published")
            }
        };
        manifest_dirty |= outcome != CopyOutcome::Unchanged;
        outcomes.push((skill.entry.clone(), outcome));
    }
    for (source, target, entry) in missing_links {
        let linked = create_link(&source, &target, &entry);
        outcomes.push((
            entry,
            if linked {
                CopyOutcome::Linked
            } else {
                CopyOutcome::kept("link not made")
            },
        ));
    }
    (outcomes, manifest_dirty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn manifest_reads_only_what_it_wrote_and_refuses_the_rest() {
        let base = tempfile::tempdir().unwrap();
        let home = base.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(read_entries(&home, &home), Ok(CopyEntries::new()));
        let entries = BTreeMap::from([
            (
                "triage".to_string(),
                CopyEntry {
                    digest: "a".repeat(64),
                    ..CopyEntry::default()
                },
            ),
            (
                "notes".to_string(),
                CopyEntry {
                    digest: "b".repeat(64),
                    previous_digest: Some("c".repeat(64)),
                    pending_backup: Some(format!(".notes{BACKUP_MARKER}1-ab-cd")),
                },
            ),
        ]);
        write_entries(&home, &home, &entries).unwrap();
        let path = home.join(COPIES_MANIFEST_DIR).join(COPIES_MANIFEST_FILE);
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            raw.starts_with("{\n  \"version\": 1,\n  \"entries\": {\n    \"notes\""),
            "{raw}"
        );
        assert_eq!(read_entries(&home, &home), Ok(entries.clone()));
        // An empty map removes the file.
        write_entries(&home, &home, &CopyEntries::new()).unwrap();
        assert!(!path.exists());

        for (text, expected) in [
            ("{\"version\": 2, \"entries\": {}}", Err(())),
            ("{\"version\": 1, \"entries\": []}", Err(())),
            ("not json", Err(())),
            (
                "{\"version\": 1, \"entries\": {\"../../keep\": {\"digest\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}, \"plain\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\", \"bad\": {\"digest\": \"zz\"}, \"badbackup\": {\"digest\": \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\", \"pending_backup\": \"../../x\"}}}",
                Ok([(
                    "plain".to_string(),
                    CopyEntry {
                        digest: "a".repeat(64),
                        ..CopyEntry::default()
                    },
                )]
                .into_iter()
                .collect()),
            ),
        ] {
            write(&path, text);
            assert_eq!(read_entries(&home, &home), expected, "{text}");
        }
        // A manifest folder that is a plain file is unreadable, and cannot be written.
        let other = base.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        write(&other.join(COPIES_MANIFEST_DIR), "not a dir");
        assert_eq!(read_entries(&other, &other), Err(()));
        assert!(write_entries(&other, &other, &entries).is_err());
        assert!(write_entries(&other, &other, &CopyEntries::new()).is_ok());
        assert!(
            CopyEntry {
                digest: "a".repeat(64),
                previous_digest: Some("b".repeat(64)),
                ..CopyEntry::default()
            }
            .matches(&"b".repeat(64))
        );
        assert!(
            !CopyEntry {
                digest: "a".repeat(64),
                ..CopyEntry::default()
            }
            .matches(&"b".repeat(64))
        );
        assert!(is_valid_backup_name(
            &format!(".Triage{BACKUP_MARKER}12-uuid"),
            "triage"
        ));
        assert!(!is_valid_backup_name(
            &format!(".x{BACKUP_MARKER}12-uuid"),
            "triage"
        ));
        assert!(!is_valid_backup_name(
            &format!(".triage{BACKUP_MARKER}ab-uuid"),
            "triage"
        ));
        assert!(stage_name("x").starts_with(&format!(".x{STAGE_MARKER}")));
        assert!(backup_name("x").starts_with(&format!(".x{BACKUP_MARKER}")));
    }
}
