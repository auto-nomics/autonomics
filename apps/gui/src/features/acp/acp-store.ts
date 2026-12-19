/**
 * Independent client store for the external ACP subsystem.
 *
 * Uses `useSyncExternalStore` so the sidebar, harness config tab, session tabs,
 * and activity-bar approval badge all stay synchronized with gateway REST calls
 * and live SSE `acp` frames — completely separate from internal agent runtime state.
 */

import { useSyncExternalStore } from "react";
import {
  fetchAcpAccountUsage,
  fetchAcpHarnesses,
  fetchAcpPresets,
  fetchAcpSession,
  fetchAcpSessionCommands,
  fetchAcpSessions,
  sendAcpPrompt,
  updateAcpUsagePreferences,
} from "./acp-api";
import { applyAcpWorkspaceEvent, refreshAcpWorkspaces } from "./acp-workspace-store";
import type {
  AccountUsagePreferences,
  AcpGatewayEvent,
  AvailableCommand,
  HarnessConfig,
  AccountUsageState,
  HarnessPreset,
  SessionDetail,
  SessionStatus,
  SessionSummary,
  UpdateUsagePreferencesRequest,
  UsageProviderId,
  AcpPromptAttachment,
  AcpPromptReceipt,
  AcpSelectionPrompt,
} from "./acp-types";

export type AcpStreamingBuffer = {
  turnId: string;
  text: string;
  thought: string;
  startedAt: number;
};

export type AcpLocalError = {
  id: number;
  message: string;
  time: number;
  afterSeq: number;
};

export type AcpPendingPrompt = {
  localId: string;
  text: string;
  status: "sending" | "queued";
  turnId?: string;
};

export type AcpStoreState = {
  revision: number;
  mcpRevision: number;
  skillsRevision: number;
  loaded: boolean;
  loading: boolean;
  error: string | null;
  presets: HarnessPreset[];
  harnesses: HarnessConfig[];
  sessions: SessionSummary[];
  details: Record<string, SessionDetail>;
  detailLoading: Record<string, boolean>;
  streaming: Record<string, AcpStreamingBuffer>;
  localErrors: Record<string, AcpLocalError[]>;
  pendingPrompts: Record<string, AcpPendingPrompt[]>;
  /** Quota of the external harness accounts on this machine; `null` until read. */
  accountUsage: AccountUsageState | null;
};

let state: AcpStoreState = {
  revision: 0,
  mcpRevision: 0,
  skillsRevision: 0,
  loaded: false,
  loading: false,
  error: null,
  presets: [],
  harnesses: [],
  sessions: [],
  details: {},
  detailLoading: {},
  streaming: {},
  localErrors: {},
  pendingPrompts: {},
  accountUsage: null,
};

let nextLocalErrorId = -1000;
let nextPendingPromptSeq = 1;
const promptSendChains = new Map<string, Promise<unknown>>();

function isTerminalSessionStatus(status: SessionStatus): boolean {
  return status === "idle" || status === "stopped" || status === "error";
}

function withoutStreaming(
  streaming: Record<string, AcpStreamingBuffer>,
  sessionId: string,
): Record<string, AcpStreamingBuffer> {
  if (!(sessionId in streaming)) return streaming;
  const { [sessionId]: _removed, ...rest } = streaming;
  return rest;
}

function knownSessionStatus(sessionId: string): SessionStatus | undefined {
  return (
    state.details[sessionId]?.status ??
    state.sessions.find((session) => session.id === sessionId)?.status
  );
}

function hasTrailingPersistedError(
  events: SessionDetail["events"],
  message: string,
): boolean {
  for (let i = events.length - 1; i >= 0; i -= 1) {
    const ev = events[i];
    if (ev.kind === "permission_request" || ev.kind === "plan" || ev.kind === "turn_end") {
      continue;
    }
    if (ev.kind === "error") {
      if (String(ev.payload?.message ?? "").trim() === message) {
        return true;
      }
      continue;
    }
    break;
  }
  return false;
}

/** Record an error against a specific ACP session so it renders directly in
 *  that session's message transcript even if the failure happened before the
 *  backend could persist a session event (e.g. network or HTTP errors). */
export function recordAcpSessionError(sessionId: string, cause: unknown): string {
  const message =
    (cause instanceof Error ? cause.message : String(cause)).trim() ||
    "Unknown ACP error";
  const existing = state.details[sessionId];
  if (existing && hasTrailingPersistedError(existing.events, message)) {
    return message;
  }
  const current = state.localErrors[sessionId] ?? [];
  const prev = current[current.length - 1];
  const now = Date.now();
  if (prev && prev.message === message && now - prev.time < 5_000) {
    return message;
  }
  const afterSeq = existing?.events.length
    ? existing.events[existing.events.length - 1].seq
    : 0;
  emit({
    localErrors: {
      ...state.localErrors,
      [sessionId]: [...current, { id: nextLocalErrorId--, message, time: now, afterSeq }],
    },
  });
  return message;
}

const listeners = new Set<() => void>();

function emit(patch: Partial<AcpStoreState>): void {
  state = { ...state, ...patch, revision: state.revision + 1 };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function getAcpState(): AcpStoreState {
  return state;
}

export function useAcpState(): AcpStoreState {
  return useSyncExternalStore(subscribe, getAcpState, getAcpState);
}

export function useAcpPendingPermissionCount(): number {
  const snap = useAcpState();
  return Array.isArray(snap.sessions)
    ? snap.sessions.reduce((sum, s) => sum + (s.pending_permissions_count || 0), 0)
    : 0;
}

function setSessionPendingPrompts(
  sessionId: string,
  transform: (current: AcpPendingPrompt[]) => AcpPendingPrompt[],
): void {
  const current = state.pendingPrompts[sessionId] ?? [];
  const next = transform(current);
  if (next === current) return;
  const nextMap = { ...state.pendingPrompts };
  if (next.length > 0) nextMap[sessionId] = next;
  else delete nextMap[sessionId];
  emit({ pendingPrompts: nextMap });
}

/** Submit a prompt to an ACP session while showing it immediately in the queue.
 *  Serializes HTTP requests per session so rapid submissions preserve FIFO order
 *  even while the harness is starting up or running an active turn. */
export function submitAcpPrompt(
  sessionId: string,
  text: string,
  attachments: AcpPromptAttachment[] = [],
  selection?: AcpSelectionPrompt,
): Promise<AcpPromptReceipt> {
  const localId = `acp-pending-${nextPendingPromptSeq++}`;
  setSessionPendingPrompts(sessionId, (current) => [
    ...current,
    { localId, text, status: "sending" },
  ]);

  const previous = promptSendChains.get(sessionId) ?? Promise.resolve();
  const run = previous
    .catch(() => {})
    .then(async () => {
      try {
        const res = await sendAcpPrompt(sessionId, text, attachments, selection);
        const turnId = res?.turn_id;
        const queued = Boolean(res?.queued);
        setSessionPendingPrompts(sessionId, (current) => {
          const detail = state.details[sessionId];
          const alreadyStarted = Boolean(
            turnId &&
              detail?.events.some(
                (ev) => ev.kind === "user_prompt" && ev.turn_id === turnId,
              ),
          );
          const inServerQueue = Boolean(
            turnId && detail?.queued_prompts?.some((item) => item.id === turnId),
          );
          if (!queued || alreadyStarted || inServerQueue) {
            return current.filter((item) => item.localId !== localId);
          }
          return current.map((item) =>
            item.localId === localId ? { ...item, status: "queued", turnId } : item,
          );
        });
        return res;
      } catch (cause) {
        setSessionPendingPrompts(sessionId, (current) =>
          current.filter((item) => item.localId !== localId),
        );
        throw cause;
      }
    });

  const tracked = run
    .catch(() => {})
    .finally(() => {
      if (promptSendChains.get(sessionId) === tracked) {
        promptSendChains.delete(sessionId);
      }
    });
  promptSendChains.set(sessionId, tracked);
  return run;
}

// ---------------------------------------------------------------------------
// Workbench opener bridge (registered by editor-kinds.tsx)
// ---------------------------------------------------------------------------

type AcpOpeners = {
  openSession: (sessionId: string, title?: string) => void;
  openWorkspace?: (workspaceId: string) => void;
  openHarnesses: () => void;
  openUsage?: () => void;
  closeSession: (sessionId: string) => void;
};

let openers: AcpOpeners | null = null;

export function registerAcpOpeners(impl: AcpOpeners): void {
  openers = impl;
}

export function openAcpSessionTab(sessionId: string, title?: string): void {
  openers?.openSession(sessionId, title);
}

/** Open (or focus) the ACP workspace tab on one workspace's inspector. */
export function openAcpWorkspaceTab(workspaceId: string): void {
  openers?.openWorkspace?.(workspaceId);
}

/** Open Settings at the account usage section. */
export function openAcpUsageSettings(): void {
  openers?.openUsage?.();
}

export function openAcpHarnessesTab(): void {
  openers?.openHarnesses();
}

export function closeAcpSessionTab(sessionId: string): void {
  openers?.closeSession(sessionId);
}

// ---------------------------------------------------------------------------
// Hydration & REST refresh
// ---------------------------------------------------------------------------

let overviewInFlight: Promise<void> | null = null;

export async function refreshAcpOverview(options: { silent?: boolean } = {}): Promise<void> {
  if (overviewInFlight) return overviewInFlight;
  if (!options.silent) emit({ loading: true, error: null });
  const pending = (async () => {
    try {
      const [presets, harnesses, sessions] = await Promise.all([
        fetchAcpPresets(),
        fetchAcpHarnesses(),
        fetchAcpSessions(),
      ]);
      emit({
        loaded: true,
        loading: false,
        error: null,
        presets: Array.isArray(presets) ? presets : [],
        harnesses: Array.isArray(harnesses) ? harnesses : [],
        sessions: Array.isArray(sessions) ? sessions : [],
      });
      // Session counts live on the workspace rows, so they follow the sessions.
      void refreshAcpWorkspaces();
    } catch (cause) {
      if (options.silent) return;
      emit({
        loading: false,
        error: cause instanceof Error ? cause.message : String(cause),
      });
    }
  })().finally(() => {
    overviewInFlight = null;
  });
  overviewInFlight = pending;
  return pending;
}

export function ensureAcpLoaded(): void {
  if (!state.loaded && !state.loading) {
    void refreshAcpOverview();
  }
}

const suggestionRevisions = new Map<string, number>();
const questionRevisions = new Map<string, number>();

function mergeSessionDetail(
  existing: SessionDetail | undefined,
  fetched: SessionDetail,
  revisionAtStart: number,
): SessionDetail {
  if (!existing || state.revision === revisionAtStart) return fetched;
  const eventsBySeq = new Map<number, SessionDetail["events"][number]>();
  for (const ev of fetched.events) eventsBySeq.set(ev.seq, ev);
  for (const ev of existing.events) {
    if (!eventsBySeq.has(ev.seq)) eventsBySeq.set(ev.seq, ev);
  }
  const mergedEvents = Array.from(eventsBySeq.values()).sort((a, b) => a.seq - b.seq);
  const existingNewer = existing.updated_at > fetched.updated_at;
  const keepExistingOptions =
    (existingNewer || fetched.config_options.length === 0) && existing.config_options.length > 0;
  const keepExistingModels = (existingNewer || !fetched.models) && Boolean(existing.models);
  const keepExistingModes = (existingNewer || !fetched.modes) && Boolean(existing.modes);
  const keepExistingCommands =
    (existingNewer || fetched.available_commands.length === 0) &&
    existing.available_commands.length > 0;

  return {
    ...fetched,
    ...(existingNewer
      ? {
          status: existing.status,
          live: existing.live,
          last_error: existing.last_error,
          updated_at: existing.updated_at,
          pending_permissions: existing.pending_permissions,
          pending_permissions_count: existing.pending_permissions_count,
          queued_prompts: existing.queued_prompts,
        }
      : {}),
    ...((suggestionRevisions.get(fetched.id) ?? 0) > revisionAtStart
      ? { prompt_suggestion: existing.prompt_suggestion }
      : {}),
    ...((questionRevisions.get(fetched.id) ?? 0) > revisionAtStart
      ? {
          pending_permissions: existing.pending_permissions,
          pending_permissions_count: existing.pending_permissions_count,
        }
      : {}),
    config_options: keepExistingOptions ? existing.config_options : fetched.config_options,
    models: keepExistingModels ? existing.models : fetched.models,
    modes: keepExistingModes ? existing.modes : fetched.modes,
    available_commands: keepExistingCommands
      ? existing.available_commands
      : fetched.available_commands,
    events: mergedEvents,
  };
}

export async function loadAcpSessionDetail(sessionId: string): Promise<SessionDetail | null> {
  emit({ detailLoading: { ...state.detailLoading, [sessionId]: true } });
  const revisionAtStart = state.revision;
  try {
    let fetched = await fetchAcpSession(sessionId);
    let revision = revisionAtStart;
    // A first fetch may overlap a live input event before there is a cached detail to update.
    while (!state.details[sessionId] &&
      Math.max(suggestionRevisions.get(sessionId) ?? 0, questionRevisions.get(sessionId) ?? 0) > revision) {
      revision = state.revision;
      fetched = await fetchAcpSession(sessionId);
    }
    const detail = mergeSessionDetail(state.details[sessionId], fetched, revision);
    const nextSessions = upsertSummary(state.sessions, extractSummary(detail));
    const currentLocal = state.localErrors[sessionId];
    let nextLocalErrors = state.localErrors;
    if (currentLocal && currentLocal.length > 0) {
      const remaining = currentLocal.filter(
        (entry) => !hasTrailingPersistedError(detail.events, entry.message),
      );
      if (remaining.length !== currentLocal.length) {
        nextLocalErrors = { ...state.localErrors };
        if (remaining.length > 0) nextLocalErrors[sessionId] = remaining;
        else delete nextLocalErrors[sessionId];
      }
    }
    const nextStreaming = isTerminalSessionStatus(detail.status)
      ? withoutStreaming(state.streaming, sessionId)
      : state.streaming;
    emit({
      sessions: nextSessions,
      details: { ...state.details, [sessionId]: detail },
      detailLoading: { ...state.detailLoading, [sessionId]: false },
      streaming: nextStreaming,
      localErrors: nextLocalErrors,
    });
    return detail;
  } catch {
    emit({ detailLoading: { ...state.detailLoading, [sessionId]: false } });
    return null;
  }
}

export function cacheAcpSessionDetail(detail: SessionDetail): void {
  const nextStreaming = isTerminalSessionStatus(detail.status)
    ? withoutStreaming(state.streaming, detail.id)
    : state.streaming;
  emit({
    sessions: upsertSummary(state.sessions, extractSummary(detail)),
    details: { ...state.details, [detail.id]: detail },
    streaming: nextStreaming,
  });
}

const probedCommandSessions = new Set<string>();
const commandDiscoveryInFlight = new Map<string, Promise<AvailableCommand[]>>();

/**
 * Discover available slash commands & skills for an ACP session.
 * For stopped sessions with `probe = true`, asks the gateway to run a short-lived
 * dormant ACP probe once per session and merges the result into the cached detail.
 */
export function discoverAcpSessionCommands(
  sessionId: string,
  probe = false,
): Promise<AvailableCommand[]> {
  const existing = state.details[sessionId];
  if (probe && probedCommandSessions.has(sessionId)) {
    return Promise.resolve(existing?.available_commands ?? []);
  }
  const inFlight = commandDiscoveryInFlight.get(sessionId);
  if (inFlight) return inFlight;

  const request = fetchAcpSessionCommands(sessionId, probe)
    .then((commands) => {
      if (probe) probedCommandSessions.add(sessionId);
      const current = state.details[sessionId];
      if (current && (commands.length > 0 || current.available_commands.length === 0)) {
        emit({
          details: {
            ...state.details,
            [sessionId]: { ...current, available_commands: commands },
          },
        });
      }
      return commands;
    })
    .catch(() => state.details[sessionId]?.available_commands ?? [])
    .finally(() => {
      commandDiscoveryInFlight.delete(sessionId);
    });
  commandDiscoveryInFlight.set(sessionId, request);
  return request;
}

export function bumpAcpRevision(): void {
  void refreshAcpOverview();
  for (const id of Object.keys(state.details)) {
    void loadAcpSessionDetail(id);
  }
}

// ---------------------------------------------------------------------------
// Live SSE `acp` frame reducer
// ---------------------------------------------------------------------------

let accountUsageLoad: Promise<void> | null = null;
let usagePatchSeq = 0;
const pendingUsagePatches = new Map<number, UpdateUsagePreferencesRequest>();

function mergeUsagePreferences(
  current: AccountUsagePreferences,
  patch: UpdateUsagePreferencesRequest,
): AccountUsagePreferences {
  const next: AccountUsagePreferences = {
    ...current,
    enabled_providers: patch.enabled_providers
      ? { ...current.enabled_providers, ...patch.enabled_providers }
      : current.enabled_providers,
    status_bar_windows: patch.status_bar_windows
      ? { ...current.status_bar_windows }
      : current.status_bar_windows,
  };
  if (patch.pinned_providers !== undefined) next.pinned_providers = patch.pinned_providers;
  if (patch.percentage_display !== undefined) next.percentage_display = patch.percentage_display;
  if (patch.status_bar_mode !== undefined) next.status_bar_mode = patch.status_bar_mode;
  if (patch.status_bar_windows) {
    for (const [id, value] of Object.entries(patch.status_bar_windows)) {
      const key = id as UsageProviderId;
      if (value === "auto" || value === undefined) delete next.status_bar_windows[key];
      else next.status_bar_windows[key] = value;
    }
  }
  if (patch.poll_interval_secs !== undefined) next.poll_interval_secs = patch.poll_interval_secs;
  if (patch.gemini_cli_oauth_enabled !== undefined) {
    next.gemini_cli_oauth_enabled = patch.gemini_cli_oauth_enabled;
  }
  if (
    patch.minimax_endpoint_mode === "overseas" ||
    patch.minimax_endpoint_mode === "cn" ||
    patch.minimax_endpoint_mode === "cn-platform"
  ) {
    next.minimax_endpoint_mode = patch.minimax_endpoint_mode;
  }
  if (patch.zcode_site === "zai" || patch.zcode_site === "bigmodel") {
    next.zcode_site = patch.zcode_site;
  }
  return next;
}

function applyPendingUsagePatches(usage: AccountUsageState): AccountUsageState {
  if (pendingUsagePatches.size === 0) return usage;
  let preferences = usage.preferences;
  for (const patch of pendingUsagePatches.values()) {
    preferences = mergeUsagePreferences(preferences, patch);
  }
  return { ...usage, preferences };
}

/** Read the account usage state once; later changes arrive as SSE events. */
export function ensureAcpAccountUsageLoaded(): void {
  if (state.accountUsage || accountUsageLoad) return;
  accountUsageLoad = fetchAcpAccountUsage()
    .then((accountUsage) => {
      emit({ accountUsage: applyPendingUsagePatches(accountUsage) });
    })
    .catch(() => {})
    .finally(() => {
      accountUsageLoad = null;
    });
}

/** Replace the account usage state with a fresher one (a REST answer). */
export function setAcpAccountUsage(accountUsage: AccountUsageState): void {
  emit({ accountUsage: applyPendingUsagePatches(accountUsage) });
}

/**
 * Optimistically apply a preference patch so controlled controls update
 * immediately, then reconcile with the gateway response (or roll back on error).
 */
export async function patchAcpAccountUsagePreferences(
  changes: UpdateUsagePreferencesRequest,
): Promise<AccountUsageState> {
  const id = ++usagePatchSeq;
  const previous = state.accountUsage;
  pendingUsagePatches.set(id, changes);
  if (previous) {
    emit({
      accountUsage: {
        ...previous,
        preferences: mergeUsagePreferences(previous.preferences, changes),
      },
    });
  }
  try {
    const fresh = await updateAcpUsagePreferences(changes);
    pendingUsagePatches.delete(id);
    emit({ accountUsage: applyPendingUsagePatches(fresh) });
    return fresh;
  } catch (error) {
    pendingUsagePatches.delete(id);
    if (previous) {
      emit({ accountUsage: applyPendingUsagePatches(previous) });
    }
    void fetchAcpAccountUsage()
      .then((fresh) => {
        emit({ accountUsage: applyPendingUsagePatches(fresh) });
      })
      .catch(() => {});
    throw error;
  }
}

export function applyAcpEvent(event: AcpGatewayEvent): void {
  if (!event || typeof event !== "object" || !("kind" in event)) return;
  if (applyAcpWorkspaceEvent(event)) return;

  switch (event.kind) {
    case "harnesses_changed": {
      void fetchAcpHarnesses()
        .then((harnesses) => emit({ harnesses }))
        .catch(() => {});
      return;
    }
    case "session_created":
    case "session_updated": {
      const summary = event.session;
      const sessions = upsertSummary(state.sessions, summary);
      const existing = state.details[summary.id];
      if (!summary.live && existing?.prompt_suggestion) {
        suggestionRevisions.set(summary.id, state.revision + 1);
      }
      const details = existing
        ? {
            ...state.details,
            [summary.id]: {
              ...existing,
              ...summary,
              prompt_suggestion: summary.live ? existing.prompt_suggestion : null,
            },
          }
        : state.details;
      const streaming = isTerminalSessionStatus(summary.status)
        ? withoutStreaming(state.streaming, summary.id)
        : state.streaming;
      emit({ sessions, details, streaming });
      return;
    }
    case "session_deleted": {
      suggestionRevisions.delete(event.session_id);
      questionRevisions.delete(event.session_id);
      const sessions = state.sessions.filter((s) => s.id !== event.session_id);
      const { [event.session_id]: _removed, ...restDetails } = state.details;
      const { [event.session_id]: _removedStream, ...restStreaming } = state.streaming;
      const { [event.session_id]: _removedErrors, ...restLocalErrors } = state.localErrors;
      const { [event.session_id]: _removedPending, ...restPendingPrompts } = state.pendingPrompts;
      emit({
        sessions,
        details: restDetails,
        streaming: restStreaming,
        localErrors: restLocalErrors,
        pendingPrompts: restPendingPrompts,
      });
      return;
    }
    case "session_event": {
      const existing = state.details[event.session_id];
      const buf = state.streaming[event.session_id];
      const sameTurn = buf && (!event.event.turn_id || event.event.turn_id === buf.turnId);
      if (!existing) {
        if (sameTurn && (event.event.kind === "turn_end" || event.event.kind === "error")) {
          const nextStreaming = withoutStreaming(state.streaming, event.session_id);
          if (nextStreaming !== state.streaming) emit({ streaming: nextStreaming });
        }
        return;
      }
      const already = existing.events.some((item) => item.seq === event.event.seq);
      const nextEvents = already ? existing.events : [...existing.events, event.event];
      let nextQueuedPrompts = existing.queued_prompts;
      let nextPendingPrompts = state.pendingPrompts;
      if (event.event.kind === "user_prompt" && event.event.turn_id) {
        const turnId = event.event.turn_id;
        if (nextQueuedPrompts?.some((item) => item.id === turnId)) {
          nextQueuedPrompts = nextQueuedPrompts.filter((item) => item.id !== turnId);
        }
        const currentPending = state.pendingPrompts[event.session_id];
        if (currentPending?.some((item) => item.turnId === turnId)) {
          const remaining = currentPending.filter((item) => item.turnId !== turnId);
          nextPendingPrompts = { ...state.pendingPrompts };
          if (remaining.length > 0) nextPendingPrompts[event.session_id] = remaining;
          else delete nextPendingPrompts[event.session_id];
        }
      }
      let nextStreaming = state.streaming;
      if (!already && sameTurn && (event.event.kind === "turn_end" || event.event.kind === "error")) {
        nextStreaming = withoutStreaming(state.streaming, event.session_id);
      } else if (!already && sameTurn && (event.event.kind === "assistant_message" || event.event.kind === "thought")) {
        const nextText = event.event.kind === "assistant_message" ? "" : buf.text;
        const nextThought = event.event.kind === "thought" ? "" : buf.thought;
        nextStreaming = !nextText && !nextThought
          ? withoutStreaming(state.streaming, event.session_id)
          : {
              ...state.streaming,
              [event.session_id]: {
                ...buf,
                text: nextText,
                thought: nextThought,
              },
            };
      }
      let nextLocalErrors = state.localErrors;
      if (event.event.kind === "error") {
        const persistedMsg = String(event.event.payload?.message ?? "").trim();
        const currentLocal = state.localErrors[event.session_id];
        if (currentLocal && currentLocal.length > 0 && persistedMsg) {
          const idx = currentLocal.findIndex((entry) => entry.message === persistedMsg);
          if (idx >= 0) {
            const remaining = [
              ...currentLocal.slice(0, idx),
              ...currentLocal.slice(idx + 1),
            ];
            nextLocalErrors = { ...state.localErrors };
            if (remaining.length > 0) nextLocalErrors[event.session_id] = remaining;
            else delete nextLocalErrors[event.session_id];
          }
        }
      }
      emit({
        details: {
          ...state.details,
          [event.session_id]: {
            ...existing,
            events: nextEvents,
            queued_prompts: nextQueuedPrompts,
          },
        },
        streaming: nextStreaming,
        localErrors: nextLocalErrors,
        pendingPrompts: nextPendingPrompts,
      });
      return;
    }
    case "message_chunk": {
      if (!event.turn_id) {
        const status = knownSessionStatus(event.session_id);
        if (status && isTerminalSessionStatus(status)) return;
      }
      const existing = state.streaming[event.session_id];
      const sameTurn =
        existing &&
        (!existing.turnId || !event.turn_id || existing.turnId === event.turn_id);
      const current = sameTurn
        ? existing
        : {
            turnId: event.turn_id,
            text: "",
            thought: "",
            startedAt: Date.now(),
          };
      emit({
        streaming: {
          ...state.streaming,
          [event.session_id]: {
            turnId: event.turn_id || current.turnId,
            text: current.text + event.text,
            thought: current.thought,
            startedAt: current.startedAt,
          },
        },
      });
      return;
    }
    case "thought_chunk": {
      if (!event.turn_id) {
        const status = knownSessionStatus(event.session_id);
        if (status && isTerminalSessionStatus(status)) return;
      }
      const existing = state.streaming[event.session_id];
      const sameTurn =
        existing &&
        (!existing.turnId || !event.turn_id || existing.turnId === event.turn_id);
      const current = sameTurn
        ? existing
        : {
            turnId: event.turn_id,
            text: "",
            thought: "",
            startedAt: Date.now(),
          };
      emit({
        streaming: {
          ...state.streaming,
          [event.session_id]: {
            turnId: event.turn_id || current.turnId,
            text: current.text,
            thought: current.thought + event.text,
            startedAt: current.startedAt,
          },
        },
      });
      return;
    }
    case "plan_updated": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, plan: event.entries },
        },
      });
      return;
    }
    case "config_options_updated": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, config_options: event.config_options },
        },
      });
      return;
    }
    case "mode_updated": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      const nextModes = event.modes ?? (existing.modes
        ? { ...existing.modes, current_mode_id: event.current_mode_id }
        : { current_mode_id: event.current_mode_id, available_modes: [] });
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, modes: nextModes },
        },
      });
      return;
    }
    case "models_updated": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, models: event.models },
        },
      });
      return;
    }
    case "commands_updated": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, available_commands: event.commands },
        },
      });
      return;
    }
    case "prompt_suggestion_updated": {
      suggestionRevisions.set(event.session_id, state.revision + 1);
      const existing = state.details[event.session_id];
      if (!existing) {
        emit({});
        return;
      }
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, prompt_suggestion: event.suggestion },
        },
      });
      return;
    }
    case "usage_updated": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, usage: event.usage },
        },
      });
      return;
    }
    case "permission_requested": {
      questionRevisions.set(event.session_id, state.revision + 1);
      const existing = state.details[event.session_id];
      if (!existing) {
        emit({});
        return;
      }
      const already = existing.pending_permissions.some(
        (p) => p.request_id === event.permission.request_id,
      );
      const pending_permissions = already
        ? existing.pending_permissions
        : [...existing.pending_permissions, event.permission];
      emit({
        details: {
          ...state.details,
          [event.session_id]: {
            ...existing,
            pending_permissions,
            pending_permissions_count: pending_permissions.length,
          },
        },
      });
      return;
    }
    case "question_resolved":
    case "permission_resolved": {
      questionRevisions.set(event.session_id, state.revision + 1);
      const existing = state.details[event.session_id];
      if (!existing) {
        emit({});
        return;
      }
      const pending_permissions = existing.pending_permissions.filter(
        (p) => p.request_id !== event.request_id,
      );
      emit({
        details: {
          ...state.details,
          [event.session_id]: {
            ...existing,
            pending_permissions,
            pending_permissions_count: pending_permissions.length,
          },
        },
      });
      return;
    }
    case "stderr_line": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      const stderr = [...existing.stderr.slice(-255), event.line];
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, stderr },
        },
      });
      return;
    }
    case "turn_finished": {
      const streaming = state.streaming[event.session_id]?.turnId === event.turn_id
        ? withoutStreaming(state.streaming, event.session_id) : state.streaming;
      let nextPendingPrompts = state.pendingPrompts;
      const currentPending = state.pendingPrompts[event.session_id];
      if (currentPending?.some((item) => item.turnId === event.turn_id)) {
        const remaining = currentPending.filter((item) => item.turnId !== event.turn_id);
        nextPendingPrompts = { ...state.pendingPrompts };
        if (remaining.length > 0) nextPendingPrompts[event.session_id] = remaining;
        else delete nextPendingPrompts[event.session_id];
      }
      emit({ streaming, pendingPrompts: nextPendingPrompts });
      return;
    }
    case "queue_updated": {
      const existing = state.details[event.session_id];
      const serverIds = new Set(event.queued_prompts.map((item) => item.id));
      let nextPendingPrompts = state.pendingPrompts;
      const currentPending = state.pendingPrompts[event.session_id];
      if (currentPending?.some((item) => item.turnId && serverIds.has(item.turnId))) {
        const remaining = currentPending.filter(
          (item) => !item.turnId || !serverIds.has(item.turnId),
        );
        nextPendingPrompts = { ...state.pendingPrompts };
        if (remaining.length > 0) nextPendingPrompts[event.session_id] = remaining;
        else delete nextPendingPrompts[event.session_id];
      }
      emit({
        ...(existing
          ? {
              details: {
                ...state.details,
                [event.session_id]: { ...existing, queued_prompts: event.queued_prompts },
              },
            }
          : {}),
        pendingPrompts: nextPendingPrompts,
      });
      return;
    }
    case "tool_call":
      // Persisted `session_event` carries the merged tool_call snapshot.
      return;
    case "mcp_servers_changed":
      emit({ mcpRevision: state.mcpRevision + 1 });
      return;
    case "skills_changed":
      emit({ skillsRevision: state.skillsRevision + 1 });
      return;
    case "account_usage_updated":
      if (event.state && typeof event.state === "object") {
        emit({ accountUsage: applyPendingUsagePatches(event.state) });
      }
      return;
  }
}

function extractSummary(detail: SessionDetail): SessionSummary {
  return {
    id: detail.id,
    harness_id: detail.harness_id,
    harness_name: detail.harness_name,
    title: detail.title,
    cwd: detail.cwd,
    additional_dirs: detail.additional_dirs ?? [],
    workspace_id: detail.workspace_id,
    read_only_dirs: detail.read_only_dirs,
    external_session_id: detail.external_session_id,
    permission_mode: detail.permission_mode,
    selection_only: detail.selection_only,
    attach_mcp: detail.attach_mcp,
    mcp_access: detail.mcp_access ?? "read_only",
    mcp_attached: detail.mcp_attached,
    status: detail.status,
    live: detail.live,
    pending_permissions_count: detail.pending_permissions_count,
    last_error: detail.last_error,
    linked_skill_roots: detail.linked_skill_roots,
    standing_instructions: detail.standing_instructions,
    tools_off: detail.tools_off,
    forked_from: detail.forked_from,
    handoff: detail.handoff,
    created_at: detail.created_at,
    updated_at: detail.updated_at,
  };
}

function upsertSummary(list: SessionSummary[], item: SessionSummary): SessionSummary[] {
  const without = list.filter((entry) => entry.id !== item.id);
  const next = [item, ...without];
  next.sort((a, b) => b.updated_at - a.updated_at || b.created_at - a.created_at);
  return next;
}
