import { applyWikiChange, bumpWikiRevision } from "@/features/wiki/wiki-state";
import { applyAcpEvent, bumpAcpRevision, refreshAcpOverview } from "@/features/acp";
import { matchesAcknowledgedMessage, mergeDraftContext, parseContextMessage, restoreFailedContextDraft, serializeContext } from "@/features/context";
import i18n from "@/i18n";
import { appAlert } from "@/app/app-alert-dialog";
// Agent runtime store: gateway connection, login, the per-agent event
// reducer and every agent/context action. The shell (app-view) consumes this
// hook and renders; no JSX lives here.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  GatewayHttpError,
  gatewayRequest,
  loginGateway,
  logoutGateway,
  probeGateway,
  startGatewayEvents,
} from "@/gateway";
import type {
  AgentInfo,
  AgentModelInfo,
  BackendMessage,
  ChatItem,
  CompactionView,
  GatewayFrame,
  ModelGroup,
  ModelRow,
  ContextInfo,
  StateSnapshot,
  StoredAgent,
} from "@/types";
import { formatTokenUsage } from "@/lib/token-format";
import type { DisplaySettings } from "@/features/agent";

type MessageMap = Record<string, ChatItem[]>;
type RawMessageMap = Record<string, BackendMessage[]>;
type PlanMap = Record<string, { revision: number; update: any }>;
type UsageMap = Record<string, { input: number; output: number; cache: number; cacheCreation: number }>;

/** One row of the workbench panel's 事件流: a gateway frame summary.
 *  Text/Thinking deltas are elided (they are per-token noise; the
 *  transcript shows the same content). */
export type FrameLogEntry = { seq: number; kind: string; summary: string; time: number };

/** A gateway notice frame (model_changed, chatgpt_login, catalog_fetched)
 *  — surfaced in the panel's 通知 tab and the unread badge. */
export type NoticeEntry = { seq: number; data: unknown; time: number };

const FRAME_LOG_LIMIT = 200;
const NOTICE_LIMIT = 100;

/** Text/Thinking deltas never land in the event log. */
function isDeltaOnlyFrame(frame: GatewayFrame): boolean {
  if (frame.kind === "acp") {
    const k = frame.data?.kind;
    return k === "message_chunk" || k === "thought_chunk";
  }
  if (frame.kind !== "agent") return false;
  const event = frame.data?.event;
  return event !== null && typeof event === "object"
    && (event.TextDelta !== undefined || event.ThinkingDelta !== undefined || event.Compact?.event?.CompactSummaryDelta !== undefined);
}

function frameSummary(frame: GatewayFrame): string {
  if (frame.kind === "agent") {
    const event = frame.data?.event ?? {};
    const key = Object.keys(event)[0] ?? "event";
    const value = event[key];
    // Transcript-echoed payloads (the user's own prompt, error text) are
    // rendered verbatim in the transcript — the event log records the
    // fact, not the content.
    const detail = value !== null && typeof value === "object"
      || key === "UserMessageAcknowledged"
      || key === "Error"
      ? ""
      : ` ${String(value).slice(0, 60)}`;
    return `${key}${detail} · ${frame.data?.agent ?? ""}`;
  }
  if (frame.kind === "host") {
    const data = frame.data ?? {};
    return `${data.kind ?? "host"} ${data.path ?? data.info?.path ?? ""}`;
  }
  if (frame.kind === "notice") {
    const data = frame.data ?? {};
    return Object.keys(data).join(",") || "notice";
  }
  if (frame.kind === "wiki") return `wiki ${frame.data?.kind ?? ""}`;
  if (frame.kind === "acp") return `acp ${frame.data?.kind ?? ""}`;
  return "events lag — resuming";
}

/** localStorage key for the open-tab (view-window) list. */
const OPEN_TABS_KEY = "autonomics.openTabs";

let itemSequence = 0;
function makeItem(
  role: ChatItem["role"],
  text: string,
  kind?: ChatItem["kind"],
  origin?: { tag: "system" | "agent"; from?: string },
): ChatItem {
  itemSequence += 1;
  return {
    id: itemSequence,
    role,
    text,
    kind,
    origin: origin?.tag,
    originFrom: origin?.from,
    time: Date.now(),
  };
}

/** Normalize a backend MessageOrigin (bare tag or {agent:{path}}) into the
 *  item-level shape; undefined for user-authored content. */
function normalizeOrigin(
  origin: unknown,
): { tag: "system" | "agent"; from?: string } | undefined {
  if (origin == null || origin === "user") return undefined;
  if (typeof origin === "string") {
    return origin === "agent" ? { tag: "agent" } : { tag: "system" };
  }
  const path = (origin as { agent?: { path?: unknown } }).agent?.path;
  if (typeof path === "string") return { tag: "agent", from: path };
  return { tag: "system" };
}

function convertMessage(message: any): ChatItem[] {
  const output: ChatItem[] = [];
  // Non-user origins (delegations, background notices, harness feedback)
  // ride in user-role messages on the wire; surface them as system items.
  const origin = message.role === "user" ? normalizeOrigin(message.origin) : undefined;
  const textRole: ChatItem["role"] =
    message.role === "user" ? (origin ? "system" : "user") : "assistant";
  let text = "";
  const pushText = () => {
    if (text) output.push(makeItem(textRole, text, undefined, origin));
    text = "";
  };
  for (const block of message.content ?? []) {
    if (block.type === "text") text += block.text ? `${text ? "\n" : ""}${block.text}` : "";
    else if (block.type === "thinking") output.push(makeItem("thinking", block.thinking ?? "", "thinking"));
    else if (block.type === "tool_use") output.push(makeItem("tool", `${block.name}: ${JSON.stringify(block.input)}`, "tool_call"));
    else if (block.type === "tool_result") {
      // Backend content is ToolResultContent: a string, an arbitrary JSON
      // value, or a list of text/image blocks. Text blocks join; images
      // leave a marker; other values serialize so the renderer can parse.
      const content = block.content;
      const resultText = typeof content === "string"
        ? content
        : Array.isArray(content)
          ? content.map((item: any) => (item?.type === "text" ? item.text : `[${item?.type ?? "block"}]`)).join("\n")
          : content == null
            ? ""
            : JSON.stringify(content);
      const item = makeItem("tool", `${block.is_error ? "ERR" : "OK"} ${resultText}`, "tool_result");
      output.push(item);
    }
  }
  if (textRole === "user") {
    const attached = parseContextMessage(text);
    const images = (message.content ?? []).filter((block: any) => block.type === "image" && block.source?.type === "base64");
    if (attached && images.length) {
      let index = 0;
      text = attached.text + serializeContext(attached.resources.map(resource => {
        if (resource.kind !== "image" || resource.content !== "[图片已作为图像附件发送]") return resource;
        const source = images[index++]?.source;
        return source && /^image\/(png|jpeg|webp|gif)$/.test(source.media_type)
          ? { ...resource, content: `data:${source.media_type};base64,${source.data}` } : resource;
      }));
    }
  }
  pushText();
  for (const item of output) item.fromHistory = true;
  return output;
}

function statusLabel(status?: unknown) {
  // The daemon's status is `AgentLifecycleStatus` (the unified enum, no
  // coarse host projection anymore), serialized as an UPPERCASE tag
  // string — "IDLE", "TOOLRUNNING", "RETRYING", … Host projection frames
  // may carry the tagged object form `{ kind: "running" }`.
  const raw = typeof status === "string"
    ? status
    : status !== null && typeof status === "object" && "kind" in (status as Record<string, unknown>)
      ? String((status as Record<string, unknown>).kind)
      : "idle";
  return raw.toLowerCase().replace(/^.*\./, "");
}

export function useAgentRuntime() {
  const [booting, setBooting] = useState(true);
  const [connected, setConnected] = useState(false);
  const [connectionError, setConnectionError] = useState<string | null>(null);
  // The web build authenticates with a session cookie; when the daemon
  // rejects the request the user is asked for the gateway token once.
  const [needsLogin, setNeedsLogin] = useState(false);
  const [loginToken, setLoginToken] = useState("");
  const [loginError, setLoginError] = useState<string | null>(null);
  const [loginBusy, setLoginBusy] = useState(false);
  const [agents, setAgents] = useState<AgentInfo[]>([]);
  // Open tabs are view windows over identities, NOT the live agent list:
  // a tab opens only by user action (spawn, resume, picker select) and
  // survives its agent's idle-TTL passivation — the tab just goes
  // dormant (identity stored, instance evicted) until a message
  // re-activates it. Persisted so a reload reopens the same views.
  const [openTabs, setOpenTabs] = useState<string[]>(() => {
    try {
      const raw = JSON.parse(localStorage.getItem(OPEN_TABS_KEY) ?? "[]");
      return Array.isArray(raw) ? raw.filter((item): item is string => typeof item === "string") : [];
    } catch { return []; }
  });
  // Persisted identities (GET /storage/agents) for the merged agent
  // picker: resume targets whether or not the instance is live.
  const [storedAgents, setStoredAgents] = useState<StoredAgent[]>([]);
  const [storedIds, setStoredIds] = useState<Record<string, string>>({});
  const [contexts, setContexts] = useState<Record<string, ContextInfo>>({});
  const [activeContexts, setActiveContexts] = useState<Record<string, string | null>>({});
  const [activeAgent, setActiveAgent] = useState("");
  const [statuses, setStatuses] = useState<Record<string, string>>({});
  const [messages, setMessages] = useState<MessageMap>({});
  const [queuedMessages, setQueuedMessages] = useState<Record<string, import("@/types").QueuedMessage[]>>({});
  const [historyLoading, setHistoryLoading] = useState<Record<string, boolean>>({});
  const [streaming, setStreaming] = useState<Record<string, ChatItem | null>>({});
  const [rawMessages, setRawMessages] = useState<RawMessageMap>({});
  const [plans, setPlans] = useState<PlanMap>({});
  const [usage, setUsage] = useState<UsageMap>({});
  const [display, setDisplay] = useState<DisplaySettings>({
    collapse_thinking: false,
    collapse_tool_calls: false,
    collapse_tool_results: false,
  });
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const draftsRef = useRef(drafts);
  const pendingImageMessages = useRef(new Map<string, string[]>());
  draftsRef.current = drafts;
  const [sendingPaths, setSendingPaths] = useState<Record<string, boolean>>({});
  const sendingRef = useRef(new Set<string>());
  const setDraftFor = useCallback((path: string, value: string | ((previous: string) => string)) => {
    setDrafts(current => ({ ...current, [path]: typeof value === "function" ? value(current[path] ?? "") : value }));
  }, []);
  const draft = drafts[activeAgent] ?? "";
  const setDraft = (value: string) => setDraftFor(activeAgent, value);
  const [busy, setBusy] = useState<string | null>(null);
  // Model catalog for the composer switcher; fetched lazily on first open.
  const [modelCatalog, setModelCatalog] = useState<ModelRow[]>([]);
  // Strategy groups from the same catalogue; listed above the models in
  // every model picker.
  const [modelGroups, setModelGroups] = useState<ModelGroup[]>([]);
  const modelCatalogLoaded = useRef(false);
  // Bottom-panel feeds: the frame log (delta frames elided) and notices.
  const [frameLog, setFrameLog] = useState<FrameLogEntry[]>([]);
  const [notices, setNotices] = useState<NoticeEntry[]>([]);

  const stateRef = useRef({ agents, contexts, activeAgent, activeContexts, storedIds });
  stateRef.current = { agents, contexts, activeAgent, activeContexts, storedIds };
  const openTabsRef = useRef(openTabs);
  openTabsRef.current = openTabs;
  const streamingRef = useRef<Record<string, ChatItem | null>>({});
  const historyLoadSeq = useRef<Record<string, number>>({});
  const loadedHistory = useRef<Record<string, string>>({});
  const historyInFlight = useRef(new Map<string, Promise<void>>());
  const contextRequests = useRef(new Map<string, object>());
  const embeddedContextRequests = useRef(new Map<string, Promise<{ ok: boolean; missing?: boolean }>>());
  // Events received while a transcript is being fetched must be applied
  // after the snapshot, otherwise the response replaces the live updates.
  const historyEventBuffers = useRef<Record<string, { contextId: string; events: GatewayFrame[] }>>({});

  const appendMessage = useCallback((agent: string, item: ChatItem) => {
    setMessages((current) => ({ ...current, [agent]: [...(current[agent] ?? []), item] }));
  }, []);

  /**
   * Branch an agent's conversation at one of the rows its transcript shows:
   * a new child agent is spawned whose conversation is a copy of this one, up
   * to the exchange that row belongs to. Resolves with the new agent's path.
   *
   * Transcript rows carry no stored message id, so the row is matched
   * against the agent's stored conversation by role and text.
   */
  const branchFrom = useCallback(async (agentPath: string, role: "user" | "assistant", text: string) => {
    const info = stateRef.current.agents.find((agent) => agent.path === agentPath);
    const contextId = stateRef.current.activeContexts[agentPath]
      ?? stateRef.current.contexts[agentPath]?.id ?? null;
    const agentId = info?.agent_id ?? stateRef.current.storedIds[agentPath];
    if (!agentId || !contextId) throw new Error(i18n.t("agent:message.branchNoConversation"));
    const response = await gatewayRequest(
      "GET",
      `/agents/${agentId}/sessions/${contextId}/history`,
    );
    const history: any[] = Array.isArray(response) ? response : response.messages ?? [];
    const textOf = (message: any) => (message.content ?? [])
      .filter((block: any) => block.type === "text" && block.text)
      .map((block: any) => block.text)
      .join("\n");
    const wanted = text.trim();
    const stored = history.find((message) =>
      role === "user"
        // Harness-injected notices ride in user-role messages; only what the
        // user typed is a place to branch from.
        ? message.role === "user" && (message.origin === "user" || !message.origin) && textOf(message).trim() === wanted
        : message.role === "assistant" && textOf(message).trim() === wanted
    );
    if (!stored) throw new Error(i18n.t("agent:message.branchMessageGone"));
    const branch = await gatewayRequest("POST", `/agents/${agentPath}/branch`, {
      message_id: stored.id, role, ordinal: 1,
    });
    return String(branch?.path ?? "");
  }, []);

  const loadHistory = useCallback(async (agentPath: string, explicitContextId?: string) => {
    const info = stateRef.current.agents.find((agent) => agent.path === agentPath);
    const contextId = explicitContextId ?? stateRef.current.activeContexts[agentPath]
      ?? stateRef.current.contexts[agentPath]?.id ?? null;
    const agentId = info?.agent_id ?? stateRef.current.storedIds[agentPath];
    if (!agentId || !contextId) return;
    // Only the latest in-flight load per agent may clear the flag, so a
    // superseded fetch (fast context double-switch) cannot hide the
    // skeleton while its successor is still running.
    const seq = (historyLoadSeq.current[agentPath] ?? 0) + 1;
    historyLoadSeq.current[agentPath] = seq;
    if (historyEventBuffers.current[agentPath]?.contextId !== contextId) {
      historyEventBuffers.current[agentPath] = { contextId, events: [] };
    }
    setHistoryLoading((current) => ({ ...current, [agentPath]: true }));
    try {
      const response = await gatewayRequest(
        "GET",
        `/agents/${agentId}/sessions/${contextId}/history`,
      );
      const raw: BackendMessage[] = Array.isArray(response) ? response : response.messages ?? [];
      const history: ChatItem[] = [];
      let sliceStart = performance.now();
      for (const message of raw) {
        if (historyLoadSeq.current[agentPath] !== seq) return;
        for (const item of convertMessage(message)) history.push(item);
        // Large transcripts also have substantial normalization work (tool
        // JSON serialization in particular). Yield to input/paint between
        // slices, keeping the snapshot private until it is complete.
        if (performance.now() - sliceStart >= 8) {
          await new Promise<void>((resolve) => setTimeout(resolve, 0));
          sliceStart = performance.now();
        }
      }
      if (historyLoadSeq.current[agentPath] !== seq) return;
      loadedHistory.current[agentPath] = `${agentId}:${contextId}`;
      setMessages((current) => ({ ...current, [agentPath]: history }));
      setRawMessages((current) => ({
        ...current,
        [`${agentPath}:${contextId}`]: raw,
      }));
    } catch (cause) {
      if (historyLoadSeq.current[agentPath] === seq) {
        appendMessage(agentPath, makeItem("error", i18n.t("workbench:runtime.historyFailed", { cause: String(cause) })));
      }
    } finally {
      if (historyLoadSeq.current[agentPath] === seq) {
        const buffered = historyEventBuffers.current[agentPath]?.events ?? [];
        delete historyEventBuffers.current[agentPath];
        for (const frame of buffered) handleFrameRef.current(frame);
        setHistoryLoading((current) => ({ ...current, [agentPath]: false }));
      }
    }
  }, [appendMessage]);

  /** Reuse the current transcript when a tab is revisited. Explicit refresh
   *  still calls loadHistory directly and bypasses this cache. */
  const ensureAgentHistory = useCallback((agentPath: string, contextId: string) => {
    const agentId = stateRef.current.agents.find(agent => agent.path === agentPath)?.agent_id ?? stateRef.current.storedIds[agentPath];
    if (!agentId || !contextId) return;
    const version = `${agentId}:${contextId}`;
    if (loadedHistory.current[agentPath] === version) return;
    const key = JSON.stringify([agentPath, version]);
    if (historyInFlight.current.has(key)) return;
    const pending = loadHistory(agentPath, contextId).finally(() => historyInFlight.current.delete(key));
    historyInFlight.current.set(key, pending);
    return pending;
  }, [loadHistory]);

  /** Hydrate an existing agent's identity, bound context and transcript
   *  history without opening a standalone workbench tab (used by embedded
   *  views such as wiki agent cells). */
  const ensureAgentContext = useCallback((
    path: string,
    knownAgentId?: string,
  ): Promise<{ ok: boolean; missing?: boolean }> => {
    if (!path) return Promise.resolve({ ok: false });
    if (knownAgentId && stateRef.current.storedIds[path] !== knownAgentId) {
      stateRef.current = {
        ...stateRef.current,
        storedIds: { ...stateRef.current.storedIds, [path]: knownAgentId },
      };
      setStoredIds((current) => current[path] === knownAgentId ? current : { ...current, [path]: knownAgentId });
    }
    const existingAgentId = stateRef.current.agents.find((agent) => agent.path === path)?.agent_id
      ?? stateRef.current.storedIds[path];
    const existingContextId = stateRef.current.activeContexts[path] ?? stateRef.current.contexts[path]?.id;
    if (existingAgentId && existingContextId) {
      return Promise.resolve(ensureAgentHistory(path, existingContextId)).then(() => ({ ok: true }));
    }
    const inflight = embeddedContextRequests.current.get(path);
    if (inflight) return inflight;
    const pending = (async (): Promise<{ ok: boolean; missing?: boolean }> => {
      try {
        const response: { agent_id: string; context: ContextInfo | null } = await gatewayRequest(
          "GET",
          `/agents/${encodeURIComponent(path)}/context`,
        );
        if (!response?.agent_id) return { ok: false };
        stateRef.current = {
          ...stateRef.current,
          storedIds: { ...stateRef.current.storedIds, [path]: response.agent_id },
        };
        setStoredIds((current) => current[path] === response.agent_id ? current : { ...current, [path]: response.agent_id });
        if (response.context) {
          const context = response.context;
          stateRef.current = {
            ...stateRef.current,
            contexts: stateRef.current.contexts[path]
              ? stateRef.current.contexts
              : { ...stateRef.current.contexts, [path]: context },
            activeContexts: stateRef.current.activeContexts[path]
              ? stateRef.current.activeContexts
              : { ...stateRef.current.activeContexts, [path]: context.id },
          };
          setContexts((current) => current[path] ? current : { ...current, [path]: context });
          setActiveContexts((current) => current[path] ? current : { ...current, [path]: context.id });
          await ensureAgentHistory(path, context.id);
        }
        return { ok: true };
      } catch (error) {
        if (error instanceof GatewayHttpError && error.status === 404) {
          return { ok: false, missing: true };
        }
        return { ok: false };
      } finally {
        embeddedContextRequests.current.delete(path);
      }
    })();
    embeddedContextRequests.current.set(path, pending);
    return pending;
  }, [ensureAgentHistory]);

  // A resumed agent and its context are announced asynchronously. Selecting
  // the tab can happen before either ID is available, so load once both are
  // present, and again when the user selects a different agent or context.
  const selectedAgentId = agents.find((agent) => agent.path === activeAgent)?.agent_id ?? storedIds[activeAgent];
  const selectedContextId = activeContexts[activeAgent] ?? contexts[activeAgent]?.id;
  useEffect(() => {
    if (activeAgent && selectedAgentId && selectedContextId) {
      void ensureAgentHistory(activeAgent, selectedContextId);
    }
  }, [activeAgent, selectedAgentId, selectedContextId, ensureAgentHistory]);

  // Both clients hydrate through /agents/{path}/context. The daemon
  // resolves the identity and its bound context; clients never select a
  // conversation from a list of historical sessions.
  useEffect(() => {
    if (booting || !connected) return;
    for (const path of openTabs) {
      const agentId = agents.find(agent => agent.path === path)?.agent_id ?? storedIds[path];
      const contextId = activeContexts[path] ?? contexts[path]?.id;
      if ((agentId && contextId) || contextRequests.current.has(path)) continue;
      const request = {};
      contextRequests.current.set(path, request);
      void (async () => {
        try {
          const response: { agent_id: string; context: ContextInfo | null } = await gatewayRequest(
            "GET", `/agents/${encodeURIComponent(path)}/context`,
          );
          if (contextRequests.current.get(path) !== request || !openTabsRef.current.includes(path)) return;
          if (!response?.agent_id) throw new Error("Context response is missing the agent identity");
          setStoredIds(current => current[path] === response.agent_id ? current : { ...current, [path]: response.agent_id });
          // A live announcement may have arrived during the request. Keep
          // that newer context instead of installing an older response.
          if (response.context) {
            const context = response.context;
            setContexts(current => current[path] ? current : { ...current, [path]: context });
            setActiveContexts(current => current[path] ? current : { ...current, [path]: context.id });
          }
        } catch (error) {
          if (contextRequests.current.get(path) === request) {
            contextRequests.current.delete(path);
            if (openTabsRef.current.includes(path)) appendMessage(path, makeItem("error", i18n.t("workbench:runtime.historyFailed", { cause: String(error) })));
          }
        }
      })();
    }
  }, [booting, connected, openTabs, agents, contexts, activeContexts, storedIds, appendMessage]);

  /** Records a live frame into the bottom-panel feeds. Called only on
   *  arrival — buffered events replay straight into handleFrame so the
   *  log shows each frame exactly once. */
  const recordFrame = useCallback((frame: GatewayFrame) => {
    if (isDeltaOnlyFrame(frame)) return;
    if (frame.kind === "agent") {
      const result = frame.data?.event?.ToolResult;
      if (result?.ok && typeof result.content === "string" && result.content.startsWith("{")) {
        let payload: { event?: string; project_id?: string } | undefined;
        try {
          payload = JSON.parse(result.content);
        } catch {
          // Tool results can also be plain text.
        }
        if (payload?.event === "manuscript_changed" && typeof payload.project_id === "string") {
          window.dispatchEvent(new CustomEvent("autonomics:manuscript-changed", {
            detail: payload.project_id,
          }));
        }
      }
    }

    const entry: FrameLogEntry = { seq: frame.seq, kind: frame.kind, summary: frameSummary(frame), time: Date.now() };
    setFrameLog((current) => [...current.slice(-(FRAME_LOG_LIMIT - 1)), entry]);
    if (frame.kind === "notice") {
      const notice = frame.data;
      if (notice?.kind === "chatgpt_login"
          || (notice?.kind === "catalog_fetched" && notice.provider === "openai")) {
        window.dispatchEvent(new CustomEvent("autonomics:chatgpt-notice", { detail: notice }));
      }
      setNotices((current) => [...current.slice(-(NOTICE_LIMIT - 1)), { seq: frame.seq, data: frame.data, time: Date.now() }]);
    }
  }, []);

  const handleFrame = useCallback((frame: GatewayFrame) => {
    if (frame.kind === "lag") {
      // The replay ring was overrun: wiki and ACP frames in the gap are lost,
      // so both stores reload alongside the agent snapshot.
      bumpWikiRevision();
      bumpAcpRevision();
      void hydrateRef.current?.();
      return;
    }
    // A committed wiki write (agent, tool, another window): invalidate
    // the named entries. Ids only — the wiki state refetches.
    if (frame.kind === "wiki") {
      applyWikiChange(frame.data);
      return;
    }
    if (frame.kind === "acp") {
      applyAcpEvent(frame.data);
      return;
    }
    if (frame.kind === "agent") {
      const agent = frame.data.agent;
      const event = frame.data.event;
      const buffer = historyEventBuffers.current[agent];
      const announcedContext = event.ContextActivated?.id ?? event.ContextList?.context?.id;
      if (buffer && announcedContext && announcedContext !== buffer.contextId) {
        historyLoadSeq.current[agent] += 1;
        delete historyEventBuffers.current[agent];
        setHistoryLoading((current) => ({ ...current, [agent]: false }));
      }
      // Context announcements must continue to flow: they establish the
      // identity needed for loading. Other events retain their original
      // ordering and are replayed after the snapshot (also on failure).
      if (historyEventBuffers.current[agent] && event.ContextList === undefined && event.ContextActivated === undefined) {
        historyEventBuffers.current[agent].events.push(frame);
        return;
      }
      // Text deltas belong to one response only. Lifecycle notifications can
      // be absent/delayed, so explicit prompt, turn and stream boundaries
      // must also release the previous row before another delta arrives.
      if (event.UserMessageAcknowledged !== undefined
        || event.TurnStarted !== undefined
        || event.TurnCompleted !== undefined
        || event.StreamStart !== undefined
        || event === "Done"
        || event === "TurnAborted"
        || event.Error !== undefined) {
        streamingRef.current[agent] = null;
        setStreaming((current) => ({ ...current, [agent]: null }));
      }
      const appendStreamDelta = (
        role: "assistant" | "thinking",
        delta: string,
      ) => {
        const current = streamingRef.current[agent];
        const previous = current?.role === role
          ? current
          : makeItem(role, "");
        // A fresh object per delta — the transcript memoizes per-item rows,
        // and an in-place `item.text += delta` would keep the reference (and
        // thus the memo verdict) unchanged while the text silently moved.
        const item: ChatItem = { ...previous, text: previous.text + delta };
        streamingRef.current[agent] = item;
        setStreaming((currentMessages) => ({ ...currentMessages, [agent]: item }));
        setMessages((currentMessages) => {
          const existing = currentMessages[agent] ?? [];
          return {
            ...currentMessages,
            [agent]: existing.some((message) => message.id === item.id)
              ? existing.map((message) => message.id === item.id ? item : message)
              : [...existing, item],
          };
        });
      };
      if (event.Compact !== undefined) {
        const compact = event.Compact.event;
        if (compact?.CompactStart) {
          appendMessage(agent, {
            ...makeItem("status", ""),
            compaction: { running: true, phase: null, summary: "", plan: compact.CompactStart.plan ?? null, stats: null, error: null },
          });
          return;
        }
        setMessages(current => {
          const transcript = current[agent];
          const row = transcript?.find(item => item.compaction?.running);
          const previous = row?.compaction;
          if (!row || !previous) return current;

          let next: CompactionView;
          if (compact?.CompactPhase) {
            next = { ...previous, phase: compact.CompactPhase.phase };
          } else if (compact?.CompactSummaryDelta) {
            next = { ...previous, summary: previous.summary + compact.CompactSummaryDelta.text };
          } else if (compact?.CompactFinish) {
            const { stats, error } = compact.CompactFinish;
            if (!stats && !error) {
              return { ...current, [agent]: transcript.filter(item => item !== row) };
            }
            next = { ...previous, running: false, phase: null, stats: stats ?? null, error: error ?? null };
          } else {
            return current;
          }

          return { ...current, [agent]: transcript.map(item => item === row ? { ...item, compaction: next } : item) };
        });
      } else if (event.TextDelta !== undefined) {
        appendStreamDelta("assistant", event.TextDelta);
      } else if (event.ThinkingDelta !== undefined) {
        appendStreamDelta("thinking", event.ThinkingDelta);
      } else if (event.ToolCall !== undefined) {
        // A tool call follows a completed assistant message. Preserve its
        // text row; the next response must start a distinct stream even
        // when both responses contain text without intervening thinking.
        streamingRef.current[agent] = null;
        setStreaming((current) => ({ ...current, [agent]: null }));
        appendMessage(agent, makeItem("tool", `${event.ToolCall.name}: ${JSON.stringify(event.ToolCall.input)}`, "tool_call"));
      } else if (event.ToolResult !== undefined) {
        appendMessage(agent, makeItem("tool", `${event.ToolResult.ok ? "OK" : "ERR"} ${event.ToolResult.content}`, "tool_result"));
      } else if (event.ToolCallBackground !== undefined) {
        appendMessage(agent, makeItem("tool", `background #${event.ToolCallBackground.seq}: ${event.ToolCallBackground.name}`));
      } else if (event.ToolBackgroundComplete !== undefined) {
        appendMessage(agent, makeItem("tool", `background #${event.ToolBackgroundComplete.seq} ${event.ToolBackgroundComplete.ok ? i18n.t("workbench:runtime.backgroundDone") : i18n.t("workbench:runtime.backgroundFailed")}`));
      } else if (event.UserMessageAcknowledged !== undefined) {
        setQueuedMessages(current => {
          const queue = current[agent] ?? [];
          const index = queue.findIndex(item => matchesAcknowledgedMessage(item.text, event.UserMessageAcknowledged));
          return index < 0 ? current : { ...current, [agent]: queue.filter((_, position) => position !== index) };
        });
        const pendingImages = pendingImageMessages.current.get(agent);
        const imageIndex = pendingImages?.findIndex(item => matchesAcknowledgedMessage(item, event.UserMessageAcknowledged)) ?? -1;
        const imageMessage = imageIndex >= 0 ? pendingImages?.splice(imageIndex, 1)[0] : undefined;
        if (!pendingImages?.length) pendingImageMessages.current.delete(agent);
        appendMessage(agent, makeItem("user", imageMessage ?? event.UserMessageAcknowledged));
      } else if (event.MessageInjected !== undefined) {
        const injected = event.MessageInjected;
        appendMessage(agent, makeItem("system", injected.text, undefined, normalizeOrigin(injected.origin)));
      } else if (event.PlanUpdate !== undefined) {
        setPlans((current) => ({ ...current, [agent]: event.PlanUpdate }));
      } else if (event.RetryableError !== undefined) {
        // Transient API failure in request_with_retries: the agent backs
        // off and re-sends the same request, so this renders as progress
        // info in the transcript — the terminal Error item is separate.
        const retry = event.RetryableError;
        appendMessage(agent, makeItem("error", i18n.t("workbench:runtime.retry", { attempt: retry.attempt, max: retry.max_retries, message: retry.message })));
      } else if (event.Error !== undefined) {
        appendMessage(agent, makeItem("error", event.Error));
      } else if (event.ContextList !== undefined) {
        // One agent, one context: the reply is the context itself (or
        // null when the agent has none yet).
        const next: ContextInfo | null = event.ContextList.context;
        setContexts((current) => {
          const copy = { ...current };
          if (next) copy[agent] = next;
          else delete copy[agent];
          return copy;
        });
        setActiveContexts((current) => ({ ...current, [agent]: next?.id ?? null }));
      } else if (event.ContextActivated !== undefined) {
        delete loadedHistory.current[agent];
        setActiveContexts((current) => ({ ...current, [agent]: event.ContextActivated.id }));
        setMessages((current) => ({ ...current, [agent]: [] }));
        streamingRef.current[agent] = null;
        setStreaming((current) => ({ ...current, [agent]: null }));
        setPlans((current) => ({ ...current, [agent]: event.PlanUpdate ?? current[agent] }));
      } else if (event.UsageUpdate !== undefined) {
        setStreaming((current) => {
          const item = current[agent];
          if (!item) return current;
          const usage = {
            input: event.UsageUpdate.input_tokens ?? 0,
            output: event.UsageUpdate.output_tokens ?? 0,
            cache: event.UsageUpdate.cache_read_input_tokens ?? 0,
            cacheCreation: event.UsageUpdate.cache_creation_input_tokens ?? 0,
          };
          // Same immutability rule as appendStreamDelta: the streamed item's
          // reference must change so memoized rows see the usage update.
          const withUsage: ChatItem = { ...item, usage: formatTokenUsage(usage) };
          streamingRef.current[agent] = withUsage;
          setUsage((currentUsage) => ({ ...currentUsage, [agent]: usage }));
          return { ...current, [agent]: withUsage };
        });
      } else if (event.LifecycleChanged !== undefined) {
        const lifecycle = event.LifecycleChanged;
        const name = typeof lifecycle === "string" ? lifecycle : Object.keys(lifecycle)[0] ?? "idle";
        setStatuses((current) => ({ ...current, [agent]: name.toLowerCase() }));
        if (["idle", "cancelled", "error", "waiting", "aborted"].includes(name.toLowerCase())) {
          streamingRef.current[agent] = null;
          setStreaming((current) => ({ ...current, [agent]: null }));
        }
      }
      return;
    }

    if (frame.kind === "host") {
      const event = frame.data;
      if (event.kind === "agent_registered") {
        // Upsert: replaces the optimistic spawn stub (agent_id null, no
        // model) with the daemon's full info once registration lands.
        setAgents((current) => current.some((agent) => agent.path === event.info.path)
          ? current.map((agent) => agent.path === event.info.path ? event.info : agent)
          : [...current, event.info]);
      } else if (event.kind === "agent_model_changed") {
        setAgents((current) => current.map((agent) => agent.path === event.path
          ? { ...agent, model: event.spec, context_length: event.context_length }
          : agent));
        // A strategy group moving to another member arrives the same way
        // as an explicit switch; re-reading tells the two apart and picks
        // up the switch reason.
        void refreshAgentEffort(event.path);
      } else if (event.kind === "agent_unregistered") {
        // The live instance went away — under virtual-actor mode this is
        // usually idle-TTL passivation (event.cause "idle_passivation"),
        // not death. Drop it from the live registry only: open tabs
        // survive as dormant views and the identity re-activates from
        // storage on the next message.
        setAgents((current) => current.filter((agent) => agent.path !== event.path));
        setStatuses((current) => ({ ...current, [event.path]: "idle" }));
      } else if (event.kind === "identity_renamed") {
        // Cross-client rename: the storage record moved old_path →
        // new_path. Keep the picker list current; a live instance was
        // evicted (its unregistered frame precedes this) and re-activates
        // under the new path on demand.
        setStoredAgents((current) => current.map((record) =>
          record.id === event.agent_id ? { ...record, name: event.new_path } : record));
      } else if (event.kind === "identity_deleted") {
        // Cross-client delete: drop the record from the picker list. The
        // deleting client's own UI handles tab teardown.
        setStoredAgents((current) => current.filter((record) => record.id !== event.agent_id));
      } else if (event.kind === "agent_status_changed") {
        setAgents((current) => current.map((agent) => agent.path === event.path ? { ...agent, status: event.status } : agent));
        // The host projection collapses Retrying into Running; the retry
        // detail survives only in last_event — keep the UI on "retrying"
        // so an in-flight retry is not masked as a plain run. Its "failed"
        // projection is the unified enum's Error variant.
        const label0 = statusLabel(event.status);
        const label = label0 === "failed" ? "error" : label0;
        const lastEvent = typeof event.last_event === "string" ? event.last_event : "";
        const merged = label === "running" && /retry/i.test(lastEvent) ? "retrying" : label;
        setStatuses((current) => ({
          ...current,
          [event.path]: merged,
        }));
      }
    }
  }, [appendMessage]);

  const handleFrameRef = useRef(handleFrame);
  handleFrameRef.current = handleFrame;
  const recordFrameRef = useRef(recordFrame);
  recordFrameRef.current = recordFrame;

  /** Searches the persisted identity list for the agent picker — one
   *  bounded page (server-side `q` + `limit`, newest first), never the
   *  full table: under virtual-actor mode the record count is unbounded
   *  and loading it all stalled the UI. */
  const refreshStoredAgents = useCallback(async (query?: string) => {
    try {
      const needle = query?.trim() ?? "";
      const suffix = needle
        ? `?q=${encodeURIComponent(needle)}&limit=100`
        : "?limit=100";
      const page = await gatewayRequest("GET", `/storage/agents${suffix}`);
      // Guard the shape: a non-array reply (proxy error page parsed as
      // an object, a future envelope) must not crash every consumer of
      // `storedAgents.filter`.
      setStoredAgents(Array.isArray(page) ? page : []);
    } catch {
      // The picker degrades to live-only; a transient storage failure
      // should not surface as a modal error.
    }
  }, []);
  const hydrate = useCallback(async () => {
    contextRequests.current.clear();
    try {
      const probe = await probeGateway();
      if (!probe.running) throw new Error(i18n.t("workbench:runtime.unauthenticated", { addr: probe.addr }));
      const snapshot: StateSnapshot = await gatewayRequest("GET", "/state");
      // Tolerate a snapshot without the contexts map (mock gateways,
      // degraded backends) instead of failing the whole hydration.
      const snapshotContexts: Record<string, ContextInfo> = snapshot.contexts ?? {};
      const nextActiveContexts: Record<string, string | null> = {};
      for (const agent of Object.keys(snapshotContexts)) {
        nextActiveContexts[agent] = snapshotContexts[agent]?.id ?? null;
      }
      const nextAgents = snapshot.agents ?? [];
      // Reconnects re-run hydrate; keep the agent the user selected if it
      // is still an open tab instead of snapping back to the first one.
      const previous = stateRef.current.activeAgent;
      const livePaths = new Set(nextAgents.map((agent) => agent.path));
      // Tabs whose agent is no longer live stay open (dormant views);
      // a fresh session with no persisted tabs opens the first live
      // agent so the workbench never starts blank.
      const nextTabs = openTabsRef.current.length
        ? openTabsRef.current
        : nextAgents[0] ? [nextAgents[0].path] : [];
      const nextAgent = nextTabs.includes(previous)
        ? previous
        : nextTabs[0] ?? nextAgents[0]?.path ?? "";
      stateRef.current = {
        agents: nextAgents,
        contexts: snapshotContexts,
        activeAgent: nextAgent,
        activeContexts: nextActiveContexts,
        storedIds: stateRef.current.storedIds,
      };
      setAgents(nextAgents);
      setOpenTabs(nextTabs);
      setContexts(snapshotContexts);
      setActiveContexts(nextActiveContexts);
      setDisplay(snapshot.display_settings ?? {
        collapse_thinking: false,
        collapse_tool_calls: false,
        collapse_tool_results: false,
      });
      setActiveAgent(nextAgent);
      setStatuses(() => ({
        ...Object.fromEntries(nextAgents.map((agent) => [agent.path, statusLabel(agent.status)])),
        // Dormant tabs keep their dormant marker across reconnects.
        ...Object.fromEntries(nextTabs.filter((path) => !livePaths.has(path)).map((path) => [path, "idle"])),
      }));
      setConnected(true);
      setConnectionError(null);
      setBooting(false);
      void refreshStoredAgents();
      void refreshAcpOverview({ silent: true });
      await startGatewayEvents(snapshot.last_seq, {
        onFrame: (frame) => {
          recordFrameRef.current(frame);
          handleFrameRef.current(frame);
        },
        onStatus: (status) => {
          setConnected(status !== "disconnected");
          if (status === "reconnected") void hydrateRef.current?.();
        },
      });
      const nextContext = nextActiveContexts[nextAgent];
      if (nextAgent && nextContext) void ensureAgentHistory(nextAgent, nextContext);
    } catch (cause) {
      setConnected(false);
      const unauthorized = cause instanceof GatewayHttpError && cause.status === 401;
      setNeedsLogin(unauthorized);
      setConnectionError(unauthorized ? i18n.t("workbench:runtime.needToken") : String(cause));
      setBooting(false);
    }
  }, [ensureAgentHistory, refreshStoredAgents]);

  const hydrateRef = useRef(hydrate);
  hydrateRef.current = hydrate;
  const loadHistoryRef = useRef(loadHistory);
  loadHistoryRef.current = loadHistory;

  // Exchange the gateway token for a session cookie. The token is
  // posted once and dropped from JS state immediately afterwards — it
  // is never stored, logged, or put into the DOM.
  const submitLogin = async () => {
    const token = loginToken.trim();
    if (!token || loginBusy) return;
    setLoginBusy(true);
    setLoginError(null);
    try {
      await loginGateway(token);
      setLoginToken("");
      setNeedsLogin(false);
      await hydrateRef.current?.();
    } catch (cause) {
      setLoginError(String(cause));
    } finally {
      setLoginBusy(false);
    }
  };

  const logout = async () => {
    await logoutGateway();
    setNeedsLogin(true);
    setConnected(false);
  };

  useEffect(() => {
    void hydrate();
  }, [hydrate]);

  // Persist the open-view list; failures (private mode, quota) degrade
  // to session-only tabs.
  useEffect(() => {
    try { localStorage.setItem(OPEN_TABS_KEY, JSON.stringify(openTabs)); } catch { /* storage unavailable */ }
  }, [openTabs]);

  const sendMessageTo = async (path: string, context = "") => {
    const text = draftsRef.current[path] ?? "";
    const prepared = parseContextMessage(text);
    if ((!((prepared?.text ?? text).trim()) && !prepared?.resources.length && !parseContextMessage(context)?.resources.length) || !path || sendingRef.current.has(path)) return false;
    const payload = mergeDraftContext(text, context);
    if (new TextEncoder().encode(JSON.stringify({ text: payload })).length > 2 * 1024 * 1024) {
      appendMessage(path, makeItem("error", i18n.t("agent:image.totalTooLarge")));
      return false;
    }
    sendingRef.current.add(path);
    if (parseContextMessage(payload)?.resources.some(item => item.kind === "image")) {
      pendingImageMessages.current.set(path, [...(pendingImageMessages.current.get(path) ?? []), payload]);
    }
    const pending = { id: makeItem("user", text).id, text: payload, status: "sending" as const };
    setQueuedMessages(current => ({ ...current, [path]: [...(current[path] ?? []), pending] }));
    setSendingPaths(current => ({ ...current, [path]: true }));
    setDraftFor(path, "");
    try {
      await gatewayRequest("POST", `/agents/${path}/messages`, { text: payload });
      setQueuedMessages(current => ({ ...current, [path]: (current[path] ?? []).map(item => item.id === pending.id ? { ...item, status: "queued" } : item) }));
      return true;
    } catch (cause) {
      const images = pendingImageMessages.current.get(path);
      const index = images?.lastIndexOf(payload) ?? -1;
      if (index >= 0) images?.splice(index, 1);
      if (!images?.length) pendingImageMessages.current.delete(path);
      setQueuedMessages(current => ({ ...current, [path]: (current[path] ?? []).filter(item => item.id !== pending.id) }));
      setDrafts(current => ({ ...current, [path]: restoreFailedContextDraft(current[path] ?? "", text) }));
      appendMessage(path, makeItem("error", String(cause)));
      return false;
    } finally {
      sendingRef.current.delete(path);
      setSendingPaths(current => ({ ...current, [path]: false }));
    }
  };
  const sendMessage = (context = "") => sendMessageTo(activeAgent, context);

  /** Selecting a tab is a view operation: it both focuses the tab and
   *  opens it (spawn stubs and dormant identities included). */
  const selectAgent = (path: string) => {
    setOpenTabs((current) => current.includes(path) ? current : [...current, path]);
    setActiveAgent(path);
  };

  /** Closing a tab is a pure view operation: the live registry and the
   *  persisted identity are untouched. The daemon owns lifecycle. */
  const closeTab = (path: string) => {
    contextRequests.current.delete(path);
    const index = openTabs.indexOf(path);
    const next = openTabs.filter((tab) => tab !== path);
    setOpenTabs(next);
    if (activeAgent === path) {
      const fallback = next[Math.max(0, index - 1)] ?? "";
      setActiveAgent(fallback);
      const contextId = activeContexts[fallback] ?? contexts[fallback]?.id;
      if (fallback && contextId) void ensureAgentHistory(fallback, contextId);
    }
  };

  /** Admin op: passivate a live instance now (fire-and-forget reply).
   *  Used by the delete-agent flow so a deleted identity leaves no live
   *  zombie behind. Also closes the tab — a deleted identity has no
   *  view to keep. */
  const shutdownAgent = useCallback(async (path: string) => {
    setBusy(`shutdown:${path}`);
    try {
      await gatewayRequest("POST", `/agents/${path}/shutdown`);
      setAgents((current) => current.filter((agent) => agent.path !== path));
      closeTab(path);
      void refreshStoredAgents();
    } catch (cause) {
      void appAlert({ title: i18n.t("common:alert.operationFailed"), description: String(cause), destructive: true });
    } finally {
      setBusy(null);
    }
  }, [closeTab, refreshStoredAgents]);

  const spawnAgent = async (input: { name: string; parentPath: string }) => {
    setBusy("spawn");
    try {
      const result = await gatewayRequest("POST", "/agents", {
        name: input.name,
        parent_path: input.parentPath,
        model_spec: null,
      });
      if (result?.path) {
        setAgents((current) => current.some((agent) => agent.path === result.path) ? current : [
          ...current,
          { path: result.path, agent_id: null, status: "Idle" },
        ]);
        selectAgent(result.path);
      }
    } catch (cause) {
      void appAlert({ title: i18n.t("common:alert.operationFailed"), description: String(cause), destructive: true });
    } finally {
      setBusy(null);
    }
  };


  const resumeAgent = async (stored: StoredAgent) => {
    setStoredIds(current => current[stored.name] === stored.id ? current : { ...current, [stored.name]: stored.id });
    const running = agents.find((agent) => agent.agent_id === stored.id);
    if (running) {
      selectAgent(running.path);
      return;
    }
    selectAgent(stored.name);
  };

  /** Model catalog for the composer switcher; fetched once, on first open. */
  const loadModelCatalog = useCallback(async () => {
    if (modelCatalogLoaded.current) return;
    modelCatalogLoaded.current = true;
    try {
      const catalog = await gatewayRequest("GET", "/model-config");
      setModelCatalog(catalog?.models ?? []);
      setModelGroups(catalog?.groups ?? []);
    } catch (cause) {
      modelCatalogLoaded.current = false;
      throw cause;
    }
  }, []);

  /** Hot-swaps an agent's model (`provider:model` spec) or strategy group
   *  (`group:<id>` spec); the daemon also persists the preference and
   *  broadcasts `agent_model_changed`, which keeps every workspace in
   *  sync — the local update only covers a missed event and is idempotent
   *  with the reducer. */
  const setAgentModel = async (path: string, spec: string) => {
    try {
      await gatewayRequest("PUT", `/agents/${path}/model`, { spec });
      // The effective reasoning effort comes from the model, so re-read
      // it. The read also resolves a group to the member actually serving
      // requests, which is what the registry shows.
      await refreshAgentEffort(path);
    } catch (cause) {
      appendMessage(path, makeItem("error", i18n.t("workbench:runtime.modelFailed", { cause: String(cause) })));
    }
  };

  /** Effective reasoning effort per agent path (`undefined` = not loaded,
   *  `null` = the model has no thinking support). Read from the model
   *  info endpoint, which resolves override + model default. */
  const [agentEfforts, setAgentEfforts] = useState<Record<string, string | null>>({});
  const [agentModels, setAgentModels] = useState<Record<string, AgentModelInfo>>({});
  const refreshAgentEffort = useCallback(async (path: string) => {
    if (!path) return;
    try {
      const info = await gatewayRequest("GET", `/agents/${path}/model`) as AgentModelInfo;
      setAgentEfforts((current) => ({ ...current, [path]: info?.reasoning_effort ?? null }));
      setAgentModels((current) => ({ ...current, [path]: info }));
      // The registry row shows the model serving requests — for a group,
      // its current member rather than the placeholder.
      if (info?.model) setAgents((current) => current.map((agent) => agent.path === path && agent.model !== info.model
        ? { ...agent, model: info.model, context_length: info.context_length }
        : agent));
    } catch { /* the composer pill falls back to the generic label */ }
  }, []);

  /** Sets the per-agent reasoning-effort override. The config endpoint
   *  replaces the whole runtime-override object, so read-modify-write;
   *  effort applies at request time, i.e. hot. */
  const setAgentEffort = async (path: string, effort: string) => {
    try {
      const config = await gatewayRequest("GET", `/agents/${path}/config`);
      const runtime = { ...(config?.runtime ?? {}), reasoning_effort: effort };
      await gatewayRequest("PUT", `/agents/${path}/config`, { runtime });
      setAgentEfforts((current) => ({ ...current, [path]: effort }));
    } catch (cause) {
      appendMessage(path, makeItem("error", i18n.t("workbench:runtime.effortFailed", { cause: String(cause) })));
    }
  };

  const saveDisplay = async (key: keyof DisplaySettings, next: boolean) => {
    const previous = display[key];
    setDisplay((current) => ({ ...current, [key]: next }));
    try {
      await gatewayRequest("PUT", "/settings", { key, value: next ? "1" : "0" });
    } catch (cause) {
      setDisplay((current) => ({ ...current, [key]: previous }));
      void appAlert({ title: i18n.t("common:alert.operationFailed"), description: String(cause), destructive: true });
    }
  };

  const activeContextId = activeContexts[activeAgent] ?? contexts[activeAgent]?.id ?? null;

  return {
    branchFrom,
    // connection & login
    booting,
    connected,
    connectionError,
    needsLogin,
    loginToken,
    setLoginToken,
    loginError,
    loginBusy,
    submitLogin,
    logout,
    // agent registry + view windows (tabs)
    agents,
    openTabs,
    activeAgent,
    statuses,
    selectAgent,
    spawnAgent,
    shutdownAgent,
    resumeAgent,
    storedAgents,
    refreshStoredAgents,
    closeTab,
    // contexts (the agent's sole working context)
    contexts,
    activeContexts,
    activeContextId,
    // transcript
    messages,
    historyLoading,
    streaming,
    rawMessages,
    plans,
    usage,
    display,
    saveDisplay,
    toggleDisplay: (key: keyof DisplaySettings) => saveDisplay(key, !display[key]),
    refreshHistory: () => void loadHistory(activeAgent),
    ensureAgentHistory,
    ensureAgentContext,
    storedIds,
    // composer
    draft,
    setDraft,
    drafts,
    setDraftFor,
    busy: sendingPaths[activeAgent] ? "send" : busy,
    sendingPaths,
    sendMessage,
    sendMessageTo,
    queuedMessages,
    // model switching
    modelCatalog,
    modelGroups,
    loadModelCatalog,
    setAgentModel,
    // reasoning effort
    agentEfforts,
    agentModels,
    refreshAgentEffort,
    setAgentEffort,
    // workbench panel feeds
    frameLog,
    notices,
  };
}
