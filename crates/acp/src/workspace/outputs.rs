//! What a managed workspace's `outputs/` holds after a harness ran in it.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{OUTPUTS_DIR, Workspace, WorkspaceFiles};

/// Most files one listing describes.
const MAX_OUTPUTS: usize = 200;
/// Files up to this size are hashed; a larger one is listed without a digest.
const HASH_LIMIT: u64 = 64 * 1024 * 1024;

/// One file a harness left in `outputs/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct ProducedOutput {
    /// Path relative to the workspace root, under `outputs/`.
    pub rel_path: String,
    /// The same file on the host.
    pub host_path: String,
    pub size: u64,
    /// `None` for a file larger than 64 MiB, which is not hashed.
    pub sha256: Option<String>,
    /// Modification time in milliseconds since the Unix epoch.
    pub modified_at: Option<i64>,
}

/// The `outputs/` directory of one managed workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct WorkspaceOutput {
    pub workspace_id: String,
    /// Newest file first.
    pub entries: Vec<ProducedOutput>,
    /// Whether more than 200 files were left out.
    pub truncated: bool,
}

pub(super) async fn collect(workspace: &Workspace) -> crate::Result<WorkspaceOutput> {
    let root = Path::new(&workspace.root_path);
    let files = WorkspaceFiles::new(root, workspace.protected_paths())
        .map_err(|e| crate::AcpError::InvalidConfig(e.to_string()))?;
    // `(modified, path, size)`, of the files under `outputs/`.
    let mut found: Vec<(Option<i64>, String, u64)> = Vec::new();
    if root.join(OUTPUTS_DIR).is_dir() {
        for entry in files
            .store()
            .list_dir(OUTPUTS_DIR, true)
            .await
            .map_err(super::fs_error)?
        {
            if entry.is_dir {
                continue;
            }
            found.push((
                entry
                    .modified
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64),
                entry.path,
                entry.len,
            ));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let truncated = found.len() > MAX_OUTPUTS;
    let mut entries = Vec::new();
    for (modified_at, rel_path, size) in found.into_iter().take(MAX_OUTPUTS) {
        // A file replaced or removed between the listing and now is skipped.
        let sha256 = if size <= HASH_LIMIT {
            files
                .store()
                .sha256(&rel_path)
                .await
                .ok()
                .map(|(_, digest)| digest)
        } else {
            None
        };
        entries.push(ProducedOutput {
            host_path: root.join(&rel_path).display().to_string(),
            rel_path,
            size,
            sha256,
            modified_at,
        });
    }
    Ok(WorkspaceOutput {
        workspace_id: workspace.id.clone(),
        entries,
        truncated,
    })
}
