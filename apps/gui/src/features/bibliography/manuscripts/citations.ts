/**
 * Citation key helpers for the manuscript source editor. They mirror the
 * server-side scanner (`manuscript-core/src/citations.rs`) so that hover,
 * completion and the unresolved marker agree with what a compile resolves.
 */

/** One cited key and where it sits in the text. */
export type CitationKey = { key: string; offset: number; length: number };

// `\cite`, `\citep`, `\autocite`, `\nocite`, ... with optional `*` and `[...]` arguments.
const CITE_COMMAND =
  /\\[a-zA-Z]*cite[a-zA-Z]*\*?(?:\[[^\]]*\]){0,2}\{([^{}]*)\}/gi;
// The same command with the key list still being typed.
const OPEN_CITE_COMMAND =
  /\\[a-zA-Z]*cite[a-zA-Z]*\*?(?:\[[^\]]*\]){0,2}\{([^{}]*)$/i;

/** `true` when `offset` sits after an unescaped `%` on its line. */
function commentedOut(text: string, offset: number): boolean {
  for (let at = text.lastIndexOf("\n", offset - 1) + 1; at < offset; at += 1)
    if (text[at] === "%" && text[at - 1] !== "\\") return true;
  return false;
}

/** Every cited key in `text`, sorted by offset. `*` and blanks are skipped. */
export function citationKeys(text: string): CitationKey[] {
  const keys: CitationKey[] = [];
  for (const match of text.matchAll(CITE_COMMAND)) {
    const start = match.index!;
    if (commentedOut(text, start)) continue;
    // The group is the last brace pair of the match.
    const body = start + match[0].length - match[1].length - 1;
    for (const part of match[1].matchAll(/[^,]+/g)) {
      const key = part[0].trim();
      if (key && key !== "*") {
        const lead = part[0].length - part[0].trimStart().length;
        keys.push({ key, offset: body + part.index! + lead, length: key.length });
      }
    }
  }
  return keys;
}

/** The key under `offset`, or `null` when the cursor is not on one. */
export function keyAt(text: string, offset: number): CitationKey | null {
  return (
    citationKeys(text).find(
      ({ offset: start, length }) =>
        offset >= start && offset < start + length,
    ) ?? null
  );
}

/** The cite list being typed at `offset`: the text typed for the current key. */
export function citeContext(
  text: string,
  offset: number,
): { prefix: string } | null {
  const windowStart = Math.max(0, offset - 400);
  const match = OPEN_CITE_COMMAND.exec(text.slice(windowStart, offset));
  if (!match || commentedOut(text, offset)) return null;
  const typed = match[1];
  return { prefix: typed.slice(typed.lastIndexOf(",") + 1).trimStart() };
}

/** Keys defined by `@type{key, ...}` entries in a BibTeX file. */
export function bibEntryKeys(text: string): string[] {
  const keys: string[] = [];
  for (const match of text.matchAll(/^\s*@([a-zA-Z]+)\s*[{(]\s*([^,\s{}()]+)\s*[,)}]/gm)) {
    if (!["string", "comment", "preamble"].includes(match[1].toLowerCase()))
      keys.push(match[2]);
  }
  return keys;
}

/** Manuscripts written before library citekeys cite articles as `ref<sha256>`. */
export function isLegacyCitekey(key: string): boolean {
  return /^ref[0-9a-f]{64}$/.test(key);
}

/** The legacy keys of `articleIds`, as produced by the old reference sync. */
export async function legacyCitekeys(articleIds: string[]): Promise<Set<string>> {
  const keys = new Set<string>();
  for (const id of articleIds) {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(id));
    keys.add(
      "ref" + [...new Uint8Array(digest)].map(b => b.toString(16).padStart(2, "0")).join(""),
    );
  }
  return keys;
}

/** Escape text so that titles and names render literally in hover markdown. */
export function plainMarkdown(text: string): string {
  return text.replace(/[\\`*_{}[\]()#+\-.!|<>~]/g, match => `\\${match}`);
}
