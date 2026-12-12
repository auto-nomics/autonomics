/**
 * The Markdown a cell is being edited with, by entry. One cell per entry is
 * in the editor at a time, so the entry identifies the draft. Other parts of
 * the workbench can read what is being typed without reaching into the editor.
 */
const drafts = new Map<string, string>();

export function setCellDraft(entryId: string, text: string | null) {
  if (text === null) drafts.delete(entryId);
  else drafts.set(entryId, text);
}

/** The draft being edited for `entryId`, or `undefined` when no cell is open. */
export function getCellDraft(entryId: string): string | undefined {
  return drafts.get(entryId);
}
