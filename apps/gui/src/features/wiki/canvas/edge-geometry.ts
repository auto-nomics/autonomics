import type { EdgeEnd, EdgeSide, EdgeStyle } from "../wiki-api";
import { bboxCenter, clamp, distance, type BBox, type Point } from "./types";

export type ConcreteSide = Exclude<EdgeSide, "auto">;

const ARROW_ROTATION: Record<ConcreteSide, number> = {
  top: 180,
  bottom: 0,
  left: 90,
  right: 270,
};

const ARROW_OFFSET = 7;
const MAX_CONTROL_DIST = 150;
const MIN_CONTROL_DIST = 64;

export function chooseBestSide(from: BBox, to: BBox): ConcreteSide {
  const c1 = bboxCenter(from);
  const c2 = bboxCenter(to);
  const angle = Math.atan2(c2.y - c1.y, c2.x - c1.x);
  const diag = Math.atan2(Math.max(1, from.maxY - from.minY), Math.max(1, from.maxX - from.minX));
  if (angle > -diag && angle <= diag) return "right";
  if (angle > diag && angle <= Math.PI - diag) return "bottom";
  if (angle > Math.PI - diag || angle <= -(Math.PI - diag)) return "left";
  return "top";
}

export function oppositeSide(side: ConcreteSide): ConcreteSide {
  switch (side) {
    case "right":
      return "left";
    case "left":
      return "right";
    case "top":
      return "bottom";
    case "bottom":
      return "top";
  }
}

export function sideAnchor(box: BBox, side: ConcreteSide): Point {
  switch (side) {
    case "top":
      return { x: (box.minX + box.maxX) / 2, y: box.minY };
    case "right":
      return { x: box.maxX, y: (box.minY + box.maxY) / 2 };
    case "bottom":
      return { x: (box.minX + box.maxX) / 2, y: box.maxY };
    case "left":
      return { x: box.minX, y: (box.minY + box.maxY) / 2 };
  }
}

function offsetByNormal(point: Point, side: ConcreteSide, dist: number): Point {
  switch (side) {
    case "top":
      return { x: point.x, y: point.y - dist };
    case "bottom":
      return { x: point.x, y: point.y + dist };
    case "left":
      return { x: point.x - dist, y: point.y };
    case "right":
      return { x: point.x + dist, y: point.y };
  }
}

function evalCubicBezier(t: number, p0: Point, cp1: Point, cp2: Point, p3: Point): Point {
  const u = 1 - t;
  const u3 = u * u * u;
  const u2t = 3 * u * u * t;
  const ut2 = 3 * u * t * t;
  const t3 = t * t * t;
  return {
    x: u3 * p0.x + u2t * cp1.x + ut2 * cp2.x + t3 * p3.x,
    y: u3 * p0.y + u2t * cp1.y + ut2 * cp2.y + t3 * p3.y,
  };
}

export type ComputedEdgeGeometry = {
  pathD: string;
  midpoint: Point;
  fromArrow: { point: Point; angle: number } | null;
  toArrow: { point: Point; angle: number } | null;
  fromSide: ConcreteSide;
  toSide: ConcreteSide;
};

export function computeEdgeGeometry(
  fromBox: BBox,
  fromSideRaw: EdgeSide,
  fromEnd: EdgeEnd,
  toBox: BBox,
  toSideRaw: EdgeSide,
  toEnd: EdgeEnd,
  style: EdgeStyle = "bezier",
): ComputedEdgeGeometry {
  const fromSide: ConcreteSide = fromSideRaw === "auto" ? chooseBestSide(fromBox, toBox) : fromSideRaw;
  const toSide: ConcreteSide = toSideRaw === "auto" ? chooseBestSide(toBox, fromBox) : toSideRaw;

  const pStartRaw = sideAnchor(fromBox, fromSide);
  const pEndRaw = sideAnchor(toBox, toSide);
  const pStart = fromEnd === "arrow" ? offsetByNormal(pStartRaw, fromSide, ARROW_OFFSET) : pStartRaw;
  const pEnd = toEnd === "arrow" ? offsetByNormal(pEndRaw, toSide, ARROW_OFFSET) : pEndRaw;

  let pathD: string;
  let midpoint: Point;

  if (style === "straight") {
    pathD = `M${pStart.x},${pStart.y} L${pEnd.x},${pEnd.y}`;
    midpoint = { x: (pStart.x + pEnd.x) / 2, y: (pStart.y + pEnd.y) / 2 };
  } else if (style === "step") {
    const out1 = offsetByNormal(pStart, fromSide, 28);
    const out2 = offsetByNormal(pEnd, toSide, 28);
    const midX = (out1.x + out2.x) / 2;
    const midY = (out1.y + out2.y) / 2;
    const horizontal = fromSide === "left" || fromSide === "right";
    if (horizontal) {
      pathD = `M${pStart.x},${pStart.y} L${out1.x},${out1.y} L${midX},${out1.y} L${midX},${out2.y} L${out2.x},${out2.y} L${pEnd.x},${pEnd.y}`;
      midpoint = { x: midX, y: midY };
    } else {
      pathD = `M${pStart.x},${pStart.y} L${out1.x},${out1.y} L${out1.x},${midY} L${out2.x},${midY} L${out2.x},${out2.y} L${pEnd.x},${pEnd.y}`;
      midpoint = { x: midX, y: midY };
    }
  } else {
    const dist = distance(pStart, pEnd);
    const arm = clamp(dist / 2, MIN_CONTROL_DIST, MAX_CONTROL_DIST);
    const cp1 = offsetByNormal(pStart, fromSide, arm);
    const cp2 = offsetByNormal(pEnd, toSide, arm);
    pathD = `M${pStart.x},${pStart.y} C${cp1.x},${cp1.y} ${cp2.x},${cp2.y} ${pEnd.x},${pEnd.y}`;
    midpoint = evalCubicBezier(0.5, pStart, cp1, cp2, pEnd);
  }

  return {
    pathD,
    midpoint,
    fromArrow: fromEnd === "arrow" ? { point: pStartRaw, angle: ARROW_ROTATION[fromSide] } : null,
    toArrow: toEnd === "arrow" ? { point: pEndRaw, angle: ARROW_ROTATION[toSide] } : null,
    fromSide,
    toSide,
  };
}

export function findSnapPort(
  pointer: Point,
  candidates: Array<{ id: string; box: BBox }>,
  excludeId: string,
  threshold: number,
): { cellId: string; side: ConcreteSide } | null {
  let bestDist = Infinity;
  let best: { cellId: string; side: ConcreteSide } | null = null;
  const sides: ConcreteSide[] = ["top", "right", "bottom", "left"];

  for (const candidate of candidates) {
    if (candidate.id === excludeId) continue;
    const { box } = candidate;
    if (
      pointer.x < box.minX - threshold * 2 ||
      pointer.x > box.maxX + threshold * 2 ||
      pointer.y < box.minY - threshold * 2 ||
      pointer.y > box.maxY + threshold * 2
    ) {
      continue;
    }
    for (const side of sides) {
      const anchor = sideAnchor(box, side);
      const d = distance(pointer, anchor);
      if (d <= threshold && d < bestDist) {
        bestDist = d;
        best = { cellId: candidate.id, side };
      }
    }
    // Also snap to closest side if pointer is directly inside the target card.
    if (
      !best &&
      pointer.x >= box.minX &&
      pointer.x <= box.maxX &&
      pointer.y >= box.minY &&
      pointer.y <= box.maxY
    ) {
      let innerBest = Infinity;
      let innerSide: ConcreteSide = "left";
      for (const side of sides) {
        const d = distance(pointer, sideAnchor(box, side));
        if (d < innerBest) {
          innerBest = d;
          innerSide = side;
        }
      }
      best = { cellId: candidate.id, side: innerSide };
      bestDist = innerBest;
    }
  }

  return best;
}
