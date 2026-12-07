import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Brain,
  CheckCircle2,
  CircleDashed,
  Copy,
  Plus,
  Search,
  Terminal,
  Wrench,
  XCircle,
} from "lucide-react";
import { ContextBasket, useContextBasket } from "@/features/context/context-basket";
import { TokenUsageBadge } from "./token-usage";
import { serializeContext, parseContextMessage, contextKindLabel } from "@/features/context/context-model";
import { openResourceLink } from "./resource-links";
import { attachCitationHoverCards } from "@/features/wiki/citation-hover-card";
import { useAgentMarkdown } from "./agent-markdown";
import { IntelligentResponse } from "./intelligent-response";
import type { AgentInfo, AgentModelInfo, ChatItem, CompactionView, ModelGroup, ModelRow, QueuedMessage, StoredAgent } from "@/types";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandDialog,
} from "@/components/ui/command";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceDescription,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from "@/components/ui/trace";
import { cn } from "@/lib/utils";
import {
  AgentStatusIcon,
  type DisplaySettings,
  copyText,
  leafName,
  preview,
  statusLabel,
} from "./agent";
import { ToolPayloadPreview, ToolPayloadView, parseMaybeJson } from "./agent-json";
import { AgentComposer } from "./composer";

/** The workspace renders through a portal into the active agent editor
 *  tab's slot (or an off-document container while no slot is attached).
 *  The single component instance survives slot changes — only the portal
 *  target moves, and per-agent state lives in the runtime store. */
export type AgentWorkspaceMode = "docked";

/** Sliding-window transcript rendering: only the tail of the message list
 *  stays mounted; earlier messages load on demand (button or scroll-to-top). */
const DEFAULT_WINDOW = 60;
const LOAD_CHUNK = 80;
const MAX_WINDOW = 500;

function CompactionPanel({ compaction }: { compaction: CompactionView }) {
  const { t } = useTranslation("agent");
  const [open, setOpen] = useState(compaction.running || !!compaction.error);

  useLayoutEffect(() => {
    setOpen(compaction.running || !!compaction.error);
  }, [compaction.running, compaction.error]);

  // Progress belongs to the active pass. Keep failures visible, but dismiss
  // successful (including no-op) passes instead of leaving a stale panel.
  if (!compaction.running && !compaction.error) return null;

  return (
    <section aria-label={t("compaction.ariaLabel")} className="rounded-md border bg-muted/30 p-3 text-sm" aria-live="polite">
      <details open={open} onToggle={(event) => setOpen(event.currentTarget.open)}>
        <summary className="cursor-pointer font-medium">
          {compaction.running ? (compaction.phase === "Rebuilding" ? t("compaction.rebuilding") : t("compaction.compressing")) : compaction.error ? t("compaction.failed") : compaction.stats ? t("compaction.done") : t("compaction.noop")}
        </summary>
        {compaction.plan && <p className="mt-1 text-xs text-muted-foreground">{t("compaction.plan", { head: compaction.plan.head_messages, headTokens: compaction.plan.head_tokens, tail: compaction.plan.tail_messages })}</p>}
        {compaction.summary && <pre className="mt-2 max-h-64 overflow-auto whitespace-pre-wrap break-words font-sans text-xs">{compaction.summary}</pre>}
        {compaction.error && <p className="mt-2 text-destructive">{compaction.error}</p>}
      </details>
      {compaction.stats && <p className="mt-2 text-xs text-muted-foreground">{t("compaction.stats", { before: compaction.stats.messages_before, after: compaction.stats.messages_after, freed: compaction.stats.freed_tokens, seconds: (compaction.stats.duration_ms / 1000).toFixed(1) })}</p>}
    </section>
  );
}

function formatTime(time: number) {
  return new Date(time).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function parseToolCall(text: string): { name: string; input: string; inputJson: object | undefined } {
  const match = text.match(/^([\w.:-]+):\s*([\s\S]*)$/);
  if (!match) return { name: text, input: "", inputJson: undefined };
  const input = match[2];
  return { name: match[1], input, inputJson: parseMaybeJson(input) };
}

function parseToolResult(text: string) {
  if (text.startsWith("ERR ")) return { ok: false, content: text.slice(4) };
  if (text.startsWith("OK ")) return { ok: true, content: text.slice(3) };
  return { ok: true, content: text };
}

/** Consecutive reasoning/tool steps render as one Trace list; text
 *  messages sit between Trace lists (the shadcn whole-turn shape). */
type TranscriptBlock = { message: ChatItem } | { trace: ChatItem[] };

function groupTraceSteps(messages: ChatItem[]): TranscriptBlock[] {
  const blocks: TranscriptBlock[] = [];
  for (const message of messages) {
    const last = blocks[blocks.length - 1];
    if (message.role === "thinking" || message.role === "tool") {
      if (last && "trace" in last) last.trace.push(message);
      else blocks.push({ trace: [message] });
    } else {
      blocks.push({ message });
    }
  }
  return blocks;
}

/** Chat-shaped placeholders shown while a session's history loads; the
 *  block shapes mirror real transcript rows (user bubbles right, assistant
 *  text left, trace lines at the same edge) so the swap-in is calm. */
function TranscriptSkeleton() {
  return (
    <>
      <div className="flex justify-end" aria-hidden>
        <Skeleton className="h-9 w-2/5 rounded-2xl rounded-br-md" />
      </div>
      <div className="flex flex-col gap-1.5" aria-hidden>
        <Skeleton className="h-3 w-24" />
        <Skeleton className="h-3 w-full max-w-md" />
        <Skeleton className="h-3 w-3/4" />
      </div>
      <div className="flex items-center gap-2" aria-hidden>
        <Skeleton className="size-3.5 rounded-sm" />
        <Skeleton className="h-3 w-44" />
      </div>
      <div className="flex justify-end" aria-hidden>
        <Skeleton className="h-12 w-1/3 rounded-2xl rounded-br-md" />
      </div>
      <div className="flex flex-col gap-1.5" aria-hidden>
        <Skeleton className="h-3 w-20" />
        <Skeleton className="h-3 w-full max-w-lg" />
        <Skeleton className="h-3 w-2/3" />
      </div>
    </>
  );
}

/** Assistant message body — Comark-rendered markdown (async render keeps the
 *  last frame while streaming, so the message never blanks mid-update).
 *  While streaming, the cursor rides the tail of the last rendered block
 *  (`.md-streaming > :last-child::after`) instead of a detached span. */
function AssistantMarkdown({ text, streaming }: { text: string; streaming: boolean }) {
  const html = useAgentMarkdown(text, streaming);
  return (
    <div
      className={`md${streaming && html ? " md-streaming" : ""}`}
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}

type MessageItemProps = {
  message: ChatItem;
  streamingId: number | null;
  display: DisplaySettings;
  expanded: Record<number, boolean>;
  onToggle: (id: number, open: boolean) => void;
  onCopy: (text: string) => void;
};

/** Thinking trace row. While streaming and expanded, the content pane
 *  stickies to the bottom as new reasoning deltas arrive — unless the user
 *  has scrolled up to read, in which case we stop following until they
 *  return near the bottom (the standard terminal-follow heuristic). */
function ThinkingTrace({
  message,
  streaming,
  expanded,
  display,
  onToggle,
}: {
  message: ChatItem;
  streaming: boolean;
  expanded: Record<number, boolean>;
  display: DisplaySettings;
  onToggle: (id: number, open: boolean) => void;
}) {
  const { t } = useTranslation("agent");
  const open = expanded[message.id] ?? !display.collapse_thinking;
  const contentRef = useRef<HTMLDivElement | null>(null);
  const followRef = useRef(true);

  // A user scroll (anywhere but the very bottom) suspends following; landing
  // near the bottom (within a small margin, covering wheel overshoot and
  // programmatic clamping) resumes it.
  const handleScroll = useCallback(() => {
    const el = contentRef.current;
    if (!el) return;
    followRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
  }, []);

  useLayoutEffect(() => {
    const el = contentRef.current;
    if (!el || !streaming || !open || !followRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [message.text, streaming, open]);

  return (
    <TraceCollapsible open={open} onOpenChange={(next) => onToggle(message.id, next)}>
      <TraceCollapsibleTrigger>
        <TraceLine status={streaming ? "running" : undefined}>
          <TraceIcon>
            <Brain className="size-3.5" />
          </TraceIcon>
          <TraceTitle>{streaming ? t("thinking.streaming") : t("thinking.done")}</TraceTitle>
          <TraceDescription>{formatTime(message.time)}</TraceDescription>
        </TraceLine>
      </TraceCollapsibleTrigger>
      <TraceCollapsibleContent className="text-xs">
        <div ref={contentRef} onScroll={handleScroll} className="max-h-64 overflow-y-auto">
          <div className="whitespace-pre-wrap">{message.text}</div>
        </div>
      </TraceCollapsibleContent>
    </TraceCollapsible>
  );
}

/** Memoized per-row: streaming deltas change only the one streaming item's
 *  identity (see appendStreamDelta's immutability note), so every other row
 *  bails here instead of re-running markdown/tool rendering per token. All
 *  props must keep stable identities across renders for this to hold. */
const MessageItem = memo(function MessageItem({ message, streamingId, display, expanded, onToggle, onCopy }: MessageItemProps) {
  const { t } = useTranslation("agent");
  const isStreaming = message.id === streamingId;

  if (message.role === "user") {
    const attached = parseContextMessage(message.text);
    return (
      <div className="flex justify-end">
        <div className="max-w-[85%] rounded-2xl rounded-br-md border border-primary/25 bg-primary/10 px-3.5 py-2.5 text-sm whitespace-pre-wrap sm:max-w-[75%]">
          {attached?.text ?? message.text}
          {attached && <details className="mt-2 whitespace-normal border-t pt-2 text-xs">
            <summary className="cursor-pointer">{t("message.attachedRefs", { count: attached.resources.length })}</summary>
            <div className="mt-2 flex max-h-64 flex-col gap-2 overflow-y-auto">
              {attached.resources.map((resource, index) => <details key={index}>
                <summary className="cursor-pointer">{contextKindLabel[resource.kind]} · {resource.title}</summary>
                <p className="break-all text-muted-foreground">{resource.scope} · {resource.source}</p>
                {resource.kind === "image" && resource.content.startsWith("data:image/") ? <img src={resource.content} alt={resource.title} className="mt-1 max-h-64 max-w-full object-contain" /> : <pre className="mt-1 whitespace-pre-wrap break-words">{resource.content}</pre>}
              </details>)}
            </div>
          </details>}
        </div>
      </div>
    );
  }

  if (message.role === "assistant") {
    return (
      <div className="group min-w-0">
        <div className="mb-0.5 flex items-center gap-2 text-[11px] text-muted-foreground">
          <span className="font-medium">{isStreaming ? t("message.generating") : t("message.assistant")}</span>
          {isStreaming && <span className="size-1.5 animate-pulse rounded-full bg-sky-400" />}
          <span>{formatTime(message.time)}</span>
          {message.usage && <span className="truncate">{message.usage}</span>}
          <button
            type="button"
            className="ml-auto shrink-0 opacity-0 transition hover:text-foreground group-hover:opacity-100"
            aria-label={t("message.copyReply")}
            onClick={() => onCopy(message.text)}
          >
            <Copy className="size-3" />
          </button>
        </div>
        <IntelligentResponse text={message.text} streaming={isStreaming} fallback={<AssistantMarkdown text={message.text} streaming={isStreaming} />} />
      </div>
    );
  }

  if (message.role === "thinking") {
    return <ThinkingTrace message={message} streaming={isStreaming} expanded={expanded} display={display} onToggle={onToggle} />;
  }

  if (message.role === "tool") {
    if (message.kind === "tool_call") {
      const { name, input, inputJson } = parseToolCall(message.text);
      const open = expanded[message.id] ?? !display.collapse_tool_calls;
      return (
        <TraceCollapsible open={open} onOpenChange={(next) => onToggle(message.id, next)}>
          <TraceCollapsibleTrigger>
            <TraceLine status={isStreaming ? "running" : undefined}>
              <TraceIcon>
                <Wrench className="size-3.5" />
              </TraceIcon>
              <TraceTitle>{name}</TraceTitle>
              {input && (
                <TraceDescription className="min-w-0 shrink max-w-[min(32rem,55vw)] truncate text-xs">
                  {inputJson ? <ToolPayloadPreview value={inputJson} /> : preview(input)}
                </TraceDescription>
              )}
            </TraceLine>
          </TraceCollapsibleTrigger>
          {input && (
            <TraceCollapsibleContent className="max-h-48 overflow-y-auto font-mono text-[11px]">
              <ToolPayloadView value={inputJson} fallback={input} />
            </TraceCollapsibleContent>
          )}
        </TraceCollapsible>
      );
    }
    if (message.kind === "tool_result") {
      const { ok, content } = parseToolResult(message.text);
      const resultJson = parseMaybeJson(content);
      const open = expanded[message.id] ?? !display.collapse_tool_results;
      return (
        <TraceCollapsible open={open} onOpenChange={(next) => onToggle(message.id, next)}>
          <TraceCollapsibleTrigger>
            <TraceLine status={ok ? undefined : "error"}>
              <TraceIcon>
                {ok ? <CheckCircle2 className="text-emerald-500" /> : <XCircle />}
              </TraceIcon>
              <TraceTitle>{ok ? t("message.result") : t("message.failed")}</TraceTitle>
              {content && (
                <TraceDescription className="min-w-0 shrink max-w-[min(32rem,55vw)] truncate text-xs">
                  {resultJson ? <ToolPayloadPreview value={resultJson} /> : preview(content)}
                </TraceDescription>
              )}
            </TraceLine>
          </TraceCollapsibleTrigger>
          {content && (
            <TraceCollapsibleContent className="max-h-48 overflow-y-auto font-mono text-[11px]">
              {resultJson !== undefined ? (
                <ToolPayloadView value={resultJson} fallback={content} />
              ) : (
                <div className={cn("whitespace-pre-wrap", !ok && "text-destructive")}>{content}</div>
              )}
            </TraceCollapsibleContent>
          )}
        </TraceCollapsible>
      );
    }
    return (
      <TraceLine>
        <TraceIcon>
          <Terminal />
        </TraceIcon>
        <TraceTitle>{message.text}</TraceTitle>
      </TraceLine>
    );
  }

  if (message.role === "error") {
    return (
      <div className="flex items-start gap-2.5 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-destructive">
        <AlertTriangle className="mt-0.5 size-4 shrink-0" />
        <pre className="min-w-0 flex-1 font-sans text-xs whitespace-pre-wrap">{message.text}</pre>
      </div>
    );
  }

  if (message.role === "system") {
    const label =
      message.origin === "agent"
        ? message.originFrom
          ? t("message.agentFromLabel", { from: message.originFrom })
          : t("message.agentLabel")
        : t("message.systemLabel");
    return (
      <div className="mx-auto max-w-[85%] rounded-lg border border-border/60 bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
        <span className="mr-2 font-medium">{label}</span>
        <span className="whitespace-pre-wrap">{message.text}</span>
      </div>
    );
  }

  return <div className="text-center text-[11px] text-muted-foreground">{message.text}</div>;
});

/** The transcript viewport, extracted so it can be frozen by element
 *  identity: AgentWorkspace memoizes this element and reuses the committed
 *  one while its host tab is occluded (see the freeze gate in
 *  AgentWorkspace). Consumes no ambient context on purpose — a context
 *  update inside would defeat the element-identity bailout. */
type TranscriptAreaProps = {
  historyLoading: boolean;
  hiddenCount: number;
  blocks: ReturnType<typeof groupTraceSteps>;
  streamingId: number | null;
  display: DisplaySettings;
  expanded: Record<number, boolean>;
  onToggle: (id: number, open: boolean) => void;
  onCopy: (text: string) => void;
  compaction?: CompactionView;
  compactionKey: string;
  empty: boolean;
  loadEarlier: () => void;
  atBottom: boolean;
  onScrollToBottom: () => void;
  setViewport: (node: HTMLDivElement | null) => void;
};

function TranscriptArea({ historyLoading, hiddenCount, blocks, streamingId, display, expanded, onToggle, onCopy, compaction, compactionKey, empty, loadEarlier, atBottom, onScrollToBottom, setViewport }: TranscriptAreaProps) {
  const { t } = useTranslation("agent");
  return <div className="relative flex min-h-0 flex-1">
    <ScrollArea viewportRef={setViewport} className="min-h-0 flex-1" contentClassName="space-y-3 p-3 sm:p-4">
      {historyLoading ? (
        <TranscriptSkeleton />
      ) : (
        <>
          {hiddenCount > 0 && (
            <div className="flex justify-center pb-2">
              <Button size="xs" variant="outline" onClick={loadEarlier}>
                <ArrowUp />
                {t("transcript.loadEarlier", { count: hiddenCount })}
              </Button>
            </div>
          )}
          {blocks.map((block) => {
            const renderItem = (message: ChatItem) => (
              <MessageItem
                key={message.id}
                message={message}
                streamingId={streamingId}
                display={display}
                expanded={expanded}
                onToggle={onToggle}
                onCopy={onCopy}
              />
            );
            return "trace" in block ? (
              // Trace lists start at the same edge as assistant
              // text — the avatar indent they used to clear is gone.
              <Trace key={block.trace[0].id}>
                {block.trace.map(renderItem)}
              </Trace>
            ) : (
              renderItem(block.message)
            );
          })}
          {compaction && <CompactionPanel key={compactionKey} compaction={compaction} />}
          {empty && (
            <div className="p-8 text-center text-sm text-muted-foreground">{t("transcript.empty")}</div>
          )}
        </>
      )}
    </ScrollArea>
    {!atBottom && (
      <button
        type="button"
        aria-label={t("transcript.scrollToBottom")}
        onClick={onScrollToBottom}
        className="absolute right-4 bottom-4 grid size-8 place-items-center rounded-full border bg-popover text-muted-foreground shadow-lg hover:bg-accent hover:text-foreground"
      >
        <ArrowDown className="size-4" />
      </button>
    )}
  </div>;
}

export type AgentWorkspaceProps = {
  mode?: AgentWorkspaceMode;
  /** The active agent editor tab's slot DOM node; null while no agent tab
   *  is active (the detached fallback keeps the subtree mounted). */
  dockedSlot: HTMLDivElement | null;
  contextTarget?: ReactNode;
  agents: AgentInfo[];
  activeAgent: string;
  /** False while the host editor tab is occluded (keep-alive hidden). The
   *  transcript then renders from a frozen snapshot instead of tracking
   *  every runtime tick, and catches up on reactivation. */
  active?: boolean;
  statuses: Record<string, string>;
  messages: ChatItem[];
  queuedMessages?: QueuedMessage[];
  compaction?: CompactionView;
  /** True while the active agent's session history is being fetched;
   *  renders chat-shaped skeleton placeholders instead of the transcript. */
  historyLoading: boolean;
  streaming: ChatItem | null;
  usage: { input: number; output: number; cache: number } | null;
  display: DisplaySettings;
  draft: string;
  busy: string | null;
  /** Cached catalog rows (all providers) for the composer model switcher. */
  modelCatalog: ModelRow[];
  /** Strategy groups for the same switcher. */
  modelGroups: ModelGroup[];
  /** Group / switch reason of the active agent, once read. */
  modelInfo?: AgentModelInfo | null;
  /** Fetches the catalog once; the switcher awaits it before opening so
   *  the list never shows a stale empty state. */
  onLoadModelCatalog: () => Promise<void>;
  /** Hot-swaps the agent's model to a `provider:model` spec. */
  onChangeModel: (path: string, spec: string) => Promise<void>;
  /** Effective reasoning effort for the active agent (`undefined` = not
   *  loaded yet, `null` = the model has no thinking support). */
  agentEffort?: string | null;
  /** Re-reads the effective effort; called when the active agent changes
   *  and after a model switch. */
  onRefreshEffort: () => void;
  /** Sets the per-agent reasoning-effort override. */
  onChangeEffort: (path: string, effort: string) => Promise<void>;
  onDraftChange: (value: string) => void;
  onSendMessage: (context?: string) => Promise<boolean>;
  /** 终止当前回复(POST /agents/{id}/cancel)。回合进行中发送按钮变成
   *  终止键;取消后后端发 LifecycleChanged(Cancelled),composer 露出
   *  「已终止」状态直到下一个回合。 */
  onCancel: () => void;
  /** 压缩对话(POST /agents/{id}/compact)——composer 内的 Archive 图标。 */
  onCompact: () => void;
  /** Open view windows (paths) — mirrored into workbench agent tabs by
   *  the shell; shown here in the merged picker. */
  openTabs: string[];
  onSelectAgent: (path: string) => void;
  /** 关闭当前标签页——纯视图操作。virtual-actor 模式下实例归 daemon
   *  所有,空闲 TTL 到期后自动钝化;这里绝不调用 shutdown。 */
  onCloseAgent: (path: string) => void;
  onSpawn: () => void;
  /** Persisted identities (GET /storage/agents) backing the merged
   *  agent picker: resume targets whether or not an instance is live. */
  storedAgents: StoredAgent[];
  /** Server-side identity search (debounced by the caller's picker). */
  onSearchStoredAgents: (query: string) => void;
  /** Activates a stored identity (switch if live, respawn otherwise)
   *  and makes it the active tab. */
  onResumeAgent: (agent: StoredAgent) => void;
  onOpenDag: () => void;
  onOpenFlow: () => void;
};

export function AgentWorkspace(props: AgentWorkspaceProps) {
  const { t } = useTranslation("agent");
  const basket = useContextBasket();
  const sendMessage = async () => {
    const resources = basket?.resources ?? [];
    if (await props.onSendMessage(serializeContext(resources))) basket?.clearSent(resources);
  };
  const {
    dockedSlot,
    agents,
    activeAgent,
    statuses,
    messages,
    historyLoading,
    streaming,
    usage,
    display,
    draft,
    busy,
    modelCatalog,
    modelGroups,
    modelInfo,
  } = props;

  // Off-document container that keeps the workspace subtree mounted while
  // no agent editor tab hosts it.
  const detachedRef = useRef<HTMLDivElement | null>(null);
  if (!detachedRef.current && typeof document !== "undefined") {
    detachedRef.current = document.createElement("div");
  }

  const target = dockedSlot ?? detachedRef.current!;
  const [expanded, setExpanded] = useState<Record<number, boolean>>({});
  const [agentPickerOpen, setAgentPickerOpen] = useState(false);
  // Server-side identity search: keystrokes debounce into one bounded
  // `GET /storage/agents?q=…` page instead of loading the whole table.
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const searchStoredDebounced = (query: string) => {
    if (searchTimer.current) clearTimeout(searchTimer.current);
    searchTimer.current = setTimeout(() => props.onSearchStoredAgents(query), 250);
  };
  useEffect(() => () => { if (searchTimer.current) clearTimeout(searchTimer.current); }, []);
  const [atBottom, setAtBottom] = useState(true);
  const [messageWindow, setMessageWindow] = useState(() => ({
    length: messages.length,
    start: Math.max(0, messages.length - DEFAULT_WINDOW),
  }));
  const transcriptRef = useRef<HTMLDivElement>(null);
  // The transcript subtree remounts whenever its portal target changes
  // (standby→docked slot, float collapse/expand), replacing the viewport
  // element. A plain ref would leave the scroll listener on the dead
  // element, so the mounted node doubles as reactive state to re-key the
  // listener effect below.
  const [transcriptNode, setTranscriptNode] = useState<HTMLDivElement | null>(null);
  const setTranscriptViewport = useCallback((node: HTMLDivElement | null) => {
    transcriptRef.current = node;
    setTranscriptNode(node);
  }, []);
  const atBottomRef = useRef(true);
  const windowStartRef = useRef(0);
  const pendingAnchorRef = useRef<{ scrollTop: number; scrollHeight: number } | null>(null);

  // Adjust before rendering children. Doing this in an effect first mounts
  // the entire fetched history (Markdown, tool payloads and DOM included),
  // blocking every workbench panel before the tail window can take effect.
  const windowStart = messageWindow.length === messages.length
    ? messageWindow.start
    : atBottomRef.current
      ? Math.max(0, messages.length - DEFAULT_WINDOW)
      : Math.min(messageWindow.start, Math.max(0, messages.length - 1));
  if (messageWindow.length !== messages.length) {
    setMessageWindow({ length: messages.length, start: windowStart });
  }
  windowStartRef.current = windowStart;

  const activeInfo = agents.find((agent) => agent.path === activeAgent);
  const running = statusLabel(statuses[activeAgent]);

  const toggleExpand = useCallback((id: number, open: boolean) => {
    setExpanded((current) => ({ ...current, [id]: open }));
  }, []);

  // Stable copy callback — MessageItem is memoized and an inline closure
  // here would break every row's memo on every render.
  const copyMessage = useCallback((text: string) => {
    void copyText(text);
  }, []);

  const applyWindowStart = useCallback((next: number) => {
    windowStartRef.current = next;
    setMessageWindow({ length: messages.length, start: next });
  }, [messages.length]);

  const loadEarlier = useCallback(() => {
    const viewport = transcriptRef.current;
    const next = Math.max(0, windowStartRef.current - LOAD_CHUNK);
    if (next < windowStartRef.current && viewport) {
      pendingAnchorRef.current = { scrollTop: viewport.scrollTop, scrollHeight: viewport.scrollHeight };
    }
    applyWindowStart(next);
  }, [applyWindowStart]);

  const scrollToBottom = () => {
    applyWindowStart(Math.max(0, messages.length - DEFAULT_WINDOW));
    requestAnimationFrame(() => {
      transcriptRef.current?.scrollTo({ top: transcriptRef.current.scrollHeight, behavior: "smooth" });
    });
  };

  // Restore the scroll position after prepending earlier messages.
  useLayoutEffect(() => {
    const anchor = pendingAnchorRef.current;
    if (!anchor) return;
    pendingAnchorRef.current = null;
    const viewport = transcriptRef.current;
    if (viewport) {
      viewport.scrollTop = anchor.scrollTop + viewport.scrollHeight - anchor.scrollHeight;
    }
  }, [windowStart]);

  useEffect(() => {
    if (atBottomRef.current) {
      transcriptRef.current?.scrollTo({ top: transcriptRef.current.scrollHeight });
    }
  }, [messages.length, streaming?.text]);

  useEffect(() => {
    const viewport = transcriptNode;
    if (!viewport) return;
    const onScroll = () => {
      const bottom = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 48;
      atBottomRef.current = bottom;
      setAtBottom(bottom);
      if (!bottom && viewport.scrollTop <= 32 && windowStartRef.current > 0 && !pendingAnchorRef.current) {
        loadEarlier();
      }
    };
    viewport.addEventListener("scroll", onScroll, { passive: true });
    return () => viewport.removeEventListener("scroll", onScroll);
  }, [transcriptNode, loadEarlier]);

  // A fresh viewport always starts at the top of its content; re-pin it to
  // the latest message so the remount (portal target swap, float expand)
  // does not strand the user above a stale scroll offset.
  useLayoutEffect(() => {
    if (!transcriptNode) return;
    transcriptNode.scrollTop = transcriptNode.scrollHeight;
    atBottomRef.current = true;
    setAtBottom(true);
  }, [transcriptNode]);

  useEffect(() => {
    const onClick = (event: MouseEvent) => {
      const anchor = event.target instanceof Element ? event.target.closest("a[href]") : null;
      if (anchor instanceof HTMLAnchorElement && target.contains(anchor) && /^(?:wiki|bib):\/\//i.test(anchor.getAttribute("href") ?? "")) {
        event.preventDefault();
        openResourceLink(anchor.getAttribute("href")!, anchor.textContent?.trim() ?? "");
        return;
      }
      const button = event.target instanceof HTMLElement ? event.target.closest("[data-copy-code]") : null;
      if (!(button instanceof HTMLElement) || !target.contains(button)) return;
      const code = button.closest(".md-code")?.querySelector("pre");
      if (!code) return;
      void navigator.clipboard.writeText(code.textContent ?? "");
      button.textContent = t("transcript.copiedCode");
      window.setTimeout(() => {
        button.textContent = t("transcript.copyCode");
      }, 1400);
    };
    document.addEventListener("click", onClick);
    return () => document.removeEventListener("click", onClick);
  }, [target]);

  // `[@citekey]` marks in assistant messages: hover/focus shows the library
  // record, click opens it (same handler as the wiki reading view).
  useEffect(() => attachCitationHoverCards(target), [target]);

  // Picker groups over the three visibility classes: open tabs (views),
  // live-but-unopened instances, and dormant stored identities. The
  // stored page is bounded — dedupe by path and live id so an agent
  // whose record fell outside the page cannot render twice.
  const livePaths = new Set(agents.map((agent) => agent.path));
  const openSet = new Set(props.openTabs);
  const liveUnopened = agents.filter((agent) => !openSet.has(agent.path));
  const storedOnly = props.storedAgents.filter((stored) => {
    if (agents.some((agent) => agent.agent_id === stored.id)) return false;
    return !livePaths.has(stored.name);
  });

  const clampedStart = Math.min(windowStart, Math.max(0, messages.length - 1));
  // Memoized so the trace grouping can key on a stable array identity: the
  // messages array is replaced per token, but the slice only moves when the
  // visible window actually does.
  const visibleMessages = useMemo(
    () => messages.slice(clampedStart, clampedStart + MAX_WINDOW),
    [messages, clampedStart],
  );
  const hiddenCount = clampedStart;
  // Trace grouping walks every visible row; without the memo it re-ran per
  // token even though the window (and its rows) had not changed.
  const traceBlocks = useMemo(() => groupTraceSteps(visibleMessages), [visibleMessages]);

  // Freeze gate: while this workspace's editor tab is occluded (keep-alive
  // hidden), hand React the same transcript element it already committed —
  // an identical element reference bails out of the whole subtree, so
  // hidden transcripts stop rendering streams entirely and catch up on
  // reactivation. Safe because the transcript subtree consumes no ambient
  // context; every input below is prop-fed.
  const active = props.active !== false;
  const liveTranscript: TranscriptAreaProps = {
    historyLoading,
    hiddenCount,
    blocks: traceBlocks,
    streamingId: streaming?.id ?? null,
    display,
    expanded,
    onToggle: toggleExpand,
    onCopy: copyMessage,
    compaction: props.compaction,
    compactionKey: activeAgent,
    empty: !messages.length && !streaming && !props.compaction,
    loadEarlier,
    atBottom,
    onScrollToBottom: scrollToBottom,
    setViewport: setTranscriptViewport,
  };
  const frozenTranscriptRef = useRef<TranscriptAreaProps | null>(null);
  if (active) frozenTranscriptRef.current = null;
  else frozenTranscriptRef.current ??= liveTranscript;
  const transcriptInputs = active ? liveTranscript : frozenTranscriptRef.current!;
  const transcriptElement = useMemo(() => <TranscriptArea {...transcriptInputs} />, [transcriptInputs]);

  const searchToggle = (
    <Button
      size="icon-sm"
      variant={agentPickerOpen ? "default" : "ghost"}
      aria-label={t("picker.searchAgents")}
      aria-expanded={agentPickerOpen}
      title={agentPickerOpen ? t("picker.closeSearch") : t("picker.openSearch")}
      onClick={() => {
        if (!agentPickerOpen) props.onSearchStoredAgents("");
        setAgentPickerOpen((open) => !open);
      }}
    >
      <Search />
    </Button>
  );

  const content = (
    <div className="flex min-h-0 flex-1 flex-col" data-agent-workspace={activeAgent}>
      <div className="flex h-8 shrink-0 items-center gap-2 border-b px-1.5 text-xs text-muted-foreground">
        {searchToggle}
        <span className="truncate">{activeAgent || t("header.noAgentOpen")}</span>
        {activeAgent && (
          <>
            <span>·</span>
            <span className="shrink-0">{activeInfo?.model ?? t("header.noModel")}</span>
            <span>·</span>
            <AgentStatusIcon status={statuses[activeAgent]} />
            <span className="shrink-0">{running}</span>
            {usage && (
              <TokenUsageBadge usage={usage} className="ml-auto hidden shrink-0 sm:inline-flex" />
            )}
          </>
        )}
      </div>

      {agentPickerOpen && (
          <CommandDialog
            open
            onOpenChange={setAgentPickerOpen}
            title={t("picker.searchAgents")}
            description={t("picker.placeholder")}
            className="sm:max-w-xl"
          >
            <Command loop>
              <CommandInput
                autoFocus
                placeholder={t("picker.placeholder")}
                onValueChange={(value) => searchStoredDebounced(value)}
              />
              <CommandList className="max-h-[min(20rem,50vh)]">
                <CommandEmpty>{t("picker.empty")}</CommandEmpty>
                <CommandGroup heading={t("picker.newGroup")}>
                  <CommandItem
                    key="new-agent"
                    value="新建 agent new spawn create"
                    onSelect={() => {
                      setAgentPickerOpen(false);
                      props.onSpawn();
                    }}
                  >
                    <Plus className="size-3.5" />
                    <span>{t("picker.newAgent")}</span>
                  </CommandItem>
                </CommandGroup>
                <CommandGroup heading={t("picker.openGroup")}>
                  {props.openTabs.map((path) => {
                    return (
                      <CommandItem
                        key={path}
                        value={`打开 ${leafName(path)} ${path}`}
                        data-checked={path === activeAgent ? "true" : undefined}
                        onSelect={() => {
                          props.onSelectAgent(path);
                          setAgentPickerOpen(false);
                        }}
                      >
                        <AgentStatusIcon status={statuses[path] ?? "idle"} />
                        <span className="truncate">{leafName(path)}</span>
                        <span title={path} className="min-w-0 truncate pl-2 text-xs text-muted-foreground">
                          {path}
                        </span>
                      </CommandItem>
                    );
                  })}
                </CommandGroup>
                <CommandGroup heading={t("picker.runningGroup")}>
                  {liveUnopened.map((agent) => (
                    <CommandItem
                      key={agent.path}
                      value={`打开 ${leafName(agent.path)} ${agent.path}`}
                      onSelect={() => {
                        props.onSelectAgent(agent.path);
                        setAgentPickerOpen(false);
                      }}
                    >
                      <AgentStatusIcon status={statuses[agent.path]} />
                      <span className="truncate">{leafName(agent.path)}</span>
                      <span title={agent.path} className="min-w-0 truncate pl-2 text-xs text-muted-foreground">
                        {agent.path}
                      </span>
                    </CommandItem>
                  ))}
                </CommandGroup>
                <CommandGroup heading={t("picker.storedGroup")}>
                  {storedOnly.map((stored) => (
                    <CommandItem
                      key={stored.id}
                      value={`恢复 ${stored.name}`}
                      onSelect={() => {
                        setAgentPickerOpen(false);
                        void props.onResumeAgent(stored);
                      }}
                    >
                      <CircleDashed className="size-3 shrink-0 text-muted-foreground" />
                      <span className="truncate">{leafName(stored.name)}</span>
                      <span title={stored.name} className="min-w-0 truncate pl-2 text-xs text-muted-foreground">
                        {stored.name}
                      </span>
                    </CommandItem>
                  ))}
                </CommandGroup>
              </CommandList>
            </Command>
          </CommandDialog>
      )}

      {activeAgent ? (
        <>
          {transcriptElement}

          {!!props.queuedMessages?.length && (
            <section aria-label={t("queued.ariaLabel")} className="mx-3 mt-2 shrink-0 overflow-hidden rounded-lg border border-primary/20 bg-primary/5">
              <div className="flex items-center gap-2 px-3 py-2 text-xs text-muted-foreground" role="status"><CircleDashed className="size-3.5" aria-hidden="true" />{t("queued.title")}<span className="tabular-nums">{props.queuedMessages.length}</span></div>
              <ol className="max-h-40 space-y-2 overflow-y-auto px-3 pb-3">
                {props.queuedMessages.map((item, index) => {
                  const parsed = parseContextMessage(item.text);
                  return <li key={item.id} className="rounded-md border bg-background/60 px-2.5 py-2 text-xs">
                    <div className="mb-1 flex items-center justify-between gap-2 text-[10px] text-muted-foreground"><span>{t("queued.messageN", { n: index + 1 })}</span><span>{item.status === "sending" ? t("queued.sending") : t("queued.queuedWaiting")}</span></div>
                    <p className="max-h-24 overflow-y-auto whitespace-pre-wrap leading-relaxed [overflow-wrap:anywhere]">{parsed?.text ?? item.text}</p>
                    {!!parsed?.resources.length && <p className="mt-1 text-[10px] text-muted-foreground">{t("queued.attachedRefs", { count: parsed.resources.length })}</p>}
                  </li>;
                })}
              </ol>
            </section>
          )}
          <ContextBasket actions={props.contextTarget} />
          <AgentComposer
            activeAgent={activeAgent}
            draft={draft}
            busy={busy}
            streamingActive={streaming !== null}
            status={statuses[activeAgent]}
            currentModelSpec={activeInfo?.model ?? null}
            modelCatalog={modelCatalog}
            modelGroups={modelGroups}
            modelInfo={modelInfo}
            onLoadModelCatalog={props.onLoadModelCatalog}
            onChangeModel={props.onChangeModel}
            agentEffort={props.agentEffort}
            onRefreshEffort={props.onRefreshEffort}
            onChangeEffort={props.onChangeEffort}
            onDraftChange={props.onDraftChange}
            onSend={sendMessage}
            onCancel={props.onCancel}
            onCompact={props.onCompact}
            onOpenDag={props.onOpenDag}
          />
        </>
      ) : (
        <div className="grid min-h-0 flex-1 place-items-center px-6 text-center text-sm text-muted-foreground">
          {t("workspace.selectAgent")}
        </div>
      )}

    </div>
  );

  return (
    <>
      {createPortal(content, target)}
    </>
  );
}
