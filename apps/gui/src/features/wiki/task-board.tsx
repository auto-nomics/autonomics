import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { gatewayRequest } from "@/gateway";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import type { WikiEntry } from "./wiki-types";

export type Task = {
  id: string;
  entry_id: string;
  entry_mtime: number;
  quote: string;
  instruction: string;
  status: "pending" | "claimed" | "completed";
  claimant: string | null;
  result: string | null;
  /** Step title inside the plan entry named by `plan_id`. */
  step_id?: string | null;
  plan_id?: string | null;
};

export type Artifact = {
  id: string;
  entry_id: string;
  /** Step title inside the plan entry named by `plan_id`. */
  step_id: string | null;
  plan_id: string | null;
  kind: string;
  label: string;
  uri: string | null;
  run_id: string | null;
  agent: string;
  superseded_by: string | null;
  created_at: number;
};

const KIND_LABELS: Record<string, string> = { file: "文件", flow_run: "流程运行", entry: "词条" };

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
  return artifacts.length ? <ul className="space-y-1">{artifacts.map(artifact => <li key={artifact.id}
      className="space-y-1 rounded border px-3 py-2 text-sm">
    <div className="flex items-center justify-between gap-2">
      <span className="min-w-0 flex-1 truncate">{artifact.label}</span>
      <span className="shrink-0 text-xs text-muted-foreground">{KIND_LABELS[artifact.kind] ?? artifact.kind}</span>
      {artifact.superseded_by && <span className="shrink-0 text-xs text-muted-foreground">已被重跑取代</span>}
    </div>
    {artifact.uri && <p className="break-all font-mono text-xs text-muted-foreground">{artifact.uri}</p>}
    {artifact.run_id && <p className="break-all text-xs text-muted-foreground">运行 {artifact.run_id}</p>}
  </li>)}</ul> : <p className="text-sm text-muted-foreground">尚无产物</p>;
}

export function TaskList({ tasks, onOpenEntry }: { tasks: Task[]; onOpenEntry?: (id: string) => void }) {
  return tasks.length ? <ul className="space-y-3">{tasks.map(task => (
    <li key={task.id} className="space-y-2 rounded border p-3 text-sm">
      <div className="flex items-center justify-between gap-2">
        <span className="font-medium">{{ pending: "待认领", claimed: "处理中", completed: "已完成" }[task.status]}</span>
        {onOpenEntry && <Button variant="ghost" size="sm" onClick={() => onOpenEntry(task.entry_id)}>打开词条</Button>}
      </div>
      <blockquote className="whitespace-pre-wrap border-l-2 pl-2 text-muted-foreground">{task.quote}</blockquote>
      <p className="whitespace-pre-wrap break-words">{task.instruction}</p>
      {task.step_id && <p className="text-xs text-muted-foreground">计划步骤：{task.step_id}</p>}
      {task.claimant && <p className="text-xs text-muted-foreground">{task.claimant}</p>}
      {task.result && <p className="whitespace-pre-wrap break-words border-t pt-2">{task.result}</p>}
    </li>
  ))}</ul> : <p className="text-sm text-muted-foreground">暂无任务</p>;
}

export function WikiTaskBoard({ onOpenEntry }: { onOpenEntry: (id: string) => void }) {
  const [offset, setOffset] = useState(0);
  const { tasks, error } = useTasks(`?offset=${offset}`);
  return <section className="min-h-0 flex-1 overflow-auto p-4">
    <h1 className="mb-4 text-lg font-medium">任务看板</h1>
    {error && <p role="alert" className="mb-3 text-sm text-destructive">{error}</p>}
    <div className="grid items-start gap-4 lg:grid-cols-3">
      {(["pending", "claimed", "completed"] as const).map((status, index) => (
        <section key={status}>
          <h2 className="mb-2 text-sm font-medium">{["待认领", "处理中", "已完成"][index]}</h2>
          <TaskList tasks={tasks.filter(task => task.status === status)} onOpenEntry={onOpenEntry} />
        </section>
      ))}
    </div>
    <div className="mt-4 flex gap-2">
      <Button variant="outline" disabled={!offset} onClick={() => setOffset(value => value - 100)}>上一页</Button>
      <Button variant="outline" disabled={tasks.length < 100} onClick={() => setOffset(value => value + 100)}>下一页</Button>
    </div>
  </section>;
}

export function WikiTaskAnnotations({ entry, anchor, onAnchor, onOpenBoard }: {
  entry: WikiEntry;
  anchor: string;
  onAnchor: (anchor: string) => void;
  onOpenBoard?: () => void;
}) {
  const [revision, setRevision] = useState(0);
  const [instruction, setInstruction] = useState("");
  const [saving, setSaving] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const { tasks, error } = useTasks(`?entry_id=${encodeURIComponent(entry.id)}`, revision);
  // Artifacts appear when a task completes, so reload only when that set changes.
  // Artifacts appear when a task completes, so reload only when that count changes.
  const completedKey = tasks.filter(task => task.status === "completed").length;
  const { items: artifacts } = usePolled<Artifact>(
    `/wiki/artifacts?entry_id=${encodeURIComponent(entry.id)}`,
    response => response.artifacts ?? [],
    completedKey,
  );

  async function submit(task?: { step_id: string; plan_id: string }) {
    setSaving(true);
    setSubmitError("");
    try {
      await gatewayRequest("POST", "/wiki/tasks", {
        entry_id: entry.id, entry_mtime: entry.mtime, quote: anchor || entry.title, instruction, ...task,
      });
      onAnchor("");
      setInstruction("");
      setRevision(value => value + 1);
    } catch (cause) {
      setSubmitError(String(cause));
    } finally {
      setSaving(false);
    }
  }

  return <section aria-label="任务批注" className="space-y-2">
    <div className="flex items-center justify-between gap-2">
      <h2 className="text-sm font-medium">任务批注</h2>
      <div className="flex gap-1">
        {onOpenBoard && <Button variant="ghost" size="sm" onClick={onOpenBoard}>任务看板</Button>}
      </div>
    </div>
    {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
    <TaskList tasks={tasks} />
    <h2 className="pt-2 text-sm font-medium">产物</h2>
    <ArtifactList artifacts={artifacts} />
    <TaskDialog open={Boolean(anchor)} anchor={anchor} saving={saving} submitError={submitError}
      instruction={instruction} onInstruction={setInstruction} onAnchor={onAnchor} onSubmit={() => void submit()} />
  </section>;
}

/** The task dialog. The caller owns submission, so a plan page can file the task under a step. */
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

export function useWikiTaskNotices(onOpenEntry: (id: string) => void) {
  const { tasks } = useTasks("?completed_only=true");
  const seen = useRef(new Set<string>());
  useEffect(() => {
    if (document.visibilityState !== "visible" || !document.hasFocus()) return;
    for (const task of tasks) {
      if (task.status !== "completed" || seen.current.has(task.id)) continue;
      seen.current.add(task.id);
      const key = `autonomics.wiki-task-notice:${task.id}`;
      try {
        if (sessionStorage.getItem(key)) continue;
        sessionStorage.setItem(key, "seen");
      } catch { /* In-memory deduplication still applies. */ }
      toast.success("词条任务已完成", {
        description: task.instruction.slice(0, 120),
        action: { label: "查看词条", onClick: () => onOpenEntry(task.entry_id) },
      });
    }
  }, [tasks, onOpenEntry]);
}
