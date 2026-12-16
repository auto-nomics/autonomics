/**
 * Active-container sidebar toggle registry.
 *
 * Each workbench editor/container independently owns its own sidebar and
 * registers its toggle callback here while mounted. Global shortcuts like
 * Ctrl+B (and the command palette entry) dispatch directly to whichever
 * editor tab is currently focused.
 */

import { useEffect, useRef, useSyncExternalStore } from "react";
import { activeEditorContext } from "./active-editor-context";
import { getWorkbenchState, type EditorId } from "./workbench-store";

const toggles = new Map<EditorId, () => void>();
const listeners = new Set<() => void>();
let version = 0;

function emit() {
  version += 1;
  for (const listener of listeners) listener();
}

export function registerEditorSidebarToggle(
  editorId: EditorId,
  toggle: () => void,
): () => void {
  const had = toggles.has(editorId);
  toggles.set(editorId, toggle);
  if (!had) emit();
  return () => {
    if (toggles.get(editorId) === toggle) {
      toggles.delete(editorId);
      emit();
    }
  };
}

/** Whether the given editor currently owns a sidebar (reactive). */
export function useHasEditorSidebarToggle(editorId: EditorId | undefined): boolean {
  useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => version,
    () => version,
  );
  return editorId ? toggles.has(editorId) : false;
}

export function toggleEditorSidebar(editorId: EditorId): boolean {
  const toggle = toggles.get(editorId);
  if (!toggle) return false;
  toggle();
  return true;
}

export function toggleActiveEditorSidebar(): boolean {
  const { editor } = activeEditorContext(getWorkbenchState());
  if (!editor) return false;
  return toggleEditorSidebar(editor.id);
}

export function useEditorSidebarToggle(
  editorId: EditorId | undefined,
  toggle: () => void,
): void {
  const toggleRef = useRef(toggle);
  toggleRef.current = toggle;

  useEffect(() => {
    if (!editorId) return;
    return registerEditorSidebarToggle(editorId, () => toggleRef.current());
  }, [editorId]);
}
