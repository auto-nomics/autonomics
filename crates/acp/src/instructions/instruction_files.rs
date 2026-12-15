//! Instruction files and folders, and the once-per-run clearing of an earlier run's leftovers.
//! Ports the file helpers of Orca's `src/main/acp/launch/acp-instructions.ts`
//! (`writeAcpInstructionsFile`, `writeAcpInstructionsFolder`, `makeAcpInstructionsFolder`,
//! `replaceFile`, `removeTreeKeepingLinkTargets`) and all of
//! `src/main/acp/launch/acp-instructions-earlier-runs.ts` (`clearEarlierRunsOnce`).

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, MutexGuard, OnceLock};

use tokio::sync::watch;

use super::fs_util::{
    create_private_dir_all, is_definitive_absence, read_dir_names, remove_recursive_force,
    sha256_hex, staged_path, storage_error, write_private,
};
use crate::error::Result;

/// Removals run this many at a time, so a large leftover folder doesn't hold the launch long.
const REMOVE_BATCH: usize = 16;

/// How long a test holds a removal, to catch a launch in the middle of it.
#[cfg(test)]
static SWEEP_DELAY_MS: AtomicU64 = AtomicU64::new(0);

/// Orca `nativeChatScratchFolderName`
/// (`src/main/native-chat/conversation-files/native-chat-scratch-folder.ts`): hash arbitrary
/// session IDs into one safe path segment.
pub fn session_file_name(session_id: &str) -> String {
    sha256_hex(session_id.as_bytes())[..32].to_owned()
}

/// Removes a tree, unlinking links and junctions rather than descending into them (Orca #1083).
///
/// Ports Orca `removeTreeKeepingLinkTargets`. A path that cannot be read is left as it is, and
/// nothing is reported: it only ever clears what a launch of this host wrote.
pub async fn remove_tree_keeping_link_targets(path: &Path) {
    let path = path.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || remove_tree_keeping_link_targets_sync(&path)).await;
}

fn remove_tree_keeping_link_targets_sync(path: &Path) {
    let Ok(stats) = std::fs::symlink_metadata(path) else {
        return;
    };
    if stats.file_type().is_symlink() || !stats.is_dir() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let names = read_dir_names(path).unwrap_or_default();
    for name in names {
        remove_tree_keeping_link_targets_sync(&path.join(name));
    }
    let _ = std::fs::remove_dir(path);
}

/// Ports Orca `replaceFile`: replaced whole, so a running child of the same chat never reads a
/// half-written file.
fn replace_file(path: &Path, content: &[u8]) -> io::Result<()> {
    let staged = staged_path(path);
    write_private(&staged, content)?;
    match std::fs::rename(&staged, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&staged);
            Err(error)
        }
    }
}

/// The three writers a channel's launch is given (Orca `AcpInstructionsLaunchInput`): a file of
/// the text, a file inside a folder of the chat's own, and a new empty folder.
pub struct InstructionFiles<'a> {
    data_dir: &'a Path,
    session_id: &'a str,
}

impl<'a> InstructionFiles<'a> {
    pub fn new(data_dir: &'a Path, session_id: &'a str) -> Self {
        Self {
            data_dir,
            session_id,
        }
    }

    /// Writes the text to a file only this host's user can read, and returns its path.
    pub async fn file(&self, text: &str) -> Result<PathBuf> {
        write_instructions_file(self.data_dir, self.session_id, text).await
    }

    /// Writes `content` at `path` inside a folder of this chat's own that only this host's user
    /// can read, and returns the folder.
    pub async fn folder(&self, path: &str, content: &str) -> Result<PathBuf> {
        write_instructions_folder(self.data_dir, self.session_id, path, content).await
    }

    /// Makes a new, empty folder only this host's user can read, for this launch.
    pub async fn empty_folder(&self) -> Result<PathBuf> {
        make_instructions_folder(self.data_dir, self.session_id).await
    }
}

/// Orca `instructionsRoot`: the root every chat's file lives under, cleared of an earlier run's
/// leftovers first.
async fn instructions_root(data_dir: &Path, session_id: &str) -> Result<PathBuf> {
    let root = data_dir.join("acp-instructions");
    clear_earlier_runs_once(&root, session_id, Remover::Recursive, None).await;
    create_private_dir_all(&root).map_err(|error| storage_error(error, &root))?;
    Ok(root)
}

/// One file per chat, rewritten at each launch: `<data_dir>/acp-instructions/<session file
/// name>.md`. Ports Orca `writeAcpInstructionsFile`.
pub async fn write_instructions_file(
    data_dir: &Path,
    session_id: &str,
    text: &str,
) -> Result<PathBuf> {
    let root = instructions_root(data_dir, session_id).await?;
    let path = root.join(format!("{}.md", session_file_name(session_id)));
    replace_file(&path, text.as_bytes()).map_err(|error| storage_error(error, &path))?;
    Ok(path)
}

/// One folder per chat, its file rewritten at each launch; returns the folder. Ports Orca
/// `writeAcpInstructionsFolder`.
pub async fn write_instructions_folder(
    data_dir: &Path,
    session_id: &str,
    path: &str,
    content: &str,
) -> Result<PathBuf> {
    let dir = instructions_root(data_dir, session_id)
        .await?
        .join(session_file_name(session_id));
    let target = dir.join(path);
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        create_private_dir_all(parent).map_err(|error| storage_error(error, parent))?;
    }
    replace_file(&target, content.as_bytes()).map_err(|error| storage_error(error, &target))?;
    Ok(dir)
}

/// A new folder per launch, so a child still running from an earlier one keeps reading its own:
/// `<data_dir>/acp-instructions-folders/<session file name>-<uuid>`. Folders may link into the
/// user's files, so clearing never follows a link (#1083). Ports Orca `makeAcpInstructionsFolder`.
pub async fn make_instructions_folder(data_dir: &Path, session_id: &str) -> Result<PathBuf> {
    let root = data_dir.join("acp-instructions-folders");
    let name = format!("{}-{}", session_file_name(session_id), uuid::Uuid::new_v4());
    clear_earlier_runs_once(
        &root,
        session_id,
        Remover::KeepingLinkTargets,
        Some(OsStr::new(&name)),
    )
    .await;
    let path = root.join(&name);
    create_private_dir_all(&path).map_err(|error| storage_error(error, &path))?;
    Ok(path)
}

/// How the sweep takes an entry out.
#[derive(Clone, Copy)]
enum Remover {
    /// `rm(path, { recursive: true, force: true })`, for the root that holds plain files.
    Recursive,
    /// `removeTreeKeepingLinkTargets`, for the root whose folders may hold links.
    KeepingLinkTargets,
}

impl Remover {
    fn run(self, path: &Path) {
        match self {
            Self::Recursive => {
                let _ = remove_recursive_force(path);
            }
            Self::KeepingLinkTargets => remove_tree_keeping_link_targets_sync(path),
        }
    }
}

/// Per root, until its clear runs: what this run wrote, and the removals under way.
#[derive(Default)]
struct Sweep {
    /// Chats this run wrote instructions for, by folder name.
    launched: HashSet<String>,
    /// Per-launch folders this run made, by name.
    made_this_run: HashSet<OsString>,
    /// The clear ran this run.
    cleared: bool,
    /// A clear is in flight.
    clearing: bool,
    /// Per chat (folder name): removals of that chat's entries in flight.
    removing: HashMap<String, Removing>,
}

/// A chat's removals under way, with the count a launch of that chat waits on.
struct Removing {
    count: usize,
    count_tx: watch::Sender<usize>,
}

fn sweeps() -> &'static Mutex<HashMap<PathBuf, Sweep>> {
    static SWEEPS: OnceLock<Mutex<HashMap<PathBuf, Sweep>>> = OnceLock::new();
    SWEEPS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_sweeps() -> MutexGuard<'static, HashMap<PathBuf, Sweep>> {
    sweeps()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A launch never waits for the clear: it names its chat (and the per-launch folder it will
/// make) first, which keeps them. It waits only for removals of its chat's entries already under
/// way. A clear that could not run is tried again by a later launch. Ports Orca
/// `clearEarlierRunsOnce`.
async fn clear_earlier_runs_once(
    root: &Path,
    session_id: &str,
    remove: Remover,
    folder: Option<&OsStr>,
) {
    let chat = session_file_name(session_id);
    let in_flight = {
        let mut sweeps = lock_sweeps();
        let sweep = sweeps.entry(root.to_path_buf()).or_default();
        // Even after the clear: a removal it started may still be under way.
        let in_flight = sweep
            .removing
            .get(&chat)
            .map(|removing| removing.count_tx.subscribe());
        if !sweep.cleared {
            sweep.launched.insert(chat.clone());
            if let Some(folder) = folder {
                sweep.made_this_run.insert(folder.to_os_string());
            }
            if !sweep.clearing {
                sweep.clearing = true;
                tokio::spawn(clear_earlier_runs(root.to_path_buf(), remove));
            }
        }
        in_flight
    };
    if let Some(mut count) = in_flight {
        while *count.borrow_and_update() > 0 {
            if count.changed().await.is_err() {
                break;
            }
        }
    }
}

/// The clear of one root (Orca's `clearEarlierRuns(root, remove)` with the bookkeeping in its
/// `.then`). Its hold on the books is let go when this future ends or is dropped,
/// so a clear that never completes — a runtime torn down around it — leaves a later launch able
/// to try again, rather than one that never clears or a launch that waits forever.
async fn clear_earlier_runs(root: PathBuf, remove: Remover) {
    struct Hold {
        root: PathBuf,
        /// What the clear came to; `None` while it runs or when it was dropped.
        done: Option<bool>,
    }
    impl Drop for Hold {
        fn drop(&mut self) {
            let mut sweeps = lock_sweeps();
            if let Some(sweep) = sweeps.get_mut(&self.root) {
                sweep.clearing = false;
                if self.done == Some(true) {
                    sweep.cleared = true;
                    sweep.launched.clear();
                    sweep.made_this_run.clear();
                }
            }
        }
    }
    let mut hold = Hold { root, done: None };
    let done = sweep_earlier_runs(&hold.root, remove).await;
    hold.done = Some(done);
}

/// An earlier run's leftovers go, except what this run wrote. One host holds a profile. Ports
/// Orca `clearEarlierRuns`; false when the root could not be read, so a later launch tries again.
///
/// Orca also asks its session record store which chats have a relayed run that may still be going
/// and keeps every folder of those (`liveRelayedChats`). This crate has no relayed runs — one
/// daemon on the host owns the profile — so no chat is ever live, and every per-launch folder an
/// earlier run made goes, this run's chats' included.
async fn sweep_earlier_runs(root: &Path, remove: Remover) -> bool {
    let listed: Vec<OsString> = match read_dir_names(root) {
        Ok(names) => names,
        // An unreadable root names no chats, so none could be asked about: a later launch tries again.
        Err(error) if is_definitive_absence(&error) => Vec::new(),
        Err(_) => return false,
    };
    let length = session_file_name("").len();
    // Of this run's chats (a fork shares its chat's name, so one may run several agents) only
    // per-launch folders an earlier run made go.
    let (older, gone) = {
        let sweeps = lock_sweeps();
        let Some(sweep) = sweeps.get(root) else {
            return false;
        };
        // Read live: a launch that didn't wait for this names its chat before writing its folder.
        let kept_by = |name: &OsStr| owned_by(name, length, |chat| sweep.launched.contains(chat));
        let older: HashSet<OsString> = listed
            .iter()
            .filter(|name| {
                kept_by(name)
                    && byte_at(name, length) == Some(b'-')
                    && !sweep.made_this_run.contains(*name)
            })
            .cloned()
            .collect();
        let gone: Vec<OsString> = listed
            .iter()
            .filter(|name| !kept_by(name))
            .cloned()
            .chain(older.iter().cloned())
            .collect();
        (older, gone)
    };
    for batch in gone.chunks(REMOVE_BATCH) {
        // Checked again per batch, and taken down as in flight in the same hold of the books: a
        // launch since names its chat before its first write, and one that did waits.
        let mut tracked: Vec<Removal> = Vec::new();
        {
            let mut sweeps = lock_sweeps();
            let Some(sweep) = sweeps.get_mut(root) else {
                break;
            };
            for name in batch {
                let goes = older.contains(name)
                    || !owned_by(name, length, |chat| sweep.launched.contains(chat));
                if !goes {
                    continue;
                }
                tracked.push(Removal::track(sweep, name, length));
            }
        }
        // One failed removal doesn't end the sweep while others still run.
        let removals = tracked.into_iter().map(|removal| removal.run(root, remove));
        futures::future::join_all(removals).await;
    }
    true
}

/// A chat owns `name` when `name` starts with the chat's folder name and nothing, a dot or a
/// dash follows (Orca `ownedBy`).
fn owned_by(name: &OsStr, length: usize, chats: impl Fn(&str) -> bool) -> bool {
    let Some(text) = name.to_str() else {
        return false;
    };
    let chat = text.get(..length).unwrap_or(text);
    chats(chat) && matches!(byte_at(name, length), None | Some(b'.') | Some(b'-'))
}

fn byte_at(name: &OsStr, at: usize) -> Option<u8> {
    name.to_str()
        .and_then(|text| text.as_bytes().get(at).copied())
}

/// The chat folder name an entry of a root belongs to (Orca `name.slice(0, length)`).
fn chat_of(name: &OsStr, length: usize) -> String {
    let text = name.to_string_lossy();
    text.get(..length).unwrap_or(&text).to_owned()
}

/// One removal of the sweep, entered in the books as under way: a launch of the chat waits for
/// it, since a reused path removed under its write would be lost. Ports Orca `removeTracked`.
struct Removal {
    name: OsString,
    chat: String,
    count_tx: watch::Sender<usize>,
}

impl Removal {
    /// Counts the removal of `name` among its chat's in flight.
    fn track(sweep: &mut Sweep, name: &OsStr, length: usize) -> Self {
        let chat = chat_of(name, length);
        let removing = sweep.removing.entry(chat.clone()).or_insert_with(|| {
            let (count_tx, _) = watch::channel(0);
            Removing { count: 0, count_tx }
        });
        removing.count += 1;
        // Published at once: a launch of the chat that subscribes from here on waits for it.
        removing.count_tx.send_replace(removing.count);
        Self {
            name: name.to_os_string(),
            chat,
            count_tx: removing.count_tx.clone(),
        }
    }

    async fn run(self, root: &Path, remove: Remover) {
        let Self {
            name,
            chat,
            count_tx,
        } = self;
        // Taken out of the books when this future ends or is dropped, once either way.
        struct UnderWay {
            root: PathBuf,
            chat: String,
            count_tx: watch::Sender<usize>,
        }
        impl Drop for UnderWay {
            fn drop(&mut self) {
                let mut sweeps = lock_sweeps();
                if let Some(sweep) = sweeps.get_mut(&self.root)
                    && let Some(removing) = sweep.removing.get_mut(&self.chat)
                {
                    removing.count -= 1;
                    self.count_tx.send_replace(removing.count);
                    if removing.count == 0 {
                        sweep.removing.remove(&self.chat);
                    }
                }
            }
        }
        let under_way = UnderWay {
            root: root.to_path_buf(),
            chat,
            count_tx,
        };
        let path = root.join(&name);
        // A waiting launch only needs the removal over; its failure is the sweep's, not the launch's.
        let _ = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            {
                let delay = SWEEP_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            remove.run(&path);
        })
        .await;
        drop(under_way);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn names_of(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = read_dir_names(path)
            .unwrap()
            .into_iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    async fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the sweep did not finish"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Waits until no clear of `root` is in flight and no removal of its entries is under way.
    async fn sweep_settled(root: &Path) {
        wait_until(|| {
            lock_sweeps()
                .get(root)
                .is_none_or(|sweep| !sweep.clearing && sweep.removing.is_empty())
        })
        .await;
    }

    #[test]
    fn session_file_names_hash_like_orca() {
        // sha256("abc"), its first 32 hex digits.
        assert_eq!(session_file_name("abc"), "ba7816bf8f01cfea414140de5dae2223");
        assert_eq!(session_file_name("").len(), 32);
        assert_ne!(session_file_name("a"), session_file_name("b"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn instruction_files_are_private_and_replaced_whole() {
        let data = tempfile::tempdir().unwrap();
        let first = write_instructions_file(data.path(), "chat-1", "first text")
            .await
            .unwrap();
        assert_eq!(
            first,
            data.path()
                .join("acp-instructions")
                .join(format!("{}.md", session_file_name("chat-1")))
        );
        assert_eq!(mode_of(&data.path().join("acp-instructions")), 0o700);
        assert_eq!(mode_of(&first), 0o600);
        // A running child of the same chat never reads a half-written file: the second write
        // replaces the first whole, and no staged file is left beside it.
        let second = write_instructions_file(data.path(), "chat-1", "second text")
            .await
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second text");
        assert_eq!(mode_of(&second), 0o600);
        assert_eq!(names_of(&data.path().join("acp-instructions")).len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn instruction_folders_are_private_per_chat_and_per_launch() {
        let data = tempfile::tempdir().unwrap();
        let folder = write_instructions_folder(
            data.path(),
            "chat-1",
            ".github/instructions/x.md",
            "content",
        )
        .await
        .unwrap();
        let chat = session_file_name("chat-1");
        assert_eq!(folder, data.path().join("acp-instructions").join(&chat));
        let file = folder.join(".github").join("instructions").join("x.md");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "content");
        for step in [
            folder.as_path(),
            &folder.join(".github"),
            &folder.join(".github/instructions"),
        ] {
            assert_eq!(mode_of(step), 0o700);
        }
        assert_eq!(mode_of(&file), 0o600);
        // Rewritten whole at each launch.
        write_instructions_folder(data.path(), "chat-1", ".github/instructions/x.md", "again")
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "again");

        let made = make_instructions_folder(data.path(), "chat-1")
            .await
            .unwrap();
        let name = made.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            made.parent(),
            Some(data.path().join("acp-instructions-folders").as_path())
        );
        assert!(name.starts_with(&format!("{chat}-")), "{name}");
        assert_eq!(mode_of(&made), 0o700);
        assert!(read_dir_names(&made).unwrap().is_empty());
        // A new folder per launch, so a child still running from an earlier one keeps its own.
        let again = make_instructions_folder(data.path(), "chat-1")
            .await
            .unwrap();
        assert_ne!(made, again);
        assert!(made.exists() && again.exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_earlier_runs_leftovers_go_and_this_runs_stay() {
        let data = tempfile::tempdir().unwrap();
        let files_root = data.path().join("acp-instructions");
        let folders_root = data.path().join("acp-instructions-folders");
        let stale = session_file_name("gone-chat");
        let chat = session_file_name("chat-1");
        std::fs::create_dir_all(&files_root).unwrap();
        for name in [
            format!("{stale}.md"),
            format!("{chat}.md"),
            "README".to_string(),
        ] {
            std::fs::write(files_root.join(name), "leftover").unwrap();
        }
        std::fs::create_dir_all(&folders_root).unwrap();
        for name in [
            format!("{stale}-old"),
            format!("{chat}-old"),
            format!("{chat}-agent"),
        ] {
            std::fs::create_dir_all(folders_root.join(&name)).unwrap();
            std::fs::write(folders_root.join(name).join("instruction.md"), "leftover").unwrap();
        }
        // The launch names its chat, and the per-launch folder it will make, before writing.
        let made = make_instructions_folder(data.path(), "chat-1")
            .await
            .unwrap();
        let _ = write_instructions_file(data.path(), "chat-1", "fresh")
            .await
            .unwrap();
        let stale_gone = [
            files_root.join(format!("{stale}.md")),
            files_root.join("README"),
            folders_root.join(format!("{stale}-old")),
            folders_root.join(format!("{chat}-old")),
            folders_root.join(format!("{chat}-agent")),
        ];
        wait_until(|| stale_gone.iter().all(|path| !path.exists())).await;
        sweep_settled(&files_root).await;
        sweep_settled(&folders_root).await;

        // This run's chat keeps its file and the folder this run made.
        assert_eq!(
            std::fs::read_to_string(files_root.join(format!("{chat}.md"))).unwrap(),
            "fresh"
        );
        assert!(made.exists());
        let made_name = made.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(names_of(&folders_root), vec![made_name]);
        assert_eq!(names_of(&files_root), vec![format!("{chat}.md")]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_clear_runs_once_a_run() {
        let data = tempfile::tempdir().unwrap();
        let files_root = data.path().join("acp-instructions");
        std::fs::create_dir_all(&files_root).unwrap();
        let leftover = files_root.join("leftover.md");
        std::fs::write(&leftover, "earlier run").unwrap();
        let _ = write_instructions_file(data.path(), "chat-1", "fresh")
            .await
            .unwrap();
        wait_until(|| !leftover.exists()).await;
        sweep_settled(&files_root).await;
        // What lands after the clear ran is no earlier run's of this one: a later launch of the
        // same run leaves it.
        std::fs::write(files_root.join("late.md"), "later").unwrap();
        let _ = write_instructions_file(data.path(), "chat-2", "fresh")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut expected = vec![
            format!("{}.md", session_file_name("chat-1")),
            format!("{}.md", session_file_name("chat-2")),
            "late.md".to_string(),
        ];
        expected.sort();
        assert_eq!(names_of(&files_root), expected);
    }

    #[tokio::test]
    async fn removing_a_tree_keeps_link_targets() {
        let outside = tempfile::tempdir().unwrap();
        let outside_dir = outside.path().join("dir");
        std::fs::create_dir(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("user.txt"), "user's bytes").unwrap();
        let outside_file = outside.path().join("file.txt");
        std::fs::write(&outside_file, "user's file").unwrap();

        let data = tempfile::tempdir().unwrap();
        let tree = data
            .path()
            .join("acp-instructions-folders")
            .join("chat-launch");
        std::fs::create_dir_all(tree.join("nested")).unwrap();
        std::fs::write(tree.join("AGENTS.md"), "text").unwrap();
        std::fs::write(tree.join("nested").join("own"), "own").unwrap();
        std::os::unix::fs::symlink(&outside_dir, tree.join("linked-dir")).unwrap();
        std::os::unix::fs::symlink(&outside_file, tree.join("linked-file")).unwrap();
        std::os::unix::fs::symlink(data.path().join("nowhere"), tree.join("dangling")).unwrap();

        remove_tree_keeping_link_targets(&tree).await;
        assert!(tree.symlink_metadata().is_err());
        // The link targets are untouched, and still readable.
        assert_eq!(
            std::fs::read_to_string(outside_dir.join("user.txt")).unwrap(),
            "user's bytes"
        );
        assert_eq!(
            std::fs::read_to_string(&outside_file).unwrap(),
            "user's file"
        );
        // A missing path is no error; so is a plain file.
        remove_tree_keeping_link_targets(&data.path().join("missing")).await;
        std::fs::write(data.path().join("plain"), "x").unwrap();
        remove_tree_keeping_link_targets(&data.path().join("plain")).await;
        assert!(!data.path().join("plain").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_launch_waits_for_a_removal_of_its_own_entries_under_way() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                SWEEP_DELAY_MS.store(0, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let _reset = Reset;
        SWEEP_DELAY_MS.store(500, std::sync::atomic::Ordering::Relaxed);

        let data = tempfile::tempdir().unwrap();
        let root = data.path().join("acp-instructions-folders");
        std::fs::create_dir_all(&root).unwrap();
        let chat = session_file_name("chat-1");
        let old = root.join(format!("{chat}-old"));
        std::fs::create_dir_all(&old).unwrap();
        // Another chat's launch starts the sweep, which takes chat-1's old folder away slowly.
        let _ = make_instructions_folder(data.path(), "other-chat")
            .await
            .unwrap();
        wait_until(|| {
            lock_sweeps()
                .get(&root)
                .is_some_and(|sweep| sweep.removing.contains_key(&chat))
        })
        .await;
        assert!(old.exists());
        // chat-1 launches meanwhile: it waits for that removal, and keeps the folder it makes.
        let started = tokio::time::Instant::now();
        let made = make_instructions_folder(data.path(), "chat-1")
            .await
            .unwrap();
        assert!(
            started.elapsed() >= Duration::from_millis(200),
            "{:?}",
            started.elapsed()
        );
        assert!(!old.exists());
        assert!(made.exists());
        sweep_settled(&root).await;
        // What remains is the two folders this run made, and nothing of the earlier run.
        let names = names_of(&root);
        let other = session_file_name("other-chat");
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.iter().all(|name| {
            name.starts_with(&format!("{other}-")) || name.starts_with(&format!("{chat}-"))
        }));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_clear_cut_short_lets_go_of_what_a_launch_waits_on() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                SWEEP_DELAY_MS.store(0, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let _reset = Reset;
        SWEEP_DELAY_MS.store(300, std::sync::atomic::Ordering::Relaxed);

        let data = tempfile::tempdir().unwrap();
        let root = data.path().join("acp-instructions-folders");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("leftover.md"), "earlier run").unwrap();
        // A launch took the hold and started the clear, whose removal is now under way.
        {
            let mut sweeps = lock_sweeps();
            sweeps.entry(root.clone()).or_default().clearing = true;
        }
        let sweep = tokio::spawn(clear_earlier_runs(
            root.clone(),
            Remover::KeepingLinkTargets,
        ));
        wait_until(|| {
            lock_sweeps()
                .get(&root)
                .is_some_and(|sweep| !sweep.removing.is_empty())
        })
        .await;
        // Cut short: a later launch is neither kept from clearing nor left waiting.
        sweep.abort();
        let _ = sweep.await;
        let state = {
            let sweeps = lock_sweeps();
            let sweep = sweeps.get(&root).unwrap();
            (!sweep.clearing, sweep.removing.is_empty(), !sweep.cleared)
        };
        assert_eq!(state, (true, true, true));
        // The removal that had started runs out on its own; it only ever touches an earlier
        // run's leftover.
        wait_until(|| !root.join("leftover.md").exists()).await;
    }

    #[test]
    fn ownership_needs_a_whole_folder_name_and_a_separator() {
        let length = session_file_name("").len();
        let chat = session_file_name("chat");
        let is_chat = |name: &str| name == chat;
        assert!(owned_by(OsStr::new(&chat), length, is_chat));
        assert!(owned_by(OsStr::new(&format!("{chat}.md")), length, is_chat));
        assert!(owned_by(
            OsStr::new(&format!("{chat}-uuid")),
            length,
            is_chat
        ));
        assert!(!owned_by(OsStr::new(&format!("{chat}x")), length, is_chat));
        // A dot after the chat's name owns it too (Orca lists `''`, `.` and `-`); only such
        // names with a dash are per-launch folders.
        assert!(owned_by(
            OsStr::new(&format!("{chat}.md.bak")),
            length,
            is_chat
        ));
        assert!(!owned_by(OsStr::new("other"), length, is_chat));
    }
}
