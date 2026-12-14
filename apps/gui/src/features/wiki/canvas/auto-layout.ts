import type { WikiCell } from "../wiki-api";
import { cellKey, defaultNodeDimensions, type Rect } from "./types";

const WATERFALL_GAP = 32;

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
