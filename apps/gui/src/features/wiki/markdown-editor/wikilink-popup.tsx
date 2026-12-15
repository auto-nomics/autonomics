import { useEffect, useState } from "react";
import { queryWikiSuggestions, type ActiveWikiLinkQuery, type WikiSuggestEntry } from "../wikilink-suggest";

export interface WikiLinkPopupState {
  query: ActiveWikiLinkQuery;
  left: number;
  top: number;
  above?: boolean;
}

export function WikiLinkPopup({
  state,
  onSelect,
  onClose,
  onActiveChange,
}: {
  state: WikiLinkPopupState | null;
  onSelect: (title: string) => void;
  onClose: () => void;
  onActiveChange?: (open: boolean) => void;
}) {
  const [items, setItems] = useState<WikiSuggestEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  const queryText = state?.query.query ?? null;

  useEffect(() => {
    if (queryText === null) {
      setItems([]);
      setLoading(false);
      setActiveIndex(0);
      return;
    }
    setActiveIndex(0);
    return queryWikiSuggestions(queryText, (nextItems, isLoading) => {
      setItems(nextItems);
      setLoading(isLoading);
      setActiveIndex((cur) => (nextItems.length === 0 ? 0 : Math.min(cur, nextItems.length - 1)));
    });
  }, [queryText]);

  const visible = state !== null && (items.length > 0 || loading);

  useEffect(() => {
    onActiveChange?.(visible);
  }, [visible, onActiveChange]);

  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (event: KeyboardEvent) => {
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
        const chosen = items[activeIndex];
        if (chosen) onSelect(chosen.title);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [visible, items, activeIndex, onSelect, onClose]);

  if (!visible || !state) return null;

  return (
    <div
      data-wiki-hint=""
      role="listbox"
      className="wiki-editor-hint"
      style={{
        left: `${state.left}px`,
        top: `${state.top}px`,
        transform: state.above ? "translateY(-100%)" : undefined,
      }}
    >
      {items.length > 0 ? (
        items.map((item, idx) => (
          <button
            key={item.id}
            type="button"
            role="option"
            aria-selected={idx === activeIndex}
            className={`wiki-editor-hint-item${idx === activeIndex ? " is-active" : ""}`}
            onMouseDown={(event) => event.preventDefault()}
            onMouseEnter={() => setActiveIndex(idx)}
            onClick={() => onSelect(item.title)}
          >
            <span className="truncate">{item.title}</span>
          </button>
        ))
      ) : (
        <div className="px-2.5 py-1 text-xs text-muted-foreground" data-wiki-hint-loading="">
          …
        </div>
      )}
    </div>
  );
}
