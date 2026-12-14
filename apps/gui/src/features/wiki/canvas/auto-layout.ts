import type { CanvasEdge, CellLayout, WikiCell } from "../wiki-api";
import { cellKey, defaultNodeDimensions, type Rect } from "./types";

const WATERFALL_GAP = 32;
const GRID_GAP_X = 48;
const GRID_GAP_Y = 40;
const DAG_GAP_X = 120;
const DAG_GAP_Y = 44;

export function resolveCellRects(
  cells: WikiCell[],
  measuredHeights: Map<string, number>,
): Map<string, Rect> {
  const rects = new Map<string, Rect>();
  let fallbackY = 0;

  // First compute the bottom-most Y of already-positioned cells so any newly
  // unpositioned cell lands neatly below instead of overlapping them.
  let hasPositioned = false;
  let maxPositionedY = 0;
  let anchorX = 0;
  for (let i = 0; i < cells.length; i++) {
    const cell = cells[i];
    if (cell.stored) continue;
    const layout = cell.layout;
    if (typeof layout?.x === "number" && typeof layout?.y === "number") {
      const def = defaultNodeDimensions(cell.kind);
      const key = cellKey(cell, i);
      const h = layout.height ?? measuredHeights.get(key) ?? def.height;
      if (!hasPositioned) {
        anchorX = layout.x;
        hasPositioned = true;
      }
      maxPositionedY = Math.max(maxPositionedY, layout.y + h);
    }
  }
  if (hasPositioned) {
    fallbackY = maxPositionedY + WATERFALL_GAP;
  }

  for (let i = 0; i < cells.length; i++) {
    const cell = cells[i];
    if (cell.stored) continue;
    const key = cellKey(cell, i);
    const def = defaultNodeDimensions(cell.kind);
    const layout = cell.layout;
    const width = layout?.width ?? def.width;
    const height = layout?.collapsed
      ? 56
      : (layout?.height ?? measuredHeights.get(key) ?? def.height);

    if (typeof layout?.x === "number" && typeof layout?.y === "number") {
      rects.set(key, { x: layout.x, y: layout.y, width, height });
    } else {
      const x = hasPositioned ? anchorX : -Math.round(width / 2);
      const y = Math.round(fallbackY);
      rects.set(key, { x, y, width, height });
      fallbackY = y + height + WATERFALL_GAP;
    }
  }

  return rects;
}

export function buildVerticalLayout(
  cells: WikiCell[],
  measuredHeights: Map<string, number>,
): Map<string, CellLayout> {
  const out = new Map<string, CellLayout>();
  let y = 0;
  for (let i = 0; i < cells.length; i++) {
    const cell = cells[i];
    if (cell.stored || cell.kind === "group") continue;
    const key = cellKey(cell, i);
    const def = defaultNodeDimensions(cell.kind);
    const width = cell.layout?.width ?? def.width;
    const h = cell.layout?.collapsed ? 56 : (cell.layout?.height ?? measuredHeights.get(key) ?? def.height);
    out.set(cell.id, {
      ...cell.layout,
      x: Math.round(-width / 2),
      y: Math.round(y),
      width,
      height: cell.layout?.height ?? (def.fixedHeight ? def.height : null),
    });
    y += h + WATERFALL_GAP;
  }
  return out;
}

export function buildGridLayout(
  cells: WikiCell[],
  measuredHeights: Map<string, number>,
  columns = 3,
): Map<string, CellLayout> {
  const out = new Map<string, CellLayout>();
  const visible = cells.filter((c) => !c.stored && c.kind !== "group");
  const colWidth = Math.max(
    768,
    ...visible.map((c) => c.layout?.width ?? defaultNodeDimensions(c.kind).width),
  );
  const colY = new Array(Math.max(1, columns)).fill(0);

  for (let i = 0; i < visible.length; i++) {
    const cell = visible[i];
    const def = defaultNodeDimensions(cell.kind);
    const width = cell.layout?.width ?? def.width;
    const h = cell.layout?.collapsed ? 56 : (cell.layout?.height ?? measuredHeights.get(cell.id) ?? def.height);
    // Place in the shortest column (masonry)
    let col = 0;
    for (let c = 1; c < colY.length; c++) {
      if (colY[c] < colY[col]) col = c;
    }
    const x = col * (colWidth + GRID_GAP_X);
    const y = colY[col];
    out.set(cell.id, {
      ...cell.layout,
      x: Math.round(x),
      y: Math.round(y),
      width,
      height: cell.layout?.height ?? (def.fixedHeight ? def.height : null),
    });
    colY[col] = y + h + GRID_GAP_Y;
  }
  return out;
}

export function buildDagLayout(
  cells: WikiCell[],
  edges: CanvasEdge[],
  measuredHeights: Map<string, number>,
): Map<string, CellLayout> {
  const out = new Map<string, CellLayout>();
  const visible = cells.filter((c) => !c.stored && c.kind !== "group");
  const ids = new Set(visible.map((c) => c.id));
  const inDegree = new Map<string, number>();
  const adj = new Map<string, string[]>();

  for (const c of visible) {
    inDegree.set(c.id, 0);
    adj.set(c.id, []);
  }
  for (const edge of edges) {
    if (!ids.has(edge.from_cell_id) || !ids.has(edge.to_cell_id)) continue;
    adj.get(edge.from_cell_id)!.push(edge.to_cell_id);
    inDegree.set(edge.to_cell_id, (inDegree.get(edge.to_cell_id) ?? 0) + 1);
  }

  const layerOf = new Map<string, number>();
  const queue: string[] = [];
  for (const c of visible) {
    if ((inDegree.get(c.id) ?? 0) === 0) {
      queue.push(c.id);
      layerOf.set(c.id, 0);
    }
  }
  while (queue.length > 0) {
    const cur = queue.shift()!;
    const curLayer = layerOf.get(cur) ?? 0;
    for (const next of adj.get(cur) ?? []) {
      const nextLayer = Math.max(layerOf.get(next) ?? 0, curLayer + 1);
      layerOf.set(next, nextLayer);
      const rem = (inDegree.get(next) ?? 1) - 1;
      inDegree.set(next, rem);
      if (rem === 0) queue.push(next);
    }
  }
  // Cycles or remaining nodes fall into layer 0
  for (const c of visible) {
    if (!layerOf.has(c.id)) layerOf.set(c.id, 0);
  }

  const layers = new Map<number, WikiCell[]>();
  for (const c of visible) {
    const l = layerOf.get(c.id) ?? 0;
    const bucket = layers.get(l) ?? [];
    bucket.push(c);
    layers.set(l, bucket);
  }

  const sortedLayerKeys = Array.from(layers.keys()).sort((a, b) => a - b);
  let cursorX = 0;
  for (const l of sortedLayerKeys) {
    const bucket = layers.get(l)!;
    let maxW = 0;
    let cursorY = 0;
    for (const cell of bucket) {
      const def = defaultNodeDimensions(cell.kind);
      const width = cell.layout?.width ?? def.width;
      const h = cell.layout?.collapsed ? 56 : (cell.layout?.height ?? measuredHeights.get(cell.id) ?? def.height);
      maxW = Math.max(maxW, width);
      out.set(cell.id, {
        ...cell.layout,
        x: Math.round(cursorX),
        y: Math.round(cursorY),
        width,
        height: cell.layout?.height ?? (def.fixedHeight ? def.height : null),
      });
      cursorY += h + DAG_GAP_Y;
    }
    cursorX += maxW + DAG_GAP_X;
  }

  return out;
}
