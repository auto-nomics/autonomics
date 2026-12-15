import {
  useEffect,
  useRef,
  useState,
  type ClipboardEvent as ReactClipboardEvent,
  type DragEvent as ReactDragEvent,
} from "react";
import {
  Bot,
  FileQuestion,
  FileText,
  FolderKanban,
  Image as ImageIcon,
  ListChecks,
  PenTool,
  Play,
  Plug,
  StickyNote,
  Upload,
} from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { gatewayRequest } from "@/gateway";
import { useContextBasket } from "@/features/context/context-basket";
import { leafName } from "@/features/agent";
import { extractWikiTargets, useWikiMarkdown } from "./markdown";
import { WikiVisualBlocks } from "./demo-blocks";
import { useWikiImages } from "./wiki-images";
import { attachCitationHoverCards } from "./citation-hover-card";
import { attachWikilinkHoverCards } from "./wikilink-hover-card";
import { attachSelectionSend } from "./selection-send";
import { openContentLink } from "./external-links";
import {
  ArtifactList,
  TaskDialog,
  TaskList,
  usePolled,
  useTasks,
  type Artifact,
  type Task,
} from "./task-board";
import {
  acpOf,
  agentOf,
  attachmentOf,
  groupOf,
  planOf,
  quizOf,
  type AttachmentBody,
  type PlanBody,
  type PlanStep,
} from "./cell-kinds";
import {
  attachmentRawUrl,
  findEntryByReference,
  uploadAttachment,
  type WikiCell,
} from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

export function KindIcon({ kind, className }: { kind: string; className?: string }) {
  switch (kind) {
    case "note":
      return <StickyNote className={className} />;
    case "group":
      return <FolderKanban className={className} />;
    case "plan":
      return <ListChecks className={className} />;
    case "image":
      return <ImageIcon className={className} />;
    case "demo":
      return <Play className={className} />;
    case "excalidraw":
      return <PenTool className={className} />;
    case "quiz":
      return <FileQuestion className={className} />;
    case "agent":
      return <Bot className={className} />;
    case "acp":
      return <Plug className={className} />;
    default:
      return <FileText className={className} />;
  }
}

export function previewOf(markdown: string, fallback = "空卡片"): string {
  const first =
    markdown
      .split("\n")
      .map((line) => line.trim())
      .find(Boolean) ?? "";
  const text = first
    .replace(/^#{1,6}\s+/, "")
    .replace(/\[\[([^|\]]+)(?:\|([^\]]+))?\]\]/g, "$1");
  return text.slice(0, 120) || fallback;
}

export function cellSummary(cell: WikiCell): string {
  const owned = attachmentOf(cell);
  if (owned) return owned.filename;
  if (cell.kind === "image") return "空图片";
  if (cell.kind === "demo") return "空演示";
  if (cell.kind === "excalidraw") return "空绘图";
  if (cell.kind === "group") return groupOf(cell).label || "未命名分组";
  if (cell.kind === "quiz") {
    const q = quizOf(cell);
    return q ? previewOf(q.question ?? q.mainQuestion ?? q._id, "题目") : "空题目";
  }
  if (cell.kind === "agent") {
    const a = agentOf(cell);
    return a ? `Agent · ${leafName(a.agent_path) || a.agent_path || a.agent_id}` : "空 Agent";
  }
  if (cell.kind === "acp") {
    const a = acpOf(cell);
    if (!a) return "空 ACP 会话";
    const name = a.title || a.session_id;
    return a.harness_name ? `ACP · ${a.harness_name} · ${name}` : `ACP · ${name}`;
  }
  if (cell.kind === "plan") {
    const p = planOf(cell);
    return p.steps[0]?.title ? `计划 · ${p.steps[0].title}` : `计划 · ${p.steps.length} 个步骤`;
  }
  if (cell.kind === "note") {
    return previewOf(String(cell.body ?? ""), "空批注");
  }
  return previewOf(String(cell.body ?? ""), "空 Markdown");
}

/** One Markdown / Note cell as rendered HTML with live wikilinks, citations, visual blocks & selection send. */
export function MarkdownBlock({
  entry,
  content,
  cacheKey,
  onOpenEntry,
  onMissingLink,
  onTaskAnchor,
}: {
  entry: WikiEntry;
  content: string;
  cacheKey: string;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
  onTaskAnchor: (quote: string) => void;
}) {
  const { t } = useTranslation("wiki");
  const containerRef = useRef<HTMLDivElement>(null);
  const html = useWikiMarkdown(content, cacheKey);
  const imagePreview = useWikiImages(containerRef, html, true);
  const [linkExists, setLinkExists] = useState<Record<string, boolean>>({});
  const basket = useContextBasket();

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
  }, [onOpenEntry, onMissingLink, t]);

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

  return (
    <>
      <div
        ref={containerRef}
        className="md wiki-md break-words text-sm"
        dangerouslySetInnerHTML={{ __html: html }}
      />
      <WikiVisualBlocks root={containerRef} />
      {imagePreview}
    </>
  );
}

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

function stepStatus(step: PlanStep, tasks: Task[]) {
  const own = tasks.filter((task) => task.step_id === step.title);
  if (!own.length) return "未发起";
  if (own.every((task) => task.status === "completed")) return "已完成";
  return own.some((task) => task.status === "claimed") ? "进行中" : "待认领";
}

export function PlanCellEditor({
  initialPlan,
  saving,
  onCancel,
  onSave,
}: {
  initialPlan: PlanBody;
  saving?: boolean;
  onCancel: () => void;
  onSave: (body: PlanBody) => Promise<boolean>;
}) {
  const [steps, setSteps] = useState<string[]>(() => initialPlan.steps.map((step) => step.title));
  const [newStep, setNewStep] = useState("");
  const [notes, setNotes] = useState(() => initialPlan.notes);
  const [error, setError] = useState("");

  function appendStep() {
    const title = newStep.trim();
    if (!title) return;
    if (steps.some((step) => step.trim() === title)) {
      setError(`步骤「${title}」已存在`);
      return;
    }
    setSteps((current) => [...current, title]);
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
    if (await onSave({ steps: cleaned.map((title) => ({ title, targets: [] })), notes: notes.trim() })) {
      setNewStep("");
    }
  }

  return (
    <div className="flex flex-col gap-2 text-sm">
      {steps.length > 0 && (
        <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
          {steps.map((title, at) => (
            <li key={at} className="flex items-center gap-2">
              <input
                aria-label={`步骤 ${at + 1}`}
                className="flex-1 rounded border bg-background px-2 py-1 text-sm"
                value={title}
                onChange={(event) => {
                  const value = event.target.value;
                  setSteps((current) => current.map((item, idx) => (idx === at ? value : item)));
                  setError("");
                }}
              />
              <Button
                type="button"
                variant="ghost"
                size="xs"
                aria-label={`删除步骤 ${title}`}
                onClick={() => {
                  setSteps((current) => current.filter((_, idx) => idx !== at));
                  setError("");
                }}
              >
                删除
              </Button>
            </li>
          ))}
        </ul>
      )}
      <form
        className="flex gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          appendStep();
        }}
      >
        <input
          aria-label="新步骤"
          autoFocus
          className="flex-1 rounded border bg-background px-2 py-1 text-sm"
          value={newStep}
          onChange={(event) => {
            setNewStep(event.target.value);
            setError("");
          }}
          placeholder="添加步骤，可写 [[词条名]]"
        />
        <Button type="submit" variant="outline" size="sm" disabled={!newStep.trim()}>
          添加步骤
        </Button>
      </form>
      <textarea
        aria-label="计划备注"
        rows={2}
        value={notes}
        placeholder="可选备注…"
        onChange={(event) => setNotes(event.target.value)}
        className="w-full rounded border bg-background px-2 py-1 text-sm"
      />
      {error && (
        <p role="alert" className="m-0 text-xs text-destructive">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2 border-t pt-2">
        <Button type="button" size="sm" variant="ghost" disabled={saving} onClick={onCancel}>
          取消
        </Button>
        <Button type="button" size="sm" disabled={saving} onClick={() => void commit()}>
          保存 cell
        </Button>
      </div>
    </div>
  );
}

export function PlanCellContent({
  entry,
  cell,
  editing,
  saving: docSaving,
  onCancelEdit,
  save,
  onOpenEntry,
  onMissingLink,
}: {
  entry: WikiEntry;
  cell: WikiCell;
  editing: boolean;
  saving: boolean;
  onCancelEdit: () => void;
  save: (body: PlanBody) => Promise<boolean>;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (title: string) => void;
}) {
  const plan = planOf(cell);
  const steps = plan.steps;
  const [filing, setFiling] = useState<PlanStep | null>(null);
  const [instruction, setInstruction] = useState("");
  const [submitError, setSubmitError] = useState("");
  const [saving, setSaving] = useState(false);
  const persisted = cell.id !== "";
  const { tasks, error: tasksError } = useTasks(persisted ? `?cell_id=${encodeURIComponent(cell.id)}` : "");
  const completedKey = tasks.filter((task) => task.status === "completed").length;
  const { items: artifacts } = usePolled<Artifact>(
    persisted ? `/wiki/artifacts?cell_id=${encodeURIComponent(cell.id)}` : "/wiki/artifacts",
    (response) => response.artifacts ?? [],
    completedKey,
  );
  const own = (task: Task) => persisted && task.cell_id === cell.id;

  async function submit() {
    if (!filing) return;
    setSaving(true);
    setSubmitError("");
    try {
      const target = filing.targets[0] ? await findEntryByReference(filing.targets[0]) : undefined;
      const taskEntry = target ?? entry;
      await gatewayRequest("POST", "/wiki/tasks", {
        entry_id: taskEntry.id,
        entry_mtime: taskEntry.mtime,
        quote: filing.title,
        instruction,
        step_id: filing.title,
        cell_id: cell.id,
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

  if (editing) {
    return (
      <PlanCellEditor
        initialPlan={plan}
        saving={docSaving}
        onCancel={onCancelEdit}
        onSave={async (next) => {
          const ok = await save(next);
          if (ok) onCancelEdit();
          return ok;
        }}
      />
    );
  }

  return (
    <div className="flex flex-col gap-2">
      {steps.length === 0 && !plan.notes.trim() && (
        <p className="m-0 text-sm text-muted-foreground">空计划卡片，双击添加步骤</p>
      )}
      {steps.length > 0 && (
        <ul className="j-PlanSteps">
          {steps.map((step) => {
            const ownTasks = tasks.filter(own);
            const status = stepStatus(step, ownTasks);
            const mark = status === "已完成" ? "☑" : status === "进行中" ? "◐" : "☐";
            const produced = persisted ? artifacts.filter((artifact) => artifact.step_id === step.title) : [];
            return (
              <li key={step.title} className="j-PlanStep text-sm">
                <div className="flex items-center gap-2">
                  <span className="j-PlanStep-mark" data-status={status} aria-hidden="true">
                    {mark}
                  </span>
                  <span className="min-w-0 flex-1">
                    {partsOf(step).map((part, index) =>
                      part.target ? (
                        <button
                          key={index}
                          type="button"
                          className="text-primary underline-offset-2 hover:underline"
                          onClick={() => void openTarget(part.target!)}
                        >
                          {part.label}
                        </button>
                      ) : (
                        <span key={index}>{part.text}</span>
                      ),
                    )}
                  </span>
                  <span className="j-PlanStep-status shrink-0 text-xs text-muted-foreground" data-status={status}>
                    {status}
                  </span>
                  <Button
                    variant="ghost"
                    size="xs"
                    disabled={!persisted}
                    title={!persisted ? "先保存词条" : undefined}
                    onClick={() => {
                      setFiling(step);
                      setSubmitError("");
                      setInstruction("");
                    }}
                  >
                    发任务
                  </Button>
                </div>
                {produced.length > 0 && (
                  <div className="ml-6">
                    <ArtifactList artifacts={produced} />
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {plan.notes.trim() && <p className="m-0 whitespace-pre-wrap text-sm text-muted-foreground">{plan.notes}</p>}
      {persisted && (filed.length > 0 || tasksError) && (
        <div className="j-OutputArea">
          <details className="j-OutputDetails text-sm">
            <summary className="cursor-pointer text-muted-foreground">本计划的任务（{filed.length}）</summary>
            {tasksError && (
              <p role="alert" className="text-sm text-destructive">
                {tasksError}
              </p>
            )}
            <TaskList tasks={filed} onNavigateEntry={onOpenEntry} onMissingLink={onMissingLink} />
          </details>
        </div>
      )}
      <TaskDialog
        open={Boolean(filing)}
        anchor={filing?.title ?? ""}
        saving={saving}
        submitError={submitError}
        instruction={instruction}
        onInstruction={setInstruction}
        onAnchor={(value) => {
          if (!value) setFiling(null);
        }}
        onSubmit={() => void submit()}
      />
    </div>
  );
}

export function ImageCellView({ body }: { body: AttachmentBody }) {
  const ref = useRef<HTMLDivElement>(null);
  useWikiImages(ref, `${body.entry_id}/${body.attachment_id}`, false);
  return (
    <div ref={ref} className="flex h-full w-full items-center justify-center overflow-hidden">
      <img
        draggable={false}
        data-wiki-entry={body.entry_id}
        data-wiki-attachment={body.attachment_id}
        src={"__TAURI_INTERNALS__" in window ? undefined : attachmentRawUrl(body.entry_id, body.attachment_id)}
        alt={body.filename}
        className="h-auto max-h-full w-full rounded object-contain select-none"
      />
    </div>
  );
}

export function ImageCellEditor({
  entryId,
  initialBody,
  saving,
  onCancel,
  onSave,
}: {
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
  useEffect(() => {
    editorRef.current?.focus();
  }, []);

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
    const imageItem = items.find((item) => item.type.startsWith("image/"));
    const file =
      imageItem?.getAsFile() ??
      Array.from(event.clipboardData?.files ?? []).find((candidate) => candidate.type.startsWith("image/"));
    if (!file) return;
    event.preventDefault();
    void handleFile(file);
  }

  async function commit() {
    if (!body?.attachment_id) return;
    await onSave({ ...body, filename: filename.trim() || body.filename });
  }

  const busy = uploading || Boolean(saving);
  return (
    <div ref={editorRef} className="flex flex-col gap-3 text-sm outline-none" tabIndex={-1} onPaste={onPaste}>
      <input
        ref={fileInput}
        type="file"
        accept="image/*"
        className="hidden"
        aria-label="上传图片"
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = "";
          if (file) void handleFile(file);
        }}
      />
      <div
        onDragOver={(event) => {
          event.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={onDrop}
        className={`flex flex-col items-center justify-center gap-2 rounded-md border border-dashed p-4 text-center transition-colors ${
          dragging ? "border-primary bg-primary/5" : "border-border"
        }`}
      >
        {body?.attachment_id && (
          <div ref={previewRef} className="max-w-full">
            <img
              data-wiki-entry={body.entry_id}
              data-wiki-attachment={body.attachment_id}
              src={"__TAURI_INTERNALS__" in window ? undefined : attachmentRawUrl(body.entry_id, body.attachment_id)}
              alt={filename || body.filename}
              className="max-h-56 max-w-full rounded object-contain"
            />
          </div>
        )}
        <p className="m-0 text-xs text-muted-foreground">
          {uploading
            ? "上传中…"
            : body?.attachment_id
              ? "拖拽、粘贴或点击更换图片"
              : "拖拽、粘贴图片到此处，或点击选择本地图片"}
        </p>
        <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => fileInput.current?.click()}>
          <Upload />
          {body?.attachment_id ? "更换图片" : "选择图片"}
        </Button>
      </div>
      {body?.attachment_id && (
        <label className="grid gap-1 text-xs font-medium">
          图片名称
          <input
            aria-label="图片名称"
            className="rounded border bg-background px-2 py-1 text-sm font-normal"
            value={filename}
            onChange={(event) => setFilename(event.target.value)}
          />
        </label>
      )}
      {error && (
        <p role="alert" className="m-0 text-xs text-destructive">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2 border-t pt-2">
        <Button type="button" size="sm" variant="ghost" disabled={saving} onClick={onCancel}>
          取消
        </Button>
        <Button type="button" size="sm" disabled={busy || !body?.attachment_id} onClick={() => void commit()}>
          保存 cell
        </Button>
      </div>
    </div>
  );
}
