/**
 * Client registry of cell kinds. Mirrors `crates/wiki/src/cells.rs`: a kind
 * decides only how a cell's body is edited and shown; order, moving, deletion
 * and insertion are the same for every kind.
 */
export type CellKindDef = { name: string; label: string; description: string; emptyBody: () => unknown };

export const CELL_KINDS: CellKindDef[] = [
  { name: "md", label: "Markdown", description: "自由书写的 Markdown 段落。", emptyBody: () => "" },
  { name: "plan", label: "计划", description: "带链接的步骤清单，可为每一步向 Agent 发任务。", emptyBody: () => ({ steps: [], notes: "" }) },
];

export function cellKind(name: string): CellKindDef {
  return CELL_KINDS.find(kind => kind.name === name) ?? CELL_KINDS[0];
}

export type PlanStep = { title: string; targets: string[] };
export type PlanBody = { steps: PlanStep[]; notes: string };

export function planOf(cell: { body: unknown }): PlanBody {
  const body = (cell.body ?? {}) as Partial<PlanBody>;
  return { steps: body.steps ?? [], notes: body.notes ?? "" };
}
