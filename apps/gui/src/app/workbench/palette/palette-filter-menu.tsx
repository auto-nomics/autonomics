/**
 * Orca-inspired Filter Popover & Active Filter Chips for the unified Ctrl+K
 * palette. Supports switching search scope (All / Tabs / Commands / Wiki / Agents /
 * Literature / ACP), adding/toggling Knowledge Base tag filters (AND semantics), and
 * widening the Literature search from metadata to full text and annotations.
 */

import {
  forwardRef,
  useCallback,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import {
  Bot,
  BookOpen,
  Check,
  Layers,
  Library,
  ListFilter,
  Plug,
  Plus,
  Tag,
  Terminal,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type { PaletteMode } from "../command-registry";
import { syncCommandPaletteGutterTarget } from "./palette-gutter";

export type PaletteFilterMenuHandle = {
  open: () => boolean;
};

type ScopeOption = {
  id: PaletteMode;
  labelKey: string;
  shortcut?: string;
  icon: typeof Layers;
};

const SCOPE_OPTIONS: readonly ScopeOption[] = [
  { id: "all", labelKey: "palette.scopes.all", icon: Layers },
  { id: "tabs", labelKey: "palette.scopes.tabs", shortcut: "@", icon: Layers },
  { id: "commands", labelKey: "palette.scopes.commands", shortcut: ">", icon: Terminal },
  { id: "wiki", labelKey: "palette.scopes.wiki", shortcut: "#", icon: BookOpen },
  { id: "agents", labelKey: "palette.scopes.agents", shortcut: "&", icon: Bot },
  { id: "literature", labelKey: "palette.scopes.literature", shortcut: "/", icon: Library },
  { id: "acp", labelKey: "palette.scopes.acp", shortcut: ":", icon: Plug },
];

export const PaletteFilterMenu = forwardRef<
  PaletteFilterMenuHandle,
  {
    scope: PaletteMode;
    selectedTags: string[];
    availableTags: string[];
    onScopeChange: (scope: PaletteMode) => void;
    onToggleTag: (tag: string) => void;
    onClearAll: () => void;
    onRequestInputFocus: () => void;
    portalContainer: HTMLElement | null;
    literatureFulltext: boolean;
    onLiteratureFulltextChange: (enabled: boolean) => void;
  }
>(function PaletteFilterMenu(
  {
    scope,
    selectedTags,
    availableTags,
    onScopeChange,
    onToggleTag,
    onClearAll,
    onRequestInputFocus,
    portalContainer,
    literatureFulltext,
    onLiteratureFulltextChange,
  },
  ref,
) {
  const { t } = useTranslation("workbench");
  const [open, setOpen] = useState(false);
  const [tagDraft, setTagDraft] = useState("");
  const tagInputRef = useRef<HTMLInputElement>(null);

  const selectionCount = (scope !== "all" ? 1 : 0) + selectedTags.length + (literatureFulltext ? 1 : 0);
  const active = selectionCount > 0;

  const handleOpenChange = useCallback(
    (next: boolean) => {
      setOpen(next);
      if (!next) {
        setTagDraft("");
        requestAnimationFrame(() => onRequestInputFocus());
      }
    },
    [onRequestInputFocus],
  );

  useImperativeHandle(
    ref,
    () => ({
      open: () => {
        setOpen(true);
        return true;
      },
    }),
    [],
  );

  const selectedSet = useMemo(
    () => new Set(selectedTags.map((tag) => tag.toLowerCase())),
    [selectedTags],
  );

  const filteredTags = useMemo(() => {
    const merged = new Map<string, string>();
    for (const tag of selectedTags) merged.set(tag.toLowerCase(), tag);
    for (const tag of availableTags) {
      if (!merged.has(tag.toLowerCase())) merged.set(tag.toLowerCase(), tag);
    }
    const needle = tagDraft.trim().toLowerCase();
    return Array.from(merged.values()).filter(
      (tag) => !needle || tag.toLowerCase().includes(needle),
    );
  }, [availableTags, selectedTags, tagDraft]);

  const trimmedDraft = tagDraft.trim();
  const canAddCustomTag =
    trimmedDraft.length > 0 &&
    !filteredTags.some((tag) => tag.toLowerCase() === trimmedDraft.toLowerCase());

  const commitDraftTag = () => {
    if (!trimmedDraft) return;
    const parts = trimmedDraft
      .split(",")
      .map((part) => part.trim())
      .filter(Boolean);
    for (const part of parts) {
      if (!selectedSet.has(part.toLowerCase())) {
        onToggleTag(part);
      }
    }
    setTagDraft("");
  };

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger
        render={
          <Button
            type="button"
            variant={active ? "secondary" : "outline"}
            size="xs"
            aria-label={t("palette.filter.trigger")}
            data-active={active ? "true" : undefined}
            className="ml-2 h-7 shrink-0 gap-1.5 rounded-md px-2 text-[11px]"
          />
        }
      >
        <ListFilter className="size-3.5" aria-hidden="true" />
        <span>{t("palette.filter.label")}</span>
        {active ? (
          <span className="rounded-full bg-primary/85 px-1.5 text-[10px] font-semibold tabular-nums text-primary-foreground">
            {selectionCount}
          </span>
        ) : null}
      </PopoverTrigger>
      <PopoverContent
        align="end"
        sideOffset={6}
        container={portalContainer}
        onKeyDown={(event) => {
          event.stopPropagation();
          if (event.key === "Escape") {
            event.preventDefault();
            handleOpenChange(false);
          }
        }}
        className="w-[290px] gap-0 p-0"
      >
        <div className="p-1.5">
          <div className="px-2 pt-1 pb-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground/75">
            {t("palette.filter.scopeHeading")}
          </div>
          <div className="space-y-0.5">
            {SCOPE_OPTIONS.map((option) => {
              const Icon = option.icon;
              const isSelected = scope === option.id;
              return (
                <button
                  key={option.id}
                  type="button"
                  onClick={() => onScopeChange(option.id)}
                  className={cn(
                    "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[12px] transition-colors hover:bg-accent",
                    isSelected && "bg-accent/75 font-medium text-foreground",
                  )}
                >
                  <Icon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate">{t(option.labelKey)}</span>
                  {option.shortcut ? (
                    <span className="rounded border border-border/60 bg-muted/50 px-1 font-mono text-[10px] text-muted-foreground">
                      {option.shortcut}
                    </span>
                  ) : null}
                  {isSelected ? (
                    <Check className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
                  ) : (
                    <span className="size-3.5 shrink-0" />
                  )}
                </button>
              );
            })}
          </div>
        </div>

        <div className="border-t border-border/60 px-3 py-1.5">
          <label className="flex cursor-pointer items-center gap-2 text-[12px]">
            <Switch
              size="sm"
              checked={literatureFulltext}
              onCheckedChange={onLiteratureFulltextChange}
              aria-label={t("palette.filter.fulltext")}
            />
            <span className="min-w-0 flex-1 truncate">{t("palette.filter.fulltext")}</span>
          </label>
        </div>

        <div className="border-t border-border/60 p-1.5">
          <div className="flex items-center justify-between px-2 pt-1 pb-1.5">
            <span className="text-[10px] font-semibold uppercase tracking-wider text-muted-foreground/75">
              {t("palette.filter.tagsHeading")}
            </span>
            {selectedTags.length > 0 ? (
              <span className="text-[10px] text-muted-foreground">
                {t("palette.filter.tagsAndHint")}
              </span>
            ) : null}
          </div>
          <div className="px-1 pb-1.5">
            <div className="relative flex items-center">
              <Tag
                className="pointer-events-none absolute left-2 size-3 text-muted-foreground/70"
                aria-hidden="true"
              />
              <Input
                ref={tagInputRef}
                value={tagDraft}
                onChange={(event) => setTagDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    commitDraftTag();
                  }
                }}
                placeholder={t("palette.filter.tagPlaceholder")}
                className="h-7 pl-6.5 pr-2 text-[12px]"
              />
            </div>
          </div>

          <div className="max-h-40 space-y-0.5 overflow-y-auto px-0.5">
            {canAddCustomTag ? (
              <button
                type="button"
                onClick={commitDraftTag}
                className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[12px] text-primary hover:bg-accent"
              >
                <Plus className="size-3.5 shrink-0" aria-hidden="true" />
                <span className="truncate">
                  {t("palette.filter.addTag", { tag: trimmedDraft })}
                </span>
              </button>
            ) : null}
            {filteredTags.length > 0 ? (
              filteredTags.map((tag) => {
                const checked = selectedSet.has(tag.toLowerCase());
                return (
                  <button
                    key={tag}
                    type="button"
                    onClick={() => onToggleTag(tag)}
                    className={cn(
                      "flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-[12px] transition-colors hover:bg-accent",
                      checked && "bg-accent/70 font-medium text-foreground",
                    )}
                  >
                    <Tag
                      className="size-3 shrink-0 text-muted-foreground/80"
                      aria-hidden="true"
                    />
                    <span className="min-w-0 flex-1 truncate">{tag}</span>
                    {checked ? (
                      <Check className="size-3.5 shrink-0 text-primary" aria-hidden="true" />
                    ) : null}
                  </button>
                );
              })
            ) : !canAddCustomTag ? (
              <div className="px-2 py-2 text-[11px] text-muted-foreground">
                {t("palette.filter.noTags")}
              </div>
            ) : null}
          </div>
        </div>

        {active ? (
          <div className="flex items-center justify-between border-t border-border/55 px-3 py-2">
            <span className="text-[11px] text-muted-foreground">
              {t("palette.filter.activeCount", { count: selectionCount })}
            </span>
            <button
              type="button"
              onClick={onClearAll}
              className="flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
            >
              <X className="size-3" aria-hidden="true" />
              {t("palette.filter.clearAll")}
            </button>
          </div>
        ) : null}
      </PopoverContent>
    </Popover>
  );
});

export function PaletteFilterChips({
  selectedTags,
  inlineTags,
  onRemoveTag,
  onClearTags,
}: {
  selectedTags: string[];
  inlineTags: string[];
  onRemoveTag: (tag: string) => void;
  onClearTags: () => void;
}) {
  const { t } = useTranslation("workbench");
  const allChips = useMemo(() => {
    const seen = new Set<string>();
    const items: Array<{ tag: string; removable: boolean }> = [];
    for (const tag of selectedTags) {
      seen.add(tag.toLowerCase());
      items.push({ tag, removable: true });
    }
    for (const tag of inlineTags) {
      if (!seen.has(tag.toLowerCase())) {
        seen.add(tag.toLowerCase());
        items.push({ tag, removable: false });
      }
    }
    return items;
  }, [selectedTags, inlineTags]);

  if (allChips.length === 0) return null;

  return (
    <div
      ref={syncCommandPaletteGutterTarget}
      data-slot="palette-filter-chips"
      className="flex flex-wrap items-center gap-1.5 pt-2 pl-3.5 pr-[calc(14px+var(--palette-scrollbar-gutter,0px))]"
    >
      <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground/80">
        <Tag className="size-3" aria-hidden="true" />
        <span>{t("palette.filter.tagsLabel")}</span>
      </span>
      {allChips.map(({ tag, removable }) => (
        <span
          key={tag}
          className="inline-flex items-center gap-1 rounded-md border border-border/65 bg-muted/55 px-1.5 py-0.5 text-[11px] font-medium text-foreground"
        >
          <span className="max-w-[160px] truncate">{tag}</span>
          {removable ? (
            <button
              type="button"
              tabIndex={-1}
              aria-label={t("palette.filter.removeTag", { tag })}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => onRemoveTag(tag)}
              className="rounded-sm text-muted-foreground hover:text-foreground"
            >
              <X className="size-3" aria-hidden="true" />
            </button>
          ) : null}
        </span>
      ))}
      {selectedTags.length > 1 ? (
        <button
          type="button"
          tabIndex={-1}
          onMouseDown={(event) => event.preventDefault()}
          onClick={onClearTags}
          className="ml-auto rounded-md px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
        >
          {t("palette.filter.clearAll")}
        </button>
      ) : null}
    </div>
  );
}
