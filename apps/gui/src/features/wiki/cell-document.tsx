import { useEffect, useRef, useState, type ClipboardEvent as ReactClipboardEvent, type DragEvent as ReactDragEvent, type FocusEvent as ReactFocusEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { Archive, ArrowDown, ArrowUp, Bot, ChevronDown, ChevronRight, FileQuestion, Image as ImageIcon, ListChecks, Pencil, Play, Plus, Trash2, Upload } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { gatewayRequest } from "@/gateway";
import { extractWikiTargets, useWikiMarkdown } from "./markdown";
import { WikiVisualBlocks } from "./demo-blocks";
import { useWikiImages } from "./wiki-images";
import { attachCitationHoverCards } from "./citation-hover-card";
import { attachWikilinkHoverCards } from "./wikilink-hover-card";
import { attachSelectionSend } from "./selection-send";
import { useContextBasket } from "@/features/context/context-basket";
import { openContentLink } from "./external-links";
import { VditorEditor } from "./vditor-editor";
import { ArtifactList, TaskDialog, TaskList, usePolled, useTasks, type Artifact, type Task } from "./task-board";
import { setCellDraft } from "./cell-draft";
import { INSERTABLE, agentOf, attachmentOf, cellKind, planOf, quizOf, type AttachmentBody, type PlanBody, type PlanStep, type Quiz } from "./cell-kinds";
import { attachmentRawUrl, findEntryByReference, getCells, putCells, uploadAttachment, type WikiCell, type WikiCells } from "./wiki-api";
import { AgentCell } from "./agent-cell";
import { QuizCellEditor, QuizView } from "./quiz-cell";
import { DemoAttachment, DemoCellEditor } from "./demo-attachment";
import { leafName } from "@/features/agent";
import type { WikiEntry } from "./wiki-types";

/** The body to send back for a cell; the placeholder cell of an entry without cells has no id yet. */
const outgoing = (cell: WikiCell) => ({ id: cell.id || undefined, kind: cell.kind, body: cell.body, stored: Boolean(cell.stored) });
/** The cells in the flow of the entry; stored ones are kept apart. */
const shownOf = (doc: WikiCells) => doc.cells.filter(cell => !cell.stored);

/** One Markdown cell as rendered HTML, with the same live links, citations, visual blocks and selection actions as before. */
function MarkdownBlock({ entry, content, cacheKey, onOpenEntry, onMissingLink, onTaskAnchor }: {
  entry: WikiEntry;
  content: string;
  cacheKey: string;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
  /** Selecting a passage can file it as a task; this hands the quote to the entry's task dialog. */
  onTaskAnchor: (quote: string) => void;
}) {
  const { t } = useTranslation("wiki");
  const containerRef = useRef<HTMLDivElement>(null);
  // Comark renders async — DOM passes below key on the rendered HTML so
  // they re-run after the markup lands, not before it exists.
  const html = useWikiMarkdown(content, cacheKey);
  const imagePreview = useWikiImages(containerRef, html, true);
  const [linkExists, setLinkExists] = useState<Record<string, boolean>>({});
  const basket = useContextBasket();

  // Resolve every wikilink target once per content revision; the DOM pass
  // below paints missing ones as create prompts.
  useEffect(() => {
    let cancelled = false;
    const targets = extractWikiTargets(content);
    setLinkExists({});
    void Promise.all(
      targets.map(async (target) => {
        try {
          const found = await findEntryByReference(target);
          return [target, Boolean(found)] as const;
        } catch {
          return [target, false] as const;
        }
      }),
    ).then((pairs) => {
      if (!cancelled) setLinkExists(Object.fromEntries(pairs));
    });
    return () => {
      cancelled = true;
    };
  }, [content]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    container.querySelectorAll<HTMLElement>("[data-wikilink]").forEach((node) => {
      const known = linkExists[node.dataset.wikilink ?? ""];
      node.classList.toggle("md-wikilink--missing", known === false);
      node.classList.toggle("md-wikilink--resolved", known === true);
    });
  }, [linkExists, html]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const open = (hit: HTMLElement | null, event: MouseEvent) => {
      const link = hit?.closest<HTMLElement>("[data-wikilink]");
      if (!link) return;
      const target = link.dataset.wikilink;
      if (!target) return;
      const newTab = event.ctrlKey || event.metaKey || event.button === 1;
      void (async () => {
        try {
          const found = await findEntryByReference(target);
          if (found) onOpenEntry(found.id, newTab);
          else onMissingLink(target);
        } catch (error) {
          toast.error((error as Error).message);
        }
      })();
    };
    const onClick = (event: MouseEvent) => {
      const hit = event.target instanceof HTMLElement ? event.target : null;
      const copyButton = hit?.closest("[data-copy-code]");
      if (copyButton instanceof HTMLElement) {
        const code = copyButton.closest(".md-code")?.querySelector("pre");
        if (code) {
          void navigator.clipboard.writeText(code.textContent ?? "");
          copyButton.textContent = t("reading.copied");
          window.setTimeout(() => {
            copyButton.textContent = t("reading.copy");
          }, 1400);
        }
        return;
      }
      openContentLink(event);
      open(hit, event);
    };
    const onAuxClick = (event: MouseEvent) => {
      if (event.button !== 1) return;
      if (!(event.target instanceof Element) || !event.target.closest("[data-wikilink]")) {
        openContentLink(event);
        return;
      }
      event.preventDefault();
      const hit = event.target instanceof HTMLElement ? event.target : null;
      open(hit, event);
    };
    container.addEventListener("click", onClick);
    container.addEventListener("auxclick", onAuxClick);
    return () => {
      container.removeEventListener("click", onClick);
      container.removeEventListener("auxclick", onAuxClick);
    };
  }, [onOpenEntry, onMissingLink]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachCitationHoverCards(container);
  }, [html]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachWikilinkHoverCards(container, { onOpenEntry, onMissingLink });
  }, [html, onOpenEntry, onMissingLink]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachSelectionSend(container, entry, basket, onTaskAnchor);
  }, [html, entry, basket, onTaskAnchor]);

  return <>
    <div
      ref={containerRef}
      className="md wiki-md break-words text-sm"
      dangerouslySetInnerHTML={{ __html: html }}
    />
    <WikiVisualBlocks root={containerRef} />
    {imagePreview}
  </>;
}

/** Split step text into plain text and its `[[target|label]]` links. */
function partsOf(step: PlanStep) {
  const parts: { text: string; target?: string; label: string }[] = [];
  let cursor = 0;
  for (const match of step.title.matchAll(/\[\[([^|\]]+)(?:\|([^\]]+))?\]\]/g)) {
    if (match.index > cursor) parts.push({ text: step.title.slice(cursor, match.index), label: "" });
    parts.push({ text: "", target: match[1], label: match[2] ?? match[1] });
    cursor = match.index + match[0].length;
  }
  if (cursor < step.title.length) parts.push({ text: step.title.slice(cursor), label: "" });
  return parts;
}

/** A step never stores its own status: it is read off the tasks filed under it. */
function stepStatus(step: PlanStep, tasks: Task[]) {
  const own = tasks.filter(task => task.step_id === step.title);
  if (!own.length) return "未发起";
  if (own.every(task => task.status === "completed")) return "已完成";
  return own.some(task => task.status === "claimed") ? "进行中" : "待认领";
}

/** Inline editor for a plan cell's steps and notes. */
function PlanCellEditor({ initialPlan, saving, onCancel, onSave }: {
  initialPlan: PlanBody;
  saving?: boolean;
  onCancel: () => void;
  onSave: (body: PlanBody) => Promise<boolean>;
}) {
  const [steps, setSteps] = useState<string[]>(() => initialPlan.steps.map(step => step.title));
  const [newStep, setNewStep] = useState("");
  const [notes, setNotes] = useState(() => initialPlan.notes);
  const [error, setError] = useState("");

  function appendStep() {
    const title = newStep.trim();
    if (!title) return;
    if (steps.some(step => step.trim() === title)) {
      setError(`步骤「${title}」已存在`);
      return;
    }
    setSteps(current => [...current, title]);
    setNewStep("");
    setError("");
  }

  async function commit() {
    const raw = [...steps];
    const pending = newStep.trim();
    if (pending) raw.push(pending);
    const cleaned: string[] = [];
    const seen = new Set<string>();
    for (const item of raw) {
      const title = item.trim();
      if (!title) {
        setError("步骤标题不能为空");
        return;
      }
      if (/[\r\n]/.test(title)) {
        setError("步骤标题不能包含换行");
        return;
      }
      if (seen.has(title)) {
        setError(`步骤「${title}」重复`);
        return;
      }
      seen.add(title);
      cleaned.push(title);
    }
    setError("");
    if (await onSave({ steps: cleaned.map(title => ({ title, targets: [] })), notes: notes.trim() })) {
      setNewStep("");
    }
  }

  return <div className="flex flex-col gap-2 text-sm">
    {steps.length > 0 && <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
      {steps.map((title, at) => <li key={at} className="flex items-center gap-2">
        <input aria-label={`步骤 ${at + 1}`} className="flex-1 rounded border bg-background px-2 py-1 text-sm" value={title}
          onChange={event => {
            const value = event.target.value;
            setSteps(current => current.map((item, idx) => idx === at ? value : item));
            setError("");
          }} />
        <Button type="button" variant="ghost" size="xs" aria-label={`删除步骤 ${title}`}
          onClick={() => { setSteps(current => current.filter((_, idx) => idx !== at)); setError(""); }}>删除</Button>
      </li>)}
    </ul>}
    <form className="flex gap-2" onSubmit={event => { event.preventDefault(); appendStep(); }}>
      <input aria-label="新步骤" autoFocus className="flex-1 rounded border bg-background px-2 py-1 text-sm" value={newStep}
        onChange={event => { setNewStep(event.target.value); setError(""); }} placeholder="添加步骤，可写 [[词条名]]" />
      <Button type="submit" variant="outline" size="sm" disabled={!newStep.trim()}>添加步骤</Button>
    </form>
    <textarea aria-label="计划备注" rows={2} value={notes} placeholder="可选备注…"
      onChange={event => setNotes(event.target.value)}
      className="w-full rounded border bg-background px-2 py-1 text-sm" />
    {error && <p role="alert" className="m-0 text-xs text-destructive">{error}</p>}
    <div className="flex justify-end gap-2 border-t pt-2">
      <Button type="button" size="sm" variant="ghost" disabled={saving} onClick={onCancel}>取消</Button>
      <Button type="button" size="sm" disabled={saving} onClick={() => void commit()}>保存 cell</Button>
    </div>
  </div>;
}

/** Rendered image cell: loads via the wiki image loader (web & desktop) without hijacking double-clicks. */
function ImageCellView({ body }: { body: AttachmentBody }) {
  const ref = useRef<HTMLDivElement>(null);
  useWikiImages(ref, `${body.entry_id}/${body.attachment_id}`, false);
  return <div ref={ref} className="flex flex-col items-start gap-1">
    <img
      data-wiki-entry={body.entry_id}
      data-wiki-attachment={body.attachment_id}
      src={"__TAURI_INTERNALS__" in window ? undefined : attachmentRawUrl(body.entry_id, body.attachment_id)}
      alt={body.filename}
      className="h-auto max-w-full rounded"
    />
  </div>;
}

/** Inline editor for an image cell: choose, drop or paste an image, preview it and save. */
function ImageCellEditor({ entryId, initialBody, saving, onCancel, onSave }: {
  entryId: string;
  initialBody: AttachmentBody | null;
  saving?: boolean;
  onCancel: () => void;
  onSave: (body: AttachmentBody) => Promise<boolean>;
}) {
  const [body, setBody] = useState<AttachmentBody | null>(initialBody);
  const [filename, setFilename] = useState(() => initialBody?.filename ?? "");
  const [uploading, setUploading] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [error, setError] = useState("");
  const fileInput = useRef<HTMLInputElement>(null);
  const editorRef = useRef<HTMLDivElement>(null);
  const previewRef = useRef<HTMLDivElement>(null);
  const previewKey = body ? `${body.entry_id}/${body.attachment_id}` : "";
  useWikiImages(previewRef, previewKey, false);
  useEffect(() => { editorRef.current?.focus(); }, []);

  async function handleFile(file: File) {
    setUploading(true);
    setError("");
    try {
      const meta = await uploadAttachment(entryId, file);
      const attachmentId = meta.attachment_id ?? meta.id ?? "";
      setBody({ entry_id: entryId, attachment_id: attachmentId, filename: meta.filename });
      setFilename(meta.filename);
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setUploading(false);
    }
  }

  function onDrop(event: ReactDragEvent<HTMLDivElement>) {
    event.preventDefault();
    setDragging(false);
    const file = event.dataTransfer.files?.[0];
    if (file) void handleFile(file);
  }

  function onPaste(event: ReactClipboardEvent<HTMLDivElement>) {
    const items = Array.from(event.clipboardData?.items ?? []);
    const imageItem = items.find(item => item.type.startsWith("image/"));
    const file = imageItem?.getAsFile() ?? Array.from(event.clipboardData?.files ?? []).find(candidate => candidate.type.startsWith("image/"));
    if (!file) return;
    event.preventDefault();
    void handleFile(file);
  }

  async function commit() {
    if (!body?.attachment_id) return;
    await onSave({ ...body, filename: filename.trim() || body.filename });
  }

  const busy = uploading || Boolean(saving);
  return <div ref={editorRef} className="flex flex-col gap-3 text-sm outline-none" tabIndex={-1} onPaste={onPaste}>
    <input ref={fileInput} type="file" accept="image/*" className="hidden" aria-label="上传图片"
      onChange={event => {
        const file = event.target.files?.[0];
        event.target.value = "";
        if (file) void handleFile(file);
      }} />
    <div
      onDragOver={event => { event.preventDefault(); setDragging(true); }}
      onDragLeave={() => setDragging(false)}
      onDrop={onDrop}
      className={`flex flex-col items-center justify-center gap-2 rounded-md border border-dashed p-4 text-center transition-colors ${dragging ? "border-primary bg-primary/5" : "border-border"}`}>
      {body?.attachment_id && <div ref={previewRef} className="max-w-full">
        <img
          data-wiki-entry={body.entry_id}
          data-wiki-attachment={body.attachment_id}
          src={"__TAURI_INTERNALS__" in window ? undefined : attachmentRawUrl(body.entry_id, body.attachment_id)}
          alt={filename || body.filename}
          className="max-h-64 max-w-full rounded object-contain"
        />
      </div>}
      <p className="m-0 text-xs text-muted-foreground">
        {uploading ? "上传中…" : body?.attachment_id ? "拖拽、粘贴或点击更换图片" : "拖拽、粘贴图片到此处，或点击选择本地图片"}
      </p>
      <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => fileInput.current?.click()}>
        <Upload />{body?.attachment_id ? "更换图片" : "选择图片"}
      </Button>
    </div>
    {body?.attachment_id && <label className="grid gap-1 text-xs font-medium">图片名称
      <input aria-label="图片名称" className="rounded border bg-background px-2 py-1 text-sm font-normal" value={filename}
        onChange={event => setFilename(event.target.value)} />
    </label>}
    {error && <p role="alert" className="m-0 text-xs text-destructive">{error}</p>}
    <div className="flex justify-end gap-2 border-t pt-2">
      <Button type="button" size="sm" variant="ghost" disabled={saving} onClick={onCancel}>取消</Button>
      <Button type="button" size="sm" disabled={busy || !body?.attachment_id} onClick={() => void commit()}>保存 cell</Button>
    </div>
  </div>;
}

/** A plan cell: a checklist of steps. Each step files its task on the entry it links to. */
function PlanCell({ entry, cell, editing, saving: docSaving, onCancelEdit, save, onOpenEntry, onMissingLink, toolbar, state, collapsed, onToggleCollapse, dragging, dropPosition, onDragStart, onDragEnd }: {
  entry: WikiEntry;
  cell: WikiCell;
  editing: boolean;
  saving: boolean;
  onCancelEdit: () => void;
  save: (body: PlanBody) => Promise<boolean>;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (title: string) => void;
  toolbar: ReactNode;
  state: CellState;
  collapsed: boolean;
  onToggleCollapse: () => void;
  dragging?: boolean;
  dropPosition?: "before" | "after" | null;
  onDragStart?: (event: ReactDragEvent<HTMLButtonElement>) => void;
  onDragEnd?: () => void;
}) {
  const plan = planOf(cell);
  const steps = plan.steps;
  const [filing, setFiling] = useState<PlanStep | null>(null);
  const [instruction, setInstruction] = useState("");
  const [submitError, setSubmitError] = useState("");
  const [saving, setSaving] = useState(false);
  // A cell that was just inserted has no id until it is saved.
  const persisted = cell.id !== "";
  const { tasks, error: tasksError } = useTasks(persisted ? `?cell_id=${encodeURIComponent(cell.id)}` : "");
  const completedKey = tasks.filter(task => task.status === "completed").length;
  const { items: artifacts } = usePolled<Artifact>(
    persisted ? `/wiki/artifacts?cell_id=${encodeURIComponent(cell.id)}` : "/wiki/artifacts",
    response => response.artifacts ?? [],
    completedKey,
  );
  // Tasks and artifacts of this cell only; a cell that is not saved yet has none.
  const own = (task: Task) => persisted && task.cell_id === cell.id;

  async function submit() {
    if (!filing) return;
    setSaving(true);
    setSubmitError("");
    try {
      // The task lands on the entry the step points at, or on this entry.
      const target = filing.targets[0] ? await findEntryByReference(filing.targets[0]) : undefined;
      const taskEntry = target ?? entry;
      await gatewayRequest("POST", "/wiki/tasks", {
        entry_id: taskEntry.id, entry_mtime: taskEntry.mtime, quote: filing.title, instruction,
        step_id: filing.title, cell_id: cell.id,
      });
      setFiling(null);
      setInstruction("");
    } catch (cause) {
      setSubmitError(String(cause));
    } finally {
      setSaving(false);
    }
  }
  async function openTarget(title: string) {
    const target = await findEntryByReference(title);
    if (target) onOpenEntry(target.id, false);
    else onMissingLink(title);
  }

  const filed = tasks.filter(own);
  return <CellFrame kind="plan" state={state} toolbar={toolbar}
    collapsed={collapsed} onToggleCollapse={onToggleCollapse} preview={`计划 · ${steps.length} 个步骤`}
    dragging={dragging} dropPosition={dropPosition} onDragStart={onDragStart} onDragEnd={onDragEnd}
    output={persisted && <details className="j-OutputDetails text-sm">
      <summary className="cursor-pointer text-muted-foreground">本计划的任务（{filed.length}）</summary>
      {tasksError && <p role="alert" className="text-sm text-destructive">{tasksError}</p>}
      <TaskList tasks={filed} onNavigateEntry={onOpenEntry} onMissingLink={onMissingLink} />
    </details>}
    outputHidden={collapsed || editing || !persisted || (filed.length === 0 && !tasksError)}>
    {editing
      ? <PlanCellEditor initialPlan={plan} saving={docSaving} onCancel={onCancelEdit}
          onSave={async next => {
            const ok = await save(next);
            if (ok) onCancelEdit();
            return ok;
          }} />
      : <>
        {steps.length === 0 && !plan.notes.trim() && <p className="j-PlaceholderContent">空计划 cell，双击添加步骤</p>}
        {steps.length > 0 && <ul className="j-PlanSteps">{steps.map(step => {
          const ownTasks = tasks.filter(own);
          const status = stepStatus(step, ownTasks);
          const mark = status === "已完成" ? "☑" : status === "进行中" ? "◐" : "☐";
          const produced = persisted ? artifacts.filter(artifact => artifact.step_id === step.title) : [];
          return <li key={step.title} className="j-PlanStep text-sm">
            <div className="flex items-center gap-2">
              <span className="j-PlanStep-mark" data-status={status} aria-hidden="true">{mark}</span>
              <span className="min-w-0 flex-1">
                {partsOf(step).map((part, index) => part.target
                  ? <button key={index} type="button" className="text-primary underline-offset-2 hover:underline"
                      onClick={() => void openTarget(part.target!)}>{part.label}</button>
                  : <span key={index}>{part.text}</span>)}
              </span>
              <span className="j-PlanStep-status shrink-0 text-xs text-muted-foreground" data-status={status}>{status}</span>
              <Button variant="ghost" size="xs" disabled={!persisted} title={!persisted ? "先保存词条" : undefined}
                onClick={() => { setFiling(step); setSubmitError(""); setInstruction(""); }}>发任务</Button>
            </div>
            {produced.length > 0 && <div className="ml-6"><ArtifactList artifacts={produced} /></div>}
          </li>;
        })}</ul>}
        {plan.notes.trim() && <p className="mt-2 whitespace-pre-wrap text-sm text-muted-foreground">{plan.notes}</p>}
      </>}
    <TaskDialog open={Boolean(filing)} anchor={filing?.title ?? ""} saving={saving} submitError={submitError}
      instruction={instruction} onInstruction={setInstruction} onAnchor={value => { if (!value) setFiling(null); }}
      onSubmit={() => void submit()} />
  </CellFrame>;
}

function KindIcon({ kind }: { kind: string }) {
  switch (kind) {
    case "plan": return <ListChecks />;
    case "image": return <ImageIcon />;
    case "demo": return <Play />;
    case "quiz": return <FileQuestion />;
    case "agent": return <Bot />;
    default: return <Plus />;
  }
}

/**
 * The per-cell toolbar, where VS Code puts it: straddling the cell's top
 * edge at the right, shown when the cell is hovered, selected or focused.
 */
function CellToolbar({ kind, canEdit, canStore, onEdit, onMove, onStore, onDelete, onInsert }: {
  kind: string;
  canEdit: boolean;
  /** false when the cell is the only one in the flow. */
  canStore: boolean;
  onEdit: () => void;
  onMove: (direction: -1 | 1) => void;
  onStore: () => void;
  onDelete: () => void;
  onInsert: (kind: string) => void;
}) {
  const action = "j-cell-button";
  return <div role="toolbar" aria-label={`${cellKind(kind).label} cell 操作`} className="j-cell-toolbar">
    {canEdit && <Button variant="ghost" size="icon-xs" className={action} title="编辑" aria-label="编辑" onClick={onEdit}><Pencil /></Button>}
    <Button variant="ghost" size="icon-xs" className={action} title="上移" aria-label="上移" onClick={() => onMove(-1)}><ArrowUp /></Button>
    <Button variant="ghost" size="icon-xs" className={action} title="下移" aria-label="下移" onClick={() => onMove(1)}><ArrowDown /></Button>
    <Button variant="ghost" size="icon-xs" className={action} title="收纳：从正文移到收纳区" aria-label="收纳 cell" disabled={!canStore}
      onClick={onStore}><Archive /></Button>
    {INSERTABLE.map(candidate => <Button key={candidate.name} variant="ghost" size="icon-xs" className={action}
        title={`在下方插入${candidate.label}`} aria-label={`在下方插入${candidate.label}`}
        onClick={() => onInsert(candidate.name)}>
        <KindIcon kind={candidate.name} />
      </Button>)}
    <Button variant="ghost" size="icon-xs" className={action} title="删除 cell" aria-label="删除 cell" onClick={onDelete}><Trash2 /></Button>
  </div>;
}

/** Elements inside a cell that handle clicks themselves. */
const LIVE_ELEMENTS = "a, button, input, textarea, select, iframe, summary, [contenteditable], [data-wiki-visual-mount], .j-OutputArea";

/** Which mode a cell is in, as in VS Code: none, selected, or its editor focused. */
type CellState = "none" | "command" | "edit";

/** The first line of a Markdown cell: the one-line preview of a folded cell. */
function previewOf(markdown: string) {
  const first = markdown.split("\n").map(line => line.trim()).find(Boolean) ?? "";
  const text = first.replace(/^#{1,6}\s+/, "").replace(/\[\[([^|\]]+)(?:\|([^\]]+))?\]\]/g, "$1");
  return text.slice(0, 120) || "空 cell";
}

/**
 * A cell laid out like VS Code's notebook cell: a margin on the left holding
 * the fold chevron, a rounded card with a one-pixel outline for the body,
 * the cell's toolbar straddling the top edge, a language-style kind label in
 * the bottom-right corner, and — while the cell is selected — a short
 * accent-colored bar along the left edge.
 */
function CellFrame({ kind, state = "none", toolbar, output, outputHidden, collapsed, onToggleCollapse, preview, dragging, dropPosition, onDragStart, onDragEnd, children }: {
  kind: string;
  state?: CellState;
  toolbar: ReactNode;
  output?: ReactNode;
  outputHidden?: boolean;
  /** Folded: only the one-line preview is shown. */
  collapsed: boolean;
  onToggleCollapse: () => void;
  preview: string;
  dragging?: boolean;
  dropPosition?: "before" | "after" | null;
  onDragStart?: (event: ReactDragEvent<HTMLButtonElement>) => void;
  onDragEnd?: () => void;
  children: ReactNode;
}) {
  const FoldIcon = collapsed ? ChevronRight : ChevronDown;
  return <div data-cell-kind={kind} data-cell-state={state} data-cell-folded={collapsed ? "" : undefined}
      data-cell-dragging={dragging ? "" : undefined}
      data-cell-drop={dropPosition ?? undefined}
      className="j-Cell j-Notebook-cell group/cell">
    <div className="j-cell-margin">
      <button type="button" className="j-folding-indicator" aria-expanded={!collapsed}
        aria-label={collapsed ? "展开 cell" : "折叠 cell"} title={collapsed ? "展开 cell" : "折叠 cell"}
        onClick={onToggleCollapse}><FoldIcon /></button>
    </div>
    <button
      type="button"
      draggable={Boolean(onDragStart)}
      onDragStart={onDragStart}
      onDragEnd={onDragEnd}
      onClick={onToggleCollapse}
      aria-expanded={!collapsed}
      aria-label={collapsed ? "展开 cell，拖拽可调整顺序" : "折叠 cell，拖拽可调整顺序"}
      title={collapsed ? "点击展开 cell，拖拽调整顺序" : "点击折叠 cell，拖拽调整顺序"}
      className="j-cell-focus-indicator j-cell-focus-indicator-left"
    />
    <div className="j-cell-body">
      {toolbar}
      {collapsed
        ? <div className="j-cell-collapse-preview" onClick={onToggleCollapse}>{preview}</div>
        : <>
          {children}
          {!outputHidden && output && <div className="j-OutputArea">{output}</div>}
        </>}
      <span className="j-cell-kind-indicator">{kind === "md" ? "markdown" : kind}</span>
    </div>
  </div>;
}


/**
 * The body of an entry as an ordered list of cells, each edited on its own.
 * Order, moving, deletion and insertion are the same for every kind; a kind
 * only decides how its cell is shown and edited.
 */
export function CellDocument({ entry, onOpenEntry, onMissingLink, onTaskAnchor, onSaved }: {
  entry: WikiEntry;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
  onTaskAnchor: (quote: string) => void;
  /** Called after the cells were written, so the entry refetches its new body. */
  onSaved: () => void;
}) {
  const [doc, setDoc] = useState<WikiCells | null>(null);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  // The cell open in its inline editor, and the Markdown editor's draft.
  const [editing, setEditing] = useState<number | null>(null);
  const [draft, setDraft] = useState("");
  const [uploading, setUploading] = useState(false);
  const draftRef = useRef("");
  draftRef.current = draft;
  // The draft is also published for the rest of the workbench. The editor
  // reports once more while it is being torn down; that is not a draft.
  const editOpen = useRef(false);
  // What the server last returned, and whether a write is in flight. State
  // lags behind an awaited write, and uploads arrive from the editor's own
  // callbacks, so a placement reads these instead of the render it started in.
  const latest = useRef<{ mtime: number; cells: WikiCell[] } | null>(null);
  const writing = useRef(false);
  const editingIndex = useRef<number | null>(null);
  // Image cells placed by uploads while the current cell is being edited.
  const placedHere = useRef(new Set<string>());
  const editDraft = (text: string) => {
    if (!editOpen.current) return;
    setCellDraft(entry.id, text);
    setDraft(text);
  };
  const closeEdit = () => {
    editOpen.current = false;
    setCellDraft(entry.id, null);
    editingRef.current = null;
    editingIndex.current = null;
    setEditing(null);
  };
  // Keep the identity of the cell being edited across reloads.
  const editingRef = useRef<string | null>(null);
  const loadedFor = useRef<string | null>(null);
  // The selected cell; the one being edited has its editor focused.
  const [activeIndex, setActiveIndex] = useState<number | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const placeUploadRef = useRef<((meta: Upload) => Promise<boolean>) | null>(null);
  const uploads = useRef<{ queue: Upload[]; busy: boolean }>({ queue: [], busy: false });
  /** Uploads are placed one after another; a write in flight makes the next wait its turn. */
  async function addUploaded(meta: Upload) {
    const state = uploads.current;
    state.queue.push(meta);
    if (state.busy) return;
    state.busy = true;
    try {
      while (state.queue.length) {
        let placed = false;
        for (let attempt = 0; attempt < 50 && !placed; attempt++) {
          placed = (await placeUploadRef.current?.(state.queue[0])) ?? false;
          if (!placed) await new Promise(resolve => setTimeout(resolve, 100));
        }
        if (!placed) {
          toast.error(`图片「${state.queue[0].filename}」未能放入词条`);
          state.queue.length = 0;
        } else {
          state.queue.shift();
        }
      }
    } finally {
      state.busy = false;
    }
  }
  // VS Code clears the selection when the focus leaves the notebook. Focus
  // alone is not enough here: most of the page is not focusable, so clicking
  // the sidebar, the properties block or empty page space would keep the
  // cell selected. A pointer-down anywhere outside the notebook clears it too.
  useEffect(() => {
    if (activeIndex === null) return;
    const clearOutside = (event: PointerEvent) => {
      if (event.target instanceof Node && rootRef.current?.contains(event.target)) return;
      setActiveIndex(null);
    };
    document.addEventListener("pointerdown", clearOutside, true);
    return () => { document.removeEventListener("pointerdown", clearOutside, true); };
  }, [activeIndex]);
  // Folded cells, by id. View state only, like VS Code's per-editor folding.
  const [folded, setFolded] = useState<Set<string>>(() => new Set());
  const [draggingIndex, setDraggingIndex] = useState<number | null>(null);
  const [dropTarget, setDropTarget] = useState<{ index: number; position: "before" | "after" } | null>(null);
  const toggleFold = (key: string) => setFolded(current => {
    const next = new Set(current);
    if (next.has(key)) next.delete(key); else next.add(key);
    return next;
  });

  async function fetchCells() {
    const next = await getCells(entry.id);
    latest.current = { mtime: next.mtime, cells: next.cells };
    setDoc(next);
    setError("");
    // The cell being edited is tracked by id, so it survives a reload and closes if it was removed elsewhere.
    const at = editingRef.current === null ? -1 : shownOf(next).findIndex(cell => cell.id === editingRef.current);
    if (at < 0) editingRef.current = null;
    editingIndex.current = at < 0 ? null : at;
    setEditing(at < 0 ? null : at);
  }
  useEffect(() => {
    let cancelled = false;
    // Another entry: start empty. The same entry written again: keep what is
    // on screen, and the open editor with it, until the new cells arrive.
    if (loadedFor.current !== entry.id) {
      loadedFor.current = entry.id;
      latest.current = null;
      setDoc(null);
    }
    void fetchCells().catch((cause: unknown) => {
      if (!cancelled) setError(String(cause));
    });
    return () => { cancelled = true; };
    // `mtime` changes whenever the entry is written from anywhere.
  }, [entry.id, entry.mtime]);

  type Outgoing = { id?: string; kind: string; body: unknown; stored?: boolean };
  /** Write the whole document; `null` when it was refused or nothing changed. */
  async function write(next: Outgoing[]): Promise<WikiCells | null> {
    if (!latest.current || writing.current) return null;
    writing.current = true;
    setSaving(true);
    try {
      const saved = await putCells(entry.id, latest.current.mtime, next);
      latest.current = { mtime: saved.mtime, cells: saved.cells };
      setDoc(saved);
      syncEditing(saved);
      onSaved();
      return saved;
    } catch (cause) {
      toast.error((cause as Error).message);
      void fetchCells();
      return null;
    } finally {
      writing.current = false;
      setSaving(false);
    }
  }
  /** The editor stays on the cell it is editing, wherever that cell now sits. */
  function syncEditing(next: WikiCells) {
    if (!editOpen.current) return;
    // A cell that has no id yet keeps its place: what was written went after it.
    const flow = shownOf(next);
    const at = editingRef.current === null
      ? editingIndex.current ?? -1
      : flow.findIndex(cell => cell.id === editingRef.current);
    editingIndex.current = at < 0 ? null : at;
    setEditing(at < 0 ? null : at);
  }
  if (error) return <p role="alert" className="text-sm text-destructive">{error}</p>;
  if (!doc) return null;

  // Stored cells belong to the entry but are not part of its flow: they are
  // kept apart, listed at the end, and never sent in the middle of it.
  const shown = shownOf(doc);
  const storedCells = doc.cells.filter(cell => cell.stored);
  const compose = (flow: WikiCell[], stored: WikiCell[] = storedCells) =>
    write([...flow.map(outgoing), ...stored.map(outgoing)]);
  const update = (index: number, body: unknown) => compose(shown.map((cell, at) => at === index ? { ...cell, body } : cell));
  const move = (index: number, direction: -1 | 1) => {
    const to = index + direction;
    if (to < 0 || to >= shown.length) return;
    const next = [...shown];
    [next[index], next[to]] = [next[to], next[index]];
    void compose(next);
  };
  const reorder = (from: number, to: number) => {
    if (from === to || from < 0 || from >= shown.length || to < 0 || to > shown.length) return;
    const next = [...shown];
    const [moved] = next.splice(from, 1);
    const insertAt = from < to ? to - 1 : to;
    if (insertAt === from) return;
    next.splice(insertAt, 0, moved);
    void compose(next);
  };
  const remove = (index: number) => {
    if (shown.length === 1) { toast.error("正文至少保留一个 cell"); return; }
    if (editing === index) closeEdit();
    void compose(shown.filter((_, at) => at !== index));
  };
  const insert = (index: number, kind: string) => void compose([
    ...shown.slice(0, index + 1),
    { id: "", position: 0, kind, body: cellKind(kind).emptyBody() },
    ...shown.slice(index + 1),
  ]);
  /** Take the cell out of the flow and keep it with the entry. */
  const store = (index: number) => {
    if (shown.length === 1) { toast.error("正文至少保留一个 cell"); return; }
    if (editing === index) closeEdit();
    void compose(shown.filter((_, at) => at !== index), [...storedCells, { ...shown[index], stored: true }]);
  };
  /** Put a stored cell back, at the end of the flow. */
  const restore = (cell: WikiCell) => void compose([...shown, { ...cell, stored: false }], storedCells.filter(other => other.id !== cell.id));
  const discardStored = (cell: WikiCell) => void compose(shown, storedCells.filter(other => other.id !== cell.id));

  function startEdit(index: number) {
    const target = shown[index];
    if (!target) return;
    editingRef.current = target.id || null;
    editingIndex.current = index;
    placedHere.current = new Set();
    if (target.kind === "md") {
      editOpen.current = true;
      editDraft(String(target.body ?? ""));
    } else {
      editOpen.current = false;
      setCellDraft(entry.id, null);
    }
    setEditing(index);
  }
  async function commitEdit() {
    if (editing === null) return;
    const text = draft.trim();
    if (!text) { toast.error("cell 不能为空"); return; }
    if (await update(editing, draft)) {
      closeEdit();
    }
  }
  /** Shift+Enter: save the open Markdown cell, then select the cell below it, which stays out of its editor. */
  async function saveAndNext() {
    const open = editingIndex.current;
    if (open === null || !editOpen.current || writing.current || uploading) return;
    const text = draftRef.current.trim();
    if (!text) { toast.error("cell 不能为空"); return; }
    if (!(await update(open, draftRef.current))) return;
    closeEdit();
    // A cell written for the first time stays where it was written, so the next one is the cell below.
    if (open + 1 >= shown.length) { setActiveIndex(open); return; }
    setActiveIndex(open + 1);
    const below = shown[open + 1]?.id;
    if (below) rootRef.current?.querySelector(`[data-cell-id="${CSS.escape(below)}"]`)?.scrollIntoView({ block: "nearest" });
  }
  async function saveQuizzes(index: number, quizzes: Quiz[]): Promise<boolean> {
    const [first, ...rest] = quizzes;
    if (!first) return false;
    const next: WikiCell[] = [
      ...shown.slice(0, index),
      { ...shown[index], body: first },
      ...rest.map(quiz => ({ id: "", position: 0, kind: "quiz", body: quiz }) as WikiCell),
      ...shown.slice(index + 1),
    ];
    if (await compose(next)) {
      closeEdit();
      return true;
    }
    return false;
  }
  type Upload = { attachment_id?: string; id?: string; filename: string };
  /**
   * An image uploaded from the open cell becomes an image cell of its own,
   * right below it. The open cell is written as it stands, draft included,
   * and stays open.
   */
  async function placeUpload(meta: Upload): Promise<boolean> {
    const current = latest.current;
    if (!current) return false;
    const flow = shownOf({ id: entry.id, mtime: current.mtime, cells: current.cells });
    const attachment = meta.attachment_id ?? meta.id ?? "";
    const image = {
      id: "", position: 0, kind: "image",
      body: { entry_id: entry.id, attachment_id: attachment, filename: meta.filename },
    } as WikiCell;
    const stored = current.cells.filter(cell => cell.stored);
    const open = editingIndex.current;
    if (open === null || !editOpen.current) {
      return (await write([...flow, image, ...stored].map(outgoing))) !== null;
    }
    // The open cell is written as it stands, draft included. The image goes
    // right below it, after the ones uploaded before it in this editing.
    const withDraft = flow.map((cell, at) => at === open ? { ...cell, body: draftRef.current } : cell);
    let at = open + 1;
    while (at < withDraft.length && withDraft[at].kind === "image" && placedHere.current.has(withDraft[at].id)) at += 1;
    const saved = await write([...withDraft.slice(0, at), image, ...withDraft.slice(at), ...stored].map(outgoing));
    if (!saved) return false;
    const placedFlow = shownOf(saved);
    placedFlow.filter(cell => cell.kind === "image" && attachmentOf(cell)?.attachment_id === attachment)
      .forEach(cell => placedHere.current.add(cell.id));
    // A cell written for the first time gets its id with this save.
    if (!withDraft[open].id) editingRef.current = placedFlow[open].id;
    return true;
  }
  // `placeUpload` is bound to one render; uploads arrive from the editor's
  // own callbacks, so they are routed to the latest one and placed one at a
  // time: each placement writes the whole document.
  placeUploadRef.current = placeUpload;

  const deactivate = (event: ReactFocusEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setActiveIndex(null);
  };
  // A click between cells, on the notebook's own empty space, is not a click on a cell.
  const deactivateBetween = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (!(event.target instanceof Element) || !event.target.closest("[data-cell-kind]")) setActiveIndex(null);
  };
  return <div ref={rootRef} className="j-Notebook j-Notebook-viewport" aria-busy={saving}
    onBlur={deactivate} onMouseDown={deactivateBetween}>
    {shown.map((cell, index) => {
      const editingHere = editing === index;
      // The cell id keys the toolbar's cell-scoped actions, so a reload
      // while a cell is active keeps it active.
      const dataCellId = cell.id;
      const key = dataCellId || `new-${index}`;
      const state: CellState = editingHere ? "edit" : activeIndex === index ? "command" : "none";
      const activate = () => setActiveIndex(current => current === index ? current : index);
      const toolbar = <CellToolbar key={`toolbar-${cell.id || index}`} kind={cell.kind} canEdit={!editingHere}
        canStore={shown.length > 1}
        onEdit={() => startEdit(index)} onMove={direction => move(index, direction)}
        onStore={() => store(index)} onDelete={() => remove(index)} onInsert={kind => insert(index, kind)} />;
      const frame = {
        collapsed: folded.has(key) && !editingHere,
        onToggleCollapse: () => toggleFold(key),
        dragging: draggingIndex === index,
        dropPosition: dropTarget?.index === index ? dropTarget.position : null,
        onDragStart: (event: ReactDragEvent<HTMLButtonElement>) => {
          event.dataTransfer.effectAllowed = "move";
          event.dataTransfer.setData("text/plain", String(index));
          setDraggingIndex(index);
        },
        onDragEnd: () => {
          setDraggingIndex(null);
          setDropTarget(null);
        },
      };
      // Double-clicking any cell opens its inline editor, as in a notebook.
      const editOnDoubleClick = (event: ReactMouseEvent<HTMLDivElement>) => {
        if (editingHere || frame.collapsed) return;
        // Links, buttons and other live widgets keep their own double-clicks.
        if (event.target instanceof Element && event.target.closest(LIVE_ELEMENTS)) return;
        startEdit(index);
      };
      const owned = attachmentOf(cell);
      const quiz = quizOf(cell);
      const agent = agentOf(cell);
      const agentLabel = agent ? (leafName(agent.agent_path) || agent.agent_path || agent.agent_id) : "";
      const demoTitle = owned?.filename.replace(/\.tsx$/i, "") || "交互演示";
      return <div key={cell.id || `new-${index}`} data-cell-id={dataCellId} onFocus={activate} onMouseDown={activate}
        onDoubleClick={editOnDoubleClick}
        onDragOver={event => {
          if (draggingIndex === null || draggingIndex === index) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = "move";
          const rect = event.currentTarget.getBoundingClientRect();
          const position: "before" | "after" = event.clientY < rect.top + rect.height / 2 ? "before" : "after";
          setDropTarget(current => (current?.index === index && current.position === position ? current : { index, position }));
        }}
        onDrop={event => {
          if (draggingIndex === null) return;
          event.preventDefault();
          const rect = event.currentTarget.getBoundingClientRect();
          const position: "before" | "after" = event.clientY < rect.top + rect.height / 2 ? "before" : "after";
          const targetIndex = position === "before" ? index : index + 1;
          reorder(draggingIndex, targetIndex);
          setDraggingIndex(null);
          setDropTarget(null);
        }}>
        {cell.kind === "plan"
          ? <PlanCell entry={entry} cell={cell} editing={editingHere} saving={saving} onCancelEdit={closeEdit}
              save={async body => (await update(index, body)) !== null} onOpenEntry={onOpenEntry} onMissingLink={onMissingLink}
              toolbar={toolbar} state={state} {...frame} />
          : cell.kind === "agent"
            ? <CellFrame kind="agent" state={state} toolbar={toolbar} {...frame}
                preview={agentLabel ? `Agent · ${agentLabel}` : "空 Agent"}>
                <AgentCell
                  body={agent}
                  editing={editingHere}
                  saving={saving}
                  onStartEdit={() => startEdit(index)}
                  onCancelEdit={closeEdit}
                  onBind={async next => (await update(index, next)) !== null}
                />
              </CellFrame>
          : cell.kind === "quiz"
            ? <CellFrame kind="quiz" state={state} toolbar={toolbar} {...frame}
                preview={quiz ? previewOf(quiz.question ?? quiz.mainQuestion ?? quiz._id) : "空题目"}>
                {editingHere
                  ? <QuizCellEditor key={cell.id || `new-${index}`} initialQuiz={quiz} saving={saving} onCancel={closeEdit}
                      onSave={quizzes => saveQuizzes(index, quizzes)} />
                  : quiz
                    ? <QuizView key={cell.id} quiz={quiz} />
                    : <p className="j-PlaceholderContent">空题目 cell，双击粘贴或编辑 MedQuiz JSON</p>}
              </CellFrame>
          : cell.kind === "image"
            ? <CellFrame kind="image" state={state} toolbar={toolbar} {...frame}
                preview={owned?.filename || "空图片"}>
                {editingHere
                  ? <ImageCellEditor key={cell.id || `new-${index}`} entryId={entry.id} initialBody={owned} saving={saving}
                      onCancel={closeEdit}
                      onSave={async body => {
                        const ok = (await update(index, body)) !== null;
                        if (ok) closeEdit();
                        return ok;
                      }} />
                  : owned
                    ? <ImageCellView body={owned} />
                    : <p className="j-PlaceholderContent">空图片 cell，双击选择、拖拽或粘贴图片</p>}
              </CellFrame>
          : cell.kind === "demo"
            ? <CellFrame kind="demo" state={state} toolbar={toolbar} {...frame}
                preview={owned ? demoTitle : "空演示"}>
                {editingHere
                  ? <DemoCellEditor key={cell.id || `new-${index}`} entryId={entry.id}
                      attachmentId={owned?.attachment_id} initialFilename={owned?.filename} saving={saving}
                      onCancel={closeEdit}
                      onSave={async result => {
                        const attachmentId = result.attachment.attachment_id ?? result.attachment.id ?? "";
                        const ok = (await update(index, {
                          entry_id: entry.id,
                          attachment_id: attachmentId,
                          filename: result.attachment.filename,
                        })) !== null;
                        if (ok) closeEdit();
                        return ok;
                      }} />
                  : owned
                    ? <DemoAttachment key={`${owned.entry_id}/${owned.attachment_id}`}
                        reference={{ entryId: owned.entry_id, attachmentId: owned.attachment_id }}
                        title={demoTitle} onEdit={() => startEdit(index)} />
                    : <p className="j-PlaceholderContent">空演示 cell，双击编写 TSX 演示源码</p>}
              </CellFrame>
          : editingHere
            ? <CellFrame kind="md" state={state} toolbar={toolbar} {...frame} preview={previewOf(draft)}>
                <div className="flex min-h-64 flex-col">
                  <VditorEditor key={cell.id || `new-${index}`} entryId={entry.id} initialContent={draft}
                    getContent={() => draftRef.current} onChange={editDraft} onUploadsChange={setUploading}
                    onUploaded={meta => void addUploaded(meta)} onSaveNext={() => void saveAndNext()} />
                  <div className="flex justify-end gap-2 border-t px-3 py-2">
                    {/* Cancelling is allowed during an upload: the draft is dropped, markers included. */}
                    <Button size="sm" variant="ghost" disabled={saving}
                      onClick={closeEdit}>取消</Button>
                    <Button size="sm" title="Shift+Enter" disabled={saving || uploading || !draft.trim()} onClick={() => void commitEdit()}>保存 cell</Button>
                  </div>
                </div>
              </CellFrame>
            : <CellFrame kind="md" state={state} toolbar={toolbar} {...frame} preview={previewOf(String(cell.body ?? ""))}>
                {String(cell.body ?? "").trim()
                  ? <MarkdownBlock entry={entry} content={String(cell.body)} cacheKey={`${entry.id}:${cell.id || index}`}
                      onOpenEntry={onOpenEntry} onMissingLink={onMissingLink} onTaskAnchor={onTaskAnchor} />
                  : <p className="j-PlaceholderContent">空 cell</p>}
              </CellFrame>}
      </div>;
    })}
    {storedCells.length > 0 && <details className="j-StoredCells" aria-label="收纳的 cell">
      <summary>收纳的 cell({storedCells.length})</summary>
      <ul className="j-StoredCells-list">
        {storedCells.map(cell => {
          const owned = attachmentOf(cell);
          // What to call a stored cell: the file it owns, the first line of
          // its text, or its first step.
          const quiz = quizOf(cell);
          const agent = agentOf(cell);
          const name = owned?.filename
            ?? (cell.kind === "image" ? "空图片"
              : cell.kind === "demo" ? "空演示"
              : cell.kind === "quiz" ? (quiz ? previewOf(quiz.question ?? quiz.mainQuestion ?? quiz._id) : "空题目")
              : cell.kind === "agent" ? (agent ? (leafName(agent.agent_path) || agent.agent_path || agent.agent_id) : "空 Agent")
              : cell.kind === "plan" ? planOf(cell).steps[0]?.title ?? "空计划"
              : previewOf(String(cell.body ?? "")));
          return <li key={cell.id} data-stored-cell={cell.id}>
            <span className="j-cell-kind-label">{cellKind(cell.kind).label}</span>
            <span className="j-StoredCells-name" title={name}>{name}</span>
            <Button size="xs" variant="outline" disabled={saving} onClick={() => restore(cell)}>放入正文</Button>
            <Button size="icon-xs" variant="ghost" className="j-cell-button" aria-label="删除收纳的 cell" disabled={saving}
              onClick={() => discardStored(cell)}><Trash2 /></Button>
          </li>;
        })}
      </ul>
    </details>}
    <div className="j-Notebook-footer">
      <div role="toolbar" aria-label="添加 cell" className="j-toolbar">
        {INSERTABLE.map(kind => <Button key={kind.name} variant="ghost" size="sm" disabled={saving}
          title={`添加${kind.label} cell`}
          onClick={() => void compose([...shown, { id: "", position: 0, kind: kind.name, body: kind.emptyBody() }])}>
          <KindIcon kind={kind.name} />{kind.label}</Button>)}
      </div>
    </div>
  </div>;
}
