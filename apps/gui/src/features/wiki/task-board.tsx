import { useEffect, useRef, useState } from "react";
import {
  Bot,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Clock,
  Copy,
  FileText,
  ListChecks,
  Loader2,
  Quote,
} from "lucide-react";
import { toast } from "sonner";
import { gatewayRequest } from "@/gateway";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { TaskMarkdown } from "./task-markdown";
import { findEntryByReference, formatTime } from "./wiki-api";

export type Task = {
  id: string;
  entry_id: string;
  entry_mtime: number;
  quote: string;
  instruction: string;
  status: "pending" | "claimed" | "completed";
  claimant: string | null;
  result: string | null;
  completed_at?: number | null;
  /** Step title inside the plan cell named by `cell_id`. */
  step_id?: string | null;
  cell_id?: string | null;
  run_id?: string | null;
};

export type Artifact = {
  id: string;
  entry_id: string;
  cell_id: string | null;
  step_id: string | null;
  kind: string;
  label: string;
  uri: string | null;
  run_id: string | null;
  agent: string;
  superseded_by: string | null;
  created_at: number;
};

const KIND_LABELS: Record<string, string> = { file: "文件", flow_run: "流程运行", entry: "词条" };

const STATUS_META = {
  pending: { label: "待认领", Icon: Clock, spin: false },
  claimed: { label: "处理中", Icon: Loader2, spin: true },
  completed: { label: "已完成", Icon: CheckCircle2, spin: false },
} as const;

function shortAgentName(claimant: string): string {
  const parts = claimant.split("/").filter(Boolean);
  return parts.at(-1) ?? claimant;
}

function isLongQuote(quote: string): boolean {
  const trimmed = quote.trim();
  if (trimmed.length > 140) return true;
  const lines = trimmed.split(/\r?\n/);
  return lines.length > 4 || lines.filter((line) => line.trim().length > 0).length > 3;
}

function compactQuotePreview(quote: string): string {
  return quote
    .trim()
    .split(/\r?\n+/)
    .map((line) => line.trim())
    .filter(Boolean)
    .join(" · ");
}

/** Reload `path` every five seconds and whenever `revision` changes. */
export function usePolled<T>(path: string, pick: (response: any) => T[], revision = 0) {
  const [items, setItems] = useState<T[]>([]);
  const [error, setError] = useState("");
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const next = pick(await gatewayRequest("GET", path));
        if (!stopped) { setItems(next); setError(""); }
      } catch (cause) {
        if (!stopped) setError(String(cause));
      } finally {
        if (!stopped) timer = setTimeout(refresh, 5000);
      }
    }
    void refresh();
    return () => { stopped = true; clearTimeout(timer); };
  }, [path, revision]);
  return { items, error };
}

export function useTasks(query: string, revision = 0) {
  const { items, error } = usePolled<Task>(`/wiki/tasks${query}`, response => response.tasks ?? [], revision);
  return { tasks: items, error };
}

export function ArtifactList({ artifacts }: { artifacts: Artifact[] }) {
  return artifacts.length ? <ul className="space-y-1.5">{artifacts.map(artifact => <li key={artifact.id}
      className="space-y-1 rounded-lg border bg-card/60 px-3 py-2 text-sm">
    <div className="flex items-center justify-between gap-2">
      <span className="min-w-0 flex-1 truncate font-medium text-foreground">{artifact.label}</span>
      <Badge variant="secondary" className="h-4.5 shrink-0 px-1.5 text-[11px] font-normal">
        {KIND_LABELS[artifact.kind] ?? artifact.kind}
      </Badge>
      {artifact.superseded_by && <Badge variant="outline" className="h-4.5 shrink-0 px-1.5 text-[11px] font-normal text-muted-foreground">
        已被重跑取代
      </Badge>}
    </div>
    {artifact.uri && <p className="break-all font-mono text-xs text-muted-foreground">{artifact.uri}</p>}
    {artifact.run_id && <p className="break-all text-xs text-muted-foreground">运行 {artifact.run_id}</p>}
  </li>)}</ul> : null;
}

function TaskQuote({ quote }: { quote: string }) {
  const [expanded, setExpanded] = useState(false);
  const trimmed = quote.trim();
  if (!trimmed) return null;
  const collapsible = isLongQuote(trimmed);

  return (
    <div className="wiki-task-quote">
      <div className="flex items-start gap-2">
        <Quote className="mt-0.5 size-3.5 shrink-0 text-muted-foreground/70" aria-hidden="true" />
        <div className="min-w-0 flex-1">
          {collapsible && !expanded ? (
            <blockquote className="line-clamp-2 break-words text-xs leading-relaxed text-muted-foreground">
              {compactQuotePreview(trimmed)}
            </blockquote>
          ) : (
            <blockquote
              className={
                collapsible
                  ? "max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-relaxed text-muted-foreground"
                  : "whitespace-pre-wrap break-words text-xs leading-relaxed text-muted-foreground"
              }
            >
              {trimmed}
            </blockquote>
          )}
          {collapsible && (
            <button
              type="button"
              className="mt-1 inline-flex items-center gap-0.5 text-[11px] text-muted-foreground transition-colors hover:text-foreground"
              onClick={() => setExpanded((value) => !value)}
            >
              {expanded ? (
                <>
                  <ChevronUp className="size-3" />
                  收起引用
                </>
              ) : (
                <>
                  <ChevronDown className="size-3" />
                  展开引用
                </>
              )}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function TaskStepReference({
  stepId,
  onNavigateEntry,
  onMissingLink,
}: {
  stepId: string;
  onNavigateEntry?: (id: string, newTab: boolean) => void;
  onMissingLink?: (target: string) => void;
}) {
  const parts: { text: string; target?: string; label: string }[] = [];
  let cursor = 0;
  for (const match of stepId.matchAll(/\[\[([^|\]]+)(?:\|([^\]]+))?\]\]/g)) {
    if (match.index > cursor) parts.push({ text: stepId.slice(cursor, match.index), label: "" });
    parts.push({ text: "", target: match[1].trim(), label: (match[2] ?? match[1]).trim() });
    cursor = match.index + match[0].length;
  }
  if (cursor < stepId.length) parts.push({ text: stepId.slice(cursor), label: "" });

  async function openTarget(target: string, newTab: boolean) {
    if (!onNavigateEntry) return;
    try {
      const found = await findEntryByReference(target);
      if (found) onNavigateEntry(found.id, newTab);
      else if (onMissingLink) onMissingLink(target);
      else toast.info(`词条「${target}」尚未创建`);
    } catch (error) {
      toast.error((error as Error).message);
    }
  }

  return (
    <p className="flex flex-wrap items-center gap-1 text-xs text-muted-foreground">
      <ListChecks className="size-3.5 shrink-0" aria-hidden="true" />
      <span>计划步骤：</span>
      <span className="break-words">
        {parts.map((part, index) =>
          part.target && onNavigateEntry ? (
            <button
              key={index}
              type="button"
              className="md-wikilink inline"
              onClick={(event) => void openTarget(part.target!, event.ctrlKey || event.metaKey)}
            >
              {part.label}
            </button>
          ) : (
            <span key={index}>{part.target ? part.label : part.text}</span>
          ),
        )}
      </span>
    </p>
  );
}

function TaskResult({
  result,
  entryId,
  compact,
  onNavigateEntry,
  onMissingLink,
}: {
  result: string;
  entryId: string;
  compact?: boolean;
  onNavigateEntry?: (id: string, newTab: boolean) => void;
  onMissingLink?: (target: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [overflows, setOverflows] = useState(false);
  const [copied, setCopied] = useState(false);
  const bodyRef = useRef<HTMLDivElement>(null);
  const limit = compact ? 220 : 380;

  useEffect(() => {
    const node = bodyRef.current;
    if (!node) return;
    const measure = () => setOverflows(node.scrollHeight > limit + 24);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [result, limit]);

  function copyResult() {
    void navigator.clipboard.writeText(result).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1400);
    });
  }

  const clamped = overflows && !expanded;

  return (
    <div className="border-t pt-2.5">
      <div className="mb-1.5 flex items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1 text-[11px] font-medium text-muted-foreground">
          <FileText className="size-3" aria-hidden="true" />
          执行结果
        </span>
        <button
          type="button"
          className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
          title="复制结果 Markdown"
          aria-label="复制执行结果"
          onClick={copyResult}
        >
          {copied ? <Check className="size-3" /> : <Copy className="size-3" />}
          <span>{copied ? "已复制" : "复制"}</span>
        </button>
      </div>
      <div
        ref={bodyRef}
        className={clamped ? "relative overflow-hidden" : "relative"}
        style={clamped ? { maxHeight: limit } : undefined}
      >
        <TaskMarkdown
          content={result}
          entryId={entryId}
          onOpenEntry={onNavigateEntry}
          onMissingLink={onMissingLink}
        />
        {clamped && <div className="wiki-task-result-fade" aria-hidden="true" />}
      </div>
      {overflows && (
        <button
          type="button"
          className="mt-1.5 inline-flex items-center gap-0.5 text-xs font-medium text-primary transition-colors hover:underline"
          onClick={() => setExpanded((value) => !value)}
        >
          {expanded ? (
            <>
              <ChevronUp className="size-3.5" />
              收起结果
            </>
          ) : (
            <>
              <ChevronDown className="size-3.5" />
              展开全部结果
            </>
          )}
        </button>
      )}
    </div>
  );
}

export function TaskList({
  tasks,
  onOpenEntry,
  onNavigateEntry,
  onMissingLink,
  compact,
}: {
  tasks: Task[];
  onOpenEntry?: (id: string) => void;
  onNavigateEntry?: (id: string, newTab: boolean) => void;
  onMissingLink?: (target: string) => void;
  compact?: boolean;
}) {
  const navigate = onNavigateEntry ?? (onOpenEntry ? (id: string) => onOpenEntry(id) : undefined);

  return tasks.length ? (
    <ul className="space-y-3">
      {tasks.map((task) => {
        const meta = STATUS_META[task.status];
        const StatusIcon = meta.Icon;
        return (
          <li key={task.id} className="wiki-task-card" data-status={task.status}>
            <div className="wiki-task-card-head">
              <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                <span className="wiki-task-status" data-status={task.status}>
                  <StatusIcon className={meta.spin ? "size-3 animate-spin" : "size-3"} aria-hidden="true" />
                  <span>{meta.label}</span>
                </span>
                {task.claimant && (
                  <span
                    className="inline-flex max-w-full items-center gap-1 truncate font-mono text-[11px] text-muted-foreground"
                    title={task.claimant}
                  >
                    <Bot className="size-3 shrink-0" aria-hidden="true" />
                    <span className="truncate">{shortAgentName(task.claimant)}</span>
                  </span>
                )}
                {task.completed_at ? (
                  <span className="text-[11px] text-muted-foreground">{formatTime(task.completed_at)}</span>
                ) : null}
              </div>
              {onOpenEntry && (
                <Button variant="ghost" size="xs" className="shrink-0" onClick={() => onOpenEntry(task.entry_id)}>
                  打开词条
                </Button>
              )}
            </div>
            <div className="space-y-2.5 p-3">
              <p className="whitespace-pre-wrap break-words text-sm font-medium leading-snug text-foreground">
                {task.instruction}
              </p>
              {task.step_id && (
                <TaskStepReference
                  stepId={task.step_id}
                  onNavigateEntry={navigate}
                  onMissingLink={onMissingLink}
                />
              )}
              <TaskQuote quote={task.quote} />
              {task.result && (
                <TaskResult
                  result={task.result}
                  entryId={task.entry_id}
                  compact={compact}
                  onNavigateEntry={navigate}
                  onMissingLink={onMissingLink}
                />
              )}
            </div>
          </li>
        );
      })}
    </ul>
  ) : (
    <p className="text-sm text-muted-foreground">暂无任务</p>
  );
}

export function WikiTaskBoard({
  onOpenEntry,
}: {
  onOpenEntry: (id: string, options?: { forceNew?: boolean }) => void;
}) {
  const [offset, setOffset] = useState(0);
  const { tasks, error } = useTasks(`?offset=${offset}`);
  const columns = ["pending", "claimed", "completed"] as const;
  return <section className="min-h-0 flex-1 overflow-auto p-4 max-md:p-3">
    <h1 className="mb-4 text-lg font-medium max-md:mb-3">任务看板</h1>
    {error && <p role="alert" className="mb-3 text-sm text-destructive">{error}</p>}
    <div className="md:grid md:items-start md:gap-4 lg:grid-cols-3 max-md:-mx-3 max-md:flex max-md:snap-x max-md:snap-mandatory max-md:gap-3 max-md:overflow-x-auto max-md:px-3 max-md:pb-2">
      {columns.map((status) => {
        const list = tasks.filter(task => task.status === status);
        const meta = STATUS_META[status];
        const StatusIcon = meta.Icon;
        return (
          <section
            key={status}
            className="space-y-2.5 max-md:w-[86vw] max-md:max-w-[340px] max-md:shrink-0 max-md:snap-center max-md:rounded-lg max-md:border max-md:bg-muted/20 max-md:p-3"
          >
            <div className="flex items-center justify-between gap-2 border-b pb-1.5">
              <div className="flex items-center gap-1.5">
                <span className="wiki-task-status-dot" data-status={status}>
                  <StatusIcon className={meta.spin ? "size-3.5 animate-spin" : "size-3.5"} aria-hidden="true" />
                </span>
                <h2 className="text-sm font-medium">{meta.label}</h2>
              </div>
              <Badge variant="secondary" className="h-4.5 px-1.5 text-[11px] font-normal tabular-nums">
                {list.length}
              </Badge>
            </div>
            <TaskList
              tasks={list}
              compact
              onOpenEntry={(id) => onOpenEntry(id)}
              onNavigateEntry={(id, newTab) => onOpenEntry(id, { forceNew: newTab })}
            />
          </section>
        );
      })}
    </div>
    <div className="mt-4 flex gap-2">
      <Button variant="outline" disabled={!offset} onClick={() => setOffset(value => value - 100)}>上一页</Button>
      <Button variant="outline" disabled={tasks.length < 100} onClick={() => setOffset(value => value + 100)}>下一页</Button>
    </div>
  </section>;
}

/** The task dialog. The caller owns submission, so a plan cell can file the task under a step. */
export function TaskDialog({ open, anchor, saving, submitError, instruction, onInstruction, onAnchor, onSubmit }: {
  open: boolean;
  anchor: string;
  saving: boolean;
  submitError: string;
  instruction: string;
  onInstruction: (value: string) => void;
  onAnchor: (anchor: string) => void;
  onSubmit: () => void;
}) {
  return <Dialog open={open} onOpenChange={value => { if (!value && !saving) onAnchor(""); }}>
    <DialogContent>
      <DialogHeader>
        <DialogTitle>发放任务</DialogTitle>
        <DialogDescription className="max-h-36 overflow-auto whitespace-pre-wrap">{anchor}</DialogDescription>
      </DialogHeader>
      <label className="grid gap-2 text-sm">请 Agent 做什么
        <textarea rows={4} maxLength={4000} className="rounded border bg-background p-2" value={instruction}
          onChange={event => onInstruction(event.target.value)} />
      </label>
      {submitError && <p role="alert" className="text-sm text-destructive">{submitError}</p>}
      <Button disabled={saving || !instruction.trim()} onClick={onSubmit}>发放任务</Button>
    </DialogContent>
  </Dialog>;
}

/**
 * Tell the user when a task they filed from an entry has been completed.
 *
 * Only tasks completed from now on are announced. The ones that were already
 * done when the workbench opened are history, not news: announcing them
 * would greet every new window with a stack of notifications. What has been
 * announced is remembered across windows, so a task is never announced twice,
 * and several completions arriving together are announced as one.
 */
export function useWikiTaskNotices(onOpenEntry: (id: string) => void, onOpenBoard: () => void) {
  const { tasks } = useTasks("?completed_only=true");
  // The newest completion seen when the workbench opened; null until known.
  const baseline = useRef<number | null>(null);
  const announced = useRef(new Set<string>());

  useEffect(() => {
    if (!tasks.length) return;
    const newest = Math.max(...tasks.map(task => task.completed_at ?? 0));
    if (baseline.current === null) {
      // The first answer is the history this window starts from.
      baseline.current = newest;
      return;
    }
    const fresh = tasks.filter(task =>
      task.status === "completed"
      && (task.completed_at ?? 0) > (baseline.current ?? newest)
      && !announced.current.has(task.id)
      && !wasAnnounced(task.id),
    );
    if (!fresh.length) return;
    // A completion that arrived while the window was in the background was
    // not seen the moment it happened; it stays on the board, quietly.
    if (document.visibilityState !== "visible" || !document.hasFocus()) return;
    baseline.current = newest;
    for (const task of fresh) {
      announced.current.add(task.id);
      rememberAnnounced(task.id);
    }
    if (fresh.length === 1) {
      const [task] = fresh;
      toast.success("词条任务已完成", {
        description: task.instruction.slice(0, 120),
        action: { label: "查看词条", onClick: () => onOpenEntry(task.entry_id) },
      });
      return;
    }
    const entries = new Set(fresh.map(task => task.entry_id));
    toast.success(`${fresh.length} 个词条任务已完成`, {
      description: entries.size === 1 ? "都来自同一篇词条" : `来自 ${entries.size} 篇词条`,
      action: { label: "查看任务看板", onClick: onOpenBoard },
    });
  }, [tasks, onOpenEntry, onOpenBoard]);
}

const ANNOUNCED_PREFIX = "autonomics.wiki-task-notice:";

function wasAnnounced(id: string): boolean {
  try {
    return localStorage.getItem(ANNOUNCED_PREFIX + id) !== null;
  } catch {
    return false; /* Storage unavailable: this window still remembers. */
  }
}

function rememberAnnounced(id: string): void {
  try {
    localStorage.setItem(ANNOUNCED_PREFIX + id, "seen");
  } catch { /* In-memory bookkeeping still applies. */ }
}
