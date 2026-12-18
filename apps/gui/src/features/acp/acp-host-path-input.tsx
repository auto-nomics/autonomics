// Host directory path input with live shadcn Select-style autocompletion
// powered by `@base-ui/react/autocomplete`. Queries `/api/v1/acp/host-directories`
// for the parent directory of whatever the user is typing, caches recent
// listings for instant filtering, and supports keyboard navigation (`ArrowUp` /
// `ArrowDown` / `Tab` to drill down / `Enter` to select or submit).
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Autocomplete } from "@base-ui/react/autocomplete";
import { ChevronDown, Folder, Loader2, Lock } from "lucide-react";
import { cn } from "@/lib/utils";
import { fetchHostDirectory, type HostDirectory, type HostDirectoryEntry } from "@/lib/host-directory";

interface PathQueryParts {
  /** Directory to list via `/acp/host-directories`. */
  parentDir: string;
  /** Partial folder name being typed after the last `/`. */
  prefix: string;
  /** Include dotfolders automatically when the prefix starts with `.`. */
  includeHidden: boolean;
}

/** Splits a user-typed path into the directory to list and the prefix to match. */
function parsePathInput(raw: string, showHidden: boolean): PathQueryParts {
  const trimmed = raw.trim();
  if (!trimmed || trimmed === "~") {
    return { parentDir: "~", prefix: "", includeHidden: showHidden };
  }
  if (trimmed === "/") {
    return { parentDir: "/", prefix: "", includeHidden: showHidden };
  }
  if (trimmed.endsWith("/")) {
    const dir = trimmed.replace(/\/+$/, "") || "/";
    return { parentDir: dir, prefix: "", includeHidden: showHidden };
  }
  const slash = trimmed.lastIndexOf("/");
  if (slash === -1) {
    // Bare text without a leading slash: match against the home directory.
    return {
      parentDir: "~",
      prefix: trimmed,
      includeHidden: showHidden || trimmed.startsWith("."),
    };
  }
  const parentDir = slash === 0 ? "/" : trimmed.slice(0, slash);
  const prefix = trimmed.slice(slash + 1);
  return {
    parentDir,
    prefix,
    includeHidden: showHidden || prefix.startsWith("."),
  };
}

const CACHE_TTL_MS = 5000;
const MAX_SUGGESTIONS = 50;
const listingCache = new Map<string, { at: number; dir: HostDirectory }>();

async function fetchCachedHostDirectory(dir: string, hidden: boolean): Promise<HostDirectory> {
  const key = `${dir}|${hidden ? "1" : "0"}`;
  const hit = listingCache.get(key);
  if (hit && Date.now() - hit.at < CACHE_TTL_MS) {
    return hit.dir;
  }
  const result = await fetchHostDirectory(dir, hidden);
  listingCache.set(key, { at: Date.now(), dir: result });
  return result;
}

export interface AcpHostPathInputProps {
  value: string;
  onChange: (value: string) => void;
  /** Called when the user picks a folder from the completion dropdown. */
  onSelectPath?: (path: string) => void;
  /** Called when the user presses Enter with no suggestion selected. */
  onSubmit?: (value: string) => void;
  ariaLabel: string;
  placeholder?: string;
  disabled?: boolean;
  autoFocus?: boolean;
  showHidden?: boolean;
  className?: string;
  inputClassName?: string;
  testId?: string;
}

export function AcpHostPathInput(props: AcpHostPathInputProps) {
  const { t } = useTranslation("acp");
  const {
    value,
    onChange,
    onSelectPath,
    onSubmit,
    ariaLabel,
    placeholder,
    disabled = false,
    autoFocus = false,
    showHidden = false,
    className,
    inputClassName,
    testId,
  } = props;

  const [open, setOpen] = useState(false);
  const [focused, setFocused] = useState(false);
  const [loading, setLoading] = useState(false);
  const [listing, setListing] = useState<HostDirectory | null>(null);
  const [highlighted, setHighlighted] = useState<HostDirectoryEntry | null>(null);
  const requestSeqRef = useRef(0);

  const parsed = useMemo(() => parsePathInput(value, showHidden), [value, showHidden]);

  const loadParent = useCallback(async (parentDir: string, includeHidden: boolean) => {
    const seq = ++requestSeqRef.current;
    setLoading(true);
    try {
      const dir = await fetchCachedHostDirectory(parentDir, includeHidden);
      if (seq !== requestSeqRef.current) return;
      setListing(dir);
    } catch {
      if (seq !== requestSeqRef.current) return;
      setListing(null);
    } finally {
      if (seq === requestSeqRef.current) setLoading(false);
    }
  }, []);

  // Fetch directory entries whenever the dropdown is open or the input is focused.
  useEffect(() => {
    if (!open && !focused) return;
    const timer = window.setTimeout(() => {
      void loadParent(parsed.parentDir, parsed.includeHidden);
    }, 60);
    return () => window.clearTimeout(timer);
  }, [open, focused, parsed.parentDir, parsed.includeHidden, loadParent]);

  const suggestions = useMemo<HostDirectoryEntry[]>(() => {
    if (!listing) return [];
    const needle = parsed.prefix.toLowerCase();
    const matched = needle
      ? listing.entries.filter((entry) => entry.name.toLowerCase().includes(needle))
      : listing.entries;
    // Rank prefix matches ahead of mid-word matches, and readable ahead of locked.
    const sorted = [...matched].sort((a, b) => {
      if (a.readable !== b.readable) return a.readable ? -1 : 1;
      if (needle) {
        const aStarts = a.name.toLowerCase().startsWith(needle);
        const bStarts = b.name.toLowerCase().startsWith(needle);
        if (aStarts !== bStarts) return aStarts ? -1 : 1;
      }
      return a.name.localeCompare(b.name);
    });
    return sorted.slice(0, MAX_SUGGESTIONS);
  }, [listing, parsed.prefix]);

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Tab" && open && suggestions.length > 0) {
      const candidate = highlighted?.readable
        ? highlighted
        : suggestions.find((entry) => entry.readable);
      if (candidate) {
        event.preventDefault();
        const next = candidate.path.endsWith("/") ? candidate.path : `${candidate.path}/`;
        onChange(next);
        setOpen(true);
      }
      return;
    }

    if (event.key === "Enter") {
      if (open && highlighted?.readable) {
        event.preventDefault();
        onChange(highlighted.path);
        setOpen(false);
        onSelectPath?.(highlighted.path);
        return;
      }
      if (value.trim()) {
        setOpen(false);
        onSubmit?.(value.trim());
      }
    }
  };

  return (
    <div className={cn("relative min-w-0 flex-1", className)} data-testid={testId}>
      <Autocomplete.Root<HostDirectoryEntry>
        items={suggestions}
        filteredItems={suggestions}
        mode="none"
        autoHighlight
        open={open}
        onOpenChange={(nextOpen) => setOpen(nextOpen)}
        value={value}
        itemToStringValue={(item) => item.path}
        onItemHighlighted={(item) => setHighlighted(item ?? null)}
        onValueChange={(nextValue, details) => {
          onChange(nextValue);
          if (details.reason === "item-press") {
            setOpen(false);
            onSelectPath?.(nextValue);
          } else if (details.reason === "input-change") {
            setOpen(nextValue.trim().length > 0);
          }
        }}
        disabled={disabled}
      >
        <div className="relative flex w-full items-center">
          <Autocomplete.Input
            autoFocus={autoFocus}
            aria-label={ariaLabel}
            placeholder={placeholder}
            disabled={disabled}
            onFocus={() => setFocused(true)}
            onBlur={() => setFocused(false)}
            onKeyDown={handleKeyDown}
            className={cn(
              "h-8 w-full min-w-0 rounded-lg border border-input bg-transparent py-1 pr-7 pl-2.5 font-mono text-xs transition-colors outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:cursor-not-allowed disabled:bg-input/50 disabled:opacity-50 dark:bg-input/30 dark:disabled:bg-input/80",
              inputClassName,
            )}
          />
          <Autocomplete.Trigger
            aria-label={t("workspace.subfolders")}
            disabled={disabled}
            className="absolute right-1 inline-flex size-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
          >
            {loading && open ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <ChevronDown className={cn("size-3.5 transition-transform duration-150", open && "rotate-180")} />
            )}
          </Autocomplete.Trigger>
        </div>

        <Autocomplete.Portal>
          <Autocomplete.Positioner
            side="bottom"
            sideOffset={4}
            align="start"
            className="isolate z-[85]"
          >
            <Autocomplete.Popup
              data-slot="select-content"
              data-testid="acp-path-suggestions"
              className="relative isolate z-[85] max-h-60 w-(--anchor-width) min-w-52 origin-(--transform-origin) overflow-x-hidden overflow-y-auto rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10 duration-100 data-[side=bottom]:slide-in-from-top-2 data-[side=top]:slide-in-from-bottom-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"
            >
              {listing && (
                <div
                  data-slot="select-label"
                  className="flex items-center justify-between gap-2 border-b border-border/60 px-2 py-1 text-[11px] text-muted-foreground"
                >
                  <span className="min-w-0 truncate font-mono" title={listing.path}>
                    {listing.path}
                  </span>
                  <span className="shrink-0 text-[10px] opacity-75">Tab</span>
                </div>
              )}

              <Autocomplete.List className="py-0.5">
                {(entry: HostDirectoryEntry) => {
                  const needle = parsed.prefix.toLowerCase();
                  const idx = needle ? entry.name.toLowerCase().indexOf(needle) : -1;
                  return (
                    <Autocomplete.Item
                      key={entry.path}
                      value={entry}
                      disabled={!entry.readable}
                      data-slot="select-item"
                      data-path-suggestion={entry.path}
                      className={cn(
                        "relative flex w-full cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-xs outline-hidden select-none data-highlighted:bg-accent data-highlighted:text-accent-foreground data-disabled:pointer-events-none data-disabled:opacity-50",
                      )}
                    >
                      <Folder className="size-3.5 shrink-0 text-primary/80" />
                      <span className="min-w-0 flex-1 truncate font-mono">
                        {idx >= 0 ? (
                          <>
                            {entry.name.slice(0, idx)}
                            <span className="font-semibold text-foreground underline decoration-primary/60 underline-offset-2">
                              {entry.name.slice(idx, idx + parsed.prefix.length)}
                            </span>
                            {entry.name.slice(idx + parsed.prefix.length)}
                          </>
                        ) : (
                          entry.name
                        )}
                      </span>
                      {!entry.readable && (
                        <Lock
                          aria-label={t("workspace.unreadable")}
                          className="size-3 shrink-0 text-muted-foreground"
                        />
                      )}
                    </Autocomplete.Item>
                  );
                }}
              </Autocomplete.List>

              <Autocomplete.Empty className="px-2 py-3 text-center text-xs text-muted-foreground">
                {loading ? t("workspace.loading") : t("workspace.emptyFolder")}
              </Autocomplete.Empty>
            </Autocomplete.Popup>
          </Autocomplete.Positioner>
        </Autocomplete.Portal>
      </Autocomplete.Root>
    </div>
  );
}
