//! Sandboxed local-directory file primitives.
//!
//! A [`LocalStore`] owns one directory on the host filesystem, its *root*.
//! Every operation addresses a file by a `/`-separated path relative to that
//! root. Paths are normalized lexically, a `..` that would climb past the
//! root is rejected, and a symlink that leaves the root is refused as well.
//! Nothing outside the root is reachable through a store.
//!
//! Writes are atomic: bytes land in a sibling temporary file that is renamed
//! over the destination, so a reader sees either the old or the new file and
//! never a partial one. A per-path lock pairs writers with the readers of
//! this store so a replacement never interleaves with a ranged read.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::{Instant, SystemTime};

use bytes::Bytes;
use futures::Stream;
use sha2::Digest;
use thiserror::Error;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock as AsyncRwLock};

pub mod error;
pub mod uri;
pub mod workspace;

const STREAM_CHUNK: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum LocalFsError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("already exists: {0}")]
    AlreadyExists(String),
    #[error("invalid path {0:?}: {1}")]
    InvalidPath(String, &'static str),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("is a directory: {0}")]
    IsDirectory(String),
    #[error("not a directory: {0}")]
    NotDirectory(String),
    #[error("not empty: {0}")]
    NotEmpty(String),
    #[error("protected workspace path: {0}")]
    Protected(String),
    #[error("upload of {0} failed: {1}")]
    Upload(String, String),
    #[error("file {path} is larger than the {limit}-byte upload limit")]
    TooLarge { path: String, limit: u64 },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl LocalFsError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound(_))
    }

    /// Whether a workspace rule, and not the filesystem, refused the call.
    pub fn is_protected(&self) -> bool {
        matches!(self, Self::Protected(_))
    }
}

pub type Result<T> = std::result::Result<T, LocalFsError>;

/// Map an I/O failure for `path` onto the error enum.
pub(crate) fn io_error(path: &str, error: std::io::Error) -> LocalFsError {
    match error.kind() {
        std::io::ErrorKind::NotFound => LocalFsError::NotFound(path.to_owned()),
        std::io::ErrorKind::AlreadyExists => LocalFsError::AlreadyExists(path.to_owned()),
        std::io::ErrorKind::PermissionDenied => LocalFsError::PermissionDenied(error.to_string()),
        _ => LocalFsError::Io(error),
    }
}

/// One directory entry, as reported by [`LocalStore::stat`] and [`LocalStore::list_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEntry {
    /// Path relative to the store root, without a leading slash.
    pub path: String,
    pub is_dir: bool,
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// A store rooted at one host directory. Clones share the per-path locks.
#[derive(Clone)]
pub struct LocalStore {
    root: PathBuf,
    path_locks: Arc<RwLock<HashMap<PathBuf, Arc<AsyncRwLock<()>>>>>,
    /// Keeps a temporary root alive until the last clone is dropped.
    _temp_guard: Arc<Option<tempfile::TempDir>>,
}

impl std::fmt::Debug for LocalStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalStore")
            .field("root", &self.root)
            .finish()
    }
}

/// Lexically normalize a store-relative path. `..` is folded; climbing past
/// the root is refused rather than clamped.
pub(crate) fn normalize(path: &str) -> Result<PathBuf> {
    let mut stack: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop().ok_or(LocalFsError::InvalidPath(
                    path.to_owned(),
                    "escapes the store root",
                ))?;
            }
            segment => stack.push(segment),
        }
    }
    Ok(stack.iter().collect())
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

fn entry_of(relative: &str, metadata: &std::fs::Metadata) -> LocalEntry {
    LocalEntry {
        path: relative.trim_start_matches('/').to_owned(),
        is_dir: metadata.is_dir(),
        len: if metadata.is_dir() { 0 } else { metadata.len() },
        modified: metadata.modified().ok(),
    }
}

/// Read at most `limit` bytes of a file starting at `offset`, in chunks.
struct FileChunks {
    file: std::fs::File,
    /// Length of the whole file, not of the remaining range.
    len: u64,
    remaining: u64,
}

impl FileChunks {
    fn open(host: &Path, offset: u64, limit: u64) -> Result<Self> {
        let mut file = std::fs::File::open(host).map_err(|e| io_error(&shown(host), e))?;
        let metadata = file.metadata().map_err(|e| io_error(&shown(host), e))?;
        if metadata.is_dir() {
            return Err(LocalFsError::IsDirectory(shown(host)));
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| io_error(&shown(host), e))?;
        let len = metadata.len();
        Ok(Self {
            file,
            len,
            remaining: limit.min(len.saturating_sub(offset)),
        })
    }

    fn next_chunk(&mut self) -> Result<Option<Bytes>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let want = self.remaining.min(STREAM_CHUNK as u64) as usize;
        let mut buffer = vec![0u8; want];
        let mut filled = 0usize;
        while filled < buffer.len() {
            match self.file.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(LocalFsError::Io(e)),
            }
        }
        self.remaining -= filled as u64;
        buffer.truncate(filled);
        Ok(Some(Bytes::from(buffer)))
    }
}

/// A chunk stream that keeps the file's read lock until it is exhausted.
///
/// Each poll issues one synchronous read of at most [`STREAM_CHUNK`] bytes.
/// The lock must outlive the file handle, which rules out moving the read to
/// the blocking pool per chunk; at this size the read is a page-cache copy.
/// The lock is released as soon as the stream yields `None`, so a caller
/// that keeps the finished stream around does not block later writers.
struct LockedChunks {
    chunks: FileChunks,
    guard: Option<OwnedRwLockReadGuard<()>>,
}

impl Stream for LockedChunks {
    type Item = Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.chunks.remaining == 0 {
            self.guard = None;
            return Poll::Ready(None);
        }
        Poll::Ready(match self.chunks.next_chunk() {
            Ok(Some(chunk)) => Some(Ok(chunk)),
            other => {
                self.guard = None;
                other.transpose()
            }
        })
    }
}

/// An open read: its length and its locked chunk stream.
struct OpenedRead {
    len: u64,
    stream: LockedChunks,
}

/// Run a blocking filesystem closure on the blocking thread pool.
async fn blocking<T, F>(f: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .expect("filesystem task panicked")
}

impl LocalStore {
    /// Address `root` without creating it. The directory is materialized by
    /// the first write or by an explicit [`Self::ensure_root`].
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let root = if root.is_absolute() {
            root
        } else {
            std::env::current_dir().unwrap_or_default().join(root)
        };
        Self {
            root,
            path_locks: Arc::new(RwLock::new(HashMap::new())),
            _temp_guard: Arc::new(None),
        }
    }

    /// A store in a fresh temporary directory, removed when the last clone
    /// is dropped.
    pub fn new_temp() -> Self {
        let temp = tempfile::tempdir().expect("failed to create temp dir");
        Self {
            root: temp.path().to_path_buf(),
            path_locks: Arc::new(RwLock::new(HashMap::new())),
            _temp_guard: Arc::new(Some(temp)),
        }
    }

    /// The configured root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Create the root directory if it does not exist yet.
    pub fn ensure_root(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root).map_err(|e| io_error(&shown(&self.root), e))
    }

    /// Fold `path` and return it relative to the root.
    fn relative(&self, path: &str) -> Result<PathBuf> {
        if path.contains('\0') {
            return Err(LocalFsError::InvalidPath(
                path.to_owned(),
                "contains a NUL byte",
            ));
        }
        normalize(path)
    }

    /// Where the root lives once symlinks are followed. The root itself may
    /// be a symlink, and it need not exist yet.
    fn physical_root(&self) -> PathBuf {
        if let Ok(resolved) = std::fs::canonicalize(&self.root) {
            return resolved;
        }
        let mut existing = self.root.as_path();
        let mut tail = Vec::new();
        while std::fs::symlink_metadata(existing).is_err() {
            match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    tail.push(name.to_os_string());
                    existing = parent;
                }
                _ => break,
            }
        }
        let mut physical =
            std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
        for name in tail.into_iter().rev() {
            physical.push(name);
        }
        physical
    }

    /// Host path of `relative` after the sandbox checks. The path need not
    /// exist; the part of it that does must resolve inside the root.
    fn host_path(&self, relative: PathBuf) -> Result<PathBuf> {
        if relative.as_os_str().is_empty() {
            return Err(LocalFsError::InvalidPath(
                "/".to_owned(),
                "addresses the store root itself",
            ));
        }
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(LocalFsError::InvalidPath(
                relative.display().to_string(),
                "is not a plain relative path",
            ));
        }
        let full = self.root.join(&relative);
        let mut existing = full.as_path();
        while std::fs::symlink_metadata(existing).is_err() {
            match existing.parent() {
                Some(parent) if parent.starts_with(&self.root) => existing = parent,
                _ => break,
            }
        }
        match std::fs::canonicalize(existing) {
            Ok(resolved) if !resolved.starts_with(self.physical_root()) => {
                Err(LocalFsError::InvalidPath(
                    relative.display().to_string(),
                    "resolves outside the store root through a symlink",
                ))
            }
            _ => Ok(full),
        }
    }

    /// Host path of a store-relative path. Use for zero-copy reads by
    /// callers outside the store's locking; writes must go through the store.
    pub fn local_path(&self, path: &str) -> Result<PathBuf> {
        self.host_path(self.relative(path)?)
    }

    fn object_lock(&self, relative: &Path) -> Arc<AsyncRwLock<()>> {
        if let Some(lock) = self
            .path_locks
            .read()
            .expect("path lock map poisoned")
            .get(relative)
        {
            return lock.clone();
        }
        self.path_locks
            .write()
            .expect("path lock map poisoned")
            .entry(relative.to_path_buf())
            .or_default()
            .clone()
    }

    /// Atomically replace `path` with `content`.
    pub async fn write_bytes(&self, path: &str, content: Vec<u8>) -> Result<()> {
        let relative = self.relative(path)?;
        let _guard = self.object_lock(&relative).write_owned().await;
        let host = self.host_path(relative)?;
        stage(&host, &content, true).await
    }

    /// Install `content` only when `path` is absent. An existing file is
    /// never overwritten.
    pub async fn write_bytes_if_absent(&self, path: &str, content: Vec<u8>) -> Result<()> {
        let relative = self.relative(path)?;
        let _guard = self.object_lock(&relative).write_owned().await;
        let host = self.host_path(relative)?;
        if host.exists() {
            return Err(LocalFsError::AlreadyExists(path.to_owned()));
        }
        stage(&host, &content, false).await
    }

    /// Replace a small regular file only while its bytes still match `expected`.
    /// With no expected bytes, install the file only if the path is absent.
    pub async fn compare_exchange_bytes(
        &self,
        path: &str,
        expected: Option<&[u8]>,
        content: Vec<u8>,
    ) -> Result<bool> {
        let relative = self.relative(path)?;
        let guard = self.object_lock(&relative).write_owned().await;
        let host = self.host_path(relative)?;
        let expected = expected.map(<[u8]>::to_vec);
        blocking(move || {
            let _guard = guard;
            let metadata = match std::fs::symlink_metadata(&host) {
                Ok(metadata) if expected.is_some() && metadata.is_file() => Some(metadata),
                Ok(_) => return Ok(false),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && expected.is_none() => None,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(io_error(&shown(&host), e)),
            };
            let staged = match stage_file(&host, &content, expected.is_none()) {
                Ok(staged) => staged,
                Err(LocalFsError::NotFound(_)) if expected.is_some() => return Ok(false),
                Err(e) => return Err(e),
            };
            if let (Some(metadata), Some(expected)) = (metadata, expected) {
                staged
                    .as_file()
                    .set_permissions(metadata.permissions())
                    .map_err(|e| io_error(&shown(&host), e))?;
                // Reopen after staging so a concurrent atomic replacement is visible.
                let latest = match std::fs::File::open(&host) {
                    Ok(file) => file,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                    Err(e) => return Err(io_error(&shown(&host), e)),
                };
                let mut current = Vec::new();
                latest
                    .take(expected.len() as u64 + 1)
                    .read_to_end(&mut current)
                    .map_err(|e| io_error(&shown(&host), e))?;
                if current != expected {
                    return Ok(false);
                }
                staged
                    .persist(&host)
                    .map_err(|e| io_error(&shown(&host), e.error))?;
            } else if let Err(e) = staged.persist_noclobber(&host) {
                if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                    return Ok(false);
                }
                return Err(io_error(&shown(&host), e.error));
            }
            Ok(true)
        })
        .await
    }

    /// Read a complete file.
    pub async fn read_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let mut opened = self.open(path, 0, u64::MAX).await?;
        let mut out = Vec::with_capacity(opened.len.min(1 << 20) as usize);
        use futures::StreamExt;
        while let Some(chunk) = opened.stream.next().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(out)
    }

    /// Read a byte range. A range past the end of the file yields a short or
    /// empty buffer.
    pub async fn read_range(&self, path: &str, range: std::ops::Range<u64>) -> Result<Bytes> {
        let limit = range.end.saturating_sub(range.start);
        let mut stream = self.open(path, range.start, limit).await?.stream;
        let mut out = Vec::new();
        use futures::StreamExt;
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(Bytes::from(out))
    }

    /// Stream a byte range. The stream keeps the file's read lock for as
    /// long as it is polled, so a concurrent replacement cannot interleave.
    pub async fn read_stream(
        &self,
        path: &str,
        range: std::ops::Range<u64>,
    ) -> Result<impl Stream<Item = Result<Bytes>> + Send + 'static + use<>> {
        let limit = range.end.saturating_sub(range.start);
        Ok(self.open(path, range.start, limit).await?.stream)
    }

    /// Read a complete file as a chunk stream together with its length. The
    /// length and the bytes come from one locked view of the file.
    pub async fn read_full_stream(
        &self,
        path: &str,
    ) -> Result<(
        u64,
        impl Stream<Item = Result<Bytes>> + Send + 'static + use<>,
    )> {
        let opened = self.open(path, 0, u64::MAX).await?;
        Ok((opened.len, opened.stream))
    }

    /// Open `path` under its read lock. `offset`/`limit` select the bytes
    /// the stream yields; `len` reports the whole file's length as observed
    /// under that same lock.
    async fn open(&self, path: &str, offset: u64, limit: u64) -> Result<OpenedRead> {
        let relative = self.relative(path)?;
        let guard = self.object_lock(&relative).read_owned().await;
        let host = self.host_path(relative)?;
        let chunks = blocking(move || FileChunks::open(&host, offset, limit)).await?;
        Ok(OpenedRead {
            len: chunks.len,
            stream: LockedChunks {
                chunks,
                guard: Some(guard),
            },
        })
    }

    /// Read at most `max_bytes` of a UTF-8 text file.
    pub async fn read_text_bounded(&self, path: &str, max_bytes: usize) -> Result<String> {
        let bytes = self.read_range(path, 0..max_bytes as u64).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A file's byte length.
    pub async fn content_length(&self, path: &str) -> Result<u64> {
        let relative = self.relative(path)?;
        let _guard = self.object_lock(&relative).read_owned().await;
        let host = self.host_path(relative)?;
        blocking(move || {
            let metadata = std::fs::metadata(&host).map_err(|e| io_error(&shown(&host), e))?;
            if metadata.is_dir() {
                return Err(LocalFsError::IsDirectory(shown(&host)));
            }
            Ok(metadata.len())
        })
        .await
    }

    /// Type a file: `metadata.is_dir()` tells directories from files.
    pub async fn stat(&self, path: &str) -> Result<LocalEntry> {
        let relative = self.relative(path)?;
        let _guard = self.object_lock(&relative).read_owned().await;
        let host = self.host_path(relative)?;
        let name = path.to_owned();
        blocking(move || {
            let metadata = std::fs::metadata(&host).map_err(|e| io_error(&name, e))?;
            Ok(entry_of(&name, &metadata))
        })
        .await
    }

    /// List one directory, sorted by name. `recursive` walks subdirectories.
    pub async fn list_dir(&self, path: &str, recursive: bool) -> Result<Vec<LocalEntry>> {
        let relative = self.relative(path)?;
        // The empty path addresses the root directory itself.
        let host = if relative.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.host_path(relative)?
        };
        let root = self.root.clone();
        blocking(move || {
            if !host.is_dir() {
                return match std::fs::symlink_metadata(&host) {
                    Ok(_) => Err(LocalFsError::NotDirectory(name_of(&host, &root))),
                    Err(e) => Err(io_error(&name_of(&host, &root), e)),
                };
            }
            let mut entries = Vec::new();
            let mut pending = vec![host];
            while let Some(dir) = pending.pop() {
                let read = std::fs::read_dir(&dir).map_err(|e| io_error(&shown(&dir), e))?;
                for entry in read {
                    let entry = entry.map_err(|e| io_error(&shown(&dir), e))?;
                    let metadata = entry
                        .metadata()
                        .map_err(|e| io_error(&shown(&entry.path()), e))?;
                    let is_dir = metadata.is_dir();
                    entries.push(entry_of(&name_of(&entry.path(), &root), &metadata));
                    if recursive && is_dir {
                        pending.push(entry.path());
                    }
                }
            }
            entries.sort_by(|a, b| a.path.cmp(&b.path));
            Ok(entries)
        })
        .await
    }

    /// Hash a file with sha256 in bounded chunks. Returns `(size, digest)`.
    pub async fn sha256(&self, path: &str) -> Result<(u64, String)> {
        self.sha256_with_progress(path, |_, _| {}).await
    }

    pub async fn sha256_with_progress(
        &self,
        path: &str,
        progress: impl Fn(u64, u64),
    ) -> Result<(u64, String)> {
        let mut opened = self.open(path, 0, u64::MAX).await?;
        let size = opened.len;
        let mut hasher = sha2::Sha256::new();
        let mut hashed = 0u64;
        let mut last = Instant::now();
        progress(0, size);
        use futures::StreamExt;
        while let Some(chunk) = opened.stream.next().await {
            let chunk = chunk?;
            hasher.update(&chunk);
            hashed += chunk.len() as u64;
            if last.elapsed() >= std::time::Duration::from_secs(1) {
                progress(hashed, size);
                last = Instant::now();
            }
        }
        progress(hashed, size);
        if hashed != size {
            return Err(LocalFsError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "file changed length while hashing",
            )));
        }
        Ok((size, format!("{:x}", hasher.finalize())))
    }

    /// Delete a file or directory. A missing path is not an error.
    pub async fn delete(&self, path: &str) -> Result<()> {
        let relative = self.relative(path)?;
        let _guard = self.object_lock(&relative).write_owned().await;
        let host = self.host_path(relative)?;
        blocking(move || match std::fs::symlink_metadata(&host) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_error(&shown(&host), e)),
            Ok(metadata) if metadata.is_dir() => {
                std::fs::remove_dir_all(&host).map_err(|e| io_error(&shown(&host), e))
            }
            Ok(_) => std::fs::remove_file(&host).map_err(|e| io_error(&shown(&host), e)),
        })
        .await
    }

    /// Create a directory and any missing parent.
    pub fn create_dir(&self, path: &str) -> Result<()> {
        let host = self.host_path(self.relative(path)?)?;
        std::fs::create_dir_all(&host).map_err(|e| io_error(&shown(&host), e))
    }

    /// Rename or move `from` onto `to`, replacing `to` when it is a file.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let source = self.host_path(self.relative(from)?)?;
        let target = self.host_path(self.relative(to)?)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io_error(&shown(parent), e))?;
        }
        std::fs::rename(&source, &target).map_err(|e| io_error(&shown(&target), e))
    }

    /// Open a streaming atomic writer for `path`. Nothing is visible at
    /// `path` until [`AtomicLocalWriter::commit`] renames the staged file.
    pub async fn atomic_writer(&self, path: &str) -> Result<AtomicLocalWriter> {
        let relative = self.relative(path)?;
        let lock = self.object_lock(&relative).write_owned().await;
        let host = self.host_path(relative)?;
        let open_at = host.clone();
        let staged = blocking(move || -> Result<tempfile::NamedTempFile> {
            let parent = open_at.parent().ok_or_else(|| {
                LocalFsError::InvalidPath(shown(&open_at), "has no parent directory")
            })?;
            std::fs::create_dir_all(parent).map_err(|e| io_error(&shown(parent), e))?;
            tempfile::NamedTempFile::new_in(parent).map_err(|e| io_error(&shown(parent), e))
        })
        .await?;
        Ok(AtomicLocalWriter {
            staged: Some(staged),
            host,
            bytes_written: 0,
            _lock: lock,
        })
    }
}

/// Write `content` to a sibling temporary file and install it at `host`.
/// Called with the destination's write lock held.
async fn stage(host: &Path, content: &[u8], replace: bool) -> Result<()> {
    let host = host.to_path_buf();
    let content = content.to_vec();
    blocking(move || {
        let staging = stage_file(&host, &content, true)?;
        if replace {
            staging
                .persist(&host)
                .map_err(|e| io_error(&shown(&host), e.error))?;
        } else {
            staging
                .persist_noclobber(&host)
                .map_err(|e| io_error(&shown(&host), e.error))?;
        }
        Ok(())
    })
    .await
}

fn stage_file(
    host: &Path,
    content: &[u8],
    create_parents: bool,
) -> Result<tempfile::NamedTempFile> {
    let parent = host
        .parent()
        .ok_or_else(|| LocalFsError::InvalidPath(shown(host), "has no parent directory"))?;
    if create_parents {
        std::fs::create_dir_all(parent).map_err(|e| io_error(&shown(parent), e))?;
    }
    let mut staging =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| io_error(&shown(parent), e))?;
    staging
        .write_all(content)
        .and_then(|()| staging.as_file().sync_all())
        .map_err(|e| io_error(&shown(host), e))?;
    Ok(staging)
}

fn name_of(host: &Path, root: &Path) -> String {
    host.strip_prefix(root)
        .map(shown)
        .unwrap_or_else(|_| shown(host))
}

fn finished(host: &Path) -> LocalFsError {
    LocalFsError::InvalidPath(shown(host), "writer already finished")
}

/// Streaming atomic writer returned by [`LocalStore::atomic_writer`].
pub struct AtomicLocalWriter {
    staged: Option<tempfile::NamedTempFile>,
    host: PathBuf,
    bytes_written: u64,
    _lock: OwnedRwLockWriteGuard<()>,
}

impl AtomicLocalWriter {
    /// Append the next sequential chunk. Peak memory is bounded by the
    /// caller's chunk size, not by the complete file size.
    pub async fn write(&mut self, chunk: impl Into<Bytes>) -> Result<()> {
        let chunk = chunk.into();
        let bytes = chunk.len() as u64;
        let mut file = self
            .staged
            .as_ref()
            .ok_or_else(|| finished(&self.host))?
            .as_file()
            .try_clone()
            .map_err(|e| io_error(&shown(&self.host), e))?;
        blocking(move || file.write_all(&chunk).map_err(LocalFsError::Io)).await?;
        self.bytes_written += bytes;
        Ok(())
    }

    /// Bytes handed to the writer so far.
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Flush the staged file and atomically install it at the destination.
    pub async fn commit(mut self) -> Result<u64> {
        let staged = self.staged.take();
        let host = self.host.clone();
        let written = self.bytes_written;
        blocking(move || {
            let staged = staged.ok_or_else(|| finished(&host))?;
            staged
                .as_file()
                .sync_all()
                .map_err(|e| io_error(&shown(&host), e))?;
            staged
                .persist(&host)
                .map_err(|e| io_error(&shown(&host), e.error))?;
            Ok(written)
        })
        .await
    }

    /// Discard the staged file and leave the destination untouched.
    pub async fn abort(mut self) -> Result<()> {
        // Dropping the temporary file removes it.
        drop(self.staged.take());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
