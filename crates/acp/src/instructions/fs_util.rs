//! The filesystem primitives Orca's instructions code is built from, each matching one Node
//! call: a private (0600) write, an exclusive one, a staged-then-renamed replace, and the error
//! classes its code branches on. `isDefinitiveAbsence` (`shared/errors/
//! definitive-filesystem-absence.ts`), `isHardLinkUnsupported` (`main/filesystem/
//! hard-link-unsupported-error.ts`) and `errnoCodeOrUnknown` are not in the Orca checkout this
//! port was made from, so their behavior is inferred from how their callers use them.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::AcpError;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

/// The mode of every file that carries standing instructions: readable by this host's user only.
pub const PRIVATE_FILE_MODE: u32 = 0o600;
/// The mode of every folder Autonomics makes for them.
const PRIVATE_DIR_MODE: u32 = 0o700;

/// `writeFile(path, bytes, { mode: 0o600 })`: a new file is readable only by this host's user;
/// an existing one is truncated and keeps its mode.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(PRIVATE_FILE_MODE);
    std::io::Write::write_all(&mut options.open(path)?, bytes)
}

/// `writeFile(path, bytes, { mode: 0o600, flag: 'wx' })`: exclusive, so nothing the user has is
/// ever overwritten (`EEXIST` when a file took that name first).
pub fn write_private_exclusive(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(PRIVATE_FILE_MODE);
    std::io::Write::write_all(&mut options.open(path)?, bytes)
}

/// `${path}.${randomUUID()}`: a staged file beside its target, so the rename that publishes it
/// stays on one filesystem.
pub fn staged_path(path: &Path) -> PathBuf {
    let mut staged = path.as_os_str().to_os_string();
    staged.push(".");
    staged.push(uuid::Uuid::new_v4().to_string());
    PathBuf::from(staged)
}

/// `mkdir(path, { recursive: true, mode: 0o700 })`: every folder that has to be made is made
/// private; one that exists already is left as it is.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => break,
            Err(error) if is_definitive_absence(&error) => {
                missing.push(current.to_path_buf());
                match current.parent() {
                    // `mkdir` with an empty path succeeds; so does stopping at a root.
                    Some(parent) if !parent.as_os_str().is_empty() => current = parent,
                    _ => break,
                }
            }
            Err(error) => return Err(error),
        }
    }
    for dir in missing.iter().rev() {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(PRIVATE_DIR_MODE);
        match builder.create(dir) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            other => other?,
        }
    }
    Ok(())
}

/// `mkdir(path, { recursive: true })`: a folder of the user's own, left at the default mode.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)
}

/// Orca `isDefinitiveAbsence` (inferred): the error says the path is not there, as opposed to
/// being unreadable. A missing component makes the path absent too.
pub fn is_definitive_absence(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::NotFound {
        return true;
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::ENOTDIR)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Orca `isHardLinkUnsupported` (inferred): the filesystem cannot hard-link at all, so the caller
/// falls back to an exclusive copy. A refusal that a copy would meet too is included, since the
/// copy then fails the same way.
pub fn hard_link_unsupported(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(
            error.raw_os_error(),
            Some(
                libc::EPERM
                    | libc::EACCES
                    | libc::ENOTSUP
                    | libc::ENOSYS
                    | libc::EXDEV
                    | libc::EMLINK
            )
        )
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// `readFile(path, 'utf8')` with Orca's strict decode (`readUtf8`): `None` for bytes that are not
/// UTF-8, since written back as text they would come out changed. A byte-order mark is kept.
pub fn read_utf8(path: &Path) -> io::Result<Option<String>> {
    let bytes = std::fs::read(path)?;
    Ok(std::str::from_utf8(&bytes).ok().map(ToOwned::to_owned))
}

/// `readFile(path)`: the bytes as they are.
pub fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    std::fs::read(path)
}

/// `rm(path, { force: true })`: removes a file or an empty folder; one that is already gone is no
/// error.
pub fn remove_force(path: &Path) -> io::Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        // A link is removed as itself, whatever it points at.
        Ok(info) if info.is_dir() => std::fs::remove_dir(path),
        _ => std::fs::remove_file(path),
    };
    match result {
        Err(error) if is_definitive_absence(&error) => Ok(()),
        other => other,
    }
}

/// `rm(path, { recursive: true, force: true })`: removes a tree, a link as itself.
pub fn remove_recursive_force(path: &Path) -> io::Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(info) if info.is_dir() => std::fs::remove_dir_all(path),
        _ => std::fs::remove_file(path),
    };
    match result {
        Err(error) if is_definitive_absence(&error) => Ok(()),
        other => other,
    }
}

/// `createHash('sha256').update(bytes).digest('hex')`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// A filesystem failure, reported with the path it happened on.
pub fn storage_error(error: io::Error, path: &Path) -> AcpError {
    AcpError::Storage(format!("{}: {error}", path.display()))
}

/// `readdir(path)`: the entry names, in the order the filesystem lists them.
pub fn read_dir_names(path: &Path) -> io::Result<Vec<OsString>> {
    std::fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn private_writes_are_private_and_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        write_private(&path, b"first").unwrap();
        assert_eq!(read_bytes(&path).unwrap(), b"first");
        assert_eq!(mode_of(&path), 0o600);
        // An existing file is truncated, not refused.
        write_private(&path, b"x").unwrap();
        assert_eq!(read_bytes(&path).unwrap(), b"x");

        let exclusive = dir.path().join("exclusive");
        write_private_exclusive(&exclusive, b"once").unwrap();
        assert_eq!(mode_of(&exclusive), 0o600);
        let refused = write_private_exclusive(&exclusive, b"twice").unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(read_bytes(&exclusive).unwrap(), b"once");
    }

    #[cfg(unix)]
    #[test]
    fn private_folders_are_private_all_the_way_down() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a").join("b").join("c");
        create_private_dir_all(&deep).unwrap();
        for step in ["a", "a/b", "a/b/c"] {
            assert_eq!(mode_of(&dir.path().join(step)), 0o700, "{step}");
        }
        // An existing folder keeps its mode.
        let own = dir.path().join("own");
        std::fs::create_dir(&own).unwrap();
        let mut permissions = std::fs::metadata(&own).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o750);
        std::fs::set_permissions(&own, permissions).unwrap();
        create_private_dir_all(&own).unwrap();
        assert_eq!(mode_of(&own), 0o750);
    }

    #[test]
    fn staged_paths_sit_beside_their_target() {
        let staged = staged_path(Path::new("/data/acp-instructions/chat.md"));
        assert_eq!(staged.parent(), Some(Path::new("/data/acp-instructions")));
        let name = staged.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("chat.md."), "{name}");
        assert_ne!(
            staged,
            staged_path(Path::new("/data/acp-instructions/chat.md"))
        );
    }

    #[test]
    fn hashes_like_nodes_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn forced_removals_take_a_link_as_itself() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"keep").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        remove_force(&link).unwrap();
        assert!(link.symlink_metadata().is_err());
        assert_eq!(read_bytes(&outside.join("keep")).unwrap(), b"keep");
        // Already gone is no error.
        remove_force(&link).unwrap();
        remove_recursive_force(&link).unwrap();
        remove_recursive_force(&outside).unwrap();
        assert!(!outside.exists());
    }

    #[test]
    fn reads_strict_utf8_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bytes");
        std::fs::write(&path, b"caf\xe9\n").unwrap();
        assert_eq!(read_utf8(&path).unwrap(), None);
        std::fs::write(&path, "\u{feff}text\n".as_bytes()).unwrap();
        // A byte-order mark is kept, not stripped.
        assert_eq!(read_utf8(&path).unwrap().as_deref(), Some("\u{feff}text\n"));
        assert!(is_definitive_absence(
            &read_utf8(&dir.path().join("missing")).unwrap_err()
        ));
    }
}
