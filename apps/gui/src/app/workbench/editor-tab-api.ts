import { createContext, useContext, useEffect, useRef, useSyncExternalStore } from "react";
import { editorKind } from "./editor-registry";
import { clearEditorSelection } from "./editor-selection";
import { registerEditorSidebarToggle } from "./sidebar-toggle-registry";
import {
  allGroups,
  closeEditor,
  getWorkbenchState,
  patchEditorParams,
  patchEditorState,
  type EditorRef,
} from "./workbench-store";

export interface EditorTabApi {
  readonly id: string;
  readonly kind: string;
  readonly active: boolean;
  /** Override the displayed tab title; pass null or empty string to restore kind.title(). */
  setTitle: (title: string | null) => void;
  /** Update editor.state (supports a plain value or functional updater). */
  setState: <T = unknown>(next: T | ((current: T | undefined) => T)) => void;
  /** Merge fields into editor.params. */
  setParams: (params: Record<string, unknown>) => void;
  /** Close this tab. */
  close: () => void;
  /** Clear this tab's preserved text selection. */
  clearSelection: () => void;
}

const titleOverrides = new Map<string, string>();
let titleVersion = 0;
const titleListeners = new Set<() => void>();

function emitTitles() {
  titleVersion += 1;
  for (const listener of titleListeners) listener();
}

export function setEditorTitleOverride(editorId: string, title: string | null): void {
  const normalized = title?.trim() ?? "";
  if (!normalized) {
    if (titleOverrides.delete(editorId)) emitTitles();
    return;
  }
  if (titleOverrides.get(editorId) === normalized) return;
  titleOverrides.set(editorId, normalized);
  emitTitles();
}

export function clearEditorTitleOverride(editorId: string): void {
  if (titleOverrides.delete(editorId)) emitTitles();
}

export function getEditorTitleOverride(editorId: string): string | undefined {
  return titleOverrides.get(editorId);
}

export function resolveEditorTitle(editor: EditorRef): string {
  const override = titleOverrides.get(editor.id);
  if (override) return override;
  return editorKind(editor.kind)?.title(editor) ?? editor.id;
}

/** Subscribe to any tab title override changes (used by EditorTabs). */
export function useEditorTitleVersion(): number {
  return useSyncExternalStore(
    (listener) => {
      titleListeners.add(listener);
      return () => { titleListeners.delete(listener); };
    },
    () => titleVersion,
    () => titleVersion,
  );
}

export function createEditorTabApi(editor: EditorRef, active: boolean): EditorTabApi {
  const { id, kind } = editor;
  return {
    id,
    kind,
    active,
    setTitle: (title) => setEditorTitleOverride(id, title),
    setState: (next) => {
      if (typeof next === "function") {
        const current = allGroups(getWorkbenchState().groups)
          .flatMap(([, group]) => group.editors)
          .find((item) => item.id === id)?.state;
        patchEditorState(id, (next as (prev: unknown) => unknown)(current));
      } else {
        patchEditorState(id, next);
      }
    },
    setParams: (params) => patchEditorParams(id, params),
    close: () => closeEditor(id),
    clearSelection: () => clearEditorSelection(id),
  };
}

const EditorTabContext = createContext<EditorTabApi | null>(null);

export const EditorTabProvider = EditorTabContext.Provider;

export function useOptionalEditorTab(): EditorTabApi | null {
  return useContext(EditorTabContext);
}

export function useEditorTab(): EditorTabApi {
  const api = useContext(EditorTabContext);
  if (!api) throw new Error("useEditorTab must be used inside an EditorTabProvider");
  return api;
}

/** Register this container's sidebar toggle for the active workbench tab (Ctrl+B).
 *  Safe no-op when rendered outside a workbench tab (e.g. standalone test mounts). */
export function useTabSidebarToggle(toggle: () => void, enabled = true): void {
  const tab = useOptionalEditorTab();
  const toggleRef = useRef(toggle);
  toggleRef.current = toggle;

  useEffect(() => {
    if (!enabled || !tab?.id) return;
    return registerEditorSidebarToggle(tab.id, () => toggleRef.current());
  }, [tab?.id, enabled]);
}
