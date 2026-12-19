/**
 * Collect a selection from a rendered wiki entry.
 *
 * When the reader selects text inside the entry body, a small floating
 * action appears under the selection. Activating it adds the passage to
 * the workbench context tray.
 *
 * The passage keeps the entry's references: citation marks and wikilink
 * chips are rendered as their source syntax (`[@citekey]`, `[[target]]`)
 * so the agent receives keys it can resolve, not superscript numbers.
 */
import i18n from "@/i18n";
import { wikiTitleHref } from "@/lib/wiki-reference";
import { toast } from "sonner";
import {
  clearSelectionAssistant, openSelectionAssistant, publishSelectionAssistant, renderedTextOffset,
  selectionRangeAnchor, useContextBasket, type ContextResource, type SelectionAssistantSource,
} from "@/features/context";
import type { WikiEntry } from "./wiki-types";

/** Longer passages are cut; the source pointer lets the agent read the rest. */
const MAX_CHARS = 12000;

const BLOCK = new Set([
  "ADDRESS", "ARTICLE", "ASIDE", "BLOCKQUOTE", "DETAILS", "DIV", "DL", "DD", "DT", "FIELDSET", "FIGCAPTION", "FIGURE",
  "FOOTER", "FORM", "H1", "H2", "H3", "H4", "H5", "H6", "HEADER", "HR", "LI", "MAIN", "NAV", "OL", "P", "PRE",
  "SECTION", "TABLE", "TBODY", "THEAD", "TR", "UL", "IMG",
]);
const SKIP = new Set(["BUTTON", "SCRIPT", "STYLE"]);

/** Plain text for a cloned selection, with line breaks at block boundaries. */
export function selectionText(fragment: Node): string {
  let out = "";
  const walk = (node: Node) => {
    if (node instanceof Text) {
      out += node.data;
      return;
    }
    if (!(node instanceof HTMLElement)) return;
    const tag = node.tagName;
    if (SKIP.has(tag)) return;
    if (node.classList.contains("md-citation")) {
      // Comark splits a group's label across nodes; the keys live on the mark.
      const keys = node.dataset.citekeys ?? node.dataset.citekey ?? "";
      if (keys) out += `[@${keys.trim().split(/\s+/).join("; @")}]`;
      return;
    }
    if (node.hasAttribute("data-wikilink")) {
      const target = node.dataset.wikilink ?? "";
      const label = node.textContent?.trim() ?? "";
      out += label && label !== target ? `[[${target}|${label}]]` : `[[${target}]]`;
      return;
    }
    if (tag === "BR") { out += "\n"; return; }
    const block = BLOCK.has(tag);
    if (block) out += "\n";
    if (tag === "TD" || tag === "TH") out += "\t";
    if (tag === "IMG") out += node.getAttribute("alt") ? `[图片：${node.getAttribute("alt")}]` : "[图片]";
    for (const child of node.childNodes) walk(child);
    if (tag === "PRE") out += "\n";
    if (block) out += "\n";
  };
  for (const child of fragment.childNodes) walk(child);
  return out.replace(/[ \t]+\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
}

type Passage = { text: string; rect: DOMRect; range: Range; renderedStart: number; renderedEnd: number; cellId?: string };

function readSelection(container: HTMLElement): Passage | null {
  const selection = window.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return null;
  const range = selection.getRangeAt(0);
  const root = range.commonAncestorContainer;
  if (!(root instanceof Node && container.contains(root)) && root !== container) return null;
  // A selection that reaches outside the entry (e.g. into the page chrome)
  // is a page selection, not a passage of this entry.
  if (!container.contains(range.startContainer) || !container.contains(range.endContainer)) return null;
  const text = selectionText(range.cloneContents());
  if (!text) return null;
  const rect = range.getBoundingClientRect();
  if (!rect.width && !rect.height) return null;
  return {
    text, rect, range: range.cloneRange(),
    renderedStart: renderedTextOffset(container, range.startContainer, range.startOffset),
    renderedEnd: renderedTextOffset(container, range.endContainer, range.endOffset),
    cellId: container.closest<HTMLElement>("[data-cell-id]")?.dataset.cellId,
  };
}

export function attachSelectionSend(
  container: HTMLElement,
  entry: Pick<WikiEntry, "id" | "title" | "mtime">,
  basket: ReturnType<typeof useContextBasket>,
): () => void {
  // Keep the actions outside the selectable body so they can use its snapshot.
  container.dataset.selectionAssistantNative = "";
  const popup = document.createElement("div");
  popup.className = "wiki-selection-send";
  popup.setAttribute("role", "toolbar");
  popup.setAttribute("aria-label", "选中内容操作");
  popup.hidden = true;
  const button = document.createElement("button");
  button.type = "button";
  button.className = "wiki-selection-send-action";
  button.textContent = i18n.t("context:tray.add");
  button.title = button.textContent;
  const ask = document.createElement("button");
  ask.type = "button";
  ask.className = "wiki-selection-send-action";
  ask.dataset.selectionAssistantTrigger = "";
  ask.textContent = i18n.t("context:assistant.ask");
  ask.addEventListener("mousedown", event => event.preventDefault());
  popup.append(button, ask);
  document.body.append(popup);

  let passage: Passage | null = null;
  let assistant: SelectionAssistantSource | null = null;
  let pointerDown = false;
  let frame = 0;

  const hide = () => {
    cancelAnimationFrame(frame);
    passage = null;
    assistant = null;
    clearSelectionAssistant(container);
    popup.hidden = true;
  };
  const show = () => {
    const next = readSelection(container);
    if (!next) { hide(); return; }
    passage = next;
    assistant = {
      owner: container,
      hasToolbar: true,
      resource: toResource(next, next.text),
      anchor: () => selectionRangeAnchor(next.range),
    };
    publishSelectionAssistant(assistant);
    // Measure before placing: the button's width decides the clamping.
    popup.hidden = false;
    const { left, bottom, right } = next.rect;
    const { offsetWidth, offsetHeight } = popup;
    const margin = 8;
    const maxLeft = window.innerWidth - offsetWidth - margin;
    const overflows = bottom + offsetHeight + 6 > window.innerHeight - margin;
    popup.style.left = `${Math.max(margin, Math.min(left, maxLeft))}px`;
    // Centred on the selection when it fits, else pinned to the left edge.
    if (offsetWidth <= right - left + 24) {
      popup.style.left = `${Math.max(margin, Math.min((left + right - offsetWidth) / 2, maxLeft))}px`;
    }
    popup.style.top = `${overflows ? Math.max(margin, next.rect.top - offsetHeight - 6) : bottom + 6}px`;
  };
  const refresh = () => {
    if (pointerDown) return; // still dragging: wait for the release
    cancelAnimationFrame(frame);
    // Let the browser finish updating the selection after the gesture.
    frame = requestAnimationFrame(show);
  };

  const toResource = (passage: Passage, text: string): ContextResource => ({
    kind: "knowledge",
    id: JSON.stringify([entry.id, passage.cellId, passage.renderedStart, passage.renderedEnd, text]),
    title: `${entry.title} · ${text.replace(/\s+/g, " ").slice(0, 14)}${text.length > 14 ? "…" : ""}`,
    scope: "知识词条中被选中的片段（非全文）",
    source: wikiTitleHref(entry.title),
    location: { uri: `wiki:${entry.id}`, entryId: entry.id, cellId: passage.cellId, renderedStart: passage.renderedStart, renderedEnd: passage.renderedEnd },
    revision: entry.mtime ? String(entry.mtime) : undefined,
    content: text,
  });
  const send = () => {
    if (!passage) return;
    if (!basket?.available) {
      toast.info("请先选择 Agent 会话");
      return;
    }
    const text = passage.text.length > MAX_CHARS ? `${passage.text.slice(0, MAX_CHARS)}…` : passage.text;
    basket.add(toResource(passage, text));
    toast.success(i18n.t("context:tray.collected"));
    window.getSelection()?.removeAllRanges();
    hide();
  };
  button.addEventListener("click", send);
  ask.addEventListener("click", () => {
    const source = assistant;
    if (source) {
      hide();
      openSelectionAssistant(source);
    }
  });

  const onPointerDown = (event: PointerEvent) => {
    if (event.button !== 0) return;
    pointerDown = true;
    hide();
  };
  const onPointerUp = (event: PointerEvent) => {
    if (event.button !== 0) return;
    pointerDown = false;
    if (event.target instanceof Element && event.target.closest("[data-selection-assistant], .wiki-selection-send")) return;
    refresh();
  };
  const onScroll = (event: Event) => {
    if (event.target instanceof Node && popup.contains(event.target)) return;
    hide();
  };
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape") hide();
  };
  container.addEventListener("pointerdown", onPointerDown);
  // The release often lands outside the entry when a drag overshoots.
  document.addEventListener("pointerup", onPointerUp);
  document.addEventListener("pointercancel", onPointerUp);
  document.addEventListener("selectionchange", refresh);
  document.addEventListener("keydown", onKey);
  window.addEventListener("resize", hide);
  window.addEventListener("scroll", onScroll, true);
  return () => {
    delete container.dataset.selectionAssistantNative;
    clearSelectionAssistant(container);
    cancelAnimationFrame(frame);
    container.removeEventListener("pointerdown", onPointerDown);
    document.removeEventListener("pointerup", onPointerUp);
    document.removeEventListener("pointercancel", onPointerUp);
    document.removeEventListener("selectionchange", refresh);
    document.removeEventListener("keydown", onKey);
    window.removeEventListener("resize", hide);
    window.removeEventListener("scroll", onScroll, true);
    button.removeEventListener("click", send);
    popup.remove();
  };
}
