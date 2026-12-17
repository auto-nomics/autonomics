// Port of Orca's native-chat-rail-filter.ts: filter the list over each prompt's first
// 200 characters, mapping matches back to original text offsets.
import { RAIL_SEARCH_MAX_CHARS, type RailItem } from "./rail-items";

export type RailMatch = { start: number; end: number };
export type RailResult = { item: RailItem; match: RailMatch | null };

// Items keep identity across stream frames, so each prompt is folded once.
const searchIndexes = new WeakMap<RailItem, { text: string; originalStart: number[]; originalEnd: number[] }>();

/** Case-fold for search. Length-preserving, so match offsets address the original text. */
function fold(text: string) {
  return { text: text.toLowerCase(), originalStart: [] as number[], originalEnd: [] as number[] };
}

function searchIndexOf(item: RailItem) {
  let index = searchIndexes.get(item);
  if (!index) {
    // Fallback labels describe the row, not its words, so they are not searchable.
    index = fold(item.text.slice(0, RAIL_SEARCH_MAX_CHARS));
    searchIndexes.set(item, index);
  }
  return index;
}

export function filterRailItems(items: readonly RailItem[], query: string): readonly RailResult[] {
  const needle = fold(query.trim()).text;
  if (needle.length === 0) return items.map((item) => ({ item, match: null }));
  const results: RailResult[] = [];
  for (const item of items) {
    const index = searchIndexOf(item);
    const at = index.text.indexOf(needle);
    if (at === -1) continue;
    const last = at + needle.length - 1;
    results.push({
      item,
      match: {
        start: index.originalStart[at] ?? at,
        end: index.originalEnd[last] ?? last + 1,
      },
    });
  }
  return results;
}

export type RailRowDisplay = { text: string; mark: RailMatch | null };

const LEADING_ELLIPSIS = "…";

let graphemes: Intl.Segmenter | null | undefined;

/** Widen a range to whole graphemes, so neither the cut nor the mark splits a cluster. */
function graphemeRange(text: string, { start, end }: RailMatch): RailMatch {
  if (graphemes === undefined) {
    graphemes = typeof Intl.Segmenter === "function" ? new Intl.Segmenter(undefined, { granularity: "grapheme" }) : null;
  }
  if (!graphemes || end <= start) return { start, end };
  const segments = graphemes.segment(text);
  const first = segments.containing(start);
  const last = segments.containing(end - 1);
  return { start: first?.index ?? start, end: last ? last.index + last.segment.length : end };
}

/** Start a matched row at its match, so the mark is not lost past the cell's trailing ellipsis. */
export function railRowDisplay(label: string, match: RailMatch | null): RailRowDisplay {
  if (match === null) return { text: label, mark: null };
  const widened = graphemeRange(label, match);
  if (widened.start === 0) return { text: label, mark: widened };
  const shift = LEADING_ELLIPSIS.length - widened.start;
  return {
    text: LEADING_ELLIPSIS + label.slice(widened.start),
    mark: { start: LEADING_ELLIPSIS.length, end: widened.end + shift },
  };
}
