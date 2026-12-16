//! Search operations: `grep` and `glob`.

use std::collections::{BTreeSet, HashSet};

use agentik_core::tools::ToolError;
use agentik_sdk::types::ToolResult as AgentToolResult;
use globset::Glob;
use regex::{Regex, RegexBuilder};

use super::read::is_binary;
use super::space::FsSpace;

const GREP_MAX_FILES: usize = 200;
const GREP_MAX_FILE_BYTES: u64 = 256 * 1024;
const GREP_MAX_SINGLE_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const GREP_MAX_RESULT_LINES: usize = 250;
const GLOB_MAX_RESULTS: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
enum GrepOutputMode {
    Content,
    FilesWithMatches,
    Count,
}

impl GrepOutputMode {
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("content") => Ok(Self::Content),
            Some("files_with_matches") => Ok(Self::FilesWithMatches),
            Some("count") => Ok(Self::Count),
            Some(other) => Err(format!(
                "Unknown output_mode '{other}'. Expected: content | files_with_matches | count"
            )),
        }
    }
}

fn build_regex(pattern: &str, case_insensitive: Option<bool>) -> Result<Regex, String> {
    let ci = case_insensitive.unwrap_or_else(|| !pattern.chars().any(|c| c.is_ascii_uppercase()));
    RegexBuilder::new(pattern)
        .case_insensitive(ci)
        .build()
        .map_err(|e| format!("Invalid regex: {e}"))
}

fn format_content(
    lines: &[&str],
    match_indices: &[usize],
    path: &str,
    before: usize,
    after: usize,
) -> Vec<String> {
    if before == 0 && after == 0 {
        return match_indices
            .iter()
            .map(|&i| format!("{path}:{}:{}", i + 1, lines[i].trim_end()))
            .collect();
    }
    let match_set: HashSet<usize> = match_indices.iter().copied().collect();
    let mut show: BTreeSet<usize> = BTreeSet::new();
    for &m in match_indices {
        let start = m.saturating_sub(before);
        let end = (m + after).min(lines.len().saturating_sub(1));
        for i in start..=end {
            show.insert(i);
        }
    }
    let mut out = Vec::new();
    let mut prev: Option<usize> = None;
    for idx in show {
        if let Some(p) = prev
            && idx > p + 1
        {
            out.push("--".to_string());
        }
        let sep = if match_set.contains(&idx) { ':' } else { '-' };
        out.push(format!("{path}:{}{sep}{}", idx + 1, lines[idx].trim_end()));
        prev = Some(idx);
    }
    out
}

/// `grep` — regex search across a single file or directory tree.
#[allow(clippy::too_many_arguments)]
pub(super) async fn op_grep(
    space: &FsSpace,
    path: Option<&str>,
    pattern: Option<&str>,
    glob_filter: Option<&str>,
    output_mode: Option<&str>,
    before: Option<usize>,
    after: Option<usize>,
    case_insensitive: Option<bool>,
) -> Result<AgentToolResult, ToolError> {
    let pat = pattern
        .filter(|p| !p.is_empty())
        .ok_or_else(|| ToolError::ValidationFailed {
            message: "missing or empty 'pattern' for grep".into(),
        })?;
    let regex = match build_regex(pat, case_insensitive) {
        Ok(r) => r,
        Err(msg) => return Ok(AgentToolResult::error(msg)),
    };
    let mode = match GrepOutputMode::parse(output_mode) {
        Ok(m) => m,
        Err(msg) => return Ok(AgentToolResult::error(msg)),
    };
    let matcher = match glob_filter.map(str::trim).filter(|s| !s.is_empty()) {
        Some(g) => match Glob::new(g) {
            Ok(compiled) => Some(compiled.compile_matcher()),
            Err(e) => return Ok(AgentToolResult::error(format!("Invalid glob '{g}': {e}"))),
        },
        None => None,
    };

    let raw = path.unwrap_or("");
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let meta = match space.stat(&target).await {
        Ok(m) => m,
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "grep: '{}': {e}",
                if target.display.is_empty() {
                    "."
                } else {
                    &target.display
                }
            )));
        }
    };

    let mut candidates: Vec<(String, u64)> = Vec::new();
    let single_file = !meta.is_dir;
    if single_file {
        candidates.push((target.display.clone(), meta.len));
    } else {
        let entries = match space.list_dir(&target, true).await {
            Ok(list) => list,
            Err(e) => return Ok(AgentToolResult::error(format!("grep: {e}"))),
        };
        for entry in entries {
            if entry.is_dir {
                continue;
            }
            if let Some(m) = &matcher {
                let name = entry.path.rsplit('/').next().unwrap_or(&entry.path);
                if !m.is_match(&entry.path) && !m.is_match(name) {
                    continue;
                }
            }
            candidates.push((entry.path, entry.len));
        }
    }

    let size_cap = if single_file {
        GREP_MAX_SINGLE_FILE_BYTES
    } else {
        GREP_MAX_FILE_BYTES
    };
    let before_n = before.unwrap_or(0);
    let after_n = after.unwrap_or(0);

    let mut files_scanned = 0usize;
    let mut files_skipped_size = 0usize;
    let mut files_skipped_binary = 0usize;
    let mut total_matches = 0usize;
    let mut matched_files: Vec<String> = Vec::new();
    let mut output_lines: Vec<String> = Vec::new();
    let mut truncated = false;

    for (file_path, size) in candidates {
        if !single_file && files_scanned >= GREP_MAX_FILES {
            truncated = true;
            break;
        }
        if size > size_cap {
            files_skipped_size += 1;
            continue;
        }
        let Ok(resolved) = space.resolve(&file_path) else {
            continue;
        };
        let Ok(bytes) = resolved.store.read_bytes(&resolved.rel).await else {
            continue;
        };
        files_scanned += 1;
        if is_binary(&bytes) {
            files_skipped_binary += 1;
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let match_indices: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| regex.is_match(line).then_some(idx))
            .collect();
        if match_indices.is_empty() {
            continue;
        }
        total_matches += match_indices.len();
        matched_files.push(file_path.clone());

        match mode {
            GrepOutputMode::Content => {
                for line in format_content(&lines, &match_indices, &file_path, before_n, after_n) {
                    if output_lines.len() >= GREP_MAX_RESULT_LINES {
                        truncated = true;
                        break;
                    }
                    output_lines.push(line);
                }
            }
            GrepOutputMode::FilesWithMatches => {
                if output_lines.len() < GREP_MAX_RESULT_LINES {
                    output_lines.push(file_path);
                } else {
                    truncated = true;
                }
            }
            GrepOutputMode::Count => {
                if output_lines.len() < GREP_MAX_RESULT_LINES {
                    output_lines.push(format!("{file_path}:{}", match_indices.len()));
                } else {
                    truncated = true;
                }
            }
        }
        if truncated && output_lines.len() >= GREP_MAX_RESULT_LINES {
            break;
        }
    }

    Ok(AgentToolResult::success_json(serde_json::json!({
        "pattern": pat,
        "path": if target.display.is_empty() { ".".to_string() } else { target.display },
        "matches": output_lines.join("\n"),
        "total_matches": total_matches,
        "files_matched": matched_files.len(),
        "files_scanned": files_scanned,
        "files_skipped_size": files_skipped_size,
        "files_skipped_binary": files_skipped_binary,
        "truncated": truncated,
    })))
}

/// `glob` — match files under a directory by glob pattern.
pub(super) async fn op_glob(
    space: &FsSpace,
    path: Option<&str>,
    pattern: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let pat =
        pattern
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| ToolError::ValidationFailed {
                message: "missing or empty 'pattern' for glob".into(),
            })?;
    let matcher = match Glob::new(pat) {
        Ok(g) => g.compile_matcher(),
        Err(e) => return Ok(AgentToolResult::error(format!("Invalid glob '{pat}': {e}"))),
    };
    let raw = path.unwrap_or("");
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let entries = match space.list_dir(&target, true).await {
        Ok(list) => list,
        Err(e) => return Ok(AgentToolResult::error(format!("glob: {e}"))),
    };

    let prefix = target.display.as_str();
    let mut matches = Vec::new();
    let mut truncated = false;
    for entry in entries {
        if entry.is_dir {
            continue;
        }
        let rel = if prefix.is_empty() {
            entry.path.as_str()
        } else {
            entry
                .path
                .strip_prefix(prefix)
                .unwrap_or(&entry.path)
                .trim_start_matches('/')
        };
        let name = rel.rsplit('/').next().unwrap_or(rel);
        if matcher.is_match(rel) || matcher.is_match(name) {
            if matches.len() >= GLOB_MAX_RESULTS {
                truncated = true;
                break;
            }
            matches.push(entry.path);
        }
    }

    Ok(AgentToolResult::success_json(serde_json::json!({
        "pattern": pat,
        "path": if target.display.is_empty() { ".".to_string() } else { target.display },
        "matches": matches,
        "count": matches.len(),
        "truncated": truncated,
    })))
}
