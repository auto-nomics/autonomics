//! `wiki_create`:新建词条(`[[名称]]` 链接自动解析)，支持 2D 画布多卡片、分组与连线一次性创建。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    CellLayoutInput, apply_layout_input, encode_body, tool_err, unix_now, validate_edge_end,
    validate_edge_side, validate_edge_style, validation,
};
use crate::cells::{
    CanvasEdge, CanvasEdgeInput, CanvasPatch, Cell, CellInput, CellKind, GroupCell,
    arrange_canvas_layouts, auto_place_layout, compute_group_bounds, default_dimensions,
};
use crate::service::WikiHandle;
use crate::storage::types::KnowledgeEntryData;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct NewCell {
    /// Cell kind: md, note (annotation card), group ({label}), plan ({steps, notes}), image, demo, quiz, agent, or acp.
    pub kind: String,
    /// Body matching kind (string for md/note; {label} for group; {steps, notes} for plan; {entry_id, attachment_id, filename} for image/demo; MedQuiz JSON for quiz; {agent_id, agent_path} for agent; {session_id, title?, harness_id?, harness_name?} for acp).
    pub body: Value,
    /// Optional local reference key (e.g. "overview", "note1") used by `edges` or a group's `wrap_ref_ids` in this call.
    #[serde(default)]
    pub ref_id: Option<String>,
    /// Whether this cell starts archived in the storage drawer instead of visible on the canvas (default false).
    #[serde(default)]
    pub stored: Option<bool>,
    /// Optional 2D canvas geometry and styling (x, y, width, height, color, z_index, collapsed).
    #[serde(default)]
    pub layout: Option<CellLayoutInput>,
    /// For kind="group" only: list of `ref_id`s (or zero-based cell index strings like "0") to wrap automatically.
    #[serde(default)]
    pub wrap_ref_ids: Option<Vec<String>>,
}

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct NewEdge {
    /// Source cell `ref_id` (or zero-based index string such as "0") from `cells`.
    pub from: String,
    /// Target cell `ref_id` (or zero-based index string such as "1") from `cells`.
    pub to: String,
    /// Anchor side on source cell: auto, top, right, bottom, or left (default: auto).
    #[serde(default)]
    pub from_side: Option<String>,
    /// Anchor side on target cell: auto, top, right, bottom, or left (default: auto).
    #[serde(default)]
    pub to_side: Option<String>,
    /// Marker on source end: none or arrow (default: none).
    #[serde(default)]
    pub from_end: Option<String>,
    /// Marker on target end: none or arrow (default: arrow).
    #[serde(default)]
    pub to_end: Option<String>,
    /// Short relationship annotation displayed at the midpoint of the edge.
    #[serde(default)]
    pub label: Option<String>,
    /// Optional color preset ("1".."6") or CSS hex color.
    #[serde(default)]
    pub color: Option<String>,
    /// Curve style: bezier, straight, or step (default: bezier).
    #[serde(default)]
    pub style: Option<String>,
}

#[tool(
    name = "wiki_create",
    description = "Create a wiki entry with a 2D canvas of typed cells (md, note, group, plan, image, demo, quiz, agent, acp), optional connecting edges, and optional auto-arrangement (vertical/grid/dag), or a single Markdown body. Use [[entry title]] for wiki links — links resolve by exact title or alias automatically; dangling targets are ignored. Title must be unique (trimmed). Content holds objective facts and pointers — not a session log — in the third person, structured with headings and short bullets."
)]
pub struct WikiCreateInput {
    #[desc = "Unique entry title (trimmed; whitespace-only rejected)"]
    pub title: String,
    #[desc = "Single Markdown cell body — use [[entry title]] for wiki links (mutually exclusive with cells)"]
    pub content: Option<String>,
    #[desc = "Canvas cells in place of content. Supports md, note, group, plan, image, demo, quiz, agent, acp, plus optional ref_id, layout, stored, and group wrap_ref_ids."]
    pub cells: Option<Vec<NewCell>>,
    #[desc = "Optional canvas edges connecting newly created cells by their ref_id or zero-based index string (e.g. \"0\" -> \"1\")."]
    pub edges: Option<Vec<NewEdge>>,
    #[desc = "Optional initial 2D arrangement for visible cells: vertical, grid, or dag. Defaults to dag when edges are provided without explicit coordinates."]
    pub arrange: Option<String>,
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
        let raw_edges = input.edges.unwrap_or_default();
        if !raw_edges.is_empty() && input.cells.is_none() {
            return Err(validation("指定 edges 时需要同时传入 cells"));
        }
        if let Some(mode) = input.arrange.as_deref() {
            let m = mode.trim().to_ascii_lowercase();
            if !matches!(m.as_str(), "vertical" | "grid" | "dag") {
                return Err(validation(format!(
                    "无效的 arrange 模式 {mode:?}，仅支持 vertical/grid/dag"
                )));
            }
        }

        let mut ref_to_id: HashMap<String, String> = HashMap::new();
        let mut group_wraps: Vec<(usize, Vec<String>)> = Vec::new();
        let mut cells: Vec<CellInput> = match input.cells {
            Some(raw_cells) if raw_cells.is_empty() || raw_cells.len() > 2_000 => {
                return Err(validation("cells 须包含 1 到 2,000 个 cell"));
            }
            Some(raw_cells) => {
                let mut out = Vec::with_capacity(raw_cells.len());
                for (idx, cell) in raw_cells.into_iter().enumerate() {
                    let content = encode_body(&cell.kind, &cell.body)?;
                    let id = uuid::Uuid::new_v4().to_string();
                    if let Some(ref_key) = cell
                        .ref_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if ref_to_id.insert(ref_key.to_string(), id.clone()).is_some() {
                            return Err(validation(format!("重复的 ref_id: {ref_key}")));
                        }
                    }
                    if let Some(wraps) = cell.wrap_ref_ids {
                        if cell.kind != GroupCell::NAME {
                            return Err(validation("只有 group 类型卡片支持 wrap_ref_ids"));
                        }
                        if !wraps.is_empty() {
                            group_wraps.push((idx, wraps));
                        }
                    }
                    let mut layout = Default::default();
                    if let Some(ov) = cell.layout {
                        apply_layout_input(&mut layout, ov);
                    }
                    out.push(CellInput {
                        id: Some(id),
                        kind: cell.kind,
                        content,
                        stored: cell.stored.unwrap_or(false),
                        layout,
                    });
                }
                out
            }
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

        let resolve_target = |key: &str| -> Result<String, ToolError> {
            let k = key.trim();
            if let Some(id) = ref_to_id.get(k) {
                return Ok(id.clone());
            }
            if let Ok(idx) = k.parse::<usize>()
                && let Some(id) = cells.get(idx).and_then(|c| c.id.clone())
            {
                return Ok(id);
            }
            Err(validation(format!(
                "无法解析引用 {key:?}，请使用 cells 中声明的 ref_id 或从 0 开始的索引字符串"
            )))
        };

        let visible_ids: HashSet<String> = cells
            .iter()
            .filter(|c| !c.stored)
            .filter_map(|c| c.id.clone())
            .collect();

        // 预先校验所有边，避免先建词条后因边非法报错导致半成品。
        let mut materialized_edges: Vec<CanvasEdgeInput> = Vec::with_capacity(raw_edges.len());
        let mut preview_edges: Vec<CanvasEdge> = Vec::with_capacity(raw_edges.len());
        for edge in raw_edges {
            let from_id = resolve_target(&edge.from)?;
            let to_id = resolve_target(&edge.to)?;
            if from_id == to_id {
                return Err(validation("不允许卡片连接自身"));
            }
            if !visible_ids.contains(&from_id) || !visible_ids.contains(&to_id) {
                return Err(validation("连线端点必须是画布上可见（未收纳）的 cell"));
            }
            let from_side = validate_edge_side(edge.from_side.as_deref().unwrap_or("auto"))?;
            let to_side = validate_edge_side(edge.to_side.as_deref().unwrap_or("auto"))?;
            let from_end = validate_edge_end(edge.from_end.as_deref().unwrap_or("none"), "none")?;
            let to_end = validate_edge_end(edge.to_end.as_deref().unwrap_or("arrow"), "arrow")?;
            let style = validate_edge_style(edge.style.as_deref().unwrap_or("bezier"))?;
            let edge_id = uuid::Uuid::new_v4().to_string();
            let label = edge.label.unwrap_or_default().trim().to_string();
            let color = edge.color.unwrap_or_default().trim().to_string();
            preview_edges.push(CanvasEdge {
                id: edge_id.clone(),
                from_cell_id: from_id.clone(),
                from_side: from_side.clone(),
                from_end: from_end.clone(),
                to_cell_id: to_id.clone(),
                to_side: to_side.clone(),
                to_end: to_end.clone(),
                label: label.clone(),
                color: color.clone(),
                style: style.clone(),
            });
            materialized_edges.push(CanvasEdgeInput {
                id: Some(edge_id),
                from_cell_id: from_id,
                from_side,
                from_end,
                to_cell_id: to_id,
                to_side,
                to_end,
                label,
                color,
                style,
            });
        }

        // 预先解析 group.wrap_ref_ids
        let mut resolved_wraps: Vec<(usize, Vec<String>)> = Vec::with_capacity(group_wraps.len());
        for (group_idx, wraps) in group_wraps {
            let mut member_ids = Vec::with_capacity(wraps.len());
            for key in wraps {
                let target_id = resolve_target(&key)?;
                if !visible_ids.contains(&target_id) {
                    return Err(validation(format!("分组包裹目标 {key:?} 不可见或不存在")));
                }
                member_ids.push(target_id);
            }
            resolved_wraps.push((group_idx, member_ids));
        }

        // 按需执行初始 2D 排布
        let any_explicit_xy = cells
            .iter()
            .filter(|c| !c.stored && c.kind != GroupCell::NAME)
            .any(|c| c.layout.x.is_some() && c.layout.y.is_some());
        let all_explicit_xy = cells
            .iter()
            .filter(|c| !c.stored && c.kind != GroupCell::NAME)
            .all(|c| c.layout.x.is_some() && c.layout.y.is_some());

        let auto_mode: Option<&str> = if let Some(mode) = input.arrange.as_deref() {
            Some(mode)
        } else if !preview_edges.is_empty() && !any_explicit_xy {
            Some("dag")
        } else if !resolved_wraps.is_empty() && !any_explicit_xy {
            Some("vertical")
        } else {
            None
        };

        if let Some(mode) = auto_mode {
            let snapshot: Vec<Cell> = cells
                .iter()
                .enumerate()
                .map(|(position, c)| Cell {
                    title: String::new(),
                    id: c.id.clone().unwrap_or_default(),
                    position: position as i64,
                    kind: c.kind.clone(),
                    content: c.content.clone(),
                    stored: c.stored,
                    layout: c.layout.clone(),
                })
                .collect();
            let patches = arrange_canvas_layouts(&snapshot, &preview_edges, mode, None)
                .map_err(|e| validation(e.to_string()))?;
            let patch_map: HashMap<String, _> =
                patches.into_iter().map(|p| (p.id.clone(), p)).collect();
            for cell in &mut cells {
                if let Some(id) = cell.id.as_deref()
                    && let Some(p) = patch_map.get(id)
                {
                    if input.arrange.is_some() || cell.layout.x.is_none() {
                        cell.layout.x = p.x;
                    }
                    if input.arrange.is_some() || cell.layout.y.is_none() {
                        cell.layout.y = p.y;
                    }
                    if cell.layout.width.is_none() {
                        cell.layout.width = p.width;
                    }
                }
            }
        } else if any_explicit_xy && !all_explicit_xy {
            // 混合情况：为缺少坐标的卡片防重叠补位
            for idx in 0..cells.len() {
                if cells[idx].stored || cells[idx].kind == GroupCell::NAME {
                    continue;
                }
                if cells[idx].layout.x.is_none() || cells[idx].layout.y.is_none() {
                    let placed = auto_place_layout(&cells[..idx], &cells[idx].kind, None, None);
                    if cells[idx].layout.x.is_none() {
                        cells[idx].layout.x = placed.x;
                    }
                    if cells[idx].layout.y.is_none() {
                        cells[idx].layout.y = placed.y;
                    }
                    if cells[idx].layout.width.is_none() {
                        cells[idx].layout.width = placed.width;
                    }
                }
            }
        }

        // 计算 group.wrap_ref_ids 包络坐标
        for (group_idx, member_ids) in resolved_wraps {
            let bounds = compute_group_bounds(
                cells.iter().filter_map(|c| {
                    let id = c.id.as_deref()?;
                    Some((id, c.kind.as_str(), c.content.as_str(), c.stored, &c.layout))
                }),
                &member_ids,
            );
            if let Some((gx, gy, gw, gh)) = bounds {
                let layout = &mut cells[group_idx].layout;
                layout.x = Some(gx);
                layout.y = Some(gy);
                layout.width = Some(gw);
                layout.height = Some(gh);
            } else {
                let (dw, dh) = default_dimensions(GroupCell::NAME);
                let layout = &mut cells[group_idx].layout;
                layout.width.get_or_insert(dw);
                layout.height.get_or_insert(dh);
            }
        }

        let ids: Vec<_> = cells.iter().filter_map(|cell| cell.id.clone()).collect();
        let now = unix_now();
        let entry_uuid = uuid::Uuid::new_v4();
        let entry = KnowledgeEntryData {
            id: entry_uuid.to_string(),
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

        let edge_ids: Vec<String> = if !materialized_edges.is_empty() {
            let (_, saved_edges) = self
                .handle
                .patch_canvas(
                    entry_uuid,
                    None,
                    CanvasPatch {
                        cell_layouts: Vec::new(),
                        edges_upsert: materialized_edges,
                        edge_ids_delete: Vec::new(),
                    },
                )
                .await
                .map_err(tool_err)?;
            saved_edges.into_iter().map(|e| e.id).collect()
        } else {
            Vec::new()
        };

        let mut payload = json!({
            "id": entry.id,
            "title": entry.title,
            "cell_ids": ids,
            "revision": 1,
        });
        if !ref_to_id.is_empty() {
            payload["cell_refs"] = json!(ref_to_id);
        }
        if !edge_ids.is_empty() {
            payload["edge_ids"] = json!(edge_ids);
        }
        Ok(ToolResult::success_json(payload))
    }
}
