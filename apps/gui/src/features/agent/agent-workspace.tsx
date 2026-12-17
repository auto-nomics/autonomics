import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import {
  CircleDashed,
  PanelLeft,
  Plus,
  Search,
} from "lucide-react";
import { toast } from "sonner";
import i18next from "@/i18n";
import { ContextBasket, serializeContext, useContextBasket } from "@/features/context";
import { summarizeTokenUsage } from "./context-usage";
import type { TokenUsage } from "@/lib/token-format";
import { TokenUsageBadge } from "./token-usage";
import { QueuedMessages } from "./queued-messages";
import { openResourceLink } from "./resource-links";
import { attachCitationHoverCards } from "@/features/wiki/citation-hover-card";
import { useRailItems } from "./rail/rail-items";
import type { AgentInfo, AgentModelInfo, ChatItem, ModelGroup, ModelRow, QueuedMessage, StoredAgent } from "@/types";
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
import {
  AgentStatusIcon,
  type DisplaySettings,
  copyText,
  leafName,
  statusLabel,
} from "./agent";
import {
  DEFAULT_WINDOW,
  LOAD_CHUNK,
  MAX_WINDOW,
  TranscriptArea,
  groupTraceSteps,
  type TranscriptAreaProps,
} from "./agent-transcript";
import { AgentComposer } from "./composer";
import { openAgentDialog } from "./dialogs";
import type { SlashCommandItem } from "./slash-commands";
import { isAgentWorkingStatus } from "./work-container";

/** The workspace renders through a portal into the active agent editor
 *  tab's slot (or an off-document container while no slot is attached).
 *  The single component instance survives slot changes — only the portal
 *  target moves, and per-agent state lives in the runtime store. */
export type AgentWorkspaceMode = "docked";

export type AgentWorkspaceProps = {
  mode?: AgentWorkspaceMode;
  /** The active agent editor tab's slot DOM node; null while no agent tab
   *  is active (the detached fallback keeps the subtree mounted). */
  dockedSlot: HTMLDivElement | null;
  sidebarOpen?: boolean;
  onToggleSidebar?: () => void;
  contextControl?: ReactNode;
  contextAttachments?: ReactNode;
  agents: AgentInfo[];
  activeAgent: string;
  /** False while the host editor tab is occluded (keep-alive hidden). The
   *  transcript then renders from a frozen snapshot instead of tracking
   *  every runtime tick, and catches up on reactivation. */
  active?: boolean;
  statuses: Record<string, string>;
  messages: ChatItem[];
  queuedMessages?: QueuedMessage[];
  /** True while the active agent's session history is being fetched;
   *  renders chat-shaped skeleton placeholders instead of the transcript. */
  historyLoading: boolean;
  streaming: ChatItem | null;
  usage: TokenUsage | null;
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
  /** 终止当前回复(POST /agents/{id}/cancel)。 */
  onCancel: () => void;
  /** 压缩对话(POST /agents/{id}/compact)——composer 内的 Archive 图标。 */
  onCompact: () => void;
  /** Start a branch of the conversation at a message the transcript shows. */
  onBranch: (role: "user" | "assistant", text: string) => void;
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
};

export function AgentWorkspace(props: AgentWorkspaceProps) {
  const { t } = useTranslation("agent");
  const basket = useContextBasket();
  const hasBasketResources = Boolean(basket?.resources.length);
  const composerAttachments =
    props.contextAttachments || hasBasketResources ? (
      <>
        {props.contextAttachments}
        {hasBasketResources && <ContextBasket />}
      </>
    ) : undefined;
  const workspaceSlashCommands = useMemo<SlashCommandItem[]>(
    () => [
      {
        name: "history",
        kind: "command",
        description: t("dialogs.cmdHistory"),
        builtin: true,
        onRun: () => openAgentDialog("history"),
      },
      {
        name: "copy",
        kind: "command",
        description: t("dialogs.cmdCopy"),
        builtin: true,
        onRun: () => openAgentDialog("copy"),
      },
      {
        name: "new",
        kind: "command",
        description: t("picker.newAgent"),
        builtin: true,
        onRun: () => props.onSpawn(),
      },
      {
        name: "resume",
        kind: "command",
        description: t("dialogs.cmdResume"),
        builtin: true,
        onRun: () => openAgentDialog("resume"),
      },
    ],
    [props.onSpawn, t],
  );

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
  const [expandedWork, setExpandedWork] = useState<Record<number, boolean>>({});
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
  // The composer's context ring: the active agent's last response against
  // its model's context length (the agent row carries the resolved member's).
  const contextUsage = useMemo(
    () => summarizeTokenUsage(usage ?? { input: 0, output: 0, cache: 0 }, activeInfo?.context_length, {
      input: t("contextUsage.rowInput"),
      output: t("contextUsage.rowOutput"),
      cache: t("contextUsage.rowCache"),
      cacheCreation: t("contextUsage.rowCacheCreation"),
    }),
    [usage, activeInfo?.context_length, t],
  );
  const running = statusLabel(statuses[activeAgent]);

  const toggleExpand = useCallback((id: number, open: boolean) => {
    setExpanded((current) => ({ ...current, [id]: open }));
  }, []);

  const toggleWork = useCallback((id: number, open: boolean) => {
    setExpandedWork((current) => ({ ...current, [id]: open }));
  }, []);

  // Stable copy callback — MessageItem is memoized and an inline closure
  // here would break every row's memo on every render.
  // Copying says how it went: the copy helper reports the outcome as text.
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
  const rail = useRailItems(messages);
  /** Mounts a message the window left out, with a little context above it. */
  const revealMessage = useCallback((id: number) => {
    const index = messages.findIndex((message) => message.id === id);
    if (index < 0) return;
    if (index >= windowStartRef.current && index < windowStartRef.current + MAX_WINDOW) return;
    applyWindowStart(Math.max(0, index - 10));
  }, [applyWindowStart, messages]);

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
    agentWorking: isAgentWorkingStatus(running),
    display,
    expanded,
    onToggle: toggleExpand,
    expandedWork,
    onToggleWork: toggleWork,
    onCopy: copyMessage,
    onBranch: props.onBranch,
    empty: !messages.length && !streaming,
    loadEarlier,
    atBottom,
    onScrollToBottom: scrollToBottom,
    setViewport: setTranscriptViewport,
    rail,
    onReveal: revealMessage,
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
      <div className="flex min-h-10 shrink-0 items-center gap-1.5 overflow-hidden border-b px-1.5 text-xs text-muted-foreground md:h-8 md:min-h-0 md:gap-2">
        {props.onToggleSidebar && (
          <Button
            size="icon-sm"
            variant={props.sidebarOpen ? "secondary" : "ghost"}
            aria-label={i18next.t("workbench:commands.toggleSidebar")}
            aria-pressed={props.sidebarOpen}
            title={i18next.t("workbench:commands.toggleSidebar")}
            onClick={props.onToggleSidebar}
          >
            <PanelLeft />
          </Button>
        )}
        {searchToggle}
        <span className="min-w-0 truncate">{activeAgent || t("header.noAgentOpen")}</span>
        {activeAgent && (
          <>
            <span className="hidden sm:inline">·</span>
            <span className="hidden shrink-0 sm:inline">{activeInfo?.model ?? t("header.noModel")}</span>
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

          <QueuedMessages messages={props.queuedMessages ?? []} />
          <AgentComposer
              contextUsage={contextUsage}
    contextControl={props.contextControl}
            contextAttachments={composerAttachments}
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
            slashCommands={workspaceSlashCommands}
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
