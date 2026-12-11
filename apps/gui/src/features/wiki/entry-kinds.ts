import { useSyncExternalStore } from "react";
import i18n from "@/i18n";
import { createEntry } from "./wiki-api";

/**
 * Client registry of entry kinds. Each kind knows how to produce a valid empty
 * body, which is all the shared creation path needs to make one.
 * Mirrors `crates/wiki/src/kinds.rs`.
 */
export type EntryKindDef = {
  name: string;
  /** i18n key suffix under `wiki:create`. */
  labelKey: string;
  emptyBody: () => unknown;
};

export const ENTRY_KINDS: EntryKindDef[] = [
  { name: "text", labelKey: "text", emptyBody: () => "" },
  { name: "plan", labelKey: "plan", emptyBody: () => ({ steps: [], notes: "" }) },
];

export function entryKind(name: string): EntryKindDef {
  return ENTRY_KINDS.find(kind => kind.name === name) ?? ENTRY_KINDS[0];
}

export function entryKindLabel(kind: EntryKindDef) {
  return i18n.t(`wiki:create.kind.${kind.labelKey}`);
}

/**
 * Create an entry of any kind. This is the one creation path: the sidebar
 * button, the command palette and the missing-link prompt all call it.
 * A text entry takes Markdown `content`; other kinds take their structured `body`.
 */
export async function createEntryOfKind(kind: string, title: string, options: { content?: string; tags?: string[] } = {}) {
  const def = entryKind(kind);
  if (def.name !== kind) throw new Error(`Unknown entry kind: ${kind}`);
  return await createEntry({
    title,
    kind,
    content: def.name === "text" ? options.content : undefined,
    body: def.name === "text" ? undefined : def.emptyBody(),
    tags: options.tags ?? [],
  });
}

type Draft = { open: boolean; kind: string; title: string };

let draft: Draft = { open: false, kind: "text", title: "" };
const listeners = new Set<() => void>();

function set(next: Draft) {
  draft = next;
  for (const listener of listeners) listener();
}

/** Open the shared "new entry" dialog, optionally with a kind or title chosen. */
export function openNewEntryDialog(options: { kind?: string; title?: string } = {}) {
  set({ open: true, kind: options.kind ?? draft.kind, title: options.title ?? "" });
}

export function closeNewEntryDialog() {
  set({ ...draft, open: false });
}

export function patchNewEntryDraft(patch: Partial<Pick<Draft, "kind" | "title">>) {
  set({ ...draft, ...patch });
}

export function useNewEntryDraft(): Draft {
  return useSyncExternalStore(
    listener => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => draft,
    () => draft,
  );
}
