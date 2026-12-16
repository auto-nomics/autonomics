//! Directory listing and metadata operations: `ls`, `stat`, `tree`.

use std::collections::{HashMap, HashSet};

use agentik_core::tools::ToolError;
use agentik_sdk::types::ToolResult as AgentToolResult;
use local_fs::LocalFsError;

use super::space::{FsSpace, format_modified};

const DEFAULT_LS_LIMIT: usize = 200;
const DEFAULT_TREE_LIMIT: usize = 500;
const TREE_MAX_LIMIT: usize = 1000;

fn tree_path_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let mut l = left.trim_matches('/').split('/');
    let mut r = right.trim_matches('/').split('/');
    loop {
        match (l.next(), r.next()) {
            (Some(lp), Some(rp)) => match lp.cmp(rp) {
                std::cmp::Ordering::Equal => continue,
                ord => return ord,
            },
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
        }
    }
}

/// `ls` — paginated directory listing.
pub(super) async fn op_ls(
    space: &FsSpace,
    path: Option<&str>,
    recursive: Option<bool>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = path.unwrap_or("");
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let all = match space.list_dir(&target, recursive.unwrap_or(false)).await {
        Ok(entries) => entries,
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "ls: '{}': {e}",
                if target.display.is_empty() {
                    "."
                } else {
                    &target.display
                }
            )));
        }
    };

    let skip = offset.unwrap_or(0);
    let max_entries = limit.unwrap_or(DEFAULT_LS_LIMIT).max(1);
    let start = skip.min(all.len());
    let end = start.saturating_add(max_entries).min(all.len());
    let truncated = end < all.len();
    let returned = end - start;
    let next_offset = truncated.then_some(skip + returned);

    let items: Vec<serde_json::Value> = all[start..end]
        .iter()
        .map(|entry| {
            let name = entry.path.rsplit('/').next().unwrap_or(&entry.path);
            serde_json::json!({
                "name": name,
                "path": entry.path,
                "is_dir": entry.is_dir,
                "size": entry.len,
            })
        })
        .collect();

    let display_path = if target.display.is_empty() {
        ".".to_string()
    } else {
        target.display.clone()
    };
    let mut payload = serde_json::json!({
        "path": display_path,
        "entries": items,
        "returned": returned,
        "truncated": truncated,
    });
    if let Some(next) = next_offset {
        payload["next_offset"] = serde_json::json!(next);
    }
    Ok(AgentToolResult::success_json(payload))
}

/// `stat` — file or directory metadata.
pub(super) async fn op_stat(
    space: &FsSpace,
    path: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw = path
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| ToolError::ValidationFailed {
            message: "missing or empty 'path' for stat".into(),
        })?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    match space.stat(&target).await {
        Ok(entry) => Ok(AgentToolResult::success_json(serde_json::json!({
            "path": if entry.path.is_empty() { ".".to_string() } else { entry.path },
            "is_dir": entry.is_dir,
            "size": entry.len,
            "last_modified": format_modified(entry.modified),
        }))),
        Err(LocalFsError::NotFound(_)) => Ok(AgentToolResult::error(format!(
            "stat: '{}': No such file or directory",
            target.display
        ))),
        Err(e) => Ok(AgentToolResult::error(format!(
            "stat: '{}': {e}",
            target.display
        ))),
    }
}

/// `tree` — formatted recursive tree with box-drawing characters and pagination.
pub(super) async fn op_tree(
    space: &FsSpace,
    path: Option<&str>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = path.unwrap_or("");
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let all = match space.list_dir(&target, true).await {
        Ok(entries) => entries,
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "tree: '{}': {e}",
                if target.display.is_empty() {
                    "."
                } else {
                    &target.display
                }
            )));
        }
    };

    let prefix = target.display.as_str();
    let mut all_entries: Vec<(String, bool)> = all
        .into_iter()
        .map(|entry| {
            let rel = if prefix.is_empty() {
                entry.path
            } else {
                entry
                    .path
                    .strip_prefix(prefix)
                    .unwrap_or(&entry.path)
                    .trim_start_matches('/')
                    .to_owned()
            };
            (format!("/{rel}"), entry.is_dir)
        })
        .collect();
    all_entries.sort_by(|a, b| tree_path_cmp(&a.0, &b.0));

    let max_entries = limit.unwrap_or(DEFAULT_TREE_LIMIT).clamp(1, TREE_MAX_LIMIT);
    let skip = offset.unwrap_or(0);
    let start = skip.min(all_entries.len());
    let end = start.saturating_add(max_entries).min(all_entries.len());
    let page = &all_entries[start..end];
    let truncated = end < all_entries.len();
    let returned = page.len();
    let next_offset = truncated.then_some(skip + returned);

    let known: HashMap<&str, bool> = all_entries
        .iter()
        .map(|(p, is_dir)| (p.as_str(), *is_dir))
        .collect();
    let selected: HashSet<&str> = page.iter().map(|(p, _)| p.as_str()).collect();
    let mut render_paths: Vec<String> = page.iter().map(|(p, _)| p.clone()).collect();
    for p in &selected {
        let mut ancestor = *p;
        while let Some(idx) = ancestor.rfind('/') {
            ancestor = &ancestor[..idx];
            if ancestor.is_empty() {
                break;
            }
            if known.contains_key(ancestor) && !selected.contains(ancestor) {
                render_paths.push(ancestor.to_string());
            }
        }
    }
    render_paths.sort_by(|a, b| tree_path_cmp(a, b));
    render_paths.dedup();

    let meta_by_path: HashMap<String, bool> = render_paths
        .iter()
        .map(|p| (p.clone(), known.get(p.as_str()).copied().unwrap_or(false)))
        .collect();

    fn walk(
        parent: &str,
        ancestor_has_more: &mut Vec<bool>,
        all_paths: &[String],
        meta_by_path: &HashMap<String, bool>,
        out: &mut String,
    ) {
        let mut children: Vec<&String> = all_paths
            .iter()
            .filter(|p| {
                let trimmed = p.trim_matches('/');
                if parent == "/" {
                    !trimmed.is_empty() && !trimmed.contains('/')
                } else {
                    let pt = parent.trim_matches('/');
                    trimmed != pt
                        && trimmed.starts_with(&format!("{pt}/"))
                        && !trimmed[pt.len() + 1..].contains('/')
                }
            })
            .collect();
        children.sort_by(|a, b| tree_path_cmp(a, b));
        let n = children.len();
        for (i, child) in children.iter().enumerate() {
            let is_last = i + 1 == n;
            let is_dir = meta_by_path.get(*child).copied().unwrap_or(false);
            let seg = child
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(child);
            for more in ancestor_has_more.iter() {
                out.push_str(if *more { "│   " } else { "    " });
            }
            out.push_str(if is_last { "└── " } else { "├── " });
            out.push_str(seg);
            if is_dir {
                out.push('/');
            }
            out.push('\n');
            if is_dir {
                ancestor_has_more.push(!is_last);
                walk(
                    child.trim_end_matches('/'),
                    ancestor_has_more,
                    all_paths,
                    meta_by_path,
                    out,
                );
                ancestor_has_more.pop();
            }
        }
    }

    let root_label = if target.display.is_empty() {
        ".".to_string()
    } else {
        target.display.clone()
    };
    let mut out = format!("{root_label}\n");
    let mut ancestor_has_more = Vec::new();
    walk(
        "/",
        &mut ancestor_has_more,
        &render_paths,
        &meta_by_path,
        &mut out,
    );
    if truncated {
        let next = next_offset.unwrap_or_default();
        out.push_str(&format!(
            "... [truncated after {returned} entries; next_offset={next}]\n"
        ));
    }

    let mut payload = serde_json::json!({
        "path": root_label,
        "content": out,
        "entries": returned,
        "returned": returned,
        "truncated": truncated,
    });
    if let Some(next) = next_offset {
        payload["next_offset"] = serde_json::json!(next);
    }
    Ok(AgentToolResult::success_json(payload))
}
