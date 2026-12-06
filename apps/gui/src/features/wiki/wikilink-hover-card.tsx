import { useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { Badge } from "@/components/ui/badge";
import { HoverCard, HoverCardContent } from "@/components/ui/hover-card";
import { renderWikiMarkdown } from "./markdown";
import { findEntryByReference } from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

const WIKILINK_SELECTOR = '[data-wikilink], a[href^="wiki://"]';
const MAX_PREVIEW_CHARS = 1800;

type EntryState = { entry: WikiEntry | null } | { error: string };

function wikilinkTarget(element: HTMLElement): string | null {
  const fromData = element.dataset.wikilink?.trim();
  if (fromData) return fromData;
  const href = element.getAttribute("href");
  if (!href || !/^wiki:\/\//i.test(href)) return null;
  try {
    const raw = href.replace(/^wiki:\/\//i, "").split(/[?#]/)[0];
    return decodeURIComponent(raw).trim() || null;
  } catch {
    return null;
  }
}

function previewMarkdown(content: string): string {
  const trimmed = content.trim();
  if (!trimmed) return "";
  if (trimmed.length <= MAX_PREVIEW_CHARS) return trimmed;
  return `${trimmed.slice(0, MAX_PREVIEW_CHARS).trimEnd()}\n\n…`;
}

function WikilinkPreviewBody({
  target,
  load,
  onOpen,
  onMissing,
}: {
  target: string;
  load: (ref: string) => Promise<WikiEntry | null>;
  onOpen: (entryId: string, newTab: boolean) => void;
  onMissing: (title: string) => void;
}) {
  const [state, setState] = useState<EntryState>();
  const [html, setHtml] = useState<string>("");

  useEffect(() => {
    let active = true;
    setState(undefined);
    setHtml("");
    void load(target).then(
      async (entry) => {
        if (!active) return;
        const rendered = entry ? await renderWikiMarkdown(previewMarkdown(entry.content), entry.id) : "";
        if (!active) return;
        setHtml(rendered);
        setState({ entry });
      },
      (error) => { if (active) setState({ error: error instanceof Error ? error.message : String(error) }); },
    );
    return () => { active = false; };
  }, [target, load]);

  if (!state) {
    return <p role="status" className="px-3 py-2.5 text-xs text-muted-foreground">正在加载词条预览…</p>;
  }
  if ("error" in state) {
    return <p className="px-3 py-2.5 text-xs text-destructive">无法读取词条预览：{state.error}</p>;
  }
  const { entry } = state;
  if (!entry) {
    return (
      <div className="space-y-1.5 px-3 py-2.5 text-xs">
        <p className="font-medium text-foreground">{target}</p>
        <p className="text-muted-foreground">该词条尚未创建。</p>
        <button
          type="button"
          className="text-primary hover:underline"
          onClick={() => onMissing(target)}
        >
          创建词条
        </button>
      </div>
    );
  }

  return (
    <div className="space-y-2 px-3 py-2.5">
      <div className="space-y-1">
        <button
          type="button"
          className="block text-left text-sm font-semibold leading-snug text-primary hover:underline"
          onClick={(event) => onOpen(entry.id, event.ctrlKey || event.metaKey)}
        >
          {entry.title}
        </button>
        {entry.tags.length > 0 && (
          <div className="flex flex-wrap items-center gap-1">
            {entry.tags.slice(0, 5).map((tag) => (
              <Badge key={tag} variant="secondary" className="px-1 py-0 text-[10px]">{tag}</Badge>
            ))}
          </div>
        )}
      </div>
      {html ? (
        <div
          className="md border-t pt-2 text-xs leading-relaxed text-muted-foreground [&>*:first-child]:mt-0 [&_h1]:text-sm [&_h2]:text-xs [&_h3]:text-xs"
          // Rendered through the same DOMPurify-sanitized pipeline as reading-view.
          dangerouslySetInnerHTML={{ __html: html }}
        />
      ) : (
        <p className="border-t pt-2 text-xs text-muted-foreground">暂无正文内容。</p>
      )}
    </div>
  );
}

export function attachWikilinkHoverCards(
  container: HTMLElement,
  options: {
    onOpenEntry: (entryId: string, newTab: boolean) => void;
    onMissingLink: (title: string) => void;
  },
): () => void {
  const lifetime = new AbortController();
  const listener = { signal: lifetime.signal };
  const cache = new Map<string, Promise<WikiEntry | null>>();
  let root: Root | undefined;
  let anchor: HTMLElement | null = null;
  let popup: HTMLDivElement | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const load = (ref: string) => {
    let pending = cache.get(ref);
    if (!pending) {
      pending = findEntryByReference(ref);
      cache.set(ref, pending);
    }
    return pending;
  };

  const hide = () => {
    clearTimeout(timer);
    if (anchor) root?.render(null);
    anchor = null;
  };

  const closeLater = () => {
    clearTimeout(timer);
    timer = setTimeout(hide, 200);
  };

  const show = (link: HTMLElement) => {
    clearTimeout(timer);
    if (!container.contains(link) || anchor === link) return;
    const target = wikilinkTarget(link);
    if (!target) return;
    anchor = link;
    root ??= createRoot(document.createElement("div"));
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
          className="max-h-[min(24rem,65vh)] w-96 max-w-[calc(100vw-16px)] overflow-auto p-0"
          positionerClassName="z-[181] data-[anchor-hidden]:invisible"
          anchor={link}
          side="top"
          sideOffset={6}
          alignOffset={0}
          positionMethod="fixed"
          onPointerEnter={() => clearTimeout(timer)}
          onPointerLeave={() => { if (!popup?.contains(document.activeElement)) closeLater(); }}
          onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget) && event.relatedTarget !== anchor) hide(); }}
        >
          <WikilinkPreviewBody
            target={target}
            load={load}
            onOpen={(entryId, newTab) => {
              hide();
              options.onOpenEntry(entryId, newTab);
            }}
            onMissing={(title) => {
              hide();
              options.onMissingLink(title);
            }}
          />
        </HoverCardContent>
      </HoverCard>,
    );
  };

  const linkOf = (target: EventTarget | null) =>
    target instanceof Element ? target.closest<HTMLElement>(WIKILINK_SELECTOR) : null;
  const within = (element: HTMLElement | null, target: EventTarget | null) =>
    target instanceof Node && element?.contains(target);

  container.addEventListener("pointerover", (event) => {
    const link = linkOf(event.target);
    if (!link || within(link, event.relatedTarget) || event.pointerType === "touch") return;
    clearTimeout(timer);
    if (anchor !== link) timer = setTimeout(() => show(link), 180);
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

  container.addEventListener("click", (event) => {
    if (linkOf(event.target)) hide();
  }, listener);

  return () => {
    lifetime.abort();
    clearTimeout(timer);
    anchor = null;
    popup = null;
    cache.clear();
    const mounted = root;
    root = undefined;
    queueMicrotask(() => mounted?.unmount());
  };
}
