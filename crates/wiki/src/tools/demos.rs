use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction, ToolResult};
use agentik_proc::tool;
use async_trait::async_trait;
use serde_json::json;
use uuid::Uuid;

use super::{invalid_entry_id, resolve_entry, tool_err};
use crate::{attachments::demo_markdown_ref, service::WikiHandle, storage::types::AttachmentMeta};

const MAX_SOURCE_PAGE_CHARS: usize = 8_000;

fn attachment_id(id: &str) -> Result<Uuid, ToolError> {
    Uuid::parse_str(id).map_err(|_| ToolError::ValidationFailed {
        message: format!("Invalid attachment UUID: {id}"),
    })
}

fn saved_demo(meta: &AttachmentMeta, previous: Option<Uuid>) -> serde_json::Value {
    json!({
        "entry_id": meta.entry_id,
        "attachment_id": meta.id,
        "filename": meta.filename,
        "mime": meta.mime,
        "size": meta.size,
        "previous_attachment_id": previous,
        "cell_body": {
            "entry_id": meta.entry_id,
            "attachment_id": meta.id,
            "filename": meta.filename,
        },
        "markdown": demo_markdown_ref(&meta.entry_id, &meta.id, &meta.filename)
    })
}

#[tool(
    name = "wiki_attach_demo",
    description = "Save a React TSX demonstration as an immutable Wiki attachment. Returns its attachment metadata and `cell_body`. Insert or update a `demo` cell with `wiki_write_cell` (kind: \"demo\", body: `cell_body`) instead of pasting a wiki-demo block into a Markdown cell. Set previous_attachment_id when creating a revision."
)]
pub struct AttachDemoInput {
    #[desc = "Wiki entry UUID when title is unavailable"]
    id: Option<String>,
    #[desc = "Exact Wiki entry title"]
    title: Option<String>,
    #[desc = "File name ending in .tsx"]
    filename: String,
    #[desc = "Single TSX module up to 256 KiB with a default-exported React component. Import from react, @autonomics/agent-demo, d3 or animejs. Include all data and local components in the module."]
    source: String,
    #[desc = "Existing demo UUID under the same Wiki entry if saving a revision"]
    previous_attachment_id: Option<String>,
}

pub(super) struct AttachDemoTool(pub Arc<WikiHandle>);

#[async_trait]
impl ToolFunction for AttachDemoTool {
    type Input = AttachDemoInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.0, input.id, input.title).await?;
        let entry_id = Uuid::parse_str(&entry.id).map_err(|_| invalid_entry_id(&entry.id))?;
        let previous = input
            .previous_attachment_id
            .as_deref()
            .map(attachment_id)
            .transpose()?;
        let meta = self
            .0
            .attach_demo(entry_id, input.filename, input.source, previous)
            .await
            .map_err(tool_err)?;
        Ok(ToolResult::success_json(saved_demo(&meta, previous)))
    }
}

#[tool(
    name = "wiki_patch_demo",
    description = "Apply a Codex-format patch to the TSX source of an existing Wiki demo. Read the relevant lines with wiki_get_demo first. Use one *** Update File section with one or more @@ chunks. Returns the new immutable revision and its `cell_body`. Update the target `demo` cell with `wiki_write_cell` (operation: \"update\", body: `cell_body`)."
)]
pub struct PatchDemoInput {
    #[desc = "Wiki entry UUID when title is unavailable"]
    id: Option<String>,
    #[desc = "Exact title of the Wiki entry that owns the attachment"]
    title: Option<String>,
    #[desc = "UUID of the demo revision to patch"]
    attachment_id: String,
    #[desc = "Codex patch text (*** Begin Patch, *** Update File: filename.tsx, @@, -old/+new lines, *** End Patch). Include enough context to identify the changed lines. The attachment UUID selects the source; the patch filename is only a label."]
    patch: String,
}

pub(super) struct PatchDemoTool(pub Arc<WikiHandle>);

#[async_trait]
impl ToolFunction for PatchDemoTool {
    type Input = PatchDemoInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let patch = apply_patch::parse_patch(&input.patch).map_err(|error| {
            ToolError::ValidationFailed {
                message: format!("Invalid demo patch: {error}"),
            }
        })?;
        let [
            apply_patch::Hunk::UpdateFile {
                move_path: None,
                chunks,
                ..
            },
        ] = patch.hunks.as_slice()
        else {
            return Err(ToolError::ValidationFailed {
                message: "A demo patch must contain one *** Update File section without a move."
                    .into(),
            });
        };
        let base_id = attachment_id(&input.attachment_id)?;
        let entry = resolve_entry(&self.0, input.id, input.title).await?;
        let entry_id = Uuid::parse_str(&entry.id).map_err(|_| invalid_entry_id(&entry.id))?;
        let (base, source) = self.0.get_demo(entry_id, base_id).await.map_err(tool_err)?;
        let mut updated =
            apply_patch::compute_updated_content(&source, chunks).map_err(|error| {
                ToolError::ValidationFailed {
                    message: format!("Demo patch could not be applied: {error}"),
                }
            })?;
        if !source.ends_with('\n') && updated.ends_with('\n') {
            updated.pop();
        }
        if updated == source {
            return Err(ToolError::ValidationFailed {
                message: "The patch does not change the demo source.".into(),
            });
        }
        let revision = self
            .0
            .attach_demo(entry_id, base.filename, updated, Some(base_id))
            .await
            .map_err(tool_err)?;
        Ok(ToolResult::success_json(saved_demo(
            &revision,
            Some(base_id),
        )))
    }
}

#[tool(
    name = "wiki_get_demo",
    description = "Read the TSX source and Markdown reference of a Wiki demo. Source is paginated by Unicode character offset."
)]
pub struct GetDemoInput {
    #[desc = "Wiki entry UUID when title is unavailable"]
    id: Option<String>,
    #[desc = "Exact Wiki entry title"]
    title: Option<String>,
    #[desc = "Demo attachment UUID"]
    attachment_id: String,
    #[desc = "Starting character offset, default 0"]
    offset: Option<usize>,
    #[desc = "Maximum characters per response, up to 8000"]
    limit: Option<usize>,
}

pub(super) struct GetDemoTool(pub Arc<WikiHandle>);

#[async_trait]
impl ToolFunction for GetDemoTool {
    type Input = GetDemoInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.0, input.id, input.title).await?;
        let entry_id = Uuid::parse_str(&entry.id).map_err(|_| invalid_entry_id(&entry.id))?;
        let (meta, source) = self
            .0
            .get_demo(entry_id, attachment_id(&input.attachment_id)?)
            .await
            .map_err(tool_err)?;
        let total = source.chars().count();
        let offset = input.offset.unwrap_or(0).min(total);
        let count = input
            .limit
            .unwrap_or(MAX_SOURCE_PAGE_CHARS)
            .clamp(1, MAX_SOURCE_PAGE_CHARS)
            .min(total - offset);
        let source: String = source.chars().skip(offset).take(count).collect();
        let end = offset + count;
        Ok(ToolResult::success_json(json!({
            "entry_id": meta.entry_id,
            "attachment_id": meta.id,
            "filename": meta.filename,
            "markdown": demo_markdown_ref(&meta.entry_id, &meta.id, &meta.filename),
            "source": source,
            "offset": offset,
            "total_chars": total,
            "next_offset": (end < total).then_some(end)
        })))
    }
}
