import { getEntry, listEntries, searchEntries } from "./wiki-api";

export type WikiSuggestEntry = {
  id: string;
  title: string;
  alias: string[];
};

const entryCache = new Map<string, WikiSuggestEntry>();
let warmPromise: Promise<void> | null = null;

export function rememberWikiEntries(items: Array<{ id: string; title: string; alias?: string[] }>) {
  for (const item of items) {
    if (!item?.id || !item?.title) continue;
    entryCache.set(item.id, { id: item.id, title: item.title, alias: item.alias ?? [] });
  }
}

export function warmWikiEntryCache(): Promise<void> {
  if (!warmPromise) {
    warmPromise = listEntries({ limit: 50 })
      .then(entries => { rememberWikiEntries(entries); })
      .catch(() => {})
      .finally(() => { warmPromise = null; });
  }
  return warmPromise;
}

export function matchCachedWikiEntries(query: string, limit = 8): WikiSuggestEntry[] {
  const all = Array.from(entryCache.values());
  if (!query) return all.slice(0, limit);
  const needle = query.toLowerCase();
  const prefix: WikiSuggestEntry[] = [];
  const contains: WikiSuggestEntry[] = [];
  for (const item of all) {
    const titleLower = item.title.toLowerCase();
    const aliasLowers = item.alias.map(a => a.toLowerCase());
    if (titleLower.startsWith(needle) || aliasLowers.some(a => a.startsWith(needle))) {
      prefix.push(item);
    } else if (titleLower.includes(needle) || aliasLowers.some(a => a.includes(needle))) {
      contains.push(item);
    }
  }
  return [...prefix, ...contains].slice(0, limit);
}

function dedupeByTitle(items: WikiSuggestEntry[], limit: number): WikiSuggestEntry[] {
  const seen = new Set<string>();
  const out: WikiSuggestEntry[] = [];
  for (const item of items) {
    if (seen.has(item.title)) continue;
    seen.add(item.title);
    out.push(item);
    if (out.length >= limit) break;
  }
  return out;
}

/** Instant 0ms local cache match + streaming remote resolution for `[[` wikilinks. */
export function queryWikiSuggestions(
  rawQuery: string,
  onUpdate: (items: WikiSuggestEntry[], loading: boolean) => void,
  options: { limit?: number; debounceMs?: number } = {},
): () => void {
  const limit = options.limit ?? 8;
  const debounceMs = options.debounceMs ?? 50;
  let cancelled = false;
  let timer = 0;

  const query = rawQuery.trim();
  const local = dedupeByTitle(matchCachedWikiEntries(query, limit), limit);
  onUpdate(local, local.length === 0);

  if (!query) {
    void listEntries({ limit: 30 }).then(entries => {
      rememberWikiEntries(entries);
      if (cancelled) return;
      onUpdate(
        dedupeByTitle(
          entries.map(e => ({ id: e.id, title: e.title, alias: e.alias ?? [] })),
          limit,
        ),
        false,
      );
    }).catch(() => {
      if (!cancelled) onUpdate(local, false);
    });
    return () => { cancelled = true; };
  }

  timer = window.setTimeout(() => {
    void searchEntries(query, { limit }).then(hits => {
      if (cancelled) return;
      const slots: Array<WikiSuggestEntry | null> = hits.map(hit => entryCache.get(hit.entry_id) ?? null);
      const flush = (final: boolean) => {
        if (cancelled) return;
        const merged = dedupeByTitle(
          [
            ...slots.filter((item): item is WikiSuggestEntry => item !== null),
            ...local,
          ],
          limit,
        );
        onUpdate(merged, !final && merged.length === 0);
      };
      const missing = hits
        .map((hit, index) => ({ hit, index }))
        .filter(({ index }) => slots[index] === null);
      flush(missing.length === 0);
      if (missing.length === 0) return;
      let remaining = missing.length;
      for (const { hit, index } of missing) {
        void getEntry(hit.entry_id).then(entry => {
          rememberWikiEntries([entry]);
          slots[index] = { id: entry.id, title: entry.title, alias: entry.alias ?? [] };
        }).catch(() => {}).finally(() => {
          remaining--;
          flush(remaining === 0);
        });
      }
    }).catch(() => {
      if (!cancelled) onUpdate(local, false);
    });
  }, debounceMs);

  return () => {
    cancelled = true;
    window.clearTimeout(timer);
  };
}

export function hasOddBackticks(lineBefore: string): boolean {
  let count = 0;
  for (let i = 0; i < lineBefore.length; i++) {
    if (lineBefore[i] === "\\" && lineBefore[i + 1] === "`") { i++; continue; }
    if (lineBefore[i] === "`") count++;
  }
  return count % 2 === 1;
}

export function isInsideSourceCode(text: string, pos: number): boolean {
  const lines = text.slice(0, pos).split("\n");
  let fenceChar = "";
  let fenceLen = 0;
  for (let i = 0; i < lines.length - 1; i++) {
    const match = /^\s*(`{3,}|~{3,})/.exec(lines[i]);
    if (!match) continue;
    const marker = match[1];
    if (!fenceChar) {
      fenceChar = marker[0];
      fenceLen = marker.length;
    } else if (marker[0] === fenceChar && marker.length >= fenceLen && /^\s*$/.test(lines[i].slice(match[0].length))) {
      fenceChar = "";
      fenceLen = 0;
    }
  }
  if (fenceChar) return true;
  const currentLine = lines[lines.length - 1];
  if (/^\s*(`{3,}|~{3,})/.test(currentLine)) return true;
  return hasOddBackticks(currentLine);
}

export function hasUnclosedWikiLink(prefix: string): boolean {
  const lastOpen = prefix.lastIndexOf("[[");
  if (lastOpen < 0) return false;
  const lastClose = prefix.lastIndexOf("]]");
  if (lastClose > lastOpen) return false;
  return !prefix.slice(lastOpen + 2).includes("\n");
}

/** Convert `【【` → `[[` (and paired `】】` → `]]`) in plain text inputs. */
export function convertChineseBracketsInText(
  value: string,
  selectionStart: number,
  selectionEnd: number,
): { value: string; caret: number } | null {
  if (selectionStart !== selectionEnd) return null;
  const pos = selectionStart;
  if (isInsideSourceCode(value, pos)) return null;
  const before = value.slice(0, pos);
  const after = value.slice(pos);

  if (before.endsWith("【【")) {
    if (after.startsWith("】】")) {
      return {
        value: value.slice(0, pos - 2) + "[[]]" + value.slice(pos + 2),
        caret: pos,
      };
    }
    return {
      value: value.slice(0, pos - 2) + "[[" + after,
      caret: pos,
    };
  }

  if (before.endsWith("】】") && hasUnclosedWikiLink(before.slice(0, -2))) {
    return {
      value: value.slice(0, pos - 2) + "]]" + after,
      caret: pos,
    };
  }

  return null;
}

export type ActiveWikiLinkQuery = {
  start: number;
  end: number;
  query: string;
};

/** Detect an open `[[query` token immediately before the caret on the current line. */
export function findActiveWikiLinkQuery(
  value: string,
  selectionStart: number,
  selectionEnd: number,
): ActiveWikiLinkQuery | null {
  if (selectionStart !== selectionEnd) return null;
  const pos = selectionStart;
  if (isInsideSourceCode(value, pos)) return null;
  const lineStart = value.lastIndexOf("\n", pos - 1) + 1;
  const lineBefore = value.slice(lineStart, pos);
  const openInLine = lineBefore.lastIndexOf("[[");
  if (openInLine < 0) return null;
  const afterOpen = lineBefore.slice(openInLine + 2);
  if (afterOpen.includes("]]")) return null;
  return {
    start: lineStart + openInLine,
    end: pos,
    query: afterOpen,
  };
}

/** Replace an active `[[query` range with `[[title]]`, consuming any auto-paired `]]`. */
export function applyWikiLinkCompletion(
  value: string,
  range: { start: number; end: number },
  title: string,
): { value: string; caret: number } {
  const consumeEnd = value.slice(range.end, range.end + 2) === "]]" ? range.end + 2 : range.end;
  const inserted = `[[${title}]]`;
  return {
    value: value.slice(0, range.start) + inserted + value.slice(consumeEnd),
    caret: range.start + inserted.length,
  };
}
