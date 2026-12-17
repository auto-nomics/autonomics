import { WidgetType, type EditorView } from "@codemirror/view";
import { toast } from "sonner";
import i18n from "@/i18n";
import { findEntryByReference } from "../wiki-api";
import { openWikiEntry, subscribeWikiRevision } from "../wiki-state";
import type { WikiEntry } from "../wiki-types";

// ── Shared caches for zero-flicker wikilink widget updates ────────────

export const entryResolveCache = new Map<string, Promise<WikiEntry | null>>();
export const entryResolveSyncCache = new Map<string, WikiEntry | null>();

subscribeWikiRevision(() => {
  entryResolveCache.clear();
  entryResolveSyncCache.clear();
});

export function resolveWikiEntryCached(target: string): Promise<WikiEntry | null> {
  let pending = entryResolveCache.get(target);
  if (!pending) {
    pending = findEntryByReference(target)
      .catch(() => null)
      .then((entry) => {
        entryResolveSyncCache.set(target, entry);
        return entry;
      });
    entryResolveCache.set(target, pending);
    // Refresh after a short TTL so external wiki edits resolve cleanly.
    window.setTimeout(() => {
      if (entryResolveCache.get(target) === pending) {
        entryResolveCache.delete(target);
        entryResolveSyncCache.delete(target);
      }
    }, 30_000);
  }
  return pending;
}

export function focusEditorPos(view: EditorView, pos: number) {
  const clamped = Math.max(0, Math.min(pos, view.state.doc.length));
  view.dispatch({
    selection: { anchor: clamped },
    scrollIntoView: true,
  });
  view.focus();
}

// ── Wikilink Atomic Chip Widget ───────────────────────────────────────

export class WikiLinkWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly target: string,
    readonly display: string,
    readonly from: number,
    readonly to: number,
    readonly revision = 0,
  ) {
    super();
  }

  eq(other: WikiLinkWidget): boolean {
    return (
      this.source === other.source &&
      this.target === other.target &&
      this.display === other.display &&
      this.from === other.from &&
      this.to === other.to &&
      this.revision === other.revision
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
      focusEditorPos(view, Math.max(this.from, this.to - 2));
    });

    return span;
  }

  ignoreEvent(): boolean {
    return true;
  }
}
