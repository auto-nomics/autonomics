//! Reading and publishing a harness's own config file without clobbering a
//! save that lands meanwhile (Orca `agent-config-file-write` and
//! `agent-config-held-recovery`).
//!
//! The harness or an editor can save the file at any moment, so an edit made
//! from bytes read earlier is published only while the file still holds
//! those bytes. The file is taken aside ("held") just before the last check,
//! and the edit goes in only where no newer save took the name: a save that
//! lands in between is kept, and the held bytes go back or are kept beside it.
//! These are small, synchronous file operations; call them off the runtime
//! thread (`spawn_blocking`) when they sit in async code.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::error::{AcpError, Result};

const HELD_PREFIX: &str = ".autonomics-held-";
const KEPT_INFIX: &str = ".autonomics-kept-";
/// A file held by another live process: wait this long for it to go back.
const FOREIGN_HOLD_ATTEMPTS: usize = 5;
const FOREIGN_HOLD_PAUSE_MS: u64 = 20;

fn io_err(what: &str, error: std::io::Error) -> AcpError {
    AcpError::Storage(format!("{what}: {error}"))
}

/// One read or publish of a config at a time in this process, so none sees it
/// while it is held.
fn queues() -> &'static Mutex<HashMap<PathBuf, Arc<Mutex<()>>>> {
    static QUEUES: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    QUEUES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn one_at_a_time<T>(target: &Path, run: impl FnOnce() -> T) -> T {
    let queue = {
        let mut queues = queues().lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(queues.entry(target.to_path_buf()).or_default())
    };
    let _guard = queue.lock().unwrap_or_else(|p| p.into_inner());
    run()
}

/// A missing file (or a missing folder on the way), as opposed to a read error.
pub(crate) fn is_definitive_absence(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// A drive with no hard links (FAT/exFAT, some network shares).
pub(crate) fn is_hard_link_unsupported(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EPERM)
            | Some(libc::EACCES)
            | Some(libc::ENOTSUP)
            | Some(libc::ENOSYS)
            | Some(libc::EXDEV)
            | Some(libc::EMLINK)
    )
}

/// Empty or whitespace only.
pub(crate) fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// A crash can leave a file holding only NUL bytes (Orca #18766).
pub(crate) fn is_crash_blanked(text: &str) -> bool {
    text.contains('\0')
}

/// The file a path publishes to: a dotfile symlink's target. A harness's
/// config folder is often a symlink into a dotfiles repository; the edit goes
/// to the file it names, never replacing the link.
pub fn published_path(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {}
            _ => return current,
        }
        match std::fs::read_link(&current) {
            Ok(target) if target.is_absolute() => current = target,
            Ok(target) => {
                let dir = current
                    .parent()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| PathBuf::from("."));
                current = dir.join(target);
            }
            Err(_) => return current,
        }
    }
    current
}

/// The process's own hold on `target` while it decides whether it may replace it.
fn new_held_path_of(target: &Path) -> PathBuf {
    held_for(
        target,
        std::process::id(),
        uuid::Uuid::new_v4().simple().to_string(),
    )
}

fn held_for(target: &Path, pid: u32, tag: String) -> PathBuf {
    let name = target
        .file_name()
        .map_or_else(default_name, |name| name.to_string_lossy().into_owned());
    target.with_file_name(format!("{name}{HELD_PREFIX}{pid}-{tag}"))
}

fn default_name() -> String {
    "config".to_string()
}

/// The held file that belongs to `target`, when the caller named it through
/// another path (a symlink): the same hold, spelled for the published target.
fn held_path_for_target(held: &Path, path: &Path, target: &Path) -> PathBuf {
    if path == target {
        return held.to_path_buf();
    }
    let file_name = held
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tag = file_name
        .split(HELD_PREFIX)
        .nth(1)
        .unwrap_or_default()
        .to_string();
    match tag.split_once('-') {
        Some((pid, rest)) => pid.parse::<u32>().map_or_else(
            |_| held.to_path_buf(),
            |pid| held_for(target, pid, rest.to_string()),
        ),
        None => held.to_path_buf(),
    }
}

/// Link `source` to `target` only where no file is yet.
fn link_without_replacing(source: &Path, target: &Path) -> std::io::Result<bool> {
    match std::fs::hard_link(source, target) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// Puts a file a stopped edit left held back at `target`, never over a newer
/// save there: that one stays, and the held bytes are kept beside it as
/// `<target>.autonomics-kept-<content hash>`.
fn restore_held_at(held: &Path, target: &Path) -> Result<()> {
    if !held.exists() {
        return Ok(());
    }
    let published = match link_without_replacing(held, target) {
        Ok(published) => published,
        Err(error) if is_hard_link_unsupported(&error) => {
            // No link to publish with: move it back only where nothing is yet.
            if target.exists() {
                false
            } else {
                std::fs::rename(held, target).map_err(|e| io_err("restore held config", e))?;
                return Ok(());
            }
        }
        Err(error) => return Err(io_err("restore held config", error)),
    };
    if published {
        std::fs::remove_file(held).map_err(|e| io_err("remove held config", e))?;
        return Ok(());
    }
    use sha2::Digest;
    let bytes = std::fs::read(held).map_err(|e| io_err("read held config", e))?;
    let digest = sha2::Sha256::digest(&bytes);
    let tag: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let name = target
        .file_name()
        .map_or_else(default_name, |name| name.to_string_lossy().into_owned());
    let kept = target.with_file_name(format!("{name}{KEPT_INFIX}{tag}"));
    match std::fs::read(&kept) {
        Ok(existing) if existing == bytes => {
            std::fs::remove_file(held).map_err(|e| io_err("remove held config", e))
        }
        Ok(_) => Err(AcpError::Storage(format!(
            "a held copy of `{}` is kept at `{}` and differs from it",
            target.display(),
            kept.display()
        ))),
        Err(error) if is_definitive_absence(&error) => {
            std::fs::rename(held, &kept).map_err(|e| io_err("keep held config", e))
        }
        Err(error) => Err(io_err("read kept config", error)),
    }
}

fn process_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only probes for the process's existence.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

/// Put back what a stopped edit or removal of `target` left held, from this
/// process or one that has since exited; how many files went back.
fn recover_stale_held_configs(target: &Path) -> Result<usize> {
    let Some(dir) = target.parent() else {
        return Ok(0);
    };
    let name = target
        .file_name()
        .map_or_else(default_name, |name| name.to_string_lossy().into_owned());
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(0),
    };
    let mut held: Vec<(PathBuf, u32)> = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = file_name.strip_prefix(&format!("{name}{HELD_PREFIX}")) else {
            continue;
        };
        let Some((pid, _)) = rest.split_once('-') else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if pid != std::process::id() && process_alive(pid) {
            // Another live process is mid-edit: its hold is not stale.
            return Err(AcpError::Conflict(format!(
                "`{}` is currently being updated by another process",
                target.display()
            )));
        }
        held.push((entry.path(), pid));
    }
    held.sort();
    let mut recovered = 0;
    for (path, _) in held {
        // A leftover of this process (a cancelled edit) or of one that exited.
        if path.exists() {
            restore_held_at(&path, target)?;
            recovered += 1;
        }
    }
    Ok(recovered)
}

/// The file's text, or `None` when it is definitely absent.
pub fn read_agent_config_text(path: &Path, recover_held: bool) -> Result<Option<String>> {
    let target = published_path(path);
    one_at_a_time(&target, || {
        for attempt in 0.. {
            match std::fs::read_to_string(&target) {
                Ok(text) => return Ok(Some(text)),
                Err(error) if !is_definitive_absence(&error) => {
                    return Err(io_err("read agent config", error));
                }
                Err(_) if !recover_held => return Ok(None),
                Err(_) => {}
            }
            // Only look for a held copy when the file is absent on disk.
            match recover_stale_held_configs(&target) {
                Ok(recovered) if recovered > 0 => continue,
                Ok(_) => return Ok(None),
                Err(AcpError::Conflict(_)) if attempt < FOREIGN_HOLD_ATTEMPTS => {
                    std::thread::sleep(std::time::Duration::from_millis(FOREIGN_HOLD_PAUSE_MS));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    })
}

/// The rolling `.bak` beside `path`'s published target; `None` when absent or blank.
pub fn read_agent_config_backup_text(path: &Path) -> Result<Option<String>> {
    let backup = published_path(path).with_extension("bak");
    match std::fs::symlink_metadata(&backup) {
        Ok(meta) if meta.file_type().is_symlink() => Ok(None),
        Ok(_) => match std::fs::read_to_string(&backup) {
            Ok(text) => Ok((!is_blank(&text)).then_some(text)),
            Err(error) if is_definitive_absence(&error) => Ok(None),
            Err(error) => Err(io_err("read config backup", error)),
        },
        Err(error) if is_definitive_absence(&error) => Ok(None),
        Err(error) => Err(io_err("read config backup", error)),
    }
}

fn write_temp(target: &Path, contents: &str, mode: Option<u32>) -> Result<PathBuf> {
    let temp = target.with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode.unwrap_or(0o600));
        }
        let _ = mode;
        let mut file = options.open(&temp)?;
        use std::io::Write;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(temp),
        Err(error) => {
            let _ = std::fs::remove_file(&temp);
            Err(io_err("write config temp", error))
        }
    }
}

/// Move `source` over the rolling `.bak`, never through a symlinked one.
fn replace_backup(source: &Path, backup: &Path) -> Result<()> {
    match std::fs::symlink_metadata(backup) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(AcpError::Storage(format!(
                "refusing to overwrite symlinked backup: {}",
                backup.display()
            )));
        }
        Ok(_) => {}
        Err(_) => {}
    }
    std::fs::rename(source, backup).map_err(|e| io_err("replace config backup", e))
}

#[cfg(unix)]
fn mode_of(target: &Path) -> Result<Option<u32>> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(target) {
        Ok(meta) => Ok(Some(meta.mode() & 0o777)),
        Err(error) if is_definitive_absence(&error) => Ok(None),
        Err(error) => Err(io_err("stat agent config", error)),
    }
}

#[cfg(not(unix))]
fn mode_of(_target: &Path) -> Result<Option<u32>> {
    Ok(None)
}

/// Replace `path` (a dotfile symlink's target) with `contents`; `false`,
/// writing nothing, when the file no longer holds `computed_from`, so the
/// caller redoes its edit on the newer save.
pub fn write_agent_config_if_unchanged(
    path: &Path,
    contents: &str,
    computed_from: &str,
) -> Result<bool> {
    let target = published_path(path);
    one_at_a_time(&target, || {
        recover_stale_held_configs(&target)?;
        let Some(mode) = mode_of(&target)? else {
            return Ok(false);
        };
        let temp = write_temp(&target, contents, Some(mode))?;
        let backup_temp =
            target.with_extension(format!("bak.{}.tmp", uuid::Uuid::new_v4().simple()));
        let result = (|| -> Result<bool> {
            // A blank file never replaces the last good backup.
            if !is_blank(computed_from) {
                std::fs::copy(&target, &backup_temp)
                    .map_err(|e| io_err("copy config backup", e))?;
            }
            match std::fs::read_to_string(&target) {
                Ok(current) if current == computed_from => {}
                Ok(_) => return Ok(false),
                Err(error) if is_definitive_absence(&error) => return Ok(false),
                Err(error) => return Err(io_err("read agent config", error)),
            }
            if !is_blank(computed_from) {
                replace_backup(&backup_temp, &target.with_extension("bak"))?;
            }
            publish_held(&target, computed_from, &temp)
        })();
        let _ = std::fs::remove_file(&backup_temp);
        let _ = std::fs::remove_file(&temp);
        result
    })
}

/// With `target` held aside, publish `temp` under its name only if the held
/// bytes are the ones the edit was computed from.
fn publish_held(target: &Path, computed_from: &str, temp: &Path) -> Result<bool> {
    let held = new_held_path_of(target);
    match std::fs::rename(target, &held) {
        Ok(()) => {}
        Err(error) if is_definitive_absence(&error) => return Ok(false),
        Err(error) => return Err(io_err("hold agent config", error)),
    }
    let result = (|| -> Result<bool> {
        let held_text =
            std::fs::read_to_string(&held).map_err(|e| io_err("read held config", e))?;
        if held_text != computed_from {
            return Ok(false);
        }
        match link_without_replacing(temp, target) {
            Ok(true) => Ok(true),
            Ok(false) => Ok(false),
            // No hard links here: the name is free (the file is held), so a
            // move in cannot replace a newer save.
            Err(error) if is_hard_link_unsupported(&error) => {
                std::fs::rename(temp, target).map_err(|e| io_err("publish agent config", e))?;
                Ok(true)
            }
            Err(error) => Err(io_err("publish agent config", error)),
        }
    })();
    match &result {
        // Published: the held bytes are the `.bak` already.
        Ok(true) => {
            let _ = std::fs::remove_file(&held);
        }
        Ok(false) | Err(_) => {
            // Not published: the held bytes go back (never over a newer save).
            restore_held_at(&held, target)?;
        }
    }
    result
}

/// Create `path` (a dotfile symlink's target) holding `contents`, whole or not
/// at all; `false` when a file took the name first, which is never replaced.
pub fn create_agent_config(path: &Path, contents: &str) -> Result<bool> {
    let target = published_path(path);
    one_at_a_time(&target, || {
        let temp = write_temp(&target, contents, None)?;
        let result = match link_without_replacing(&temp, &target) {
            Ok(published) => Ok(published),
            Err(error) if is_hard_link_unsupported(&error) => {
                // An exclusive create, removed again if writing it fails.
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = match options.open(&target) {
                    Ok(file) => file,
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
                    Err(error) => return Err(io_err("create agent config", error)),
                };
                let written = std::io::Write::write_all(&mut file, contents.as_bytes())
                    .and_then(|_| file.sync_all())
                    .is_ok();
                drop(file);
                if !written {
                    let _ = std::fs::remove_file(&target);
                    return Err(AcpError::Storage("writing the agent config failed".into()));
                }
                Ok(true)
            }
            Err(error) => Err(io_err("create agent config", error)),
        };
        let _ = std::fs::remove_file(&temp);
        result
    })
}

/// Where this process holds an agent's file while it decides whether it can
/// delete it.
#[derive(Debug, Clone)]
pub struct AgentConfigRemoval {
    pub held: PathBuf,
    /// The emptied text, which needs no write.
    pub empty_text: String,
}

impl AgentConfigRemoval {
    pub fn for_target(target: &Path, empty_text: &str) -> Self {
        Self {
            held: new_held_path_of(target),
            empty_text: empty_text.to_string(),
        }
    }
}

/// Delete `path` (a dotfile symlink's target) only while it holds
/// `computed_from`; `false` otherwise, or when a file is saved there meanwhile.
pub fn remove_agent_config_if_unchanged(
    path: &Path,
    computed_from: &str,
    removal: &AgentConfigRemoval,
) -> Result<bool> {
    let target = published_path(path);
    let target_held = held_path_for_target(&removal.held, path, &target);
    one_at_a_time(&target, || {
        recover_stale_held_configs(&target)?;
        // A removal that stopped mid-way left the file held: it goes back first.
        restore_held_at(&target_held, &target)?;
        let probe = target.with_extension(format!("probe-{}", uuid::Uuid::new_v4().simple()));
        let linked = std::fs::hard_link(&target, &probe);
        let _ = std::fs::remove_file(&probe);
        match linked {
            Ok(()) => {}
            Err(error) if is_definitive_absence(&error) => return Ok(false),
            // No hard links: the emptied text needs no write; any other text is
            // refused like every edit there.
            Err(error) if is_hard_link_unsupported(&error) => {
                return if computed_from == removal.empty_text {
                    Ok(true)
                } else {
                    write_agent_config_if_unchanged(&target, &removal.empty_text, computed_from)
                };
            }
            Err(error) => return Err(io_err("probe agent config", error)),
        }
        match std::fs::rename(&target, &target_held) {
            Ok(()) => {}
            Err(error) if is_definitive_absence(&error) => return Ok(false),
            Err(error) => return Err(io_err("hold agent config", error)),
        }
        let matched = std::fs::read_to_string(&target_held)
            .map(|held| held == computed_from)
            .unwrap_or(false);
        if matched {
            std::fs::remove_file(&target_held).map_err(|e| io_err("remove agent config", e))?;
        } else {
            restore_held_at(&target_held, &target)?;
        }
        Ok(matched && !target.exists())
    })
}

/// Put a file a stopped removal left held back at `path`, never over a newer
/// save there.
pub fn restore_held_agent_config(held: &Path, path: &Path) -> Result<()> {
    let target = published_path(path);
    let target_held = held_path_for_target(held, path, &target);
    one_at_a_time(&target, || {
        restore_held_at(&target_held, &target)?;
        if target_held != held {
            restore_held_at(held, &target)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        (dir, path)
    }

    #[test]
    fn absent_and_blank_files_read_as_their_own_cases() {
        let (_dir, path) = temp();
        assert_eq!(read_agent_config_text(&path, true).unwrap(), None);
        assert_eq!(read_agent_config_backup_text(&path).unwrap(), None);
        assert!(is_blank(" \n\t"));
        assert!(!is_blank("x"));
        assert!(is_crash_blanked("\0\0"));
        assert!(!is_crash_blanked("ok"));
    }

    #[test]
    fn a_write_publishes_only_over_the_bytes_it_was_computed_from() {
        let (_dir, path) = temp();
        std::fs::write(&path, "{\"a\": 1}\n").unwrap();
        assert!(write_agent_config_if_unchanged(&path, "{\"a\": 2}\n", "{\"a\": 1}\n").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\": 2}\n");
        // The previous text is the rolling backup.
        assert_eq!(
            read_agent_config_backup_text(&path).unwrap().as_deref(),
            Some("{\"a\": 1}\n")
        );
        // Edited by the user meanwhile: nothing is written.
        let stale = "{\"a\": 1}\n";
        assert!(!write_agent_config_if_unchanged(&path, "{\"a\": 3}\n", stale).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\": 2}\n");
        // No held copy is left behind.
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!leftovers.iter().any(|name| name.contains(HELD_PREFIX)));
        // A missing file is not written by an edit.
        let gone = path.with_file_name("gone.json");
        assert!(!write_agent_config_if_unchanged(&gone, "{}", "{}").unwrap());
        assert!(!gone.exists());
    }

    #[test]
    fn an_exclusive_create_never_replaces_a_file() {
        let (_dir, path) = temp();
        assert!(create_agent_config(&path, "{}\n").unwrap());
        assert!(!create_agent_config(&path, "{\"x\": 1}\n").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn a_removal_takes_only_the_file_it_read() {
        let (_dir, path) = temp();
        std::fs::write(&path, "{}\n").unwrap();
        let removal = AgentConfigRemoval::for_target(&path, "");
        assert!(!remove_agent_config_if_unchanged(&path, "{\"a\": 1}\n", &removal).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        assert!(remove_agent_config_if_unchanged(&path, "{}\n", &removal).unwrap());
        assert!(!path.exists());
        assert!(!remove_agent_config_if_unchanged(&path, "{}\n", &removal).unwrap());
    }

    #[test]
    fn a_dotfile_symlink_publishes_to_its_target() {
        let (_dir, path) = temp();
        let real = path.with_file_name("real-config.json");
        std::fs::write(&real, "{\"a\": 1}\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &path).unwrap();
        assert_eq!(published_path(&path), real);
        assert!(write_agent_config_if_unchanged(&path, "{\"a\": 2}\n", "{\"a\": 1}\n").unwrap());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"a\": 2}\n");
        #[cfg(unix)]
        assert!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn a_stale_hold_goes_back_and_never_over_a_newer_save() {
        let (_dir, path) = temp();
        // A process that has exited: its hold is stale.
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let exited = child.id();
        assert!(child.wait().unwrap().success());
        let stale = held_for(&path, exited, "abc".into());
        std::fs::write(&stale, "{\"a\": 1}\n").unwrap();
        assert_eq!(
            read_agent_config_text(&path, true).unwrap().as_deref(),
            Some("{\"a\": 1}\n")
        );
        assert!(!stale.exists());
        // A hold this process left behind (a cancelled edit) is only looked
        // for while the file is absent; the next edit starts by putting it back.
        let mine = new_held_path_of(&path);
        std::fs::write(&mine, "{\"mine\": true}\n").unwrap();
        assert_eq!(
            read_agent_config_text(&path, true).unwrap().as_deref(),
            Some("{\"a\": 1}\n")
        );
        assert!(mine.exists());
        assert!(write_agent_config_if_unchanged(&path, "{\"a\": 2}\n", "{\"a\": 1}\n").unwrap());
        assert!(
            !mine.exists(),
            "the edit began by putting the leftover hold back"
        );
        // A held file never goes back over a newer save.
        std::fs::write(&path, "{\"newer\": true}\n").unwrap();
        std::fs::write(&stale, "{\"a\": 1}\n").unwrap();
        restore_held_at(&stale, &path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"newer\": true}\n"
        );
        let kept: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(KEPT_INFIX))
            .collect();
        // The two holds that could not go back, kept beside the newer file.
        assert_eq!(kept.len(), 2);
    }
}
