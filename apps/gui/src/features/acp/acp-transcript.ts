// Adapts an ACP session timeline (persisted events + the live streaming
// buffer) into the `ChatItem` shape consumed by the shared `AgentTranscript`,
// so external harness sessions render through the same message rows, trace
// grouping and work containers as internal agents.
import i18next from "i18next";
import { createElement, type ReactNode } from "react";
import { parseContextMessage, serializeContext, type ContextResource } from "@/features/context";
import type { ChatItem, CompactionView } from "@/types";
import { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
import type {
  HarnessConfig,
  SessionDetail,
  SessionForkedFrom,
  StoredSessionEvent,
} from "./acp-types";

/** ACP `toolCall.kind` → the agent-side tool name. The name drives the work
 *  container's summary ("read 2 files, ran 1 command"); the human title
 *  travels on `ChatItem.label`. */
const TOOL_NAME_BY_KIND: Record<string, string> = {
  read: "read_file",
  edit: "edit_file",
  delete: "delete_file",
  move: "move_file",
  execute: "bash",
  search: "search",
  fetch: "fetch",
  think: "think",
};

const LAST_ERROR_ID = -3;
const STREAM_THOUGHT_ID = -2;
const STREAM_TEXT_ID = -1;
const FORKED_FROM_ID = -4;

/** Merge successive `tool_call` update events sharing a `toolCallId` and
 *  successive `compaction` lifecycle events sharing a `compaction_id` into
 *  one chronological entry while keeping every other event intact. */
export function compactTimeline(events: StoredSessionEvent[]): StoredSessionEvent[] {
  const out: StoredSessionEvent[] = [];
  const toolIndex = new Map<string, number>();
  const compactionIndex = new Map<string, number>();

  for (const ev of events) {
    if (ev.kind === "permission_request" || ev.kind === "plan") {
      // Live pending permissions & plan have dedicated reactive UI surfaces.
      continue;
    }
    if (ev.kind === "tool_call") {
      const id = ev.payload?.toolCallId;
      if (typeof id === "string" && id.length > 0) {
        const key = `${ev.turn_id ?? ""}:${id}`;
        const existingIdx = toolIndex.get(key);
        if (existingIdx !== undefined) {
          out[existingIdx] = ev;
          continue;
        }
        toolIndex.set(key, out.length);
      }
    }
    if (ev.kind === "compaction") {
      const rawId = ev.payload?.compaction_id;
      const key =
        typeof rawId === "string" && rawId.length > 0
          ? rawId
          : ev.turn_id
            ? `turn:${ev.turn_id}`
            : null;
      if (key) {
        const existingIdx = compactionIndex.get(key);
        if (existingIdx !== undefined) {
          out[existingIdx] = ev;
          continue;
        }
        compactionIndex.set(key, out.length);
      }
    }
    out.push(ev);
  }
  return out;
}

function slug(text: string) {
  return (text.toLowerCase().match(/[a-z0-9_]+/g) ?? []).join("_").slice(0, 40) || "tool";
}

/** Tool content as plain text: text blocks verbatim, diffs as `-`/`+` lines. */
function contentToText(blocks: unknown): string {
  if (!Array.isArray(blocks)) return "";
  const parts: string[] = [];
  for (const block of blocks) {
    if (!block || typeof block !== "object") continue;
    const item = block as Record<string, unknown>;
    if (item.type === "diff") {
      const path = typeof item.path === "string" ? item.path : "";
      const lines: string[] = [];
      if (path) lines.push(`--- ${path}`, `+++ ${path}`);
      const oldText = typeof item.oldText === "string" ? item.oldText : null;
      const newText = typeof item.newText === "string" ? item.newText : null;
      if (oldText === null && path) lines[0] = `--- /dev/null (new file)`;
      for (const line of (oldText ?? "").split("\n")) lines.push(`- ${line}`);
      for (const line of (newText ?? "").split("\n")) lines.push(`+ ${line}`);
      parts.push(lines.join("\n"));
      continue;
    }
    const text =
      (item.content && typeof item.content === "object" ? (item.content as { text?: unknown }).text : null)
      ?? item.text;
    if (typeof text === "string" && text) parts.push(text);
  }
  return parts.join("\n\n");
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function formatLocations(locations: unknown): string[] | undefined {
  if (!Array.isArray(locations) || !locations.length) return undefined;
  const formatted: string[] = [];
  for (const loc of locations) {
    if (typeof loc === "string" && loc) {
      formatted.push(loc);
      continue;
    }
    if (!loc || typeof loc !== "object") continue;
    const { path, line } = loc as { path?: unknown; line?: unknown };
    if (typeof path === "string" && path) {
      formatted.push(typeof line === "number" ? `${path}:${line}` : path);
    }
  }
  return formatted.length ? formatted : undefined;
}

function toolCallItems(ev: StoredSessionEvent): ChatItem[] {
  const call = (ev.payload ?? {}) as Record<string, unknown>;
  const kind = typeof call.kind === "string" ? call.kind : "";
  const title = typeof call.title === "string" && call.title.trim() ? call.title.trim() : "";
  const name = TOOL_NAME_BY_KIND[kind] ?? (title ? slug(title) : "tool");
  const locations = formatLocations(call.locations);
  const rawInput = call.rawInput ?? call.raw_input;
  let serializedInput = "";
  if (isPlainObject(rawInput)) {
    const payload: Record<string, unknown> = { ...rawInput };
    if (locations && payload.locations === undefined) payload.locations = locations;
    if (Object.keys(payload).length > 0) serializedInput = JSON.stringify(payload, null, 2);
  } else if (rawInput !== undefined && rawInput !== null) {
    if (locations) {
      serializedInput = JSON.stringify({ input: rawInput, locations }, null, 2);
    } else {
      serializedInput = typeof rawInput === "string" ? rawInput : JSON.stringify(rawInput, null, 2);
    }
  } else if (locations) {
    serializedInput = JSON.stringify({ locations }, null, 2);
  }
  const items: ChatItem[] = [{
    id: ev.seq * 4,
    role: "tool",
    kind: "tool_call",
    text: serializedInput ? `${name}: ${serializedInput}` : name,
    label: title || name,
    time: ev.created_at,
  }];

  const status = typeof call.status === "string" ? call.status : "in_progress";
  if (status === "in_progress") return items;
  const text = contentToText(call.content);
  const rawOutput = call.rawOutput ?? call.raw_output;
  const failed = status === "failed";
  if (!text && rawOutput === undefined && !failed) return items;
  const body = text || (rawOutput === undefined ? "" : typeof rawOutput === "string" ? rawOutput : JSON.stringify(rawOutput, null, 2));
  items.push({
    id: ev.seq * 4 + 1,
    role: "tool",
    kind: "tool_result",
    text: `${failed ? "ERR " : "OK "}${body}`,
    time: ev.created_at,
  });
  return items;
}

/** ACP lifecycle → the internal agent's lifecycle vocabulary, which the
 *  shared status icon / composer ring / work-container logic key off. */
export function acpAgentStatus(status: SessionDetail["status"]): string {
  switch (status) {
    case "running":
      return "running";
    case "starting":
      return "request";
    case "waiting_permission":
      return "waiting";
    case "error":
      return "error";
    default:
      return "idle";
  }
}

function compactionViewFromEvent(
  ev: StoredSessionEvent,
  options: { settledTurns: ReadonlySet<string>; sessionTerminal: boolean },
): CompactionView {
  const payload = (ev.payload ?? {}) as Record<string, unknown>;
  const status = typeof payload.status === "string" ? payload.status : "completed";
  const staleRunning =
    status === "running" &&
    (options.sessionTerminal || (Boolean(ev.turn_id) && options.settledTurns.has(ev.turn_id!)));
  const running = status === "running" && !staleRunning;
  const cancelled = status === "cancelled";
  const skipped =
    status === "skipped"
      ? typeof payload.detail === "string" && payload.detail.trim()
        ? payload.detail.trim()
        : i18next.t("agent:compaction.skipped")
      : null;
  const error =
    status === "failed"
      ? typeof payload.error === "string" && payload.error.trim()
        ? payload.error.trim()
        : "Compaction failed"
      : null;
  const before =
    typeof payload.tokens_before === "number" && Number.isFinite(payload.tokens_before)
      ? payload.tokens_before
      : undefined;
  const after =
    typeof payload.tokens_after === "number" && Number.isFinite(payload.tokens_after)
      ? payload.tokens_after
      : undefined;
  const durationMs =
    typeof payload.duration_ms === "number" && Number.isFinite(payload.duration_ms)
      ? payload.duration_ms
      : null;
  const summary = typeof payload.summary === "string" ? payload.summary : "";
  return {
    running,
    phase: null,
    summary,
    plan: null,
    stats: null,
    tokens: before !== undefined || after !== undefined ? { before, after } : null,
    durationMs,
    skipped,
    cancelled,
    error,
  };
}

export function acpMessages(
  events: StoredSessionEvent[],
  stream: { text: string; thought: string; startedAt?: number } | undefined,
  options?: {
    sessionStatus?: SessionDetail["status"];
    lastError?: string | null;
    localErrors?: readonly { id: number; message: string; time: number; afterSeq: number }[];
    forkedFrom?: SessionForkedFrom | null;
    /** Configured harnesses, for the brand glyphs on harness-switch dividers. */
    harnesses?: readonly HarnessConfig[];
  },
): { messages: ChatItem[]; streaming: ChatItem | null } {
  const messages: ChatItem[] = [];
  const localErrors = options?.localErrors ?? [];
  const forkedFrom = options?.forkedFrom;
  const harnesses = options?.harnesses ?? [];
  /** The brand glyph of the harness a divider names. */
  const harnessBadge = (id: unknown, name: unknown): { name: string; icon?: ReactNode } => {
    const label = typeof name === "string" && name.trim() ? name.trim() : String(name ?? "");
    const props = resolveHarnessIconProps(
      { harness_id: String(id ?? ""), harness_name: label },
      harnesses,
    );
    return {
      name: label,
      icon: createElement(AcpAgentIcon, { ...props, variant: "inline", size: 12 }),
    };
  };
  const settledTurns = new Set<string>();
  const selectionIntents = new Map<string, "ask" | "rewrite">();
  const lastAssistantSeqByTurn = new Map<string, number>();
  for (const ev of events) {
    const intent = ev.kind === "user_prompt" ? ev.payload?.selection?.intent : undefined;
    if (ev.turn_id && (intent === "ask" || intent === "rewrite")) selectionIntents.set(ev.turn_id, intent);
    if ((ev.kind === "turn_end" || ev.kind === "error") && ev.turn_id) {
      settledTurns.add(ev.turn_id);
    }
    if (ev.kind === "assistant_message" && ev.turn_id) {
      lastAssistantSeqByTurn.set(ev.turn_id, ev.seq);
    }
  }
  let forkedFromPushed = false;
  const pushForkedFrom = () => {
    if (forkedFromPushed || !forkedFrom) return;
    forkedFromPushed = true;
    messages.push({
      id: FORKED_FROM_ID,
      role: "system",
      text: forkedFrom.source_name ?? "",
      time: 0,
      fromHistory: true,
      forkedFrom: {
        sessionId: forkedFrom.session_id,
        sourceName: forkedFrom.source_name,
        sourceForked: forkedFrom.source_forked,
        sourceMissing: forkedFrom.source_missing,
      },
    });
  };
  if (forkedFrom && (!forkedFrom.through_seq || forkedFrom.through_seq <= 0)) {
    pushForkedFrom();
  }
  const sessionTerminal =
    options?.sessionStatus === "idle" ||
    options?.sessionStatus === "stopped" ||
    options?.sessionStatus === "error";
  let localIdx = 0;

  const pushLocalError = (err: { id: number; message: string; time: number }) => {
    const text = err.message.trim();
    if (!text) return;
    const prev = messages[messages.length - 1];
    if (prev?.role === "error" && prev.text.trim() === text) return;
    messages.push({ id: err.id, role: "error", text, time: err.time });
  };

  while (localIdx < localErrors.length && localErrors[localIdx].afterSeq <= 0) {
    pushLocalError(localErrors[localIdx]);
    localIdx += 1;
  }

  for (const ev of compactTimeline(events)) {
    if (forkedFrom && forkedFrom.through_seq > 0 && ev.seq > forkedFrom.through_seq) {
      pushForkedFrom();
    }
    const payload = (ev.payload ?? {}) as Record<string, unknown>;
    const base = {
      time: ev.created_at,
      fromHistory: true,
      sourceSeq: ev.seq,
      ...(ev.turn_id ? { turnId: ev.turn_id, selectionIntent: selectionIntents.get(ev.turn_id) } : {}),
    };
    switch (ev.kind) {
      case "user_prompt": {
        // The stored text keeps the full context envelope; show its visible
        // part with one line per attached item, like the internal transcript.
        const raw = String(payload.text ?? "");
        const parsed = parseContextMessage(raw);
        const names = Array.isArray(payload.attachments)
          ? payload.attachments.filter((name): name is string => typeof name === "string")
          : [];
        const resources = [...(parsed?.resources ?? [])];
        const historyImagePaths: Record<string, string> = Object.create(null);
        const listed = Array.isArray(payload.images) ? payload.images : [];
        const images = resources.filter(item => item.kind === "image");
        names.forEach((name, index) => {
          if (!listed.includes(index)) {
            if (!images[index]) resources.push({
              kind: "evidence", id: `legacy:${index}`, title: name, source: "", scope: "", content: "",
            });
            return;
          }
          const image: ContextResource = images[index] ?? {
            kind: "image", id: `image:${index}`, title: name, source: "", scope: "", content: "",
          };
          if (!images[index]) resources.push(image);
          historyImagePaths[image.id] = `/acp/sessions/${encodeURIComponent(ev.session_id)}/events/${ev.seq}/images/${index}`;
        });
        messages.push({
          ...base,
          id: ev.seq * 4,
          role: "user",
          text: (parsed?.text ?? raw) + serializeContext(resources),
          historyImagePaths,
        });
        break;
      }
      case "assistant_message":
        messages.push({
          ...base,
          id: ev.seq * 4,
          role: "assistant",
          text: String(payload.text ?? ""),
          forkable: Boolean(
            ev.turn_id &&
              settledTurns.has(ev.turn_id) &&
              lastAssistantSeqByTurn.get(ev.turn_id) === ev.seq,
          ),
        });
        break;
      case "thought":
        messages.push({ ...base, id: ev.seq * 4, role: "thinking", text: String(payload.text ?? "") });
        break;
      case "tool_call":
        messages.push(...toolCallItems(ev));
        break;
      case "compaction":
        messages.push({
          ...base,
          id: ev.seq * 4,
          role: "status",
          text: "",
          compaction: compactionViewFromEvent(ev, { settledTurns, sessionTerminal }),
        });
        break;
      case "permission_resolved": {
        const decision = payload.decision as { outcome?: string; option_id?: string } | undefined;
        const outcome =
          decision?.outcome === "selected" ? decision.option_id : "cancelled";
        const title = String(payload.title ?? "");
        messages.push({
          ...base,
          id: ev.seq * 4,
          role: "system",
          text: payload.auto_approved
            ? i18next.t("acp:permissions.autoApproved", { title })
            : i18next.t("acp:permissions.manuallyResolved", { title, outcome }),
        });
        break;
      }
      case "harness_switched":
        // A quiet divider: the chat moved from one harness to another here.
        messages.push({
          ...base,
          id: ev.seq * 4,
          role: "status",
          text: "",
          harnessSwitch: {
            from: harnessBadge(payload.from_harness_id, payload.from_harness_name),
            to: harnessBadge(payload.to_harness_id, payload.to_harness_name),
          },
        });
        break;
      case "notice":
        messages.push({ ...base, id: ev.seq * 4, role: "system", text: String(payload.message ?? "") });
        break;
      case "error":
        messages.push({ ...base, id: ev.seq * 4, role: "error", text: String(payload.message ?? "") });
        break;
      case "turn_end": {
        const reason = String(payload.stop_reason ?? "end_turn");
        if (reason !== "end_turn") messages.push({ ...base, id: ev.seq * 4, role: "status", text: reason });
        break;
      }
      default:
        break;
    }

    while (localIdx < localErrors.length && localErrors[localIdx].afterSeq <= ev.seq) {
      pushLocalError(localErrors[localIdx]);
      localIdx += 1;
    }
  }

  while (localIdx < localErrors.length) {
    pushLocalError(localErrors[localIdx]);
    localIdx += 1;
  }

  if (forkedFrom && forkedFrom.through_seq > 0) {
    pushForkedFrom();
  }

  const lastError = options?.lastError?.trim() ?? "";
  if (lastError) {
    let covered = false;
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      const item = messages[i];
      if (item.role === "status") continue;
      if (item.role === "error") {
        if (item.text.trim() === lastError) {
          covered = true;
          break;
        }
        continue;
      }
      break;
    }
    if (!covered) {
      messages.push({
        id: LAST_ERROR_ID,
        role: "error",
        text: lastError,
        time: events[events.length - 1]?.created_at ?? Date.now(),
        fromHistory: true,
      });
    }
  }

  const streamTime = stream?.startedAt ?? Date.now();
  const thoughtItem: ChatItem | null = stream?.thought
    ? { id: STREAM_THOUGHT_ID, role: "thinking", text: stream.thought, time: streamTime }
    : null;
  const textItem: ChatItem | null = stream?.text
    ? { id: STREAM_TEXT_ID, role: "assistant", text: stream.text, time: streamTime }
    : null;
  // `AgentTranscript` renders only items in `messages` and uses `streaming?.id`
  // to mark the active streaming tail row (cursor + auto-scroll). Keep both
  // active reasoning and answer rows in `messages`; once the first answer chunk
  // arrives, `streaming` switches to `textItem` so reasoning renders completed.
  if (thoughtItem) messages.push(thoughtItem);
  if (textItem) messages.push(textItem);
  return { messages, streaming: textItem ?? thoughtItem };
}
