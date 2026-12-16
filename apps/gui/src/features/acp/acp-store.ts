/**
 * Independent client store for the external ACP subsystem.
 *
 * Uses `useSyncExternalStore` so the sidebar, harness config tab, session tabs,
 * and activity-bar approval badge all stay synchronized with gateway REST calls
 * and live SSE `acp` frames — completely separate from internal agent runtime state.
 */

import { useSyncExternalStore } from "react";
import {
  fetchAcpHarnesses,
  fetchAcpPresets,
  fetchAcpSession,
  fetchAcpSessions,
} from "./acp-api";
import type {
  AcpGatewayEvent,
  HarnessConfig,
  HarnessPreset,
  SessionDetail,
  SessionSummary,
} from "./acp-types";

export type AcpStreamingBuffer = {
  turnId: string;
  text: string;
  thought: string;
};

export type AcpLocalError = {
  id: number;
  message: string;
  time: number;
  afterSeq: number;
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
};

let nextLocalErrorId = -1000;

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

// ---------------------------------------------------------------------------
// Workbench opener bridge (registered by editor-kinds.tsx)
// ---------------------------------------------------------------------------

type AcpOpeners = {
  openSession: (sessionId: string, title?: string) => void;
  openHarnesses: () => void;
  closeSession: (sessionId: string) => void;
};

let openers: AcpOpeners | null = null;

export function registerAcpOpeners(impl: AcpOpeners): void {
  openers = impl;
}

export function openAcpSessionTab(sessionId: string, title?: string): void {
  openers?.openSession(sessionId, title);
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

function mergeSessionDetail(
  existing: SessionDetail | undefined,
  fetched: SessionDetail,
  sseAdvanced: boolean,
): SessionDetail {
  if (!existing || !sseAdvanced) return fetched;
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
    const fetched = await fetchAcpSession(sessionId);
    const detail = mergeSessionDetail(
      state.details[sessionId],
      fetched,
      state.revision !== revisionAtStart,
    );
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
    emit({
      sessions: nextSessions,
      details: { ...state.details, [sessionId]: detail },
      detailLoading: { ...state.detailLoading, [sessionId]: false },
      localErrors: nextLocalErrors,
    });
    return detail;
  } catch {
    emit({ detailLoading: { ...state.detailLoading, [sessionId]: false } });
    return null;
  }
}

export function cacheAcpSessionDetail(detail: SessionDetail): void {
  emit({
    sessions: upsertSummary(state.sessions, extractSummary(detail)),
    details: { ...state.details, [detail.id]: detail },
  });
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

export function applyAcpEvent(event: AcpGatewayEvent): void {
  if (!event || typeof event !== "object" || !("kind" in event)) return;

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
      const details = existing
        ? { ...state.details, [summary.id]: { ...existing, ...summary } }
        : state.details;
      emit({ sessions, details });
      return;
    }
    case "session_deleted": {
      const sessions = state.sessions.filter((s) => s.id !== event.session_id);
      const { [event.session_id]: _removed, ...restDetails } = state.details;
      const { [event.session_id]: _removedStream, ...restStreaming } = state.streaming;
      const { [event.session_id]: _removedErrors, ...restLocalErrors } = state.localErrors;
      emit({
        sessions,
        details: restDetails,
        streaming: restStreaming,
        localErrors: restLocalErrors,
      });
      return;
    }
    case "session_event": {
      const existing = state.details[event.session_id];
      if (!existing) return;
      const already = existing.events.some((item) => item.seq === event.event.seq);
      const nextEvents = already ? existing.events : [...existing.events, event.event];
      let nextStreaming = state.streaming;
      const buf = state.streaming[event.session_id];
      if (buf && (event.event.kind === "assistant_message" || event.event.kind === "thought")) {
        nextStreaming = {
          ...state.streaming,
          [event.session_id]: {
            ...buf,
            text: event.event.kind === "assistant_message" ? "" : buf.text,
            thought: event.event.kind === "thought" ? "" : buf.thought,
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
          [event.session_id]: { ...existing, events: nextEvents },
        },
        streaming: nextStreaming,
        localErrors: nextLocalErrors,
      });
      return;
    }
    case "message_chunk": {
      const current = state.streaming[event.session_id] ?? {
        turnId: event.turn_id,
        text: "",
        thought: "",
      };
      emit({
        streaming: {
          ...state.streaming,
          [event.session_id]: {
            turnId: event.turn_id || current.turnId,
            text: current.text + event.text,
            thought: current.thought,
          },
        },
      });
      return;
    }
    case "thought_chunk": {
      const current = state.streaming[event.session_id] ?? {
        turnId: event.turn_id,
        text: "",
        thought: "",
      };
      emit({
        streaming: {
          ...state.streaming,
          [event.session_id]: {
            turnId: event.turn_id || current.turnId,
            text: current.text,
            thought: current.thought + event.text,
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
      const existing = state.details[event.session_id];
      if (!existing) return;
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
    case "permission_resolved": {
      const existing = state.details[event.session_id];
      if (!existing) return;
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
      const { [event.session_id]: _cleared, ...restStreaming } = state.streaming;
      emit({ streaming: restStreaming });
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
    external_session_id: detail.external_session_id,
    permission_mode: detail.permission_mode,
    attach_mcp: detail.attach_mcp,
    mcp_attached: detail.mcp_attached,
    status: detail.status,
    live: detail.live,
    pending_permissions_count: detail.pending_permissions_count,
    last_error: detail.last_error,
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
