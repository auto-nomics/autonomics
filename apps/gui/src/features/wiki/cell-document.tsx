import { useEffect, useRef, useState, type FocusEvent as ReactFocusEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { ArrowDown, ArrowUp, ChevronDown, ChevronRight, ListChecks, Pencil, Plus, Trash2 } from "lucide-react";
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
import { CELL_KINDS, cellKind, planOf, type PlanBody, type PlanStep } from "./cell-kinds";
import { findEntryByReference, getCells, putCells, type WikiCell, type WikiCells } from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

/** The body to send back for a cell; the placeholder cell of an entry without cells has no id yet. */
const outgoing = (cell: WikiCell) => ({ id: cell.id || undefined, kind: cell.kind, body: cell.body });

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

/** A plan cell: a checklist of steps. Each step files its task on the entry it links to. */
function PlanCell({ entry, cell, save, onOpenEntry, onMissingLink, toolbar, state, collapsed, onToggleCollapse }: {
  entry: WikiEntry;
  cell: WikiCell;
  save: (body: PlanBody) => Promise<boolean>;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (title: string) => void;
  toolbar: ReactNode;
  state: CellState;
  collapsed: boolean;
  onToggleCollapse: () => void;
}) {
  const plan = planOf(cell);
  const steps = plan.steps;
  const [newStep, setNewStep] = useState("");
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

  async function addStep() {
    const title = newStep.trim();
    if (!title || steps.some(step => step.title === title)) return;
    if (await save({ ...plan, steps: [...steps, { title, targets: [] }] })) setNewStep("");
  }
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
    output={persisted && <details className="j-OutputDetails text-sm">
      <summary className="cursor-pointer text-muted-foreground">本计划的任务（{filed.length}）</summary>
      {tasksError && <p role="alert" className="text-sm text-destructive">{tasksError}</p>}
      <TaskList tasks={filed} onNavigateEntry={onOpenEntry} onMissingLink={onMissingLink} />
    </details>}
    outputHidden={collapsed || !persisted || (filed.length === 0 && !tasksError)}>
    {steps.length === 0 && <p className="j-PlaceholderContent">尚无步骤。在下面添加一步，可写 [[词条名]] 指向目标词条。</p>}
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
          <Button variant="ghost" size="xs" aria-label={`删除步骤 ${step.title}`}
            onClick={() => void save({ ...plan, steps: steps.filter(other => other.title !== step.title) })}>删除</Button>
        </div>
        {produced.length > 0 && <div className="ml-6"><ArtifactList artifacts={produced} /></div>}
      </li>;
    })}</ul>}
    <form className="flex gap-2 border-t pt-2" onSubmit={event => { event.preventDefault(); void addStep(); }}>
      <input aria-label="新步骤" className="flex-1 rounded border bg-background px-2 py-1 text-sm" value={newStep}
        onChange={event => setNewStep(event.target.value)} placeholder="添加步骤，可写 [[词条名]]" />
      <Button type="submit" variant="outline" size="sm" disabled={!newStep.trim()}>添加步骤</Button>
    </form>
    <TaskDialog open={Boolean(filing)} anchor={filing?.title ?? ""} saving={saving} submitError={submitError}
      instruction={instruction} onInstruction={setInstruction} onAnchor={value => { if (!value) setFiling(null); }}
      onSubmit={() => void submit()} />
  </CellFrame>;
}

/**
 * The per-cell toolbar, where VS Code puts it: straddling the cell's top
 * edge at the right, shown when the cell is hovered, selected or focused.
 */
function CellToolbar({ kind, canEdit, onEdit, onMove, onDelete, onInsert }: {
  kind: string;
  canEdit: boolean;
  onEdit: () => void;
  onMove: (direction: -1 | 1) => void;
  onDelete: () => void;
  onInsert: (kind: string) => void;
}) {
  const action = "j-cell-button";
  return <div role="toolbar" aria-label={`${cellKind(kind).label} cell 操作`} className="j-cell-toolbar">
    {canEdit && <Button variant="ghost" size="icon-xs" className={action} title="编辑" aria-label="编辑" onClick={onEdit}><Pencil /></Button>}
    <Button variant="ghost" size="icon-xs" className={action} title="上移" aria-label="上移" onClick={() => onMove(-1)}><ArrowUp /></Button>
    <Button variant="ghost" size="icon-xs" className={action} title="下移" aria-label="下移" onClick={() => onMove(1)}><ArrowDown /></Button>
    {CELL_KINDS.map(candidate => <Button key={candidate.name} variant="ghost" size="icon-xs" className={action}
        title={`在下方插入${candidate.label}`} aria-label={`在下方插入${candidate.label}`}
        onClick={() => onInsert(candidate.name)}>
        {candidate.name === "plan" ? <ListChecks /> : <Plus />}
      </Button>)}
    <Button variant="ghost" size="icon-xs" className={action} title="删除 cell" aria-label="删除 cell" onClick={onDelete}><Trash2 /></Button>
  </div>;
}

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
function CellFrame({ kind, state = "none", toolbar, output, outputHidden, collapsed, onToggleCollapse, preview, children }: {
  kind: string;
  state?: CellState;
  toolbar: ReactNode;
  output?: ReactNode;
  outputHidden?: boolean;
  /** Folded: only the one-line preview is shown. */
  collapsed: boolean;
  onToggleCollapse: () => void;
  preview: string;
  children: ReactNode;
}) {
  const FoldIcon = collapsed ? ChevronRight : ChevronDown;
  return <div data-cell-kind={kind} data-cell-state={state} data-cell-folded={collapsed ? "" : undefined}
      className="j-Cell j-Notebook-cell group/cell">
    <div className="j-cell-margin">
      <button type="button" className="j-folding-indicator" aria-expanded={!collapsed}
        aria-label={collapsed ? "展开 cell" : "折叠 cell"} title={collapsed ? "展开 cell" : "折叠 cell"}
        onClick={onToggleCollapse}><FoldIcon /></button>
    </div>
    <div className="j-cell-focus-indicator j-cell-focus-indicator-left" aria-hidden="true" />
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
  // The Markdown cell open in the editor, and its draft.
  const [editing, setEditing] = useState<number | null>(null);
  const [draft, setDraft] = useState("");
  const [uploading, setUploading] = useState(false);
  const draftRef = useRef("");
  draftRef.current = draft;
  // The draft is also published for the rest of the workbench. The editor
  // reports once more while it is being torn down; that is not a draft.
  const editOpen = useRef(false);
  const editDraft = (text: string) => {
    if (!editOpen.current) return;
    setCellDraft(entry.id, text);
    setDraft(text);
  };
  const closeEdit = () => {
    editOpen.current = false;
    setCellDraft(entry.id, null);
    editingRef.current = null;
    setEditing(null);
  };
  // Keep the identity of the cell being edited across reloads.
  const editingRef = useRef<string | null>(null);
  // The selected cell; the one being edited has its editor focused.
  const [activeIndex, setActiveIndex] = useState<number | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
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
  const toggleFold = (key: string) => setFolded(current => {
    const next = new Set(current);
    if (next.has(key)) next.delete(key); else next.add(key);
    return next;
  });

  async function fetchCells() {
    const next = await getCells(entry.id);
    setDoc(next);
    setError("");
    // The cell being edited is tracked by id, so it survives a reload and closes if it was removed elsewhere.
    const at = editingRef.current === null ? -1 : next.cells.findIndex(cell => cell.id === editingRef.current);
    if (at < 0) editingRef.current = null;
    setEditing(at < 0 ? null : at);
  }
  useEffect(() => {
    let cancelled = false;
    setDoc(null);
    void fetchCells().catch((cause: unknown) => {
      if (!cancelled) setError(String(cause));
    });
    return () => { cancelled = true; };
    // `mtime` changes whenever the entry is written from anywhere.
  }, [entry.id, entry.mtime]);

  async function save(next: { id?: string; kind: string; body: unknown }[]) {
    if (!doc || saving) return false;
    setSaving(true);
    try {
      const saved = await putCells(entry.id, doc.mtime, next);
      setDoc(saved);
      onSaved();
      return true;
    } catch (cause) {
      toast.error((cause as Error).message);
      void fetchCells();
      return false;
    } finally {
      setSaving(false);
    }
  }
  const update = (index: number, body: unknown) => save(doc!.cells.map((cell, at) => at === index ? { ...outgoing(cell), body } : outgoing(cell)));
  const move = (index: number, direction: -1 | 1) => {
    const to = index + direction;
    if (to < 0 || to >= doc!.cells.length) return;
    const next = [...doc!.cells];
    [next[index], next[to]] = [next[to], next[index]];
    void save(next.map(outgoing));
  };
  const remove = (index: number) => {
    if (doc!.cells.length === 1) { toast.error("词条至少保留一个 cell"); return; }
    void save(doc!.cells.filter((_, at) => at !== index).map(outgoing));
  };
  const insert = (index: number, kind: string) => void save([
    ...doc!.cells.slice(0, index + 1).map(outgoing),
    { kind, body: cellKind(kind).emptyBody() },
    ...doc!.cells.slice(index + 1).map(outgoing),
  ]);

  function startEdit(index: number) {
    editingRef.current = doc!.cells[index].id || null;
    editOpen.current = true;
    editDraft(String(doc!.cells[index].body ?? ""));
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

  if (error) return <p role="alert" className="text-sm text-destructive">{error}</p>;
  if (!doc) return null;
  const deactivate = (event: ReactFocusEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setActiveIndex(null);
  };
  // A click between cells, on the notebook's own empty space, is not a click on a cell.
  const deactivateBetween = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (!(event.target instanceof Element) || !event.target.closest("[data-cell-kind]")) setActiveIndex(null);
  };
  return <div ref={rootRef} className="j-Notebook j-Notebook-viewport" aria-busy={saving}
    onBlur={deactivate} onMouseDown={deactivateBetween}>
    {doc.cells.map((cell, index) => {
      const editingHere = editing === index;
      // The cell id keys the toolbar's cell-scoped actions, so a reload
      // while a cell is active keeps it active.
      const dataCellId = cell.id;
      const key = dataCellId || `new-${index}`;
      const state: CellState = editingHere ? "edit" : activeIndex === index ? "command" : "none";
      const activate = () => setActiveIndex(current => current === index ? current : index);
      const toolbar = <CellToolbar key={`toolbar-${cell.id || index}`} kind={cell.kind} canEdit={cell.kind === "md" && !editingHere}
        onEdit={() => { startEdit(index); }} onMove={direction => move(index, direction)}
        onDelete={() => remove(index)} onInsert={kind => insert(index, kind)} />;
      const frame = { collapsed: folded.has(key) && !editingHere, onToggleCollapse: () => toggleFold(key) };
      return <div key={cell.id || `new-${index}`} data-cell-id={dataCellId} onFocus={activate} onMouseDown={activate}>
        {cell.kind === "plan"
          ? <PlanCell entry={entry} cell={cell} save={body => update(index, body)} onOpenEntry={onOpenEntry} onMissingLink={onMissingLink}
              toolbar={toolbar} state={state} {...frame} />
          : editingHere
            ? <CellFrame kind="md" state={state} toolbar={toolbar} {...frame} preview={previewOf(draft)}>
                <div className="flex min-h-64 flex-col">
                  <VditorEditor key={cell.id || `new-${index}`} entryId={entry.id} initialContent={draft}
                    getContent={() => draftRef.current} onChange={editDraft} onUploadsChange={setUploading} />
                  <div className="flex justify-end gap-2 border-t px-3 py-2">
                    {/* Cancelling is allowed during an upload: the draft is dropped, markers included. */}
                    <Button size="sm" variant="ghost" disabled={saving}
                      onClick={closeEdit}>取消</Button>
                    <Button size="sm" disabled={saving || uploading || !draft.trim()} onClick={() => void commitEdit()}>保存 cell</Button>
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
    <div className="j-Notebook-footer">
      <div role="toolbar" aria-label="添加 cell" className="j-toolbar">
        {CELL_KINDS.map(kind => <Button key={kind.name} variant="ghost" size="sm" disabled={saving}
          onClick={() => void save([...doc.cells.map(outgoing), { kind: kind.name, body: kind.emptyBody() }])}>
          {kind.name === "plan" ? <ListChecks /> : <Plus />}{kind.label}</Button>)}
      </div>
    </div>
  </div>;
}
