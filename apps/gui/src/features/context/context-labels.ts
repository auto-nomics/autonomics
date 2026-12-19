import i18n from "@/i18n";
import type { BibArticle } from "@/types";

import type { ContextResource } from "./context-model";

// Translated lazily via getters so language switches apply at render time,
// while the record's bracket-access shape stays stable for consumers.
export const contextKindLabel: Record<ContextResource["kind"], string> = {
  get article() { return i18n.t("context:kind.article"); },
  get evidence() { return i18n.t("context:kind.evidence"); },
  get knowledge() { return i18n.t("context:kind.knowledge"); },
  get editor() { return i18n.t("context:kind.editor"); },
  get image() { return i18n.t("context:kind.image"); },
  get file() { return i18n.t("context:kind.file"); },
  get manuscript() { return i18n.t("context:kind.manuscript"); },
};

export function articleContext(article: BibArticle): ContextResource {
  return {
    kind: "article", id: article.id, title: article.title,
    scope: i18n.t("context:article.scope"), source: `bib:${article.id}`,
    location: { uri: `bib:${article.id}`, articleId: article.id, identifiers: article.identifiers },
    content: JSON.stringify(article, null, 2),
  };
}

