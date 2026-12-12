import type Vditor from "vditor";
import { toast } from "sonner";
import i18n from "@/i18n";
import { escapeHtml } from "@/lib/markdown";
import { findEntryByReference, getEntry, listEntries, searchEntries } from "./wiki-api";
import { openWikiEntry } from "./wiki-state";
import { attachCitationHoverCards } from "./citation-hover-card";
import { CITATION_AT_START, CITATION_GROUP, citationParts, createCitationNumbering } from "./citations";
import { openResourceLink } from "@/features/agent/resource-links";
import { resourceLinkHref } from "./external-links";

type CachedEntry = { id: string; title: string; alias: string[] };
const entryCache = new Map<string, CachedEntry>();
let warmPromise: Promise<void> | null = null;

function rememberEntries(items: Array<{ id: string; title: string; alias?: string[] }>) {
  for (const item of items) {
    if (!item?.id || !item?.title) continue;
    entryCache.set(item.id, { id: item.id, title: item.title, alias: item.alias ?? [] });
  }
}

function warmEntryCache(): Promise<void> {
  if (!warmPromise) {
    warmPromise = listEntries({ limit: 50 })
      .then(entries => { rememberEntries(entries); })
      .catch(() => {})
      .finally(() => { warmPromise = null; });
  }
  return warmPromise;
}

function matchCachedEntries(query: string, limit = 8): CachedEntry[] {
  const all = Array.from(entryCache.values());
  if (!query) return all.slice(0, limit);
  const needle = query.toLowerCase();
  const prefix: CachedEntry[] = [];
  const contains: CachedEntry[] = [];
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

function toHintItems(items: Array<{ title: string }>) {
  const seen = new Set<string>();
  const out: Array<{ html: string; value: string }> = [];
  for (const item of items) {
    if (seen.has(item.title)) continue;
    seen.add(item.title);
    const escaped = escapeHtml(item.title);
    out.push({ html: `<span>${escaped}</span>`, value: `[[${escaped}]]` });
    if (out.length >= 8) break;
  }
  return out;
}

function showHintLoading(hint: Vditor["vditor"]["hint"], vditor: Vditor["vditor"]) {
  // Reuse Vditor's own cursor positioning via genHTML with a dummy item,
  // then swap its body for a non-button loading indicator so Enter won't pick it.
  hint.genHTML([{ html: "<span>…</span>", value: "" }], "", vditor);
  hint.element.innerHTML = `<div class="px-2.5 py-1 text-xs text-muted-foreground" data-wiki-hint-loading="">…</div>`;
}

const excluded = 'a, code, kbd, script, style, textarea, [data-type="code-block"], [data-type="math-block"], [data-type="inline-math"], [data-type="a"], .vditor-ir__marker, .vditor-ir__preview, .katex, [data-wiki-link-source]';
const bracketExcluded = `${excluded}, [data-type="code-block-info"], [data-wiki-visual-mount]`;

const inlineToken = new RegExp(String.raw`\[\[([^\[\]\n]+)\]\]|${CITATION_GROUP}`, "g");

type HintInternals = Vditor["vditor"]["hint"] & {
  getKey?: (currentLineValue: string, extend: Array<{ key: string }>) => string | undefined;
  lastIndex?: number;
  splitChar?: string;
};

function isManualTextInsertion(event: Event): boolean {
  if (event.type === "compositionend") return true;
  if (!(event instanceof InputEvent)) return true;
  if (event.isComposing) return false;
  const type = event.inputType;
  if (!type) return true;
  return type === "insertText" || type === "insertCompositionText" || type === "insertFromComposition";
}

function hasOddBackticks(lineBefore: string): boolean {
  let count = 0;
  for (let i = 0; i < lineBefore.length; i++) {
    if (lineBefore[i] === "\\" && lineBefore[i + 1] === "`") { i++; continue; }
    if (lineBefore[i] === "`") count++;
  }
  return count % 2 === 1;
}

function isInsideSourceCode(text: string, pos: number): boolean {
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

function hasUnclosedWikiLink(prefix: string): boolean {
  const lastOpen = prefix.lastIndexOf("[[");
  if (lastOpen < 0) return false;
  const lastClose = prefix.lastIndexOf("]]");
  if (lastClose > lastOpen) return false;
  return !prefix.slice(lastOpen + 2).includes("\n");
}

function inExcludedIrContext(node: Node | null): boolean {
  const element = node instanceof Element ? node : node?.parentElement ?? null;
  return !element || !!element.closest(bracketExcluded);
}

function convertChineseBracketsInIr(irRoot: HTMLElement): boolean {
  const selection = window.getSelection();
  if (!selection || selection.rangeCount === 0) return false;
  const range = selection.getRangeAt(0);
  if (!range.collapsed || !irRoot.contains(range.startContainer)) return false;

  let textNode: Text | null = null;
  let offset = 0;
  if (range.startContainer instanceof Text) {
    textNode = range.startContainer;
    offset = range.startOffset;
  } else if (range.startContainer instanceof Element && range.startOffset > 0) {
    const prev = range.startContainer.childNodes[range.startOffset - 1];
    if (prev instanceof Text) {
      textNode = prev;
      offset = prev.data.length;
    }
  }
  if (!textNode || inExcludedIrContext(textNode)) return false;

  // Normalize a split adjacent Text node when an IME commits the second
  // bracket into a new sibling node, so both conversion and Vditor's hint
  // lookup see the full `[[` token in one Text node.
  if (offset === 1 && (textNode.data[0] === "【" || textNode.data[0] === "】") && textNode.previousSibling instanceof Text) {
    const prev = textNode.previousSibling;
    const prevLen = prev.data.length;
    prev.appendData(textNode.data);
    textNode.remove();
    textNode = prev;
    offset = prevLen + 1;
  }

  const before = textNode.data.slice(0, offset);
  if (hasOddBackticks(before.slice(before.lastIndexOf("\n") + 1))) return false;
  const after = textNode.data.slice(offset);

  if (before.endsWith("【【")) {
    textNode.replaceData(offset - 2, 2, "[[");
    if (after.startsWith("】】")) {
      textNode.replaceData(offset, 2, "]]");
    } else if (!after && textNode.nextSibling instanceof Text && textNode.nextSibling.data.startsWith("】】")) {
      textNode.nextSibling.replaceData(0, 2, "]]");
    }
    const nextRange = document.createRange();
    nextRange.setStart(textNode, offset);
    nextRange.collapse(true);
    selectionTo(nextRange);
    return true;
  }

  if (before.endsWith("】】") && hasUnclosedWikiLink(before.slice(0, -2))) {
    textNode.replaceData(offset - 2, 2, "]]");
    const nextRange = document.createRange();
    nextRange.setStart(textNode, offset);
    nextRange.collapse(true);
    selectionTo(nextRange);
    return true;
  }

  return false;
}

function convertChineseBracketsInSource(textarea: HTMLTextAreaElement): boolean {
  if (textarea.selectionStart !== textarea.selectionEnd) return false;
  const pos = textarea.selectionStart;
  const value = textarea.value;
  if (isInsideSourceCode(value, pos)) return false;
  const before = value.slice(0, pos);
  const after = value.slice(pos);

  if (before.endsWith("【【")) {
    if (after.startsWith("】】")) {
      textarea.setRangeText("[[]]", pos - 2, pos + 2);
      textarea.setSelectionRange(pos, pos);
    } else {
      textarea.setRangeText("[[", pos - 2, pos, "end");
    }
    return true;
  }

  if (before.endsWith("】】") && hasUnclosedWikiLink(before.slice(0, -2))) {
    textarea.setRangeText("]]", pos - 2, pos, "end");
    return true;
  }

  return false;
}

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
          const parent = node.parentNode;
          const nodeIndex = parent ? Array.prototype.indexOf.call(parent.childNodes, node) : -1;
          const caretAfterNode = !!(
            parent &&
            selection?.isCollapsed &&
            selection.anchorNode === parent &&
            selection.anchorOffset === nodeIndex + 1
          );
          const trailing = document.createTextNode(node.data.slice(offset));
          fragment.append(trailing);
          node.replaceWith(fragment);
          if (caretAfterNode) {
            const nextRange = document.createRange();
            nextRange.setStart(trailing, trailing.data.length);
            nextRange.collapse(true);
            selectionTo(nextRange);
          }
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
  // Allow `[[` wikilink hints right after Chinese or punctuation characters
  // (Vditor's default `getKey` requires start-of-node or a leading space),
  // suppress `[[` hints inside code/math, and avoid leaving duplicate `]]`
  // when completing inside an auto-paired `[[|]]`.
  const hint = editor.vditor.hint as HintInternals;
  const origGetKey = hint.getKey?.bind(hint);
  if (origGetKey) {
    hint.getKey = (currentLineValue, extend) => {
      const result = origGetKey(currentLineValue, extend);
      const anchor = window.getSelection()?.anchorNode ?? null;
      if (result !== undefined) {
        if (hint.splitChar === "[[" && inExcludedIrContext(anchor)) return undefined;
        return result;
      }
      if (inExcludedIrContext(anchor)) return undefined;
      const open = currentLineValue.lastIndexOf("[[");
      if (open < 0 || hasOddBackticks(currentLineValue.slice(0, open))) return undefined;
      const query = currentLineValue.slice(open + 2);
      if (query.length < 32 && !query.includes("]]") && !query.includes("\n") && !query.includes("[")) {
        hint.splitChar = "[[";
        hint.lastIndex = open;
        return query;
      }
      return undefined;
    };
  }
  const origFillEmoji = hint.fillEmoji.bind(hint);
  hint.fillEmoji = (element, vditor) => {
    const rawValue = decodeURIComponent(element.getAttribute("data-value") ?? "");
    const trimmed = rawValue.trim();
    const isWikiLink = trimmed.startsWith("[[") && trimmed.endsWith("]]");
    if (isWikiLink) {
      const selection = window.getSelection();
      if (selection && selection.rangeCount > 0) {
        const range = selection.getRangeAt(0);
        if (range.collapsed && range.endContainer instanceof Text && range.endContainer.data.slice(range.endOffset, range.endOffset + 2) === "]]") {
          range.endContainer.deleteData(range.endOffset, 2);
        }
      }
    }
    origFillEmoji(element, vditor);
    // Vditor's `fillEmoji` leaves the caret on the parent `<p>` right after
    // the inserted `Text("[[...]] ")` node (and can blur on hint click).
    // Moving focus back and placing the caret inside the inserted text node
    // keeps it to the right of the wikilink.
    if (isWikiLink) {
      const selection = window.getSelection();
      if (selection && selection.rangeCount > 0) {
        const range = selection.getRangeAt(0);
        if (range.collapsed) {
          let targetNode: Text | null = null;
          let targetOffset = 0;
          if (range.startContainer instanceof Text) {
            const after = range.startContainer.data.slice(range.startOffset);
            if (after.startsWith(trimmed)) {
              targetNode = range.startContainer;
              targetOffset = range.startOffset + (after.startsWith(rawValue) ? rawValue.length : trimmed.length);
            } else if (!after) {
              let sibling: Node | null = range.startContainer.nextSibling;
              while (sibling instanceof Text && sibling.data === "") sibling = sibling.nextSibling;
              if (sibling instanceof Text && sibling.data.startsWith(trimmed)) {
                targetNode = sibling;
                targetOffset = sibling.data.startsWith(rawValue) ? rawValue.length : trimmed.length;
              }
            }
          } else if (range.startContainer instanceof Element) {
            const prev = range.startOffset > 0 ? range.startContainer.childNodes[range.startOffset - 1] : null;
            if (prev instanceof Text && prev.data.startsWith(trimmed)) {
              targetNode = prev;
              targetOffset = prev.data.startsWith(rawValue) ? rawValue.length : trimmed.length;
            } else {
              let child: Node | null = range.startContainer.childNodes[range.startOffset] ?? null;
              while (child instanceof Text && child.data === "") child = child.nextSibling;
              if (child instanceof Text && child.data.startsWith(trimmed)) {
                targetNode = child;
                targetOffset = child.data.startsWith(rawValue) ? rawValue.length : trimmed.length;
              }
            }
          }
          if (targetNode) {
            editor.focus();
            const nextRange = document.createRange();
            nextRange.setStart(targetNode, targetOffset);
            nextRange.collapse(true);
            selectionTo(nextRange);
          }
        }
      }
    }
  };

  // Instant 0ms popup + streaming remote resolution for `[[` wikilinks.
  let hintSeq = 0;
  let searchTimer = 0;
  void warmEntryCache();
  const origRender = hint.render.bind(hint);
  hint.render = (vditor) => {
    if (vditor.currentMode === "sv") {
      hintSeq++;
      window.clearTimeout(searchTimer);
      origRender(vditor);
      return;
    }
    const selection = window.getSelection();
    if (!selection?.focusNode || selection.rangeCount === 0) return;
    const range = selection.getRangeAt(0);
    const currentLineValue = range.startContainer.textContent?.substring(0, range.startOffset) ?? "";
    const key = hint.getKey ? hint.getKey(currentLineValue, vditor.options.hint?.extend ?? []) : undefined;
    if (typeof key === "undefined") {
      hintSeq++;
      window.clearTimeout(searchTimer);
      hint.element.style.display = "none";
      window.clearTimeout(hint.timeId);
      return;
    }
    if (hint.splitChar !== "[[") {
      hintSeq++;
      window.clearTimeout(searchTimer);
      origRender(vditor);
      return;
    }

    window.clearTimeout(hint.timeId);
    window.clearTimeout(searchTimer);
    const seq = ++hintSeq;
    const query = key.trim();
    const local = matchCachedEntries(query, 8);
    if (local.length > 0) {
      hint.genHTML(toHintItems(local), key, vditor);
    } else {
      showHintLoading(hint, vditor);
    }

    if (!query) {
      void listEntries({ limit: 30 }).then(entries => {
        rememberEntries(entries);
        if (disposed || seq !== hintSeq) return;
        const items = toHintItems(entries);
        if (items.length > 0) hint.genHTML(items, key, vditor);
        else hint.element.style.display = "none";
      }).catch(() => {
        if (!disposed && seq === hintSeq && local.length === 0) hint.element.style.display = "none";
      });
      return;
    }

    searchTimer = window.setTimeout(() => {
      void searchEntries(query, { limit: 8 }).then(hits => {
        if (disposed || seq !== hintSeq) return;
        const slots: Array<CachedEntry | null> = hits.map(hit => entryCache.get(hit.entry_id) ?? null);
        const flush = (final: boolean) => {
          if (disposed || seq !== hintSeq) return;
          const merged = [
            ...slots.filter((item): item is CachedEntry => item !== null),
            ...local,
          ];
          const items = toHintItems(merged);
          if (items.length > 0) hint.genHTML(items, key, vditor);
          else if (final) hint.element.style.display = "none";
        };
        const missing = hits
          .map((hit, index) => ({ hit, index }))
          .filter(({ index }) => slots[index] === null);
        flush(missing.length === 0);
        if (missing.length === 0) return;
        let remaining = missing.length;
        for (const { hit, index } of missing) {
          void getEntry(hit.entry_id).then(entry => {
            rememberEntries([entry]);
            slots[index] = { id: entry.id, title: entry.title, alias: entry.alias ?? [] };
          }).catch(() => {}).finally(() => {
            remaining--;
            flush(remaining === 0);
          });
        }
      }).catch(() => {
        if (!disposed && seq === hintSeq && local.length === 0) hint.element.style.display = "none";
      });
    }, 50);
  };

  // Capture-phase conversion runs before Vditor's own input/compositionend
  // handlers, so IR spin, undo history and hint rendering all see `[[`/`]]`.
  const convertChineseBrackets = (event: Event) => {
    if (disposed || !isManualTextInsertion(event)) return;
    if (event.target instanceof Element && event.target.closest("[data-wiki-visual-mount]")) return;
    const mode = editor.getCurrentMode();
    if (mode === "ir") {
      const irRoot = editor.vditor.ir?.element;
      if (irRoot) convertChineseBracketsInIr(irRoot);
    } else if (mode === "sv") {
      const svRoot = editor.vditor.sv?.element;
      if (svRoot && event.target === svRoot) convertChineseBracketsInSource(svRoot);
    }
  };

  const observer = new MutationObserver(schedule);
  observer.observe(root, { childList: true, subtree: true, characterData: true });
  document.addEventListener("selectionchange", schedule);
  root.addEventListener("mousedown", activate, true);
  root.addEventListener("input", convertChineseBrackets, true);
  root.addEventListener("compositionend", convertChineseBrackets, true);
  const releaseHoverCards = attachCitationHoverCards(root);
  scan();
  return () => {
    disposed = true;
    hintSeq++;
    window.clearTimeout(searchTimer);
    observer.disconnect();
    document.removeEventListener("selectionchange", schedule);
    root.removeEventListener("mousedown", activate, true);
    root.removeEventListener("input", convertChineseBrackets, true);
    root.removeEventListener("compositionend", convertChineseBrackets, true);
    releaseHoverCards();
  };
}

function selectionTo(range: Range) {
  const selection = window.getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
}
