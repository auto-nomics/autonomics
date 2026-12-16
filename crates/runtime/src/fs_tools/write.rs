//! Write and file-management operations: `write`, `edit`, `patch`, `touch`, `mkdir`, `rm`, `cp`, `mv`.

use agentik_core::tools::ToolError;
use agentik_sdk::types::ToolResult as AgentToolResult;
use local_fs::LocalFsError;

use super::space::FsSpace;

fn require_path<'a>(path: Option<&'a str>, op: &str) -> Result<&'a str, ToolError> {
    path.filter(|p| !p.trim().is_empty())
        .ok_or_else(|| ToolError::ValidationFailed {
            message: format!("missing or empty 'path' for {op}"),
        })
}

fn require_named<'a>(path: Option<&'a str>, field: &str, op: &str) -> Result<&'a str, ToolError> {
    path.filter(|p| !p.trim().is_empty())
        .ok_or_else(|| ToolError::ValidationFailed {
            message: format!("missing or empty '{field}' for {op}"),
        })
}

/// `write` — atomically create or overwrite a file.
pub(super) async fn op_write(
    space: &FsSpace,
    path: Option<&str>,
    content: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "write")?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    if target.rel.is_empty() {
        return Ok(AgentToolResult::error(
            "write: cannot overwrite the root directory",
        ));
    }
    let body = content.unwrap_or("");
    let size = body.len() as u64;
    if let Err(e) = target
        .store
        .write_bytes(&target.rel, body.as_bytes().to_vec())
        .await
    {
        return Ok(AgentToolResult::error(format!(
            "write: '{}': {e}",
            target.display
        )));
    }
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "size": size,
    })))
}

/// `edit` — fuzzy line-based string replacement backed by `apply-patch`.
pub(super) async fn op_edit(
    space: &FsSpace,
    path: Option<&str>,
    old_string: Option<&str>,
    new_string: Option<&str>,
    replace_all: Option<bool>,
) -> Result<AgentToolResult, ToolError> {
    let raw = match path {
        Some(p) if !p.trim().is_empty() => p,
        _ => return Ok(AgentToolResult::error("missing or empty 'path' for edit")),
    };
    let old = match old_string {
        Some(s) => s,
        None => return Ok(AgentToolResult::error("missing 'old_string' for edit")),
    };
    let new = match new_string {
        Some(s) => s,
        None => return Ok(AgentToolResult::error("missing 'new_string' for edit")),
    };
    if old == new {
        return Ok(AgentToolResult::error(
            "old_string must differ from new_string",
        ));
    }
    let target = match space.resolve(raw) {
        Ok(t) => t,
        Err(e) => return Ok(AgentToolResult::error(format!("edit: '{raw}': {e}"))),
    };
    let buf = match target.store.read_bytes(&target.rel).await {
        Ok(b) => b,
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "Failed to read {}: {e}",
                target.display
            )));
        }
    };
    let text = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(_) => {
            return Ok(AgentToolResult::error(format!(
                "File {} is not valid UTF-8",
                target.display
            )));
        }
    };

    match apply_patch::fuzzy_edit(&text, old, new, replace_all.unwrap_or(false)) {
        apply_patch::FuzzyEditOutcome::NotFound => Ok(AgentToolResult::error(
            "old_string not found in file (tried exact, rstrip, trim, and Unicode-normalised matching)",
        )),
        apply_patch::FuzzyEditOutcome::Ambiguous { count } => Ok(AgentToolResult::error(format!(
            "old_string matches {count} locations; set replace_all=true or make old_string unique"
        ))),
        apply_patch::FuzzyEditOutcome::Replaced {
            new_content,
            count,
            fuzzy,
        } => {
            if let Err(e) = target
                .store
                .write_bytes(&target.rel, new_content.into_bytes())
                .await
            {
                return Ok(AgentToolResult::error(format!(
                    "Failed to write {}: {e}",
                    target.display
                )));
            }
            Ok(AgentToolResult::success_json(serde_json::json!({
                "path": target.display,
                "replacements": count,
                "fuzzy": fuzzy,
            })))
        }
    }
}

/// `patch` — apply a Codex-format multi-file patch.
pub(super) async fn op_patch(
    space: &FsSpace,
    patch: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let patch_text = match patch {
        Some(p) if !p.trim().is_empty() => p,
        _ => {
            return Ok(AgentToolResult::error(
                "missing or empty 'patch' for patch op",
            ));
        }
    };
    let args = match apply_patch::parse_patch(patch_text) {
        Ok(a) => a,
        Err(e) => return Ok(AgentToolResult::error(format!("Parse error: {e}"))),
    };
    if args.hunks.is_empty() {
        return Ok(AgentToolResult::error("Patch contains no file operations"));
    }

    let mut changes = Vec::new();
    for hunk in &args.hunks {
        match hunk {
            apply_patch::Hunk::AddFile { path, contents } => {
                let raw = path.display().to_string();
                let target = match space.resolve(&raw) {
                    Ok(t) => t,
                    Err(e) => {
                        return Ok(AgentToolResult::error(format!(
                            "Failed to write {raw}: {e}"
                        )));
                    }
                };
                if let Err(e) = target
                    .store
                    .write_bytes(&target.rel, contents.as_bytes().to_vec())
                    .await
                {
                    return Ok(AgentToolResult::error(format!(
                        "Failed to write {}: {e}",
                        target.display
                    )));
                }
                changes.push(serde_json::json!({
                    "action": "add",
                    "path": target.display,
                }));
            }
            apply_patch::Hunk::DeleteFile { path } => {
                let raw = path.display().to_string();
                let target = match space.resolve(&raw) {
                    Ok(t) => t,
                    Err(e) => {
                        return Ok(AgentToolResult::error(format!(
                            "Failed to delete {raw}: {e}"
                        )));
                    }
                };
                if let Err(e) = target.store.delete(&target.rel).await {
                    return Ok(AgentToolResult::error(format!(
                        "Failed to delete {}: {e}",
                        target.display
                    )));
                }
                changes.push(serde_json::json!({
                    "action": "delete",
                    "path": target.display,
                }));
            }
            apply_patch::Hunk::UpdateFile {
                path,
                move_path,
                chunks,
            } => {
                let raw_src = path.display().to_string();
                let src = match space.resolve(&raw_src) {
                    Ok(t) => t,
                    Err(e) => {
                        return Ok(AgentToolResult::error(format!(
                            "Failed to read {raw_src}: {e}"
                        )));
                    }
                };
                let buf = match src.store.read_bytes(&src.rel).await {
                    Ok(b) => b,
                    Err(e) => {
                        return Ok(AgentToolResult::error(format!(
                            "Failed to read {}: {e}",
                            src.display
                        )));
                    }
                };
                let original = match String::from_utf8(buf) {
                    Ok(s) => s,
                    Err(_) => {
                        return Ok(AgentToolResult::error(format!(
                            "File {} is not valid UTF-8",
                            src.display
                        )));
                    }
                };
                let new_content = match apply_patch::compute_updated_content(&original, chunks) {
                    Ok(c) => c,
                    Err(e) => {
                        return Ok(AgentToolResult::error(format!(
                            "Failed to compute patch for {}: {e}",
                            src.display
                        )));
                    }
                };
                let dst = match move_path {
                    Some(mp) => {
                        let raw_dst = mp.display().to_string();
                        match space.resolve(&raw_dst) {
                            Ok(t) => t,
                            Err(e) => {
                                return Ok(AgentToolResult::error(format!(
                                    "Failed to write {raw_dst}: {e}"
                                )));
                            }
                        }
                    }
                    None => src.clone(),
                };
                if let Err(e) = dst
                    .store
                    .write_bytes(&dst.rel, new_content.into_bytes())
                    .await
                {
                    return Ok(AgentToolResult::error(format!(
                        "Failed to write {}: {e}",
                        dst.display
                    )));
                }
                if move_path.is_some()
                    && src.display != dst.display
                    && let Err(e) = src.store.delete(&src.rel).await
                {
                    return Ok(AgentToolResult::error(format!(
                        "Failed to remove original {}: {e}",
                        src.display
                    )));
                }
                changes.push(serde_json::json!({
                    "action": if move_path.is_some() { "move" } else { "update" },
                    "path": dst.display,
                }));
            }
        }
    }

    Ok(AgentToolResult::success_json(serde_json::json!({
        "changes": changes,
    })))
}

/// `touch` — create an empty file if it does not exist; no-op if it already exists.
pub(super) async fn op_touch(
    space: &FsSpace,
    path: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "touch")?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    if target.rel.is_empty() {
        return Ok(AgentToolResult::error("touch: cannot touch root directory"));
    }
    let created = match target
        .store
        .write_bytes_if_absent(&target.rel, Vec::new())
        .await
    {
        Ok(()) => true,
        Err(LocalFsError::AlreadyExists(_)) => false,
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "touch: '{}': {e}",
                target.display
            )));
        }
    };
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "created": created,
    })))
}

/// `mkdir` — create a directory and any missing parent directories.
pub(super) async fn op_mkdir(
    space: &FsSpace,
    path: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "mkdir")?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    if target.rel.is_empty() {
        return Ok(AgentToolResult::success_json(serde_json::json!({
            "path": target.display,
            "created": false,
        })));
    }
    let store = target.store.clone();
    let rel = target.rel.clone();
    match tokio::task::spawn_blocking(move || store.create_dir(&rel))
        .await
        .expect("mkdir task panicked")
    {
        Ok(()) => Ok(AgentToolResult::success_json(serde_json::json!({
            "path": target.display,
            "created": true,
        }))),
        Err(e) => Ok(AgentToolResult::error(format!(
            "mkdir: '{}': {e}",
            target.display
        ))),
    }
}

/// `rm` — delete a file or directory.
///
/// Refuses the workspace root, missing targets, and non-empty directories
/// unless `recursive=true` is passed.
pub(super) async fn op_rm(
    space: &FsSpace,
    path: Option<&str>,
    recursive: Option<bool>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "rm")?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    if target.rel.is_empty() {
        return Ok(AgentToolResult::error(
            "rm: refusing to remove the root directory",
        ));
    }
    let meta = match space.stat(&target).await {
        Ok(m) => m,
        Err(LocalFsError::NotFound(_)) => {
            return Ok(AgentToolResult::error(format!(
                "rm: '{}': No such file or directory",
                target.display
            )));
        }
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "rm: '{}': {e}",
                target.display
            )));
        }
    };
    let rec = recursive.unwrap_or(false);
    if meta.is_dir && !rec {
        let children = space
            .list_dir(&target, false)
            .await
            .map_err(|e| ToolError::from(e.to_string()))?;
        if !children.is_empty() {
            return Ok(AgentToolResult::error(format!(
                "rm: '{}' is a non-empty directory; pass recursive=true to delete it",
                target.display
            )));
        }
    }
    if let Err(e) = target.store.delete(&target.rel).await {
        return Ok(AgentToolResult::error(format!(
            "rm: '{}': {e}",
            target.display
        )));
    }
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "deleted": true,
        "recursive": rec,
    })))
}

/// `cp` — copy a file.
pub(super) async fn op_cp(
    space: &FsSpace,
    src: Option<&str>,
    dst: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw_src = require_named(src, "src", "cp")?;
    let raw_dst = require_named(dst, "dst", "cp")?;
    let src_t = space.resolve(raw_src).map_err(ToolError::from)?;
    let dst_t = space.resolve(raw_dst).map_err(ToolError::from)?;
    match space.copy_file(&src_t, &dst_t).await {
        Ok(()) => Ok(AgentToolResult::success_json(serde_json::json!({
            "src": src_t.display,
            "dst": dst_t.display,
            "copied": true,
        }))),
        Err(e) => Ok(AgentToolResult::error(format!("cp: {e}"))),
    }
}

/// `mv` — move or rename a file or directory.
pub(super) async fn op_mv(
    space: &FsSpace,
    src: Option<&str>,
    dst: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw_src = require_named(src, "src", "mv")?;
    let raw_dst = require_named(dst, "dst", "mv")?;
    let src_t = space.resolve(raw_src).map_err(ToolError::from)?;
    let dst_t = space.resolve(raw_dst).map_err(ToolError::from)?;
    match space.move_entry(&src_t, &dst_t).await {
        Ok(()) => Ok(AgentToolResult::success_json(serde_json::json!({
            "src": src_t.display,
            "dst": dst_t.display,
            "moved": true,
        }))),
        Err(e) => Ok(AgentToolResult::error(format!("mv: {e}"))),
    }
}
