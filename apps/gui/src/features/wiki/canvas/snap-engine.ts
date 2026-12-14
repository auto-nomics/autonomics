import { type BBox, type Point, type SnapGuide } from "./types";

function keyPointsOf(box: BBox): Point[] {
  return [
    { x: box.minX, y: box.minY },
    { x: box.minX, y: box.maxY },
    { x: box.maxX, y: box.minY },
    { x: box.maxX, y: box.maxY },
    { x: (box.minX + box.maxX) / 2, y: (box.minY + box.maxY) / 2 },
  ];
}

function uniquePoints(boxes: BBox[]): Point[] {
  const all = boxes.flatMap(keyPointsOf);
  all.sort((a, b) => (a.x !== b.x ? a.x - b.x : a.y - b.y));
  const result: Point[] = [];
  let prev: Point | null = null;
  for (const pt of all) {
    if (!prev || prev.x !== pt.x || prev.y !== pt.y) {
      result.push(pt);
      prev = pt;
    }
  }
  return result;
}

type AxisMatch = {
  delta: number;
  pairs: Array<{ src: Point[]; dest: Point[] }>;
};

function snapAxis(sources: Point[], targets: Point[], threshold: number, axis: "x" | "y"): AxisMatch | null {
  if (sources.length === 0 || targets.length === 0 || threshold <= 0) return null;
  const read = (p: Point) => (axis === "x" ? p.x : p.y);
  const srcSorted = [...sources].sort((a, b) => read(a) - read(b));
  const dstSorted = [...targets].sort((a, b) => read(a) - read(b));

  let bestDelta = threshold;
  let matched = false;
  const pairs: Array<{ src: Point[]; dest: Point[] }> = [];

  for (const src of srcSorted) {
    const val = read(src);
    let lo = 0;
    let hi = dstSorted.length - 1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      const diff = val - read(dstSorted[mid]);
      if (diff > 0) lo = mid + 1;
      else if (diff < 0) hi = mid - 1;
      else {
        lo = hi = mid;
        break;
      }
    }
    let idx = lo;
    if (lo !== hi) {
      if (hi < 0) idx = 0;
      else if (lo >= dstSorted.length) idx = dstSorted.length - 1;
      else {
        const dLo = Math.abs(read(dstSorted[lo]) - val);
        const dHi = Math.abs(val - read(dstSorted[hi]));
        idx = dLo < dHi ? lo : hi;
      }
    }
    const targetVal = read(dstSorted[idx]);
    const delta = targetVal - val;
    if (Math.abs(delta) > Math.abs(bestDelta)) continue;

    if (!matched || Math.abs(delta) < Math.abs(bestDelta)) {
      bestDelta = delta;
      matched = true;
      pairs.length = 0;
    } else if (delta !== bestDelta) {
      continue;
    }

    let left = idx;
    while (left > 0 && read(dstSorted[left - 1]) === targetVal) left--;
    let right = idx;
    while (right < dstSorted.length - 1 && read(dstSorted[right + 1]) === targetVal) right++;

    const destGroup = dstSorted.slice(left, right + 1);
    const existing = pairs.find((pair) => pair.src.length > 0 && read(pair.src[0]) === val);
    if (existing) {
      existing.src.push(src);
    } else {
      pairs.push({ src: [src], dest: destGroup });
    }
  }

  return matched ? { delta: bestDelta, pairs } : null;
}

export function computeSnapping(params: {
  moving: BBox[];
  targets: BBox[];
  snapToObjects: boolean;
  snapToGrid: boolean;
  gridSpacing: number;
  threshold: number;
  axisX?: boolean;
  axisY?: boolean;
}): { dx: number; dy: number; guides: SnapGuide[] } {
  const { moving, targets, snapToObjects, snapToGrid, gridSpacing, threshold, axisX = true, axisY = true } = params;
  if (moving.length === 0) return { dx: 0, dy: 0, guides: [] };

  let dx = 0;
  let dy = 0;
  let matchX: AxisMatch | null = null;
  let matchY: AxisMatch | null = null;

  if (snapToObjects && targets.length > 0) {
    const srcPts = uniquePoints(moving);
    const dstPts = uniquePoints(targets);
    if (axisX) {
      matchX = snapAxis(srcPts, dstPts, threshold, "x");
      if (matchX) dx = matchX.delta;
    }
    if (axisY) {
      matchY = snapAxis(srcPts, dstPts, threshold, "y");
      if (matchY) dy = matchY.delta;
    }
  }

  if (snapToGrid && (!matchX || !matchY)) {
    const minX = Math.min(...moving.map((b) => b.minX));
    const minY = Math.min(...moving.map((b) => b.minY));
    if (!matchX && axisX) {
      dx = Math.round(minX / gridSpacing) * gridSpacing - minX;
    }
    if (!matchY && axisY) {
      dy = Math.round(minY / gridSpacing) * gridSpacing - minY;
    }
  }

  const guides: SnapGuide[] = [];
  const allMatches = [...(matchX?.pairs ?? []), ...(matchY?.pairs ?? [])];
  for (const pair of allMatches) {
    const shifted = pair.src.map((pt) => ({ x: pt.x + dx, y: pt.y + dy }));
    const pts = [...shifted, ...pair.dest];
    let x1 = Infinity;
    let y1 = Infinity;
    let x2 = -Infinity;
    let y2 = -Infinity;
    for (const pt of pts) {
      if (pt.x < x1) x1 = pt.x;
      if (pt.y < y1) y1 = pt.y;
      if (pt.x > x2) x2 = pt.x;
      if (pt.y > y2) y2 = pt.y;
    }
    guides.push({ x1, y1, x2, y2, points: pts });
  }

  return { dx, dy, guides };
}
