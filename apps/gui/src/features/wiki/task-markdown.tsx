/**
 * Markdown renderer for wiki task annotations (results and rich notes).
 * Reuses the Comark wiki pipeline (`useWikiMarkdown`) with live wikilinks,
 * hover cards, citation cards, resource links, and copyable code blocks,
 * without `.wiki-md` heading gutters so it fits compactly inside cards.
 */
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { cn } from "cn";
import { attachCitationHoverCards } from "./citation-hover-card";
import { openContentLink } from "./external-links";
import { extractWikiTargets, useWikiMarkdown } from "./markdown";
import { findEntryByReference } from "./wiki-api";
import { attachWikilinkHoverCards } from "./wikilink-hover-card";

export function TaskMarkdown({
  content,
  entryId,
  onOpenEntry,
  onMissingLink,
  className,
}: {
  content: string;
  entryId?: string;
  onOpenEntry?: (id: string, newTab: boolean) => void;
  onMissingLink?: (target: string) => void;
  className?: string;
}) {
  const { t } = useTranslation("wiki");
  const containerRef = useRef<HTMLDivElement>(null);
  const html = useWikiMarkdown(content, entryId);
  const [linkExists, setLinkExists] = useState<Record<string, boolean>>({});

  useEffect(() => {
    const targets = extractWikiTargets(content);
    if (!targets.length) {
      setLinkExists({});
      return;
    }
    let cancelled = false;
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
  }, [content]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    container.querySelectorAll<HTMLElement>("[data-wikilink]").forEach((node) => {
      const known = linkExists[node.dataset.wikilink ?? ""];
      node.classList.toggle("md-wikilink--missing", known === false);
      node.classList.toggle("md-wikilink--resolved", known === true);
    });
  }, [linkExists, html]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const open = (hit: HTMLElement | null, event: MouseEvent) => {
      if (!onOpenEntry) return;
      const link = hit?.closest<HTMLElement>("[data-wikilink]");
      if (!link) return;
      const target = link.dataset.wikilink;
      if (!target) return;
      const newTab = event.ctrlKey || event.metaKey || event.button === 1;
      void (async () => {
        try {
          const found = await findEntryByReference(target);
          if (found) onOpenEntry(found.id, newTab);
          else if (onMissingLink) onMissingLink(target);
          else toast.info(`词条「${target}」尚未创建`);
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
    const onAuxClick = (event: MouseEvent) => {
      if (event.button !== 1) return;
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
  }, [onOpenEntry, onMissingLink, t]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    return attachCitationHoverCards(container);
  }, [html]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container || !onOpenEntry) return;
    return attachWikilinkHoverCards(container, {
      onOpenEntry,
      onMissingLink: onMissingLink ?? ((target) => toast.info(`词条「${target}」尚未创建`)),
    });
  }, [html, onOpenEntry, onMissingLink]);

  return (
    <div
      ref={containerRef}
      className={cn("md wiki-task-md break-words", className)}
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
