//! Local workspace filesystem tool (`fs`) for built-in ARE agents.
//!
//! Replaces the multi-domain `vfs` tool with a pure-Rust, sandboxed local
//! workspace tool rooted at `data_dir` (plus optional `browser-downloads`).
//! No OpenDAL, no virtual mount table, no system shell subprocesses.

mod list;
mod read;
mod search;
pub mod space;
mod write;

use std::sync::Arc;

use agentik_core::tools::truncation::{DEFAULT_MAX_CHARS, TruncationConfig, truncate_tool_output};
use agentik_core::tools::{ToolError, ToolFunction, ToolRegistration};
use agentik_proc::tool;
use agentik_sdk::types::{
    ToolImageSource, ToolResult as AgentToolResult, ToolResultBlock, ToolResultContent,
};
use async_trait::async_trait;
use local_fs::LocalStore;

pub use space::{BROWSER_DOWNLOADS_PREFIX, FsSpace};

const FS_OUTPUT_MARGIN: usize = 256;
const FS_IMAGE_MAX_BASE64_CHARS: usize = 6 * 1024 * 1024;
const FS_IMAGE_MAX_COUNT: usize = 4;

#[tool(
    name = "fs",
    description = "Sandboxed local workspace filesystem operations in pure Rust (no system shell). \
        All paths are relative to the agent workspace (`data_dir`, e.g. `work/input.tsv`, \
        `downloads/data.csv`, `workspaces/<name>/result.png`); files downloaded by the browser \
        live under `browser-downloads/<filename>`. \
        Supported ops: read, read_chunk, cat, head, tail, wc, ls, tree, stat, grep, glob, \
        write, edit, patch, touch, mkdir, rm, cp, mv. \
        For long lines or minified HTML, use read_chunk and follow next_offset with source_version \
        until eof=true. read detects image files (png, jpg, jpeg, gif, webp, up to 4 MiB) and \
        returns them as image blocks, and formats Jupyter notebooks (.ipynb)."
)]
pub struct FsToolInput {
    #[desc = "Operation: read|read_chunk|cat|head|tail|wc|ls|tree|stat|grep|glob|write|edit|patch|touch|mkdir|rm|cp|mv"]
    pub op: String,
    #[desc = "Workspace-relative path (file or directory), e.g. `work/input.tsv` or `browser-downloads/file.csv`. Omit or pass `.` for workspace root (ls/tree/grep/glob)."]
    pub path: Option<String>,
    #[desc = "Source workspace-relative path for cp/mv."]
    pub src: Option<String>,
    #[desc = "Destination workspace-relative path for cp/mv."]
    pub dst: Option<String>,
    #[desc = "Content to write (for write op)."]
    pub content: Option<String>,
    #[desc = "Text to find (for edit op). Matched with fuzzy line/substring tolerance."]
    pub old_string: Option<String>,
    #[desc = "Replacement text (for edit op)."]
    pub new_string: Option<String>,
    #[desc = "Replace all occurrences (for edit op). Default false."]
    pub replace_all: Option<bool>,
    #[desc = "Codex-format multi-file patch text (for patch op). Format: '*** Begin Patch\\n*** Update File: work/file.txt\\n@@\\n-old\\n+new\\n*** End Patch'"]
    pub patch: Option<String>,
    #[desc = "Operate recursively (for ls/rm)."]
    pub recursive: Option<bool>,
    #[desc = "Regex pattern (for grep) or glob pattern (for glob)."]
    pub pattern: Option<String>,
    #[desc = "Glob filter to narrow grep file candidates, e.g. '*.tsv'."]
    pub glob: Option<String>,
    #[desc = "Grep output mode: 'content' (default), 'files_with_matches', or 'count'."]
    pub output_mode: Option<String>,
    #[desc = "Context lines before each match (grep -B). Content mode only."]
    pub before: Option<usize>,
    #[desc = "Context lines after each match (grep -A). Content mode only."]
    pub after: Option<usize>,
    #[desc = "Case-insensitive matching for grep. Default: smart-case."]
    pub case_insensitive: Option<bool>,
    #[desc = "1-indexed start line (read/cat/head), entry offset (ls/tree), or 0-based byte offset (read_chunk ONLY)."]
    pub offset: Option<usize>,
    #[desc = "Max lines (read/cat/head/tail) or entries (ls default 200, tree default 500 cap 1000)."]
    pub limit: Option<usize>,
    #[desc = "Max bytes for cat (cap 10 MiB) or page size for read_chunk (4..4096, default 4096)."]
    pub max_bytes: Option<usize>,
    #[desc = "For read_chunk: source_version returned by the previous page."]
    pub source_version: Option<String>,
}

pub struct FsTool {
    space: FsSpace,
}

impl FsTool {
    pub fn new(space: FsSpace) -> Self {
        Self { space }
    }
}

#[async_trait]
impl ToolFunction for FsTool {
    type Input = FsToolInput;

    fn finish_on_cancel(&self) -> bool {
        true
    }

    async fn run(&self, input: Self::Input) -> Result<AgentToolResult, ToolError> {
        let space = &self.space;
        let result = match input.op.as_str() {
            "read" => read::op_read(space, input.path.as_deref(), input.offset, input.limit).await,
            "read_chunk" => {
                read::op_read_chunk(
                    space,
                    input.path.as_deref(),
                    input.offset,
                    input.max_bytes,
                    input.source_version.as_deref(),
                    input.limit,
                )
                .await
            }
            "cat" => {
                read::op_cat(
                    space,
                    input.path.as_deref(),
                    input.offset,
                    input.limit,
                    input.max_bytes,
                )
                .await
            }
            "head" => read::op_head(space, input.path.as_deref(), input.offset, input.limit).await,
            "tail" => read::op_tail(space, input.path.as_deref(), input.offset, input.limit).await,
            "wc" => read::op_wc(space, input.path.as_deref()).await,
            "ls" => {
                list::op_ls(
                    space,
                    input.path.as_deref(),
                    input.recursive,
                    input.limit,
                    input.offset,
                )
                .await
            }
            "tree" => list::op_tree(space, input.path.as_deref(), input.limit, input.offset).await,
            "stat" => list::op_stat(space, input.path.as_deref()).await,
            "grep" => {
                search::op_grep(
                    space,
                    input.path.as_deref(),
                    input.pattern.as_deref(),
                    input.glob.as_deref(),
                    input.output_mode.as_deref(),
                    input.before,
                    input.after,
                    input.case_insensitive,
                )
                .await
            }
            "glob" => search::op_glob(space, input.path.as_deref(), input.pattern.as_deref()).await,
            "write" => {
                write::op_write(space, input.path.as_deref(), input.content.as_deref()).await
            }
            "edit" => {
                write::op_edit(
                    space,
                    input.path.as_deref(),
                    input.old_string.as_deref(),
                    input.new_string.as_deref(),
                    input.replace_all,
                )
                .await
            }
            "patch" => write::op_patch(space, input.patch.as_deref()).await,
            "touch" => write::op_touch(space, input.path.as_deref()).await,
            "mkdir" => write::op_mkdir(space, input.path.as_deref()).await,
            "rm" => write::op_rm(space, input.path.as_deref(), input.recursive).await,
            "cp" => write::op_cp(space, input.src.as_deref(), input.dst.as_deref()).await,
            "mv" => write::op_mv(space, input.src.as_deref(), input.dst.as_deref()).await,
            other => Ok(AgentToolResult::error(format!(
                "Unknown or unsupported operation '{other}'. \
                 Supported: read read_chunk cat head tail wc ls tree stat grep glob \
                 write edit patch touch mkdir rm cp mv."
            ))),
        };

        result
            .map(bound_fs_output)
            .map_err(|error| bound_tool_error(&error))
    }
}

/// Register the local workspace `fs` tool for an agent.
pub fn fs_registrations(
    workspace: Arc<LocalStore>,
    browser_downloads: Option<Arc<LocalStore>>,
) -> Vec<ToolRegistration> {
    vec![ToolRegistration::from(FsTool::new(FsSpace::new(
        workspace,
        browser_downloads,
    )))]
}

fn output_config() -> TruncationConfig {
    let mut config = TruncationConfig::default();
    config.max_chars = DEFAULT_MAX_CHARS.saturating_sub(FS_OUTPUT_MARGIN).max(256);
    config
}

fn bound_fs_output(mut result: AgentToolResult) -> AgentToolResult {
    let config = output_config();
    match &mut result.content {
        ToolResultContent::Text(content) => {
            *content = truncate_tool_output(content, &config).content;
        }
        ToolResultContent::Json(value) => {
            if let Ok(serialized) = serde_json::to_string(value) {
                let original_chars = serialized.chars().count();
                if original_chars > config.max_chars {
                    let truncated = truncate_tool_output(&serialized, &config);
                    *value = serde_json::json!({
                        "truncated": true,
                        "original_chars": original_chars,
                        "content": truncated.content,
                    });
                }
            }
        }
        ToolResultContent::Blocks(blocks) => {
            let mut images = 0usize;
            for block in blocks.iter_mut() {
                match block {
                    ToolResultBlock::Text { text } => {
                        *text = truncate_tool_output(text, &config).content;
                    }
                    ToolResultBlock::Image {
                        source: ToolImageSource::Base64 { data, .. },
                    } => {
                        images += 1;
                        if images > FS_IMAGE_MAX_COUNT || data.len() > FS_IMAGE_MAX_BASE64_CHARS {
                            *block = ToolResultBlock::Text {
                                text: "Image omitted because it exceeded the tool image budget."
                                    .to_string(),
                            };
                        }
                    }
                }
            }
        }
    }
    result
}

fn bound_tool_error(error: &ToolError) -> ToolError {
    let config = output_config();
    let bounded = |value: &str| truncate_tool_output(value, &config).content;
    match error {
        ToolError::NotFound { name } => ToolError::NotFound {
            name: bounded(name),
        },
        ToolError::ValidationFailed { message } => ToolError::ValidationFailed {
            message: bounded(message),
        },
        ToolError::ExecutionFailed { source } => ToolError::ExecutionFailed {
            source: Box::new(BoundedToolError(bounded(&source.to_string()))),
        },
        ToolError::Timeout { seconds } => ToolError::Timeout { seconds: *seconds },
        ToolError::Cancel => ToolError::Cancel,
        ToolError::RegistryError { message } => ToolError::RegistryError {
            message: bounded(message),
        },
    }
}

#[derive(Debug)]
struct BoundedToolError(String);

impl std::fmt::Display for BoundedToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BoundedToolError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn make_tool() -> (Arc<LocalStore>, Arc<LocalStore>, ToolRegistration) {
        let ws = Arc::new(LocalStore::new_temp());
        let bd = Arc::new(LocalStore::new_temp());
        ws.ensure_root().unwrap();
        bd.ensure_root().unwrap();
        let reg = fs_registrations(ws.clone(), Some(bd.clone()))
            .into_iter()
            .next()
            .unwrap();
        (ws, bd, reg)
    }

    async fn run_json(reg: &ToolRegistration, args: Value) -> Value {
        let res = reg.implementation.execute(args).await.unwrap();
        assert!(
            !res.is_error.unwrap_or(false),
            "expected success, got: {}",
            res.text_content()
        );
        serde_json::from_str(&res.text_content()).unwrap()
    }

    #[tokio::test]
    async fn write_read_edit_patch_and_search_roundtrip() {
        let (_ws, _bd, tool) = make_tool();

        let written = run_json(
            &tool,
            json!({ "op": "write", "path": "work/notes.txt", "content": "alpha\nbeta\ngamma\n" }),
        )
        .await;
        assert_eq!(written["path"], "work/notes.txt");

        let read = run_json(&tool, json!({ "op": "read", "path": "work/notes.txt" })).await;
        assert!(read["content"].as_str().unwrap().contains("2\tbeta"));

        let edited = run_json(
            &tool,
            json!({
                "op": "edit",
                "path": "work/notes.txt",
                "old_string": "beta",
                "new_string": "BETA_UPDATED"
            }),
        )
        .await;
        assert_eq!(edited["replacements"], 1);

        let patched = run_json(
            &tool,
            json!({
                "op": "patch",
                "patch": "*** Begin Patch\n*** Update File: work/notes.txt\n@@\n alpha\n-BETA_UPDATED\n+beta_patched\n gamma\n*** End Patch"
            }),
        )
        .await;
        assert_eq!(patched["changes"][0]["action"], "update");

        let grepped = run_json(
            &tool,
            json!({ "op": "grep", "path": "work", "pattern": "beta_patched" }),
        )
        .await;
        assert_eq!(grepped["total_matches"], 1);
        assert!(
            grepped["matches"]
                .as_str()
                .unwrap()
                .contains("work/notes.txt:2:beta_patched")
        );

        let globbed = run_json(&tool, json!({ "op": "glob", "pattern": "**/*.txt" })).await;
        assert_eq!(globbed["matches"], json!(["work/notes.txt"]));
    }

    #[tokio::test]
    async fn read_image_returns_base64_block_and_read_chunk_paginates() {
        let (ws, _bd, tool) = make_tool();
        ws.write_bytes("plots/fig.png", b"\x89PNG\r\n\x1a\n1234".to_vec())
            .await
            .unwrap();
        let img = tool
            .implementation
            .execute(json!({ "op": "read", "path": "plots/fig.png" }))
            .await
            .unwrap();
        match img.content {
            ToolResultContent::Blocks(blocks) => {
                assert!(matches!(
                    blocks.first(),
                    Some(ToolResultBlock::Image {
                        source: ToolImageSource::Base64 { media_type, .. }
                    }) if media_type == "image/png"
                ));
            }
            other => panic!("expected image block, got {other:?}"),
        }

        ws.write_bytes("long.txt", "你好世界abcdefghij".as_bytes().to_vec())
            .await
            .unwrap();
        let p1 = run_json(
            &tool,
            json!({ "op": "read_chunk", "path": "long.txt", "max_bytes": 6 }),
        )
        .await;
        assert_eq!(p1["content"], "你好");
        assert_eq!(p1["eof"], false);
        let p2 = run_json(
            &tool,
            json!({
                "op": "read_chunk",
                "path": "long.txt",
                "offset": p1["next_offset"],
                "max_bytes": 6,
                "source_version": p1["source_version"]
            }),
        )
        .await;
        assert_eq!(p2["content"], "世界");
    }

    #[tokio::test]
    async fn browser_downloads_routes_and_moves_into_workspace() {
        let (ws, bd, tool) = make_tool();
        bd.write_bytes("table.csv", b"a,b\n1,2\n".to_vec())
            .await
            .unwrap();

        let root_ls = run_json(&tool, json!({ "op": "ls" })).await;
        assert!(
            root_ls["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == "browser-downloads" && e["is_dir"] == true)
        );

        let moved = run_json(
            &tool,
            json!({
                "op": "mv",
                "src": "browser-downloads/table.csv",
                "dst": "work/table.csv"
            }),
        )
        .await;
        assert_eq!(moved["moved"], true);
        assert_eq!(
            ws.read_bytes("work/table.csv").await.unwrap(),
            b"a,b\n1,2\n"
        );
        assert!(bd.read_bytes("table.csv").await.is_err());
    }

    #[tokio::test]
    async fn rejects_traversal_foreign_schemes_and_removed_vfs_ops() {
        let (_ws, _bd, tool) = make_tool();
        assert!(
            tool.implementation
                .execute(json!({ "op": "read", "path": "../../etc/passwd" }))
                .await
                .is_err()
        );
        assert!(
            tool.implementation
                .execute(json!({ "op": "read", "path": "ht://share/file.tsv" }))
                .await
                .is_err()
        );
        let removed = tool
            .implementation
            .execute(json!({ "op": "mount_list" }))
            .await
            .unwrap();
        assert_eq!(removed.is_error, Some(true));
    }
}
