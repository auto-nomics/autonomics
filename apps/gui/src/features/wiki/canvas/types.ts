import type { CanvasEdge, EdgeSide, WikiCell } from "../wiki-api";

export type Point = { x: number; y: number };

export type BBox = {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
};

export type Rect = {
  x: number;
  y: number;
  width: number;
  height: number;
};

export type ViewportState = {
  x: number;
  y: number;
  zoom: number;
};

export type SnapGuide = {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  points: Point[];
};

export const MIN_ZOOM = -3.5;
export const MAX_ZOOM = 1.2;
export const ZOOM_BREAKPOINT = -1.7;
export const MIN_NODE_WIDTH = 180;
export const MIN_NODE_HEIGHT = 72;
export const OBJECT_SNAP_DISTANCE = 14;

export const CANVAS_COLORS: Array<{ id: string; label: string; cssVar: string }> = [
  { id: "", label: "默认", cssVar: "" },
  { id: "1", label: "红", cssVar: "var(--wiki-canvas-color-1)" },
  { id: "2", label: "橙", cssVar: "var(--wiki-canvas-color-2)" },
  { id: "3", label: "黄", cssVar: "var(--wiki-canvas-color-3)" },
  { id: "4", label: "绿", cssVar: "var(--wiki-canvas-color-4)" },
  { id: "5", label: "青", cssVar: "var(--wiki-canvas-color-5)" },
  { id: "6", label: "紫", cssVar: "var(--wiki-canvas-color-6)" },
];

export function gridSpacingForZoom(zoom: number): number {
  if (zoom < -3.0) return 160;
  if (zoom < -2.0) return 80;
  if (zoom < -0.9) return 40;
  return 20;
}

/** Kinds whose card hosts a live session (`agent`, `acp`) or a mounted iframe
 *  (`demo`): never virtualized away and laid out to fill a fullscreen/tile. */
export function isLiveCellKind(kind: string): boolean {
  return kind === "agent" || kind === "acp" || kind === "demo" || kind === "excalidraw";
}

export function defaultNodeDimensions(kind: string): { width: number; height: number; fixedHeight: boolean } {
  switch (kind) {
    case "note":
      return { width: 340, height: 160, fixedHeight: false };
    case "group":
      return { width: 860, height: 480, fixedHeight: true };
    case "plan":
      return { width: 768, height: 260, fixedHeight: false };
    case "quiz":
      return { width: 768, height: 280, fixedHeight: false };
    case "image":
      return { width: 768, height: 420, fixedHeight: false };
    case "demo":
    case "excalidraw":
      return { width: 768, height: 480, fixedHeight: true };
    case "agent":
      return { width: 768, height: 560, fixedHeight: true };
    case "acp":
      return { width: 768, height: 560, fixedHeight: true };
    default:
      return { width: 768, height: 220, fixedHeight: false };
  }
}

export function rectToBBox(rect: Rect): BBox {
  return {
    minX: rect.x,
    minY: rect.y,
    maxX: rect.x + rect.width,
    maxY: rect.y + rect.height,
  };
}

export function bboxCenter(box: BBox): Point {
  return {
    x: (box.minX + box.maxX) / 2,
    y: (box.minY + box.maxY) / 2,
  };
}

export function bboxIntersects(a: BBox, b: BBox): boolean {
  return a.minX <= b.maxX && a.maxX >= b.minX && a.minY <= b.maxY && a.maxY >= b.minY;
}

export function bboxContains(outer: BBox, inner: BBox): boolean {
  return (
    inner.minX >= outer.minX &&
    inner.minY >= outer.minY &&
    inner.maxX <= outer.maxX &&
    inner.maxY <= outer.maxY
  );
}

export function expandBBox(box: BBox, margin: number): BBox {
  return {
    minX: box.minX - margin,
    minY: box.minY - margin,
    maxX: box.maxX + margin,
    maxY: box.maxY + margin,
  };
}

export function unionBBoxes(boxes: BBox[]): BBox | null {
  if (boxes.length === 0) return null;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const box of boxes) {
    if (box.minX < minX) minX = box.minX;
    if (box.minY < minY) minY = box.minY;
    if (box.maxX > maxX) maxX = box.maxX;
    if (box.maxY > maxY) maxY = box.maxY;
  }
  return { minX, minY, maxX, maxY };
}

export function distance(a: Point, b: Point): number {
  return Math.hypot(a.x - b.x, a.y - b.y);
}

export function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

export function colorToCss(color?: string): string | undefined {
  if (!color) return undefined;
  const trimmed = color.trim();
  if (!trimmed) return undefined;
  if (/^[1-6]$/.test(trimmed)) return `var(--wiki-canvas-color-${trimmed})`;
  return trimmed;
}

export type CanvasSnapshot = {
  layouts: Record<string, { x: number; y: number; width: number; height: number | null; color: string; z_index: number; collapsed: boolean }>;
  edges: CanvasEdge[];
};

export type DraggingConnection = {
  fromCellId: string;
  fromSide: Exclude<EdgeSide, "auto">;
  pointer: Point;
  snapTarget: { cellId: string; side: Exclude<EdgeSide, "auto"> } | null;
};

export function cellKey(cell: WikiCell, index: number): string {
  return cell.id || `new-${index}`;
}
