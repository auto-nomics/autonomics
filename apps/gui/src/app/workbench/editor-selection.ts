import { useSyncExternalStore } from "react";

export interface EditorTextSelection {
  editorId: string;
  editorKind: string;
  editorTitle: string;
  text: string;
  /** Cloned Range so visual highlight survives clicks outside the tab. */
  range: Range | null;
  /** True when the native browser selection has moved outside this tab. */
  preserved: boolean;
  updatedAt: number;
}

const HIGHLIGHT_NAME = "editor-preserved-selection";
const MAX_SELECTION_CHARS = 12_000;

const byEditor = new Map<string, EditorTextSelection>();
let activeEditorId: string | null = null;
let cachedSelections: EditorTextSelection[] = [];
const listeners = new Set<() => void>();

function rebuildCache() {
  cachedSelections = [...byEditor.values()].sort((a, b) => a.updatedAt - b.updatedAt);
}

function emit() {
  rebuildCache();
  for (const listener of listeners) listener();
}

function syncPreservedHighlights() {
  const registry = typeof CSS !== "undefined" ? (CSS as unknown as { highlights?: Map<string, unknown> }).highlights : undefined;
  const HighlightCtor = typeof globalThis !== "undefined" ? (globalThis as unknown as { Highlight?: new (...ranges: Range[]) => unknown }).Highlight : undefined;
  if (!registry || !HighlightCtor) return;

  const ranges: Range[] = [];
  for (const [editorId, selection] of byEditor) {
    if (!selection.preserved || !selection.range) continue;
    const { startContainer, endContainer } = selection.range;
    if (!startContainer.isConnected || !endContainer.isConnected) {
      byEditor.delete(editorId);
      if (activeEditorId === editorId) activeEditorId = null;
      continue;
    }
    ranges.push(selection.range);
  }

  if (ranges.length > 0) {
    registry.set(HIGHLIGHT_NAME, new HighlightCtor(...ranges));
  } else {
    registry.delete(HIGHLIGHT_NAME);
  }
}

export function setEditorSelection(input: {
  editorId: string;
  editorKind: string;
  editorTitle: string;
  text: string;
  range: Range | null;
}): void {
  const normalized = input.text.trim();
  if (!normalized) {
    clearEditorSelection(input.editorId);
    return;
  }
  const clipped = normalized.length > MAX_SELECTION_CHARS ? normalized.slice(0, MAX_SELECTION_CHARS) : normalized;
  const prev = byEditor.get(input.editorId);
  const next: EditorTextSelection = {
    editorId: input.editorId,
    editorKind: input.editorKind,
    editorTitle: input.editorTitle,
    text: clipped,
    range: input.range,
    preserved: false,
    updatedAt: Date.now(),
  };
  byEditor.set(input.editorId, next);
  activeEditorId = input.editorId;
  syncPreservedHighlights();
  if (!prev || prev.text !== next.text || prev.editorTitle !== next.editorTitle || prev.preserved !== next.preserved) {
    emit();
  }
}

export function setEditorSelectionPreserved(editorId: string, preserved: boolean): void {
  const current = byEditor.get(editorId);
  if (!current || current.preserved === preserved) return;
  byEditor.set(editorId, { ...current, preserved });
  syncPreservedHighlights();
  emit();
}

export function clearEditorSelection(editorId: string): void {
  if (!byEditor.has(editorId)) return;
  byEditor.delete(editorId);
  if (activeEditorId === editorId) {
    // Fall back to the most recently updated remaining selection, if any.
    let latest: EditorTextSelection | null = null;
    for (const candidate of byEditor.values()) {
      if (!latest || candidate.updatedAt > latest.updatedAt) latest = candidate;
    }
    activeEditorId = latest?.editorId ?? null;
  }
  syncPreservedHighlights();
  emit();
}

export function clearActiveEditorSelection(): void {
  if (!activeEditorId) return;
  clearEditorSelection(activeEditorId);
}

export function clearAllEditorSelections(): void {
  if (byEditor.size === 0) return;
  byEditor.clear();
  activeEditorId = null;
  syncPreservedHighlights();
  emit();
}

export function getEditorSelections(): EditorTextSelection[] {
  return cachedSelections;
}

export function useEditorSelections(): EditorTextSelection[] {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    getEditorSelections,
    getEditorSelections,
  );
}

export function getActiveEditorSelection(): EditorTextSelection | null {
  if (!activeEditorId) return null;
  return byEditor.get(activeEditorId) ?? null;
}

export function useActiveEditorSelection(): EditorTextSelection | null {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    getActiveEditorSelection,
    getActiveEditorSelection,
  );
}
