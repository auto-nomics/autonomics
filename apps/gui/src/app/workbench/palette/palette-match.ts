/**
 * Multi-token matcher and query parser for the unified Ctrl+K palette.
 * Produces merged MatchRange[] spans for Orca-style inline match highlighting
 * and extracts inline `tag:xxx` filters so wiki tag filtering works right from
 * the query input as well as from the Filter popover.
 */

export type MatchRange = { start: number; end: number };

export type ParsedPaletteQuery = {
  /** Query text with inline `tag:...` tokens stripped out. */
  text: string;
  /** Whitespace-split lowercase search tokens. */
  tokens: string[];
  /** Inline `tag:value` values extracted from the query. */
  inlineTags: string[];
};

const TAG_TOKEN_RE = /(?:^|\s)tag:([^\s,]+)/gi;

export function parsePaletteQuery(raw: string): ParsedPaletteQuery {
  const inlineTags: string[] = [];
  const seen = new Set<string>();
  const stripped = raw.replace(TAG_TOKEN_RE, (_full, value: string) => {
    const clean = value.trim();
    if (clean && !seen.has(clean.toLowerCase())) {
      seen.add(clean.toLowerCase());
      inlineTags.push(clean);
    }
    return " ";
  });
  const text = stripped.replace(/\s+/g, " ").trim();
  const tokens = text ? text.toLowerCase().split(" ").filter(Boolean) : [];
  return { text, tokens, inlineTags };
}

function mergeRanges(ranges: MatchRange[]): MatchRange[] {
  if (ranges.length <= 1) return ranges;
  const sorted = [...ranges].sort((a, b) => a.start - b.start || a.end - b.end);
  const merged: MatchRange[] = [sorted[0]];
  for (let i = 1; i < sorted.length; i += 1) {
    const prev = merged[merged.length - 1];
    const curr = sorted[i];
    if (curr.start <= prev.end) {
      prev.end = Math.max(prev.end, curr.end);
    } else {
      merged.push({ ...curr });
    }
  }
  return merged;
}

/** Find a single token inside `haystack` (substring preferred, else subsequence). */
function matchTokenInText(
  haystack: string,
  token: string,
): { score: number; ranges: MatchRange[] } | null {
  if (!haystack || !token) return null;
  const lower = haystack.toLowerCase();
  const idx = lower.indexOf(token);
  if (idx !== -1) {
    let score = 60;
    if (idx === 0) score = 100;
    else if (/[\s/_.:-]/.test(lower[idx - 1])) score = 85;
    if (token.length === lower.length) score += 25;
    return { score, ranges: [{ start: idx, end: idx + token.length }] };
  }

  // Ordered character subsequence match (only for tokens >= 2 chars).
  if (token.length < 2) return null;
  const ranges: MatchRange[] = [];
  let cursor = 0;
  let contiguous = 0;
  for (let i = 0; i < token.length; i += 1) {
    const pos = lower.indexOf(token[i], cursor);
    if (pos === -1) return null;
    if (pos === cursor) contiguous += 1;
    ranges.push({ start: pos, end: pos + 1 });
    cursor = pos + 1;
  }
  const merged = mergeRanges(ranges);
  const score = Math.max(10, 35 + contiguous * 4 - merged.length * 3);
  return { score, ranges: merged };
}

export type FieldMatchResult = {
  score: number;
  titleRanges: MatchRange[];
  secondaryRanges: MatchRange[];
};

/**
 * Scores an item against all query tokens. Every token must match at least one
 * of `title`, `secondary`, or `keywords`. Title matches outrank secondary and
 * keyword matches so exact/prefix titles always float to the top.
 */
export function matchPaletteItem(
  tokens: readonly string[],
  fields: { title: string; secondary?: string; keywords?: string },
): FieldMatchResult | null {
  if (tokens.length === 0) {
    return { score: 0, titleRanges: [], secondaryRanges: [] };
  }
  let totalScore = 0;
  const titleRanges: MatchRange[] = [];
  const secondaryRanges: MatchRange[] = [];

  for (const token of tokens) {
    const titleHit = matchTokenInText(fields.title, token);
    const secondaryHit = fields.secondary ? matchTokenInText(fields.secondary, token) : null;
    const keywordHit = fields.keywords ? matchTokenInText(fields.keywords, token) : null;

    if (!titleHit && !secondaryHit && !keywordHit) return null;

    if (titleHit) {
      totalScore += titleHit.score * 2;
      titleRanges.push(...titleHit.ranges);
    } else if (secondaryHit) {
      totalScore += Math.round(secondaryHit.score * 1.1);
      secondaryRanges.push(...secondaryHit.ranges);
    } else if (keywordHit) {
      totalScore += Math.round(keywordHit.score * 0.7);
    }
  }

  return {
    score: totalScore,
    titleRanges: mergeRanges(titleRanges),
    secondaryRanges: mergeRanges(secondaryRanges),
  };
}

/** Find highlight ranges for `tokens` inside a single string (used for server-returned BM25 titles). */
export function findHighlightRanges(text: string, tokens: readonly string[]): MatchRange[] {
  if (!text || tokens.length === 0) return [];
  const ranges: MatchRange[] = [];
  for (const token of tokens) {
    const hit = matchTokenInText(text, token);
    if (hit) ranges.push(...hit.ranges);
  }
  return mergeRanges(ranges);
}
