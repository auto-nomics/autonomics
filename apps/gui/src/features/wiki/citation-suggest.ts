import { isInsideSourceCode } from "./wikilink-suggest";

export type ActiveCitationQuery = {
  /** Position of the opening `[@`. */
  start: number;
  /** Caret: the end of the text being typed as a key. */
  end: number;
  /** Text after `[@` (or after the last `; @`) up to the caret. */
  query: string;
  /** The `[@` already holds other keys, so a completion is appended with `; @`. */
  inGroup: boolean;
};

const OPEN_GROUP = /(?:^|[^\\])\[@([^\]\n]*)$/;

/**
 * Detect a citation being typed right before the caret: `[@que`, or a further
 * key inside an open group such as `[@a2020; @que`. A group that already has
 * its `]`, code spans, fences and an escaped `\[@` are not active.
 */
export function findActiveCitationQuery(
  value: string,
  selectionStart: number,
  selectionEnd: number,
): ActiveCitationQuery | null {
  if (selectionStart !== selectionEnd) return null;
  const pos = selectionStart;
  if (isInsideSourceCode(value, pos)) return null;
  const lineStart = value.lastIndexOf("\n", pos - 1) + 1;
  const lineBefore = value.slice(lineStart, pos);
  const match = OPEN_GROUP.exec(lineBefore);
  if (!match) return null;
  const content = match[1];
  // `match[0]` includes the character before `[@` when there is one.
  const open = lineStart + match.index + (match[0].length - content.length - 2);
  const lastSeparator = content.lastIndexOf(";");
  if (lastSeparator < 0) {
    // `[@ bad]` is not a citation: a key cannot start with a space.
    if (/^\s/.test(content)) return null;
    return { start: open, end: pos, query: content, inGroup: false };
  }
  const tail = content.slice(lastSeparator + 1);
  const typed = tail.match(/^\s*@?(.*)$/)?.[1] ?? "";
  // Something other than a key was typed after the separator.
  if (/[^\w.\-]/.test(content.slice(0, lastSeparator))) return null;
  return { start: open, end: pos, query: typed, inGroup: true };
}

/**
 * The Markdown that inserts `key` in place of the active query. A group is
 * always left closed; a further key is added by typing `; @` before its `]`.
 */
export function applyCitationCompletion(
  value: string,
  active: ActiveCitationQuery,
  key: string,
): { from: number; to: number; insert: string } {
  const closed = value[active.end] === "]";
  if (active.inGroup) {
    // Consume the `@` the reader may have typed after the separator
    // (`[@a2020; @que`), so the completion does not double it.
    const at = active.end - active.query.length;
    const from = value[at - 1] === "@" ? at - 1 : at;
    return { from, to: active.end, insert: `@${key}${closed ? "" : "]"}` };
  }
  // A bracket is already there: fill it in instead of adding a second one.
  if (value[active.end] === "]") {
    return { from: active.end, to: active.end + 1, insert: `${key}]` };
  }
  return { from: active.start, to: active.end, insert: `[@${key}]` };
}
