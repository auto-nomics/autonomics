//! Agent tools for Excalidraw drawing cells. The scene is plain
//! `.excalidraw` JSON; elements need only a `type`, the editor completes the
//! rest (ids, seeds, bound text) when the drawing is opened.
use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction, ToolResult};
use agentik_proc::tool;
use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{invalid_entry_id, resolve_entry, tool_err};
use crate::{
    attachments::{excalidraw_markdown_ref, extract_excalidraw_text},
    service::WikiHandle,
    storage::types::AttachmentMeta,
};

const MAX_SOURCE_PAGE_CHARS: usize = 8_000;

fn attachment_id(id: &str) -> Result<Uuid, ToolError> {
    Uuid::parse_str(id).map_err(|_| ToolError::ValidationFailed {
        message: format!("Invalid attachment UUID: {id}"),
    })
}

fn drawing_markdown(meta: &AttachmentMeta, source: &str) -> String {
    excalidraw_markdown_ref(
        &meta.entry_id,
        &meta.id,
        &meta.filename,
        &extract_excalidraw_text(source),
    )
}

fn saved(meta: &AttachmentMeta, source: &str, previous: Option<Uuid>) -> serde_json::Value {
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
        "markdown": drawing_markdown(meta, source),
    })
}

#[tool(
    name = "wiki_attach_excalidraw",
    description = "Save an Excalidraw drawing (a .excalidraw JSON scene: flowcharts, architecture sketches, concept maps) as an immutable Wiki attachment. Returns its attachment metadata and `cell_body`. Insert or update an `excalidraw` cell with `wiki_write_cell` (kind: \"excalidraw\", body: `cell_body`). Set previous_attachment_id when saving a revision."
)]
pub struct AttachExcalidrawInput {
    #[desc = "Wiki entry UUID when title is unavailable"]
    id: Option<String>,
    #[desc = "Exact Wiki entry title"]
    title: Option<String>,
    #[desc = "File name ending in .excalidraw; its stem is the drawing title"]
    filename: String,
    #[desc = "The scene JSON, up to 8 MiB: {type: excalidraw, elements: [...], appState: {}, files: {}}. Each element needs a type (rectangle, ellipse, diamond, text, arrow, line, freedraw, image); shapes take x, y, width, height, backgroundColor; arrows take start {x, y}, end {x, y} and startBinding/endBinding {id, focus, gap} naming the elements they join; text takes x, y, text, fontSize. Ids, seeds and versions may be omitted: the editor completes them."]
    source: String,
    #[desc = "Existing drawing UUID under the same Wiki entry if saving a revision"]
    previous_attachment_id: Option<String>,
}

pub struct AttachExcalidrawTool(pub Arc<WikiHandle>);

#[async_trait]
impl ToolFunction for AttachExcalidrawTool {
    type Input = AttachExcalidrawInput;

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
            .attach_excalidraw(entry_id, input.filename, input.source.clone(), previous)
            .await
            .map_err(tool_err)?;
        Ok(ToolResult::success_json(saved(
            &meta,
            &input.source,
            previous,
        )))
    }
}

#[tool(
    name = "wiki_patch_excalidraw",
    description = "Apply a Codex-format patch to the JSON of an existing Wiki drawing. Read the relevant lines with wiki_get_excalidraw first. Use one *** Update File section with one or more @@ chunks. Returns the new immutable revision and its `cell_body`. Update the target `excalidraw` cell with `wiki_write_cell` (operation: \"update\", body: `cell_body`)."
)]
pub struct PatchExcalidrawInput {
    #[desc = "Wiki entry UUID when title is unavailable"]
    id: Option<String>,
    #[desc = "Exact title of the Wiki entry that owns the attachment"]
    title: Option<String>,
    #[desc = "UUID of the drawing revision to patch"]
    attachment_id: String,
    #[desc = "Codex patch text (*** Begin Patch, *** Update File: name.excalidraw, @@, -old/+new lines, *** End Patch). The attachment UUID selects the scene; the patch filename is only a label."]
    patch: String,
}

pub struct PatchExcalidrawTool(pub Arc<WikiHandle>);

#[async_trait]
impl ToolFunction for PatchExcalidrawTool {
    type Input = PatchExcalidrawInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let patch = apply_patch::parse_patch(&input.patch).map_err(|error| {
            ToolError::ValidationFailed {
                message: format!("Invalid drawing patch: {error}"),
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
                message: "A drawing patch must contain one *** Update File section without a move."
                    .into(),
            });
        };
        let base_id = attachment_id(&input.attachment_id)?;
        let entry = resolve_entry(&self.0, input.id, input.title).await?;
        let entry_id = Uuid::parse_str(&entry.id).map_err(|_| invalid_entry_id(&entry.id))?;
        let (base, source) = self
            .0
            .get_excalidraw(entry_id, base_id)
            .await
            .map_err(tool_err)?;
        let mut updated =
            apply_patch::compute_updated_content(&source, chunks).map_err(|error| {
                ToolError::ValidationFailed {
                    message: format!("Drawing patch could not be applied: {error}"),
                }
            })?;
        if !source.ends_with('\n') && updated.ends_with('\n') {
            updated.pop();
        }
        if updated == source {
            return Err(ToolError::ValidationFailed {
                message: "The patch does not change the drawing.".into(),
            });
        }
        // Pretty-printed one element per line keeps later patches small.
        if let Ok(scene) = serde_json::from_str::<Value>(&updated)
            && let Ok(pretty) = serde_json::to_string_pretty(&scene)
        {
            updated = pretty;
        }
        let revision = self
            .0
            .attach_excalidraw(entry_id, base.filename, updated.clone(), Some(base_id))
            .await
            .map_err(tool_err)?;
        Ok(ToolResult::success_json(saved(
            &revision,
            &updated,
            Some(base_id),
        )))
    }
}

#[tool(
    name = "wiki_get_excalidraw",
    description = "Read the JSON scene and Markdown reference of a Wiki drawing. Embedded images are left out unless include_files is true. The scene is paginated by Unicode character offset."
)]
pub struct GetExcalidrawInput {
    #[desc = "Wiki entry UUID when title is unavailable"]
    id: Option<String>,
    #[desc = "Exact Wiki entry title"]
    title: Option<String>,
    #[desc = "Drawing attachment UUID"]
    attachment_id: String,
    #[desc = "Starting character offset, default 0"]
    offset: Option<usize>,
    #[desc = "Maximum characters per response, up to 8000"]
    limit: Option<usize>,
    #[desc = "Include the base64 `files` map (pasted or inserted images), default false"]
    include_files: Option<bool>,
}

pub struct GetExcalidrawTool(pub Arc<WikiHandle>);

#[async_trait]
impl ToolFunction for GetExcalidrawTool {
    type Input = GetExcalidrawInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.0, input.id, input.title).await?;
        let entry_id = Uuid::parse_str(&entry.id).map_err(|_| invalid_entry_id(&entry.id))?;
        let (meta, source) = self
            .0
            .get_excalidraw(entry_id, attachment_id(&input.attachment_id)?)
            .await
            .map_err(tool_err)?;
        let full = source.clone();
        let source = if input.include_files.unwrap_or(false) {
            source
        } else {
            without_files(&full)
        };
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
            "markdown": drawing_markdown(&meta, &full),
            "source": source,
            "offset": offset,
            "total_chars": total,
            "next_offset": (end < total).then_some(end)
        })))
    }
}

/// The scene with `files` replaced by an index of the image elements, so the
/// model can see which image sits where without paying for base64.
fn without_files(source: &str) -> String {
    let Ok(mut scene) = serde_json::from_str::<Value>(source) else {
        return source.to_string();
    };
    let Some(object) = scene.as_object_mut() else {
        return source.to_string();
    };
    let files = object
        .remove("files")
        .and_then(|files| files.as_object().cloned())
        .unwrap_or_default();
    let mut index = serde_json::Map::new();
    if let Some(elements) = object.get_mut("elements").and_then(Value::as_array_mut) {
        for element in elements.iter_mut().filter(|e| e.get("fileId").is_some()) {
            if let Some(id) = element.get("fileId").and_then(Value::as_str) {
                index.insert(
                    id.to_string(),
                    json!({
                        "mime": files.get(id).and_then(|file| file.get("mimeType")).and_then(Value::as_str),
                        "bytes": files.get(id).and_then(|file| file.get("dataURL")).and_then(Value::as_str).map(|url| url.len()),
                    }),
                );
            }
            if let Some(map) = element.as_object_mut() {
                map.remove("fileId");
            }
        }
    }
    object.insert("files".into(), json!({}));
    object.insert("image_files".into(), Value::Object(index));
    serde_json::to_string(&scene).unwrap_or_else(|_| source.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_replaced_by_an_index() {
        let source = r#"{"type":"excalidraw","elements":[{"type":"image","fileId":"a"},{"type":"text","text":"图"}],"files":{"a":{"mimeType":"image/png","dataURL":"data:image/png;base64,AAAA"}}}"#;
        let stripped: Value = serde_json::from_str(&without_files(source)).unwrap();
        assert_eq!(stripped["files"], json!({}));
        assert_eq!(
            stripped["image_files"],
            json!({"a": {"mime": "image/png", "bytes": 26}})
        );
        assert!(stripped["elements"][0].get("fileId").is_none());
        assert_eq!(stripped["elements"][1]["text"], "图");
        assert_eq!(without_files("{broken"), "{broken");
    }
}
