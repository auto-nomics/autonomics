/**
 * Client registry of cell kinds. Mirrors `crates/wiki/src/cells.rs`: a kind
 * decides only how a cell's body is edited and shown; order, moving, deletion
 * and insertion are the same for every kind.
 */
export type CellKindDef = {
  name: string;
  label: string;
  description: string;
  emptyBody: () => unknown;
  /** false for kinds that are created by uploading, not from the insert menu. */
  insertable?: boolean;
};

/** An image or demo cell owns one attachment of its entry. */
export type AttachmentBody = { entry_id: string; attachment_id: string; filename: string };

export const CELL_KINDS: CellKindDef[] = [
  { name: "md", label: "Markdown", description: "自由书写的 Markdown 段落。", emptyBody: () => "" },
  { name: "plan", label: "计划", description: "带链接的步骤清单，可为每一步向 Agent 发任务。", emptyBody: () => ({ steps: [], notes: "" }) },
  { name: "image", label: "图片", description: "词条拥有的一张图片。", emptyBody: () => ({ entry_id: "", attachment_id: "", filename: "" }), insertable: false },
  { name: "demo", label: "演示", description: "词条拥有的一个可运行的演示。", emptyBody: () => ({ entry_id: "", attachment_id: "", filename: "" }), insertable: false },
];

/** The kinds the insert menu offers. */
export const INSERTABLE: CellKindDef[] = CELL_KINDS.filter(kind => kind.insertable !== false);

/** The attachment an image or demo cell owns; `null` for any other kind. */
export function attachmentOf(cell: { kind: string; body: unknown }): AttachmentBody | null {
  if (cell.kind !== "image" && cell.kind !== "demo") return null;
  const body = (cell.body ?? {}) as Partial<AttachmentBody>;
  if (!body.attachment_id) return null;
  return { entry_id: body.entry_id ?? "", attachment_id: body.attachment_id, filename: body.filename ?? "" };
}

/**
 * The Markdown an image or demo cell is shown by: the same reference a text
 * cell would hold, so it renders, previews and plays the same way.
 */
export function markdownOf(cell: { kind: string; body: unknown }): string {
  const owned = attachmentOf(cell);
  if (!owned) return "";
  if (cell.kind === "demo") {
    const title = owned.filename.replace(/\.tsx$/i, "");
    return ["```wiki-demo", `wiki-demo://${owned.entry_id}/${owned.attachment_id}`, `title ${title}`, "```"].join("\n");
  }
  return `![${owned.filename}](` + `wiki-attach://${owned.entry_id}/${owned.attachment_id})`;
}

export function cellKind(name: string): CellKindDef {
  return CELL_KINDS.find(kind => kind.name === name) ?? CELL_KINDS[0];
}

export type PlanStep = { title: string; targets: string[] };
export type PlanBody = { steps: PlanStep[]; notes: string };

export function planOf(cell: { body: unknown }): PlanBody {
  const body = (cell.body ?? {}) as Partial<PlanBody>;
  return { steps: body.steps ?? [], notes: body.notes ?? "" };
}
