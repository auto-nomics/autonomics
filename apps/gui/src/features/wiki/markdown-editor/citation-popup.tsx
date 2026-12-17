import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { searchLibraryForCitation, type CitationSuggestion } from "@/features/bibliography";
import type { EditorPopupAnchor } from "./editor-popup-anchor";

const SEARCH_DEBOUNCE_MS = 120;

/**
 * Literature suggestions for a `[@` citation being typed. With no text typed
 * it lists the newest records; otherwise it searches the library metadata.
 * Stale replies are dropped and their requests aborted, so fast typing does
 * not queue on the library.
 */
export function CitationPopup({
  anchor,
  query,
  onSelect,
  onClose,
  onActiveChange,
}: {
  anchor: EditorPopupAnchor | null;
  query: string;
  onSelect: (citekey: string) => void;
  onClose: () => void;
  onActiveChange?: (open: boolean) => void;
}) {
  const { t } = useTranslation("wiki");
  const [items, setItems] = useState<CitationSuggestion[]>([]);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  useEffect(() => {
    let cancelled = false;
    const controller = new AbortController();
    // Drop the previous query's rows at once: Enter must not insert a record
    // that was suggested for other text.
    setItems([]);
    setLoading(true);
    setFailed(false);
    setActiveIndex(0);
    const timer = window.setTimeout(() => {
      searchLibraryForCitation(query, controller.signal).then(
        (next) => {
          if (cancelled) return;
          setItems(next);
          setLoading(false);
        },
        () => {
          if (cancelled) return;
          setItems([]);
          setFailed(true);
          setLoading(false);
        },
      );
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [query]);

  // A failed lookup shows nothing: an empty popup would only cover the text.
  const visible = anchor !== null && !failed && (loading || items.length > 0);
  const activeItem = items[activeIndex];

  useEffect(() => {
    onActiveChange?.(visible);
  }, [visible, onActiveChange]);

  // The key handler is bound once and reads the latest render through a ref.
  // Binding it in an effect would leave a frame between the rows appearing
  // and the handler being armed, in which Enter reaches the editor.
  const keyStateRef = useRef({ visible, items, activeItem, onSelect, onClose });
  keyStateRef.current = { visible, items, activeItem, onSelect, onClose };
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const { visible, items, activeItem, onSelect, onClose } = keyStateRef.current;
      if (!visible) return;
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        return;
      }
      if (!items.length) return;
      if (event.key === "ArrowDown") {
        event.preventDefault();
        event.stopPropagation();
        setActiveIndex((i) => (i + 1) % items.length);
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        event.stopPropagation();
        setActiveIndex((i) => (i - 1 + items.length) % items.length);
      } else if (event.key === "Enter" || event.key === "Tab") {
        event.preventDefault();
        event.stopPropagation();
        if (activeItem) onSelect(activeItem.citekey);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  if (!visible || !anchor) return null;

  return (
    <div
      data-wiki-citation-hint=""
      role="listbox"
      aria-label={t("citationSuggest.aria")}
      className="wiki-editor-hint wiki-editor-hint--citation"
      style={{
        left: `${anchor.left}px`,
        top: `${anchor.top}px`,
        transform: anchor.above ? "translateY(-100%)" : undefined,
      }}
    >
      {items.length > 0 ? (
        items.map((item, idx) => (
          <button
            key={item.citekey}
            type="button"
            role="option"
            aria-selected={idx === activeIndex}
            className={`wiki-editor-hint-item${idx === activeIndex ? " is-active" : ""}`}
            onMouseDown={(event) => event.preventDefault()}
            onMouseEnter={() => setActiveIndex(idx)}
            onClick={() => onSelect(item.citekey)}
          >
            <span className="wiki-editor-hint-main">
              <span className="truncate">{item.title}</span>
              {[item.authors, item.year].filter(Boolean).join(" · ") && (
                <span className="truncate text-muted-foreground">
                  {[item.authors, item.year].filter(Boolean).join(" · ")}
                </span>
              )}
            </span>
            <span className="wiki-editor-hint-key">@{item.citekey}</span>
          </button>
        ))
      ) : (
        <div className="px-2.5 py-1 text-xs text-muted-foreground" data-wiki-citation-hint-loading="">
          …
        </div>
      )}
    </div>
  );
}
