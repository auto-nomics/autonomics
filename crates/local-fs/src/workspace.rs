//! Workspace-scoped file operations on a [`LocalStore`].
//!
//! A [`WorkspaceFiles`] is a store plus the list of paths, relative to the
//! root, that stay untouched: the workspace root itself is never writable
//! through a store, and every protected path refuses writes, renames, deletes
//! and directory creation. The check is made twice, lexically and again once
//! symlinks are followed, so a link that points into a protected area is
//! refused too.
//!
//! Reads stay plain [`LocalStore`] reads. A path whose existing part resolves
//! outside the root (a link to another directory, for instance) is readable
//! only through its host path, never through the store.

use std::collections::HashSet;
use std::fmt::Display;
use std::path::{Path, PathBuf};

use bytes::Bytes;
use futures::{Stream, StreamExt};

use crate::{LocalEntry, LocalFsError, LocalStore, Result, io_error as io_err, normalize};

/// Default cap on one uploaded file.
pub const DEFAULT_MAX_UPLOAD_BYTES: u64 = 256 * 1024 * 1024;

/// A workspace directory with its protected paths.
#[derive(Clone, Debug)]
pub struct WorkspaceFiles {
    store: LocalStore,
    protected: Vec<PathBuf>,
    max_upload_bytes: u64,
}

impl WorkspaceFiles {
    /// Address the workspace at `root`. `protected` paths are relative to
    /// the root; an empty or root-climbing entry makes this return an error.
    pub fn new(
        root: impl Into<PathBuf>,
        protected: impl IntoIterator<Item = String>,
    ) -> Result<Self> {
        let mut seen = HashSet::new();
        let mut list = Vec::new();
        for raw in protected {
            let path = normalize(&raw)?;
            if path.as_os_str().is_empty() {
                return Err(LocalFsError::InvalidPath(
                    raw,
                    "the workspace root is always protected",
                ));
            }
            if seen.insert(path.clone()) {
                list.push(path);
            }
        }
        Ok(Self {
            store: LocalStore::new(root),
            protected: list,
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
        })
    }

    /// The store every operation goes through.
    pub fn store(&self) -> &LocalStore {
        &self.store
    }

    /// Cap on one uploaded file.
    pub fn with_max_upload_bytes(mut self, limit: u64) -> Self {
        self.max_upload_bytes = limit;
        self
    }

    /// Why `path` cannot be written, renamed or deleted, if it cannot.
    pub fn check_writable(&self, path: &str) -> Result<()> {
        // A store reads `/a/b` as `a/b`; a write must not be redirected that
        // way, since the caller meant a path outside the workspace.
        if path.trim_start_matches(' ').starts_with('/') {
            return Err(LocalFsError::InvalidPath(
                path.to_owned(),
                "is absolute; paths are relative to the workspace",
            ));
        }
        let relative = normalize(path)?;
        if relative.as_os_str().is_empty() {
            return Err(LocalFsError::InvalidPath(
                "/".to_owned(),
                "addresses the workspace root itself",
            ));
        }
        if self
            .protected
            .iter()
            .any(|protected| relative.starts_with(protected))
        {
            return Err(LocalFsError::Protected(relative.display().to_string()));
        }
        let resolved = self.resolved(&relative)?;
        for protected in &self.protected {
            if resolved.starts_with(self.resolved(protected)?) {
                return Err(LocalFsError::Protected(relative.display().to_string()));
            }
        }
        Ok(())
    }

    /// One directory listing, sorted by name.
    pub async fn list(&self, path: &str) -> Result<Vec<LocalEntry>> {
        self.store.list_dir(path, false).await
    }

    /// Write a stream to `path`, atomically. An existing file is replaced
    /// only when `overwrite` is set; a stream longer than the upload limit
    /// leaves nothing behind.
    pub async fn upload<S, E>(&self, path: &str, body: S, overwrite: bool) -> Result<LocalEntry>
    where
        S: Stream<Item = std::result::Result<Bytes, E>> + Unpin,
        E: Display,
    {
        self.check_writable(path)?;
        let host = self.store.local_path(path)?;
        match std::fs::symlink_metadata(&host) {
            Ok(meta) if meta.is_dir() => {
                return Err(LocalFsError::IsDirectory(path.to_owned()));
            }
            Ok(_) if !overwrite => return Err(LocalFsError::AlreadyExists(path.to_owned())),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(LocalFsError::Io(e)),
        }
        let mut writer = self.store.atomic_writer(path).await?;
        let mut body = std::pin::pin!(body);
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| LocalFsError::Upload(path.to_owned(), e.to_string()))?;
            if writer.bytes_written().saturating_add(chunk.len() as u64) > self.max_upload_bytes {
                writer.abort().await?;
                return Err(LocalFsError::TooLarge {
                    path: path.to_owned(),
                    limit: self.max_upload_bytes,
                });
            }
            if let Err(e) = writer.write(chunk).await {
                let _ = writer.abort().await;
                return Err(e);
            }
        }
        writer.commit().await?;
        self.store.stat(path).await
    }

    /// Create a directory and any missing parent.
    pub fn create_dir(&self, path: &str) -> Result<()> {
        self.check_writable(path)?;
        let host = self.store.local_path(path)?;
        if let Ok(meta) = std::fs::symlink_metadata(&host)
            && !meta.is_dir()
        {
            return Err(LocalFsError::AlreadyExists(path.to_owned()));
        }
        self.store.create_dir(path)
    }

    /// Rename or move `from` to `to` inside the workspace. `to` is replaced
    /// only when `overwrite` is set, and an empty directory only.
    pub fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<()> {
        self.check_writable(from)?;
        self.check_writable(to)?;
        if from.trim_start_matches('/') == to.trim_start_matches('/') {
            return Ok(());
        }
        let source = self.store.local_path(from)?;
        let source_meta = std::fs::symlink_metadata(&source).map_err(|e| io_err(from, e))?;
        let target = self.store.local_path(to)?;
        let source_resolved = resolve_symlinks(&source);
        let target_resolved = resolve_symlinks(&target);
        if source_meta.is_dir() && target_resolved.starts_with(&source_resolved) {
            return Err(LocalFsError::InvalidPath(
                to.to_owned(),
                "moves a directory into itself",
            ));
        }
        match std::fs::symlink_metadata(&target) {
            Ok(_) if !overwrite => return Err(LocalFsError::AlreadyExists(to.to_owned())),
            Ok(meta) if meta.is_dir() => {
                let empty = std::fs::read_dir(&target)
                    .map_err(|e| io_err(to, e))?
                    .next()
                    .is_none();
                if !empty {
                    return Err(LocalFsError::NotEmpty(to.to_owned()));
                }
                std::fs::remove_dir(&target).map_err(|e| io_err(to, e))?;
            }
            Ok(_) => {
                std::fs::remove_file(&target).map_err(|e| io_err(to, e))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(LocalFsError::Io(e)),
        }
        self.store.rename(from, to)
    }

    /// Delete a file or directory. A directory with entries needs
    /// `recursive`. Returns whether anything was removed.
    pub async fn delete(&self, path: &str, recursive: bool) -> Result<bool> {
        self.check_writable(path)?;
        let host = self.store.local_path(path)?;
        let meta = match std::fs::symlink_metadata(&host) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io_err(path, e)),
        };
        if meta.is_dir() && !recursive {
            let occupied = std::fs::read_dir(&host)
                .map_err(|e| io_err(path, e))?
                .next()
                .is_some();
            if occupied {
                return Err(LocalFsError::NotEmpty(path.to_owned()));
            }
        }
        self.store.delete(path).await?;
        Ok(true)
    }
}

/// `path` once symlinks are followed: the nearest part of it that exists is
/// canonicalized, and the missing tail is appended unchanged.
fn resolve_symlinks(path: &Path) -> PathBuf {
    // A dangling link at the end cannot be canonicalized, so its target is
    // read directly; a chain of such links stops after a sane number of hops.
    let mut followed = path.to_path_buf();
    for _ in 0..40 {
        if std::fs::canonicalize(&followed).is_ok() || !followed.is_symlink() {
            break;
        }
        match (std::fs::read_link(&followed), followed.parent()) {
            (Ok(target), Some(parent)) => {
                followed = if target.is_absolute() {
                    target
                } else {
                    parent.join(target)
                }
            }
            _ => break,
        }
    }
    let mut existing = followed.as_path();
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
    let mut resolved = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    for name in tail.into_iter().rev() {
        resolved.push(name);
    }
    resolved
}

impl WorkspaceFiles {
    /// `relative` once symlinks are followed, refused when it leaves the root.
    fn resolved(&self, relative: &Path) -> Result<PathBuf> {
        let host = self.store.local_path(&relative.display().to_string())?;
        Ok(resolve_symlinks(&host))
    }
}

#[cfg(test)]
mod tests;
