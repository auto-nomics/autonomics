/**
 * Obsidian-style settings layout primitives:
 * - Left navigation sidebar with live search input and grouped categories
 *   (collapses to a compact header + pill strip on narrow viewports).
 * - Right scrolling content pane built from section headings and rounded
 *   grouped setting cards with two-column rows (label + description on the
 *   left, interactive control on the right).
 */
import { useCallback, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { ArrowRight, Search, X } from "lucide-react";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";

export type SettingsNavItem = {
  id: string;
  label: string;
  icon: ReactNode;
  keywords?: string;
};

export type SettingsNavGroup = {
  id: string;
  title: string;
  items: SettingsNavItem[];
};

export type SettingsSearchEntry = {
  id: string;
  tab: string;
  tabLabel: string;
  sectionLabel: string;
  title: string;
  description?: string;
  keywords?: string;
  targetId?: string;
  providerName?: string;
};

export function SettingsShell({
  groups,
  activeTab,
  onSelectTab,
  query,
  onQueryChange,
  searchPlaceholder,
  searchClearLabel,
  searchEmptyLabel,
  navLabel,
  viewportLabel,
  viewportRef,
  wide = false,
  children,
}: {
  groups: SettingsNavGroup[];
  activeTab: string;
  onSelectTab: (id: string) => void;
  query: string;
  onQueryChange: (value: string) => void;
  searchPlaceholder: string;
  searchClearLabel: string;
  searchEmptyLabel: string;
  navLabel: string;
  viewportLabel: string;
  viewportRef?: React.RefObject<HTMLDivElement | null>;
  wide?: boolean;
  children: ReactNode;
}) {
  const [containerWidth, setContainerWidth] = useState<number>(() =>
    typeof window !== "undefined" ? window.innerWidth : 1024,
  );
  const shellRef = useRef<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    const element = shellRef.current;
    if (!element) return;
    const initial = element.getBoundingClientRect().width;
    if (initial > 0) setContainerWidth(initial);
    const observer = new ResizeObserver(([entry]) => {
      const next = entry?.contentRect.width ?? 0;
      if (next > 0) setContainerWidth(next);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const desktop = containerWidth >= 768;
  const tabRefs = useRef<Map<string, HTMLButtonElement>>(new Map());

  const needle = query.trim().toLowerCase();
  const visibleGroups = groups
    .map((group) => ({
      ...group,
      items: group.items.filter((item) => {
        if (!needle) return true;
        return (
          item.label.toLowerCase().includes(needle) ||
          group.title.toLowerCase().includes(needle) ||
          (item.keywords ?? "").toLowerCase().includes(needle)
        );
      }),
    }))
    .filter((group) => group.items.length > 0);

  const flatItems = visibleGroups.flatMap((group) => group.items);

  const handleTabKeyDown = useCallback(
    (event: KeyboardEvent<HTMLButtonElement>, currentId: string) => {
      if (!flatItems.length) return;
      const index = flatItems.findIndex((item) => item.id === currentId);
      if (index < 0) return;
      const nextKey = desktop ? "ArrowDown" : "ArrowRight";
      const prevKey = desktop ? "ArrowUp" : "ArrowLeft";
      let targetIndex = -1;
      if (event.key === nextKey) targetIndex = (index + 1) % flatItems.length;
      else if (event.key === prevKey) targetIndex = (index - 1 + flatItems.length) % flatItems.length;
      else if (event.key === "Home") targetIndex = 0;
      else if (event.key === "End") targetIndex = flatItems.length - 1;
      if (targetIndex < 0) return;
      event.preventDefault();
      const target = flatItems[targetIndex];
      onSelectTab(target.id);
      tabRefs.current.get(target.id)?.focus();
    },
    [desktop, flatItems, onSelectTab],
  );

  const searchInput = (
    <div className="relative">
      <Search
        aria-hidden="true"
        className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"
      />
      <input
        type="search"
        value={query}
        onChange={(event) => onQueryChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape" && query) {
            event.preventDefault();
            onQueryChange("");
          }
        }}
        placeholder={searchPlaceholder}
        aria-label={searchPlaceholder}
        enterKeyHint="search"
        data-settings-search=""
        className="h-9 w-full rounded-lg border border-input bg-background pl-8 pr-8 text-sm text-foreground outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/40 [&::-webkit-search-cancel-button]:hidden"
      />
      {query && (
        <button
          type="button"
          aria-label={searchClearLabel}
          onClick={() => onQueryChange("")}
          className="absolute right-1.5 top-1/2 grid size-6 -translate-y-1/2 place-items-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
        >
          <X className="size-3.5" />
        </button>
      )}
    </div>
  );

  const registerTabRef = (id: string) => (node: HTMLButtonElement | null) => {
    if (node) tabRefs.current.set(id, node);
    else tabRefs.current.delete(id);
  };

  const tabClassName = (active: boolean) =>
    cn(
      "flex items-center gap-2.5 rounded-md text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
      active ? "bg-accent font-medium text-foreground" : "text-foreground/75 hover:bg-accent/60 hover:text-foreground",
    );

  return (
    <div
      ref={shellRef}
      data-settings-shell=""
      className={cn(
        "flex min-h-0 flex-1 overflow-hidden bg-muted/30 dark:bg-background",
        desktop ? "flex-row" : "flex-col",
      )}
    >
      {desktop ? (
        <aside className="flex w-60 shrink-0 flex-col border-r border-border/70 bg-sidebar/55 dark:bg-background">
          <div className="tab-header grid content-center px-3">{searchInput}</div>
          <ScrollArea className="min-h-0 flex-1" viewportLabel={navLabel}>
            <div
              role="tablist"
              aria-label={navLabel}
              aria-orientation="vertical"
              className="flex flex-col px-2.5 pb-6"
            >
              {visibleGroups.length === 0 ? (
                <p className="px-3 py-4 text-xs text-muted-foreground">{searchEmptyLabel}</p>
              ) : (
                visibleGroups.map((group) => (
                  <div key={group.id} className="mt-4 first:mt-1">
                    <div className="px-3 pb-1.5 text-xs font-medium text-muted-foreground select-none">
                      {group.title}
                    </div>
                    <div className="flex flex-col gap-0.5">
                      {group.items.map((item) => {
                        const selected = item.id === activeTab;
                        const active = !needle && selected;
                        return (
                          <button
                            key={item.id}
                            ref={registerTabRef(item.id)}
                            type="button"
                            role="tab"
                            id={`settings-tab-${item.id}`}
                            aria-selected={selected}
                            aria-controls={`settings-panel-${item.id}`}
                            tabIndex={selected ? 0 : -1}
                            data-settings-tab={item.id}
                            data-settings-nav={item.id}
                            onClick={() => onSelectTab(item.id)}
                            onKeyDown={(event) => handleTabKeyDown(event, item.id)}
                            className={cn(tabClassName(active), "w-full px-3 py-1.5 text-[13.5px] leading-5")}
                          >
                            <span
                              aria-hidden="true"
                              className={cn(
                                "shrink-0 [&_svg]:size-4",
                                active ? "text-foreground" : "text-muted-foreground",
                              )}
                            >
                              {item.icon}
                            </span>
                            <span className="truncate">{item.label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                ))
              )}
            </div>
          </ScrollArea>
        </aside>
      ) : (
        <div className="flex shrink-0 flex-col border-b border-border/70 bg-sidebar/55 px-3 dark:bg-background">
          <div className="tab-header grid content-center">{searchInput}</div>
          <div
            role="tablist"
            aria-label={navLabel}
            aria-orientation="horizontal"
            className="flex items-center gap-1 overflow-x-auto pb-0.5 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
          >
            {flatItems.map((item) => {
              const selected = item.id === activeTab;
              const active = !needle && selected;
              return (
                <button
                  key={item.id}
                  ref={registerTabRef(item.id)}
                  type="button"
                  role="tab"
                  id={`settings-tab-${item.id}`}
                  aria-selected={selected}
                  aria-controls={`settings-panel-${item.id}`}
                  tabIndex={selected ? 0 : -1}
                  data-settings-tab={item.id}
                  data-settings-nav={item.id}
                  onClick={() => onSelectTab(item.id)}
                  onKeyDown={(event) => handleTabKeyDown(event, item.id)}
                  className={cn(tabClassName(active), "min-h-9 shrink-0 px-3 py-1.5 text-xs")}
                >
                  <span
                    aria-hidden="true"
                    className={cn(
                      "shrink-0 [&_svg]:size-3.5",
                      active ? "text-foreground" : "text-muted-foreground",
                    )}
                  >
                    {item.icon}
                  </span>
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      <ScrollArea
        className="min-h-0 flex-1"
        viewportRef={viewportRef}
        viewportLabel={viewportLabel}
      >
        <div
          role="tabpanel"
          id={`settings-panel-${activeTab}`}
          aria-labelledby={`settings-tab-${activeTab}`}
          className={cn(
            "mx-auto flex w-full flex-col gap-6 px-4 py-6 pb-14 sm:px-8 sm:py-8",
            wide ? "max-w-[960px]" : "max-w-[780px]",
          )}
        >
          {children}
        </div>
      </ScrollArea>
    </div>
  );
}

/** A heading (and optional description / action) above a card or content block. */
export function SettingsSection({
  id,
  heading,
  description,
  action,
  children,
  className,
}: {
  id?: string;
  heading?: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section data-settings-section={id} className={cn("space-y-2.5", className)}>
      {(heading || description || action) && (
        <div className="flex flex-wrap items-end justify-between gap-2 px-1">
          <div className="min-w-0">
            {heading && (
              <h2 className="text-[15px] font-semibold tracking-tight text-foreground">
                {heading}
              </h2>
            )}
            {description && (
              <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                {description}
              </p>
            )}
          </div>
          {action && <div className="shrink-0">{action}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

/** Rounded card grouping related setting rows with subtle hairline dividers. */
export function SettingsCard({
  children,
  className,
  divided = true,
}: {
  children: ReactNode;
  className?: string;
  divided?: boolean;
}) {
  return (
    <div
      data-slot="settings-card"
      className={cn(
        "overflow-hidden rounded-xl border border-border/70 bg-card text-card-foreground shadow-[0_1px_2px_rgb(0_0_0/0.04)] dark:shadow-none",
        divided && "divide-y divide-border/60",
        className,
      )}
    >
      {children}
    </div>
  );
}

/** Setting row: title + description on the left, control(s) on the right. */
export function SettingsRow({
  id,
  title,
  badge,
  description,
  children,
  highlighted = false,
  align = "center",
  inlineOnMobile = false,
  className,
  controlClassName,
}: {
  id?: string;
  title: ReactNode;
  badge?: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  highlighted?: boolean;
  align?: "center" | "start";
  inlineOnMobile?: boolean;
  className?: string;
  controlClassName?: string;
}) {
  return (
    <div
      data-setting-id={id}
      className={cn(
        "flex gap-3 px-4 py-3.5 transition-colors sm:flex-row sm:justify-between sm:gap-6 sm:px-5 sm:py-4",
        inlineOnMobile ? "flex-row items-center justify-between gap-4" : "flex-col",
        align === "center" ? "sm:items-center" : "sm:items-start",
        highlighted && "bg-primary/8",
        className,
      )}
    >
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <div className="text-sm font-medium leading-snug text-foreground">{title}</div>
          {badge}
        </div>
        {description && (
          <div className="mt-1 text-xs leading-relaxed text-muted-foreground">
            {description}
          </div>
        )}
      </div>
      {children && (
        <div className={cn("flex shrink-0 flex-wrap items-center gap-2", !inlineOnMobile && "w-full sm:w-auto", controlClassName)}>
          {children}
        </div>
      )}
    </div>
  );
}

export function SettingsCardFooter({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-wrap items-center justify-end gap-2 bg-muted/25 px-4 py-3 sm:px-5 dark:bg-background/30",
        className,
      )}
    >
      {children}
    </div>
  );
}

export function SettingsEmptyRow({ children }: { children: ReactNode }) {
  return <div className="px-5 py-4 text-sm text-muted-foreground">{children}</div>;
}

/** Search results shown in the content pane while the search box has a query. */
export function SettingsSearchResults({
  query,
  entries,
  onSelectEntry,
  title,
  emptyTitle,
  emptyHint,
}: {
  query: string;
  entries: SettingsSearchEntry[];
  onSelectEntry: (entry: SettingsSearchEntry) => void;
  title: string;
  emptyTitle: string;
  emptyHint: string;
}) {
  const grouped = new Map<string, { label: string; items: SettingsSearchEntry[] }>();
  for (const entry of entries) {
    const existing = grouped.get(entry.tab);
    if (existing) existing.items.push(entry);
    else grouped.set(entry.tab, { label: entry.tabLabel, items: [entry] });
  }

  return (
    <div className="space-y-6" data-settings-search-results="">
      <div className="px-1">
        <h2 className="text-[15px] font-semibold tracking-tight text-foreground">{title}</h2>
        <p className="mt-0.5 text-xs text-muted-foreground">“{query.trim()}”</p>
      </div>
      {entries.length === 0 ? (
        <SettingsCard>
          <div className="px-5 py-8 text-center">
            <p className="text-sm font-medium text-foreground">{emptyTitle}</p>
            <p className="mt-1 text-xs text-muted-foreground">{emptyHint}</p>
          </div>
        </SettingsCard>
      ) : (
        Array.from(grouped.entries()).map(([tab, group]) => (
          <SettingsSection key={tab} heading={group.label}>
            <SettingsCard>
              {group.items.map((entry) => (
                <button
                  key={entry.id}
                  type="button"
                  onClick={() => onSelectEntry(entry)}
                  className="group flex w-full items-center justify-between gap-4 px-5 py-3.5 text-left transition-colors hover:bg-accent/50 focus-visible:bg-accent/50 focus-visible:outline-none"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5 text-sm font-medium text-foreground">
                      <span>{entry.title}</span>
                      {entry.sectionLabel && entry.sectionLabel !== entry.title && (
                        <span className="text-xs font-normal text-muted-foreground">
                          · {entry.sectionLabel}
                        </span>
                      )}
                    </div>
                    {entry.description && (
                      <p className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">
                        {entry.description}
                      </p>
                    )}
                  </div>
                  <ArrowRight
                    aria-hidden="true"
                    className="size-4 shrink-0 text-muted-foreground transition-transform group-hover:translate-x-0.5 group-hover:text-foreground"
                  />
                </button>
              ))}
            </SettingsCard>
          </SettingsSection>
        ))
      )}
    </div>
  );
}
