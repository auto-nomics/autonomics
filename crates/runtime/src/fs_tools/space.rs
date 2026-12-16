//! Path normalization and routing between the agent workspace directory and
//! the optional `browser-downloads` directory.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use local_fs::{LocalEntry, LocalFsError, LocalStore, uri};

/// Directory prefix that routes to the dedicated browser-downloads store.
pub const BROWSER_DOWNLOADS_PREFIX: &str = "browser-downloads";

/// Two-root local workspace: the agent's primary `data_dir` plus an optional
/// `browser-downloads` directory under `state_dir`.
#[derive(Clone)]
pub struct FsSpace {
    workspace: Arc<LocalStore>,
    browser_downloads: Option<Arc<LocalStore>>,
}

/// One resolved address inside [`FsSpace`].
#[derive(Clone)]
pub(crate) struct ResolvedPath {
    pub store: Arc<LocalStore>,
    /// Path relative to `store` (empty string addresses the store root).
    pub rel: String,
    /// Clean canonical display path relative to the workspace (empty for root).
    pub display: String,
    /// Whether this target lives inside `browser_downloads`.
    pub is_browser_downloads: bool,
}

impl FsSpace {
    pub fn new(workspace: Arc<LocalStore>, browser_downloads: Option<Arc<LocalStore>>) -> Self {
        Self {
            workspace,
            browser_downloads,
        }
    }

    pub fn workspace(&self) -> &Arc<LocalStore> {
        &self.workspace
    }

    pub fn browser_downloads(&self) -> Option<&Arc<LocalStore>> {
        self.browser_downloads.as_ref()
    }

    /// Normalize a user/tool path and route it to its owning [`LocalStore`].
    ///
    /// Plain relative paths (`work/input.tsv`, `/work/input.tsv`) are preferred.
    /// Legacy `local://` and `vfs://` prefixes are stripped for transition
    /// tolerance; any other URI scheme is rejected.
    pub(crate) fn resolve(&self, raw: &str) -> Result<ResolvedPath, String> {
        let stripped = match uri::split_scheme(raw.trim()) {
            Some(("local", rest)) => uri::decode_path(rest.trim_start_matches('/'))
                .map_err(|reason| format!("invalid path {raw:?}: {reason}"))?,
            Some(("vfs", rest)) => rest.trim_start_matches('/').to_owned(),
            Some((scheme, _)) => {
                return Err(format!(
                    "unsupported URI scheme `{scheme}://`; use relative workspace paths (e.g. `work/input.tsv`)"
                ));
            }
            None => raw.trim().trim_start_matches('/').to_owned(),
        };

        let normalized = normalize_rel(&stripped)?;

        if let Some(bd) = &self.browser_downloads {
            if normalized == BROWSER_DOWNLOADS_PREFIX {
                return Ok(ResolvedPath {
                    store: Arc::clone(bd),
                    rel: String::new(),
                    display: BROWSER_DOWNLOADS_PREFIX.to_owned(),
                    is_browser_downloads: true,
                });
            }
            if let Some(rest) = normalized.strip_prefix(&format!("{BROWSER_DOWNLOADS_PREFIX}/")) {
                return Ok(ResolvedPath {
                    store: Arc::clone(bd),
                    rel: rest.to_owned(),
                    display: normalized,
                    is_browser_downloads: true,
                });
            }
        }

        Ok(ResolvedPath {
            store: Arc::clone(&self.workspace),
            rel: normalized.clone(),
            display: normalized,
            is_browser_downloads: false,
        })
    }

    /// Stat a resolved path, including the workspace root or `browser-downloads` root.
    pub(crate) async fn stat(&self, target: &ResolvedPath) -> Result<LocalEntry, LocalFsError> {
        if target.rel.is_empty() {
            let root = target.store.root().to_path_buf();
            let display = target.display.clone();
            let metadata = tokio::task::spawn_blocking(move || std::fs::metadata(&root))
                .await
                .expect("stat task panicked");
            let modified = metadata.ok().and_then(|m| m.modified().ok());
            return Ok(LocalEntry {
                path: display,
                is_dir: true,
                len: 0,
                modified,
            });
        }
        let mut entry = target.store.stat(&target.rel).await?;
        entry.path = target.display.clone();
        Ok(entry)
    }

    /// List entries under `target`, remapping paths into workspace-relative display paths.
    pub(crate) async fn list_dir(
        &self,
        target: &ResolvedPath,
        recursive: bool,
    ) -> Result<Vec<LocalEntry>, LocalFsError> {
        // Ensure a missing root directory reports empty rather than failing when
        // listing the top-level workspace or browser-downloads directory.
        let mut entries = match target.store.list_dir(&target.rel, recursive).await {
            Ok(list) => list,
            Err(LocalFsError::NotFound(_)) if target.rel.is_empty() => Vec::new(),
            Err(err) => return Err(err),
        };

        if target.is_browser_downloads {
            for entry in &mut entries {
                entry.path = format!("{BROWSER_DOWNLOADS_PREFIX}/{}", entry.path);
            }
        } else if target.rel.is_empty()
            && let Some(bd) = &self.browser_downloads
            && bd.root().is_dir()
        {
            let has_bd = entries.iter().any(|e| e.path == BROWSER_DOWNLOADS_PREFIX);
            if !has_bd {
                let modified = std::fs::metadata(bd.root())
                    .ok()
                    .and_then(|m| m.modified().ok());
                entries.push(LocalEntry {
                    path: BROWSER_DOWNLOADS_PREFIX.to_owned(),
                    is_dir: true,
                    len: 0,
                    modified,
                });
            }
            if recursive && let Ok(bd_entries) = bd.list_dir("", true).await {
                for mut e in bd_entries {
                    e.path = format!("{BROWSER_DOWNLOADS_PREFIX}/{}", e.path);
                    entries.push(e);
                }
            }
            entries.sort_by(|a, b| a.path.cmp(&b.path));
        }

        Ok(entries)
    }

    /// Copy one file across or within stores.
    pub(crate) async fn copy_file(
        &self,
        src: &ResolvedPath,
        dst: &ResolvedPath,
    ) -> Result<(), String> {
        if src.rel.is_empty() || dst.rel.is_empty() {
            return Err("cannot copy to or from the root directory".into());
        }
        let meta = self.stat(src).await.map_err(|e| e.to_string())?;
        if meta.is_dir {
            return Err(format!(
                "'{}' is a directory; cp only copies files",
                src.display
            ));
        }
        let bytes = src
            .store
            .read_bytes(&src.rel)
            .await
            .map_err(|e| e.to_string())?;
        dst.store
            .write_bytes(&dst.rel, bytes)
            .await
            .map_err(|e| e.to_string())
    }

    /// Move or rename a file or directory across or within stores.
    pub(crate) async fn move_entry(
        &self,
        src: &ResolvedPath,
        dst: &ResolvedPath,
    ) -> Result<(), String> {
        if src.rel.is_empty() || dst.rel.is_empty() {
            return Err("cannot move the root directory".into());
        }
        if Arc::ptr_eq(&src.store, &dst.store) {
            let store = Arc::clone(&src.store);
            let from = src.rel.clone();
            let to = dst.rel.clone();
            tokio::task::spawn_blocking(move || store.rename(&from, &to))
                .await
                .expect("rename task panicked")
                .map_err(|e| e.to_string())
        } else {
            self.copy_file(src, dst).await?;
            src.store.delete(&src.rel).await.map_err(|e| e.to_string())
        }
    }

    /// Read a byte range from a resolved file.
    pub(crate) async fn read_range(
        &self,
        target: &ResolvedPath,
        range: std::ops::Range<u64>,
    ) -> Result<Vec<u8>, LocalFsError> {
        target
            .store
            .read_range(&target.rel, range)
            .await
            .map(|b| b.to_vec())
    }

    /// Resolve a host path for a workspace or browser-downloads path (used by ACP context packing).
    pub fn resolve_host_path(&self, raw: &str) -> Result<PathBuf, String> {
        let resolved = self.resolve(raw)?;
        if resolved.rel.is_empty() {
            Ok(resolved.store.root().to_path_buf())
        } else {
            resolved
                .store
                .local_path(&resolved.rel)
                .map_err(|e| e.to_string())
        }
    }
}

fn normalize_rel(path: &str) -> Result<String, String> {
    if path.contains('\0') {
        return Err(format!("invalid path {path:?}: contains a NUL byte"));
    }
    let mut stack: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                stack
                    .pop()
                    .ok_or_else(|| format!("invalid path {path:?}: escapes the workspace root"))?;
            }
            seg => stack.push(seg),
        }
    }
    Ok(stack.join("/"))
}

pub(crate) fn format_modified(time: Option<SystemTime>) -> String {
    let Some(t) = time else {
        return String::new();
    };
    let Ok(dur) = t.duration_since(UNIX_EPOCH) else {
        return String::new();
    };
    chrono::DateTime::<chrono::Utc>::from_timestamp(dur.as_secs() as i64, dur.subsec_nanos())
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}
