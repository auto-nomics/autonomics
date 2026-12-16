import { useEffect, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { ExternalLink, FilePlus2, FileText } from "lucide-react";
import mermaid from "mermaid";
import { Badge } from "@/components/ui/badge";
import { HoverCard, HoverCardContent } from "@/components/ui/hover-card";
import { Sheet, SheetContent } from "@/components/ui/sheet";
import { escapeHtml } from "@/lib/markdown";
import { openContentLink } from "./external-links";
import { renderWikiMarkdown } from "./markdown";
import { findEntryByReference, formatTime } from "./wiki-api";
import { loadWikiImages } from "./wiki-images";
import { getWikiPreferences } from "./wiki-preferences";
import type { WikiEntry } from "./wiki-types";

const WIKILINK_SELECTOR = '[data-wikilink], a[href^="wiki://"], [data-link-href^="wiki://"]';
const MAX_PREVIEW_CHARS = 2200;
const ENTRY_CACHE_TTL_MS = 15_000;

type EntryState = { entry: WikiEntry | null } | { error: string };
type RenderedPreview = { html: string; truncated: boolean };

const renderedCache = new Map<string, RenderedPreview>();
const mermaidPreviewCache = new Map<string, string>();
let mermaidPreviewSeq = 0;
let mermaidPreviewTheme = "";

function rememberRendered(key: string, value: RenderedPreview) {
  if (renderedCache.size > 80) {
    const oldest = renderedCache.keys().next().value;
    if (oldest !== undefined) renderedCache.delete(oldest);
  }
  renderedCache.set(key, value);
}

async function renderMermaidSvg(source: string, dark: boolean): Promise<string> {
  const theme = dark ? "dark" : "default";
  const key = `${theme}\0${source}`;
  const cached = mermaidPreviewCache.get(key);
  if (cached) return cached;

  if (mermaidPreviewTheme !== theme) {
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      theme,
      fontFamily: "inherit",
    });
    mermaidPreviewTheme = theme;
  }

  const { svg } = await mermaid.render(`wiki-hover-mermaid-${++mermaidPreviewSeq}`, source);
  if (mermaidPreviewCache.size > 48) {
    const oldest = mermaidPreviewCache.keys().next().value;
    if (oldest !== undefined) mermaidPreviewCache.delete(oldest);
  }
  mermaidPreviewCache.set(key, svg);
  return svg;
}

function wikilinkTarget(element: HTMLElement): string | null {
  const fromData = element.dataset.wikilink?.trim();
  if (fromData) return fromData;
  const href = element.getAttribute("href") ?? element.dataset.linkHref;
  if (!href || !/^wiki:\/\//i.test(href)) return null;
  try {
    const raw = href.replace(/^wiki:\/\//i, "").split(/[?#]/)[0];
    return decodeURIComponent(raw).trim() || null;
  } catch {
    return null;
  }
}

/**
 * Prepare entry Markdown for compact hover preview:
 * - Strips a redundant leading `# <entry.title>` H1 (already shown in the card header).
 * - Replaces `wiki-demo` fences with a compact readable badge instead of raw UUID lines.
 * - Truncates only at block boundaries (never mid-code-fence, mid-math-block, or mid-table).
 */
export function preparePreviewMarkdown(
  content: string,
  title: string,
): { markdown: string; truncated: boolean } {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  let start = 0;
  while (start < lines.length && !lines[start].trim()) start++;

  // Drop duplicate leading H1 when it matches the entry title already shown in header.
  if (start < lines.length) {
    const h1 = /^#\s+(.+?)\s*#*$/.exec(lines[start].trim());
    if (h1 && h1[1].trim().toLowerCase() === title.trim().toLowerCase()) {
      start++;
      while (start < lines.length && !lines[start].trim()) start++;
    }
  }

  const blocks: string[] = [];
  let i = start;
  while (i < lines.length) {
    if (!lines[i].trim()) {
      i++;
      continue;
    }

    // Fenced code block (``` or ~~~)
    const fence = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(lines[i]);
    if (fence) {
      const ch = fence[1][0];
      const len = fence[1].length;
      const lang = fence[2].trim().split(/\s+/)[0]?.toLowerCase() ?? "";
      let end = i + 1;
      while (end < lines.length) {
        const close = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(lines[end]);
        if (close && close[1][0] === ch && close[1].length >= len) break;
        end++;
      }
      const bodyLines = lines.slice(i + 1, Math.min(end, lines.length));
      if (lang === "wiki-demo") {
        const titleLine = bodyLines.find((l) => /^\s*title\s+/i.test(l));
        const demoTitle = titleLine ? titleLine.replace(/^\s*title\s+/i, "").trim() : "交互演示";
        blocks.push(
          `<div class="wiki-hover-demo-badge"><span>wiki-demo</span><strong>${escapeHtml(demoTitle)}</strong></div>`,
        );
      } else {
        blocks.push(lines.slice(i, Math.min(end + 1, lines.length)).join("\n"));
      }
      i = end + 1;
      continue;
    }

    // Multi-line display math ($$ ... $$ or \[ ... \])
    const openDollar = /^ {0,3}\$\$[ \t]*$/.test(lines[i]);
    const openBracket = !openDollar && /^ {0,3}\\\[[ \t]*$/.test(lines[i]);
    if (openDollar || openBracket) {
      const closeRe = openDollar ? /^ {0,3}\$\$[ \t]*$/ : /^ {0,3}\\\][ \t]*$/;
      let end = i + 1;
      while (end < lines.length && !closeRe.test(lines[end])) end++;
      blocks.push(lines.slice(i, Math.min(end + 1, lines.length)).join("\n"));
      i = end + 1;
      continue;
    }

    // Regular paragraph / list / blockquote / table block until next blank line or fence/math
    let end = i + 1;
    while (end < lines.length) {
      const cur = lines[end];
      if (!cur.trim()) break;
      if (/^ {0,3}(`{3,}|~{3,})/.test(cur)) break;
      if (/^ {0,3}(?:\$\$|\\\[)[ \t]*$/.test(cur)) break;
      end++;
    }
    blocks.push(lines.slice(i, end).join("\n"));
    i = end;
  }

  let acc = "";
  let truncated = false;
  for (const block of blocks) {
    const candidate = acc ? `${acc}\n\n${block}` : block;
    if (acc && candidate.length > MAX_PREVIEW_CHARS) {
      truncated = true;
      break;
    }
    acc = candidate;
    if (acc.length >= MAX_PREVIEW_CHARS) {
      truncated = blocks.indexOf(block) < blocks.length - 1;
      break;
    }
  }

  return { markdown: acc, truncated };
}

function PreviewSkeleton() {
  return (
    <div role="status" aria-label="正在加载词条预览" className="space-y-2.5 px-3.5 py-3">
      <div className="h-4 w-2/3 animate-pulse rounded bg-muted" />
      <div className="space-y-1.5 border-t pt-2.5">
        <div className="h-3 w-full animate-pulse rounded bg-muted/80" />
        <div className="h-3 w-5/6 animate-pulse rounded bg-muted/80" />
        <div className="h-3 w-3/5 animate-pulse rounded bg-muted/70" />
      </div>
    </div>
  );
}

function WikilinkPreviewBody({
  target,
  hintMode,
  load,
  getCachedEntry,
  onOpen,
  onMissing,
}: {
  target: string;
  hintMode?: "read" | "editor";
  load: (ref: string) => Promise<WikiEntry | null>;
  getCachedEntry: (ref: string) => WikiEntry | null | undefined;
  onOpen: (entryId: string, newTab: boolean) => void;
  onMissing: (title: string) => void;
}) {
  const cachedEntry = getCachedEntry(target);
  const cachedKey = cachedEntry
    ? `${cachedEntry.id}:${cachedEntry.mtime}:${cachedEntry.content.length}`
    : null;
  const initialRendered = cachedKey ? renderedCache.get(cachedKey) : undefined;

  const [state, setState] = useState<EntryState | undefined>(() =>
    cachedEntry !== undefined && (cachedEntry === null || initialRendered !== undefined)
      ? { entry: cachedEntry }
      : undefined,
  );
  const [preview, setPreview] = useState<RenderedPreview>(() =>
    initialRendered ?? { html: "", truncated: false },
  );
  const bodyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let active = true;
    const snap = getCachedEntry(target);
    const snapKey = snap ? `${snap.id}:${snap.mtime}:${snap.content.length}` : null;
    const snapRendered = snapKey ? renderedCache.get(snapKey) : undefined;

    if (snap !== undefined && (snap === null || snapRendered !== undefined)) {
      setState({ entry: snap });
      setPreview(snapRendered ?? { html: "", truncated: false });
      return () => { active = false; };
    }

    setState(undefined);
    setPreview({ html: "", truncated: false });

    void load(target).then(
      async (entry) => {
        if (!active) return;
        if (!entry) {
          setPreview({ html: "", truncated: false });
          setState({ entry: null });
          return;
        }
        const key = `${entry.id}:${entry.mtime}:${entry.content.length}`;
        const hit = renderedCache.get(key);
        if (hit) {
          setPreview(hit);
          setState({ entry });
          return;
        }
        const { markdown, truncated } = preparePreviewMarkdown(entry.content, entry.title);
        const html = markdown ? await renderWikiMarkdown(markdown, entry.id) : "";
        if (!active) return;
        const result = { html, truncated };
        rememberRendered(key, result);
        setPreview(result);
        setState({ entry });
      },
      (error) => {
        if (active) setState({ error: error instanceof Error ? error.message : String(error) });
      },
    );
    return () => { active = false; };
  }, [target, load, getCachedEntry]);

  // Hydrate wiki attachment images (Web & Tauri desktop blob) + Mermaid SVGs + nested link clicks
  useEffect(() => {
    const body = bodyRef.current;
    if (!body || !preview.html) return;
    let cancelled = false;
    const releaseImages = loadWikiImages(body);

    // Render any ```mermaid code blocks inside the preview into crisp inline SVGs
    const dark = document.documentElement.classList.contains("dark");
    const codeShells = Array.from(body.querySelectorAll<HTMLElement>(".md-code"));
    for (const shell of codeShells) {
      const langLabel = shell.querySelector(".md-code-head span")?.textContent?.trim().toLowerCase();
      if (langLabel !== "mermaid") continue;
      const source = shell.querySelector("pre code")?.textContent?.trim() ?? "";
      if (!source) continue;
      void renderMermaidSvg(source, dark).then(
        (svg) => {
          if (cancelled || !shell.isConnected) return;
          const wrap = document.createElement("div");
          wrap.className = "wiki-hover-mermaid";
          wrap.innerHTML = svg;
          shell.replaceWith(wrap);
        },
        () => {
          // Keep source code block on diagram syntax error.
        },
      );
    }

    const onClick = (event: MouseEvent) => {
      const hit = event.target instanceof HTMLElement ? event.target : null;
      const nested = hit?.closest<HTMLElement>("[data-wikilink]");
      if (nested?.dataset.wikilink) {
        event.preventDefault();
        event.stopPropagation();
        const nestedTarget = nested.dataset.wikilink;
        const newTab = event.ctrlKey || event.metaKey || event.button === 1;
        void load(nestedTarget).then((found) => {
          if (cancelled) return;
          if (found) onOpen(found.id, newTab);
          else onMissing(nestedTarget);
        });
        return;
      }
      openContentLink(event);
    };

    body.addEventListener("click", onClick);
    return () => {
      cancelled = true;
      body.removeEventListener("click", onClick);
      releaseImages();
    };
  }, [preview.html, load, onOpen, onMissing]);

  if (!state) return <PreviewSkeleton />;

  if ("error" in state) {
    return (
      <p className="px-3.5 py-3 text-xs text-destructive">
        无法读取词条预览：{state.error}
      </p>
    );
  }

  const { entry } = state;
  if (!entry) {
    return (
      <div className="space-y-2 px-3.5 py-3 text-xs">
        <div className="flex items-center gap-1.5 font-medium text-foreground">
          <FilePlus2 className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate">{target}</span>
        </div>
        <p className="text-muted-foreground">该词条尚未创建。</p>
        <button
          type="button"
          className="inline-flex items-center gap-1 rounded-md border border-border bg-secondary px-2 py-1 text-[11px] font-medium text-foreground transition-colors hover:bg-accent"
          onClick={() => onMissing(target)}
        >
          创建词条
        </button>
      </div>
    );
  }

  return (
    <div className="flex max-h-[min(26rem,68vh)] flex-col">
      {/* Pinned Header */}
      <div className="shrink-0 space-y-1.5 border-b bg-popover px-3.5 py-2.5">
        <div className="flex items-start justify-between gap-2">
          <button
            type="button"
            className="flex min-w-0 items-center gap-1.5 text-left text-[13px] font-semibold leading-snug text-foreground transition-colors hover:text-primary"
            onClick={(event) => onOpen(entry.id, event.ctrlKey || event.metaKey)}
          >
            <FileText className="mt-0.5 size-3.5 shrink-0 text-primary" />
            <span className="truncate">{entry.title}</span>
          </button>
          <button
            type="button"
            aria-label={`在新标签页打开 ${entry.title}`}
            title="在新标签页打开"
            className="grid size-5 shrink-0 place-items-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            onClick={() => onOpen(entry.id, true)}
          >
            <ExternalLink className="size-3" />
          </button>
        </div>

        {(entry.tags.length > 0 || entry.alias.length > 0) && (
          <div className="flex flex-wrap items-center gap-1">
            {entry.tags.slice(0, 5).map((tag) => (
              <Badge key={tag} variant="secondary" className="px-1.5 py-0 text-[10px] font-normal">
                {tag}
              </Badge>
            ))}
            {entry.tags.length > 5 && (
              <span className="text-[10px] text-muted-foreground">+{entry.tags.length - 5}</span>
            )}
            {entry.alias.length > 0 && (
              <span className="truncate text-[10px] text-muted-foreground">
                {entry.tags.length > 0 ? "· " : ""}
                别名：{entry.alias.slice(0, 3).join("、")}
              </span>
            )}
          </div>
        )}
      </div>

      {/* Scrollable Rendered Body */}
      <div className="relative min-h-0 flex-1 overflow-y-auto px-3.5 py-2.5">
        {preview.html ? (
          <div
            ref={bodyRef}
            className="md wiki-hover-md break-words text-xs leading-relaxed text-foreground"
            // Rendered through the same DOMPurify-sanitized pipeline as reading-view.
            dangerouslySetInnerHTML={{ __html: preview.html }}
          />
        ) : (
          <p className="m-0 text-xs text-muted-foreground">暂无正文内容。</p>
        )}
        {preview.truncated && (
          <div className="wiki-hover-fade" aria-hidden="true" />
        )}
      </div>

      {/* Compact Footer */}
      <div className="flex shrink-0 items-center justify-between gap-2 border-t bg-muted/35 px-3.5 py-1.5 text-[10px] text-muted-foreground">
        <span className="truncate">
          {preview.truncated
            ? "已截断，点击标题查看全文"
            : entry.mtime
              ? `更新于 ${formatTime(entry.mtime)}`
              : ""}
        </span>
        <span className="shrink-0">
          {hintMode === "editor" ? "点击编辑 · Ctrl+点击打开" : "Ctrl+点击新标签页"}
        </span>
      </div>
    </div>
  );
}

export function attachWikilinkHoverCards(
  container: HTMLElement,
  options: {
    onOpenEntry: (entryId: string, newTab: boolean) => void;
    onMissingLink: (title: string) => void;
    hintMode?: "read" | "editor";
  },
): () => void {
  const lifetime = new AbortController();
  const listener = { signal: lifetime.signal };
  const entryCache = new Map<
    string,
    { promise: Promise<WikiEntry | null>; value?: WikiEntry | null; loadedAt: number }
  >();
  let root: Root | undefined;
  let anchor: HTMLElement | null = null;
  let popup: HTMLDivElement | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const getCachedEntry = (ref: string): WikiEntry | null | undefined => {
    const slot = entryCache.get(ref);
    if (!slot || Date.now() - slot.loadedAt > ENTRY_CACHE_TTL_MS) return undefined;
    return slot.value;
  };

  const load = (ref: string) => {
    const existing = entryCache.get(ref);
    if (existing && Date.now() - existing.loadedAt <= ENTRY_CACHE_TTL_MS) {
      return existing.promise;
    }
    const slot: { promise: Promise<WikiEntry | null>; value?: WikiEntry | null; loadedAt: number } = {
      promise: findEntryByReference(ref).then((found) => {
        slot.value = found;
        slot.loadedAt = Date.now();
        return found;
      }),
      loadedAt: Date.now(),
    };
    entryCache.set(ref, slot);
    return slot.promise;
  };

  const hide = () => {
    clearTimeout(timer);
    if (anchor) root?.render(null);
    anchor = null;
  };

  const closeLater = () => {
    clearTimeout(timer);
    timer = setTimeout(hide, 180);
  };

  const show = (link: HTMLElement, asSheet = false) => {
    clearTimeout(timer);
    if (!container.contains(link) || anchor === link) return;
    const target = wikilinkTarget(link);
    if (!target) return;
    anchor = link;
    root ??= createRoot(document.createElement("div"));
    const body = (
      <WikilinkPreviewBody
        target={target}
        hintMode={options.hintMode}
        load={load}
        getCachedEntry={getCachedEntry}
        onOpen={(entryId, newTab) => {
          hide();
          options.onOpenEntry(entryId, newTab);
        }}
        onMissing={(title) => {
          hide();
          options.onMissingLink(title);
        }}
      />
    );
    if (asSheet || window.innerWidth < 768) {
      root.render(
        <Sheet
          open
          onOpenChange={(open) => {
            if (!open) hide();
          }}
        >
          <SheetContent
            side="bottom"
            aria-label={`词条预览 ${target}`}
            className="max-h-[75dvh] overflow-y-auto p-0"
          >
            {body}
          </SheetContent>
        </Sheet>,
      );
      return;
    }
    root.render(
      <HoverCard
        open
        onOpenChange={(open, { reason }) => {
          if (open) return;
          if (reason === "escape-key" && popup?.contains(document.activeElement)) {
            link.focus({ preventScroll: true });
          }
          if (reason === "escape-key" || reason === "outside-press") hide();
        }}
      >
        <HoverCardContent
          ref={(element) => { popup = element; }}
          role="dialog"
          aria-label={`词条预览 ${target}`}
          tabIndex={-1}
          className="w-[26rem] max-w-[calc(100vw-20px)] overflow-hidden p-0 shadow-lg"
          positionerClassName="z-[181] data-[anchor-hidden]:invisible"
          anchor={link}
          side="top"
          sideOffset={8}
          alignOffset={0}
          positionMethod="fixed"
          onPointerEnter={() => clearTimeout(timer)}
          onPointerLeave={() => { if (!popup?.contains(document.activeElement)) closeLater(); }}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget) && event.relatedTarget !== anchor) {
              hide();
            }
          }}
        >
          {body}
        </HoverCardContent>
      </HoverCard>,
    );
  };

  const linkOf = (target: EventTarget | null) =>
    target instanceof Element ? target.closest<HTMLElement>(WIKILINK_SELECTOR) : null;
  const within = (element: HTMLElement | null, target: EventTarget | null) =>
    target instanceof Node && element?.contains(target);

  // Touch long-press alternative to hover preview: hold a wikilink for 420ms
  // to open its preview in a bottom sheet without navigating away.
  let longPressTimer: ReturnType<typeof setTimeout> | undefined;
  let longPressStart: { x: number; y: number } | null = null;
  let suppressNextClick = false;
  const cancelLongPress = () => {
    clearTimeout(longPressTimer);
    longPressTimer = undefined;
    longPressStart = null;
  };

  container.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "touch") return;
    if (!getWikiPreferences().wikilink_hover_preview) return;
    const link = linkOf(event.target);
    if (!link) return;
    cancelLongPress();
    longPressStart = { x: event.clientX, y: event.clientY };
    longPressTimer = setTimeout(() => {
      longPressTimer = undefined;
      longPressStart = null;
      suppressNextClick = true;
      show(link, true);
    }, 420);
  }, listener);

  container.addEventListener("pointermove", (event) => {
    if (!longPressStart) return;
    if (Math.hypot(event.clientX - longPressStart.x, event.clientY - longPressStart.y) > 10) {
      cancelLongPress();
    }
  }, listener);

  container.addEventListener("pointerup", cancelLongPress, listener);
  container.addEventListener("pointercancel", cancelLongPress, listener);

  container.addEventListener("pointerover", (event) => {
    if (!getWikiPreferences().wikilink_hover_preview) return;
    const link = linkOf(event.target);
    if (!link || within(link, event.relatedTarget) || event.pointerType === "touch") return;
    clearTimeout(timer);
    if (anchor !== link) timer = setTimeout(() => show(link), 160);
  }, listener);

  container.addEventListener("pointerout", (event) => {
    const link = linkOf(event.target);
    if (!link || within(link, event.relatedTarget)) return;
    if (anchor === link) {
      if (!within(popup, event.relatedTarget)) closeLater();
    } else {
      clearTimeout(timer);
    }
  }, listener);

  // Capture-phase mousedown ensures the hover card closes immediately when
  // clicking a CodeMirror wikilink widget (which stops propagation on mousedown).
  container.addEventListener("mousedown", (event) => {
    if (linkOf(event.target)) hide();
  }, { ...listener, capture: true });

  container.addEventListener("click", (event) => {
    if (suppressNextClick) {
      suppressNextClick = false;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (linkOf(event.target)) hide();
  }, { ...listener, capture: true });

  // Dismiss promptly when typing inside the editor so the card never obstructs input.
  container.addEventListener("keydown", () => {
    if (anchor) hide();
  }, { ...listener, capture: true });

  return () => {
    lifetime.abort();
    clearTimeout(timer);
    cancelLongPress();
    anchor = null;
    popup = null;
    entryCache.clear();
    const mounted = root;
    root = undefined;
    queueMicrotask(() => mounted?.unmount());
  };
}
