import type Vditor from "vditor";
import { toast } from "sonner";
import i18n from "@/i18n";
import { findEntryByReference } from "./wiki-api";
import { openWikiEntry } from "./wiki-state";
import { attachCitationHoverCards } from "./citation-hover-card";
import { CITATION_AT_START, CITATION_GROUP, citationParts, createCitationNumbering } from "./citations";
import { openResourceLink } from "@/features/agent/resource-links";
import { resourceLinkHref } from "./external-links";

const excluded = 'a, code, kbd, script, style, textarea, [data-type="code-block"], [data-type="math-block"], [data-type="inline-math"], [data-type="a"], .vditor-ir__marker, .vditor-ir__preview, .katex, [data-wiki-link-source]';

const inlineToken = new RegExp(String.raw`\[\[([^\[\]\n]+)\]\]|${CITATION_GROUP}`, "g");

function citationMarkup(group: string, numberOf: ReturnType<typeof createCitationNumbering>): string {
  return citationParts(group, numberOf).map(part => part.content).join("");
}

/** Display wikilinks and citations as atomic chips; Lute always receives
 *  their original syntax. */
export function observeWikiEditorLinks(editor: Vditor) {
  const { element: root, lute } = editor.vditor;
  const entries = new Map<string, ReturnType<typeof findEntryByReference>>();
  let disposed = false;
  let queued = false;
  const sourceHTML = (html: string) => {
    if (!html.includes("data-wiki-link-source")) return html;
    const template = document.createElement("template");
    template.innerHTML = html;
    template.content.querySelectorAll<HTMLElement>("[data-wiki-link-source]").forEach(link => {
      link.replaceWith(document.createTextNode(link.dataset.wikiLinkSource!));
    });
    return template.innerHTML;
  };
  // Input normalization, mode changes, clipboard and save use the same adapter.
  const irMarkdown = lute.VditorIRDOM2Md.bind(lute);
  const wysiwygMarkdown = lute.VditorDOM2Md.bind(lute);
  const irDOM = lute.SpinVditorIRDOM.bind(lute);
  const wysiwygDOM = lute.SpinVditorDOM.bind(lute);
  lute.VditorIRDOM2Md = html => irMarkdown(sourceHTML(html));
  lute.VditorDOM2Md = html => wysiwygMarkdown(sourceHTML(html));
  lute.SpinVditorIRDOM = html => irDOM(sourceHTML(html));
  lute.SpinVditorDOM = html => wysiwygDOM(sourceHTML(html));

  const resolve = (target: string) => {
    let entry = entries.get(target);
    if (!entry) {
      entry = findEntryByReference(target).catch(() => null);
      entries.set(target, entry);
    }
    return entry;
  };
  const scan = () => {
    queued = false;
    if (disposed) return;
    const selection = root.contains(document.activeElement) ? window.getSelection() : null;
    for (const body of root.querySelectorAll<HTMLElement>('[contenteditable="true"], .vditor-preview .vditor-reset')) {
      const numberOf = createCitationNumbering();
      const walker = document.createTreeWalker(body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
        acceptNode(node) {
          if (node instanceof HTMLElement && node.matches("sup.md-citation-group[data-wiki-link-source]")) {
            return NodeFilter.FILTER_ACCEPT;
          }
          if (node instanceof Element && node.matches(excluded)) return NodeFilter.FILTER_REJECT;
          return node instanceof Text ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        },
      });
      // Resource links (`[title](bib://ID)`) stay Vditor's own link nodes;
      // only hint that they open in-app. Lute never receives this markup.
      for (const link of body.querySelectorAll<HTMLElement>('[data-type="a"]')) {
        const href = resourceLinkHref(link.querySelector(".vditor-ir__marker--link")?.textContent ?? "");
        link.classList.toggle("md-resourcelink-source", href !== null);
        if (href !== null) link.title = `${/^bib:/i.test(href) ? "打开文献" : "打开词条"} · Ctrl/Cmd+点击打开`;
        else link.removeAttribute("title");
      }
      // Snapshot before editing the tree so newly created marks are never
      // taken for source. A group always contributes all its original keys.
      const nodes: (HTMLElement | Text)[] = [];
      while (walker.nextNode()) nodes.push(walker.currentNode as HTMLElement | Text);
      for (const node of nodes) {
        if (node instanceof HTMLElement) {
          const match = CITATION_AT_START.exec(node.dataset.wikiLinkSource ?? "");
          if (match) {
            const markup = citationMarkup(match[1], numberOf);
            if (node.innerHTML !== markup) node.innerHTML = markup;
          }
          continue;
        }
        if (!node.data.includes("[[") && !node.data.includes("[@")) continue;
        const underCaret = selection?.anchorNode === node || selection?.focusNode === node;
        const fragment = document.createDocumentFragment();
        let offset = 0;
        for (const match of node.data.matchAll(inlineToken)) {
          const [source, wikiLink, citation] = match;
          const markup = citation ? citationMarkup(citation, numberOf) : null;
          if (underCaret) continue;
          fragment.append(node.data.slice(offset, match.index));
          offset = match.index + source.length;
          if (markup !== null) {
            const group = document.createElement("sup");
            group.className = "md-citation-group";
            group.contentEditable = "false";
            group.dataset.wikiLinkSource = source;
            group.innerHTML = markup;
            fragment.append(group);
            continue;
          }
          const [targetPart, ...displayParts] = wikiLink.split("|");
          const target = targetPart.trim();
          if (!target) {
            fragment.append(source);
            continue;
          }
          const link = document.createElement("span");
          link.className = "md-wikilink";
          link.contentEditable = "false";
          link.dataset.wikilink = target;
          link.dataset.wikiLinkSource = source;
          link.textContent = displayParts.join("|").trim() || target;
          link.title = i18n.t("wiki:vditor.wikilinkHint", { target });
          fragment.append(link);
          void resolve(target).then(entry => {
            if (disposed || !link.isConnected) return;
            link.classList.toggle("md-wikilink--missing", !entry);
            link.classList.toggle("md-wikilink--resolved", !!entry);
            link.title = entry ? i18n.t("wiki:vditor.wikilinkPreview", { title: entry.title, excerpt: entry.content.slice(0, 200) }) : i18n.t("wiki:vditor.wikilinkMissing", { target });
          });
        }
        if (offset) {
          fragment.append(node.data.slice(offset));
          node.replaceWith(fragment);
        }
      }
    }
  };
  const schedule = () => {
    if (disposed || queued) return;
    queued = true;
    queueMicrotask(scan);
  };
  const activate = (event: MouseEvent) => {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    if (event.target.closest(".md-citation")) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    // A resource link in the instant-render editor is a source node, not
    // an anchor: Ctrl/Cmd+click opens it, a plain click keeps editing it.
    const sourceLink = event.target.closest<HTMLElement>('[data-type="a"]');
    if (sourceLink) {
      if (!event.ctrlKey && !event.metaKey) return;
      const href = resourceLinkHref(sourceLink.querySelector(".vditor-ir__marker--link")?.textContent ?? "");
      if (href === null) return;
      event.preventDefault();
      event.stopPropagation();
      openResourceLink(href, sourceLink.querySelector(".vditor-ir__link")?.textContent?.trim() ?? "");
      return;
    }
    const link = event.target.closest<HTMLElement>(".md-wikilink[data-wiki-link-source]");
    if (!link) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.ctrlKey || event.metaKey) {
      void resolve(link.dataset.wikilink!).then(entry => {
        if (disposed) return;
        if (entry) openWikiEntry(entry.id, { title: entry.title, forceNew: true });
        else toast.info(i18n.t("wiki:vditor.wikilinkToast", { title: link.dataset.wikilink }));
      });
      return;
    }
    const text = document.createTextNode(link.dataset.wikiLinkSource!);
    link.replaceWith(text);
    editor.focus();
    const range = document.createRange();
    range.setStart(text, text.length - 2);
    range.collapse(true);
    selectionTo(range);
  };
  const observer = new MutationObserver(schedule);
  observer.observe(root, { childList: true, subtree: true, characterData: true });
  document.addEventListener("selectionchange", schedule);
  root.addEventListener("mousedown", activate, true);
  const releaseHoverCards = attachCitationHoverCards(root);
  scan();
  return () => {
    disposed = true;
    observer.disconnect();
    document.removeEventListener("selectionchange", schedule);
    root.removeEventListener("mousedown", activate, true);
    releaseHoverCards();
  };
}

function selectionTo(range: Range) {
  const selection = window.getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
}
