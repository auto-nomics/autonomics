import { searchLibraryForPalette } from "./bib-palette-search";

export type CitationSuggestion = {
  citekey: string;
  title: string;
  /** First authors, already formatted for a one-line row. */
  authors: string;
  year: number | null;
};

const CITE_SUGGEST_LIMIT = 8;

/** Same shape as the citation hover card: `Smith JQ`, `Zhang T, Lee A`, `Xu, et al.` */
function formatAuthors(authors: Array<{ name?: string | null; fore_name?: string | null; last_name?: string | null }>): string {
  const names = authors.map(({ name, fore_name, last_name }) => {
    if (name?.trim()) return name.trim();
    if (!last_name?.trim()) return fore_name?.trim() ?? "";
    const initials = (fore_name ?? "").trim().split(/\s+/).map(part => part[0]).join("");
    return [last_name.trim(), initials].filter(Boolean).join(" ");
  }).filter(Boolean);
  return `${names.slice(0, 3).join(", ")}${names.length > 3 ? ", et al." : ""}`;
}

/**
 * Library lookup for a `[@` citation being typed.
 *
 * Results are ordered by how a reader would identify a paper:
 *
 * 1. The typed text is a prefix of a citekey: those keys come first, whatever
 *    the metadata ranking says.
 * 2. Title words match from the start (`deep learn` finds "Deep learning …").
 * 3. Everything else the metadata search returns, in its own order.
 *
 * The local index matches whole tokens, so a word still being typed (`dee`)
 * finds nothing by itself. When the search comes back empty, the newest
 * records are fetched and filtered by the typed text over title, authors and
 * citekey. That fallback only sees the first page, as in the command palette.
 *
 * Records without a citekey are dropped: the editor inserts a key, and the
 * citation could not be resolved afterwards.
 */
export async function searchLibraryForCitation(
  query: string,
  signal: AbortSignal,
): Promise<CitationSuggestion[]> {
  const tokens = query.trim().split(/\s+/).filter(Boolean);
  let found = await searchLibraryForPalette(tokens, { fulltext: false }, signal);
  if (found.length === 0 && tokens.length > 0) {
    const needles = tokens.map((token) => token.toLowerCase());
    found = (await searchLibraryForPalette([], { fulltext: false }, signal)).filter((item) => {
      const haystack = [
        item.hit.title,
        item.article?.title ?? "",
        item.article?.citekey ?? "",
        ...(item.article?.authors ?? []).flatMap((author) => [author.name ?? "", author.last_name ?? ""]),
      ]
        .join(" ")
        .toLowerCase();
      return needles.every((needle) => haystack.includes(needle));
    });
  }

  const seen = new Set<string>();
  const suggestions: CitationSuggestion[] = [];
  for (const item of found) {
    const { citekey } = item.article ?? {};
    if (!citekey || seen.has(citekey)) continue;
    seen.add(citekey);
    suggestions.push({
      citekey,
      title: item.hit.title || item.article?.title || citekey,
      authors: formatAuthors(item.article?.authors ?? []),
      year: item.article?.year ?? null,
    });
  }

  const needle = query.trim().toLowerCase();
  if (!needle) return suggestions.slice(0, CITE_SUGGEST_LIMIT);
  const keyPrefix = (item: CitationSuggestion) => item.citekey.toLowerCase().startsWith(needle);
  const titlePrefix = (item: CitationSuggestion) => item.title.toLowerCase().startsWith(needle);
  const rank = (item: CitationSuggestion) => (keyPrefix(item) ? 0 : titlePrefix(item) ? 1 : 2);
  return suggestions
    .map((item, index) => ({ item, index, rank: rank(item) }))
    .sort((a, b) => a.rank - b.rank || a.index - b.index)
    .map((entry) => entry.item)
    .slice(0, CITE_SUGGEST_LIMIT);
}
