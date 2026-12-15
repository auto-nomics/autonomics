import type { Text } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { redo as cmRedo, undo as cmUndo } from "@codemirror/commands";
import type { OutlineItem } from "./types";

/** Toggle inline wrapper (`**`, `*`, `~~`, `` ` ``) around selection or insert placeholder. */
export function toggleInlineWrap(view: EditorView, marker: string, placeholder = "文本"): boolean {
  const { from, to } = view.state.selection.main;
  const doc = view.state.doc;
  const selected = doc.sliceString(from, to);

  // If already wrapped immediately outside selection, unwrap.
  const before = from >= marker.length ? doc.sliceString(from - marker.length, from) : "";
  const after = to + marker.length <= doc.length ? doc.sliceString(to, to + marker.length) : "";
  if (before === marker && after === marker) {
    view.dispatch({
      changes: [
        { from: from - marker.length, to: from, insert: "" },
        { from: to, to: to + marker.length, insert: "" },
      ],
      selection: { anchor: from - marker.length, head: to - marker.length },
      scrollIntoView: true,
    });
    view.focus();
    return true;
  }

  // If selection itself starts & ends with marker, unwrap.
  if (selected.length >= marker.length * 2 && selected.startsWith(marker) && selected.endsWith(marker)) {
    const inner = selected.slice(marker.length, -marker.length);
    view.dispatch({
      changes: { from, to, insert: inner },
      selection: { anchor: from, head: from + inner.length },
      scrollIntoView: true,
    });
    view.focus();
    return true;
  }

  const content = selected || placeholder;
  const insert = `${marker}${content}${marker}`;
  view.dispatch({
    changes: { from, to, insert },
    selection: { anchor: from + marker.length, head: from + marker.length + content.length },
    scrollIntoView: true,
  });
  view.focus();
  return true;
}

/** Set or toggle ATX heading level (1–6) on the current line(s). */
export function setHeadingLevel(view: EditorView, level: number): boolean {
  const clamped = Math.max(1, Math.min(6, level));
  const targetPrefix = `${"#".repeat(clamped)} `;
  const { from, to } = view.state.selection.main;
  const startLine = view.state.doc.lineAt(from);
  const endLine = view.state.doc.lineAt(to);

  const changes: Array<{ from: number; to: number; insert: string }> = [];
  for (let lineNo = startLine.number; lineNo <= endLine.number; lineNo++) {
    const line = view.state.doc.line(lineNo);
    const match = /^ {0,3}(#{1,6})[ \t]+/.exec(line.text);
    if (match) {
      if (match[1].length === clamped) {
        changes.push({ from: line.from, to: line.from + match[0].length, insert: "" });
      } else {
        changes.push({ from: line.from, to: line.from + match[0].length, insert: targetPrefix });
      }
    } else {
      changes.push({ from: line.from, to: line.from, insert: targetPrefix });
    }
  }
  view.dispatch({ changes, scrollIntoView: true });
  view.focus();
  return true;
}

/** Toggle a block line prefix (`- `, `- [ ] `, `> `) on selected lines. */
export function toggleLinePrefix(view: EditorView, prefix: string): boolean {
  const { from, to } = view.state.selection.main;
  const startLine = view.state.doc.lineAt(from);
  const endLine = view.state.doc.lineAt(to);

  const lines = [];
  for (let n = startLine.number; n <= endLine.number; n++) {
    lines.push(view.state.doc.line(n));
  }
  const allHave = lines.every((line) => line.text.startsWith(prefix));
  const changes = lines.map((line) =>
    allHave
      ? { from: line.from, to: line.from + prefix.length, insert: "" }
      : { from: line.from, to: line.from, insert: prefix },
  );
  view.dispatch({ changes, scrollIntoView: true });
  view.focus();
  return true;
}

/** Toggle ordered list (`1. `, `2. `, ...) on selected lines. */
export function toggleOrderedList(view: EditorView): boolean {
  const { from, to } = view.state.selection.main;
  const startLine = view.state.doc.lineAt(from);
  const endLine = view.state.doc.lineAt(to);
  const lines = [];
  for (let n = startLine.number; n <= endLine.number; n++) {
    lines.push(view.state.doc.line(n));
  }
  const allOrdered = lines.every((line) => /^\d+\.\s+/.test(line.text));
  const changes = lines.map((line, index) => {
    if (allOrdered) {
      const m = /^\d+\.\s+/.exec(line.text)!;
      return { from: line.from, to: line.from + m[0].length, insert: "" };
    }
    return { from: line.from, to: line.from, insert: `${index + 1}. ` };
  });
  view.dispatch({ changes, scrollIntoView: true });
  view.focus();
  return true;
}

/** Insert a fenced code block at selection. */
export function insertCodeBlock(view: EditorView): boolean {
  const { from, to } = view.state.selection.main;
  const selected = view.state.doc.sliceString(from, to);
  const line = view.state.doc.lineAt(from);
  const needLeadingNewline = from > line.from ? "\n" : "";
  const body = selected || "";
  const insert = `${needLeadingNewline}\`\`\`\n${body}\n\`\`\`\n`;
  const langPos = from + needLeadingNewline.length + 3;
  view.dispatch({
    changes: { from, to, insert },
    selection: { anchor: langPos },
    scrollIntoView: true,
  });
  view.focus();
  return true;
}

/** Insert a Markdown link `[text](url)`. */
export function insertLink(view: EditorView): boolean {
  const { from, to } = view.state.selection.main;
  const selected = view.state.doc.sliceString(from, to);
  const label = selected || "链接文字";
  const url = "https://";
  const insert = `[${label}](${url})`;
  const urlStart = from + label.length + 3;
  view.dispatch({
    changes: { from, to, insert },
    selection: { anchor: urlStart, head: urlStart + url.length },
    scrollIntoView: true,
  });
  view.focus();
  return true;
}

/** Insert a GFM table template. */
export function insertTable(view: EditorView): boolean {
  const { from, to } = view.state.selection.main;
  const line = view.state.doc.lineAt(from);
  const prefix = from > line.from ? "\n\n" : "";
  const table = [
    "| 列 1 | 列 2 | 列 3 |",
    "| --- | --- | --- |",
    "| 内容 | 内容 | 内容 |",
    "",
  ].join("\n");
  const insert = `${prefix}${table}`;
  const cursor = from + prefix.length + 2;
  view.dispatch({
    changes: { from, to, insert },
    selection: { anchor: cursor, head: cursor + 3 },
    scrollIntoView: true,
  });
  view.focus();
  return true;
}

export function runUndo(view: EditorView): boolean {
  const result = cmUndo(view);
  view.focus();
  return result;
}

export function runRedo(view: EditorView): boolean {
  const result = cmRedo(view);
  view.focus();
  return result;
}

/** Extract ATX headings (skipping fenced code blocks) for the outline drawer. */
export function extractHeadings(doc: Text): OutlineItem[] {
  const items: OutlineItem[] = [];
  let fenceChar = "";
  let fenceLen = 0;

  for (let lineNo = 1; lineNo <= doc.lines; lineNo++) {
    const line = doc.line(lineNo);
    const text = line.text;
    const fenceMatch = /^ {0,3}(`{3,}|~{3,})/.exec(text);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      if (!fenceChar) {
        fenceChar = marker[0];
        fenceLen = marker.length;
      } else if (
        marker[0] === fenceChar &&
        marker.length >= fenceLen &&
        /^[ \t]*$/.test(text.slice(fenceMatch[0].length))
      ) {
        fenceChar = "";
        fenceLen = 0;
      }
      continue;
    }
    if (fenceChar) continue;

    const match = /^ {0,3}(#{1,6})[ \t]+(.+?)(?:[ \t]+#+[ \t]*)?$/.exec(text);
    if (match) {
      items.push({
        level: match[1].length,
        text: match[2].trim(),
        pos: line.from,
        line: lineNo,
      });
    }
  }
  return items;
}
