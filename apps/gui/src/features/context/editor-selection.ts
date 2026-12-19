import type { ContextLocation } from "./context-location";
import { useSyncExternalStore } from "react";

export interface EditorTextSelection {
  editorId: string;
  editorKind: string;
  editorTitle: string;
  source?: string;
  location?: ContextLocation;
  text: string;
  /** DOM selections keep a cloned Range for highlighting. Model selections use null. */
  range: Range | null;
  /** True when the native browser selection has moved outside this tab. */
  preserved: boolean;
  updatedAt: number;
}

const HIGHLIGHT_NAME = "editor-preserved-selection";
const MAX_SELECTION_CHARS = 12_000;

const byEditor = new Map<string, EditorTextSelection>();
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
  source?: string;
  location?: ContextLocation;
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
    source: input.source,
    location: input.location,
    text: clipped,
    range: input.range,
    preserved: false,
    updatedAt: Date.now(),
  };
  byEditor.set(input.editorId, next);
  syncPreservedHighlights();
  if (!prev || prev.text !== next.text || prev.editorTitle !== next.editorTitle || prev.source !== next.source || JSON.stringify(prev.location) !== JSON.stringify(next.location) || prev.preserved !== next.preserved) {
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

export function clearEditorSelection(editorId: string, domOnly = false): void {
  const current = byEditor.get(editorId);
  if (!current || (domOnly && !current.range)) return;
  byEditor.delete(editorId);
  syncPreservedHighlights();
  emit();
}

export function clearAllEditorSelections(): void {
  if (byEditor.size === 0) return;
  byEditor.clear();
  syncPreservedHighlights();
  emit();
}

function getEditorSelections(): EditorTextSelection[] {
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
