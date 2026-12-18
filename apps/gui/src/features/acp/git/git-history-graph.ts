// Commit graph layout, ported from VS Code's
// `src/vs/workbench/contrib/scm/browser/scmHistory.ts`
// (`toISCMHistoryItemViewModelArray`, `getLabelColorIdentifier` and
// `compareHistoryItemRefs`). The history comes from the gateway's
// `/git/history` endpoint; this module only computes swimlanes and colors.
import type { AcpGitHistoryCommit, AcpGitHistoryRef } from "../acp-workspace-api";

export type GitGraphColorId =
  | "git-graph-ref"
  | "git-graph-remote-ref"
  | "git-graph-base-ref"
  | "git-graph-lane-1"
  | "git-graph-lane-2"
  | "git-graph-lane-3"
  | "git-graph-lane-4"
  | "git-graph-lane-5";

export const HISTORY_REF_COLOR: GitGraphColorId = "git-graph-ref";
export const HISTORY_REMOTE_REF_COLOR: GitGraphColorId = "git-graph-remote-ref";
export const HISTORY_BASE_REF_COLOR: GitGraphColorId = "git-graph-base-ref";
export const HISTORY_LANE_COLORS: readonly GitGraphColorId[] = [
  "git-graph-lane-1",
  "git-graph-lane-2",
  "git-graph-lane-3",
  "git-graph-lane-4",
  "git-graph-lane-5",
];

export type GitGraphNode = {
  id: string;
  color: GitGraphColorId;
};

export type GitHistoryItemRef = AcpGitHistoryRef & {
  color?: GitGraphColorId;
};

export type GitHistoryItem = Omit<AcpGitHistoryCommit, "references"> & {
  references: GitHistoryItemRef[];
};

export type GitHistoryItemViewModel = {
  historyItem: GitHistoryItem;
  kind: "HEAD" | "node";
  inputSwimlanes: GitGraphNode[];
  outputSwimlanes: GitGraphNode[];
};

function rotate(index: number, length: number): number {
  return ((index % length) + length) % length;
}

function cloneNode(node: GitGraphNode): GitGraphNode {
  return { id: node.id, color: node.color };
}

function getLabelColorIdentifier(
  historyItem: GitHistoryItem,
  colorMap: Map<string, GitGraphColorId | undefined>,
): GitGraphColorId | undefined {
  for (const ref of historyItem.references) {
    const color = colorMap.get(ref.id);
    if (color !== undefined) {
      return color;
    }
  }
  return undefined;
}

export function compareHistoryItemRefs(
  ref1: GitHistoryItemRef,
  ref2: GitHistoryItemRef,
  currentRef?: GitHistoryItemRef | null,
  remoteRef?: GitHistoryItemRef | null,
  baseRef?: GitHistoryItemRef | null,
): number {
  const order = (ref: GitHistoryItemRef): number => {
    if (ref.id === currentRef?.id) return 1;
    if (ref.id === remoteRef?.id) return 2;
    if (ref.id === baseRef?.id) return 3;
    if (ref.color !== undefined) return 4;
    return 99;
  };
  return order(ref1) - order(ref2);
}

export function buildHistoryColorMap(
  refs: readonly AcpGitHistoryRef[],
  currentRef?: GitHistoryItemRef | null,
  remoteRef?: GitHistoryItemRef | null,
  baseRef?: GitHistoryItemRef | null,
): Map<string, GitGraphColorId | undefined> {
  const colorMap = new Map<string, GitGraphColorId | undefined>();
  if (currentRef) colorMap.set(currentRef.id, HISTORY_REF_COLOR);
  if (remoteRef) colorMap.set(remoteRef.id, HISTORY_REMOTE_REF_COLOR);
  if (baseRef) colorMap.set(baseRef.id, HISTORY_BASE_REF_COLOR);
  // Every other ref is colored with the lane color of the commit it points
  // at, like VS Code's "all refs" graph filter.
  for (const ref of refs) {
    if (!colorMap.has(ref.id)) colorMap.set(ref.id, undefined);
  }
  return colorMap;
}

export function toHistoryItemViewModels(
  historyItems: readonly AcpGitHistoryCommit[],
  colorMap: Map<string, GitGraphColorId | undefined> = new Map(),
  currentRef?: GitHistoryItemRef | null,
  remoteRef?: GitHistoryItemRef | null,
  baseRef?: GitHistoryItemRef | null,
): GitHistoryItemViewModel[] {
  let colorIndex = -1;
  const viewModels: GitHistoryItemViewModel[] = [];
  const items: GitHistoryItem[] = historyItems.map((item) => ({
    ...item,
    references: item.references.map((ref) => ({ ...ref })),
  }));

  for (const historyItem of items) {
    const kind: "HEAD" | "node" =
      historyItem.id === currentRef?.revision ? "HEAD" : "node";
    const outputSwimlanesFromPreviousItem =
      viewModels.at(-1)?.outputSwimlanes ?? [];
    const inputSwimlanes = outputSwimlanesFromPreviousItem.map(cloneNode);
    const outputSwimlanes: GitGraphNode[] = [];
    let firstParentAdded = false;

    // Add first parent to the output.
    if (historyItem.parent_ids.length > 0) {
      for (const node of inputSwimlanes) {
        if (node.id === historyItem.id) {
          if (!firstParentAdded) {
            outputSwimlanes.push({
              id: historyItem.parent_ids[0]!,
              color: getLabelColorIdentifier(historyItem, colorMap) ?? node.color,
            });
            firstParentAdded = true;
          }
          continue;
        }
        outputSwimlanes.push(cloneNode(node));
      }
    }

    // Add unprocessed parent(s) to the output.
    for (
      let index = firstParentAdded ? 1 : 0;
      index < historyItem.parent_ids.length;
      index += 1
    ) {
      let colorIdentifier: GitGraphColorId | undefined;
      if (index === 0) {
        colorIdentifier = getLabelColorIdentifier(historyItem, colorMap);
      } else {
        const parentId = historyItem.parent_ids[index]!;
        colorIdentifier = outputSwimlanes.find((node) => node.id === parentId)?.color;
        if (!colorIdentifier) {
          const parentItem = items.find((item) => item.id === parentId);
          colorIdentifier = parentItem
            ? getLabelColorIdentifier(parentItem, colorMap)
            : undefined;
        }
      }
      if (!colorIdentifier) {
        colorIndex = rotate(colorIndex + 1, HISTORY_LANE_COLORS.length);
        colorIdentifier = HISTORY_LANE_COLORS[colorIndex]!;
      }
      outputSwimlanes.push({
        id: historyItem.parent_ids[index]!,
        color: colorIdentifier,
      });
    }

    // Add colors to references.
    const references: GitHistoryItemRef[] = historyItem.references.map((ref) => {
      let color = colorMap.get(ref.id);
      if (colorMap.has(ref.id) && color === undefined) {
        const inputIndex = inputSwimlanes.findIndex(
          (node) => node.id === historyItem.id,
        );
        const circleIndex = inputIndex !== -1 ? inputIndex : inputSwimlanes.length;
        color =
          circleIndex < outputSwimlanes.length
            ? outputSwimlanes[circleIndex]!.color
            : circleIndex < inputSwimlanes.length
              ? inputSwimlanes[circleIndex]!.color
              : HISTORY_REF_COLOR;
      }
      return { ...ref, color };
    });
    references.sort((ref1, ref2) =>
      compareHistoryItemRefs(ref1, ref2, currentRef, remoteRef, baseRef),
    );

    viewModels.push({
      historyItem: { ...historyItem, references },
      kind,
      inputSwimlanes,
      outputSwimlanes,
    });
  }

  return viewModels;
}

export function getHistoryItemLaneIndex(viewModel: GitHistoryItemViewModel): number {
  const inputIndex = viewModel.inputSwimlanes.findIndex(
    (node) => node.id === viewModel.historyItem.id,
  );
  return inputIndex !== -1 ? inputIndex : viewModel.inputSwimlanes.length;
}

export function getHistoryItemColor(viewModel: GitHistoryItemViewModel): GitGraphColorId {
  const circleIndex = getHistoryItemLaneIndex(viewModel);
  const output = viewModel.outputSwimlanes[circleIndex];
  if (output) return output.color;
  const input = viewModel.inputSwimlanes[circleIndex];
  if (input) return input.color;
  return HISTORY_REF_COLOR;
}
