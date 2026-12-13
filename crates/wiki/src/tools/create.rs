//! `wiki_create`:新建词条(`[[名称]]` 链接自动解析)。

use std::sync::Arc;

use crate::cells::CellInput;
use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::{Value, json};

use super::{encode_body, tool_err, unix_now, validation};
use crate::service::WikiHandle;
use crate::storage::types::KnowledgeEntryData;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct NewCell {
    /// Markdown (md) or plan.
    pub kind: String,
    /// A string for md; an object with steps and notes for plan.
    pub body: Value,
}

#[tool(
    name = "wiki_create",
    description = "Create a wiki entry with ordered cells or a single Markdown body. Use [[entry title]] for wiki links — \
                   links resolve by exact title or alias automatically; dangling \
                   targets are ignored. Title must be unique (trimmed). Content holds \
                   objective facts and pointers — not a session log — in the third \
                   person, structured with headings and short bullets."
)]
pub struct WikiCreateInput {
    #[desc = "Unique entry title (trimmed; whitespace-only rejected)"]
    pub title: String,
    #[desc = "Markdown content — use [[entry title]] for wiki links"]
    pub content: Option<String>,
    #[desc = "Ordered cells in place of content. Plan bodies have notes (string) and steps (array of objects with title and optional targets)."]
    pub cells: Option<Vec<NewCell>>,
    #[desc = "Alternative names the entry is reachable by (also link-resolvable)"]
    pub alias: Option<Vec<String>>,
    #[desc = "Tags for filtered search"]
    pub tags: Option<Vec<String>>,
}

pub struct WikiCreateTool {
    pub handle: Arc<WikiHandle>,
}

#[async_trait]
impl ToolFunction for WikiCreateTool {
    type Input = WikiCreateInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        if input.content.is_some() && input.cells.is_some() {
            return Err(validation("content 和 cells 只能指定其一"));
        }
        let cells = match input.cells {
            Some(cells) if cells.is_empty() || cells.len() > 2_000 => {
                return Err(validation("cells 须包含 1 到 2,000 个 cell"));
            }
            Some(cells) => cells
                .into_iter()
                .map(|cell| {
                    let content = encode_body(&cell.kind, &cell.body)?;
                    Ok(CellInput {
                        id: Some(uuid::Uuid::new_v4().to_string()),
                        kind: cell.kind,
                        content,
                        stored: false,
                        layout: Default::default(),
                    })
                })
                .collect::<Result<Vec<_>, ToolError>>()?,
            None => input
                .content
                .filter(|text| !text.is_empty())
                .into_iter()
                .map(|content| CellInput {
                    id: Some(uuid::Uuid::new_v4().to_string()),
                    kind: "md".into(),
                    content,
                    stored: false,
                    layout: Default::default(),
                })
                .collect(),
        };
        let ids: Vec<_> = cells.iter().filter_map(|cell| cell.id.clone()).collect();
        let now = unix_now();
        let entry = KnowledgeEntryData {
            id: uuid::Uuid::new_v4().to_string(),
            title: input.title,
            alias: input.alias.unwrap_or_default(),
            tags: input.tags.unwrap_or_default(),
            content: String::new(),
            ctime: now,
            mtime: now,
        };
        self.handle
            .create_entry_with_cells(entry.clone(), cells)
            .await
            .map_err(tool_err)?;
        Ok(ToolResult::success_json(json!({
            "id": entry.id,
            "title": entry.title,
            "cell_ids": ids,
            "revision": 1,
        })))
    }
}
