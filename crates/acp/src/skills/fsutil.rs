//! Filesystem pieces shared by the skill modules: symlinks, tree digests,
//! bounded tree copies, durable writes, and removal.
//!
//! The digest and the copy follow Orca's `main/bots/bot-skill-copy-tree.ts`
//! (`walkSkillTree`) and `bot-skill-copy-stage.ts` (`copySkillTreeContained`):
//! names are walked sorted, a folder hashes as `D\0<rel>\0` and a file as
//! `F\0<rel>\0<size>\0<bytes>\0`, depth, entry, file and byte limits bound the
//! walk, and a link is either skipped or makes the tree invalid.

use std::fs::Metadata;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// A copy reads 64 KiB at a time (Orca `SKILL_COPY_IO_CHUNK_BYTES`).
const IO_CHUNK_BYTES: usize = 64 * 1024;

/// Bounds of one skill tree (Orca `SkillCopyLimits`). The values are the
/// package rules of `shared/skills/packages/skill-package-manifest.ts` — at
/// most 512 files, 4 MiB each, 32 MiB in all, 16 path segments — which is the
/// closest evidence the sparse checkout holds for Orca's
/// `SKILL_PACKAGE_OBSERVATION_LIMITS`; the entry bound has no value there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeLimits {
    pub maximum_depth: usize,
    pub maximum_entries: usize,
    pub maximum_files: usize,
    pub maximum_single_file_bytes: u64,
    pub maximum_total_bytes: u64,
}

/// The limits a skill must fit to be copied or installed.
pub const SKILL_TREE_LIMITS: TreeLimits = TreeLimits {
    maximum_depth: 16,
    maximum_entries: 1024,
    maximum_files: 512,
    maximum_single_file_bytes: 4 * 1024 * 1024,
    maximum_total_bytes: 32 * 1024 * 1024,
};

/// Why a tree could not be digested or copied (Orca `TreeWalkFailure`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeWalkFailure {
    /// A link or special file sits where only folders and files may.
    Invalid,
    /// A limit of [`TreeLimits`] was exceeded.
    Limit,
    /// Something could not be read.
    Unreadable,
}

impl std::fmt::Display for TreeWalkFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => write!(f, "a link or special file sits in the tree"),
            Self::Limit => write!(f, "a tree limit was exceeded"),
            Self::Unreadable => write!(f, "the tree could not be read"),
        }
    }
}

/// What a whole walk measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeDigest {
    pub digest: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

/// Whether an error is confirmed absence: `ENOENT` and `ENOTDIR` (Orca
/// `isDefinitiveAbsence`, `shared/errors/definitive-filesystem-absence`).
pub fn is_definitive_absence(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Whether a folder under `root` is a real one (Orca `realFolderUnderRoot`,
/// `main/filesystem/real-folder-under-root.ts`, outside the sparse checkout;
/// read off its call sites): `Real` when every segment is a folder that is
/// not a link and resolves under `real_root`, `Missing` when one is absent,
/// `Other` when one is a link, a file, or resolves elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderState {
    Real,
    Missing,
    Other,
}

pub fn real_folder_under_root(root: &Path, real_root: &Path, segments: &[&str]) -> FolderState {
    let mut expected = real_root.to_path_buf();
    let mut current = root.to_path_buf();
    for segment in segments {
        expected.push(segment);
        current.push(segment);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => return FolderState::Other,
            Ok(meta) if meta.is_dir() => match std::fs::canonicalize(&current) {
                Ok(resolved) if resolved == expected => {}
                _ => return FolderState::Other,
            },
            Ok(_) => return FolderState::Other,
            Err(error) if is_definitive_absence(&error) => return FolderState::Missing,
            Err(_) => return FolderState::Other,
        }
    }
    FolderState::Real
}

/// What a path is, told apart from an unreadable one (Orca `inspectPathState`).
#[derive(Debug)]
pub enum PathState {
    Present(std::fs::Metadata),
    Missing,
    Unreadable,
}

pub fn inspect_path(path: &Path) -> PathState {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => PathState::Present(meta),
        Err(error) if is_definitive_absence(&error) => PathState::Missing,
        Err(_) => PathState::Unreadable,
    }
}

/// Whether `path` is a real folder: a directory that is not a link and
/// resolves to itself (Orca `isRealContainedDir`).
pub fn is_real_contained_dir(path: &Path, meta: &std::fs::Metadata) -> bool {
    meta.is_dir()
        && !meta.file_type().is_symlink()
        && std::fs::canonicalize(path).is_ok_and(|resolved| resolved == path)
}

/// Make a symlink to a folder or to a file (Orca's `symlink(..., 'dir')`;
/// each platform decides what a folder link is).
pub fn make_symlink(target: &Path, link: &Path, directory: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = directory;
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        if directory {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link, directory);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "symlinks are unsupported",
        ))
    }
}

/// Permission bits of a file, for carrying the executable bit to a copy.
fn permission_mode(meta: &Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0o644
    }
}

/// The owner-writable permission bits of a mode, so a later cleanup never
/// fails on a read-only copy (Orca `mode | 0o200`).
fn writable_mode(mode: u32) -> u32 {
    mode | 0o200
}

/// The sorted names in a folder, every entry counted against `limits`.
fn sorted_names(
    dir: &Path,
    entries: &mut usize,
    limits: &TreeLimits,
) -> Result<Vec<String>, TreeWalkFailure> {
    let names = std::fs::read_dir(dir).map_err(|_| TreeWalkFailure::Unreadable)?;
    let mut out = Vec::new();
    for entry in names {
        let entry = entry.map_err(|_| TreeWalkFailure::Unreadable)?;
        *entries += 1;
        if *entries > limits.maximum_entries {
            return Err(TreeWalkFailure::Limit);
        }
        out.push(entry.file_name().to_string_lossy().into_owned());
    }
    // Code-unit order, as Orca's `compareCodeUnits` sorts (byte order here).
    out.sort();
    Ok(out)
}

#[derive(Default)]
struct WalkCounters {
    entries: usize,
    files: usize,
    total_bytes: u64,
}

impl WalkCounters {
    fn exceeds(&self, size: u64, limits: &TreeLimits) -> bool {
        self.files > limits.maximum_files
            || size > limits.maximum_single_file_bytes
            || self.total_bytes + size > limits.maximum_total_bytes
    }
}

/// Digest a tree: `allow_skipped_links` passes over links (a source may hold
/// some), otherwise one makes the tree [`TreeWalkFailure::Invalid`] (a copy
/// the user added a link to is no longer pristine).
pub fn digest_tree(
    root: &Path,
    allow_skipped_links: bool,
    limits: &TreeLimits,
) -> Result<TreeDigest, TreeWalkFailure> {
    let mut hash = Sha256::new();
    let mut counters = WalkCounters::default();
    walk(
        root,
        "",
        0,
        allow_skipped_links,
        limits,
        &mut counters,
        &mut |bytes| {
            hash.update(bytes);
        },
        None,
    )?;
    Ok(TreeDigest {
        digest: hex(&hash.finalize()),
        file_count: counters.files,
        total_bytes: counters.total_bytes,
    })
}

/// Copy a tree into `destination`, which must not exist, hashing what is
/// written; the digest equals [`digest_tree`] of the source without links.
/// Links in the source are skipped, never copied (Orca
/// `copySkillTreeContained`: "never copies symlinks inside skills"); a special
/// file fails the copy, and a failed copy leaves nothing behind.
pub fn copy_tree(
    source: &Path,
    destination: &Path,
    limits: &TreeLimits,
) -> Result<TreeDigest, TreeWalkFailure> {
    if std::fs::symlink_metadata(destination).is_ok() {
        return Err(TreeWalkFailure::Unreadable);
    }
    let mut hash = Sha256::new();
    let mut counters = WalkCounters::default();
    let outcome = walk(
        source,
        "",
        0,
        true,
        limits,
        &mut counters,
        &mut |bytes| {
            hash.update(bytes);
        },
        Some(destination),
    );
    match outcome {
        Ok(()) => Ok(TreeDigest {
            digest: hex(&hash.finalize()),
            file_count: counters.files,
            total_bytes: counters.total_bytes,
        }),
        Err(failure) => {
            let _ = std::fs::remove_dir_all(destination);
            Err(failure)
        }
    }
}

/// One pass over a tree: each folder and file is reported to `hash` (the
/// framing bytes, then each file's content), and each file is copied to its
/// twin under `destination` when one is given.
fn walk(
    dir: &Path,
    rel_prefix: &str,
    depth: usize,
    allow_skipped_links: bool,
    limits: &TreeLimits,
    counters: &mut WalkCounters,
    hash: &mut dyn FnMut(&[u8]),
    destination: Option<&Path>,
) -> Result<(), TreeWalkFailure> {
    if depth > limits.maximum_depth {
        return Err(TreeWalkFailure::Limit);
    }
    if let Some(destination) = destination {
        // Non-recursive: refuses a pre-existing file, folder or link at every level.
        std::fs::create_dir(destination).map_err(|_| TreeWalkFailure::Unreadable)?;
    }
    for name in sorted_names(dir, &mut counters.entries, limits)? {
        let full = dir.join(&name);
        let rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let meta = std::fs::symlink_metadata(&full).map_err(|_| TreeWalkFailure::Unreadable)?;
        if meta.file_type().is_symlink() {
            if allow_skipped_links {
                continue;
            }
            return Err(TreeWalkFailure::Invalid);
        }
        if meta.is_dir() {
            hash(format!("D\0{rel}\0").as_bytes());
            walk(
                &full,
                &rel,
                depth + 1,
                allow_skipped_links,
                limits,
                counters,
                hash,
                destination
                    .map(|destination| destination.join(&name))
                    .as_deref(),
            )?;
        } else if meta.is_file() {
            counters.files += 1;
            let size = meta.len();
            if counters.exceeds(size, limits) {
                return Err(TreeWalkFailure::Limit);
            }
            hash(format!("F\0{rel}\0{size}\0").as_bytes());
            stream_file(
                &full,
                size,
                limits,
                counters,
                hash,
                destination.map(|destination| destination.join(&name)),
                permission_mode(&meta),
            )?;
            hash(b"\0");
        } else if !allow_skipped_links {
            return Err(TreeWalkFailure::Invalid);
        }
    }
    Ok(())
}

/// Stream one file through the hash, writing each chunk to `copy_to` when
/// given; a file that is not `size` bytes by the end of the read fails.
fn stream_file(
    src: &Path,
    size: u64,
    limits: &TreeLimits,
    counters: &mut WalkCounters,
    hash: &mut dyn FnMut(&[u8]),
    copy_to: Option<PathBuf>,
    mode: u32,
) -> Result<(), TreeWalkFailure> {
    if size > limits.maximum_single_file_bytes
        || size
            > limits
                .maximum_total_bytes
                .saturating_sub(counters.total_bytes)
    {
        return Err(TreeWalkFailure::Limit);
    }
    let mut input = std::fs::File::open(src).map_err(|_| TreeWalkFailure::Unreadable)?;
    let mut output = match &copy_to {
        Some(copy_to) => Some(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(copy_to)
                .map_err(|_| TreeWalkFailure::Unreadable)?,
        ),
        None => None,
    };
    if let Some(output) = output.as_ref() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output
                .set_permissions(std::fs::Permissions::from_mode(writable_mode(mode)))
                .map_err(|_| TreeWalkFailure::Unreadable)?;
        }
        #[cfg(not(unix))]
        {
            let _ = (output, mode);
        }
    }
    let mut buffer = vec![0u8; IO_CHUNK_BYTES];
    let mut read_total = 0u64;
    loop {
        let read = input
            .read(&mut buffer)
            .map_err(|_| TreeWalkFailure::Unreadable)?;
        if read == 0 {
            break;
        }
        read_total += read as u64;
        if read_total > size {
            return Err(TreeWalkFailure::Unreadable);
        }
        hash(&buffer[..read]);
        if let Some(output) = output.as_mut()
            && let Err(error) = output.write_all(&buffer[..read])
        {
            let _ = error;
            return Err(TreeWalkFailure::Unreadable);
        }
    }
    if read_total != size {
        return Err(TreeWalkFailure::Unreadable);
    }
    counters.total_bytes += read_total;
    Ok(())
}

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Write a file so a reader sees either the old content or the new: a
/// sibling temporary, flushed, then renamed over the target (Orca
/// `writeFileDurable`, `main/filesystem/durable-file-write`).
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().map_or_else(
        || "file".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let temporary = parent.join(format!(
        ".{name}.autonomics-tmp-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let write = || -> io::Result<()> {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()
    };
    match write() {
        Ok(()) => match std::fs::rename(&temporary, path) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(&temporary);
                Err(error)
            }
        },
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// Remove a file, a link, or a whole folder (Orca's `rm(path, { recursive:
/// true, force: true })`): something already missing is no error.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
            std::fs::remove_dir_all(path)
        }
        Ok(_) => std::fs::remove_file(path),
        Err(error) if is_definitive_absence(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn framed(parts: &[&[u8]]) -> String {
        let mut hash = Sha256::new();
        for part in parts {
            hash.update(part);
        }
        hex(&hash.finalize())
    }

    #[test]
    fn digest_hashes_folders_and_files_and_copy_reproduces_it() {
        let base = tempfile::tempdir().unwrap();
        let source = base.path().join("skill");
        write(&source.join("SKILL.md"), "---\nname: x\n---\n");
        write(&source.join("references").join("b.md"), "b");
        write(&source.join("references").join("a.md"), "aaa");
        write(&source.join("z.bin"), "\u{0}\u{1}bytes");
        let digest = digest_tree(&source, false, &SKILL_TREE_LIMITS).unwrap();
        assert_eq!(digest.file_count, 4);
        assert_eq!(digest.total_bytes, 16 + 1 + 3 + 7);
        assert_eq!(digest.digest.len(), 64);
        // Framing: `D\0<rel>\0` and `F\0<rel>\0<size>\0<bytes>\0`, in sorted order.
        assert_eq!(
            digest.digest,
            framed(&[
                // Names in code-unit order: uppercase first.
                format!("F\0SKILL.md\0{}\0", "---\nname: x\n---\n".len()).as_bytes(),
                b"---\nname: x\n---\n\0",
                b"D\0references\0",
                format!("F\0references/a.md\0{}\0", 3).as_bytes(),
                b"aaa\0",
                format!("F\0references/b.md\0{}\0", 1).as_bytes(),
                b"b\0",
                format!("F\0z.bin\0{}\0", 7).as_bytes(),
                "\0\u{1}bytes\0".as_bytes(),
            ])
        );
        let copy = base.path().join("copy");
        assert_eq!(
            copy_tree(&source, &copy, &SKILL_TREE_LIMITS).unwrap(),
            digest
        );
        assert_eq!(
            digest_tree(&copy, false, &SKILL_TREE_LIMITS).unwrap(),
            digest
        );
        assert_eq!(
            std::fs::read(copy.join("z.bin")).unwrap(),
            "\0\u{1}bytes".as_bytes()
        );
        // A copy is never made over an existing path.
        assert_eq!(
            copy_tree(&source, &copy, &SKILL_TREE_LIMITS),
            Err(TreeWalkFailure::Unreadable)
        );
        // A modified copy is no longer pristine.
        write(&copy.join("z.bin"), "changed");
        assert_ne!(
            digest_tree(&copy, false, &SKILL_TREE_LIMITS)
                .unwrap()
                .digest,
            digest.digest
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_skipped_or_invalid_and_limits_hold() {
        let base = tempfile::tempdir().unwrap();
        let skill = base.path().join("skill");
        write(&skill.join("SKILL.md"), "xxxxx");
        std::os::unix::fs::symlink(skill.join("SKILL.md"), skill.join("link.md")).unwrap();
        std::os::unix::fs::symlink(&skill, skill.join("link-dir")).unwrap();
        assert_eq!(
            digest_tree(&skill, false, &SKILL_TREE_LIMITS),
            Err(TreeWalkFailure::Invalid)
        );
        assert_eq!(
            digest_tree(&skill, true, &SKILL_TREE_LIMITS)
                .unwrap()
                .file_count,
            1
        );
        let copy = base.path().join("copy");
        assert_eq!(
            copy_tree(&skill, &copy, &SKILL_TREE_LIMITS)
                .unwrap()
                .file_count,
            1
        );
        assert!(
            std::fs::symlink_metadata(copy.join("link.md")).is_err(),
            "a link is never copied"
        );
        assert!(std::fs::symlink_metadata(copy.join("link-dir")).is_err());

        let two = base.path().join("two");
        write(&two.join("a.md"), "12345");
        write(&two.join("b.md"), "12345");
        let single = TreeLimits {
            maximum_single_file_bytes: 4,
            ..SKILL_TREE_LIMITS
        };
        assert_eq!(
            digest_tree(&two, true, &single),
            Err(TreeWalkFailure::Limit)
        );
        let total = TreeLimits {
            maximum_total_bytes: 9,
            ..SKILL_TREE_LIMITS
        };
        assert_eq!(digest_tree(&two, true, &total), Err(TreeWalkFailure::Limit));
        assert_eq!(
            digest_tree(
                &two,
                true,
                &TreeLimits {
                    maximum_total_bytes: 10,
                    ..SKILL_TREE_LIMITS
                }
            )
            .unwrap()
            .file_count,
            2
        );
        let files = TreeLimits {
            maximum_files: 1,
            ..SKILL_TREE_LIMITS
        };
        assert_eq!(digest_tree(&two, true, &files), Err(TreeWalkFailure::Limit));
        let entries = TreeLimits {
            maximum_entries: 1,
            ..SKILL_TREE_LIMITS
        };
        assert_eq!(
            digest_tree(&two, true, &entries),
            Err(TreeWalkFailure::Limit)
        );

        // Twenty folders deep is past the depth bound; sixteen is inside it.
        let deep = base.path().join("deep");
        let mut at = deep.clone();
        for index in 0..20 {
            at.push(format!("d{index}"));
        }
        write(&at, "leaf");
        assert_eq!(
            digest_tree(&deep, true, &SKILL_TREE_LIMITS),
            Err(TreeWalkFailure::Limit)
        );
        let sixteen = base.path().join("sixteen");
        let mut at = sixteen.clone();
        for index in 0..15 {
            at.push(format!("d{index}"));
        }
        write(&at, "leaf");
        assert_eq!(
            digest_tree(&sixteen, true, &SKILL_TREE_LIMITS)
                .unwrap()
                .file_count,
            1
        );
        assert_eq!(
            digest_tree(&base.path().join("missing"), true, &SKILL_TREE_LIMITS),
            Err(TreeWalkFailure::Unreadable)
        );
        // A failed copy leaves nothing behind; a complete one keeps the executable bit.
        let target = base.path().join("target");
        assert_eq!(
            copy_tree(&deep, &target, &SKILL_TREE_LIMITS),
            Err(TreeWalkFailure::Limit)
        );
        assert!(std::fs::symlink_metadata(&target).is_err());
        let executable = base.path().join("executable");
        write(&executable.join("run.sh"), "exit 0");
        let mut permissions = std::fs::metadata(executable.join("run.sh"))
            .unwrap()
            .permissions();
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(0o500);
        std::fs::set_permissions(executable.join("run.sh"), permissions).unwrap();
        let copied = base.path().join("copied");
        copy_tree(&executable, &copied, &SKILL_TREE_LIMITS).unwrap();
        let mode = std::fs::metadata(copied.join("run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "owner-writable, executable bit kept");
    }

    #[test]
    fn atomic_writes_and_removals() {
        let base = tempfile::tempdir().unwrap();
        let path = base.path().join("nested").join("file.json");
        write_file_atomic(&path, b"one").unwrap();
        write_file_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1,
            "no temporary left behind"
        );
        remove_tree(&path).unwrap();
        remove_tree(&path).unwrap();
        std::fs::create_dir_all(base.path().join("tree").join("inner")).unwrap();
        write(&base.path().join("tree").join("inner").join("x"), "x");
        remove_tree(&base.path().join("tree")).unwrap();
        assert!(std::fs::symlink_metadata(base.path().join("tree")).is_err());
        assert_eq!(
            hex(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(is_definitive_absence(&io::Error::from(
            io::ErrorKind::NotFound
        )));
        assert!(!is_definitive_absence(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
    }
}
