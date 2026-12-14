//! Structure-aware Wiki canvas cell writes for Agent callers.

use std::sync::Arc;

use agentik_core::tools::{ToolError, ToolFunction};
use agentik_proc::tool;
use agentik_types::tools::ToolResult;
use async_trait::async_trait;
use serde_json::{Value, json};

use super::{
    CellLayoutInput, EditableCells, apply_layout_input, encode_body, resolve_entry, tool_err,
    validate_edge_side, validate_edge_style, validation,
};
use crate::cells::{
    CanvasEdgeInput, CanvasPatch, CellInput, CellKind, CellLayout, GroupCell, auto_place_layout,
    compute_group_bounds,
};
use crate::service::WikiHandle;

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Insert,
    Update,
    Move,
    Delete,
}

#[derive(serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
struct ConnectToAnchor {
    /// Short relationship annotation rendered on the midpoint of the new edge.
    #[serde(default)]
    label: Option<String>,
    /// Arrow direction relative to `near_cell_id`: "from_near" (default, anchor -> new cell), "to_near" (new cell -> anchor), "both" (bidirectional), or "none" (undirected).
    #[serde(default)]
    direction: Option<String>,
    /// Optional color preset ("1".."6") or CSS hex color.
    #[serde(default)]
    color: Option<String>,
    /// Curve style: bezier, straight, or step (default: bezier).
    #[serde(default)]
    style: Option<String>,
    /// Optional anchor side on the source end: auto, top, right, bottom, or left.
    #[serde(default)]
    from_side: Option<String>,
    /// Optional anchor side on the target end: auto, top, right, bottom, or left.
    #[serde(default)]
    to_side: Option<String>,
}

#[tool(
    name = "wiki_write_cell",
    description = "Insert, update, move, archive/restore, or delete a single Wiki 2D canvas cell. Read wiki_get first and pass its revision. Supports md, note (annotation card), group ({label}), plan ({steps, notes}), image, demo, quiz, agent, and acp cells. When inserting without explicit layout x/y, the server auto-places the cell without overlapping existing cells (optionally relative to near_cell_id, and optionally creating a labeled edge via `connect`). Group cells can automatically enclose existing cells via `wrap_cell_ids`. Supports toggling `stored` (storage drawer) and converting between `md` and `note` on update. For pure batch geometry/color/edge updates or auto-arranging the whole canvas without creating version snapshots, prefer `wiki_layout_canvas`. A cell or plan step linked to tasks or artifacts cannot be deleted or renamed."
)]
pub struct WikiWriteCellInput {
    #[desc = "Entry UUID as a fallback when the title is not available"]
    id: Option<String>,
    #[desc = "Exact entry title"]
    title: Option<String>,
    #[desc = "The revision returned by wiki_get or the last successful cell write"]
    expected_revision: i64,
    #[desc = "insert, update, move, or delete"]
    operation: Operation,
    #[desc = "Target cell ID for update, move, or delete"]
    cell_id: Option<String>,
    #[desc = "Cell kind for insert (md, note, group, plan, image, demo, quiz, agent, or acp), or md <-> note conversion on update"]
    kind: Option<String>,
    #[desc = "Cell body matching kind (string for md/note; {label} for group; {steps, notes} for plan; {entry_id, attachment_id, filename} for image/demo; MedQuiz JSON for quiz; {agent_id, agent_path} for agent; {session_id, title?, harness_id?, harness_name?} for acp); required for insert, optional on update when only changing layout/stored/kind"]
    body: Option<Value>,
    #[desc = "Zero-based final logical order position for move or insert. Insert defaults to the end"]
    position: Option<usize>,
    #[desc = "Archive (true) into the storage drawer or restore (false) back to the visible canvas"]
    stored: Option<bool>,
    #[desc = "Optional 2D canvas layout overrides (x, y, width, height, clear_height, color, z_index, collapsed)"]
    layout: Option<CellLayoutInput>,
    #[desc = "Optional anchor cell ID when inserting so the new cell is auto-placed adjacent to it"]
    near_cell_id: Option<String>,
    #[desc = "Relative placement when near_cell_id is set: right, below, left, or above (default: right)"]
    placement: Option<String>,
    #[desc = "For group cells on insert or move: visible cell IDs whose bounding box this group should automatically wrap"]
    wrap_cell_ids: Option<Vec<String>>,
    #[desc = "Optional edge to automatically draw between `near_cell_id` and the newly inserted cell"]
    connect: Option<ConnectToAnchor>,
}

pub struct WikiWriteCellTool {
    pub handle: Arc<WikiHandle>,
}

fn validate_wrap_targets(cells: &[CellInput], member_ids: &[String]) -> Result<(), ToolError> {
    if member_ids.is_empty() {
        return Err(validation("wrap_cell_ids 不能为空"));
    }
    for member_id in member_ids {
        let Some(target) = cells.iter().find(|c| c.id.as_deref() == Some(member_id)) else {
            return Err(validation(format!(
                "wrap_cell_ids 中的卡片不存在: {member_id}"
            )));
        };
        if target.stored {
            return Err(validation(format!(
                "wrap_cell_ids 中的卡片处于收纳状态，无法被分组框包裹: {member_id}"
            )));
        }
    }
    Ok(())
}

fn apply_group_wrap(
    cells: &[CellInput],
    member_ids: &[String],
    target_layout: &mut CellLayout,
    is_insert: bool,
) -> Result<(), ToolError> {
    validate_wrap_targets(cells, member_ids)?;
    let (gx, gy, gw, gh) = compute_group_bounds(
        cells.iter().filter_map(|c| {
            let id = c.id.as_deref()?;
            Some((id, c.kind.as_str(), c.content.as_str(), c.stored, &c.layout))
        }),
        member_ids,
    )
    .ok_or_else(|| validation("无法为 wrap_cell_ids 计算分组框边界"))?;
    target_layout.x = Some(gx);
    target_layout.y = Some(gy);
    target_layout.width = Some(gw);
    target_layout.height = Some(gh);
    if is_insert {
        target_layout.z_index = 0;
    }
    Ok(())
}

#[async_trait]
impl ToolFunction for WikiWriteCellTool {
    type Input = WikiWriteCellInput;

    async fn run(&self, input: Self::Input) -> Result<ToolResult, ToolError> {
        let entry = resolve_entry(&self.handle, input.id, input.title).await?;
        let mut document =
            EditableCells::load(&self.handle, entry, Some(input.expected_revision)).await?;
        let entry_id = document.entry_id;
        let len = document.cells.len();
        let index = || {
            let id = input
                .cell_id
                .as_deref()
                .ok_or_else(|| validation("此操作需要 cell_id"))?;
            document.find(id)
        };
        let body = || {
            input
                .body
                .as_ref()
                .ok_or_else(|| validation("此操作需要 body"))
        };

        let mut pending_edge: Option<CanvasEdgeInput> = None;

        let (cell_id, final_layout, final_stored) = match input.operation {
            Operation::Insert => {
                if input.cell_id.is_some() {
                    return Err(validation("插入时由系统分配 cell ID"));
                }
                let kind = input.kind.ok_or_else(|| validation("插入时需要 kind"))?;
                let position = input.position.unwrap_or(len);
                if position > len {
                    return Err(validation("插入位置超出 cell 列表"));
                }
                let stored = input.stored.unwrap_or(false);
                if input.connect.is_some() && stored {
                    return Err(validation("收纳状态（stored=true）的卡片不能同时创建连线"));
                }
                if let Some(near_id) = input.near_cell_id.as_deref() {
                    let anchor = document
                        .cells
                        .iter()
                        .find(|c| c.id.as_deref() == Some(near_id))
                        .ok_or_else(|| {
                            validation(format!("找不到 near_cell_id 对应的卡片: {near_id}"))
                        })?;
                    if anchor.stored && input.connect.is_some() {
                        return Err(validation("near_cell_id 处于收纳状态，无法创建连线"));
                    }
                }
                let content = encode_body(&kind, body()?)?;
                let id = uuid::Uuid::new_v4().to_string();

                let mut layout = if let Some(ref wraps) = input.wrap_cell_ids {
                    if kind != GroupCell::NAME {
                        return Err(validation("只有 group 类型卡片支持 wrap_cell_ids"));
                    }
                    let mut group_layout = CellLayout::default();
                    apply_group_wrap(&document.cells, wraps, &mut group_layout, true)?;
                    group_layout
                } else if stored {
                    CellLayout::default()
                } else {
                    auto_place_layout(
                        &document.cells,
                        &kind,
                        input.near_cell_id.as_deref(),
                        input.placement.as_deref(),
                    )
                };
                if let Some(ov) = input.layout {
                    apply_layout_input(&mut layout, ov);
                }

                if let Some(conn) = input.connect {
                    let near_id = input
                        .near_cell_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            validation("使用 connect 自动连线时必须提供 near_cell_id")
                        })?;
                    let direction = conn
                        .direction
                        .as_deref()
                        .unwrap_or("from_near")
                        .trim()
                        .to_ascii_lowercase();
                    let (from_cell_id, to_cell_id, from_end, to_end) = match direction.as_str() {
                        "" | "from_near" => (near_id.to_string(), id.clone(), "none", "arrow"),
                        "to_near" => (id.clone(), near_id.to_string(), "none", "arrow"),
                        "both" => (near_id.to_string(), id.clone(), "arrow", "arrow"),
                        "none" => (near_id.to_string(), id.clone(), "none", "none"),
                        other => {
                            return Err(validation(format!(
                                "无效的 connect.direction {other:?}，仅支持 from_near/to_near/both/none"
                            )));
                        }
                    };
                    let from_side =
                        validate_edge_side(conn.from_side.as_deref().unwrap_or("auto"))?;
                    let to_side = validate_edge_side(conn.to_side.as_deref().unwrap_or("auto"))?;
                    let style = validate_edge_style(conn.style.as_deref().unwrap_or("bezier"))?;
                    pending_edge = Some(CanvasEdgeInput {
                        id: Some(uuid::Uuid::new_v4().to_string()),
                        from_cell_id,
                        from_side,
                        from_end: from_end.into(),
                        to_cell_id,
                        to_side,
                        to_end: to_end.into(),
                        label: conn.label.unwrap_or_default().trim().to_string(),
                        color: conn.color.unwrap_or_default().trim().to_string(),
                        style,
                    });
                }

                let final_layout = layout.clone();
                document.cells.insert(
                    position,
                    CellInput {
                        id: Some(id.clone()),
                        kind,
                        content,
                        stored,
                        layout,
                    },
                );
                (Some(id), Some(final_layout), Some(stored))
            }
            Operation::Update => {
                let index = index()?;
                if input.position.is_some() || input.connect.is_some() {
                    return Err(validation("更新时不支持 position 或 connect"));
                }
                if input.body.is_none()
                    && input.layout.is_none()
                    && input.stored.is_none()
                    && input.kind.is_none()
                    && input.wrap_cell_ids.is_none()
                {
                    return Err(validation(
                        "更新操作需要至少提供 body、layout、stored、kind 或 wrap_cell_ids 之一",
                    ));
                }

                // 允许 md <-> note 互转
                if let Some(ref next_kind) = input.kind {
                    let cur_kind = document.cells[index].kind.as_str();
                    let valid_switch = next_kind == cur_kind
                        || matches!(
                            (cur_kind, next_kind.as_str()),
                            ("md", "note") | ("note", "md")
                        );
                    if !valid_switch {
                        return Err(validation(
                            "update 仅支持 md 与 note 类型互转，其他类型请删除并新建",
                        ));
                    }
                    document.cells[index].kind = next_kind.clone();
                }

                if let Some(ref raw_body) = input.body {
                    let kind = document.cells[index].kind.clone();
                    let content = encode_body(&kind, raw_body)?;
                    document.cells[index].content = content;
                }

                if let Some(ref wraps) = input.wrap_cell_ids {
                    if document.cells[index].kind != GroupCell::NAME {
                        return Err(validation("只有 group 类型卡片支持 wrap_cell_ids"));
                    }
                    let mut group_layout = document.cells[index].layout.clone();
                    apply_group_wrap(&document.cells, wraps, &mut group_layout, false)?;
                    document.cells[index].layout = group_layout;
                }

                if let Some(stored) = input.stored {
                    let was_stored = document.cells[index].stored;
                    document.cells[index].stored = stored;
                    if was_stored
                        && !stored
                        && (document.cells[index].layout.x.is_none()
                            || document.cells[index].layout.y.is_none())
                    {
                        let kind = document.cells[index].kind.clone();
                        let others: Vec<CellInput> = document
                            .cells
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| *i != index)
                            .map(|(_, c)| c.clone())
                            .collect();
                        let placed = auto_place_layout(
                            &others,
                            &kind,
                            input.near_cell_id.as_deref(),
                            input.placement.as_deref(),
                        );
                        document.cells[index].layout.x = placed.x;
                        document.cells[index].layout.y = placed.y;
                        document.cells[index]
                            .layout
                            .width
                            .get_or_insert_with(|| placed.width.unwrap_or(768.0));
                    }
                }

                if let Some(ov) = input.layout {
                    apply_layout_input(&mut document.cells[index].layout, ov);
                }

                let cell = &document.cells[index];
                (
                    cell.id.clone(),
                    Some(cell.layout.clone()),
                    Some(cell.stored),
                )
            }
            Operation::Move => {
                let index = index()?;
                if input.kind.is_some() || input.body.is_some() || input.connect.is_some() {
                    return Err(validation(
                        "移动时请只传入目标 cell 和 position、layout、stored 或 wrap_cell_ids",
                    ));
                }
                if let Some(ref wraps) = input.wrap_cell_ids {
                    if document.cells[index].kind != GroupCell::NAME {
                        return Err(validation("只有 group 类型卡片支持 wrap_cell_ids"));
                    }
                    let mut group_layout = document.cells[index].layout.clone();
                    apply_group_wrap(&document.cells, wraps, &mut group_layout, false)?;
                    document.cells[index].layout = group_layout;
                }
                if let Some(stored) = input.stored {
                    let was_stored = document.cells[index].stored;
                    document.cells[index].stored = stored;
                    if was_stored
                        && !stored
                        && (document.cells[index].layout.x.is_none()
                            || document.cells[index].layout.y.is_none())
                    {
                        let kind = document.cells[index].kind.clone();
                        let others: Vec<CellInput> = document
                            .cells
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| *i != index)
                            .map(|(_, c)| c.clone())
                            .collect();
                        let placed = auto_place_layout(
                            &others,
                            &kind,
                            input.near_cell_id.as_deref(),
                            input.placement.as_deref(),
                        );
                        document.cells[index].layout.x = placed.x;
                        document.cells[index].layout.y = placed.y;
                    }
                }
                if let Some(ov) = input.layout {
                    apply_layout_input(&mut document.cells[index].layout, ov);
                }
                let final_idx = if let Some(position) = input.position {
                    if position >= len {
                        return Err(validation("移动需要有效的目标位置"));
                    }
                    let cell = document.cells.remove(index);
                    document.cells.insert(position, cell);
                    position
                } else {
                    index
                };
                let cell = &document.cells[final_idx];
                (
                    cell.id.clone(),
                    Some(cell.layout.clone()),
                    Some(cell.stored),
                )
            }
            Operation::Delete => {
                let index = index()?;
                if input.kind.is_some()
                    || input.body.is_some()
                    || input.position.is_some()
                    || input.stored.is_some()
                    || input.connect.is_some()
                    || input.wrap_cell_ids.is_some()
                {
                    return Err(validation("删除时请只传入目标 cell"));
                }
                (document.cells.remove(index).id, None, None)
            }
        };

        let revision = document.save(&self.handle).await?;

        let created_edge_id = if let Some(edge) = pending_edge {
            let edge_id = edge.id.clone();
            self.handle
                .patch_canvas(
                    entry_id,
                    None,
                    CanvasPatch {
                        cell_layouts: Vec::new(),
                        edges_upsert: vec![edge],
                        edge_ids_delete: Vec::new(),
                    },
                )
                .await
                .map_err(tool_err)?;
            edge_id
        } else {
            None
        };

        let mut payload = json!({
            "cell_id": cell_id,
            "revision": revision,
        });
        if let Some(layout) = final_layout {
            payload["layout"] = json!(layout);
        }
        if let Some(stored) = final_stored
            && stored
        {
            payload["stored"] = json!(true);
        }
        if let Some(edge_id) = created_edge_id {
            payload["edge_id"] = json!(edge_id);
        }
        Ok(ToolResult::success_json(payload))
    }
}
