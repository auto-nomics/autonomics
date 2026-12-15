import { planOf } from "../cell-kinds";
import type { WikiCell } from "../wiki-api";
import { cellKey, clamp, defaultNodeDimensions, type Rect } from "./types";

const WATERFALL_GAP = 32;

/** Content-aware height estimate mirroring `crates/wiki/src/cells.rs::estimate_cell_height`
 *  so auto-height cells have a realistic footprint before DOM measurement (e.g. cold-start zoom-out). */
export function estimateCellHeight(cell: WikiCell, width: number): number {
  const def = defaultNodeDimensions(cell.kind);
  const w = Math.max(200, width);
  if (cell.kind === "md" || cell.kind === "note") {
    const content = typeof cell.body === "string" ? cell.body : "";
    if (!content.trim()) return def.height;
    const charsPerLine = Math.max(24, w / 10.5);
    let visualLines = 0;
    for (const line of content.split("\n")) {
      visualLines += Math.max(1, Math.ceil(line.length / charsPerLine));
    }
    const estimated = 64 + Math.max(1, visualLines) * 24;
    const cap = cell.kind === "note" ? 420 : 640;
    return Math.round(clamp(estimated, def.height, cap));
  }
  if (cell.kind === "plan") {
    const plan = planOf(cell);
    const estimated = 130 + plan.steps.length * 46;
    return Math.round(clamp(estimated, def.height, 640));
  }
  return def.height;
}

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
      const w = layout.width ?? def.width;
      const h = layout.collapsed
        ? 56
        : (layout.height ?? measuredHeights.get(key) ?? estimateCellHeight(cell, w));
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
      : (layout?.height ?? measuredHeights.get(key) ?? estimateCellHeight(cell, width));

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
