import { useState } from "react";
import { toast } from "sonner";
import { gatewayRequest } from "@/gateway";
import { Button } from "@/components/ui/button";
import { ArtifactList, TaskDialog, TaskList, usePolled, useTasks } from "./task-board";
import type { Artifact, Task } from "./task-board";
import type { WikiEntry } from "./wiki-types";

/** Must match `PLAN_MARKER` in `crates/wiki/src/kinds.rs`. */
const PLAN_MARKER = "<!-- kind: plan -->";

type PlanStep = { title: string; targets: string[] };
type PlanBody = { steps: PlanStep[]; notes: string };
type PlanEntryRef = { id: string; title: string; mtime: number };

export function isPlanEntry(entry: Pick<WikiEntry, "content">) {
  return entry.content.startsWith(PLAN_MARKER);
}

/** Resolve a step's `[[link]]` to an entry; `undefined` when the target does not exist yet. */
async function findTarget(title: string): Promise<PlanEntryRef | undefined> {
  const response = await gatewayRequest("GET", `/wiki/entries?title=${encodeURIComponent(title)}`);
  return response.entries?.[0];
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

export function WikiPlanSurface({ entry, onOpenEntry, onMissingLink }: {
  entry: WikiEntry;
  onOpenEntry: (title: string) => void;
  /** Offer to create a linked entry that does not exist yet. */
  onMissingLink?: (title: string, kind: string) => void;
}) {
  const [body, setBody] = useState<PlanBody | null>(null);
  const [mtime, setMtime] = useState(entry.mtime);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [newStep, setNewStep] = useState("");
  // The step a task is being filed under; its title doubles as the dialog's anchor.
  const [filing, setFiling] = useState<PlanStep | null>(null);
  const [instruction, setInstruction] = useState("");
  const [submitError, setSubmitError] = useState("");
  const { tasks, error: tasksError } = useTasks(`?plan_id=${encodeURIComponent(entry.id)}`);
  // Artifacts appear when a task completes, so reload only when that count changes.
  const completedKey = tasks.filter(task => task.status === "completed").length;
  const { items: artifacts } = usePolled<Artifact>(
    `/wiki/artifacts?plan_id=${encodeURIComponent(entry.id)}`,
    response => response.artifacts ?? [],
    completedKey,
  );
  const steps = body?.steps ?? [];

  async function load() {
    try {
      const response = await gatewayRequest("GET", `/wiki/entries/${entry.id}/body`);
      setBody(response.body as PlanBody);
      setMtime(response.mtime);
      setError("");
    } catch (cause) { setError(String(cause)); }
  }
  if (body === null && !error) void load();

  async function save(next: PlanStep[]) {
    if (!body) return;
    setSaving(true);
    setError("");
    try {
      const saved = await gatewayRequest("PUT", `/wiki/entries/${entry.id}/body`, {
        kind: "plan", body: { steps: next, notes: body.notes }, mtime,
      }) as { mtime: number };
      setBody({ ...body, steps: next });
      setMtime(saved.mtime);
      return true;
    } catch (cause) {
      setError(String(cause));
      return false;
    } finally {
      setSaving(false);
    }
  }
  async function addStep() {
    const title = newStep.trim();
    if (!title || !await save([...steps, { title, targets: [] }])) return;
    setNewStep("");
  }

  async function submit() {
    if (!filing) return;
    setSaving(true);
    setSubmitError("");
    try {
      // The task lands on the entry the step points at, or on the plan itself.
      const target = filing.targets[0] ? await findTarget(filing.targets[0]) : undefined;
      const taskEntry = target ?? { id: entry.id, mtime };
      await gatewayRequest("POST", "/wiki/tasks", {
        entry_id: taskEntry.id, entry_mtime: taskEntry.mtime, quote: filing.title, instruction,
        step_id: filing.title, plan_id: entry.id,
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
    const target = await findTarget(title);
    if (target) onOpenEntry(target.id);
    else if (onMissingLink) onMissingLink(title, "text");
    else toast.error(`尚未找到词条「${title}」`);
  }

  return <section aria-label="计划" className="space-y-3">
    <h2 className="text-sm font-medium">计划步骤</h2>
    {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
    {body && steps.length === 0 && <p className="text-sm text-muted-foreground">尚无步骤</p>}
    {steps.length > 0 && <ul className="space-y-1">{steps.map(step => {
      const status = stepStatus(step, tasks);
      const own = artifacts.filter(artifact => artifact.step_id === step.title);
      return <li key={step.title} className="space-y-2 rounded border px-3 py-2 text-sm">
        <div className="flex items-center justify-between gap-2">
          <span className="min-w-0 flex-1">
            {partsOf(step).map((part, index) => part.target
              ? <button key={index} type="button" className="text-primary underline-offset-2 hover:underline"
                  onClick={() => void openTarget(part.target!)}>{part.label}</button>
              : <span key={index}>{part.text}</span>)}
          </span>
          <span className="shrink-0 text-xs text-muted-foreground">{status}</span>
          <Button variant="ghost" size="sm" disabled={saving} onClick={() => { setFiling(step); setSubmitError(""); }}>
            发任务</Button>
          <Button variant="ghost" size="sm" disabled={saving} aria-label={`删除步骤 ${step.title}`}
            onClick={() => void save(steps.filter(other => other.title !== step.title))}>删除</Button>
        </div>
        {own.length > 0 && <ArtifactList artifacts={own} />}
      </li>;
    })}</ul>}
    <form className="flex gap-2" onSubmit={event => { event.preventDefault(); void addStep(); }}>
      <input aria-label="新步骤" className="flex-1 rounded border bg-background px-2 py-1 text-sm" value={newStep}
        onChange={event => setNewStep(event.target.value)} placeholder="添加步骤，可写 [[词条名]] 指向目标词条" />
      <Button type="submit" variant="outline" size="sm" disabled={saving || !body || !newStep.trim()}>添加步骤</Button>
    </form>

    <h2 className="pt-2 text-sm font-medium">本计划的任务</h2>
    {tasksError && <p role="alert" className="text-sm text-destructive">{tasksError}</p>}
    <TaskList tasks={tasks} />

    <TaskDialog open={Boolean(filing)} anchor={filing?.title ?? ""} saving={saving} submitError={submitError}
      instruction={instruction} onInstruction={setInstruction} onAnchor={value => { if (!value) setFiling(null); }}
      onSubmit={() => void submit()} />
  </section>;
}
