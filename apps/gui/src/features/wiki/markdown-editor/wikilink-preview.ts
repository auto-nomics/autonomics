import {
  Facet,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Range,
} from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";
import { WikiLinkWidget } from "./wikilink-widget";

export type WikiLinkPreviewConfig = {
  /** `"inside"` keeps `[[...]]` rendered when a collapsed caret sits at the
   *  outer boundary (`from` or `to`), so autocomplete insertion or typing `]]`
   *  renders immediately while clicking or moving inside expands the source. */
  revealBoundary?: "touch" | "inside";
  initialFocused?: boolean;
};

const wikiLinkPreviewConfigFacet = Facet.define<WikiLinkPreviewConfig, WikiLinkPreviewConfig>({
  combine(values) {
    return values[values.length - 1] ?? { revealBoundary: "inside", initialFocused: false };
  },
});

const setFocusedEffect = StateEffect.define<boolean>();
export const refreshWikiLinksEffect = StateEffect.define<number>();

const focusedField = StateField.define<boolean>({
  create(state) {
    return Boolean(state.facet(wikiLinkPreviewConfigFacet).initialFocused);
  },
  update(value, tr) {
    for (const effect of tr.effects) {
      if (effect.is(setFocusedEffect)) return effect.value;
    }
    return value;
  },
});

const revisionField = StateField.define<number>({
  create() {
    return 0;
  },
  update(value, tr) {
    for (const effect of tr.effects) {
      if (effect.is(refreshWikiLinksEffect)) return effect.value;
    }
    return value;
  },
});

const focusTracker = EditorView.domEventHandlers({
  focus(_event, view) {
    if (!view.state.field(focusedField, false)) {
      view.dispatch({ effects: setFocusedEffect.of(true) });
    }
    return false;
  },
  blur(_event, view) {
    if (view.state.field(focusedField, false)) {
      view.dispatch({ effects: setFocusedEffect.of(false) });
    }
    return false;
  },
});

const FENCE_OPEN_RE = /^ {0,3}(`{3,}|~{3,})(.*)$/;
const INLINE_WIKILINK_RE = /\[\[([^\[\]\n]+)\]\]/g;

function findInlineCodeSpans(lineText: string, lineFrom: number): Array<{ from: number; to: number }> {
  const spans: Array<{ from: number; to: number }> = [];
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
      spans.push({ from: lineFrom + i, to: lineFrom + foundClose + tickLen });
      i = foundClose + tickLen;
    } else {
      i += tickLen;
    }
  }
  return spans;
}

function shouldRevealSource(
  state: EditorState,
  from: number,
  to: number,
  boundary: "touch" | "inside",
): boolean {
  if (!state.field(focusedField, false)) return false;
  for (const range of state.selection.ranges) {
    if (boundary === "inside") {
      if (range.empty) {
        if (range.from > from && range.from < to) return true;
      } else if (range.from < to && range.to > from) {
        return true;
      }
    } else if (range.from <= to && range.to >= from) {
      return true;
    }
  }
  return false;
}

function buildWikiLinkDecorations(state: EditorState): DecorationSet {
  const { revealBoundary = "inside" } = state.facet(wikiLinkPreviewConfigFacet);
  const revision = state.field(revisionField, false) ?? 0;
  const doc = state.doc;
  const decos: Range<Decoration>[] = [];
  let fenceChar = "";
  let fenceLen = 0;

  for (let lineNo = 1; lineNo <= doc.lines; lineNo++) {
    const line = doc.line(lineNo);
    const text = line.text;

    if (fenceChar) {
      const closeMatch = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(text);
      if (closeMatch && closeMatch[1][0] === fenceChar && closeMatch[1].length >= fenceLen) {
        fenceChar = "";
        fenceLen = 0;
      }
      continue;
    }

    const fenceOpen = FENCE_OPEN_RE.exec(text);
    if (fenceOpen) {
      fenceChar = fenceOpen[1][0];
      fenceLen = fenceOpen[1].length;
      continue;
    }

    if (!text.includes("[[")) continue;

    const lineFrom = line.from;
    const codeSpans = findInlineCodeSpans(text, lineFrom);
    const inInlineCode = (from: number, to: number) =>
      codeSpans.some((span) => span.from < to && from < span.to);

    for (const match of text.matchAll(INLINE_WIKILINK_RE)) {
      const from = lineFrom + match.index;
      const to = from + match[0].length;
      if (inInlineCode(from, to)) continue;
      const pipe = match[1].indexOf("|");
      const target = (pipe === -1 ? match[1] : match[1].slice(0, pipe)).trim();
      const display = (pipe === -1 ? match[1] : match[1].slice(pipe + 1)).trim() || target;
      if (!target) continue;

      if (!shouldRevealSource(state, from, to, revealBoundary)) {
        decos.push(
          Decoration.replace({
            widget: new WikiLinkWidget(match[0], target, display, from, to, revision),
          }).range(from, to),
        );
      } else {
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
  }

  return Decoration.set(decos, true);
}

const wikiLinkPreviewField = StateField.define<DecorationSet>({
  create(state) {
    return buildWikiLinkDecorations(state);
  },
  update(value, tr) {
    if (
      tr.docChanged ||
      tr.selection ||
      tr.reconfigured ||
      tr.effects.some((effect) => effect.is(setFocusedEffect) || effect.is(refreshWikiLinksEffect))
    ) {
      return buildWikiLinkDecorations(tr.state);
    }
    return value;
  },
  provide: (field) => EditorView.decorations.from(field),
});

/**
 * Lightweight CodeMirror 6 extension that live-renders `[[target]]` and
 * `[[target|display]]` wikilinks as interactive `.md-wikilink` chips while
 * skipping inline code and fenced code blocks.
 */
export function wikiLinkPreviewExtension(config: WikiLinkPreviewConfig = {}): Extension {
  return [
    wikiLinkPreviewConfigFacet.of(config),
    focusedField,
    revisionField,
    focusTracker,
    wikiLinkPreviewField,
  ];
}
