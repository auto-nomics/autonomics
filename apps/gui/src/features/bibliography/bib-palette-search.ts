import { gatewayRequest } from "@/gateway";
import type { BibArticle } from "@/types";
import {
  type HighlightRange,
  type SearchExpr,
  type SearchField,
  type SearchHit,
  type SearchPage,
  type SearchRequest,
} from "./bib-search-model";

/**
 * Type-ahead library search for the unified Ctrl+K palette.
 *
 * Tokens are turned into an explicit `expression` (AND of bare terms) rather
 * than the `query` string, so quotes, parentheses or `year:` typed into the
 * palette are searched literally instead of being parsed as query syntax.
 */

const PALETTE_PAGE_SIZE = 20;

/** Metadata only: attachment text and annotations are opt-in, since they make
 *  type-ahead results noisier and slower. (`quickFields.metadata` also lists
 *  `note`.) */
const PALETTE_METADATA_FIELDS: SearchField[] = [
  "title",
  "creator",
  "publication",
  "identifier",
  "keyword",
  "tag",
  "year",
  "abstract",
];

export type PaletteLiteratureResult = {
  hit: SearchHit;
  article: BibArticle | null;
  hasPdf: boolean;
};

function tokenExpression(tokens: string[]): SearchExpr | null {
  const clauses: SearchExpr[] = tokens.map((value) => ({ op: "term", value, field: null }));
  if (clauses.length === 0) return null;
  return clauses.length === 1 ? clauses[0] : { op: "and", clauses };
}

function authorText(article: BibArticle | null): string {
  return (article?.authors ?? [])
    .map((author) => author.last_name || author.name || author.fore_name || "")
    .filter(Boolean)
    .join(" ");
}

/**
 * The local index matches whole tokens only, so `gut microb` returns nothing
 * while the last word is still being typed. This tests the trailing token as a
 * substring over the metadata the fallback terms were drawn from.
 */
export function matchesTrailingToken(article: BibArticle | null, title: string, token: string): boolean {
  const needle = token.toLowerCase();
  if (!needle) return true;
  const haystack = [title, authorText(article), article?.journal ?? "", ...(article?.keywords ?? [])]
    .join(" ")
    .toLowerCase();
  return haystack.includes(needle);
}

/** Snippet highlight ranges from the server; dropped unless a token lands inside them. */
export function snippetRanges(hit: SearchHit, tokens: string[]): HighlightRange[] {
  const snippet = hit.snippet.toLowerCase();
  return (hit.highlight_ranges ?? []).filter((range) =>
    tokens.some((token) => snippet.slice(range.start, range.end).toLowerCase().includes(token)),
  );
}

async function requestPage(
  tokens: string[],
  options: { fulltext: boolean; sort: "relevance" | "newest"; pageSize: number },
  signal: AbortSignal,
): Promise<SearchPage> {
  const body: SearchRequest = {
    expression: tokenExpression(tokens),
    // Concrete fields only: the server rejects `any` here. An empty list means
    // every field, including attachment text and annotations.
    default_fields: options.fulltext ? [] : PALETTE_METADATA_FIELDS,
    sort: options.sort,
    page_size: options.pageSize,
    include_articles: true,
    include_facets: false,
    mode: "lexical",
  };
  return gatewayRequest("POST", "/bib/search/v2", body, { signal });
}

function toResults(
  page: SearchPage,
): PaletteLiteratureResult[] {
  const articles = new Map((page.articles ?? []).map((article) => [article.id, article]));
  return page.hits.map((hit) => ({
    hit,
    article: articles.get(hit.article_id) ?? null,
    hasPdf: Boolean(page.attachment_summaries?.[hit.article_id]?.pdf),
  }));
}

/**
 * Search the local library for the palette.
 *
 * - No tokens: newest publication year first.
 * - Tokens: relevance. When the whole-token AND query finds nothing and there
 *   are two or more tokens, the last one is treated as a word still being
 *   typed: the query reruns without it and the trailing token is applied as a
 *   substring filter. That fallback only sees the first page, so a record that
 *   ranks below it for the leading tokens is missed.
 *
 * Pass a signal: `gatewayRequest` then sends `x-search-request-id` and asks
 * the server to cancel on abort, so keystrokes do not queue on the library
 * storage actor.
 */
export async function searchLibraryForPalette(
  tokens: string[],
  options: { fulltext: boolean },
  signal: AbortSignal,
): Promise<PaletteLiteratureResult[]> {
  const sort = tokens.length > 0 ? "relevance" : "newest";
  const page = await requestPage(tokens, { ...options, sort, pageSize: PALETTE_PAGE_SIZE }, signal);
  if (page.hits.length > 0 || tokens.length < 2) return toResults(page);

  const trailing = tokens[tokens.length - 1];
  const fallback = await requestPage(
    tokens.slice(0, -1),
    { ...options, sort, pageSize: PALETTE_PAGE_SIZE },
    signal,
  );
  return toResults(fallback).filter((item) =>
    matchesTrailingToken(item.article, item.hit.title, trailing),
  );
}
