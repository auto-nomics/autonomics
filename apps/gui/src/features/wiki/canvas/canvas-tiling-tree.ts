export type SplitDirection = "horizontal" | "vertical";
export type TilingPreset = "bsp" | "master-stack";
export type DropZone = "center" | "left" | "right" | "top" | "bottom";

export type TileLeafNode = {
  type: "leaf";
  id: string;
  cellId: string;
};

export type TileSplitNode = {
  type: "split";
  id: string;
  direction: SplitDirection;
  ratio: number;
  first: TileNode;
  second: TileNode;
};

export type TileNode = TileLeafNode | TileSplitNode;

const MIN_RATIO = 0.14;
const MAX_RATIO = 0.86;

let seq = 0;
function nextNodeId(prefix: "leaf" | "split"): string {
  seq += 1;
  return `${prefix}-${seq}-${Math.random().toString(36).slice(2, 7)}`;
}

export function clampRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return 0.5;
  return Math.max(MIN_RATIO, Math.min(MAX_RATIO, ratio));
}

export function collectLeafCellIds(node: TileNode | null): string[] {
  if (!node) return [];
  if (node.type === "leaf") return [node.cellId];
  return [...collectLeafCellIds(node.first), ...collectLeafCellIds(node.second)];
}

export function countLeaves(node: TileNode | null): number {
  if (!node) return 0;
  if (node.type === "leaf") return 1;
  return countLeaves(node.first) + countLeaves(node.second);
}

/**
 * Build a balanced Binary Space Partitioning (BSP) tree for the given cell IDs.
 * Splits along the longer remaining dimension so 2 panes sit side-by-side,
 * 3 panes form left + stacked right, 4 panes form a clean 2x2 grid, etc.
 */
export function buildBspTree(cellIds: string[], aspect = 1.6): TileNode | null {
  if (cellIds.length === 0) return null;
  if (cellIds.length === 1) {
    return { type: "leaf", id: nextNodeId("leaf"), cellId: cellIds[0] };
  }
  const direction: SplitDirection = aspect >= 1 ? "horizontal" : "vertical";
  const splitAt = Math.floor(cellIds.length / 2);
  const firstIds = cellIds.slice(0, splitAt);
  const secondIds = cellIds.slice(splitAt);
  const ratio = clampRatio(firstIds.length / cellIds.length);
  const firstAspect = direction === "horizontal" ? aspect * ratio : aspect / ratio;
  const secondAspect = direction === "horizontal" ? aspect * (1 - ratio) : aspect / (1 - ratio);
  return {
    type: "split",
    id: nextNodeId("split"),
    direction,
    ratio,
    first: buildBspTree(firstIds, firstAspect)!,
    second: buildBspTree(secondIds, secondAspect)!,
  };
}

/**
 * Build a Hyprland/dwm-style Master-Stack layout:
 * the first cell occupies the left master column; remaining cells stack evenly on the right.
 */
export function buildMasterStackTree(cellIds: string[], masterRatio = 0.56): TileNode | null {
  if (cellIds.length === 0) return null;
  if (cellIds.length === 1) {
    return { type: "leaf", id: nextNodeId("leaf"), cellId: cellIds[0] };
  }
  const [masterId, ...stackIds] = cellIds;

  const buildStack = (ids: string[]): TileNode => {
    if (ids.length === 1) {
      return { type: "leaf", id: nextNodeId("leaf"), cellId: ids[0] };
    }
    const [head, ...tail] = ids;
    return {
      type: "split",
      id: nextNodeId("split"),
      direction: "vertical",
      ratio: clampRatio(1 / ids.length),
      first: { type: "leaf", id: nextNodeId("leaf"), cellId: head },
      second: buildStack(tail),
    };
  };

  return {
    type: "split",
    id: nextNodeId("split"),
    direction: "horizontal",
    ratio: clampRatio(masterRatio),
    first: { type: "leaf", id: nextNodeId("leaf"), cellId: masterId },
    second: buildStack(stackIds),
  };
}

export function buildPresetTree(cellIds: string[], preset: TilingPreset, aspect = 1.6): TileNode | null {
  return preset === "master-stack" ? buildMasterStackTree(cellIds) : buildBspTree(cellIds, aspect);
}

/** Remove a leaf by cellId, collapsing its parent split to the surviving sibling. */
export function removeLeaf(node: TileNode | null, cellId: string): TileNode | null {
  if (!node) return null;
  if (node.type === "leaf") {
    return node.cellId === cellId ? null : node;
  }
  const nextFirst = removeLeaf(node.first, cellId);
  const nextSecond = removeLeaf(node.second, cellId);
  if (!nextFirst && !nextSecond) return null;
  if (!nextFirst) return nextSecond;
  if (!nextSecond) return nextFirst;
  if (nextFirst === node.first && nextSecond === node.second) return node;
  return { ...node, first: nextFirst, second: nextSecond };
}

/** Find the current parent split direction of a leaf (used to alternate BSP split axes). */
function findParentDirection(node: TileNode | null, cellId: string, parentDir: SplitDirection | null = null): SplitDirection | null {
  if (!node) return null;
  if (node.type === "leaf") {
    return node.cellId === cellId ? parentDir : null;
  }
  return findParentDirection(node.first, cellId, node.direction) ?? findParentDirection(node.second, cellId, node.direction);
}

/** Split a target leaf to insert `newCellId` adjacent to it. */
export function splitLeaf(
  node: TileNode | null,
  targetCellId: string,
  newCellId: string,
  direction: SplitDirection,
  placeBefore = false,
): TileNode {
  const newLeaf: TileLeafNode = { type: "leaf", id: nextNodeId("leaf"), cellId: newCellId };
  if (!node) return newLeaf;
  if (node.type === "leaf") {
    if (node.cellId !== targetCellId) return node;
    return {
      type: "split",
      id: nextNodeId("split"),
      direction,
      ratio: 0.5,
      first: placeBefore ? newLeaf : node,
      second: placeBefore ? node : newLeaf,
    };
  }
  const nextFirst = splitLeaf(node.first, targetCellId, newCellId, direction, placeBefore);
  if (nextFirst !== node.first) {
    return { ...node, first: nextFirst };
  }
  const nextSecond = splitLeaf(node.second, targetCellId, newCellId, direction, placeBefore);
  if (nextSecond !== node.second) {
    return { ...node, second: nextSecond };
  }
  return node;
}

/**
 * Reconcile an existing tile tree with the current list of tileable cell IDs:
 * - removes deleted/stored cells (collapsing empty splits)
 * - appends newly added cells by splitting the focused leaf (alternating direction)
 *   or inserting into the stack in master-stack mode
 */
export function reconcileTileTree(
  tree: TileNode | null,
  cellIds: string[],
  preset: TilingPreset,
  focusedCellId: string | null,
  aspect = 1.6,
): TileNode | null {
  if (cellIds.length === 0) return null;
  if (!tree) return buildPresetTree(cellIds, preset, aspect);

  const validSet = new Set(cellIds);
  const existingIds = collectLeafCellIds(tree);
  let next: TileNode | null = tree;

  // Deduplicate or remove leaves no longer in `cellIds`
  const seen = new Set<string>();
  for (const id of existingIds) {
    if (!validSet.has(id) || seen.has(id)) {
      next = removeLeaf(next, id);
    } else {
      seen.add(id);
    }
  }

  const missing = cellIds.filter((id) => !seen.has(id));
  if (!next) {
    return buildPresetTree(cellIds, preset, aspect);
  }

  for (const addedId of missing) {
    const currentLeaves = collectLeafCellIds(next);
    const targetId =
      focusedCellId && currentLeaves.includes(focusedCellId)
        ? focusedCellId
        : currentLeaves[currentLeaves.length - 1];
    const parentDir = findParentDirection(next, targetId);
    const dir: SplitDirection =
      preset === "master-stack"
        ? currentLeaves.length === 1
          ? "horizontal"
          : "vertical"
        : parentDir === "horizontal"
          ? "vertical"
          : "horizontal";
    next = splitLeaf(next, targetId, addedId, dir, false);
  }

  return next;
}

export function updateSplitRatio(node: TileNode, splitId: string, ratio: number): TileNode {
  if (node.type === "leaf") return node;
  if (node.id === splitId) {
    return { ...node, ratio: clampRatio(ratio) };
  }
  const nextFirst = updateSplitRatio(node.first, splitId, ratio);
  const nextSecond = updateSplitRatio(node.second, splitId, ratio);
  if (nextFirst === node.first && nextSecond === node.second) return node;
  return { ...node, first: nextFirst, second: nextSecond };
}

/** Toggle the split direction (horizontal <-> vertical) of the split node immediately owning `cellId`. */
export function toggleLeafSplitDirection(node: TileNode, cellId: string): TileNode {
  if (node.type === "leaf") return node;
  const directChild =
    (node.first.type === "leaf" && node.first.cellId === cellId) ||
    (node.second.type === "leaf" && node.second.cellId === cellId);
  if (directChild) {
    return {
      ...node,
      direction: node.direction === "horizontal" ? "vertical" : "horizontal",
    };
  }
  const nextFirst = toggleLeafSplitDirection(node.first, cellId);
  if (nextFirst !== node.first) return { ...node, first: nextFirst };
  const nextSecond = toggleLeafSplitDirection(node.second, cellId);
  if (nextSecond !== node.second) return { ...node, second: nextSecond };
  return node;
}

export function swapLeaves(node: TileNode, cellIdA: string, cellIdB: string): TileNode {
  if (cellIdA === cellIdB) return node;
  if (node.type === "leaf") {
    if (node.cellId === cellIdA) return { ...node, cellId: cellIdB };
    if (node.cellId === cellIdB) return { ...node, cellId: cellIdA };
    return node;
  }
  const nextFirst = swapLeaves(node.first, cellIdA, cellIdB);
  const nextSecond = swapLeaves(node.second, cellIdA, cellIdB);
  if (nextFirst === node.first && nextSecond === node.second) return node;
  return { ...node, first: nextFirst, second: nextSecond };
}

/**
 * Drag-and-drop docking:
 * - `"center"`: swap source and target panes in place
 * - `"left" | "right" | "top" | "bottom"`: detach source and split target along that edge
 */
export function dockLeaf(
  node: TileNode,
  sourceCellId: string,
  targetCellId: string,
  zone: DropZone,
): TileNode {
  if (sourceCellId === targetCellId) return node;
  if (zone === "center") {
    return swapLeaves(node, sourceCellId, targetCellId);
  }
  const withoutSource = removeLeaf(node, sourceCellId);
  if (!withoutSource) {
    return { type: "leaf", id: nextNodeId("leaf"), cellId: sourceCellId };
  }
  const direction: SplitDirection = zone === "left" || zone === "right" ? "horizontal" : "vertical";
  const placeBefore = zone === "left" || zone === "top";
  return splitLeaf(withoutSource, targetCellId, sourceCellId, direction, placeBefore);
}

/** Swap `cellId` into the first (master) leaf slot. */
export function promoteToMaster(node: TileNode, cellId: string): TileNode {
  const leaves = collectLeafCellIds(node);
  if (leaves.length < 2 || leaves[0] === cellId) return node;
  return swapLeaves(node, leaves[0], cellId);
}

/** Equalize all split ratios proportionally by leaf count so every pane gets balanced space. */
export function equalizeTree(node: TileNode): TileNode {
  if (node.type === "leaf") return node;
  const first = equalizeTree(node.first);
  const second = equalizeTree(node.second);
  const w1 = countLeaves(first);
  const w2 = countLeaves(second);
  const ratio = clampRatio(w1 / Math.max(1, w1 + w2));
  return { ...node, ratio, first, second };
}

/** Validate a deserialized JSON blob from sessionStorage before trusting it as a TileNode. */
export function parseTileNode(raw: unknown): TileNode | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  if (obj.type === "leaf") {
    if (typeof obj.id === "string" && typeof obj.cellId === "string" && obj.cellId) {
      return { type: "leaf", id: obj.id, cellId: obj.cellId };
    }
    return null;
  }
  if (obj.type === "split") {
    if (
      typeof obj.id === "string" &&
      (obj.direction === "horizontal" || obj.direction === "vertical") &&
      typeof obj.ratio === "number"
    ) {
      const first = parseTileNode(obj.first);
      const second = parseTileNode(obj.second);
      if (first && second) {
        return {
          type: "split",
          id: obj.id,
          direction: obj.direction,
          ratio: clampRatio(obj.ratio),
          first,
          second,
        };
      }
    }
  }
  return null;
}
