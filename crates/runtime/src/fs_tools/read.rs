//! Reading operations: `read`, `read_chunk`, `cat`, `head`, `tail`, `wc`.

use agentik_core::tools::ToolError;
use agentik_sdk::types::{ToolImageSource, ToolResult as AgentToolResult, ToolResultBlock};
use base64::Engine as _;
use local_fs::{LocalEntry, LocalFsError};
use sha2::{Digest, Sha256};

use super::space::FsSpace;

const DEFAULT_MAX_LINES: usize = 2000;
const CAT_MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_PAGE_BYTES: usize = 4096;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
pub(super) const FS_IMAGE_MAX_BYTES: u64 = 4 * 1024 * 1024;

const BINARY_SAMPLE_SIZE: usize = 8192;
const BINARY_CONTROL_RATIO: f32 = 0.30;

pub(crate) fn is_binary(data: &[u8]) -> bool {
    let sample = &data[..data.len().min(BINARY_SAMPLE_SIZE)];
    if sample.is_empty() {
        return false;
    }
    if sample.contains(&0) {
        return true;
    }
    let ctrl = sample
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x0C))
        .count();
    (ctrl as f32 / sample.len() as f32) > BINARY_CONTROL_RATIO
}

pub(crate) fn binary_refused(path: &str, size: u64) -> AgentToolResult {
    AgentToolResult::error(format!(
        "'{path}' appears to be a binary file ({size} bytes). \
         Use `stat` to inspect metadata, or dispatch an external ACP harness to process binary data."
    ))
}

fn require_path<'a>(path: Option<&'a str>, op: &str) -> Result<&'a str, ToolError> {
    path.filter(|p| !p.trim().is_empty())
        .ok_or_else(|| ToolError::ValidationFailed {
            message: format!("missing or empty 'path' for {op}"),
        })
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::ValidationFailed {
        message: message.into(),
    }
}

/// `read` — numbered text lines, base64 image block, or formatted `.ipynb` notebook.
pub(super) async fn op_read(
    space: &FsSpace,
    path: Option<&str>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "read")?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    if target.rel.is_empty() {
        return Ok(AgentToolResult::error(format!(
            "read: '{raw}' is a directory. Use 'ls' or 'tree' to list its contents."
        )));
    }
    let meta = match space.stat(&target).await {
        Ok(m) => m,
        Err(LocalFsError::NotFound(_)) => {
            return Ok(AgentToolResult::error(format!(
                "read: '{}': No such file or directory",
                target.display
            )));
        }
        Err(e) => return Ok(AgentToolResult::error(format!("read: '{raw}': {e}"))),
    };
    if meta.is_dir {
        return Ok(AgentToolResult::error(format!(
            "read: '{}' is a directory. Use 'ls' or 'tree' to list its contents.",
            target.display
        )));
    }

    let ext = std::path::Path::new(&target.display)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "ipynb" {
        return read_notebook(&target.store, &target.rel, &target.display, meta.len).await;
    }
    if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return read_image(&target.store, &target.rel, &target.display, &ext, meta.len).await;
    }
    read_text_numbered(
        &target.store,
        &target.rel,
        &target.display,
        meta.len,
        offset,
        limit,
    )
    .await
}

async fn read_text_numbered(
    store: &local_fs::LocalStore,
    rel: &str,
    display: &str,
    total_size: u64,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    if total_size == 0 {
        return Ok(AgentToolResult::success_json(serde_json::json!({
            "path": display,
            "content": "(file exists but is empty)",
            "total_size": 0,
        })));
    }
    let data = store
        .read_bytes(rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    if is_binary(&data) {
        return Ok(binary_refused(display, total_size));
    }
    let content = String::from_utf8_lossy(&data);
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();

    let start = offset.unwrap_or(1).saturating_sub(1).min(total_lines);
    let end = match limit {
        Some(n) => (start + n).min(total_lines),
        None => (start + DEFAULT_MAX_LINES).min(total_lines),
    };

    let width = end.to_string().len().max(3);
    let mut out = String::new();
    for (i, line) in lines[start..end].iter().enumerate() {
        let n = start + i + 1;
        out.push_str(&format!("{n:>width$}\t{line}\n"));
    }

    let truncated = end < total_lines;
    if limit.is_none() && truncated {
        let remaining = total_lines - end;
        out.push_str(&format!(
            "\n... ({remaining} more lines, use offset={} to continue)\n",
            end + 1
        ));
    }

    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": display,
        "content": out,
        "start_line": start + 1,
        "lines_read": end - start,
        "total_lines": total_lines,
        "total_size": total_size,
        "truncated": truncated,
    })))
}

async fn read_image(
    store: &local_fs::LocalStore,
    rel: &str,
    display: &str,
    ext: &str,
    total_size: u64,
) -> Result<AgentToolResult, ToolError> {
    if total_size == 0 {
        return Ok(AgentToolResult::error(format!(
            "Image file is empty: {display}"
        )));
    }
    if total_size > FS_IMAGE_MAX_BYTES {
        return Ok(AgentToolResult::error(
            "Image exceeds the 4 MiB vision input cap; render a smaller page or crop the region of interest.",
        ));
    }
    let data = store
        .read_bytes(rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    let media_type = match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
    Ok(AgentToolResult::with_blocks(vec![ToolResultBlock::Image {
        source: ToolImageSource::Base64 {
            media_type: media_type.to_string(),
            data: encoded,
        },
    }]))
}

async fn read_notebook(
    store: &local_fs::LocalStore,
    rel: &str,
    display: &str,
    total_size: u64,
) -> Result<AgentToolResult, ToolError> {
    if total_size == 0 {
        return Ok(AgentToolResult::error(format!(
            "Notebook file is empty: {display}"
        )));
    }
    let data = store
        .read_bytes(rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    let raw = String::from_utf8_lossy(&data);
    let nb: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            return Ok(AgentToolResult::error(format!(
                "Invalid notebook JSON in {display}: {e}"
            )));
        }
    };
    let cells = nb.get("cells").and_then(|c| c.as_array());
    let cell_count = cells.map_or(0, |c| c.len());
    let mut out = format!("Jupyter notebook: {display}\n{cell_count} cells\n\n");
    if let Some(cells) = cells {
        for (idx, cell) in cells.iter().enumerate() {
            let cell_type = cell
                .get("cell_type")
                .and_then(|t| t.as_str())
                .unwrap_or("unknown");
            out.push_str(&format!("─ Cell {} [{cell_type}] ─\n", idx + 1));
            if let Some(source) = cell.get("source") {
                let text = extract_source(source);
                out.push_str(&text);
                if !text.ends_with('\n') {
                    out.push('\n');
                }
            }
            if cell_type == "code"
                && let Some(outputs) = cell.get("outputs").and_then(|o| o.as_array())
            {
                for output in outputs {
                    if let Some(text) = output.get("text").and_then(|t| t.as_str()) {
                        out.push_str("[output]\n");
                        out.push_str(text);
                        if !text.ends_with('\n') {
                            out.push('\n');
                        }
                    } else if let Some(data) = output
                        .get("data")
                        .and_then(|d| d.get("text/plain"))
                        .and_then(|t| t.as_str())
                    {
                        out.push_str("[output]\n");
                        out.push_str(data);
                        out.push('\n');
                    }
                }
            }
            out.push('\n');
        }
    }
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": display,
        "content": out,
        "cell_count": cell_count,
        "total_size": total_size,
    })))
}

fn extract_source(source: &serde_json::Value) -> String {
    if let Some(s) = source.as_str() {
        return s.to_string();
    }
    if let Some(arr) = source.as_array() {
        return arr
            .iter()
            .filter_map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

fn metadata_version(meta: &LocalEntry) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{:?}", (meta.len, meta.modified)).as_bytes())
    )
}

/// `read_chunk` — bounded UTF-8 byte range pagination.
pub(super) async fn op_read_chunk(
    space: &FsSpace,
    path: Option<&str>,
    offset: Option<usize>,
    max_bytes: Option<usize>,
    expected_version: Option<&str>,
    limit: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = path
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| invalid("read_chunk requires a nonempty path"))?;
    if raw.len() > 1024 {
        return Err(invalid("read_chunk path exceeds 1024 bytes"));
    }
    if limit.is_some() {
        return Err(invalid("read_chunk uses max_bytes, not a line limit"));
    }
    let budget = max_bytes.unwrap_or(MAX_PAGE_BYTES);
    if !(4..=MAX_PAGE_BYTES).contains(&budget) {
        return Err(invalid("read_chunk max_bytes must be 4..4096"));
    }
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let meta = space
        .stat(&target)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    if meta.is_dir {
        return Err(invalid("read_chunk requires a file"));
    }
    let token = metadata_version(&meta);
    if expected_version.is_some_and(|v| v != token) {
        return Err(invalid(
            "read_chunk source metadata changed; restart pagination",
        ));
    }
    let start = offset.unwrap_or(0) as u64;
    if start > 0 && expected_version.is_none() {
        return Err(invalid(
            "read_chunk continuation requires the previous source_version",
        ));
    }
    let total = meta.len;
    if start > total {
        return Err(invalid("read_chunk offset exceeds file size"));
    }
    let end = start.saturating_add(budget as u64 + 3).min(total);
    let data = if start == total {
        Vec::new()
    } else {
        space
            .read_range(&target, start..end)
            .await
            .map_err(|e| ToolError::from(e.to_string()))?
    };
    if data.len() as u64 != end - start {
        return Err(invalid(
            "read_chunk short range read; source may have changed",
        ));
    }
    if data.contains(&0) {
        return Err(invalid("read_chunk refuses binary/NUL data"));
    }
    let valid = match std::str::from_utf8(&data) {
        Ok(s) => s,
        Err(e) if e.error_len().is_none() && end < total => {
            std::str::from_utf8(&data[..e.valid_up_to()])
                .map_err(|_| invalid("read_chunk invalid UTF-8"))?
        }
        Err(_) => {
            return Err(invalid(
                "read_chunk requires UTF-8 at the requested byte boundary; use returned next_offset",
            ));
        }
    };
    let mut take = valid.len().min(budget);
    while !valid.is_char_boundary(take) {
        take -= 1;
    }
    if take == 0 && start < total {
        return Err(invalid("read_chunk cannot advance at this byte boundary"));
    }
    let after = space
        .stat(&target)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    if metadata_version(&after) != token {
        return Err(invalid(
            "read_chunk source metadata changed during range read",
        ));
    }
    let next = start + take as u64;
    let eof = next == total;
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "content": &valid[..take],
        "byte_offset": start,
        "bytes_read": take,
        "total_bytes": total,
        "next_offset": if eof { None } else { Some(next) },
        "eof": eof,
        "source_version": token,
        "source_version_kind": "metadata_consistency_token_not_content_hash",
        "output_truncated": false,
        "content_complete": eof && start == 0,
    })))
}

/// `cat` — plain text read, no line numbers.
pub(super) async fn op_cat(
    space: &FsSpace,
    path: Option<&str>,
    offset: Option<usize>,
    limit: Option<usize>,
    max_bytes: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "cat")?;
    let max_bytes = max_bytes.unwrap_or(CAT_MAX_BYTES);
    if max_bytes == 0 || max_bytes > CAT_MAX_BYTES {
        return Err(invalid(format!(
            "cat 'max_bytes' must be between 1 and {CAT_MAX_BYTES}"
        )));
    }
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let meta = match space.stat(&target).await {
        Ok(m) => m,
        Err(LocalFsError::NotFound(_)) => {
            return Ok(AgentToolResult::error(format!(
                "cat: '{}': No such file or directory",
                target.display
            )));
        }
        Err(e) => return Ok(AgentToolResult::error(format!("cat: '{raw}': {e}"))),
    };
    if meta.is_dir {
        return Ok(AgentToolResult::error(format!(
            "cat: '{}' is a directory. Use 'ls' or 'tree' to list its contents.",
            target.display
        )));
    }
    if meta.len == 0 {
        return Ok(AgentToolResult::success_json(serde_json::json!({
            "path": target.display,
            "content": "(file is empty)",
            "total_size": 0,
        })));
    }
    if meta.len > max_bytes as u64 {
        return Ok(AgentToolResult::error(format!(
            "cat: '{}' is too large: {} bytes (max_bytes: {max_bytes})",
            target.display, meta.len
        )));
    }
    let bytes = target
        .store
        .read_bytes(&target.rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    if is_binary(&bytes) {
        return Ok(binary_refused(&target.display, bytes.len() as u64));
    }
    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start = offset.unwrap_or(1).saturating_sub(1).min(total_lines);
    let end = match limit {
        Some(n) => (start + n).min(total_lines),
        None => total_lines,
    };
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "content": lines[start..end].join("\n"),
        "start_line": start + 1,
        "lines_read": end - start,
        "total_lines": total_lines,
        "total_size": meta.len,
    })))
}

/// `head` — first `limit` lines (default 20).
pub(super) async fn op_head(
    space: &FsSpace,
    path: Option<&str>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "head")?;
    let n = limit.unwrap_or(20);
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let meta = match space.stat(&target).await {
        Ok(m) => m,
        Err(LocalFsError::NotFound(_)) => {
            return Ok(AgentToolResult::error(format!(
                "head: '{}': No such file or directory",
                target.display
            )));
        }
        Err(e) => return Ok(AgentToolResult::error(format!("head: '{raw}': {e}"))),
    };
    if meta.is_dir {
        return Ok(AgentToolResult::error(format!(
            "head: '{}' is a directory. Use 'ls' or 'tree' to list its contents.",
            target.display
        )));
    }
    let bytes = target
        .store
        .read_bytes(&target.rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    if is_binary(&bytes) {
        return Ok(binary_refused(&target.display, bytes.len() as u64));
    }
    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start = offset.unwrap_or(1).saturating_sub(1).min(total);
    let end = (start + n).min(total);
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "content": lines[start..end].join("\n"),
        "lines_returned": end - start,
        "total_lines": total,
    })))
}

/// `tail` — last `limit` lines (default 20).
pub(super) async fn op_tail(
    space: &FsSpace,
    path: Option<&str>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "tail")?;
    let n = limit.unwrap_or(20);
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let meta = match space.stat(&target).await {
        Ok(m) => m,
        Err(LocalFsError::NotFound(_)) => {
            return Ok(AgentToolResult::error(format!(
                "tail: '{}': No such file or directory",
                target.display
            )));
        }
        Err(e) => return Ok(AgentToolResult::error(format!("tail: '{raw}': {e}"))),
    };
    if meta.is_dir {
        return Ok(AgentToolResult::error(format!(
            "tail: '{}' is a directory. Use 'ls' or 'tree' to list its contents.",
            target.display
        )));
    }
    let bytes = target
        .store
        .read_bytes(&target.rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    if is_binary(&bytes) {
        return Ok(binary_refused(&target.display, bytes.len() as u64));
    }
    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start = total.saturating_sub(n);
    let mut payload = serde_json::json!({
        "path": target.display,
        "content": lines[start..].join("\n"),
        "lines_returned": total - start,
        "total_lines": total,
    });
    if offset.is_some() {
        payload["offset_ignored"] = serde_json::json!(true);
    }
    Ok(AgentToolResult::success_json(payload))
}

/// `wc` — count lines, words, and bytes.
pub(super) async fn op_wc(
    space: &FsSpace,
    path: Option<&str>,
) -> Result<AgentToolResult, ToolError> {
    let raw = require_path(path, "wc")?;
    let target = space.resolve(raw).map_err(ToolError::from)?;
    let data = target
        .store
        .read_bytes(&target.rel)
        .await
        .map_err(|e| ToolError::from(e.to_string()))?;
    let bytes = data.len();
    let text = String::from_utf8_lossy(&data);
    Ok(AgentToolResult::success_json(serde_json::json!({
        "path": target.display,
        "lines": text.lines().count(),
        "words": text.split_whitespace().count(),
        "bytes": bytes,
    })))
}
