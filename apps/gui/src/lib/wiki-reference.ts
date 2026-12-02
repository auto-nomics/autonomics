/** Encode the entire title as one Markdown-safe URI component. */
export function wikiTitleHref(title: string): string {
  return `wiki://${encodeURIComponent(title).replace(/[!'()*]/g, (char) =>
    `%${char.charCodeAt(0).toString(16).toUpperCase()}`,
  )}`;
}
