// State for ACP workspaces: the list the sidebar groups sessions by. It is
// separate from the session store's state so workspace fetches never
// re-render transcripts; the session store forwards workspace events here.
import { useSyncExternalStore } from "react";
import { GatewayHttpError } from "@/gateway";
import type { AcpGatewayEvent, AcpWorkspace } from "./acp-types";
import { fetchAcpWorkspaces, type AcpWorkspaceView } from "./acp-workspace-api";

export type AcpWorkspaceStoreState = {
  workspaces: AcpWorkspaceView[] | null;
  /** Bumped on every change; components use it to reload a file listing. */
  filesRevision: Record<string, number>;
  revision: number;
  loading: boolean;
  error: string | null;
};

let state: AcpWorkspaceStoreState = {
  workspaces: null,
  filesRevision: {},
  revision: 0,
  loading: false,
  error: null,
};
const listeners = new Set<() => void>();
let inFlight: Promise<void> | null = null;
let includeArchived = false;

function emit(patch: Partial<AcpWorkspaceStoreState>): void {
  state = { ...state, ...patch, revision: state.revision + 1 };
  for (const listener of listeners) listener();
}

export function getAcpWorkspaceState(): AcpWorkspaceStoreState {
  return state;
}

export function useAcpWorkspaces(): AcpWorkspaceStoreState {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getAcpWorkspaceState,
    getAcpWorkspaceState,
  );
}

/** Reload the workspace list; concurrent callers share one request. */
export function refreshAcpWorkspaces(withArchived = includeArchived): Promise<void> {
  includeArchived = withArchived;
  if (inFlight) return inFlight;
  emit({ loading: true });
  inFlight = fetchAcpWorkspaces(withArchived)
    .then((workspaces) => {
      emit({ workspaces, error: null });
    })
    .catch((cause) => {
      // A daemon without workspaces is not a failure of the session UI.
      if (cause instanceof GatewayHttpError && cause.status === 404) {
        emit({ workspaces: [], error: null });
        return;
      }
      emit({ error: cause instanceof Error ? cause.message : String(cause) });
    })
    .finally(() => {
      inFlight = null;
      emit({ loading: false });
    });
  return inFlight;
}

export function ensureAcpWorkspacesLoaded(): Promise<void> {
  return state.workspaces === null ? refreshAcpWorkspaces() : Promise.resolve();
}

/** A workspace the REST API just returned replaces its row in the list. */
export function upsertAcpWorkspace(workspace: AcpWorkspace): void {
  if (!state.workspaces) return;
  const view = { ...workspace, session_count: 0 };
  const existing = state.workspaces.find((item) => item.id === workspace.id);
  const next = existing
    ? state.workspaces.map((item) => (item.id === workspace.id ? { ...item, ...workspace } : item))
    : [...state.workspaces, view];
  emit({ workspaces: next });
}

/** Handle the workspace events; returns whether `event` was one of them. */
export function applyAcpWorkspaceEvent(event: AcpGatewayEvent): boolean {
  if (!event || typeof event !== "object" || !("kind" in event)) return false;
  switch (event.kind) {
    case "workspace_updated": {
      // The list also carries session counts, so it is refetched rather than
      // patched from the event's one row.
      void refreshAcpWorkspaces();
      if (event.files_changed) {
        state = {
          ...state,
          filesRevision: {
            ...state.filesRevision,
            [event.workspace.id]: (state.filesRevision[event.workspace.id] ?? 0) + 1,
          },
        };
        for (const listener of listeners) listener();
      }
      return true;
    }
    case "workspace_deleted": {
      if (!state.workspaces) return true;
      emit({
        workspaces: state.workspaces.filter((item) => item.id !== event.workspace_id),
      });
      return true;
    }
    default:
      return false;
  }
}
