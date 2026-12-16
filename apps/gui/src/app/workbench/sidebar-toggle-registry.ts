/**
 * Active-container sidebar toggle registry.
 *
 * Each workbench editor/container independently owns its own sidebar and
 * registers its toggle callback here while mounted. Global shortcuts like
 * Ctrl+B (and the command palette entry) dispatch directly to whichever
 * editor tab is currently focused.
 */

import { useEffect, useRef } from "react";
import { activeEditorContext } from "./active-editor-context";
import { getWorkbenchState, type EditorId } from "./workbench-store";

const toggles = new Map<EditorId, () => void>();

export function registerEditorSidebarToggle(
  editorId: EditorId,
  toggle: () => void,
): () => void {
  toggles.set(editorId, toggle);
  return () => {
    if (toggles.get(editorId) === toggle) {
      toggles.delete(editorId);
    }
  };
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
