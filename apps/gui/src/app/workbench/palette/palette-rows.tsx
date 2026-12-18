/**
 * Orca-inspired palette row components, match highlight renderer, shortcut
 * keycaps, section headers, loading skeleton, and footer key hints.
 */

import type React from "react";
import { useTranslation } from "react-i18next";
import {
  BookOpen,
  Bot,
  Clipboard,
  Compass,
  FilePlus2,
  FileText,
  FolderKanban,
  LayoutGrid,
  Library,
  MessagesSquare,
  NotebookText,
  Plug,
  Settings,
  Sparkles,
  Terminal,
  type LucideIcon,
} from "lucide-react";
import { CommandItem } from "@/components/ui/command";
import { cn } from "@/lib/utils";
import type { PaletteLiteratureResult } from "@/features/bibliography";
import type { EntrySummary } from "@/features/wiki/wiki-types";
import type { StoredAgent } from "@/types";
import type { WorkbenchCommand } from "../command-registry";
import type { MatchRange } from "./palette-match";

export function HighlightedText({
  text,
  matchRanges,
  highlightClassName = "rounded-[2px] bg-primary/15 text-foreground",
}: {
  text: string;
  matchRanges?: readonly MatchRange[] | null;
  highlightClassName?: string;
}) {
  const ranges = (matchRanges ?? []).filter(
    (range) => range.start < range.end && range.start < text.length,
  );
  if (ranges.length === 0) return <>{text}</>;

  const parts: React.ReactNode[] = [];
  let cursor = 0;
  for (const range of ranges) {
    const start = Math.max(cursor, range.start);
    const end = Math.min(text.length, Math.max(start, range.end));
    if (start > cursor) parts.push(text.slice(cursor, start));
    if (end > start) {
      parts.push(
        <span className={highlightClassName} key={`${start}-${end}`}>
          {text.slice(start, end)}
        </span>,
      );
      cursor = end;
    }
  }
  if (cursor < text.length) parts.push(text.slice(cursor));
  return <>{parts}</>;
}

/** Splits a display shortcut string like "Ctrl + Shift + P" into keycap tokens. */
export function parseShortcutKeys(shortcut: string, isMac: boolean): string[] {
  return shortcut
    .split("+")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => {
      const lower = part.toLowerCase();
      if (lower === "ctrl" || lower === "mod") return isMac ? "⌘" : "Ctrl";
      if (lower === "alt") return isMac ? "⌥" : "Alt";
      if (lower === "shift") return isMac ? "⇧" : "Shift";
      return part;
    });
}

export function ShortcutKeyCombo({
  keys,
  compact = false,
}: {
  keys: readonly string[];
  compact?: boolean;
}) {
  if (keys.length === 0) return null;
  return (
    <span className="inline-flex shrink-0 items-center gap-0.5">
      {keys.map((key, index) => (
        <kbd
          key={`${key}-${index}`}
          className={cn(
            "inline-flex items-center justify-center rounded-[4px] border border-border/65 bg-background/55 font-mono font-medium leading-none text-muted-foreground/90",
            compact
              ? "h-[17px] min-w-[16px] px-1 text-[9.5px]"
              : "h-[20px] min-w-[18px] px-1.5 text-[10px]",
          )}
        >
          {key}
        </kbd>
      ))}
    </span>
  );
}

export function FooterKey({ children }: { children: React.ReactNode }) {
  return (
    <span className="inline-flex h-[17px] min-w-[16px] items-center justify-center rounded-[4px] border border-border/60 bg-muted/45 px-[4px] font-medium text-[9.5px] leading-none text-foreground/85">
      {children}
    </span>
  );
}

export function PaletteSectionHeader({
  label,
  count,
}: {
  label: string;
  count?: number;
}) {
  return (
    <div
      data-slot="palette-section-header"
      className="mx-0.5 mt-2.5 mb-1 flex h-4 items-center justify-between gap-2 px-3 text-[11px] font-medium leading-4 uppercase tracking-wider text-muted-foreground/70 first:mt-0.5"
    >
      <span className="truncate">{label}</span>
      {count !== undefined ? (
        <span className="shrink-0 tabular-nums text-[10px] text-muted-foreground/60">
          {count}
        </span>
      ) : null}
    </div>
  );
}

export function PaletteEmptyState({
  title,
  subtitle,
}: {
  title: string;
  subtitle?: string;
}) {
  return (
    <div className="flex items-center justify-center px-5 py-9 text-center">
      <div>
        <p className="text-sm font-medium leading-5 text-muted-foreground">{title}</p>
        {subtitle ? (
          <p className="mt-1 text-xs text-muted-foreground/80">{subtitle}</p>
        ) : null}
      </div>
    </div>
  );
}

const SKELETON_ROWS = [
  { titlePct: 40, subPct: 18, pillPx: 76 },
  { titlePct: 52, subPct: 22, pillPx: 92 },
  { titlePct: 34, subPct: 16, pillPx: 68 },
  { titlePct: 46, subPct: 20, pillPx: 84 },
] as const;

export function PaletteLoadingSkeleton() {
  return (
    <div data-slot="palette-loading-skeleton" aria-hidden="true" className="py-1">
      {SKELETON_ROWS.map((row, index) => (
        <div
          key={index}
          className="mx-0.5 flex h-[40px] items-center gap-3 rounded-lg border border-transparent px-3"
        >
          <div className="palette-skeleton-bar size-4 shrink-0 rounded-full" />
          <div className="flex min-w-0 flex-1 items-center justify-between gap-3 overflow-hidden">
            <div className="flex min-w-0 flex-1 items-center gap-2.5 overflow-hidden">
              <div
                className="palette-skeleton-bar h-3 shrink-0 rounded-[4px]"
                style={{ width: `${row.titlePct}%` }}
              />
              <div
                className="palette-skeleton-bar hidden h-2.5 min-w-0 shrink rounded-[4px] opacity-65 sm:block"
                style={{ width: `${row.subPct}%` }}
              />
            </div>
            <div
              className="palette-skeleton-bar hidden h-4 shrink-0 rounded-[5px] sm:block"
              style={{ width: `${row.pillPx}px` }}
            />
          </div>
        </div>
      ))}
    </div>
  );
}

const CATEGORY_ICONS: Record<string, LucideIcon> = {
  view: LayoutGrid,
  go: Compass,
  agent: Bot,
  research: BookOpen,
  config: Settings,
  clipboard: Clipboard,
  editor: FileText,
};

function commandIcon(command: WorkbenchCommand): LucideIcon {
  if (command.icon) return command.icon;
  if (command.category && CATEGORY_ICONS[command.category]) {
    return CATEGORY_ICONS[command.category];
  }
  return Terminal;
}

export function formatRelativeAge(unixSeconds?: number | null): string {
  if (!unixSeconds) return "";
  const deltaSec = Math.max(0, Math.floor(Date.now() / 1000 - unixSeconds));
  if (deltaSec < 60) return "<1m";
  const mins = Math.floor(deltaSec / 60);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days}d`;
  return new Date(unixSeconds * 1000).toLocaleDateString();
}

export type PaletteTabItem = {
  id: string;
  editorId: string;
  groupId: string;
  kind: string;
  title: string;
  subtitle?: string;
  icon: LucideIcon;
  isCurrentTab: boolean;
  isSplit: boolean;
  titleRanges: MatchRange[];
  secondaryRanges: MatchRange[];
  run: () => void;
};

export function PaletteTabRow({
  item,
  digitShortcut,
  isMac,
  onSelect,
}: {
  item: PaletteTabItem;
  digitShortcut?: number;
  isMac: boolean;
  onSelect: () => void;
}) {
  const { t } = useTranslation("workbench");
  const Icon = item.icon;
  return (
    <CommandItem value={item.id} shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 items-center justify-center text-muted-foreground/85">
        <Icon className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <div className="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
          <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
            <HighlightedText text={item.title} matchRanges={item.titleRanges} />
          </span>
          {item.isCurrentTab ? (
            <span className="shrink-0 rounded-[6px] border border-border/60 bg-background/55 px-1.5 py-px text-[9.5px] font-medium leading-normal text-muted-foreground/90">
              {t("palette.badges.currentTab")}
            </span>
          ) : null}
          {item.isSplit ? (
            <span className="shrink-0 rounded-[6px] border border-border/60 bg-background/55 px-1.5 py-px text-[9.5px] font-medium leading-normal text-muted-foreground/90">
              {t("palette.badges.split")}
            </span>
          ) : null}
          {item.subtitle && item.subtitle !== item.title ? (
            <span className="hidden min-w-0 truncate font-mono text-[11px] text-muted-foreground/75 sm:inline">
              <HighlightedText text={item.subtitle} matchRanges={item.secondaryRanges} />
            </span>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {digitShortcut !== undefined ? (
            <ShortcutKeyCombo
              keys={[isMac ? "⌘" : "Ctrl", String(digitShortcut)]}
              compact
            />
          ) : null}
        </div>
      </div>
    </CommandItem>
  );
}

export type PaletteCommandItem = {
  id: string;
  command: WorkbenchCommand;
  categoryLabel: string | null;
  titleRanges: MatchRange[];
  secondaryRanges: MatchRange[];
};

export function PaletteCommandRow({
  item,
  isMac,
  onSelect,
}: {
  item: PaletteCommandItem;
  isMac: boolean;
  onSelect: () => void;
}) {
  const Icon = commandIcon(item.command);
  const shortcutKeys = item.command.shortcut
    ? parseShortcutKeys(item.command.shortcut, isMac)
    : [];

  return (
    <CommandItem value={item.id} shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 items-center justify-center text-muted-foreground/85">
        <Icon className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <div className="min-w-0 flex-1 overflow-hidden">
          <div className="flex min-w-0 items-center gap-2">
            <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
              <HighlightedText text={item.command.title} matchRanges={item.titleRanges} />
            </span>
            {item.categoryLabel ? (
              <span className="shrink-0 rounded-[6px] border border-border/60 bg-background/55 px-1.5 py-px text-[9.5px] font-medium leading-normal text-muted-foreground/90">
                <HighlightedText
                  text={item.categoryLabel}
                  matchRanges={item.secondaryRanges}
                />
              </span>
            ) : null}
          </div>
          {item.command.description ? (
            <div className="mt-0.5 truncate text-[12px] text-muted-foreground/85">
              {item.command.description}
            </div>
          ) : null}
        </div>
        {shortcutKeys.length > 0 ? <ShortcutKeyCombo keys={shortcutKeys} /> : null}
      </div>
    </CommandItem>
  );
}

export type PaletteWikiItem = {
  id: string;
  entry: EntrySummary;
  titleRanges: MatchRange[];
};

/** "Create entry「<query>」": offered in wiki scope so a search that finds
 *  nothing (or anything) can be turned into a new entry without retyping. */
export function PaletteCreateEntryRow({
  title,
  onSelect,
}: {
  title: string;
  onSelect: () => void;
}) {
  const { t } = useTranslation("workbench");
  return (
    <CommandItem value="wiki:create" shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 items-center justify-center text-muted-foreground/85">
        <FilePlus2 className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
          {t("palette.createEntry", { title })}
        </span>
        <span className="shrink-0 rounded-[6px] border border-border/60 bg-background/55 px-1.5 py-px text-[9.5px] font-medium leading-normal text-muted-foreground/90">
          {t("palette.badges.doesNotExist")}
        </span>
      </div>
    </CommandItem>
  );
}

export function PaletteWikiRow({
  item,
  onSelect,
}: {
  item: PaletteWikiItem;
  onSelect: () => void;
}) {
  const age = formatRelativeAge(item.entry.mtime);
  const tags = item.entry.tags ?? [];

  return (
    <CommandItem value={item.id} shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 items-center justify-center text-muted-foreground/85">
        <NotebookText className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <div className="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
          <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
            <HighlightedText text={item.entry.title} matchRanges={item.titleRanges} />
          </span>
          {age ? (
            <span className="shrink-0 text-[11px] font-medium tabular-nums text-muted-foreground/70">
              {age}
            </span>
          ) : null}
        </div>
        {tags.length > 0 ? (
          <div className="hidden shrink-0 items-center gap-1 sm:flex">
            {tags.slice(0, 3).map((tag) => (
              <span
                key={tag}
                className="max-w-[110px] truncate rounded-md border border-border/65 bg-muted/70 px-1.5 py-0.5 text-[10px] font-medium leading-none text-muted-foreground"
              >
                {tag}
              </span>
            ))}
            {tags.length > 3 ? (
              <span className="rounded-md border border-border/60 bg-background/50 px-1 py-0.5 text-[9.5px] text-muted-foreground">
                +{tags.length - 3}
              </span>
            ) : null}
          </div>
        ) : null}
      </div>
    </CommandItem>
  );
}

export type PaletteAgentItem = {
  id: string;
  agent: StoredAgent;
  titleRanges: MatchRange[];
};

/** A persisted agent identity (GET /storage/agents). Selecting resumes it
 *  (switch if live) and opens its chat tab. */
export function PaletteAgentRow({
  item,
  onSelect,
}: {
  item: PaletteAgentItem;
  onSelect: () => void;
}) {
  const { t } = useTranslation("workbench");
  return (
    <CommandItem value={item.id} shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 justify-center text-muted-foreground/85">
        <Bot className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <div className="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
          <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
            <HighlightedText text={item.agent.name} matchRanges={item.titleRanges} />
          </span>
          {item.agent.config_json.preferred_model ? (
            <span className="shrink-0 text-[11px] font-medium text-muted-foreground/70">
              {item.agent.config_json.preferred_model}
            </span>
          ) : null}
        </div>
        <span className="shrink-0 text-[11px] font-medium tabular-nums text-muted-foreground/70">
          {t("palette.badges.agent")}
        </span>
      </div>
    </CommandItem>
  );
}

export type PaletteAcpKind = "session" | "workspace" | "harness";

export type PaletteAcpItem = {
  id: string;
  kind: PaletteAcpKind;
  title: string;
  subtitle: string;
  titleRanges: MatchRange[];
  secondaryRanges: MatchRange[];
  run: () => void;
};

const ACP_KIND_ICONS: Record<PaletteAcpKind, LucideIcon> = {
  session: MessagesSquare,
  workspace: FolderKanban,
  harness: Plug,
};

/** One external ACP entity: a session, workspace, or harness config. */
export function PaletteAcpRow({
  item,
  onSelect,
}: {
  item: PaletteAcpItem;
  onSelect: () => void;
}) {
  const { t } = useTranslation("workbench");
  const Icon = ACP_KIND_ICONS[item.kind];
  const badgeKey =
    item.kind === "session"
      ? "palette.badges.acpSession"
      : item.kind === "workspace"
        ? "palette.badges.acpWorkspace"
        : "palette.badges.acpHarnes";
  return (
    <CommandItem value={item.id} shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 items-center justify-center text-muted-foreground/85">
        <Icon className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <div className="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
          <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
            <HighlightedText text={item.title} matchRanges={item.titleRanges} />
          </span>
          {item.subtitle ? (
            <span className="hidden min-w-0 truncate text-[11px] text-muted-foreground/75 sm:inline">
              <HighlightedText text={item.subtitle} matchRanges={item.secondaryRanges} />
            </span>
          ) : null}
        </div>
        <span className="shrink-0 rounded-[6px] border border-border/60 bg-background/55 px-1.5 py-px text-[9.5px] font-medium leading-normal text-muted-foreground/90">
          {t(badgeKey)}
        </span>
      </div>
    </CommandItem>
  );
}

export type PaletteLiteratureItem = {
  id: string;
  result: PaletteLiteratureResult;
  titleRanges: MatchRange[];
  snippetRanges: MatchRange[];
  /** False for the no-query list, where there is no match to explain. */
  showSnippet: boolean;
};

/** Author · year · journal, skipping whatever the record is missing. */
export function literatureSubtitle(result: PaletteLiteratureResult): string {
  const authors = result.article?.authors ?? [];
  const first = authors[0];
  const name = first?.last_name || first?.name || first?.fore_name;
  const parts = [
    name ? (authors.length > 1 ? `${name} et al.` : name) : "",
    result.article?.year ? String(result.article.year) : "",
    result.article?.journal ?? "",
  ];
  return parts.filter(Boolean).join(" · ");
}

/** One local library record. The snippet line only appears when the match came
 *  from somewhere other than the title, which is already shown. */
export function PaletteLiteratureRow({
  item,
  onSelect,
}: {
  item: PaletteLiteratureItem;
  onSelect: () => void;
}) {
  const { t } = useTranslation("workbench");
  const { hit } = item.result;
  const subtitle = literatureSubtitle(item.result);
  const showSnippet =
    item.showSnippet && Boolean(hit.matched_field) && hit.matched_field !== "title" && hit.snippet;

  return (
    <CommandItem value={item.id} shape="palette-row" onSelect={onSelect}>
      <div className="flex h-5 w-4 shrink-0 items-center justify-center text-muted-foreground/85">
        <Library className="size-3.5" aria-hidden="true" />
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-between gap-2.5 overflow-hidden">
        <div className="min-w-0 flex-1 overflow-hidden">
          <div className="flex min-w-0 items-center gap-2">
            <span className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
              <HighlightedText text={hit.title} matchRanges={item.titleRanges} />
            </span>
            {item.result.hasPdf ? (
              <span className="shrink-0 rounded-[6px] border border-border/60 bg-background/55 px-1.5 py-px text-[9.5px] font-medium leading-normal text-muted-foreground/90">
                {t("palette.badges.pdf")}
              </span>
            ) : null}
          </div>
          <div className="mt-0.5 truncate text-[12px] text-muted-foreground/85">
            {showSnippet ? (
              <>
                {subtitle ? <span className="mr-2">{subtitle}</span> : null}
                <span className="text-muted-foreground/70">
                  <HighlightedText text={hit.snippet} matchRanges={item.snippetRanges} />
                </span>
              </>
            ) : (
              subtitle
            )}
          </div>
        </div>
      </div>
    </CommandItem>
  );
}

export function PaletteSeeMoreRow({
  value,
  label,
  onSelect,
}: {
  value: string;
  label: string;
  onSelect: () => void;
}) {
  const { t } = useTranslation("workbench");
  return (
    <CommandItem
      value={value}
      shape="palette-row"
      onSelect={onSelect}
      className="mt-0.5 min-h-0 justify-between py-1.5 text-[12px] text-muted-foreground"
    >
      <span className="flex min-w-0 items-center gap-2 truncate">
        <Sparkles className="size-3 shrink-0 opacity-70" aria-hidden="true" />
        <span className="truncate">{label}</span>
      </span>
      <span className="h-5 shrink-0 rounded-md border border-input bg-background px-2 text-[11px] font-medium leading-5 text-foreground">
        {t("palette.seeMore")}
      </span>
    </CommandItem>
  );
}
