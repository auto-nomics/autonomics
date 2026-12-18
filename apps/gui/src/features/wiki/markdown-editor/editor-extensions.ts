import { EditorState, Prec, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { convertChineseBracketsInText, isInsideSourceCode } from "../wikilink-suggest";
import { insertLink, toggleInlineWrap } from "./editor-commands";
import { computeListIndentTransaction } from "./list-indent";
import type { EditingMode } from "./types";

/**
 * Smart Markdown Enter handler:
 * - Continues bullet lists (`- `, `* `, `+ `), task lists (`- [ ] `),
 *   ordered lists (`1. ` -> `2. `), and blockquotes (`> `).
 * - Pressing Enter on an empty list/quote item cleanly exits the list/quote.
 */
function smartMarkdownEnter(view: EditorView): boolean {
  const { from, to } = view.state.selection.main;
  if (from !== to) return false;
  const doc = view.state.doc;
  const textUpToCursor = doc.sliceString(0, from);
  if (isInsideSourceCode(textUpToCursor, textUpToCursor.length)) return false;

  const line = doc.lineAt(from);
  const text = line.text;
  const cursorCol = from - line.from;
  const beforeCursor = text.slice(0, cursorCol);

  // Task list
  const taskMatch = /^(\s*[-*+]\s+)\[[ xX]\](\s+)(.*)$/.exec(text);
  if (taskMatch && cursorCol >= taskMatch[1].length + 3 + taskMatch[2].length) {
    if (!taskMatch[3].trim() && cursorCol === text.length) {
      view.dispatch({ changes: { from: line.from, to: line.to, insert: "" } });
      return true;
    }
    const insert = `\n${taskMatch[1]}[ ]${taskMatch[2]}`;
    view.dispatch({
      changes: { from, to, insert },
      selection: { anchor: from + insert.length },
      scrollIntoView: true,
    });
    return true;
  }

  // Unordered bullet list
  const bulletMatch = /^(\s*[-*+]\s+)(.*)$/.exec(text);
  if (bulletMatch && cursorCol >= bulletMatch[1].length) {
    if (!bulletMatch[2].trim() && cursorCol === text.length) {
      view.dispatch({ changes: { from: line.from, to: line.to, insert: "" } });
      return true;
    }
    const insert = `\n${bulletMatch[1]}`;
    view.dispatch({
      changes: { from, to, insert },
      selection: { anchor: from + insert.length },
      scrollIntoView: true,
    });
    return true;
  }

  // Ordered list
  const orderedMatch = /^(\s*)(\d+)([.)]\s+)(.*)$/.exec(text);
  if (orderedMatch && cursorCol >= orderedMatch[1].length + orderedMatch[2].length + orderedMatch[3].length) {
    if (!orderedMatch[4].trim() && cursorCol === text.length) {
      view.dispatch({ changes: { from: line.from, to: line.to, insert: "" } });
      return true;
    }
    const nextNum = Number(orderedMatch[2]) + 1;
    const insert = `\n${orderedMatch[1]}${nextNum}${orderedMatch[3]}`;
    view.dispatch({
      changes: { from, to, insert },
      selection: { anchor: from + insert.length },
      scrollIntoView: true,
    });
    return true;
  }

  // Blockquote
  const quoteMatch = /^(\s*>\s?)(.*)$/.exec(text);
  if (quoteMatch && cursorCol >= quoteMatch[1].length) {
    if (!quoteMatch[2].trim() && cursorCol === text.length && beforeCursor === text) {
      view.dispatch({ changes: { from: line.from, to: line.to, insert: "" } });
      return true;
    }
    const insert = `\n${quoteMatch[1]}`;
    view.dispatch({
      changes: { from, to, insert },
      selection: { anchor: from + insert.length },
      scrollIntoView: true,
    });
    return true;
  }

  return false;
}

/** Tab / Shift+Tab indents or outdents list items seamlessly. */
function smartIndentList(view: EditorView, outdent: boolean): boolean {
  const tr = computeListIndentTransaction(view.state, outdent);
  if (tr) view.dispatch(tr);
  return true;
}

/**
 * Automatically converts Chinese IME double brackets `【【` -> `[[` (and paired
 * `【【|】】` -> `[[|]]`), plus `】】` -> `]]` when closing an open `[[`.
 * Works identically in Live Render (`ir`) and Source (`sv`) modes, skipping
 * fenced code blocks and inline code.
 */
export function chineseBracketConversionExtension(): Extension {
  const tryConvert = (view: EditorView) => {
    if (view.composing) return;
    const sel = view.state.selection.main;
    if (!sel.empty) return;
    const value = view.state.doc.toString();
    const converted = convertChineseBracketsInText(value, sel.from, sel.to);
    if (!converted) return;

    // Minimal diff around the caret so undo history and scroll stay crisp.
    const pos = sel.from;
    const from = Math.max(0, pos - 2);
    const afterWasPaired =
      value.slice(pos - 2, pos) === "【【" && value.slice(pos, pos + 2) === "】】";
    const to = afterWasPaired ? pos + 2 : pos;
    const insert = afterWasPaired
      ? "[[]]"
      : value.slice(pos - 2, pos) === "【【"
        ? "[["
        : "]]";

    view.dispatch({
      changes: { from, to, insert },
      selection: { anchor: converted.caret },
    });
  };

  return [
    EditorState.transactionFilter.of((tr) => {
      if (!tr.docChanged) return tr;
      if (!tr.isUserEvent("input") || tr.isUserEvent("input.type.compose")) return tr;
      const sel = tr.newSelection.main;
      if (!sel.empty) return tr;
      const value = tr.newDoc.toString();
      const converted = convertChineseBracketsInText(value, sel.from, sel.to);
      if (!converted) return tr;
      const pos = sel.from;
      const from = Math.max(0, pos - 2);
      const afterWasPaired =
        value.slice(pos - 2, pos) === "【【" && value.slice(pos, pos + 2) === "】】";
      const to = afterWasPaired ? pos + 2 : pos;
      const insert = afterWasPaired
        ? "[[]]"
        : value.slice(pos - 2, pos) === "【【"
          ? "[["
          : "]]";
      return [
        tr,
        {
          changes: { from, to, insert },
          selection: { anchor: converted.caret },
          sequential: true,
        },
      ];
    }),
    EditorView.domEventHandlers({
      compositionend(_event, view) {
        queueMicrotask(() => tryConvert(view));
        return false;
      },
    }),
  ];
}

/**
 * Keyboard shortcuts matching Vditor / Obsidian / Notebook conventions:
 * - Shift+Enter -> save cell & move to next (unless IME composing)
 * - Alt+Ctrl+8 / Alt+Cmd+8 -> Live Render (`ir`)
 * - Alt+Ctrl+9 / Alt+Cmd+9 -> Source (`sv`)
 * - Ctrl/Cmd+B / I / Shift+X / E / K -> formatting
 * - Ctrl/Cmd+D on a maximized cell -> restore it (before CodeMirror's deleteCharForward)
 * - Smart Enter & Tab for lists/quotes
 */
export function wikiKeymapExtension(callbacks: {
  getOnSaveNext: () => (() => void) | undefined;
  getOnExitMaximize: () => (() => void) | undefined;
  switchMode: (mode: EditingMode) => void;
  isPopupOpen: () => boolean;
}): Extension {
  return [
    Prec.highest(
      EditorView.domEventHandlers({
        keydown(event) {
          if (event.isComposing || event.keyCode === 229) return false;
          // Ctrl/Cmd+D restores a maximized cell instead of letting CodeMirror
          // map it to deleteCharForward or the browser to bookmark the page.
          if (
            (event.ctrlKey || event.metaKey) &&
            !event.shiftKey &&
            !event.altKey &&
            (event.code === "KeyD" || event.key.toLowerCase() === "d")
          ) {
            const onExitMaximize = callbacks.getOnExitMaximize();
            if (onExitMaximize) {
              event.preventDefault();
              event.stopPropagation();
              onExitMaximize();
              return true;
            }
          }
          // Shift+Enter or Ctrl/Cmd+S: save cell
          if (
            (event.key === "Enter" &&
              event.shiftKey &&
              !event.ctrlKey &&
              !event.metaKey &&
              !event.altKey) ||
            ((event.ctrlKey || event.metaKey) &&
              !event.shiftKey &&
              !event.altKey &&
              event.key.toLowerCase() === "s")
          ) {
            event.preventDefault();
            event.stopPropagation();
            callbacks.getOnSaveNext()?.();
            return true;
          }
          // Alt+Ctrl+8 -> Live Render, Alt+Ctrl+9 -> Source
          if ((event.ctrlKey || event.metaKey) && event.altKey && !event.shiftKey) {
            if (event.code === "Digit8") {
              event.preventDefault();
              event.stopPropagation();
              callbacks.switchMode("ir");
              return true;
            }
            if (event.code === "Digit9") {
              event.preventDefault();
              event.stopPropagation();
              callbacks.switchMode("sv");
              return true;
            }
          }
          return false;
        },
      }),
    ),
    Prec.highest(
      keymap.of([
        {
          key: "Tab",
          preventDefault: true,
          run(view) {
            if (callbacks.isPopupOpen()) return false;
            return smartIndentList(view, false);
          },
          shift(view) {
            if (callbacks.isPopupOpen()) return false;
            return smartIndentList(view, true);
          },
        },
      ]),
    ),
    Prec.high(
      keymap.of([
        {
          key: "Enter",
          run(view) {
            if (callbacks.isPopupOpen()) return false;
            return smartMarkdownEnter(view);
          },
        },
        { key: "Mod-b", run: (view) => toggleInlineWrap(view, "**", "粗体") },
        { key: "Mod-i", run: (view) => toggleInlineWrap(view, "*", "斜体") },
        { key: "Mod-Shift-x", run: (view) => toggleInlineWrap(view, "~~", "删除线") },
        { key: "Mod-e", run: (view) => toggleInlineWrap(view, "`", "code") },
        { key: "Mod-k", run: (view) => insertLink(view) },
      ]),
    ),
  ];
}
