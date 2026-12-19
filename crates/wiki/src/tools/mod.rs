//! Wiki 工具层:把 [`WikiHandle`] 的能力暴露为 agent 工具。
//!
//! 与 kms-tools 同款形态:Input 结构体标 `#[tool]`(宏生成 schema),
//! 工具结构体持 `Arc<WikiHandle>`,`impl ToolFunction` 的 `run` 走
//! worker 通道。**一个工具一个文件**(`search.rs`、`edit.rs`、…),
//! 本模块只收共享 helper 与读/写两组注册函数。
//!
//! 引用解析:agent 以标题思考,所有按词条寻址的工具都收 `id` /
//! `title` 二选一([`resolve_entry`]),标题精确匹配未删除词条。

mod artifacts;
mod attachments;
mod canvas_layout;
mod cell_write;
mod citations;
mod create;
mod delete;
mod demos;
mod edge_write;
mod edit;
mod excalidraw;
mod get;
mod links;
mod list;
mod mentions;
mod patch;
mod purge;
mod restore;
mod restore_version;
mod search;
mod update;
pub use artifacts::artifact_registration;
mod versions;

pub use attachments::{
    WikiAttachImageInput, WikiAttachImageTool, WikiAttachmentsInput, WikiAttachmentsTool,
    WikiDetachInput, WikiDetachTool, WikiGetAttachmentInput, WikiGetAttachmentTool,
};
pub use canvas_layout::{WikiLayoutCanvasInput, WikiLayoutCanvasTool};
pub use cell_write::{WikiWriteCellInput, WikiWriteCellTool};
pub use citations::{WikiCitationsInput, WikiCitationsTool};
pub use create::{WikiCreateInput, WikiCreateTool};
pub use delete::{WikiDeleteInput, WikiDeleteTool};
pub use edge_write::{WikiWriteEdgeInput, WikiWriteEdgeTool};
pub use edit::{WikiEditInput, WikiEditTool};
pub use get::{WikiGetInput, WikiGetTool};
pub use links::{WikiLinksInput, WikiLinksTool};
pub use list::{WikiListInput, WikiListTool};
pub use mentions::{WikiMentionsInput, WikiMentionsTool};
pub use patch::{WikiPatchInput, WikiPatchTool};
pub use purge::{WikiPurgeInput, WikiPurgeTool};
pub use restore::{WikiRestoreInput, WikiRestoreTool};
pub use restore_version::{WikiRestoreVersionInput, WikiRestoreVersionTool};
pub use search::{WikiSearchInput, WikiSearchTool};
pub use update::{WikiUpdateInput, WikiUpdateTool};
pub use versions::{WikiVersionsInput, WikiVersionsTool};

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolRegistration};
use serde_json::json;

use crate::cells::{CellBody, CellInput, CellLayout, encode_json};
use crate::error::Error;
use crate::service::WikiHandle;
use crate::storage::error::Error as StorageError;
use crate::storage::types::KnowledgeEntryData;

fn svc_err(e: impl std::fmt::Display) -> ToolError {
    ToolError::ExecutionFailed {
        source: e.to_string().into(),
    }
}

/// 存储错误 → 工具错误:agent 可自行纠正的(不存在/撞名/空标题)归
/// `ValidationFailed`(会作为错误回执返回给模型),其余归
/// `ExecutionFailed`。
fn tool_err(e: Error) -> ToolError {
    match e {
        Error::Storage(StorageError::NotFound(id)) => ToolError::ValidationFailed {
            message: format!("词条不存在(或已在回收站):{id}"),
        },
        Error::Storage(StorageError::DuplicateTitle { title, existing_id }) => {
            ToolError::ValidationFailed {
                message: format!("标题「{title}」已被词条 {existing_id} 占用"),
            }
        }
        Error::Storage(StorageError::EmptyTitle) => ToolError::ValidationFailed {
            message: "标题 trim 后为空".to_string(),
        },
        Error::Storage(StorageError::Stale) => {
            validation("词条已有更新，请使用 wiki_get 重新读取后再修改")
        }
        Error::Storage(err @ StorageError::CellAnchorInUse { .. }) => validation(err.to_string()),
        other => svc_err(other),
    }
}

/// 优先解析精确标题，只在未命中时使用 UUID。
async fn resolve_entry(
    handle: &WikiHandle,
    id: Option<String>,
    title: Option<String>,
) -> Result<KnowledgeEntryData, ToolError> {
    if let Some(title) = title.as_deref() {
        if let Some(entry) = handle.find_by_title(title.trim()).await.map_err(tool_err)? {
            return Ok(entry);
        }
    }
    if let Some(id) = id {
        return handle
            .get_entry(parse_entry_id(&id)?)
            .await
            .map_err(tool_err);
    }
    Err(missing_entry(title.as_deref()))
}

fn missing_entry(title: Option<&str>) -> ToolError {
    ToolError::ValidationFailed {
        message: match title {
            Some(title) => format!("没有标题为「{title}」的词条"),
            None => "需要提供 title 或 id".to_string(),
        },
    }
}

async fn resolve_recycle_id(
    handle: &WikiHandle,
    title: Option<&str>,
    id: Option<&str>,
    include_active: bool,
) -> Result<uuid::Uuid, ToolError> {
    if let Some(title) = title.map(str::trim) {
        if include_active {
            if let Some(entry) = handle.find_by_title(title).await.map_err(tool_err)? {
                return parse_entry_id(&entry.id);
            }
        }
        let deleted = handle.list_deleted().await.map_err(tool_err)?;
        if let Some(item) = deleted.iter().find(|item| item.entry.title == title) {
            return parse_entry_id(&item.entry.id);
        }
    }
    id.map(parse_entry_id)
        .unwrap_or_else(|| Err(missing_entry(title)))
}

/// 把字符串 id 解析成 UUID;非法输入是 agent 可纠正错误。
fn parse_entry_id(id: &str) -> Result<uuid::Uuid, ToolError> {
    uuid::Uuid::parse_str(id).map_err(|_| ToolError::ValidationFailed {
        message: format!("非法词条 id:{id}"),
    })
}

/// 已解析词条的 id 字段转 UUID(理论必合法;失败按可纠正错误报)。
pub(super) fn invalid_entry_id(id: &str) -> ToolError {
    ToolError::ValidationFailed {
        message: format!("非法词条 id:{id}"),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 把一批词条 id 解析成 {id, title} 列表(查不到的保留原 id)。
async fn id_title_pairs(handle: &WikiHandle, ids: Vec<String>) -> Vec<serde_json::Value> {
    handle
        .id_title_pairs(ids)
        .await
        .into_iter()
        .map(|(id, title)| json!({ "id": id, "title": title }))
        .collect()
}

fn validation(message: impl Into<String>) -> ToolError {
    ToolError::ValidationFailed {
        message: message.into(),
    }
}

fn encode_body(kind: &str, body: &serde_json::Value) -> Result<String, ToolError> {
    encode_json(kind, body)
        .ok_or_else(|| validation(format!("未知 cell 类型: {kind}")))?
        .map_err(|err| validation(format!("无效的 {kind} 正文: {err}")))
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema, Default)]
pub struct CellLayoutInput {
    /// X coordinate on the 2D canvas (pixels).
    pub x: Option<f64>,
    /// Y coordinate on the 2D canvas (pixels).
    pub y: Option<f64>,
    /// Card width in pixels (default 768 for content cards, 340 for note, 860 for group).
    pub width: Option<f64>,
    /// Fixed card height in pixels; omit for auto-height on md/note/plan/quiz cards.
    pub height: Option<f64>,
    /// When true, clears any fixed height so the card returns to auto-fit height.
    pub clear_height: Option<bool>,
    /// Color preset ("1".."6"), CSS hex color, or "" to clear.
    pub color: Option<String>,
    /// Stacking order on the canvas.
    pub z_index: Option<i64>,
    /// Whether the card is collapsed into a compact header bar.
    pub collapsed: Option<bool>,
}

pub(super) fn apply_layout_input(target: &mut CellLayout, ov: CellLayoutInput) {
    if let Some(x) = ov.x {
        target.x = Some(x);
    }
    if let Some(y) = ov.y {
        target.y = Some(y);
    }
    if let Some(w) = ov.width {
        target.width = Some(w);
    }
    if ov.clear_height == Some(true) {
        target.height = None;
    } else if let Some(h) = ov.height {
        target.height = Some(h);
    }
    if let Some(color) = ov.color {
        target.color = color.trim().to_string();
    }
    if let Some(z) = ov.z_index {
        target.z_index = z;
    }
    if let Some(collapsed) = ov.collapsed {
        target.collapsed = collapsed;
    }
}

pub(super) fn validate_edge_side(side: &str) -> Result<String, ToolError> {
    let s = side.trim().to_ascii_lowercase();
    match s.as_str() {
        "" | "auto" => Ok("auto".into()),
        "top" | "right" | "bottom" | "left" => Ok(s),
        _ => Err(validation(format!(
            "无效的锚点方向 {side:?}，仅支持 auto/top/right/bottom/left"
        ))),
    }
}

pub(super) fn validate_edge_end(end: &str, default: &str) -> Result<String, ToolError> {
    let s = end.trim().to_ascii_lowercase();
    match s.as_str() {
        "" => Ok(default.into()),
        "none" | "arrow" => Ok(s),
        _ => Err(validation(format!(
            "无效的箭头样式 {end:?}，仅支持 none/arrow"
        ))),
    }
}

pub(super) fn validate_edge_style(style: &str) -> Result<String, ToolError> {
    let s = style.trim().to_ascii_lowercase();
    match s.as_str() {
        "" | "bezier" => Ok("bezier".into()),
        "straight" | "step" => Ok(s),
        _ => Err(validation(format!(
            "无效的连线曲线样式 {style:?}，仅支持 bezier/straight/step"
        ))),
    }
}

fn cell_preview(body: &CellBody) -> String {
    let first_line = |text: &str, fallback: &str| -> String {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let stripped = line.trim_start_matches('#').trim();
        let trimmed: String = stripped.chars().take(120).collect();
        if trimmed.is_empty() {
            fallback.to_string()
        } else {
            trimmed
        }
    };
    match body {
        CellBody::Md(text) => first_line(text, "(empty md)"),
        CellBody::Note(text) => first_line(text, "(empty note)"),
        CellBody::Group(g) => {
            if g.label.trim().is_empty() {
                "(unnamed group)".into()
            } else {
                g.label.trim().to_string()
            }
        }
        CellBody::Plan(p) => {
            if let Some(first) = p.steps.first() {
                format!("Plan ({} steps): {}", p.steps.len(), first.title)
            } else {
                format!("Plan ({} steps)", p.steps.len())
            }
        }
        CellBody::Image(img) => format!("Image: {}", img.filename),
        CellBody::Excalidraw(drawing) => format!("Drawing: {}", drawing.filename),
        CellBody::Demo(demo) => format!("Demo: {}", demo.filename),
        CellBody::Quiz(Some(q)) => {
            let text = match q {
                crate::quiz::Quiz::A1 { question, .. }
                | crate::quiz::Quiz::A2 { question, .. }
                | crate::quiz::Quiz::X { question, .. } => question.as_str(),
                crate::quiz::Quiz::A3 { main_question, .. } => main_question.as_str(),
                crate::quiz::Quiz::B { questions, .. } => questions
                    .first()
                    .map(|item| item.question_text.as_str())
                    .unwrap_or(""),
            };
            let fallback = if q.id().is_empty() { "(quiz)" } else { q.id() };
            first_line(text, fallback)
        }
        CellBody::Quiz(None) => "(empty quiz)".into(),
        CellBody::Agent(a) => {
            if !a.agent_path.trim().is_empty() {
                format!("Agent: {}", a.agent_path)
            } else if !a.agent_id.trim().is_empty() {
                format!("Agent: {}", a.agent_id)
            } else {
                "(unbound agent)".into()
            }
        }
        CellBody::Acp(p) => {
            if p.is_empty() {
                "(unbound acp session)".into()
            } else if p.harness_name.trim().is_empty() {
                format!("ACP: {}", p.label())
            } else {
                format!("ACP: {} · {}", p.harness_name, p.label())
            }
        }
    }
}

fn cell_summary_json(cell: &crate::cells::Cell) -> Result<serde_json::Value, ToolError> {
    let body = CellBody::parse(&cell.kind, &cell.content).map_err(svc_err)?;
    Ok(json!({
        "id": (!cell.id.is_empty()).then_some(&cell.id),
        "position": cell.position,
        "title": cell.title,
        "kind": body.kind(),
        "preview": cell_preview(&body),
        "stored": cell.stored,
        "layout": cell.layout,
    }))
}

fn cell_json(cell: &crate::cells::Cell) -> Result<serde_json::Value, ToolError> {
    let body = CellBody::parse(&cell.kind, &cell.content).map_err(svc_err)?;
    Ok(json!({
        "id": (!cell.id.is_empty()).then_some(&cell.id),
        "position": cell.position,
        "title": cell.title,
        "kind": body.kind(),
        "body": body.as_json(),
        "stored": cell.stored,
        "layout": cell.layout,
    }))
}

struct EditableCells {
    entry_id: uuid::Uuid,
    revision: i64,
    cells: Vec<CellInput>,
}

impl EditableCells {
    async fn load(
        handle: &WikiHandle,
        entry: KnowledgeEntryData,
        expected_revision: Option<i64>,
    ) -> Result<Self, ToolError> {
        let entry_id = parse_entry_id(&entry.id)?;
        let document = handle.get_cell_document(entry_id).await.map_err(tool_err)?;
        if expected_revision.is_some_and(|expected| expected != document.revision) {
            return Err(tool_err(StorageError::Stale.into()));
        }
        let mut cells: Vec<_> = document
            .cells
            .into_iter()
            .map(|cell| CellInput {
                id: Some(cell.id),
                kind: cell.kind,
                content: cell.content,
                stored: cell.stored,
                layout: cell.layout,
            })
            .collect();
        if cells.is_empty() && !document.entry.content.trim().is_empty() {
            cells.push(CellInput {
                id: Some(uuid::Uuid::new_v4().to_string()),
                kind: "md".into(),
                content: document.entry.content,
                stored: false,
                layout: Default::default(),
            });
        }
        Ok(Self {
            entry_id,
            revision: document.revision,
            cells,
        })
    }

    fn find(&self, id: &str) -> Result<usize, ToolError> {
        self.cells
            .iter()
            .position(|cell| cell.id.as_deref() == Some(id))
            .ok_or_else(|| validation("找不到该词条中的 cell，请使用 wiki_get 核对 cell ID"))
    }

    fn markdown_index(&self, id: Option<&str>) -> Result<usize, ToolError> {
        let index = match id {
            Some(id) => self.find(id)?,
            None if self.cells.len() == 1 => 0,
            None => {
                return Err(validation(
                    "请通过 wiki_get 读取词条并指定 Markdown cell 的 cell_id；空词条请用 wiki_write_cell 添加 cell",
                ));
            }
        };
        if !matches!(self.cells[index].kind.as_str(), "md" | "note") {
            return Err(validation(
                "文本编辑只适用于 Markdown (md) 或批注 (note) cell，请使用 wiki_write_cell 编辑其他类型卡片",
            ));
        }
        Ok(index)
    }

    async fn save(self, handle: &WikiHandle) -> Result<i64, ToolError> {
        if self.cells.is_empty() || self.cells.len() > 2_000 {
            return Err(validation("词条须包含 1 到 2,000 个 cell"));
        }
        handle
            .set_cells_at_revision(self.entry_id, self.cells, self.revision)
            .await
            .map_err(tool_err)?;
        Ok(self.revision + 1)
    }
}

// ═══════════════════════════ 注册(读/写两组) ═══════════════════════════

/// 读工具组:任务 agent 可用,只读不动库。
pub fn wiki_read_registrations(handle: Arc<WikiHandle>) -> Vec<ToolRegistration> {
    vec![
        WikiSearchTool {
            handle: handle.clone(),
        }
        .into(),
        WikiGetTool {
            handle: handle.clone(),
        }
        .into(),
        WikiListTool {
            handle: handle.clone(),
        }
        .into(),
        WikiLinksTool {
            handle: handle.clone(),
        }
        .into(),
        WikiCitationsTool {
            handle: handle.clone(),
        }
        .into(),
        WikiMentionsTool {
            handle: handle.clone(),
        }
        .into(),
        WikiAttachmentsTool {
            handle: handle.clone(),
        }
        .into(),
        WikiGetAttachmentTool {
            handle: handle.clone(),
        }
        .into(),
        demos::GetDemoTool(handle.clone()).into(),
        excalidraw::GetExcalidrawTool(handle.clone()).into(),
        WikiVersionsTool { handle }.into(),
    ]
}

/// Reversible / versioned Wiki curation tools safe for MCP `curate` tier.
///
/// Every tool here either creates a new immutable version snapshot, edits via
/// optimistic revision concurrency, appends immutable attachments, or soft-deletes
/// into the trash (`wiki_delete` → reversible via `wiki_restore`).
pub fn wiki_curate_registrations(handle: Arc<WikiHandle>) -> Vec<ToolRegistration> {
    vec![
        WikiCreateTool {
            handle: handle.clone(),
        }
        .into(),
        WikiUpdateTool {
            handle: handle.clone(),
        }
        .into(),
        WikiDeleteTool {
            handle: handle.clone(),
        }
        .into(),
        WikiRestoreTool {
            handle: handle.clone(),
        }
        .into(),
        cell_write::WikiWriteCellTool {
            handle: handle.clone(),
        }
        .into(),
        edge_write::WikiWriteEdgeTool {
            handle: handle.clone(),
        }
        .into(),
        canvas_layout::WikiLayoutCanvasTool {
            handle: handle.clone(),
        }
        .into(),
        WikiEditTool {
            handle: handle.clone(),
        }
        .into(),
        WikiPatchTool {
            handle: handle.clone(),
        }
        .into(),
        WikiAttachImageTool {
            handle: handle.clone(),
        }
        .into(),
        demos::AttachDemoTool(handle.clone()).into(),
        demos::PatchDemoTool(handle.clone()).into(),
        excalidraw::AttachExcalidrawTool(handle.clone()).into(),
        excalidraw::PatchExcalidrawTool(handle.clone()).into(),
        WikiRestoreVersionTool { handle }.into(),
    ]
}

/// Irreversible Wiki cleanup tools (`wiki_detach`, `wiki_purge`), gated behind
/// MCP `full` access mode.
pub fn wiki_destructive_registrations(handle: Arc<WikiHandle>) -> Vec<ToolRegistration> {
    vec![
        WikiDetachTool {
            handle: handle.clone(),
        }
        .into(),
        WikiPurgeTool { handle }.into(),
    ]
}

/// Wiki entry and attachment write tools (both reversible curation and
/// irreversible cleanup).
pub fn wiki_write_registrations(handle: Arc<WikiHandle>) -> Vec<ToolRegistration> {
    let mut tools = wiki_curate_registrations(handle.clone());
    tools.extend(wiki_destructive_registrations(handle));
    tools
}
