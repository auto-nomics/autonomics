import {
  Facet,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Range,
} from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";
import { CITATION_GROUP, createCitationNumbering } from "../citations";
import {
  measureIndentCols,
  parseListLine,
  pushListStack,
  type ListStackEntry,
} from "./list-indent";
import {
  BulletWidget,
  CheckboxWidget,
  CitationWidget,
  HrWidget,
  ImageWidget,
  LinkWidget,
  MathWidget,
  MermaidWidget,
  TableWidget,
  UploadPlaceholderWidget,
  WikiDemoWidget,
  WikiLinkWidget,
  buildCitationMarkup,
} from "./live-preview-widgets";

export type LivePreviewConfig = {
  entryId: string;
  dark: boolean;
  initialFocused?: boolean;
};

export const livePreviewConfigFacet = Facet.define<LivePreviewConfig, LivePreviewConfig>({
  combine(values) {
    return values[values.length - 1] ?? { entryId: "", dark: false, initialFocused: false };
  },
});

const setEditorFocused = StateEffect.define<boolean>();

const editorFocusedField = StateField.define<boolean>({
  create(state) {
    return Boolean(state.facet(livePreviewConfigFacet).initialFocused);
  },
  update(value, tr) {
    for (const effect of tr.effects) {
      if (effect.is(setEditorFocused)) return effect.value;
    }
    return value;
  },
});

const editorFocusTracker = EditorView.domEventHandlers({
  focus(_event, view) {
    if (!view.state.field(editorFocusedField, false)) {
      view.dispatch({ effects: setEditorFocused.of(true) });
    }
    return false;
  },
  blur(_event, view) {
    if (view.state.field(editorFocusedField, false)) {
      view.dispatch({ effects: setEditorFocused.of(false) });
    }
    return false;
  },
});

type Span = { from: number; to: number };

function selectionTouches(state: EditorState, from: number, to: number): boolean {
  if (!state.field(editorFocusedField, false)) return false;
  for (const range of state.selection.ranges) {
    if (range.from <= to && range.to >= from) return true;
  }
  return false;
}

class RangeTracker {
  private readonly ranges: Span[] = [];

  overlaps(from: number, to: number): boolean {
    for (const span of this.ranges) {
      if (span.from < to && from < span.to) return true;
    }
    return false;
  }

  add(from: number, to: number): boolean {
    if (from >= to || this.overlaps(from, to)) return false;
    this.ranges.push({ from, to });
    return true;
  }
}

const FENCE_OPEN_RE = /^ {0,3}(`{3,}|~{3,})(.*)$/;
const TABLE_DELIMITER_RE = /^ {0,3}\|?(?:\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/;
const TABLE_ROW_RE = /\|/;
const ATX_HEADING_RE = /^( {0,3})(#{1,6})([ \t]+)(.*)$/;
const SETEXT_UNDERLINE_RE = /^ {0,3}(=+|-+)[ \t]*$/;
const HR_RE = /^ {0,3}(?:(\*[ \t]*){3,}|(-[ \t]*){3,}|(_[ \t]*){3,})$/;
const BLOCKQUOTE_RE = /^( {0,3}> ?)/;
const TASK_LIST_RE = /^([ \t]*)([-*+])([ \t]+)(\[([ xX])\])([ \t]+)/;
const BULLET_LIST_RE = /^([ \t]*)([-*+])([ \t]+)/;
const ORDERED_LIST_RE = /^([ \t]*)(\d+[.)])([ \t]+)/;
const UPLOAD_MARKER_RE = /^<!--wiki-image-upload:([0-9a-f-]{36})-->[ \t]*$/i;

const SINGLE_LINE_DISPLAY_DOLLAR_RE = /^ {0,3}\$\$(.+?)\$\$[ \t]*$/;
const SINGLE_LINE_DISPLAY_BRACKET_RE = /^ {0,3}\\\[(.+?)\\\][ \t]*$/;

const INLINE_IMAGE_RE = /!\[([^\]\n]*)\]\(([^)\s]+)(?:\s+"([^"\n]*)")?\)/g;
const INLINE_WIKILINK_RE = /\[\[([^\[\]\n]+)\]\]/g;
const INLINE_CITATION_RE = new RegExp(CITATION_GROUP, "g");
const INLINE_LINK_RE = /(?<!!)\[([^\]\n]+)\]\(([^)\s]+)(?:\s+"[^"\n]*")?\)/g;
const INLINE_MATH_DOLLAR_RE = /(?<!\\)\$([^\s$](?:[^$\n]*?[^\s$])?)\$(?!\$)/g;
const INLINE_MATH_PAREN_RE = /\\\(([^)\n]+?)\\\)/g;
const INLINE_BOLD_STAR_RE = /(\*\*)(?=\S)([^*\n]*?\S)(\*\*)/g;
const INLINE_BOLD_UNDER_RE = /(?<![A-Za-z0-9_])(__)(?=\S)([^_\n]*?\S)(__)(?![A-Za-z0-9_])/g;
const INLINE_STRIKE_RE = /(~~)(?=\S)([^~\n]*?\S)(~~)/g;
const INLINE_ITALIC_STAR_RE = /(?<!\*)(\*)(?!\*|\s)([^*\n]*?\S)(\*)(?!\*)/g;

function extractDemoTitle(codeBody: string): string {
  for (const line of codeBody.split("\n")) {
    const match = /^\s*title\s+(.+)$/i.exec(line);
    if (match) return match[1].trim();
  }
  return "";
}

function findInlineCodeSpans(lineText: string, lineFrom: number): Array<{ from: number; to: number; tickLen: number }> {
  const spans: Array<{ from: number; to: number; tickLen: number }> = [];
  let i = 0;
  while (i < lineText.length) {
    if (lineText[i] === "\\" && lineText[i + 1] === "`") {
      i += 2;
      continue;
    }
    if (lineText[i] !== "`") {
      i++;
      continue;
    }
    let tickLen = 0;
    while (i + tickLen < lineText.length && lineText[i + tickLen] === "`") tickLen++;
    const contentStart = i + tickLen;
    let j = contentStart;
    let foundClose = -1;
    while (j < lineText.length) {
      if (lineText[j] === "`") {
        let closeLen = 0;
        while (j + closeLen < lineText.length && lineText[j + closeLen] === "`") closeLen++;
        if (closeLen === tickLen) {
          foundClose = j;
          break;
        }
        j += closeLen;
      } else {
        j++;
      }
    }
    if (foundClose !== -1 && foundClose > contentStart) {
      spans.push({
        from: lineFrom + i,
        to: lineFrom + foundClose + tickLen,
        tickLen,
      });
      i = foundClose + tickLen;
    } else {
      i += tickLen;
    }
  }
  return spans;
}

function buildLivePreviewDecorations(state: EditorState): DecorationSet {
  const { entryId, dark } = state.facet(livePreviewConfigFacet);
  const doc = state.doc;
  const decos: Range<Decoration>[] = [];
  const replaced = new RangeTracker();
  const numberOf = createCitationNumbering();

  // Track lines handled as multi-line blocks (fenced code, display math, tables, setext)
  const skipLine = new Set<number>();

  // ── Pass 1: Block-level structures ──────────────────────────────────
  for (let lineNo = 1; lineNo <= doc.lines; lineNo++) {
    if (skipLine.has(lineNo)) continue;
    const line = doc.line(lineNo);
    const text = line.text;

    // 1. Fenced code block (``` or ~~~)
    const fenceMatch = FENCE_OPEN_RE.exec(text);
    if (fenceMatch) {
      const fenceChar = fenceMatch[1][0];
      const fenceLen = fenceMatch[1].length;
      const info = fenceMatch[2].trim();
      const lang = info.split(/\s+/)[0]?.toLowerCase() ?? "";

      let endLineNo = lineNo;
      let closed = false;
      for (let scan = lineNo + 1; scan <= doc.lines; scan++) {
        const candidate = doc.line(scan).text;
        const closeMatch = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(candidate);
        if (closeMatch && closeMatch[1][0] === fenceChar && closeMatch[1].length >= fenceLen) {
          endLineNo = scan;
          closed = true;
          break;
        }
      }
      if (!closed) endLineNo = doc.lines;

      const blockFrom = line.from;
      const blockTo = doc.line(endLineNo).to;
      for (let l = lineNo; l <= endLineNo; l++) skipLine.add(l);

      const bodyLines: string[] = [];
      const bodyEnd = closed ? endLineNo - 1 : endLineNo;
      for (let l = lineNo + 1; l <= bodyEnd; l++) bodyLines.push(doc.line(l).text);
      const codeBody = bodyLines.join("\n");

      const touched = selectionTouches(state, blockFrom, blockTo);

      if (closed && lang === "mermaid" && codeBody.trim() && !touched) {
        if (replaced.add(blockFrom, blockTo)) {
          decos.push(
            Decoration.replace({
              widget: new MermaidWidget(codeBody, dark, blockFrom),
              block: true,
            }).range(blockFrom, blockTo),
          );
        }
      } else if (closed && lang === "wiki-demo" && codeBody.trim() && !touched) {
        const raw = doc.sliceString(blockFrom, blockTo);
        if (replaced.add(blockFrom, blockTo)) {
          decos.push(
            Decoration.replace({
              widget: new WikiDemoWidget(raw, extractDemoTitle(codeBody), blockFrom),
              block: true,
            }).range(blockFrom, blockTo),
          );
        }
      } else {
        for (let l = lineNo; l <= endLineNo; l++) {
          const cur = doc.line(l);
          const classes = ["cm-md-code-line"];
          if (l === lineNo) classes.push("cm-md-code-first");
          if (l === endLineNo) classes.push("cm-md-code-last");
          if (!touched && (l === lineNo || (closed && l === endLineNo))) {
            classes.push("cm-md-code-fence-dim");
          }
          decos.push(Decoration.line({ class: classes.join(" ") }).range(cur.from));
        }
      }
      continue;
    }

    // 2. Display math: single-line $$...$$ or \[...\]
    const singleDollar = SINGLE_LINE_DISPLAY_DOLLAR_RE.exec(text);
    const singleBracket = !singleDollar ? SINGLE_LINE_DISPLAY_BRACKET_RE.exec(text) : null;
    if (singleDollar || singleBracket) {
      const tex = (singleDollar ? singleDollar[1] : singleBracket![1]).trim();
      if (tex) {
        skipLine.add(lineNo);
        if (!selectionTouches(state, line.from, line.to)) {
          if (replaced.add(line.from, line.to)) {
            decos.push(
              Decoration.replace({
                widget: new MathWidget(tex, true, line.from, line.to),
                block: true,
              }).range(line.from, line.to),
            );
          }
        } else {
          decos.push(Decoration.line({ class: "cm-md-math-source-line" }).range(line.from));
        }
        continue;
      }
    }

    // 3. Display math: multi-line $$ ... $$ or \[ ... \]
    const openDisplayDollar = /^ {0,3}\$\$[ \t]*$/.test(text);
    const openDisplayBracket = !openDisplayDollar && /^ {0,3}\\\[[ \t]*$/.test(text);
    if (openDisplayDollar || openDisplayBracket) {
      const closeRe = openDisplayDollar ? /^ {0,3}\$\$[ \t]*$/ : /^ {0,3}\\\][ \t]*$/;
      let endLineNo = -1;
      for (let scan = lineNo + 1; scan <= doc.lines; scan++) {
        if (closeRe.test(doc.line(scan).text)) {
          endLineNo = scan;
          break;
        }
      }
      if (endLineNo > lineNo) {
        const blockFrom = line.from;
        const blockTo = doc.line(endLineNo).to;
        const bodyLines: string[] = [];
        for (let l = lineNo + 1; l < endLineNo; l++) bodyLines.push(doc.line(l).text);
        const tex = bodyLines.join("\n").trim();
        for (let l = lineNo; l <= endLineNo; l++) skipLine.add(l);

        if (tex && !selectionTouches(state, blockFrom, blockTo)) {
          if (replaced.add(blockFrom, blockTo)) {
            decos.push(
              Decoration.replace({
                widget: new MathWidget(tex, true, blockFrom, blockTo),
                block: true,
              }).range(blockFrom, blockTo),
            );
          }
        } else {
          for (let l = lineNo; l <= endLineNo; l++) {
            decos.push(Decoration.line({ class: "cm-md-math-source-line" }).range(doc.line(l).from));
          }
        }
        continue;
      }
    }

    // 4. GFM Table
    if (
      lineNo < doc.lines &&
      TABLE_ROW_RE.test(text) &&
      TABLE_DELIMITER_RE.test(doc.line(lineNo + 1).text)
    ) {
      let endLineNo = lineNo + 1;
      while (endLineNo < doc.lines) {
        const nextText = doc.line(endLineNo + 1).text;
        if (!nextText.trim() || !TABLE_ROW_RE.test(nextText)) break;
        endLineNo++;
      }
      const tableFrom = line.from;
      const tableTo = doc.line(endLineNo).to;
      const lineOffsets: number[] = [];
      for (let l = lineNo; l <= endLineNo; l++) {
        skipLine.add(l);
        lineOffsets.push(doc.line(l).from);
      }

      if (!selectionTouches(state, tableFrom, tableTo)) {
        const raw = doc.sliceString(tableFrom, tableTo);
        if (replaced.add(tableFrom, tableTo)) {
          decos.push(
            Decoration.replace({
              widget: new TableWidget(raw, lineOffsets),
              block: true,
            }).range(tableFrom, tableTo),
          );
        }
      } else {
        for (let l = lineNo; l <= endLineNo; l++) {
          decos.push(Decoration.line({ class: "cm-md-table-source-line" }).range(doc.line(l).from));
        }
      }
      continue;
    }

    // 5. Image upload placeholder comment
    const uploadMatch = UPLOAD_MARKER_RE.exec(text);
    if (uploadMatch) {
      skipLine.add(lineNo);
      if (!selectionTouches(state, line.from, line.to)) {
        if (replaced.add(line.from, line.to)) {
          decos.push(
            Decoration.replace({
              widget: new UploadPlaceholderWidget(uploadMatch[1]),
            }).range(line.from, line.to),
          );
        }
      }
      continue;
    }

    // 6. Setext heading (non-empty text line followed by === or ---)
    if (
      lineNo < doc.lines &&
      text.trim().length > 0 &&
      !ATX_HEADING_RE.test(text) &&
      !BLOCKQUOTE_RE.test(text) &&
      !BULLET_LIST_RE.test(text) &&
      !ORDERED_LIST_RE.test(text) &&
      !HR_RE.test(text)
    ) {
      const nextLine = doc.line(lineNo + 1);
      const setextMatch = SETEXT_UNDERLINE_RE.exec(nextLine.text);
      if (setextMatch) {
        const level = setextMatch[1][0] === "=" ? 1 : 2;
        skipLine.add(lineNo + 1);
        decos.push(
          Decoration.line({
            class: `cm-md-heading cm-md-h${level}`,
            attributes: { "data-heading-level": String(level) },
          }).range(line.from),
        );
        if (!selectionTouches(state, line.from, nextLine.to)) {
          decos.push(Decoration.line({ class: "cm-md-setext-underline-hidden" }).range(nextLine.from));
        } else {
          decos.push(Decoration.mark({ class: "cm-md-marker" }).range(nextLine.from, nextLine.to));
        }
      }
    }
  }

  // ── Pass 2: Line-level & inline syntax ──────────────────────────────
  const listStack: ListStackEntry[] = [];
  for (let lineNo = 1; lineNo <= doc.lines; lineNo++) {
    if (skipLine.has(lineNo)) {
      const skippedText = doc.line(lineNo).text;
      const skippedIndent = measureIndentCols(/^[ \t]*/.exec(skippedText)?.[0] ?? "");
      if (skippedIndent === 0 || (listStack.length > 0 && skippedIndent < listStack[0].contentCol)) {
        listStack.length = 0;
      }
      continue;
    }
    const line = doc.line(lineNo);
    const text = line.text;
    const lineFrom = line.from;
    const lineTo = line.to;

    // Horizontal rule
    if (HR_RE.test(text)) {
      listStack.length = 0;
      if (!selectionTouches(state, lineFrom, lineTo)) {
        if (replaced.add(lineFrom, lineTo)) {
          decos.push(Decoration.replace({ widget: new HrWidget(lineFrom) }).range(lineFrom, lineTo));
        }
      } else {
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(lineFrom, lineTo));
      }
      continue;
    }

    const applyListLine = (lineClass: string): { depth: number; indentLen: number } => {
      const parsed = parseListLine(text);
      if (!parsed) {
        decos.push(Decoration.line({ class: lineClass }).range(lineFrom));
        return { depth: 0, indentLen: 0 };
      }
      const hadPrior = listStack.length > 0;
      const structuralDepth = pushListStack(listStack, parsed);
      const depth =
        structuralDepth > 0
          ? structuralDepth
          : parsed.indentCols > 0 && !hadPrior
            ? Math.max(1, Math.floor(parsed.indentCols / 2))
            : 0;
      decos.push(
        Decoration.line({
          class: lineClass,
          attributes:
            depth > 0
              ? { "data-list-depth": String(depth), style: `--cm-list-depth: ${depth}` }
              : undefined,
        }).range(lineFrom),
      );
      const indentLen = parsed.indentRaw.length;
      if (depth > 0 && indentLen > 0 && replaced.add(lineFrom, lineFrom + indentLen)) {
        decos.push(Decoration.replace({}).range(lineFrom, lineFrom + indentLen));
      }
      return { depth, indentLen };
    };

    // ATX Heading (# .. ######)
    const headingMatch = ATX_HEADING_RE.exec(text);
    if (headingMatch) {
      listStack.length = 0;
      const level = headingMatch[2].length;
      const markerFrom = lineFrom + headingMatch[1].length;
      const markerTo = markerFrom + headingMatch[2].length + headingMatch[3].length;
      decos.push(
        Decoration.line({
          class: `cm-md-heading cm-md-h${level}`,
          attributes: { "data-heading-level": String(level) },
        }).range(lineFrom),
      );
      if (!selectionTouches(state, lineFrom, lineTo)) {
        if (replaced.add(markerFrom, markerTo)) {
          decos.push(Decoration.replace({}).range(markerFrom, markerTo));
        }
      } else {
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(markerFrom, markerTo));
      }
    } else if (BLOCKQUOTE_RE.test(text)) {
      listStack.length = 0;
      const qMatch = BLOCKQUOTE_RE.exec(text)!;
      const markerTo = lineFrom + qMatch[1].length;
      decos.push(Decoration.line({ class: "cm-md-blockquote" }).range(lineFrom));
      if (!selectionTouches(state, lineFrom, markerTo)) {
        if (replaced.add(lineFrom, markerTo)) {
          decos.push(Decoration.replace({}).range(lineFrom, markerTo));
        }
      } else {
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(lineFrom, markerTo));
      }
    } else if (TASK_LIST_RE.test(text)) {
      const tMatch = TASK_LIST_RE.exec(text)!;
      const checked = tMatch[5].toLowerCase() === "x";
      const { indentLen } = applyListLine(
        checked ? "cm-md-list-line cm-md-task-done" : "cm-md-list-line",
      );
      const markerFrom = lineFrom + indentLen;
      const bracketFrom = markerFrom + tMatch[2].length + tMatch[3].length;
      const bracketTo = bracketFrom + tMatch[4].length;
      if (!selectionTouches(state, markerFrom, bracketTo)) {
        if (replaced.add(markerFrom, bracketTo)) {
          decos.push(
            Decoration.replace({
              widget: new CheckboxWidget(checked, bracketFrom, bracketTo),
            }).range(markerFrom, bracketTo),
          );
        }
      } else {
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(markerFrom, bracketTo));
      }
    } else if (BULLET_LIST_RE.test(text)) {
      const bMatch = BULLET_LIST_RE.exec(text)!;
      const { depth, indentLen } = applyListLine("cm-md-list-line");
      const bulletFrom = lineFrom + indentLen;
      const bulletTo = bulletFrom + bMatch[2].length;
      if (!selectionTouches(state, bulletFrom, bulletTo + bMatch[3].length)) {
        if (replaced.add(bulletFrom, bulletTo)) {
          decos.push(Decoration.replace({ widget: new BulletWidget(depth) }).range(bulletFrom, bulletTo));
        }
      } else {
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(bulletFrom, bulletTo));
      }
    } else if (ORDERED_LIST_RE.test(text)) {
      const oMatch = ORDERED_LIST_RE.exec(text)!;
      const { indentLen } = applyListLine("cm-md-list-line");
      const numFrom = lineFrom + indentLen;
      const numTo = numFrom + oMatch[2].length;
      decos.push(Decoration.mark({ class: "cm-md-list-marker" }).range(numFrom, numTo));
    } else if (text.trim().length > 0) {
      const leadingCols = measureIndentCols(/^[ \t]*/.exec(text)?.[0] ?? "");
      if (leadingCols === 0 || (listStack.length > 0 && leadingCols < listStack[0].contentCol)) {
        listStack.length = 0;
      }
    }

    // Inline code spans (protect contents from all other inline rules)
    const codeSpans = findInlineCodeSpans(text, lineFrom);
    const inInlineCode = (from: number, to: number) =>
      codeSpans.some((span) => span.from < to && from < span.to);

    for (const span of codeSpans) {
      const innerFrom = span.from + span.tickLen;
      const innerTo = span.to - span.tickLen;
      if (innerFrom < innerTo) {
        decos.push(
          Decoration.mark({ tagName: "code", class: "cm-md-inline-code" }).range(innerFrom, innerTo),
        );
      }
      if (!selectionTouches(state, span.from, span.to)) {
        if (replaced.add(span.from, innerFrom)) {
          decos.push(Decoration.replace({}).range(span.from, innerFrom));
        }
        if (replaced.add(innerTo, span.to)) {
          decos.push(Decoration.replace({}).range(innerTo, span.to));
        }
      } else {
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(span.from, innerFrom));
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(innerTo, span.to));
      }
    }

    // Inline Images: ![alt](src "title")
    for (const match of text.matchAll(INLINE_IMAGE_RE)) {
      const from = lineFrom + match.index;
      const to = from + match[0].length;
      if (inInlineCode(from, to)) continue;
      if (!selectionTouches(state, from, to) && replaced.add(from, to)) {
        decos.push(
          Decoration.replace({
            widget: new ImageWidget(match[1], match[2], match[3] ?? "", entryId, from, to),
          }).range(from, to),
        );
      }
    }

    // Citations: [@key] / [@k1; @k2] — always advance numbering in document order
    for (const match of text.matchAll(INLINE_CITATION_RE)) {
      const from = lineFrom + match.index;
      const to = from + match[0].length;
      if (inInlineCode(from, to)) continue;
      const markup = buildCitationMarkup(match[1], numberOf);
      if (!selectionTouches(state, from, to) && replaced.add(from, to)) {
        decos.push(
          Decoration.replace({
            widget: new CitationWidget(match[0], markup, from, to),
          }).range(from, to),
        );
      }
    }

    // Wikilinks: [[target]] / [[target|display]]
    for (const match of text.matchAll(INLINE_WIKILINK_RE)) {
      const from = lineFrom + match.index;
      const to = from + match[0].length;
      if (inInlineCode(from, to)) continue;
      const pipe = match[1].indexOf("|");
      const target = (pipe === -1 ? match[1] : match[1].slice(0, pipe)).trim();
      const display = (pipe === -1 ? match[1] : match[1].slice(pipe + 1)).trim() || target;
      if (!target) continue;
      if (!selectionTouches(state, from, to)) {
        if (replaced.add(from, to)) {
          decos.push(
            Decoration.replace({
              widget: new WikiLinkWidget(match[0], target, display, from, to),
            }).range(from, to),
          );
        }
      } else {
        // Keep wikilink visual identity while revealing muted `[[` `|` `]]` markers for editing.
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(from, from + 2));
        decos.push(Decoration.mark({ class: "cm-md-marker" }).range(to - 2, to));
        const innerFrom = from + 2;
        const innerTo = to - 2;
        if (pipe !== -1) {
          const pipePos = innerFrom + pipe;
          if (innerFrom < pipePos) {
            decos.push(Decoration.mark({ class: "cm-md-wikilink-source" }).range(innerFrom, pipePos));
          }
          decos.push(Decoration.mark({ class: "cm-md-marker" }).range(pipePos, pipePos + 1));
          if (pipePos + 1 < innerTo) {
            decos.push(Decoration.mark({ class: "cm-md-wikilink-source" }).range(pipePos + 1, innerTo));
          }
        } else if (innerFrom < innerTo) {
          decos.push(Decoration.mark({ class: "cm-md-wikilink-source" }).range(innerFrom, innerTo));
        }
      }
    }

    // Inline Math: $...$ and \(...\)
    for (const pattern of [INLINE_MATH_DOLLAR_RE, INLINE_MATH_PAREN_RE]) {
      for (const match of text.matchAll(pattern)) {
        const from = lineFrom + match.index;
        const to = from + match[0].length;
        const tex = match[1].trim();
        if (!tex || inInlineCode(from, to)) continue;
        if (!selectionTouches(state, from, to) && replaced.add(from, to)) {
          decos.push(
            Decoration.replace({
              widget: new MathWidget(tex, false, from, to),
            }).range(from, to),
          );
        }
      }
    }

    // Markdown links: [label](url)
    for (const match of text.matchAll(INLINE_LINK_RE)) {
      const from = lineFrom + match.index;
      const to = from + match[0].length;
      if (inInlineCode(from, to)) continue;
      if (!selectionTouches(state, from, to) && replaced.add(from, to)) {
        decos.push(
          Decoration.replace({
            widget: new LinkWidget(match[1], match[2], from, to),
          }).range(from, to),
        );
      }
    }

    // Inline formatting: bold, strikethrough, italic
    const applyDelimited = (
      pattern: RegExp,
      tagName: "strong" | "em" | "del",
      cls: string,
    ) => {
      for (const match of text.matchAll(pattern)) {
        const from = lineFrom + match.index;
        const openLen = match[1].length;
        const closeLen = match[3].length;
        const to = from + match[0].length;
        const innerFrom = from + openLen;
        const innerTo = to - closeLen;
        if (
          innerFrom >= innerTo ||
          inInlineCode(from, to) ||
          replaced.overlaps(from, innerFrom) ||
          replaced.overlaps(innerTo, to)
        ) continue;
        decos.push(Decoration.mark({ tagName, class: cls }).range(innerFrom, innerTo));
        if (!selectionTouches(state, from, to)) {
          if (replaced.add(from, innerFrom)) {
            decos.push(Decoration.replace({}).range(from, innerFrom));
          }
          if (replaced.add(innerTo, to)) {
            decos.push(Decoration.replace({}).range(innerTo, to));
          }
        } else {
          decos.push(Decoration.mark({ class: "cm-md-marker" }).range(from, innerFrom));
          decos.push(Decoration.mark({ class: "cm-md-marker" }).range(innerTo, to));
        }
      }
    };

    applyDelimited(INLINE_BOLD_STAR_RE, "strong", "cm-md-strong");
    applyDelimited(INLINE_BOLD_UNDER_RE, "strong", "cm-md-strong");
    applyDelimited(INLINE_STRIKE_RE, "del", "cm-md-strike");
    applyDelimited(INLINE_ITALIC_STAR_RE, "em", "cm-md-em");
  }

  return Decoration.set(decos, true);
}

const livePreviewField = StateField.define<DecorationSet>({
  create(state) {
    return buildLivePreviewDecorations(state);
  },
  update(value, tr) {
    if (
      tr.docChanged ||
      tr.selection ||
      tr.reconfigured ||
      tr.effects.some((effect) => effect.is(setEditorFocused))
    ) {
      return buildLivePreviewDecorations(tr.state);
    }
    return value;
  },
  provide: (field) => EditorView.decorations.from(field),
});

export function livePreviewExtension(config: LivePreviewConfig): Extension {
  return [livePreviewConfigFacet.of(config), editorFocusedField, editorFocusTracker, livePreviewField];
}
