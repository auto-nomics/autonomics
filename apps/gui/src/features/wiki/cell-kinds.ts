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

/** An image, demo or drawing cell owns one attachment of its entry. */
export type AttachmentBody = { entry_id: string; attachment_id: string; filename: string };

/** An agent cell references an existing agent in `agent.db` (handle only) plus
 *  its server-synced plain-text transcript for wiki search projection. */
export type AgentBody = { agent_id: string; agent_path: string; transcript?: string };

/** An acp cell references a session of an external ACP harness in `acp.db`
 *  plus its server-synced plain-text transcript for wiki search projection. */
export type AcpBody = { session_id: string; title?: string; harness_id?: string; harness_name?: string; transcript?: string };

export type QuizOption = { oid: string; text: string };
/** A question as MedQuiz keeps it; the fields a type does not use are absent. */
export type Quiz = {
  _id: string;
  type: "A1" | "A2" | "A3" | "X" | "B";
  class?: string | null;
  unit?: string | null;
  tags?: string[];
  source?: string | null;
  analysis?: { point?: string | null; discuss?: string | null; ai_analysis?: string | null; link?: string[] };
  question?: string;
  options?: QuizOption[];
  answer?: string | string[];
  mainQuestion?: string;
  subQuizs?: { subQuizId: number; question: string; options: QuizOption[]; answer: string }[];
  questions?: { questionId: number; questionText: string; answer: string }[];
};

/** A group cell is a visual/spatial container on the canvas. */
export type GroupBody = { label: string };

export const CELL_KINDS: CellKindDef[] = [
  { name: "md", label: "Markdown", description: "自由书写的 Markdown 段落。", emptyBody: () => "" },
  { name: "note", label: "批注", description: "画布上的自由批注便签，支持 Markdown 与双链。", emptyBody: () => "" },
  { name: "group", label: "分组", description: "画布区域分组框，移动分组时同步带动内部卡片。", emptyBody: () => ({ label: "未命名分组" }) },
  { name: "plan", label: "计划", description: "带链接的步骤清单，列出每一步 Agent 产出的产物。", emptyBody: () => ({ steps: [], notes: "" }) },
  { name: "image", label: "图片", description: "词条拥有的一张图片。", emptyBody: () => ({ entry_id: "", attachment_id: "", filename: "" }) },
  { name: "demo", label: "演示", description: "词条拥有的一个可运行的演示。", emptyBody: () => ({ entry_id: "", attachment_id: "", filename: "" }) },
  { name: "excalidraw", label: "绘图", description: "用 Excalidraw 绘制流程图、架构图与示意图。", emptyBody: () => ({ entry_id: "", attachment_id: "", filename: "" }) },
  { name: "quiz", label: "题目", description: "一道 MedQuiz 格式的题目，可作答并判分。", emptyBody: () => null },
  { name: "agent", label: "Agent", description: "新建或引用一个 Agent 对话，编辑模式下可直接继续对话。", emptyBody: () => ({ agent_id: "", agent_path: "" }) },
  { name: "acp", label: "ACP", description: "引用一个外部 ACP Harness 会话（Claude Code、Codex 等），编辑模式下可直接继续对话。", emptyBody: () => ({ session_id: "", title: "", harness_id: "", harness_name: "" }) },
];

/** The kinds the insert menu offers. */
export const INSERTABLE: CellKindDef[] = CELL_KINDS.filter(kind => kind.insertable !== false);

/** The attachment an image, demo or drawing cell owns; `null` for any other kind. */
export function attachmentOf(cell: { kind: string; body: unknown }): AttachmentBody | null {
  if (cell.kind !== "image" && cell.kind !== "demo" && cell.kind !== "excalidraw") return null;
  const body = (cell.body ?? {}) as Partial<AttachmentBody>;
  if (!body.attachment_id) return null;
  return { entry_id: body.entry_id ?? "", attachment_id: body.attachment_id, filename: body.filename ?? "" };
}

/**
 * The Markdown an image, demo or drawing cell is shown by: the same reference a text
 * cell would hold, so it renders, previews and plays the same way.
 */
export function markdownOf(cell: { kind: string; body: unknown }): string {
  const owned = attachmentOf(cell);
  if (!owned) return "";
  if (cell.kind === "demo") {
    const title = owned.filename.replace(/\.tsx$/i, "");
    return ["```wiki-demo", `wiki-demo://${owned.entry_id}/${owned.attachment_id}`, `title ${title}`, "```"].join("\n");
  }
  if (cell.kind === "excalidraw") {
    const title = owned.filename.replace(/\.excalidraw$/i, "");
    return ["```wiki-excalidraw", `wiki-excalidraw://${owned.entry_id}/${owned.attachment_id}`, `title ${title}`, "```"].join("\n");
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

/** The question a quiz cell holds; `null` while the body is not a question. */
export function quizOf(cell: { kind: string; body: unknown }): Quiz | null {
  if (cell.kind !== "quiz") return null;
  const body = cell.body as Partial<Quiz> | null;
  return body && body._id && body.type ? (body as Quiz) : null;
}

/** The existing agent handle an agent cell references; `null` while unbound. */
export function groupOf(cell: { kind: string; body: unknown }): GroupBody {
  const body = (cell.body ?? {}) as Partial<GroupBody>;
  return { label: typeof body.label === "string" ? body.label : "" };
}

export function agentOf(cell: { kind: string; body: unknown }): AgentBody | null {
  if (cell.kind !== "agent") return null;
  const body = (cell.body ?? {}) as Partial<AgentBody>;
  const agentId = (body.agent_id ?? "").trim();
  const agentPath = (body.agent_path ?? "").trim();
  if (!agentId && !agentPath) return null;
  return {
    agent_id: agentId,
    agent_path: agentPath,
    transcript: typeof body.transcript === "string" ? body.transcript : undefined,
  };
}

/** The session handle an acp cell references; `null` while unbound. */
export function acpOf(cell: { kind: string; body: unknown }): AcpBody | null {
  if (cell.kind !== "acp") return null;
  const body = (cell.body ?? {}) as Partial<AcpBody>;
  const sessionId = (body.session_id ?? "").trim();
  if (!sessionId) return null;
  return {
    session_id: sessionId,
    title: body.title,
    harness_id: body.harness_id,
    harness_name: body.harness_name,
    transcript: typeof body.transcript === "string" ? body.transcript : undefined,
  };
}
