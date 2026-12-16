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
};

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

export async function loadAcpSessionDetail(sessionId: string): Promise<SessionDetail | null> {
  emit({ detailLoading: { ...state.detailLoading, [sessionId]: true } });
  try {
    const detail = await fetchAcpSession(sessionId);
    const nextSessions = upsertSummary(state.sessions, extractSummary(detail));
    emit({
      sessions: nextSessions,
      details: { ...state.details, [sessionId]: detail },
      detailLoading: { ...state.detailLoading, [sessionId]: false },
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
      emit({ sessions, details: restDetails, streaming: restStreaming });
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
      emit({
        details: {
          ...state.details,
          [event.session_id]: { ...existing, events: nextEvents },
        },
        streaming: nextStreaming,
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
