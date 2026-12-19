import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  ArrowDown,
  ArrowRight,
  ArrowUp,
  Brain,
  CheckCircle2,
  ChevronRight,
  Copy,
  GitFork,
  GitBranch,
  LoaderCircle,
  Terminal,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import i18next from "@/i18n";
import { ContextPreview, parseContextMessage, parseSelectionReplacement, contextKindLabel, type ContextResource } from "@/features/context";
import { AgentFileLinks, type AgentFileLink } from "./agent-link-card";
import { attachCitationHoverCards } from "@/features/wiki/citation-hover-card";
import { AgentMarkdownBody, useAgentMarkdown } from "./agent-markdown";
import { IntelligentResponse } from "./intelligent-response";
import type { ChatItem } from "@/types";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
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
  type DisplaySettings,
  copyText,
  preview,
  statusLabel,
} from "./agent";
import { ToolPayloadPreview, ToolPayloadView, parseMaybeJson } from "./agent-json";
import { CompactionRow } from "./compaction-row";
import { buildRailItems, useRailItems, MESSAGE_ATTR, type RailItems } from "./rail/rail-items";
import { TranscriptRail } from "./rail/message-rail";
import { WorkContainer, getToolCallIcon, isAgentWorkingStatus, parseToolCall, parseToolResult } from "./work-container";

/** Sliding-window transcript rendering: only the tail of the message list
 *  stays mounted; earlier messages load on demand (button or scroll-to-top). */
function HistoryAttachment({ resource, imagePath }: { resource: ContextResource; imagePath?: string }) {
  const [open, setOpen] = useState(false);
  return <details onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">{contextKindLabel[resource.kind]} · {resource.title}</summary>
    <p className="break-all text-muted-foreground">{resource.scope} · {resource.source}</p>
    {open && <ContextPreview resource={resource} imagePath={imagePath} />}
  </details>;
}

export const DEFAULT_WINDOW = 60;
export const LOAD_CHUNK = 80;
export const MAX_WINDOW = 500;

function formatTime(time: number) {
  return new Date(time).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** Consecutive reasoning/tool steps render as one Trace list; text
 *  messages sit between Trace lists (the shadcn whole-turn shape). */
export type TranscriptBlock = { message: ChatItem } | { trace: ChatItem[] };

export function groupTraceSteps(messages: ChatItem[]): TranscriptBlock[] {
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
export function TranscriptSkeleton() {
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
export function AssistantMarkdown({ text, streaming }: { text: string; streaming: boolean }) {
  const html = useAgentMarkdown(text, streaming);
  return <AgentMarkdownBody
    html={html}
    className={`md min-w-0 max-w-full [overflow-wrap:anywhere]${streaming && html ? " md-streaming" : ""}`}
  />;
}

type MessageItemProps = {
  message: ChatItem;
  streamingId: number | null;
  display: DisplaySettings;
  expanded: Record<number, boolean>;
  onToggle: (id: number, open: boolean) => void;
  onCopy: (text: string) => void;
  /** Start a branch of the conversation at the message above it. */
  onBranch?: (role: "user" | "assistant", text: string) => void;
  /** Fork a new chat from this assistant response. */
  onFork?: (message: ChatItem) => void;
  /** Hand the conversation through a message to another harness. Returns the
   *  row's control (a menu trigger), or nothing where that is not possible. */
  renderHandOff?: (message: ChatItem) => ReactNode;
  /** Open the source chat a "Forked from" divider names. */
  onOpenForkSource?: (sessionId: string) => void;
};

/** The row under a message: copy it, or start a branch/fork of the conversation
 *  from it. It stays out of sight until the message is hovered. */
function MessageActions({ copyLabel, onCopy, onBranch, onFork, handOff }: {
  copyLabel: string;
  onCopy: () => void;
  /** Absent while the message is still being written: there is nothing to branch from yet. */
  onBranch?: () => void;
  /** Absent while the response is running, or when the harness cannot fork. */
  onFork?: () => void;
  /** The harness hand-off control, built by the owner for this message. */
  handOff?: ReactNode;
}) {
  const { t } = useTranslation("agent");
  // Icon-only on every breakpoint: the padding stays so the hit target does not
  // shrink with the glyph, and the row's first button pulls back to the text edge.
  const action = "flex min-h-8 min-w-8 items-center justify-center rounded px-1.5 py-1 text-muted-foreground hover:text-foreground";
  return <div className="mt-0.5 flex items-center gap-1 opacity-0 transition focus-within:opacity-100 group-hover:opacity-100 md:gap-2">
    <button type="button" className={action} title={copyLabel} aria-label={copyLabel} onClick={onCopy}>
      <Copy className="size-3.5" />
    </button>
    {onBranch && <button type="button" className={action} title={t("message.createBranch")} aria-label={t("message.createBranch")} onClick={onBranch}>
      <GitBranch className="size-3.5" />
    </button>}
    {onFork && <button type="button" className={action} title={t("message.forkFromResponse")} aria-label={t("message.forkFromResponse")} onClick={onFork}>
      <GitFork className="size-3.5" />
    </button>}
    {handOff}
  </div>;
}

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
export const MessageItem = memo(function MessageItem({ message, streamingId, display, expanded, onToggle, onCopy, onBranch, onFork, renderHandOff, onOpenForkSource }: MessageItemProps) {
  const { t } = useTranslation("agent");
  const isStreaming = message.id === streamingId;

  if (message.compaction) return <CompactionRow compaction={message.compaction} />;

  if (message.forkedFrom) {
    const sourceMissing = Boolean(message.forkedFrom.sourceMissing);
    const sourceName = message.forkedFrom.sourceName?.trim() ?? "";
    const label = sourceMissing ? t("message.forkedFromUnknown") : t("message.forkedFrom");
    const content = sourceMissing ? (
      <span>{label}</span>
    ) : (
      <button
        type="button"
        disabled={!onOpenForkSource}
        onClick={() => onOpenForkSource?.(message.forkedFrom!.sessionId)}
        className="inline-flex min-w-0 max-w-[80%] items-center gap-1.5 rounded-full border border-border bg-foreground/5 px-2.5 py-1 text-xs hover:bg-foreground/10 disabled:hover:bg-foreground/5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <GitFork aria-hidden className="size-3.5 shrink-0" />
        <span className="shrink-0">{label}</span>
        {sourceName && <bdi className="min-w-0 truncate font-semibold text-foreground">{sourceName}</bdi>}
        {message.forkedFrom.sourceForked && <GitFork aria-hidden className="size-3 shrink-0 text-muted-foreground" />}
        {onOpenForkSource && <span aria-hidden className="inline-block shrink-0 rtl:rotate-180">›</span>}
      </button>
    );
    return (
      <div data-forked-from={message.forkedFrom.sessionId} className="flex items-center gap-3 py-2 text-xs text-muted-foreground">
        <span aria-hidden className="h-px min-w-6 flex-1 bg-border" />
        {content}
        <span aria-hidden className="h-px min-w-6 flex-1 bg-border" />
      </div>
    );
  }

  if (message.harnessSwitch) {
    const { from, to } = message.harnessSwitch;
    const badge = (harness: { name: string; icon?: ReactNode }, strong?: boolean) => (
      <span className={cn("inline-flex min-w-0 items-center gap-1", strong && "font-medium text-foreground")}>
        {harness.icon}
        <span className="truncate">{harness.name}</span>
      </span>
    );
    return (
      <div data-harness-switch={message.id} className="flex items-center gap-3 py-2 text-xs text-muted-foreground">
        <span aria-hidden className="h-px min-w-6 flex-1 bg-border" />
        <span className="inline-flex min-w-0 items-center gap-1.5">
          {badge(from)}
          <ArrowRight aria-hidden className="size-3 shrink-0 opacity-60" />
          {badge(to, true)}
        </span>
        <span className="sr-only">{t("message.harnessSwitched", { from: from.name, to: to.name })}</span>
        <span aria-hidden className="h-px min-w-6 flex-1 bg-border" />
      </div>
    );
  }

  if (message.role === "user") {
    const attached = parseContextMessage(message.text);
    return (
      <div {...{ [MESSAGE_ATTR]: message.id }} className="group flex flex-col items-end">
        <div className="max-w-[88%] rounded-2xl rounded-br-md border border-primary/25 bg-primary/10 px-3.5 py-2.5 text-sm whitespace-pre-wrap break-words sm:max-w-[75%]">
          {message.selectionIntent && <p className="mb-1 text-xs font-medium text-muted-foreground">
            {t(message.selectionIntent === "rewrite" ? "context:assistant.modeRewrite" : "context:assistant.modeAsk")}
          </p>}
          {attached?.text ?? message.text}
          {attached && <details className="mt-2 whitespace-normal border-t pt-2 text-xs">
            <summary className="cursor-pointer">{t("message.attachedRefs", { count: attached.resources.length })}</summary>
            <div className="mt-2 flex max-h-64 flex-col gap-2 overflow-y-auto">
              {attached.resources.map((resource, index) =>
                <HistoryAttachment key={index} resource={resource} imagePath={message.historyImagePaths?.[resource.id]} />)}
            </div>
          </details>}
        </div>
        {message.text.trim() && <MessageActions copyLabel={t("message.copyMessage")} onCopy={() => onCopy(attached?.text ?? message.text)}
          onBranch={isStreaming || !onBranch ? undefined : () => onBranch("user", message.text)}
          handOff={isStreaming ? undefined : renderHandOff?.(message)} />}
      </div>
    );
  }

  if (message.role === "assistant") {
    const replacement = message.selectionIntent === "rewrite" && !isStreaming
      ? parseSelectionReplacement(message.text) : null;
    return (
      <div {...{ [MESSAGE_ATTR]: message.id }} className="group min-w-0">
        <div className="mb-0.5 flex items-center gap-2 text-[11px] text-muted-foreground">
          <span className="font-medium">{isStreaming ? t("message.generating") : t("message.assistant")}</span>
          {isStreaming && <span className="size-1.5 animate-pulse rounded-full bg-sky-400" />}
          <span>{formatTime(message.time)}</span>
          {message.usage && <span className="truncate">{message.usage}</span>}
        </div>
        {replacement === null
          ? <IntelligentResponse text={message.text} streaming={isStreaming} fallback={<AssistantMarkdown text={message.text} streaming={isStreaming} />} />
          : <pre className="whitespace-pre-wrap break-words rounded border bg-muted/30 p-2 text-xs">
            {replacement || t("context:assistant.delete")}
          </pre>}
        {message.text.trim() && <MessageActions copyLabel={t("message.copyReply")} onCopy={() => onCopy(replacement ?? message.text)}
          onBranch={isStreaming || !onBranch ? undefined : () => onBranch("assistant", message.text)}
          onFork={isStreaming || !onFork || !message.forkable ? undefined : () => onFork(message)}
          handOff={isStreaming ? undefined : renderHandOff?.(message)} />}
      </div>
    );
  }

  if (message.role === "thinking") {
    return <ThinkingTrace message={message} streaming={isStreaming} expanded={expanded} display={display} onToggle={onToggle} />;
  }

  if (message.role === "tool") {
    if (message.kind === "tool_call") {
      const { name, input, inputJson } = parseToolCall(message.text);
      const title = message.label ?? name;
      const Icon = getToolCallIcon(name);
      if (!input) {
        return (
          <TraceLine status={isStreaming ? "running" : undefined}>
            <TraceIcon>
              <Icon className="size-3.5" />
            </TraceIcon>
            <TraceTitle>{title}</TraceTitle>
          </TraceLine>
        );
      }
      const open = expanded[message.id] ?? !display.collapse_tool_calls;
      return (
        <TraceCollapsible open={open} onOpenChange={(next) => onToggle(message.id, next)}>
          <TraceCollapsibleTrigger>
            <TraceLine status={isStreaming ? "running" : undefined}>
              <TraceIcon>
                <Icon className="size-3.5" />
              </TraceIcon>
              <TraceTitle>{title}</TraceTitle>
              <TraceDescription className="min-w-0 shrink max-w-[min(32rem,55vw)] truncate text-xs">
                {inputJson ? <ToolPayloadPreview value={inputJson} exclude={title} /> : preview(input)}
              </TraceDescription>
            </TraceLine>
          </TraceCollapsibleTrigger>
          <TraceCollapsibleContent className="text-xs">
            <ToolPayloadView value={inputJson} fallback={input} />
          </TraceCollapsibleContent>
        </TraceCollapsible>
      );
    }
    if (message.kind === "tool_result") {
      if (display.hide_tool_results) return null;
      const { ok, content } = parseToolResult(message.text);
      const resultJson = parseMaybeJson(content);
      if (!content) {
        return (
          <TraceLine status={ok ? undefined : "error"}>
            <TraceIcon>
              {ok ? <CheckCircle2 className="text-emerald-500" /> : <XCircle />}
            </TraceIcon>
            <TraceTitle>{ok ? t("message.result") : t("message.failed")}</TraceTitle>
          </TraceLine>
        );
      }
      const open = expanded[message.id] ?? !display.collapse_tool_results;
      return (
        <TraceCollapsible open={open} onOpenChange={(next) => onToggle(message.id, next)}>
          <TraceCollapsibleTrigger>
            <TraceLine status={ok ? undefined : "error"}>
              <TraceIcon>
                {ok ? <CheckCircle2 className="text-emerald-500" /> : <XCircle />}
              </TraceIcon>
              <TraceTitle>{ok ? t("message.result") : t("message.failed")}</TraceTitle>
              <TraceDescription className="min-w-0 shrink max-w-[min(32rem,55vw)] truncate text-xs">
                {resultJson ? <ToolPayloadPreview value={resultJson} /> : preview(content)}
              </TraceDescription>
            </TraceLine>
          </TraceCollapsibleTrigger>
          <TraceCollapsibleContent className="text-xs">
            <ToolPayloadView value={resultJson} fallback={content} error={!ok} />
          </TraceCollapsibleContent>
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
        <pre className="min-w-0 flex-1 font-sans text-xs whitespace-pre-wrap break-words">{message.text}</pre>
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
    const open = expanded[message.id] ?? false;
    return (
      <Collapsible
        open={open}
        onOpenChange={(next) => onToggle(message.id, next)}
        className="mx-auto max-w-[85%] rounded-lg border border-border/60 bg-muted/40 text-xs text-muted-foreground"
      >
        <CollapsibleTrigger
          type="button"
          className="flex w-full cursor-pointer items-center gap-1.5 px-3 py-1.5 text-left transition-colors hover:text-foreground"
        >
          <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", open && "rotate-90")} />
          <span className="shrink-0 font-medium">{label}</span>
          {!open && message.text && (
            <span className="min-w-0 truncate opacity-80">{preview(message.text)}</span>
          )}
        </CollapsibleTrigger>
        <CollapsibleContent>
          <div className="border-t border-border/40 px-3 py-2 whitespace-pre-wrap break-words">
            {message.text}
          </div>
        </CollapsibleContent>
      </Collapsible>
    );
  }

  return <div className="text-center text-[11px] text-muted-foreground">{message.text}</div>;
});

/** The transcript viewport, extracted so it can be frozen by element
 *  identity: AgentWorkspace memoizes this element and reuses the committed
 *  one while its host tab is occluded. Consumes no ambient context on
 *  purpose — a context update inside would defeat the element-identity
 *  bailout. */
export type TranscriptAreaProps = {
  historyLoading: boolean;
  hiddenCount: number;
  blocks: TranscriptBlock[];
  streamingId: number | null;
  agentWorking: boolean;
  /** True when paused for human approval/input; suppresses the generic working tail line. */
  awaitingInput?: boolean;
  display: DisplaySettings;
  expanded: Record<number, boolean>;
  onToggle: (id: number, open: boolean) => void;
  expandedWork: Record<number, boolean>;
  onToggleWork: (id: number, open: boolean) => void;
  onCopy: (text: string) => void;
  onBranch?: (role: "user" | "assistant", text: string) => void;
  onFork?: (message: ChatItem) => void;
  renderHandOff?: (message: ChatItem) => ReactNode;
  onOpenForkSource?: (sessionId: string) => void;
  empty: boolean;
  emptyMessage?: ReactNode;
  loadEarlier: () => void;
  atBottom: boolean;
  onScrollToBottom: () => void;
  setViewport: (node: HTMLDivElement | null) => void;
  /** Every prompt in the conversation; defaults to what the window mounts. */
  rail?: RailItems;
  onReveal?: (id: number) => void;
  autoHeight?: boolean;
  className?: string;
  viewportClassName?: string;
  contentClassName?: string;
  /** Optional label for the live tail activity line while waiting for output. */
  workingLabel?: string;
  /** Extra rows mounted after the last message — decision gates and other
   *  live controls that belong to the tail of the transcript. */
  trailing?: ReactNode;
};

export function TranscriptArea({
  historyLoading,
  hiddenCount,
  blocks,
  streamingId,
  agentWorking,
  awaitingInput = false,
  display,
  expanded,
  onToggle,
  expandedWork,
  onToggleWork,
  onCopy,
  onBranch,
  onFork,
  renderHandOff,
  onOpenForkSource,
  empty,
  emptyMessage,
  loadEarlier,
  atBottom,
  onScrollToBottom,
  setViewport,
  rail: railProp,
  onReveal,
  autoHeight,
  className,
  viewportClassName,
  contentClassName,
  workingLabel,
  trailing,
}: TranscriptAreaProps) {
  const [railViewport, setRailViewport] = useState<HTMLDivElement | null>(null);
  const setRailViewportRef = useCallback((node: HTMLDivElement | null) => {
    setViewport(node);
    setRailViewport(node);
  }, [setViewport]);
  const { t } = useTranslation("agent");
  const lastBlock = blocks[blocks.length - 1];
  const mountedRail = useMemo<RailItems>(
    () => buildRailItems(blocks.flatMap((block) => ("trace" in block ? block.trace : [block.message]))),
    [blocks],
  );
  const rail = railProp ?? mountedRail;
  const tailOwnsActivity = (() => {
    if (!lastBlock) return false;
    if (!("trace" in lastBlock)) {
      return Boolean(lastBlock.message.compaction?.running);
    }
    const hasTools = lastBlock.trace.some((item) => item.role === "tool");
    if (!hasTools) return false;
    const first = lastBlock.trace[0];
    const hasStreaming = streamingId !== null && lastBlock.trace.some((item) => item.id === streamingId);
    return hasStreaming || (agentWorking && !first.fromHistory);
  })();
  const showTailActivity = agentWorking && !awaitingInput && streamingId === null && !tailOwnsActivity;
  const body = historyLoading ? (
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
      {blocks.map((block, blockIndex) => {
        const renderItem = (message: ChatItem) => (
          <MessageItem
            key={message.id}
            message={message}
            streamingId={streamingId}
            display={display}
            expanded={expanded}
            onToggle={onToggle}
            onCopy={onCopy}
            onBranch={onBranch}
            onFork={onFork}
            renderHandOff={renderHandOff}
            onOpenForkSource={onOpenForkSource}
          />
        );
        if (!("trace" in block)) return renderItem(block.message);
        const first = block.trace[0];
        const hasTools = block.trace.some((item) => item.role === "tool");
        if (!hasTools) {
          // Pure thinking steps without tool calls stay inline as a Trace.
          return <Trace key={first.id}>{block.trace.map(renderItem)}</Trace>;
        }
        const isLast = blockIndex === blocks.length - 1;
        const hasStreaming = streamingId !== null && block.trace.some((item) => item.id === streamingId);
        const active = isLast && (hasStreaming || (agentWorking && !first.fromHistory));
        const nextBlock = blocks[blockIndex + 1];
        const settledAt =
          nextBlock && "message" in nextBlock && nextBlock.message.role === "assistant" && !nextBlock.message.fromHistory
            ? nextBlock.message.time
            : null;
        return (
          <WorkContainer
            key={first.id}
            items={block.trace}
            active={active}
            settledAt={settledAt}
            open={expandedWork[first.id] ?? false}
            onOpenChange={(next) => onToggleWork(first.id, next)}
          >
            <Trace>{block.trace.map(renderItem)}</Trace>
          </WorkContainer>
        );
      })}
      {empty && !showTailActivity && (
        <div className="p-6 text-center text-sm text-muted-foreground">{emptyMessage ?? t("transcript.empty")}</div>
      )}
      {showTailActivity && (
        <div
          data-transcript-activity="true"
          aria-live="polite"
          className="flex items-center gap-2 py-1 text-xs text-muted-foreground"
        >
          <LoaderCircle aria-hidden className="size-3.5 shrink-0 animate-spin" />
          <span className="shimmer">{workingLabel || t("work.working")}</span>
        </div>
      )}
      {trailing}
    </>
  );

  if (autoHeight) {
    return (
      <div className={cn("min-w-0", className)}>
        <div className={cn("space-y-3 p-3 sm:p-4", contentClassName)}>{body}</div>
      </div>
    );
  }

  return <div className={cn("relative flex min-h-0 flex-1", className)}>
    <ScrollArea viewportRef={setRailViewportRef} className="min-h-0 flex-1" viewportClassName={viewportClassName} contentClassName={cn("space-y-3 p-3 sm:p-4", contentClassName)}>
      {body}
    </ScrollArea>
    {!historyLoading && <TranscriptRail rail={rail} viewport={railViewport} mountedKey={blocks} onReveal={onReveal} />}
    {!atBottom && (
      <button
        type="button"
        aria-label={t("transcript.scrollToBottom")}
        onClick={onScrollToBottom}
        className="absolute right-4 bottom-4 grid size-10 place-items-center rounded-full border bg-popover text-muted-foreground shadow-lg hover:bg-accent hover:text-foreground md:size-8"
      >
        <ArrowDown className="size-4" />
      </button>
    )}
  </div>;
}

/**
 * Self-contained interactive transcript for embedded surfaces such as a wiki
 * agent cell. Reuses the exact same message rows, trace grouping, code copy,
 * citation hover cards and resource link handlers as `AgentWorkspace`.
 */
export function AgentTranscript({
  messages,
  historyLoading,
  streaming,
  status,
  display,
  onBranch,
  onFork,
  renderHandOff,
  onOpenForkSource,
  resolveFileLink,
  onFileLinkContextMenu,
  emptyMessage,
  autoHeight,
  className,
  viewportClassName,
  contentClassName,
  workingLabel,
  trailing,
}: {
  messages: ChatItem[];
  historyLoading: boolean;
  streaming: ChatItem | null;
  status?: string;
  display: DisplaySettings;
  onBranch?: (role: "user" | "assistant", text: string) => void;
  onFork?: (message: ChatItem) => void;
  renderHandOff?: (message: ChatItem) => ReactNode;
  onOpenForkSource?: (sessionId: string) => void;
  resolveFileLink?: (href: string) => AgentFileLink | undefined;
  onFileLinkContextMenu?: (href: string, anchor: HTMLAnchorElement) => boolean;
  emptyMessage?: ReactNode;
  autoHeight?: boolean;
  className?: string;
  viewportClassName?: string;
  contentClassName?: string;
  workingLabel?: string;
  trailing?: ReactNode;
}) {
  const { t } = useTranslation("agent");
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [expanded, setExpanded] = useState<Record<number, boolean>>({});
  const [expandedWork, setExpandedWork] = useState<Record<number, boolean>>({});
  const [atBottom, setAtBottom] = useState(true);
  const [messageWindow, setMessageWindow] = useState(() => ({
    length: messages.length,
    start: Math.max(0, messages.length - DEFAULT_WINDOW),
  }));
  const transcriptRef = useRef<HTMLDivElement | null>(null);
  const [transcriptNode, setTranscriptNode] = useState<HTMLDivElement | null>(null);
  const setTranscriptViewport = useCallback((node: HTMLDivElement | null) => {
    transcriptRef.current = node;
    setTranscriptNode(node);
  }, []);
  const atBottomRef = useRef(true);
  const windowStartRef = useRef(0);
  const pendingAnchorRef = useRef<{ scrollTop: number; scrollHeight: number } | null>(null);

  const windowStart = messageWindow.length === messages.length
    ? messageWindow.start
    : atBottomRef.current
      ? Math.max(0, messages.length - DEFAULT_WINDOW)
      : Math.min(messageWindow.start, Math.max(0, messages.length - 1));
  if (messageWindow.length !== messages.length) {
    setMessageWindow({ length: messages.length, start: windowStart });
  }
  windowStartRef.current = windowStart;

  const toggleExpand = useCallback((id: number, open: boolean) => {
    setExpanded((current) => ({ ...current, [id]: open }));
  }, []);

  const toggleWork = useCallback((id: number, open: boolean) => {
    setExpandedWork((current) => ({ ...current, [id]: open }));
  }, []);

  const copyMessage = useCallback((text: string) => {
    void copyText(text).then((outcome) => {
      const failed = i18next.t("agent:copy.failed", { reason: "" });
      if (outcome.startsWith(failed)) toast.error(outcome);
      else toast.success(outcome);
    });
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

  const scrollToBottom = useCallback(() => {
    applyWindowStart(Math.max(0, messages.length - DEFAULT_WINDOW));
    requestAnimationFrame(() => {
      transcriptRef.current?.scrollTo({ top: transcriptRef.current.scrollHeight, behavior: "smooth" });
    });
  }, [applyWindowStart, messages.length]);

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

  useLayoutEffect(() => {
    if (!transcriptNode) return;
    transcriptNode.scrollTop = transcriptNode.scrollHeight;
    atBottomRef.current = true;
    setAtBottom(true);
  }, [transcriptNode]);

  useEffect(() => {
    const root = containerRef.current;
    if (!root) return;
    const onClick = (event: MouseEvent) => {
      const button = event.target instanceof HTMLElement ? event.target.closest("[data-copy-code]") : null;
      if (!(button instanceof HTMLElement) || !root.contains(button)) return;
      const code = button.closest(".md-code")?.querySelector("pre");
      if (!code) return;
      void navigator.clipboard.writeText(code.textContent ?? "");
      button.textContent = t("transcript.copiedCode");
      window.setTimeout(() => {
        button.textContent = t("transcript.copyCode");
      }, 1400);
    };
    const onContextMenu = (event: MouseEvent) => {
      const anchor = event.target instanceof Element ? event.target.closest(".md a[href]") : null;
      if (!(anchor instanceof HTMLAnchorElement) || !root.contains(anchor)) return;
      const href = anchor.dataset.agentFileLink ?? anchor.getAttribute("href") ?? "";
      if (onFileLinkContextMenu?.(href, anchor)) event.preventDefault();
    };
    root.addEventListener("click", onClick);
    root.addEventListener("contextmenu", onContextMenu);
    const detachCitations = attachCitationHoverCards(root);
    return () => {
      root.removeEventListener("click", onClick);
      root.removeEventListener("contextmenu", onContextMenu);
      detachCitations();
    };
  }, [onFileLinkContextMenu, t]);

  const clampedStart = Math.min(windowStart, Math.max(0, messages.length - 1));
  const visibleMessages = useMemo(
    () => messages.slice(clampedStart, clampedStart + MAX_WINDOW),
    [messages, clampedStart],
  );
  const blocks = useMemo(() => groupTraceSteps(visibleMessages), [visibleMessages]);
  const rail = useRailItems(messages);
  /** Mounts a message the window left out, with a little context above it. */
  const revealMessage = useCallback((id: number) => {
    const index = messages.findIndex((message) => message.id === id);
    if (index < 0) return;
    if (index >= windowStartRef.current && index < windowStartRef.current + MAX_WINDOW) return;
    applyWindowStart(Math.max(0, index - 10));
  }, [applyWindowStart, messages]);
  const running = statusLabel(status);

  return (
    <div ref={containerRef} className={cn("flex min-h-0 flex-1 flex-col", className)}>
      <AgentFileLinks.Provider value={resolveFileLink}>
        <TranscriptArea
          historyLoading={historyLoading}
          hiddenCount={clampedStart}
          blocks={blocks}
          streamingId={streaming?.id ?? null}
          agentWorking={isAgentWorkingStatus(running)}
          awaitingInput={running.includes("waiting")}
          display={display}
          expanded={expanded}
          onToggle={toggleExpand}
          expandedWork={expandedWork}
          onToggleWork={toggleWork}
          onCopy={copyMessage}
          onBranch={onBranch}
          onFork={onFork}
          renderHandOff={renderHandOff}
          onOpenForkSource={onOpenForkSource}
          empty={!messages.length && !streaming}
          emptyMessage={emptyMessage}
          loadEarlier={loadEarlier}
          atBottom={atBottom}
          onScrollToBottom={scrollToBottom}
          setViewport={setTranscriptViewport}
          rail={autoHeight ? undefined : rail}
          onReveal={autoHeight ? undefined : revealMessage}
          autoHeight={autoHeight}
          viewportClassName={viewportClassName}
          contentClassName={contentClassName}
          workingLabel={workingLabel}
          trailing={trailing}
        />
      </AgentFileLinks.Provider>
    </div>
  );
}
