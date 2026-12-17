import type { ChangeSpec, EditorState, Text, TransactionSpec } from "@codemirror/state";

export interface ParsedListLine {
  indentRaw: string;
  indentCols: number;
  marker: string;
  afterMarker: string;
  content: string;
  isOrdered: boolean;
  orderNumber: number | null;
  orderDelim: "." | ")" | null;
  markerWidth: number;
  contentCol: number;
}

export interface ListStackEntry {
  indentCols: number;
  contentCol: number;
  isOrdered: boolean;
  orderNumber: number | null;
  orderDelim: "." | ")" | null;
}

const LIST_LINE_RE = /^([ \t]*)([-*+]|(\d+)([.)]))([ \t]+)(.*)$/;
const FENCE_OPEN_RE = /^ {0,3}(`{3,}|~{3,})/;

/** Measure leading whitespace width in CommonMark columns (tab stops of 4). */
export function measureIndentCols(ws: string): number {
  let cols = 0;
  for (let i = 0; i < ws.length; i++) {
    if (ws[i] === "\t") {
      cols += 4 - (cols % 4);
    } else {
      cols += 1;
    }
  }
  return cols;
}

/** Parse a Markdown list item line (`- `, `* `, `+ `, `- [ ] `, `1. `, `1) `). */
export function parseListLine(text: string): ParsedListLine | null {
  const match = LIST_LINE_RE.exec(text);
  if (!match) return null;
  const indentRaw = match[1];
  const marker = match[2];
  const numStr = match[3];
  const delim = match[4] as "." | ")" | undefined;
  const afterMarker = match[5];
  const content = match[6];
  const indentCols = measureIndentCols(indentRaw);
  const afterCols = Math.min(measureIndentCols(afterMarker), 4);
  const markerWidth = marker.length + Math.max(1, afterCols);
  return {
    indentRaw,
    indentCols,
    marker,
    afterMarker,
    content,
    isOrdered: numStr !== undefined,
    orderNumber: numStr !== undefined ? Number(numStr) : null,
    orderDelim: delim ?? null,
    markerWidth,
    contentCol: indentCols + markerWidth,
  };
}

/**
 * Determine whether `lineNumber` (1-based) falls inside (or on the delimiter of)
 * a fenced code block (``` or ~~~).
 */
export function isLineInFencedCode(doc: Text, lineNumber: number): boolean {
  let fenceChar = "";
  let fenceLen = 0;
  for (let n = 1; n <= lineNumber; n++) {
    const text = doc.line(n).text;
    const match = FENCE_OPEN_RE.exec(text);
    if (match) {
      const marker = match[1];
      if (!fenceChar) {
        fenceChar = marker[0];
        fenceLen = marker.length;
        if (n === lineNumber) return true;
        continue;
      }
      if (
        marker[0] === fenceChar &&
        marker.length >= fenceLen &&
        /^[ \t]*$/.test(text.slice(match[0].length))
      ) {
        if (n === lineNumber) return true;
        fenceChar = "";
        fenceLen = 0;
        continue;
      }
    }
    if (n === lineNumber) return Boolean(fenceChar);
  }
  return false;
}

/**
 * Push a list item onto the CommonMark ancestor stack, returning its 0-based
 * nesting depth (number of enclosing ancestor list items).
 */
export function pushListStack(stack: ListStackEntry[], parsed: ParsedListLine): number {
  while (stack.length > 0 && parsed.indentCols < stack[stack.length - 1].contentCol) {
    stack.pop();
  }
  const depth = stack.length;
  stack.push({
    indentCols: parsed.indentCols,
    contentCol: parsed.contentCol,
    isOrdered: parsed.isOrdered,
    orderNumber: parsed.orderNumber,
    orderDelim: parsed.orderDelim,
  });
  return depth;
}

/**
 * Build the active CommonMark list nesting stack immediately before `lineNumber`.
 * Each entry on the stack is the most recent list item at that nesting level.
 */
export function buildPrecedingListStack(doc: Text, lineNumber: number): ListStackEntry[] {
  const stack: ListStackEntry[] = [];
  let fenceChar = "";
  let fenceLen = 0;

  for (let n = 1; n < lineNumber; n++) {
    const text = doc.line(n).text;
    const fenceMatch = /^[ \t]*(`{3,}|~{3,})/.exec(text);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      const fenceIndent = measureIndentCols(text.slice(0, text.indexOf(marker)));
      if (!fenceChar) {
        fenceChar = marker[0];
        fenceLen = marker.length;
        if (fenceIndent === 0 || (stack.length > 0 && fenceIndent < stack[0].contentCol)) {
          stack.length = 0;
        }
        continue;
      }
      if (
        marker[0] === fenceChar &&
        marker.length >= fenceLen &&
        /^[ \t]*$/.test(text.slice(fenceMatch[0].length))
      ) {
        fenceChar = "";
        fenceLen = 0;
        continue;
      }
    }
    if (fenceChar) continue;

    if (text.trim().length === 0) continue;

    const parsed = parseListLine(text);
    if (parsed) {
      pushListStack(stack, parsed);
    } else {
      const leadingWs = /^[ \t]*/.exec(text)?.[0] ?? "";
      const cols = measureIndentCols(leadingWs);
      if (cols === 0 || (stack.length > 0 && cols < stack[0].contentCol)) {
        stack.length = 0;
      }
    }
  }
  return stack;
}

/** Remove up to `colsToRemove` visual columns of leading whitespace from `text`. */
function computeOutdentReplacement(text: string, colsToRemove: number): { toOffset: number; insert: string } | null {
  const leadingWs = /^[ \t]*/.exec(text)?.[0] ?? "";
  if (!leadingWs || colsToRemove <= 0) return null;
  const totalCols = measureIndentCols(leadingWs);
  const targetCols = Math.max(0, totalCols - colsToRemove);

  // Fast path: pure spaces.
  if (!leadingWs.includes("\t")) {
    return { toOffset: totalCols - targetCols, insert: "" };
  }

  // Tabs present: replace leading whitespace with exact target spaces.
  return { toOffset: leadingWs.length, insert: " ".repeat(targetCols) };
}

/**
 * Compute the CodeMirror transaction for Tab / Shift+Tab in the Wiki Markdown editor.
 * Returns `null` if no document change is needed (caller should still return `true`
 * to keep focus in the editor).
 */
export function computeListIndentTransaction(
  state: EditorState,
  outdent: boolean,
): TransactionSpec | null {
  const { from, to } = state.selection.main;
  const doc = state.doc;
  const startLine = doc.lineAt(from);
  const endLine = doc.lineAt(to);

  // Inside a fenced code block, treat Tab / Shift+Tab as plain 2-space code indentation.
  if (isLineInFencedCode(doc, startLine.number)) {
    return computePlainIndentTransaction(state, outdent);
  }

  const lines = [];
  for (let n = startLine.number; n <= endLine.number; n++) {
    lines.push(doc.line(n));
  }

  const parsedLines = lines.map((line) => parseListLine(line.text));
  const firstListIdx = parsedLines.findIndex((p) => p !== null);
  if (firstListIdx === -1) {
    return computePlainIndentTransaction(state, outdent);
  }

  const anchorLine = lines[firstListIdx];
  const anchor = parsedLines[firstListIdx]!;
  const stack = buildPrecedingListStack(doc, anchorLine.number);

  // Distinct sorted valid indent stops from the active ancestor chain plus
  // the deepest child position (`top.contentCol`).
  const stops: number[] = [];
  for (const entry of stack) {
    if (stops.length === 0 || stops[stops.length - 1] < entry.indentCols) {
      stops.push(entry.indentCols);
    }
  }
  if (stack.length > 0) {
    const childStop = stack[stack.length - 1].contentCol;
    if (stops[stops.length - 1] < childStop) {
      stops.push(childStop);
    }
  }

  const currentCols = anchor.indentCols;
  let targetCols: number;

  if (outdent) {
    if (currentCols === 0) return null;
    const prevStop = [...stops].reverse().find((s) => s < currentCols);
    if (prevStop !== undefined) {
      targetCols = prevStop;
    } else {
      targetCols = Math.max(0, currentCols - 2);
    }
  } else {
    const nextStop = stops.find((s) => s > currentCols);
    if (nextStop !== undefined) {
      targetCols = nextStop;
    } else if (stack.length === 0) {
      // First item of a list (no preceding parent): allow a single 2-space indent
      // without crossing the 4-space CommonMark indented-code-block threshold.
      if (currentCols >= 2) return null;
      targetCols = 2;
    } else {
      // Already at the deepest valid nesting level under the preceding list item.
      return null;
    }
  }

  const delta = targetCols - currentCols;
  if (delta === 0) return null;

  // Single-line ordered list: also keep item numbering aligned with its new level
  // so `1. a\n2. ` + Tab becomes `1. a\n   1. ` (not `<ol start="2">`), and
  // Shift+Tab back to level 0 becomes `2. `.
  const singleLine = lines.length === 1;
  if (singleLine && anchor.isOrdered && anchor.orderDelim && stack.length > 0) {
    const matchingSibling = stack.find((entry) => entry.indentCols === targetCols);
    const nextNum =
      matchingSibling && matchingSibling.isOrdered && matchingSibling.orderNumber !== null
        ? matchingSibling.orderNumber + 1
        : 1;
    const newIndent = " ".repeat(targetCols);
    const newMarker = `${nextNum}${anchor.orderDelim}`;
    const oldPrefixLen = anchor.indentRaw.length + anchor.marker.length;
    const newPrefix = `${newIndent}${newMarker}`;

    const change: ChangeSpec = {
      from: anchorLine.from,
      to: anchorLine.from + oldPrefixLen,
      insert: newPrefix,
    };

    const mapSelectionPos = (pos: number): number => {
      const rel = pos - anchorLine.from;
      if (rel <= anchor.indentRaw.length) {
        return anchorLine.from + newIndent.length;
      }
      if (rel <= oldPrefixLen) {
        return anchorLine.from + newPrefix.length;
      }
      return pos + (newPrefix.length - oldPrefixLen);
    };

    return {
      changes: change,
      selection: {
        anchor: mapSelectionPos(state.selection.main.anchor),
        head: mapSelectionPos(state.selection.main.head),
      },
      scrollIntoView: true,
    };
  }

  // General case: single or multi-line list indent / outdent preserving relative hierarchy.
  const changes: Array<{ from: number; to: number; insert: string }> = [];
  const lineDeltas = new Map<number, { oldIndentLen: number; newIndentLen: number }>();

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.text.length === 0 && lines.length > 1) continue;

    if (delta > 0) {
      const leadingWs = /^[ \t]*/.exec(line.text)?.[0] ?? "";
      const newCols = measureIndentCols(leadingWs) + delta;
      if (leadingWs.includes("\t")) {
        const insert = " ".repeat(newCols);
        changes.push({ from: line.from, to: line.from + leadingWs.length, insert });
        lineDeltas.set(line.number, { oldIndentLen: leadingWs.length, newIndentLen: insert.length });
      } else {
        const insert = " ".repeat(delta);
        changes.push({ from: line.from, to: line.from, insert });
        lineDeltas.set(line.number, {
          oldIndentLen: leadingWs.length,
          newIndentLen: leadingWs.length + insert.length,
        });
      }
    } else {
      const rep = computeOutdentReplacement(line.text, -delta);
      if (rep) {
        const leadingWs = /^[ \t]*/.exec(line.text)?.[0] ?? "";
        changes.push({ from: line.from, to: line.from + rep.toOffset, insert: rep.insert });
        lineDeltas.set(line.number, {
          oldIndentLen: leadingWs.length,
          newIndentLen: leadingWs.length - rep.toOffset + rep.insert.length,
        });
      }
    }
  }

  if (changes.length === 0) return null;

  // Map cursor / selection explicitly so a caret sitting at `line.from` moves WITH
  // the newly indented marker instead of getting stranded at column 0 before the spaces.
  if (singleLine && from === to) {
    const info = lineDeltas.get(anchorLine.number);
    if (info) {
      const rel = from - anchorLine.from;
      const lenDelta = info.newIndentLen - info.oldIndentLen;
      const nextPos =
        rel <= info.oldIndentLen
          ? anchorLine.from + Math.max(0, Math.min(info.newIndentLen, rel + lenDelta))
          : Math.max(anchorLine.from, from + lenDelta);
      return {
        changes,
        selection: { anchor: nextPos },
        scrollIntoView: true,
      };
    }
  }

  return { changes, scrollIntoView: true };
}

function computePlainIndentTransaction(
  state: EditorState,
  outdent: boolean,
): TransactionSpec | null {
  const { from, to } = state.selection.main;
  const startLine = state.doc.lineAt(from);
  const endLine = state.doc.lineAt(to);

  if (startLine.number === endLine.number && !outdent) {
    return {
      changes: { from, to, insert: "  " },
      selection: { anchor: from + 2 },
      scrollIntoView: true,
    };
  }

  const changes: Array<{ from: number; to: number; insert: string }> = [];
  for (let n = startLine.number; n <= endLine.number; n++) {
    const line = state.doc.line(n);
    if (outdent) {
      const rep = computeOutdentReplacement(line.text, 2);
      if (rep) changes.push({ from: line.from, to: line.from + rep.toOffset, insert: rep.insert });
    } else {
      changes.push({ from: line.from, to: line.from, insert: "  " });
    }
  }
  if (changes.length === 0) return null;
  return { changes, scrollIntoView: true };
}
