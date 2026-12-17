import { WidgetType, type EditorView } from "@codemirror/view";
import katex from "katex";
import "katex/dist/contrib/mhchem.mjs";
import mermaid from "mermaid";
import { toast } from "sonner";
import i18n from "@/i18n";
import { escapeHtml } from "@/lib/markdown";
import { wikiAttachmentRef, wikiAttachmentUrl } from "@/lib/wiki-attachment-ref";
import { openResourceLink } from "@/features/agent/resource-links";
import { citationParts, type createCitationNumbering } from "../citations";
import { resourceLinkHref } from "../external-links";
import { findEntryByReference } from "../wiki-api";
import { loadWikiImages } from "../wiki-images";
import { openWikiEntry } from "../wiki-state";
import type { WikiEntry } from "../wiki-types";

// ── Shared caches for zero-flicker widget updates ─────────────────────

const entryResolveCache = new Map<string, Promise<WikiEntry | null>>();
const entryResolveSyncCache = new Map<string, WikiEntry | null>();

function resolveWikiEntryCached(target: string): Promise<WikiEntry | null> {
  let pending = entryResolveCache.get(target);
  if (!pending) {
    pending = findEntryByReference(target)
      .catch(() => null)
      .then((entry) => {
        entryResolveSyncCache.set(target, entry);
        return entry;
      });
    entryResolveCache.set(target, pending);
    // Refresh after a short TTL so newly created entries resolve cleanly.
    window.setTimeout(() => {
      if (entryResolveCache.get(target) === pending) {
        entryResolveCache.delete(target);
        entryResolveSyncCache.delete(target);
      }
    }, 30_000);
  }
  return pending;
}

const mermaidSvgCache = new Map<string, string>();
let mermaidSeq = 0;
let mermaidThemeKey = "";

async function renderMermaidCached(source: string, dark: boolean): Promise<string> {
  const theme = dark ? "dark" : "default";
  const cacheKey = `${theme}\0${source}`;
  const cached = mermaidSvgCache.get(cacheKey);
  if (cached) return cached;

  if (mermaidThemeKey !== theme) {
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      theme,
      fontFamily: "inherit",
    });
    mermaidThemeKey = theme;
  }

  const id = `wiki-cm-mermaid-${++mermaidSeq}`;
  const { svg } = await mermaid.render(id, source);
  if (mermaidSvgCache.size > 64) {
    const oldest = mermaidSvgCache.keys().next().value;
    if (oldest !== undefined) mermaidSvgCache.delete(oldest);
  }
  mermaidSvgCache.set(cacheKey, svg);
  return svg;
}

function focusRange(view: EditorView, pos: number) {
  const clamped = Math.max(0, Math.min(pos, view.state.doc.length));
  view.dispatch({
    selection: { anchor: clamped },
    scrollIntoView: true,
  });
  view.focus();
}

// ── Horizontal Rule ───────────────────────────────────────────────────

export class HrWidget extends WidgetType {
  constructor(readonly pos: number) {
    super();
  }

  eq(other: HrWidget): boolean {
    return this.pos === other.pos;
  }

  toDOM(view: EditorView): HTMLElement {
    const wrap = document.createElement("div");
    wrap.className = "cm-md-hr-widget";
    const hr = document.createElement("hr");
    wrap.append(hr);
    wrap.addEventListener("mousedown", (event) => {
      event.preventDefault();
      focusRange(view, this.pos);
    });
    return wrap;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Task Checkbox ─────────────────────────────────────────────────────

export class CheckboxWidget extends WidgetType {
  constructor(
    readonly checked: boolean,
    readonly bracketFrom: number,
    readonly bracketTo: number,
  ) {
    super();
  }

  eq(other: CheckboxWidget): boolean {
    return (
      this.checked === other.checked &&
      this.bracketFrom === other.bracketFrom &&
      this.bracketTo === other.bracketTo
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const input = document.createElement("input");
    input.type = "checkbox";
    input.className = "cm-md-checkbox";
    input.checked = this.checked;
    input.setAttribute("aria-label", this.checked ? "Completed task" : "Incomplete task");
    input.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
      const next = this.checked ? "[ ]" : "[x]";
      view.dispatch({
        changes: { from: this.bracketFrom, to: this.bracketTo, insert: next },
      });
    });
    return input;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Bullet Marker ─────────────────────────────────────────────────────

export class BulletWidget extends WidgetType {
  constructor(readonly depth = 0) {
    super();
  }

  eq(other: BulletWidget): boolean {
    return this.depth === other.depth;
  }

  toDOM(): HTMLElement {
    const span = document.createElement("span");
    span.className = "cm-md-bullet";
    const level = this.depth % 3;
    span.dataset.depth = String(level);
    span.setAttribute("aria-hidden", "true");
    span.textContent = level === 0 ? "•" : level === 1 ? "◦" : "▪";
    return span;
  }
}

// ── KaTeX Math (Inline & Display) ─────────────────────────────────────

export class MathWidget extends WidgetType {
  constructor(
    readonly tex: string,
    readonly displayMode: boolean,
    readonly from: number,
    readonly to: number,
  ) {
    super();
  }

  eq(other: MathWidget): boolean {
    return (
      this.tex === other.tex &&
      this.displayMode === other.displayMode &&
      this.from === other.from &&
      this.to === other.to
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const container = document.createElement(this.displayMode ? "div" : "span");
    container.className = this.displayMode
      ? "cm-md-math-block md-math md-math--display"
      : "cm-md-math-inline md-math";
    container.innerHTML = katex.renderToString(this.tex, {
      displayMode: this.displayMode,
      throwOnError: false,
      strict: false,
      output: "mathml",
    });
    container.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
      focusRange(view, this.from + (this.displayMode ? 2 : 1));
    });
    return container;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Mermaid Diagram ───────────────────────────────────────────────────

export class MermaidWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly dark: boolean,
    readonly from: number,
  ) {
    super();
  }

  eq(other: MermaidWidget): boolean {
    return this.source === other.source && this.dark === other.dark && this.from === other.from;
  }

  toDOM(view: EditorView): HTMLElement {
    const wrap = document.createElement("div");
    wrap.className = "cm-md-mermaid language-mermaid";
    wrap.title = "点击编辑 Mermaid 源码";

    const cacheKey = `${this.dark ? "dark" : "default"}\0${this.source}`;
    const cached = mermaidSvgCache.get(cacheKey);
    if (cached) {
      wrap.innerHTML = cached;
    } else {
      const placeholder = document.createElement("div");
      placeholder.className = "cm-md-mermaid-loading";
      placeholder.textContent = "Mermaid…";
      wrap.append(placeholder);
      void renderMermaidCached(this.source, this.dark).then(
        (svg) => {
          if (wrap.isConnected) wrap.innerHTML = svg;
        },
        (err) => {
          if (!wrap.isConnected) return;
          wrap.innerHTML = "";
          const pre = document.createElement("pre");
          pre.className = "cm-md-mermaid-error";
          pre.textContent = err instanceof Error ? err.message : String(err);
          wrap.append(pre);
        },
      );
    }

    wrap.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
      focusRange(view, this.from);
    });
    return wrap;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Wiki Demo Fenced Block Preview Chip ───────────────────────────────

export class WikiDemoWidget extends WidgetType {
  constructor(
    readonly raw: string,
    readonly title: string,
    readonly from: number,
  ) {
    super();
  }

  eq(other: WikiDemoWidget): boolean {
    return this.raw === other.raw && this.title === other.title && this.from === other.from;
  }

  toDOM(view: EditorView): HTMLElement {
    const box = document.createElement("div");
    box.className = "cm-md-demo-card";
    box.dataset.wikiDemoWidget = "";

    const badge = document.createElement("span");
    badge.className = "cm-md-demo-badge";
    badge.textContent = "wiki-demo";

    const name = document.createElement("span");
    name.className = "cm-md-demo-title";
    name.textContent = this.title || "交互演示";

    const hint = document.createElement("span");
    hint.className = "cm-md-demo-hint";
    hint.textContent = "点击编辑引用源码";

    box.append(badge, name, hint);
    box.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
      focusRange(view, this.from);
    });
    return box;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Image Widget (with Tauri native blob + Web URL support) ───────────

export class ImageWidget extends WidgetType {
  private release: (() => void) | null = null;

  constructor(
    readonly alt: string,
    readonly src: string,
    readonly title: string,
    readonly entryId: string,
    readonly from: number,
    readonly to: number,
  ) {
    super();
  }

  eq(other: ImageWidget): boolean {
    return (
      this.alt === other.alt &&
      this.src === other.src &&
      this.title === other.title &&
      this.entryId === other.entryId &&
      this.from === other.from &&
      this.to === other.to
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const wrap = document.createElement("span");
    wrap.className = "cm-md-image-wrap";

    const img = document.createElement("img");
    img.alt = this.alt;
    if (this.title) img.title = this.title;
    img.decoding = "async";

    const ref = wikiAttachmentRef(this.src, this.entryId);
    if (ref) {
      img.dataset.wikiEntry = ref.entryId;
      img.dataset.wikiAttachment = ref.attachmentId;
      if (!("__TAURI_INTERNALS__" in window)) {
        img.src = wikiAttachmentUrl(ref.entryId, ref.attachmentId);
      }
    } else if (!this.src.startsWith("wiki-attach:")) {
      img.src = this.src;
    }

    wrap.append(img);
    if (ref) {
      this.release = loadWikiImages(img);
    }

    wrap.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
      focusRange(view, this.from);
    });
    return wrap;
  }

  destroy(): void {
    this.release?.();
    this.release = null;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Upload Placeholder Widget ─────────────────────────────────────────

export class UploadPlaceholderWidget extends WidgetType {
  constructor(readonly token: string) {
    super();
  }

  eq(other: UploadPlaceholderWidget): boolean {
    return this.token === other.token;
  }

  toDOM(): HTMLElement {
    const span = document.createElement("span");
    span.className = "wiki-image-pending";
    span.setAttribute("role", "status");
    span.textContent = i18n.t("wiki:images.pending");
    return span;
  }
}

// ── Wikilink Atomic Chip Widget ───────────────────────────────────────

export class WikiLinkWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly target: string,
    readonly display: string,
    readonly from: number,
    readonly to: number,
  ) {
    super();
  }

  eq(other: WikiLinkWidget): boolean {
    return (
      this.source === other.source &&
      this.target === other.target &&
      this.display === other.display &&
      this.from === other.from &&
      this.to === other.to
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const span = document.createElement("span");
    span.className = "md-wikilink";
    span.dataset.wikilink = this.target;
    span.dataset.wikiLinkSource = this.source;
    span.textContent = this.display;

    if (entryResolveSyncCache.has(this.target)) {
      const cached = entryResolveSyncCache.get(this.target);
      span.classList.toggle("md-wikilink--missing", !cached);
      span.classList.toggle("md-wikilink--resolved", !!cached);
    }

    void resolveWikiEntryCached(this.target).then((entry) => {
      if (!span.isConnected) return;
      span.classList.toggle("md-wikilink--missing", !entry);
      span.classList.toggle("md-wikilink--resolved", !!entry);
    });

    span.addEventListener("mousedown", (event) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.ctrlKey || event.metaKey) {
        void resolveWikiEntryCached(this.target).then((entry) => {
          if (entry) openWikiEntry(entry.id, { title: entry.title, forceNew: true });
          else toast.info(i18n.t("wiki:vditor.wikilinkToast", { title: this.target }));
        });
        return;
      }
      // Plain click exposes raw `[[target|display]]` with caret right before `]]`.
      focusRange(view, Math.max(this.from, this.to - 2));
    });

    return span;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── Citation Superscript Group Widget ─────────────────────────────────

export class CitationWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly markup: string,
    readonly from: number,
    readonly to: number,
  ) {
    super();
  }

  eq(other: CitationWidget): boolean {
    return (
      this.source === other.source &&
      this.markup === other.markup &&
      this.from === other.from &&
      this.to === other.to
    );
  }

  toDOM(): HTMLElement {
    const sup = document.createElement("sup");
    sup.className = "md-citation-group";
    sup.dataset.wikiLinkSource = this.source;
    sup.innerHTML = this.markup;
    return sup;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

export function buildCitationMarkup(
  group: string,
  numberOf: ReturnType<typeof createCitationNumbering>,
): string {
  return citationParts(group, numberOf)
    .map((part) => part.content)
    .join("");
}

// ── Markdown Link Widget (Resource Links + External Links) ────────────

export class LinkWidget extends WidgetType {
  constructor(
    readonly label: string,
    readonly href: string,
    readonly from: number,
    readonly to: number,
  ) {
    super();
  }

  eq(other: LinkWidget): boolean {
    return (
      this.label === other.label &&
      this.href === other.href &&
      this.from === other.from &&
      this.to === other.to
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const resource = resourceLinkHref(this.href);
    const span = document.createElement("span");
    span.dataset.type = "a";
    span.dataset.linkHref = this.href;

    const text = document.createElement("span");
    text.className = "cm-md-link-text";
    text.textContent = this.label;

    if (resource !== null) {
      span.className = "cm-md-link md-resourcelink-source";
      if (/^bib:/i.test(resource)) {
        span.title = "打开文献 · Ctrl/Cmd+点击打开";
      }
    } else {
      span.className = "cm-md-link";
      span.title = `${this.href} · Ctrl/Cmd+点击打开`;
    }

    span.append(text);

    span.addEventListener("mousedown", (event) => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.ctrlKey || event.metaKey) {
        if (resource !== null) {
          openResourceLink(resource, this.label.trim());
        } else {
          try {
            const url = new URL(this.href, window.location.href);
            if (url.protocol === "http:" || url.protocol === "https:") {
              window.open(url.href, "_blank", "noopener,noreferrer");
            }
          } catch {
            // Ignore malformed URLs
          }
        }
        return;
      }
      // Plain click places caret inside link label to edit source.
      focusRange(view, this.from + 1 + this.label.length);
    });

    return span;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

// ── GFM Table Widget ──────────────────────────────────────────────────

function parseTableCells(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
  if (trimmed.endsWith("|") && !trimmed.endsWith("\\|")) trimmed = trimmed.slice(0, -1);
  const cells: string[] = [];
  let current = "";
  for (let i = 0; i < trimmed.length; i++) {
    if (trimmed[i] === "\\" && trimmed[i + 1] === "|") {
      current += "|";
      i++;
    } else if (trimmed[i] === "|") {
      cells.push(current.trim());
      current = "";
    } else {
      current += trimmed[i];
    }
  }
  cells.push(current.trim());
  return cells;
}

function parseTableAlignments(delimiterLine: string): Array<"left" | "center" | "right" | ""> {
  return parseTableCells(delimiterLine).map((cell) => {
    const left = cell.startsWith(":");
    const right = cell.endsWith(":");
    if (left && right) return "center";
    if (right) return "right";
    if (left) return "left";
    return "";
  });
}

function renderInlineCellHtml(text: string): string {
  // Lightweight inline formatting inside rendered table cells (escaped safely).
  let html = escapeHtml(text);
  // Inline code first (protect content from other patterns)
  const codeSlots: string[] = [];
  html = html.replace(/`([^`\n]+)`/g, (_m, code: string) => {
    const idx = codeSlots.length;
    codeSlots.push(`<code>${code}</code>`);
    return `\u0000CODE${idx}\u0000`;
  });
  // Bold + italic
  html = html.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  html = html.replace(/__([^_\n]+)__/g, "<strong>$1</strong>");
  html = html.replace(/~~([^~\n]+)~~/g, "<del>$1</del>");
  html = html.replace(/(?<!\*)\*([^*\n]+)\*(?!\*)/g, "<em>$1</em>");
  // Inline math $...$
  html = html.replace(/\$([^\s$][^$\n]*?[^\s$]|[^\s$])\$/g, (_m, tex: string) => {
    const decoded = tex
      .replaceAll("&amp;", "&")
      .replaceAll("&lt;", "<")
      .replaceAll("&gt;", ">")
      .replaceAll("&quot;", '"')
      .replaceAll("&#39;", "'");
    return `<span class="md-math">${katex.renderToString(decoded, {
      displayMode: false,
      throwOnError: false,
      strict: false,
      output: "mathml",
    })}</span>`;
  });
  // Wikilinks
  html = html.replace(/\[\[([^[\]\n]+)\]\]/g, (_m, inner: string) => {
    const pipe = inner.indexOf("|");
    const target = (pipe === -1 ? inner : inner.slice(0, pipe)).trim();
    const display = (pipe === -1 ? inner : inner.slice(pipe + 1)).trim() || target;
    return `<span class="md-wikilink" data-wikilink="${target}">${display}</span>`;
  });
  // Restore inline code
  html = html.replace(/\u0000CODE(\d+)\u0000/g, (_m, idx: string) => codeSlots[Number(idx)] ?? "");
  return html;
}

export class TableWidget extends WidgetType {
  constructor(
    readonly raw: string,
    readonly lineOffsets: number[],
  ) {
    super();
  }

  eq(other: TableWidget): boolean {
    return (
      this.raw === other.raw &&
      this.lineOffsets.length === other.lineOffsets.length &&
      this.lineOffsets[0] === other.lineOffsets[0]
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const lines = this.raw.split("\n");
    const headers = parseTableCells(lines[0] ?? "");
    const aligns = parseTableAlignments(lines[1] ?? "");
    const rows = lines.slice(2).map(parseTableCells);

    const wrap = document.createElement("div");
    wrap.className = "cm-md-table-wrap";
    const table = document.createElement("table");

    const thead = document.createElement("thead");
    const headRow = document.createElement("tr");
    headers.forEach((cell, colIndex) => {
      const th = document.createElement("th");
      if (aligns[colIndex]) th.style.textAlign = aligns[colIndex];
      th.innerHTML = renderInlineCellHtml(cell);
      th.addEventListener("mousedown", (event) => {
        event.preventDefault();
        event.stopPropagation();
        focusRange(view, this.lineOffsets[0] ?? 0);
      });
      headRow.append(th);
    });
    thead.append(headRow);
    table.append(thead);

    const tbody = document.createElement("tbody");
    rows.forEach((row, rowIndex) => {
      const tr = document.createElement("tr");
      const colCount = Math.max(headers.length, row.length);
      for (let colIndex = 0; colIndex < colCount; colIndex++) {
        const td = document.createElement("td");
        if (aligns[colIndex]) td.style.textAlign = aligns[colIndex];
        td.innerHTML = renderInlineCellHtml(row[colIndex] ?? "");
        td.addEventListener("mousedown", (event) => {
          event.preventDefault();
          event.stopPropagation();
          focusRange(view, this.lineOffsets[rowIndex + 2] ?? this.lineOffsets[0] ?? 0);
        });
        tr.append(td);
      }
      tbody.append(tr);
    });
    table.append(tbody);
    // Hydrate wikilink chips inside rendered table cells identically to body wikilinks.
    table.querySelectorAll<HTMLElement>("[data-wikilink]").forEach((chip) => {
      const target = chip.dataset.wikilink;
      if (!target) return;
      if (entryResolveSyncCache.has(target)) {
        const cached = entryResolveSyncCache.get(target);
        chip.classList.toggle("md-wikilink--missing", !cached);
        chip.classList.toggle("md-wikilink--resolved", !!cached);
      }
      void resolveWikiEntryCached(target).then((entry) => {
        if (!chip.isConnected) return;
        chip.classList.toggle("md-wikilink--missing", !entry);
        chip.classList.toggle("md-wikilink--resolved", !!entry);
      });
      chip.addEventListener("mousedown", (event) => {
        if (event.button !== 0 || (!event.ctrlKey && !event.metaKey)) return;
        event.preventDefault();
        event.stopPropagation();
        void resolveWikiEntryCached(target).then((entry) => {
          if (entry) openWikiEntry(entry.id, { title: entry.title, forceNew: true });
          else toast.info(i18n.t("wiki:vditor.wikilinkToast", { title: target }));
        });
      });
    });
    wrap.append(table);
    return wrap;
  }

  ignoreEvent(): boolean {
    return true;
  }
}
