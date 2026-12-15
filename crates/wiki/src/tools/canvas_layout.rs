//! `wiki_layout_canvas`: 轻量级 2D 画布批量布局、一键整理与批量连线工具。
//!
//! 走 `WikiHandle::patch_canvas` 轻写路径：仅更新几何坐标、尺寸、颜色、折叠态、层级与边，
//! 推进 `mtime` 触发前端实时刷新，但不重写 Markdown 投影、不重建 BM25、不产生冗余版本快照。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::json;

use super::{
    parse_entry_id, resolve_entry, tool_err, validate_edge_end, validate_edge_side,
    validate_edge_style, validation,
};
use crate::cells::{
    CanvasEdge, CanvasEdgeInput, CanvasPatch, Cell, CellKind, CellLayoutPatch, GroupCell,
    arrange_canvas_layouts, compute_group_bounds,
};
use crate::service::WikiHandle;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct CanvasCellLayoutUpdate {
    /// Target cell ID in this entry.
    pub cell_id: String,
    /// X coordinate on the 2D canvas (pixels).
    #[serde(default)]
    pub x: Option<f64>,
    /// Y coordinate on the 2D canvas (pixels).
    #[serde(default)]
    pub y: Option<f64>,
    /// Card width in pixels.
    #[serde(default)]
    pub width: Option<f64>,
    /// Fixed card height in pixels.
    #[serde(default)]
    pub height: Option<f64>,
    /// Clear any fixed height so the card auto-fits its content height.
    #[serde(default)]
    pub clear_height: Option<bool>,
    /// Color preset ("1".."6"), CSS hex color, or "" to clear.
    #[serde(default)]
    pub color: Option<String>,
    /// Stacking z-index on the canvas.
    #[serde(default)]
    pub z_index: Option<i64>,
    /// Collapse or expand the card.
    #[serde(default)]
    pub collapsed: Option<bool>,
    /// For kind="group" only: automatically resize/move this group to enclose the given visible cell IDs.
    #[serde(default)]
    pub wrap_cell_ids: Option<Vec<String>>,
}

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct BatchEdgeUpsert {
    /// Existing edge ID for partial update, or omitted to create a new edge.
    #[serde(default)]
    pub edge_id: Option<String>,
    /// Source cell ID (required for new edges; optional when updating an existing edge_id).
    #[serde(default)]
    pub from_cell_id: Option<String>,
    /// Target cell ID (required for new edges; optional when updating an existing edge_id).
    #[serde(default)]
    pub to_cell_id: Option<String>,
    /// Anchor side on source cell: auto, top, right, bottom, or left.
    #[serde(default)]
    pub from_side: Option<String>,
    /// Anchor side on target cell: auto, top, right, bottom, or left.
    #[serde(default)]
    pub to_side: Option<String>,
    /// Marker on source end: none or arrow.
    #[serde(default)]
    pub from_end: Option<String>,
    /// Marker on target end: none or arrow.
    #[serde(default)]
    pub to_end: Option<String>,
    /// Short relationship annotation displayed on the edge midpoint.
    #[serde(default)]
    pub label: Option<String>,
    /// Optional color preset ("1".."6") or CSS hex color.
    #[serde(default)]
    pub color: Option<String>,
    /// Curve style: bezier, straight, or step.
    #[serde(default)]
    pub style: Option<String>,
}

#[tool(
    name = "wiki_layout_canvas",
    description = "Lightweight atomic organizer for a Wiki entry's 2D canvas. Supports one-call auto-arrangement (`arrange`: vertical, grid, or dag following edges), batch cell layout/color/collapse/group-wrap updates (`cell_layouts`), and batch edge upserts/deletions (`edges_upsert`, `edge_ids_delete`). Does not modify cell text, rebuild BM25, or pollute version history."
)]
pub struct WikiLayoutCanvasInput {
    #[desc = "Entry UUID as a fallback when the title is not available"]
    pub id: Option<String>,
    #[desc = "Exact entry title (preferred)"]
    pub title: Option<String>,
    #[desc = "Optional whole-canvas auto-arrangement mode: vertical, grid, or dag (topological layers along edges). Existing groups refit around their members automatically."]
    pub arrange: Option<String>,
    #[desc = "Optional column count (1..8) when arrange=\"grid\""]
    pub columns: Option<usize>,
    #[desc = "Optional batch of per-cell layout, color, collapse, z_index, or group wrap_cell_ids updates applied after any `arrange`"]
    pub cell_layouts: Option<Vec<CanvasCellLayoutUpdate>>,
    #[desc = "Optional batch of canvas edges to create or partially update"]
    pub edges_upsert: Option<Vec<BatchEdgeUpsert>>,
    #[desc = "Optional list of edge IDs to delete"]
    pub edge_ids_delete: Option<Vec<String>>,
}

pub struct WikiLayoutCanvasTool {
    pub handle: Arc<WikiHandle>,
}

fn merge_layout_patch(base: &mut CellLayoutPatch, incoming: CellLayoutPatch) {
    if incoming.x.is_some() {
        base.x = incoming.x;
    }
    if incoming.y.is_some() {
        base.y = incoming.y;
    }
    if incoming.width.is_some() {
        base.width = incoming.width;
    }
    if incoming.clear_height {
        base.clear_height = true;
        base.height = None;
    } else if incoming.height.is_some() {
        base.clear_height = false;
        base.height = incoming.height;
    }
    if incoming.color.is_some() {
        base.color = incoming.color;
    }
    if incoming.z_index.is_some() {
        base.z_index = incoming.z_index;
    }
    if incoming.collapsed.is_some() {
        base.collapsed = incoming.collapsed;
    }
}

fn apply_patch_to_cell(cell: &mut Cell, patch: &CellLayoutPatch) {
    if let Some(x) = patch.x {
        cell.layout.x = Some(x);
    }
    if let Some(y) = patch.y {
        cell.layout.y = Some(y);
    }
    if let Some(w) = patch.width {
        cell.layout.width = Some(w);
    }
    if patch.clear_height {
        cell.layout.height = None;
    } else if let Some(h) = patch.height {
        cell.layout.height = Some(h);
    }
    if let Some(ref color) = patch.color {
        cell.layout.color = color.clone();
    }
    if let Some(z) = patch.z_index {
        cell.layout.z_index = z;
    }
    if let Some(collapsed) = patch.collapsed {
        cell.layout.collapsed = collapsed;
    }
}

#[async_trait]
impl ToolFunction for WikiLayoutCanvasTool {
    type Input = WikiLayoutCanvasInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let cell_updates = input.cell_layouts.unwrap_or_default();
        let edge_upserts_raw = input.edges_upsert.unwrap_or_default();
        let edge_deletes: Vec<String> = input
            .edge_ids_delete
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        if input.arrange.is_none()
            && cell_updates.is_empty()
            && edge_upserts_raw.is_empty()
            && edge_deletes.is_empty()
        {
            return Err(validation(
                "请至少指定 arrange、cell_layouts、edges_upsert 或 edge_ids_delete 之一",
            ));
        }

        let entry = resolve_entry(&self.handle, input.id, input.title).await?;
        let entry_id = parse_entry_id(&entry.id)?;
        let document = self
            .handle
            .get_cell_document(entry_id)
            .await
            .map_err(tool_err)?;

        let cell_by_id: HashMap<&str, &Cell> = document
            .cells
            .iter()
            .filter(|c| !c.id.is_empty())
            .map(|c| (c.id.as_str(), c))
            .collect();
        let visible_ids: HashSet<&str> = document
            .cells
            .iter()
            .filter(|c| !c.stored && !c.id.is_empty())
            .map(|c| c.id.as_str())
            .collect();

        // 1. 校验并组装边变更，同时推演变更后的边集合供 arrange="dag" 使用
        let delete_set: HashSet<&str> = edge_deletes.iter().map(String::as_str).collect();
        let mut edges_upsert: Vec<CanvasEdgeInput> = Vec::with_capacity(edge_upserts_raw.len());
        let mut effective_edges: Vec<CanvasEdge> = document
            .edges
            .iter()
            .filter(|e| !delete_set.contains(e.id.as_str()))
            .cloned()
            .collect();

        for item in edge_upserts_raw {
            let existing = item
                .edge_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|eid| document.edges.iter().find(|e| e.id == eid));

            let from_cell_id = item
                .from_cell_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| existing.map(|e| e.from_cell_id.clone()))
                .ok_or_else(|| validation("新建连线需要 from_cell_id"))?;
            let to_cell_id = item
                .to_cell_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| existing.map(|e| e.to_cell_id.clone()))
                .ok_or_else(|| validation("新建连线需要 to_cell_id"))?;

            if from_cell_id == to_cell_id {
                return Err(validation("不允许卡片连接自身"));
            }
            if !visible_ids.contains(from_cell_id.as_str()) {
                return Err(validation(format!(
                    "from_cell_id 不存在或处于收纳状态: {from_cell_id}"
                )));
            }
            if !visible_ids.contains(to_cell_id.as_str()) {
                return Err(validation(format!(
                    "to_cell_id 不存在或处于收纳状态: {to_cell_id}"
                )));
            }

            let edge_id = item
                .edge_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

            let from_side = match item.from_side.as_deref() {
                Some(s) => validate_edge_side(s)?,
                None => existing
                    .map(|e| e.from_side.clone())
                    .unwrap_or_else(|| "auto".into()),
            };
            let to_side = match item.to_side.as_deref() {
                Some(s) => validate_edge_side(s)?,
                None => existing
                    .map(|e| e.to_side.clone())
                    .unwrap_or_else(|| "auto".into()),
            };
            let from_end = match item.from_end.as_deref() {
                Some(s) => validate_edge_end(s, "none")?,
                None => existing
                    .map(|e| e.from_end.clone())
                    .unwrap_or_else(|| "none".into()),
            };
            let to_end = match item.to_end.as_deref() {
                Some(s) => validate_edge_end(s, "arrow")?,
                None => existing
                    .map(|e| e.to_end.clone())
                    .unwrap_or_else(|| "arrow".into()),
            };
            let style = match item.style.as_deref() {
                Some(s) => validate_edge_style(s)?,
                None => existing
                    .map(|e| e.style.clone())
                    .unwrap_or_else(|| "bezier".into()),
            };
            let label = match item.label {
                Some(s) => s.trim().to_string(),
                None => existing.map(|e| e.label.clone()).unwrap_or_default(),
            };
            let color = match item.color {
                Some(s) => s.trim().to_string(),
                None => existing.map(|e| e.color.clone()).unwrap_or_default(),
            };

            let materialized = CanvasEdge {
                id: edge_id.clone(),
                from_cell_id: from_cell_id.clone(),
                from_side: from_side.clone(),
                from_end: from_end.clone(),
                to_cell_id: to_cell_id.clone(),
                to_side: to_side.clone(),
                to_end: to_end.clone(),
                label: label.clone(),
                color: color.clone(),
                style: style.clone(),
            };
            if let Some(slot) = effective_edges.iter_mut().find(|e| e.id == edge_id) {
                *slot = materialized;
            } else {
                effective_edges.push(materialized);
            }

            edges_upsert.push(CanvasEdgeInput {
                id: Some(edge_id),
                from_cell_id,
                from_side,
                from_end,
                to_cell_id,
                to_side,
                to_end,
                label,
                color,
                style,
            });
        }

        // 2. 在内存镜像上依次应用 arrange 与显式 cell_layouts，以便 wrap_cell_ids 拿到最新位置
        let mut working_cells = document.cells.clone();
        let mut patch_map: HashMap<String, CellLayoutPatch> = HashMap::new();
        let mut patch_order: Vec<String> = Vec::new();
        let mut record_patch = |p: CellLayoutPatch, cells: &mut [Cell]| {
            if let Some(cell) = cells.iter_mut().find(|c| c.id == p.id) {
                apply_patch_to_cell(cell, &p);
            }
            if let Some(existing) = patch_map.get_mut(&p.id) {
                merge_layout_patch(existing, p);
            } else {
                patch_order.push(p.id.clone());
                patch_map.insert(p.id.clone(), p);
            }
        };

        if let Some(mode) = input.arrange.as_deref() {
            let arranged =
                arrange_canvas_layouts(&working_cells, &effective_edges, mode, input.columns)
                    .map_err(|e| validation(e.to_string()))?;
            for p in arranged {
                record_patch(p, &mut working_cells);
            }
        }

        // 先应用非 wrap_cell_ids 的显式几何与样式更新，再计算 group 包络
        let mut deferred_wraps: Vec<(String, Vec<String>, Option<CellLayoutPatch>)> = Vec::new();
        for upd in cell_updates {
            let cid = upd.cell_id.trim().to_string();
            let Some(&target_cell) = cell_by_id.get(cid.as_str()) else {
                return Err(validation(format!("找不到要更新布局的 cell: {cid}")));
            };
            let explicit_patch = CellLayoutPatch {
                id: cid.clone(),
                x: upd.x,
                y: upd.y,
                width: upd.width,
                height: upd.height,
                clear_height: upd.clear_height.unwrap_or(false),
                color: upd.color.map(|c| c.trim().to_string()),
                z_index: upd.z_index,
                collapsed: upd.collapsed,
            };
            if let Some(wraps) = upd.wrap_cell_ids {
                if target_cell.kind != GroupCell::NAME {
                    return Err(validation(format!(
                        "只有 group 类型卡片支持 wrap_cell_ids: {cid}"
                    )));
                }
                if wraps.is_empty() {
                    return Err(validation("wrap_cell_ids 不能为空"));
                }
                for member_id in &wraps {
                    if !visible_ids.contains(member_id.as_str()) {
                        return Err(validation(format!(
                            "wrap_cell_ids 中的卡片不存在或已收纳: {member_id}"
                        )));
                    }
                }
                deferred_wraps.push((cid, wraps, Some(explicit_patch)));
            } else {
                record_patch(explicit_patch, &mut working_cells);
            }
        }

        for (group_id, wraps, explicit) in deferred_wraps {
            let (gx, gy, gw, gh) = compute_group_bounds(
                working_cells.iter().map(|c| {
                    (
                        c.id.as_str(),
                        c.kind.as_str(),
                        c.content.as_str(),
                        c.stored,
                        &c.layout,
                    )
                }),
                &wraps,
            )
            .ok_or_else(|| validation(format!("无法为分组 {group_id} 计算包络边界")))?;
            let mut combined = CellLayoutPatch {
                id: group_id,
                x: Some(gx),
                y: Some(gy),
                width: Some(gw),
                height: Some(gh),
                clear_height: false,
                color: None,
                z_index: None,
                collapsed: None,
            };
            if let Some(ov) = explicit {
                merge_layout_patch(&mut combined, ov);
            }
            record_patch(combined, &mut working_cells);
        }

        let cell_layouts: Vec<CellLayoutPatch> = patch_order
            .into_iter()
            .filter_map(|id| patch_map.remove(&id))
            .collect();

        let patch = CanvasPatch {
            cell_layouts,
            edges_upsert,
            edge_ids_delete: edge_deletes,
        };
        let (mtime, edges) = self
            .handle
            .patch_canvas(entry_id, None, patch)
            .await
            .map_err(tool_err)?;

        let updated_cells: Vec<_> = working_cells
            .iter()
            .filter(|c| !c.stored && !c.id.is_empty())
            .map(|c| {
                json!({
                    "id": c.id,
                    "kind": c.kind,
                    "layout": c.layout,
                })
            })
            .collect();

        Ok(ToolResult::success_json(json!({
            "mtime": mtime,
            "cells": updated_cells,
            "edges": edges,
        })))
    }
}
