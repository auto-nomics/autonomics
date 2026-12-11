/**
 * SiYuan-style 阅读模式: the fully rendered document with live wikilinks
 * (resolved against the wiki — missing targets become one-click create
 * prompts), copy-able code blocks, and the 阅读/编辑 view switch that
 * SiYuan exposes per document.
 */
import { useWikiImages } from "./wiki-images";
import { BookOpen, SquarePen, Trash2 } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { extractWikiTargets, useWikiMarkdown } from "./markdown";
import { WikiVisualBlocks } from "./demo-blocks";
import { attachCitationHoverCards } from "./citation-hover-card";
import { attachWikilinkHoverCards } from "./wikilink-hover-card";
import { WikiTaskAnnotations } from "./task-board";
import { WikiPlanSurface, isPlanEntry } from "./plan-entry";
import { attachSelectionSend } from "./selection-send";
import { useContextBasket } from "@/features/context/context-basket";
import { openContentLink } from "./external-links";
import { findEntryByReference, formatTime } from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

export type WikiMode = "read" | "edit";

/** SiYuan-style per-document view switch (阅读模式 / 编辑模式). */
export function ModeSwitch({
  mode,
  onChange,
}: {
  mode: WikiMode;
  onChange: (mode: WikiMode) => void;
}) {
  const { t } = useTranslation("wiki");
  const item = (active: boolean) =>
    `flex items-center gap-1 rounded px-2 py-1 text-xs transition-colors ${
      active ? "bg-accent text-accent-foreground" : "text-muted-foreground hover:text-foreground"
    }`;
  return (
    <span className="inline-flex items-center rounded-md border p-0.5" role="group" aria-label={t("reading.modeAria")}>
      <button
        type="button"
        className={item(mode === "read")}
        aria-pressed={mode === "read"}
        title={t("reading.readMode")}
        onClick={() => onChange("read")}
      >
        <BookOpen className="h-3.5 w-3.5" /> <span className="hidden md:inline">{t("reading.read")}</span>
      </button>
      <button
        type="button"
        className={item(mode === "edit")}
        aria-pressed={mode === "edit"}
        title={t("reading.editMode")}
        onClick={() => onChange("edit")}
      >
        <SquarePen className="h-3.5 w-3.5" /> <span className="hidden md:inline">{t("reading.edit")}</span>
      </button>
    </span>
  );
}

export function ReadingView({
  entry,
  navigation,
  footer,
  onModeChange,
  onDelete,
  onOpenEntry,
  onMissingLink,
  onOpenTaskBoard,
}: {
  entry: WikiEntry;
  navigation?: ReactNode;
  footer?: ReactNode;
  onModeChange: (mode: WikiMode) => void;
  onDelete: () => void;
  /** newTab: Ctrl/Cmd+点击或中键 → 在新标签页打开(浏览器习惯)。 */
  onOpenEntry: (id: string, newTab: boolean) => void;
  /** `kind` is the kind to offer when creating the missing entry. */
  onMissingLink: (target: string, kind?: string) => void;
  onOpenTaskBoard?: () => void;
}) {
  const [taskAnchor, setTaskAnchor] = useState("");
  const containerRef = useRef<HTMLDivElement>(null);
  const { t } = useTranslation("wiki");
  // Comark renders async — DOM passes below key on the rendered HTML so
  // they re-run after the markup lands, not before it exists.
  const html = useWikiMarkdown(entry.content, entry.id);
  const imagePreview = useWikiImages(containerRef, html, true);
  const [linkExists, setLinkExists] = useState<Record<string, boolean>>({});
  const basket = useContextBasket();

  // Resolve every wikilink target once per content revision; the DOM pass
  // below paints missing ones as create prompts (SiYuan's broken-link look).
  useEffect(() => {
    let cancelled = false;
    const targets = extractWikiTargets(entry.content);
    setLinkExists({});
    void Promise.all(
      targets.map(async (target) => {
        try {
          const found = await findEntryByReference(target);
          return [target, Boolean(found)] as const;
        } catch {
          return [target, false] as const;
        }
      }),
    ).then((pairs) => {
      if (!cancelled) setLinkExists(Object.fromEntries(pairs));
    });
    return () => {
      cancelled = true;
    };
  }, [entry.id, entry.content]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    container.querySelectorAll<HTMLElement>("[data-wikilink]").forEach((node) => {
      const known = linkExists[node.dataset.wikilink ?? ""];
      node.classList.toggle("md-wikilink--missing", known === false);
      node.classList.toggle("md-wikilink--resolved", known === true);
    });
  }, [linkExists, html]);

  // Code copy buttons and wikilinks are delegated from the rendered body.
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const open = (hit: HTMLElement | null, event: MouseEvent) => {
      const link = hit?.closest<HTMLElement>("[data-wikilink]");
      if (!link) return;
      const target = link.dataset.wikilink;
      if (!target) return;
      const newTab = event.ctrlKey || event.metaKey || event.button === 1;
      void (async () => {
        try {
          const found = await findEntryByReference(target);
          if (found) onOpenEntry(found.id, newTab);
          else onMissingLink(target);
        } catch (error) {
          toast.error((error as Error).message);
        }
      })();
    };
    const onClick = (event: MouseEvent) => {
      const hit = event.target instanceof HTMLElement ? event.target : null;
      const copyButton = hit?.closest("[data-copy-code]");
      if (copyButton instanceof HTMLElement) {
        const code = copyButton.closest(".md-code")?.querySelector("pre");
        if (code) {
          void navigator.clipboard.writeText(code.textContent ?? "");
          copyButton.textContent = t("reading.copied");
          window.setTimeout(() => {
            copyButton.textContent = t("reading.copy");
          }, 1400);
        }
        return;
      }
      openContentLink(event);
      open(hit, event);
    };
    // 中键触发 auxclick(浏览器的"在新标签页打开")。
    const onAuxClick = (event: MouseEvent) => {
      if (event.button !== 1) return;
      // bib:// / wiki:// 链接中键同样在应用内打开(浏览器自身无法导航)。
      if (!(event.target instanceof Element) || !event.target.closest("[data-wikilink]")) {
        openContentLink(event);
        return;
      }
      event.preventDefault();
      const hit = event.target instanceof HTMLElement ? event.target : null;
      open(hit, event);
    };
    container.addEventListener("click", onClick);
    container.addEventListener("auxclick", onAuxClick);
    return () => {
      container.removeEventListener("click", onClick);
      container.removeEventListener("auxclick", onAuxClick);
    };
  }, [onOpenEntry, onMissingLink]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachCitationHoverCards(container);
  }, [html]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachWikilinkHoverCards(container, { onOpenEntry, onMissingLink });
  }, [html, onOpenEntry, onMissingLink]);

  // Selecting a passage offers "发送到 Agent": it joins the context basket
  // and is attached to the active agent's next message.
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachSelectionSend(container, entry, basket, onOpenTaskBoard ? setTaskAnchor : undefined);
  }, [html, entry.id, entry.title, entry.mtime, basket, onOpenTaskBoard]);

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="shrink-0 border-b px-2 py-1.5">
        <div className="flex items-start justify-between gap-2">
          <div className="flex min-w-0 items-start gap-1">{navigation}<h1 className="min-w-0 break-words text-[15px] leading-6 font-semibold">{entry.title}</h1></div>
          <span className="flex shrink-0 items-center gap-1">
            <ModeSwitch mode="read" onChange={onModeChange} />
            <Button size="icon-sm" variant="ghost" title={t("reading.moveToRecycle")} onClick={() => void onDelete()}>
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          </span>
        </div>
      </div>
      <ScrollArea className="min-h-0 flex-1" contentClassName="pl-0.5 pr-3 py-2">
        {/* Obsidian-style properties block at the top of the content body,
            inside the same max-width column as the note itself. */}
        <div className="wiki-properties mx-auto mb-4 max-w-3xl text-xs">
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">tags</span>
            <span className="flex flex-wrap items-center gap-1">
              {entry.tags.length
                ? entry.tags.map((tag) => (
                    <Badge key={tag} variant="secondary" className="px-1 py-0 text-[10px]">{tag}</Badge>
                  ))
                : "—"}
            </span>
          </div>
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">aliases</span>
            <span className="flex flex-wrap items-center gap-1">
              {entry.alias.length
                ? entry.alias.map((name) => (
                    <Badge key={name} variant="outline" className="px-1 py-0 text-[10px]">{name}</Badge>
                  ))
                : "—"}
            </span>
          </div>
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">created</span>
            <span className="text-muted-foreground">{formatTime(entry.ctime)}</span>
          </div>
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">modified</span>
            <span className="text-muted-foreground">{formatTime(entry.mtime)}</span>
          </div>
        </div>
        {/* Wikilinks/`<a data-wikilink>` survive DOMPurify (data attrs
            allowed) — clicks are routed by the delegated handler above. */}
        <div
          ref={containerRef}
          className="md wiki-md mx-auto max-w-3xl break-words text-sm"
          dangerouslySetInnerHTML={{ __html: html }}
        />
        <WikiVisualBlocks root={containerRef} />
        {imagePreview}
        {onOpenTaskBoard && <div className="mx-auto my-4 max-w-3xl">
          {isPlanEntry(entry)
            ? <WikiPlanSurface key={entry.id} entry={entry} onOpenEntry={id => onOpenEntry(id, false)} onMissingLink={onMissingLink} />
            : <WikiTaskAnnotations key={entry.id} entry={entry} anchor={taskAnchor} onAnchor={setTaskAnchor} onOpenBoard={onOpenTaskBoard} />}
        </div>}
        {footer}
      </ScrollArea>
    </div>
  );
}
