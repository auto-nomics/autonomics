/**
 * Click routing for links rendered inside wiki content (reading view and
 * the native Markdown editor). Registered in the capture phase on the content root.
 *
 *  - `bib://ARTICLE_ID` / `wiki://ENTRY_ID` resource links open the
 *    matching record or entry inside the app (a bare `bib://` link opens
 *    the bibliography record; `?page=` / `?query=` / `?attachment=` open
 *    the reader), never the browser.
 *  - External http(s) links open in a new tab instead of navigating the
 *    SPA away (the GUI is a single window; same-tab navigation would drop
 *    every open workbench tab).
 *
 * Wikilinks (`a[data-wikilink]`) and citations keep their own routing.
 */
import { openResourceLink } from "@/features/agent/resource-links";

const RESOURCE_LINK = /^(?:wiki|bib):\/\//i;

/** The href if `text` is an internal resource link, else null. */
export function resourceLinkHref(text: string): string | null {
  return RESOURCE_LINK.test(text) ? text : null;
}

export function openContentLink(event: Event): void {
  if (!(event.target instanceof Element)) return;
  const anchor = event.target.closest<HTMLAnchorElement>("a[href]");
  if (!anchor || anchor.hasAttribute("data-wikilink") || anchor.closest(".md-citation")) return;
  const href = anchor.getAttribute("href") ?? "";
  const resource = resourceLinkHref(href) !== null;
  // Modifier/middle clicks already mean "new tab" natively for web links;
  // only a plain click is retargeted. Resource links have no tab to open,
  // so they are always handled here.
  const mouse = event instanceof MouseEvent;
  if (!resource && mouse && (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey)) return;
  if (resource) {
    event.preventDefault();
    event.stopPropagation();
    openResourceLink(href, anchor.textContent?.trim() ?? "");
    return;
  }
  if (mouse && event.button !== 0) return;
  let url: URL;
  try {
    url = new URL(anchor.href, window.location.href);
  } catch {
    return;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return;
  event.preventDefault();
  event.stopPropagation();
  window.open(url.href, "_blank", "noopener,noreferrer");
}
