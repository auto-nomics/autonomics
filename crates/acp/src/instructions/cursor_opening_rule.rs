//! Cursor's opening rule. Cursor's ACP server takes no system prompt, `_meta` or plugin rules; it
//! reads the folder's `.cursor/rules` once per process, at its first `session/new` or
//! `session/load`, and keeps them for that process only (read from the 2026.09.28 bundle). So the
//! rule exists only while a session opens, and every open places it. Ports Orca's
//! `src/main/cursor/cursor-opening-rule.ts` (`placeCursorOpeningRule`).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use super::fs_util::{
    create_dir_all, is_definitive_absence, read_bytes, read_dir_names, remove_force, sha256_hex,
    storage_error, write_private_exclusive,
};
use crate::error::Result;

const OWN_RULE_PREFIX: &str = "autonomics-standing-instructions-";
const OWN_RULE_SUFFIX: &str = ".mdc";

/// Another process may be mid-open in this folder; only a rule older than any open is a leftover.
const LEFTOVER_AGE: Duration = Duration::from_secs(10 * 60);

/// Opens in one folder wait for each other, so a session never reads another's rule (Orca's
/// `opening` map, keyed by the folder's real path).
fn opening_locks() -> &'static Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>> {
    static OPENING: OnceLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> = OnceLock::new();
    OPENING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_openings() -> MutexGuard<'static, HashMap<PathBuf, Arc<AsyncMutex<()>>>> {
    opening_locks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

async fn acquire_opening(key: &Path) -> (Arc<AsyncMutex<()>>, OwnedMutexGuard<()>) {
    let lock = {
        let mut locks = lock_openings();
        Arc::clone(locks.entry(key.to_path_buf()).or_default())
    };
    let held = lock.clone().lock_owned().await;
    (lock, held)
}

/// Orca `releaseFolder`: forgets the folder's lock once nobody holds it or waits for it.
fn release_opening(key: &Path, lock: &Arc<AsyncMutex<()>>) {
    let mut locks = lock_openings();
    if Arc::strong_count(lock) == 2 && lock.try_lock().is_ok() {
        locks.remove(key);
    }
}

/// Ports Orca `exists`: what is not a definitive absence counts as there, so a folder that cannot
/// be read is never taken down afterwards.
fn exists(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(error) => !is_definitive_absence(&error),
    }
}

/// The hash in a rule's name. Each launch writes its own file named after a hash of its bytes,
/// so a crashed launch's rule is provably Autonomics's only while its bytes are untouched; an
/// edited one is the user's
/// (`^autonomics-standing-instructions-([0-9a-f]{32})-[0-9a-f-]{36}\.mdc$`).
fn own_rule_hash(name: &str) -> Option<&str> {
    let rest = name
        .strip_prefix(OWN_RULE_PREFIX)?
        .strip_suffix(OWN_RULE_SUFFIX)?;
    let (hash, id) = rest.split_once('-')?;
    let hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    (hash.len() == 32
        && hash.bytes().all(hex)
        && id.len() == 36
        && id.bytes().all(|byte| hex(byte) || byte == b'-'))
    .then_some(hash)
}

/// Ports Orca `removeIfUnchanged`: removes `file` only while it is a plain file holding exactly
/// the bytes Autonomics wrote.
fn remove_if_unchanged(file: &Path, is_unchanged: impl Fn(&[u8]) -> bool) {
    let Ok(info) = std::fs::symlink_metadata(file) else {
        return;
    };
    if !info.is_file() {
        return;
    }
    let Ok(bytes) = read_bytes(file) else {
        return;
    };
    if is_unchanged(&bytes) {
        let _ = remove_force(file);
    }
}

/// Ports Orca `sweepLeftoverRules`: rules a crashed open left behind; every open of the folder
/// in this process holds the lock.
fn sweep_leftover_rules(rules_dir: &Path) {
    for name in read_dir_names(rules_dir).unwrap_or_default() {
        let name = name.to_string_lossy();
        let Some(hash) = own_rule_hash(&name) else {
            continue;
        };
        let file = rules_dir.join(&*name);
        let Ok(info) = std::fs::symlink_metadata(&file) else {
            continue;
        };
        let age = info
            .modified()
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .unwrap_or_default();
        if age < LEFTOVER_AGE {
            continue;
        }
        remove_if_unchanged(&file, |bytes| sha256_hex(bytes).get(..32) == Some(hash));
    }
}

/// The rule as Cursor reads it (Orca's `bytes`): front matter that applies it to every request,
/// then the text.
fn rule_bytes(text: &str) -> Vec<u8> {
    format!(
        "---\ndescription: Autonomics standing instructions for this chat\nalwaysApply: true\n---\n{text}\n"
    )
    .into_bytes()
}

/// A session open's rule, and what removes it again with [`OpeningRuleGuard::undo`]: the rule
/// file, and any folder this launch made for it.
#[derive(Debug)]
pub struct OpeningRuleGuard {
    /// The rule placed: `cwd/.cursor/rules/autonomics-standing-instructions-<hash of its
    /// bytes>-<uuid>.mdc`.
    pub path: PathBuf,
    /// The folder this opening holds.
    key: PathBuf,
    /// Folders this launch made, outermost first.
    made: Vec<PathBuf>,
    /// The rule as written: the undo removes the file only while it still holds them.
    bytes: Vec<u8>,
    /// Holds this folder's opening until the undo.
    opening: Option<OwnedMutexGuard<()>>,
    lock: Arc<AsyncMutex<()>>,
}

impl OpeningRuleGuard {
    /// Removes the rule, along with any folder this launch made. A user who edited the rule
    /// while the session opened keeps their edit, and a folder that gained the user's own files
    /// stays. Nothing here fails: a failed undo never fails the open.
    pub async fn undo(mut self) {
        // A user who edited the rule while the session opened keeps their edit.
        let bytes = self.bytes.as_slice();
        remove_if_unchanged(&self.path, |current| current == bytes);
        // Innermost first; a folder that gained the user's own files stays.
        for dir in self.made.iter().rev() {
            let _ = std::fs::remove_dir(dir);
        }
        self.opening.take();
        release_opening(&self.key, &self.lock);
    }
}

/// Writes `text` as an always-applied rule in `cwd`'s `.cursor/rules`, and returns what removes
/// it, along with any folder it made. Ports Orca `placeCursorOpeningRule`. Exclusive: nothing the
/// user has is overwritten, and a folder that cannot take the rule is an error, so a session that
/// needs its instructions never opens without them.
pub async fn cursor_opening_rule(cwd: &Path, text: &str) -> Result<OpeningRuleGuard> {
    let key = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let (lock, held) = acquire_opening(&key).await;
    let cursor_dir = cwd.join(".cursor");
    let rules_dir = cursor_dir.join("rules");
    let bytes = rule_bytes(text);
    let path = rules_dir.join(format!(
        "{OWN_RULE_PREFIX}{}-{}{OWN_RULE_SUFFIX}",
        sha256_hex(&bytes).get(..32).unwrap_or_default(),
        uuid::Uuid::new_v4()
    ));
    match place(&cursor_dir, &rules_dir, &path, &bytes).await {
        Ok(made) => Ok(OpeningRuleGuard {
            path,
            key,
            made,
            bytes,
            opening: Some(held),
            lock,
        }),
        Err(error) => {
            drop(held);
            release_opening(&key, &lock);
            Err(error)
        }
    }
}

async fn place(
    cursor_dir: &Path,
    rules_dir: &Path,
    path: &Path,
    bytes: &[u8],
) -> Result<Vec<PathBuf>> {
    let mut made = Vec::new();
    if !exists(cursor_dir) {
        made.push(cursor_dir.to_path_buf());
    }
    if !exists(rules_dir) {
        made.push(rules_dir.to_path_buf());
    }
    let made_for_failure = made.clone();
    let (rules_dir, path, bytes) = (rules_dir.to_path_buf(), path.to_path_buf(), bytes.to_vec());
    let failure_path = path.clone();
    let placed: io::Result<Vec<PathBuf>> = tokio::task::spawn_blocking(move || {
        create_dir_all(&rules_dir)?;
        sweep_leftover_rules(&rules_dir);
        // Exclusive: never replaces a file, so nothing the user has is overwritten.
        write_private_exclusive(&path, &bytes)?;
        Ok(made)
    })
    .await
    .map_err(|error| storage_error(std::io::Error::other(error), &failure_path))?;
    match placed {
        Ok(made) => Ok(made),
        Err(error) => {
            // Unless the exclusive create found a file there, the name is this launch's alone.
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                let _ = remove_force(&failure_path);
            }
            for dir in made_for_failure.iter().rev() {
                let _ = std::fs::remove_dir(dir);
            }
            Err(storage_error(error, &failure_path))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const TEXT: &str = "Standing instructions for this chat";
    const RULE: &str = "---\ndescription: Autonomics standing instructions for this chat\nalwaysApply: true\n---\nStanding instructions for this chat\n";

    fn mode_of(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names_of(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = read_dir_names(path)
            .unwrap_or_default()
            .into_iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn rules(cwd: &Path) -> Vec<(String, String)> {
        let rules_dir = cwd.join(".cursor").join("rules");
        names_of(&rules_dir)
            .into_iter()
            .map(|name| {
                let text = std::fs::read_to_string(rules_dir.join(&name)).unwrap_or_default();
                (name, text)
            })
            .collect()
    }

    /// A leftover of a crashed open: a rule of `text`, last written `age` ago.
    fn leftover(rules_dir: &Path, text: &str, age: Duration) -> PathBuf {
        let bytes = rule_bytes(text);
        let path = rules_dir.join(format!(
            "{OWN_RULE_PREFIX}{}-{}{OWN_RULE_SUFFIX}",
            &sha256_hex(&bytes)[..32],
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        drop(file);
        path
    }

    #[test]
    fn own_rule_names_carry_the_hash_of_their_bytes() {
        let hash = &sha256_hex(&rule_bytes(TEXT))[..32];
        let name = format!(
            "{OWN_RULE_PREFIX}{hash}-{}{OWN_RULE_SUFFIX}",
            uuid::Uuid::new_v4()
        );
        assert_eq!(own_rule_hash(&name), Some(hash));
        // Orca's older fixed name, a truncated suffix, and an uppercase hash are not Autonomics's.
        assert_eq!(own_rule_hash("orca-standing-instructions.mdc"), None);
        assert_eq!(
            own_rule_hash(&format!(
                "{OWN_RULE_PREFIX}{hash}-{}md",
                uuid::Uuid::new_v4()
            )),
            None
        );
        assert_eq!(
            own_rule_hash(&format!(
                "{OWN_RULE_PREFIX}{}-{}{OWN_RULE_SUFFIX}",
                hash.to_uppercase(),
                uuid::Uuid::new_v4()
            )),
            None
        );
        assert_eq!(own_rule_hash("user.mdc"), None);
        assert_eq!(rule_bytes(TEXT), RULE.as_bytes().to_vec());
    }

    #[tokio::test]
    async fn the_rule_is_placed_for_the_open_and_removed_afterwards() {
        let dir = tempfile::tempdir().unwrap();
        let guard = cursor_opening_rule(dir.path(), TEXT).await.unwrap();
        // The folders it needed were made.
        assert_eq!(
            guard.made,
            vec![dir.path().join(".cursor"), dir.path().join(".cursor/rules")]
        );
        assert_eq!(
            guard.path.parent(),
            Some(dir.path().join(".cursor/rules").as_path())
        );
        assert_eq!(std::fs::read_to_string(&guard.path).unwrap(), RULE);
        assert_eq!(mode_of(&guard.path), 0o600);
        assert_eq!(
            rules(dir.path()),
            vec![(
                guard
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                RULE.to_string()
            )]
        );
        guard.undo().await;
        // Along with any folder it made.
        assert!(dir.path().join(".cursor").symlink_metadata().is_err());
        assert!(names_of(dir.path()).is_empty());
        // The folder's opening went with it.
        assert!(
            lock_openings()
                .get(&std::fs::canonicalize(dir.path()).unwrap())
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_users_rule_file_is_never_replaced_and_their_folders_stay() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".cursor").join("rules")).unwrap();
        std::fs::write(
            dir.path().join(".cursor").join("rules").join("user.mdc"),
            "---\nalwaysApply: true\n---\nuser rule\n",
        )
        .unwrap();
        let guard = cursor_opening_rule(dir.path(), TEXT).await.unwrap();
        // Nothing was made, and the user's rule is beside Autonomics's.
        assert!(guard.made.is_empty());
        let mut seen = rules(dir.path());
        assert_eq!(seen.len(), 2);
        let own_name = guard
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let at = seen.iter().position(|(name, _)| *name == own_name).unwrap();
        let own = seen.remove(at);
        assert_eq!(own.0, guard.path.file_name().unwrap().to_string_lossy());
        assert_eq!(own.1, RULE);
        assert_eq!(
            seen,
            vec![(
                "user.mdc".to_string(),
                "---\nalwaysApply: true\n---\nuser rule\n".to_string()
            )]
        );
        guard.undo().await;
        // Only Autonomics's rule went.
        assert_eq!(
            rules(dir.path()),
            vec![(
                "user.mdc".to_string(),
                "---\nalwaysApply: true\n---\nuser rule\n".to_string()
            )]
        );
        assert!(dir.path().join(".cursor/rules").is_dir());
    }

    #[tokio::test]
    async fn a_folder_that_gained_the_users_files_stays_and_an_edit_is_theirs() {
        let dir = tempfile::tempdir().unwrap();
        let guard = cursor_opening_rule(dir.path(), TEXT).await.unwrap();
        std::fs::write(dir.path().join(".cursor").join("user.json"), "{}").unwrap();
        std::fs::write(guard.path.parent().unwrap().join("user.mdc"), "mine").unwrap();
        std::fs::write(&guard.path, "---\nalwaysApply: true\n---\nmy edit\n").unwrap();
        let rule = guard.path.clone();
        guard.undo().await;
        assert!(dir.path().join(".cursor/user.json").is_file());
        assert!(dir.path().join(".cursor/rules/user.mdc").is_file());
        assert_eq!(
            std::fs::read_to_string(&rule).unwrap(),
            "---\nalwaysApply: true\n---\nmy edit\n"
        );
    }

    #[tokio::test]
    async fn opens_in_one_folder_wait_for_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let first = cursor_opening_rule(dir.path(), TEXT).await.unwrap();
        let cwd = dir.path().to_path_buf();
        let second =
            tokio::spawn(async move { cursor_opening_rule(&cwd, "second").await.unwrap() });
        tokio::time::sleep(Duration::from_millis(50)).await;
        // The second open waits: only the first rule is in the folder.
        assert_eq!(rules(dir.path()).len(), 1);
        assert!(!second.is_finished());
        first.undo().await;
        let second = second.await.unwrap();
        let seen = rules(dir.path());
        assert_eq!(seen.len(), 1);
        assert!(seen[0].1.contains("second"));
        second.undo().await;
        assert!(rules(dir.path()).is_empty());
        assert!(
            lock_openings()
                .get(&std::fs::canonicalize(dir.path()).unwrap())
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_folder_that_cannot_take_the_rule_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".cursor"), "not-a-directory").unwrap();
        let error = cursor_opening_rule(dir.path(), TEXT).await.unwrap_err();
        assert!(
            matches!(error, crate::error::AcpError::Storage(_)),
            "{error:?}"
        );
        // Nothing was changed, and the folder's opening was let go.
        assert_eq!(names_of(dir.path()), vec![".cursor".to_string()]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".cursor")).unwrap(),
            "not-a-directory"
        );
        assert!(
            lock_openings()
                .get(&std::fs::canonicalize(dir.path()).unwrap())
                .is_none()
        );
        // Another folder opens meanwhile.
        let other = tempfile::tempdir().unwrap();
        cursor_opening_rule(other.path(), TEXT)
            .await
            .unwrap()
            .undo()
            .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_crashed_opens_old_rule_is_swept_and_what_is_not_provably_ours_stays() {
        let dir = tempfile::tempdir().unwrap();
        let rules_dir = dir.path().join(".cursor").join("rules");
        std::fs::create_dir_all(&rules_dir).unwrap();
        let old = leftover(
            &rules_dir,
            "a crashed open's text",
            Duration::from_secs(11 * 60),
        );
        let recent = leftover(
            &rules_dir,
            "another open's text",
            Duration::from_secs(9 * 60),
        );
        let edited = leftover(&rules_dir, "edited since", Duration::from_secs(11 * 60));
        std::fs::write(&edited, "the user's edit").unwrap();
        let user = rules_dir.join("user.mdc");
        std::fs::write(&user, rule_bytes("a crashed open's text")).unwrap();
        let foreign = rules_dir.join("orca-standing-instructions.mdc");
        std::fs::write(&foreign, "older launch").unwrap();

        let guard = cursor_opening_rule(dir.path(), TEXT).await.unwrap();
        let names = names_of(&rules_dir);
        assert!(
            !names.contains(&old.file_name().unwrap().to_string_lossy().into_owned()),
            "{names:?}"
        );
        // A recent one may be another process's open; an edited one is the user's; so are a
        // user's own file and the fixed name older launches wrote, whose author is unknowable.
        assert!(recent.exists());
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), "the user's edit");
        assert!(user.exists() && foreign.exists());
        assert_eq!(names.len(), 5);
        guard.undo().await;
        assert_eq!(names_of(&rules_dir).len(), 4);
    }

    #[tokio::test]
    async fn a_missing_folder_is_made_and_a_linked_one_follows_its_target() {
        let real = tempfile::tempdir().unwrap();
        let link = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(real.path(), link.path().join("project")).unwrap();
        let cwd = link.path().join("project");
        // The opening is keyed by the folder's real path, so both names share one opening.
        let key = std::fs::canonicalize(&cwd).unwrap();
        assert_ne!(key, cwd);
        let guard = cursor_opening_rule(&cwd, TEXT).await.unwrap();
        assert!(real.path().join(".cursor/rules").is_dir());
        assert_eq!(names_of(&key.join(".cursor/rules")).len(), 1);
        assert!(lock_openings().contains_key(&key));
        guard.undo().await;
        assert!(names_of(real.path()).is_empty());
        assert!(lock_openings().get(&key).is_none());
    }
}
