import { useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { defaultFilter } from "cmdk";
import { ChevronRight, ChevronsDownUp, ChevronsUpDown, Cpu, Layers } from "lucide-react";
import type { AgentModelInfo, ModelGroup, ModelRow } from "@/types";
import {
  Command,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { cn } from "@/lib/utils";

type ProviderGroup = {
  provider: string;
  models: ModelRow[];
  totalCount: number;
  hasActive: boolean;
};

export type ModelPickerProps = {
  modelCatalog: ModelRow[];
  modelGroups: ModelGroup[];
  modelInfo?: AgentModelInfo | null;
  currentModelSpec: string | null;
  error: string | null;
  autoFocus?: boolean;
  /** Group catalog rows under collapsible provider headers (internal agents).
   *  Set false for flat external model lists such as ACP sessions. */
  groupByProvider?: boolean;
  onSelect: (spec: string) => void;
  onClose: () => void;
};

/** Multi-token substring match (order-independent) with cmdk fuzzy fallback. */
function matchesQuery(candidate: string, query: string): boolean {
  const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return true;
  const normalized = candidate.toLowerCase();
  if (tokens.every((token) => normalized.includes(token))) return true;
  return defaultFilter(candidate, query) > 0;
}

export function ModelPicker({
  modelCatalog,
  modelGroups,
  modelInfo,
  currentModelSpec,
  error,
  autoFocus = true,
  groupByProvider = true,
  onSelect,
  onClose,
}: ModelPickerProps) {
  const { t } = useTranslation("agent");
  const idPrefix = useId();
  const [search, setSearch] = useState("");
  const [manualExpanded, setManualExpanded] = useState<Set<string> | null>(null);
  const [searchCollapsed, setSearchCollapsed] = useState<Set<string>>(() => new Set());

  const trimmedSearch = search.trim();
  const isSearching = trimmedSearch.length > 0;
  const groupsLabel = t("modelPicker.groupsLabel");

  const allProviderGroups = useMemo<ProviderGroup[]>(() => {
    const grouped = new Map<string, ModelRow[]>();
    for (const model of modelCatalog) {
      const list = grouped.get(model.provider_name);
      if (list) list.push(model);
      else grouped.set(model.provider_name, [model]);
    }
    return Array.from(grouped.entries()).map(([provider, models]) => ({
      provider,
      models,
      totalCount: models.length,
      hasActive: models.some((m) => `${m.provider_name}:${m.model_name}` === currentModelSpec),
    }));
  }, [modelCatalog, currentModelSpec]);

  const defaultExpanded = useMemo(() => {
    if (allProviderGroups.length <= 1) {
      return new Set(allProviderGroups.map((group) => group.provider));
    }
    const active = allProviderGroups.find((group) => group.hasActive);
    return new Set([active ? active.provider : allProviderGroups[0].provider]);
  }, [allProviderGroups]);

  const expandedProviders = manualExpanded ?? defaultExpanded;

  const visibleModelGroups = useMemo(() => {
    if (!isSearching) return modelGroups;
    return modelGroups.filter((group) =>
      matchesQuery(`${groupsLabel} ${group.name}`, trimmedSearch),
    );
  }, [groupsLabel, isSearching, modelGroups, trimmedSearch]);

  const visibleProviderGroups = useMemo<ProviderGroup[]>(() => {
    if (!isSearching) return allProviderGroups;
    return allProviderGroups
      .map((group) => {
        const models = group.models.filter((model) =>
          matchesQuery(`${model.model_name} ${model.provider_name}`, trimmedSearch),
        );
        return { ...group, models };
      })
      .filter((group) => group.models.length > 0);
  }, [allProviderGroups, isSearching, trimmedSearch]);

  const visibleFlatModels = useMemo(() => {
    if (!isSearching) return modelCatalog;
    return modelCatalog.filter((model) =>
      matchesQuery(`${model.model_name} ${model.provider_name}`, trimmedSearch),
    );
  }, [isSearching, modelCatalog, trimmedSearch]);

  const initialSelectedValue = useMemo(() => {
    const activeGroup = modelGroups.find((group) => group.name === modelInfo?.group);
    if (activeGroup) return `group:${activeGroup.id}`;
    if (
      currentModelSpec &&
      modelCatalog.some((model) => `${model.provider_name}:${model.model_name}` === currentModelSpec)
    ) {
      return currentModelSpec;
    }
    return undefined;
  }, [currentModelSpec, modelCatalog, modelGroups, modelInfo?.group]);

  const allExpanded =
    allProviderGroups.length > 0 &&
    allProviderGroups.every((group) => expandedProviders.has(group.provider));
  const showToggleAll = groupByProvider && allProviderGroups.length > 1 && !isSearching;

  const toggleProvider = (provider: string) => {
    if (isSearching) {
      setSearchCollapsed((prev) => {
        const next = new Set(prev);
        if (next.has(provider)) next.delete(provider);
        else next.add(provider);
        return next;
      });
      return;
    }
    setManualExpanded((prev) => {
      const next = new Set(prev ?? defaultExpanded);
      if (next.has(provider)) next.delete(provider);
      else next.add(provider);
      return next;
    });
  };

  const toggleAllProviders = () => {
    setManualExpanded(
      allExpanded ? new Set() : new Set(allProviderGroups.map((group) => group.provider)),
    );
  };

  const catalogEmpty = !modelCatalog.length && !modelGroups.length;
  const hasVisibleModels = groupByProvider
    ? visibleProviderGroups.length > 0
    : visibleFlatModels.length > 0;
  const hasMatches = visibleModelGroups.length > 0 || hasVisibleModels;

  return (
    <Command
      loop
      shouldFilter={false}
      defaultValue={initialSelectedValue}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="flex h-10 items-center gap-1.5 border-b px-2 md:h-9 md:px-1.5">
        <Cpu className="size-3.5 shrink-0 text-muted-foreground" />
        <div className="min-w-0 flex-1 [&>div]:p-0">
          <CommandInput
            autoFocus={autoFocus}
            value={search}
            onValueChange={(next) => {
              setSearch(next);
              if (searchCollapsed.size > 0) setSearchCollapsed(new Set());
            }}
            placeholder={t("modelPicker.placeholder")}
          />
        </div>
        {showToggleAll && (
          <button
            type="button"
            data-provider-toggle-all=""
            onMouseDown={(event) => event.preventDefault()}
            onClick={toggleAllProviders}
            aria-label={allExpanded ? t("modelPicker.collapseAll") : t("modelPicker.expandAll")}
            title={allExpanded ? t("modelPicker.collapseAll") : t("modelPicker.expandAll")}
            className="flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring md:size-6"
          >
            {allExpanded ? (
              <ChevronsDownUp className="size-3.5" />
            ) : (
              <ChevronsUpDown className="size-3.5" />
            )}
          </button>
        )}
      </div>
      <CommandList className="max-h-[55dvh] md:max-h-72">
        {error ? (
          <div className="p-4 text-xs text-destructive">
            {t("modelPicker.loadFailed", { error })}
          </div>
        ) : catalogEmpty ? (
          <div className="p-4 text-center text-sm text-muted-foreground">
            {t("modelPicker.empty")}
          </div>
        ) : !hasMatches ? (
          <div className="p-4 text-center text-sm text-muted-foreground">
            {t("modelPicker.noMatches")}
          </div>
        ) : (
          <>
            {visibleModelGroups.length > 0 && (
              <CommandGroup heading={groupsLabel}>
                {visibleModelGroups.map((group) => {
                  const spec = `group:${group.id}`;
                  const active = group.name === modelInfo?.group;
                  return (
                    <CommandItem
                      key={spec}
                      value={spec}
                      data-checked={active ? "true" : undefined}
                      data-model-option={spec}
                      className="py-2.5 md:py-1.5"
                      onSelect={() => {
                        onClose();
                        if (!active) onSelect(spec);
                      }}
                    >
                      <Layers className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="min-w-0 flex-1 truncate">{group.name}</span>
                      <span className="shrink-0 pl-2 text-xs text-muted-foreground">
                        {t("modelGroup.groupMembers", { count: group.members.length })}
                      </span>
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}
            {visibleModelGroups.length > 0 && hasVisibleModels && (
              <div className="mx-1 my-1 h-px bg-border" role="separator" />
            )}
            {groupByProvider ? (
              <div className="p-1">
                {visibleProviderGroups.map((group, index) => {
                  const expanded = isSearching
                    ? !searchCollapsed.has(group.provider)
                    : expandedProviders.has(group.provider);
                  const panelId = `${idPrefix}-provider-${index}`;
                  const countLabel =
                    isSearching && group.models.length < group.totalCount
                      ? t("modelPicker.filteredCount", {
                          matched: group.models.length,
                          total: group.totalCount,
                        })
                      : t("modelPicker.modelCount", { count: group.models.length });
                  return (
                    <div
                      key={group.provider}
                      data-provider-group={group.provider}
                      data-expanded={expanded ? "true" : "false"}
                      className="py-0.5 first:pt-0 last:pb-0"
                    >
                      <button
                        type="button"
                        data-provider-group-toggle={group.provider}
                        aria-expanded={expanded}
                        aria-controls={panelId}
                        onMouseDown={(event) => event.preventDefault()}
                        onClick={() => toggleProvider(group.provider)}
                        className={cn(
                          "flex w-full items-center gap-1.5 rounded-md px-2 py-2 text-left text-xs font-medium transition-colors hover:bg-muted/60 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring md:py-1.5",
                          group.hasActive
                            ? "text-foreground"
                            : "text-muted-foreground hover:text-foreground",
                        )}
                      >
                        <ChevronRight
                          className={cn(
                            "size-3.5 shrink-0 text-muted-foreground transition-transform duration-150",
                            expanded && "rotate-90",
                          )}
                        />
                        <span className="min-w-0 flex-1 truncate">{group.provider}</span>
                        {group.hasActive && (
                          <span
                            data-provider-active-indicator=""
                            className="size-1.5 shrink-0 rounded-full bg-primary"
                            aria-hidden="true"
                          />
                        )}
                        <span className="shrink-0 pl-1 text-[11px] font-normal tabular-nums text-muted-foreground">
                          {countLabel}
                        </span>
                      </button>
                      {expanded && (
                        <div
                          id={panelId}
                          role="group"
                          aria-label={group.provider}
                          className="mt-0.5 ml-3 border-l border-border/60 pl-1.5"
                        >
                          {group.models.map((model) => {
                            const spec = `${model.provider_name}:${model.model_name}`;
                            const active = spec === currentModelSpec;
                            return (
                              <CommandItem
                                key={spec}
                                value={spec}
                                data-model-option={spec}
                                data-checked={active ? "true" : undefined}
                                className="py-2.5 md:py-1.5"
                                onSelect={() => {
                                  onClose();
                                  if (!active) onSelect(spec);
                                }}
                              >
                                <span className="min-w-0 flex-1 truncate">{model.model_name}</span>
                              </CommandItem>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            ) : (
              <CommandGroup>
                {visibleFlatModels.map((model) => {
                  const spec = `${model.provider_name}:${model.model_name}`;
                  const active = spec === currentModelSpec;
                  return (
                    <CommandItem
                      key={spec}
                      value={spec}
                      data-model-option={spec}
                      data-checked={active ? "true" : undefined}
                      className="py-2.5 md:py-1.5"
                      onSelect={() => {
                        onClose();
                        if (!active) onSelect(spec);
                      }}
                    >
                      <span className="min-w-0 flex-1 truncate">{model.model_name}</span>
                      <span className="shrink-0 pl-2 text-xs text-muted-foreground">
                        {model.provider_name}
                      </span>
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}
          </>
        )}
      </CommandList>
    </Command>
  );
}
