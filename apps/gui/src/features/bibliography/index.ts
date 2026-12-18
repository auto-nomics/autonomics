// Bibliography domain. Also the shared search substrate: discovery reuses
// the query model, dialog, builder and list renderer exported here.
export { BibliographyView } from "./bibliography";
export type { BibliographyWorkspace } from "./bibliography";
export { AdvancedSearchBuilder } from "./advanced-search-builder";
export { SearchDialog } from "./search-dialog";
export { VirtualArticleList } from "./virtual-article-list";
export * from "./bib-search-model";
export { searchLibraryForPalette, snippetRanges, type PaletteLiteratureResult } from "./bib-palette-search";

/** `[@` citation completion for Markdown editors. */
export { searchLibraryForCitation, type CitationSuggestion } from "./citation-suggest-search";

export { PdfPreview } from "./manuscripts/pdf-preview";
