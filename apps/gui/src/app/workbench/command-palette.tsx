/**
 * Unified Workbench Search & Command Palette (Ctrl+K all / Ctrl+Shift+P commands).
 * Merges the previous Ctrl+P command palette (open tabs + commands) and Ctrl+K
 * wiki search (BM25 full-text + tags) into one Orca-inspired surface:
 * - Inset rounded query bar with leading scope chips (`>`, `#`, `@`) and
 *   trailing `Tab`-triggered Filter popover (scope + wiki tags).
 * - A typed query searches four sources at once: client-side tabs/commands,
 *   server-side BM25 wiki entries, persisted agent identities
 *   (`GET /storage/agents?q=…`, scope chip `&`), and local library records
 *   (`POST /bib/search/v2`, scope chip `/`).
 * - Custom multi-token matcher with inline highlight spans and `shouldFilter={false}`
 *   so client-side tabs/commands interleave smoothly with server-side BM25 wiki hits.
 * - Dynamic-height animated list with scrollbar-gutter alignment, uppercase micro
 *   section headers, section caps with "See more" expansion, digit quick-jump
 *   shortcuts (`Ctrl+1`–`6`), and Orca-style compact footer key legend.
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FileText, Loader2, Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Command, CommandInput, CommandItem, CommandList } from "@/components/ui/command";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { gatewayRequest } from "@/gateway";
import type { StoredAgent } from "@/types";
import { getEntry, listEntries, searchEntries } from "@/features/wiki/wiki-api";
import { createWikiEntry, openWikiCell, searchWikiCells, type WikiCellHit } from "@/features/wiki";
import {
  ensureAcpLoaded,
  ensureAcpWorkspacesLoaded,
  openAcpHarnessesTab,
  openAcpSessionTab,
  openAcpWorkspaceTab,
  useAcpState,
  useAcpWorkspaces,
} from "@/features/acp";
import { searchLibraryForPalette, snippetRanges } from "@/features/bibliography";
import { openBibRecordEditor } from "@/features/bibliography/bib-record-opener";
import type { PaletteLiteratureResult } from "@/features/bibliography";
import type { EntrySummary, SearchHit } from "@/features/wiki/wiki-types";
import { editorKind } from "./editor-registry";
import {
  closePalette,
  useAllCommands,
  usePaletteState,
  type PaletteMode,
  type WorkbenchCommand,
} from "./command-registry";
import {
  activateEditor,
  allGroups,
  getGroup,
  openWikiEntryEditor,
  useWorkbenchState,
  type EditorRef,
} from "./workbench-store";
import {
  findHighlightRanges,
  matchPaletteItem,
  parsePaletteQuery,
} from "./palette/palette-match";
import { observeCommandPaletteScrollbarGutter } from "./palette/palette-gutter";
import {
  PaletteFilterChips,
  PaletteFilterMenu,
  type PaletteFilterMenuHandle,
} from "./palette/palette-filter-menu";
import {
  FooterKey,
  PaletteAcpRow,
  PaletteAgentRow,
  PaletteCommandRow,
  PaletteCreateEntryRow,
  PaletteLiteratureRow,
  PaletteEmptyState,
  PaletteLoadingSkeleton,
  PaletteSectionHeader,
  PaletteSeeMoreRow,
  PaletteTabRow,
  PaletteWikiRow,
  type PaletteAcpItem,
  type PaletteAgentItem,
  type PaletteCommandItem,
  type PaletteLiteratureItem,
  type PaletteTabItem,
  type PaletteWikiItem,
} from "./palette/palette-rows";

const WIKI_SEARCH_LIMIT = 50;
const WIKI_RECENT_LIMIT = 20;
const WIKI_DEBOUNCE_MS = 200;

const CAP_TABS_ALL = 6;
const CAP_COMMANDS_EMPTY = 5;
const CAP_COMMANDS_QUERY = 8;
const CAP_WIKI_EMPTY = 4;
const CAP_WIKI_QUERY = 8;
const CAP_AGENTS_QUERY = 4;
const CAP_LITERATURE_EMPTY = 3;
const CAP_LITERATURE_QUERY = 4;
const CAP_ACP_EMPTY = 3;
const CAP_ACP_QUERY = 5;

const LITERATURE_DEBOUNCE_MS = 200;

const LITERATURE_FULLTEXT_KEY = "autonomics.palette.literatureFulltext";
function loadLiteratureFulltext(): boolean {
  try {
    return localStorage.getItem(LITERATURE_FULLTEXT_KEY) === "1";
  } catch {
    return false;
  }
}

const AGENT_SEARCH_LIMIT = 20;
const AGENT_DEBOUNCE_MS = 200;

type ExpandedSections = {
  tabs: boolean;
  commands: boolean;
  wiki: boolean;
  agents: boolean;
  literature: boolean;
  acp: boolean;
};


function isMacPlatform(): boolean {
  return typeof navigator !== "undefined" && /Mac|iPhone|iPad/i.test(navigator.userAgent);
}

export function CommandPalette({ onOpenAgent }: { onOpenAgent: (agent: StoredAgent) => void }) {
  const palette = usePaletteState();
  if (!palette.open) return null;
  return <CommandPaletteContent initialMode={palette.mode} onOpenAgent={onOpenAgent} />;
}

function CommandPaletteContent({
  initialMode,
  onOpenAgent,
}: {
  initialMode: PaletteMode;
  onOpenAgent: (agent: StoredAgent) => void;
}) {
  const { t } = useTranslation(["workbench", "acp"]);
  const commands = useAllCommands();
  const state = useWorkbenchState();
  const acp = useAcpState();
  const acpWorkspaces = useAcpWorkspaces();
  const isMac = useMemo(() => isMacPlatform(), []);

  const [scope, setScope] = useState<PaletteMode>(initialMode);
  const [query, setQuery] = useState("");
  const [selectedTags, setSelectedTags] = useState<string[]>([]);
  const [expanded, setExpanded] = useState<ExpandedSections>({
    tabs: false,
    commands: false,
    wiki: false,
    agents: false,
    literature: false,
    acp: false,
  });
  const [selectedValue, setSelectedValue] = useState<string>("");

  // Wiki async state
  const [recentWiki, setRecentWiki] = useState<EntrySummary[]>([]);
  const [recentLoaded, setRecentLoaded] = useState(false);
  const [wikiResults, setWikiResults] = useState<EntrySummary[] | null>(null);
  const [wikiLoading, setWikiLoading] = useState(false);
  const wikiRunIdRef = useRef(0);
  const [cellPage, setCellPage] = useState<{ key: string; offset: number }>();
  const [cellSearch, setCellSearch] = useState<{ key: string; results: WikiCellHit[]; more: boolean }>();
  const [cellsLoading, setCellsLoading] = useState(false);

  // Agent async state: persisted identities matched server-side by `q`.
  const [agentResults, setAgentResults] = useState<StoredAgent[] | null>(null);
  const [agentsLoading, setAgentsLoading] = useState(false);
  const agentRunIdRef = useRef(0);

  // Literature async state: local library records matched server-side by
  // `POST /bib/search/v2`. Stale replies are dropped by run id and their
  // requests aborted so keystrokes do not queue on the library actor.
  const [literatureResults, setLiteratureResults] = useState<PaletteLiteratureResult[] | null>(null);
  const [literatureLoading, setLiteratureLoading] = useState(false);
  const literatureRunIdRef = useRef(0);
  const literatureAbortRef = useRef<AbortController | null>(null);
  // Persisted per viewer: the Filter popover widens the search to attachment
  // text and annotations.
  const [literatureFulltext, setLiteratureFulltext] = useState(loadLiteratureFulltext);

  // Refs for focus, gutter alignment & filter menu
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const filterMenuRef = useRef<PaletteFilterMenuHandle>(null);

  // Sync scope if external caller switches palette mode while open (e.g. Ctrl+Shift+P).
  useEffect(() => {
    setScope(initialMode);
  }, [initialMode]);

  const focusInput = useCallback(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    focusInput();
    const frame = requestAnimationFrame(focusInput);
    return () => cancelAnimationFrame(frame);
  }, [focusInput]);

  // Synchronize list scrollbar gutter onto input, filter chips, and footer.
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    return observeCommandPaletteScrollbarGutter(list) ?? undefined;
  }, []);

  const parsedQuery = useMemo(() => parsePaletteQuery(query), [query]);

  const effectiveTags = useMemo(() => {
    const map = new Map<string, string>();
    for (const tag of selectedTags) map.set(tag.toLowerCase(), tag);
    for (const tag of parsedQuery.inlineTags) {
      if (!map.has(tag.toLowerCase())) map.set(tag.toLowerCase(), tag);
    }
    return Array.from(map.values());
  }, [selectedTags, parsedQuery.inlineTags]);

  const hasTextQuery = parsedQuery.text.length > 0;
  const hasTagFilter = effectiveTags.length > 0;
  const cellSearchKey = !hasTagFilter && (scope === "wiki" || (scope === "all" && hasTextQuery))
    ? `${scope}:${parsedQuery.text}` : "";
  const cellOffset = cellPage?.key === cellSearchKey ? cellPage.offset : 0;
  const cellResults = useMemo(
    () => cellSearch?.key === cellSearchKey ? cellSearch.results : [],
    [cellSearch, cellSearchKey],
  );
  const moreCells = cellSearch?.key === cellSearchKey && cellSearch.more;

  useEffect(() => {
    setCellPage((page) => page?.key === cellSearchKey ? page : undefined);
  }, [cellSearchKey]);

  useEffect(() => {
    if (!cellSearchKey) {
      setCellsLoading(false);
      setCellSearch(undefined);
      return;
    }
    let current = true;
    const limit = scope === "wiki" ? 30 : 8;
    setCellsLoading(true);
    const timer = window.setTimeout(() => {
      void searchWikiCells(parsedQuery.text, limit + 1, cellOffset)
        .then((results) => {
          if (!current || !Array.isArray(results)) return;
          const page = results.slice(0, limit);
          setCellSearch((previous) => ({
            key: cellSearchKey,
            results: [
              ...(cellOffset > 0 && previous?.key === cellSearchKey ? previous.results : []),
              ...page,
            ],
            more: results.length > limit,
          }));
        })
        .catch(() => {
          if (current && cellOffset === 0) setCellSearch(undefined);
        })
        .finally(() => { if (current) setCellsLoading(false); });
    }, cellOffset ? 0 : WIKI_DEBOUNCE_MS);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [scope, parsedQuery.text, cellSearchKey, cellOffset]);

  const isQueryEmpty = !hasTextQuery && !hasTagFilter;

  // Load recent wiki entries once per open so the Knowledge Base section and
  // tag filter suggestions are immediately populated.
  useEffect(() => {
    let cancelled = false;
    void listEntries({ limit: WIKI_RECENT_LIMIT })
      .then((entries) => {
        if (cancelled) return;
        setRecentWiki(entries);
        setRecentLoaded(true);
      })
      .catch(() => {
        if (!cancelled) setRecentLoaded(true);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // ACP lists are client-side over the shared store; make sure both overview
  // and workspace rows have been fetched even if the palette opened first.
  useEffect(() => {
    ensureAcpLoaded();
    void ensureAcpWorkspacesLoaded();
  }, []);

  // Debounced BM25 full-text + tag search for Knowledge Base entries.
  const shouldSearchWiki = scope === "all" || scope === "wiki";
  useEffect(() => {
    if (!shouldSearchWiki || (!hasTextQuery && !hasTagFilter)) {
      wikiRunIdRef.current += 1;
      setWikiLoading(false);
      setWikiResults(null);
      return;
    }

    const runId = ++wikiRunIdRef.current;
    setWikiLoading(true);
    const delay = hasTextQuery ? WIKI_DEBOUNCE_MS : 0;

    const timer = window.setTimeout(() => {
      void (async () => {
        try {
          const hits: SearchHit[] = hasTextQuery
            ? await searchEntries(parsedQuery.text, {
                limit: WIKI_SEARCH_LIMIT,
                tags: effectiveTags,
              })
            : (await listEntries({ tags: effectiveTags, limit: WIKI_SEARCH_LIMIT })).map(
                (entry) => ({ entry_id: entry.id, score: 0 }),
              );

          const hydrated = await Promise.all(
            hits.map(async (hit) => {
              try {
                const entry = await getEntry(hit.entry_id);
                const { content: _content, ...summary } = entry;
                return summary;
              } catch {
                return null;
              }
            }),
          );
          if (runId !== wikiRunIdRef.current) return;
          setWikiResults(hydrated.filter((item): item is EntrySummary => item !== null));
        } catch {
          if (runId !== wikiRunIdRef.current) return;
          setWikiResults([]);
        } finally {
          if (runId === wikiRunIdRef.current) setWikiLoading(false);
        }
      })();
    }, delay);

    return () => window.clearTimeout(timer);
  }, [shouldSearchWiki, hasTextQuery, hasTagFilter, parsedQuery.text, effectiveTags]);

  // Debounced identity search for the Agents section. Only text drives it:
  // the server `q` is an ordered fuzzy match over the agent path, and wiki
  // tags mean nothing here. Stale replies are dropped by run id.
  const shouldSearchAgents = scope === "all" || scope === "agents";
  useEffect(() => {
    if (!shouldSearchAgents || !hasTextQuery) {
      agentRunIdRef.current += 1;
      setAgentsLoading(false);
      setAgentResults(null);
      return;
    }

    const runId = ++agentRunIdRef.current;
    setAgentsLoading(true);
    const timer = window.setTimeout(() => {
      void (async () => {
        try {
          const page: unknown = await gatewayRequest(
            "GET",
            `/storage/agents?q=${encodeURIComponent(parsedQuery.text)}&limit=${AGENT_SEARCH_LIMIT}`,
          );
          if (runId !== agentRunIdRef.current) return;
          setAgentResults(Array.isArray(page) ? (page as StoredAgent[]) : []);
        } catch {
          if (runId !== agentRunIdRef.current) return;
          setAgentResults([]);
        } finally {
          if (runId === agentRunIdRef.current) setAgentsLoading(false);
        }
      })();
    }, AGENT_DEBOUNCE_MS);

    return () => window.clearTimeout(timer);
  }, [shouldSearchAgents, hasTextQuery, parsedQuery.text]);

  // Debounced local library search. No query lists the newest publications;
  // a typed query ranks by relevance. Wiki tags mean nothing to the library,
  // so in "all" scope a tag filter narrows to entries and literature steps aside.
  const shouldSearchLiterature =
    (scope === "all" || scope === "literature") && !(scope === "all" && hasTagFilter);
  useEffect(() => {
    if (!shouldSearchLiterature) {
      literatureRunIdRef.current += 1;
      literatureAbortRef.current?.abort();
      setLiteratureLoading(false);
      setLiteratureResults(null);
      return;
    }

    const runId = ++literatureRunIdRef.current;
    literatureAbortRef.current?.abort();
    const controller = new AbortController();
    literatureAbortRef.current = controller;
    setLiteratureLoading(true);
    const tokens = parsedQuery.tokens;

    const timer = window.setTimeout(() => {
      void searchLibraryForPalette(tokens, { fulltext: literatureFulltext }, controller.signal)
        .then(
          (results) => {
            if (runId === literatureRunIdRef.current) setLiteratureResults(results);
          },
          () => {
            if (runId === literatureRunIdRef.current) setLiteratureResults([]);
          },
        )
        .finally(() => {
          if (runId === literatureRunIdRef.current) setLiteratureLoading(false);
        });
    }, tokens.length > 0 ? LITERATURE_DEBOUNCE_MS : 0);

    return () => window.clearTimeout(timer);
  }, [shouldSearchLiterature, parsedQuery.tokens, literatureFulltext]);

  // Closing the palette must not leave the in-flight search running.
  useEffect(() => () => literatureAbortRef.current?.abort(), []);

  // Discoverable tags collected from recent + matched wiki entries.
  const availableTags = useMemo(() => {
    const counts = new Map<string, { label: string; count: number }>();
    const addTags = (entries: EntrySummary[]) => {
      for (const entry of entries) {
        for (const tag of entry.tags ?? []) {
          const key = tag.toLowerCase();
          const prev = counts.get(key);
          counts.set(key, { label: prev?.label ?? tag, count: (prev?.count ?? 0) + 1 });
        }
      }
    };
    addTags(recentWiki);
    if (wikiResults) addTags(wikiResults);
    return Array.from(counts.values())
      .sort((a, b) => b.count - a.count || a.label.localeCompare(b.label))
      .map((item) => item.label);
  }, [recentWiki, wikiResults]);

  // Build & rank Open Tab rows.
  const tabItems = useMemo<PaletteTabItem[]>(() => {
    if (scope !== "all" && scope !== "tabs") return [];
    if (hasTagFilter && scope === "all") return [];

    const activeGroupId = state.groups.active;
    const raw: Array<{ item: PaletteTabItem; score: number; order: number }> = [];
    let order = 0;

    // Active group first so the user's immediate context leads.
    const orderedGroups = [...allGroups(state.groups)].sort(([a], [b]) => {
      if (a === activeGroupId) return -1;
      if (b === activeGroupId) return 1;
      return 0;
    });

    for (const [groupId, group] of orderedGroups) {
      for (const editor of group.editors) {
        const kind = editorKind(editor.kind);
        if (!kind) continue;
        const title = kind.title(editor);
        const subtitle = kind.name?.(editor);
        const isCurrentTab = groupId === activeGroupId && editor.id === group.activeId;
        const isSplit = groupId !== "main";
        const match = matchPaletteItem(parsedQuery.tokens, {
          title,
          secondary: subtitle,
          keywords: `tab open switch focus ${editor.kind} ${isSplit ? "split" : ""}`,
        });
        if (!match) continue;
        raw.push({
          score: match.score + (isCurrentTab ? 4 : 0),
          order: order++,
          item: {
            id: `tab:${groupId}:${editor.id}`,
            editorId: editor.id,
            groupId,
            kind: editor.kind,
            title,
            subtitle,
            icon: kind.icon?.(editor) ?? FileText,
            isCurrentTab,
            isSplit,
            titleRanges: match.titleRanges,
            secondaryRanges: match.secondaryRanges,
            run: () => activateEditor(groupId, editor.id),
          },
        });
      }
    }

    if (parsedQuery.tokens.length > 0) {
      raw.sort((a, b) => b.score - a.score || a.order - b.order);
    }
    return raw.map((entry) => entry.item);
  }, [scope, hasTagFilter, state.groups, parsedQuery.tokens]);

  // Build & rank Command rows (including active-editor commands).
  const commandItems = useMemo<PaletteCommandItem[]>(() => {
    if (scope !== "all" && scope !== "commands") return [];
    if (hasTagFilter && scope === "all") return [];

    const all: WorkbenchCommand[] = [...commands];
    const activeGroup = getGroup(state.groups, state.groups.active);
    const activeEditor: EditorRef | undefined = activeGroup?.editors.find(
      (editor) => editor.id === activeGroup.activeId,
    );
    if (activeEditor) {
      const kind = editorKind(activeEditor.kind);
      for (const cmd of kind?.commands?.(activeEditor) ?? []) {
        all.push({
          id: `kind:${activeEditor.id}:${cmd.id}`,
          title: cmd.title,
          category: "editor",
          run: cmd.run,
        });
      }
    }

    const raw: Array<{ item: PaletteCommandItem; score: number; order: number }> = [];
    all.forEach((command, order) => {
      const categoryLabel = command.category
        ? t(`palette.categories.${command.category}`, {
            defaultValue:
              command.category.charAt(0).toUpperCase() + command.category.slice(1),
          })
        : null;
      const match = matchPaletteItem(parsedQuery.tokens, {
        title: command.title,
        secondary: categoryLabel ?? undefined,
        keywords: `${command.category ?? ""} ${command.description ?? ""} ${command.keywords ?? ""}`,
      });
      if (!match) return;
      raw.push({
        score: match.score,
        order,
        item: {
          id: `cmd:${command.id}`,
          command,
          categoryLabel,
          titleRanges: match.titleRanges,
          secondaryRanges: match.secondaryRanges,
        },
      });
    });

    if (parsedQuery.tokens.length > 0) {
      raw.sort((a, b) => b.score - a.score || a.order - b.order);
    }
    return raw.map((entry) => entry.item);
  }, [scope, hasTagFilter, commands, state.groups, parsedQuery.tokens, t]);

  // Build Knowledge Base / Wiki rows (recent when empty, BM25 + tag results when querying).
  const wikiItems = useMemo<PaletteWikiItem[]>(() => {
    if (scope !== "all" && scope !== "wiki") return [];
    const source = hasTextQuery || hasTagFilter ? (wikiResults ?? []) : recentWiki;
    return source.map((entry) => ({
      id: `wiki:${entry.id}`,
      entry,
      titleRanges: findHighlightRanges(entry.title, parsedQuery.tokens),
    }));
  }, [scope, hasTextQuery, hasTagFilter, wikiResults, recentWiki, parsedQuery.tokens]);

  // Build Literature rows (newest publications when empty, relevance hits when querying).
  const literatureItems = useMemo<PaletteLiteratureItem[]>(() => {
    if (!literatureResults || (scope === "all" && hasTagFilter)) return [];
    const tokens = parsedQuery.tokens;
    return literatureResults.map((result) => ({
      id: `bib:${result.hit.article_id}`,
      result,
      titleRanges: findHighlightRanges(result.hit.title, tokens),
      snippetRanges: hasTextQuery ? snippetRanges(result.hit, tokens) : [],
      showSnippet: hasTextQuery,
    }));
  }, [scope, hasTagFilter, hasTextQuery, literatureResults, parsedQuery.tokens]);

  // Build Agent rows. In "all" scope a wiki tag filter narrows to entries,
  // so agents step aside there; the agents scope always shows them.
  const agentItems = useMemo<PaletteAgentItem[]>(() => {
    if (!agentResults) return [];
    if (scope === "all" && hasTagFilter) return [];
    return agentResults.map((agent) => ({
      id: `agent:${agent.id}`,
      agent,
      titleRanges: findHighlightRanges(agent.name, parsedQuery.tokens),
    }));
  }, [scope, hasTagFilter, agentResults, parsedQuery.tokens]);

  // Build ACP rows: sessions, workspaces, and harnesses from the shared ACP
  // stores. In "all" scope a wiki tag filter narrows to entries, so ACP steps
  // aside there; the ACP scope always lists them.
  const acpItems = useMemo<PaletteAcpItem[]>(() => {
    if (scope !== "all" && scope !== "acp") return [];
    if (scope === "all" && hasTagFilter) return [];

    const workspaces = Array.isArray(acpWorkspaces.workspaces)
      ? acpWorkspaces.workspaces
      : [];
    const workspaceById = new Map(workspaces.map((workspace) => [workspace.id, workspace]));
    const sessions = Array.isArray(acp.sessions) ? acp.sessions : [];
    const harnesses = Array.isArray(acp.harnesses) ? acp.harnesses : [];
    const sessionKind = t("palette.acpKinds.session");
    const workspaceKind = t("palette.acpKinds.workspace");
    const harnessKind = t("palette.acpKinds.harness");
    const kindKeywords = `acp ${t("palette.scopes.acp")} ${sessionKind} ${workspaceKind} ${harnessKind} session workspace harness`;
    const disabledLabel = t("palette.badges.disabled");

    const candidates: Array<{
      item: PaletteAcpItem;
      score: number;
      order: number;
    }> = [];
    let order = 0;

    const sortedSessions = [...sessions].sort(
      (a, b) => (b.updated_at ?? 0) - (a.updated_at ?? 0),
    );
    for (const session of sortedSessions) {
      const workspace = session.workspace_id
        ? workspaceById.get(session.workspace_id)
        : undefined;
      const title = session.title?.trim() || session.id;
      const statusLabel = t(`acp:status.${session.status}`, {
        defaultValue: session.status,
      });
      const location = workspace?.name || session.cwd || "";
      const subtitle = [statusLabel, session.harness_name, location]
        .filter(Boolean)
        .join(" · ");
      const keywords = [
        kindKeywords,
        session.id,
        session.harness_id,
        session.harness_name,
        session.cwd,
        workspace?.id,
        workspace?.name,
        workspace?.root_path,
        session.status,
        statusLabel,
        session.permission_mode,
        session.pending_permissions_count > 0 ? "permission pending" : "",
      ]
        .filter(Boolean)
        .join(" ");
      const match = matchPaletteItem(parsedQuery.tokens, {
        title,
        secondary: subtitle,
        keywords,
      });
      if (!match) continue;
      candidates.push({
        order: order++,
        score: match.score,
        item: {
          id: `acp:session:${session.id}`,
          kind: "session",
          title,
          subtitle,
          titleRanges: match.titleRanges,
          secondaryRanges: match.secondaryRanges,
          run: () => openAcpSessionTab(session.id, session.title || title),
        },
      });
    }

    const sortedWorkspaces = [...workspaces].sort(
      (a, b) =>
        Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)) ||
        (b.updated_at ?? 0) - (a.updated_at ?? 0),
    );
    for (const workspace of sortedWorkspaces) {
      const title = workspace.name || workspace.slug || workspace.id;
      const subtitle = workspace.root_path || workspace.slug || "";
      const keywords = [
        kindKeywords,
        workspace.id,
        workspace.slug,
        workspace.kind,
        workspace.root_path,
        workspace.git_branch,
        workspace.base_branch,
        ...(workspace.tags ?? []),
        workspace.permission_mode,
        workspace.archived ? "archived" : "",
      ]
        .filter(Boolean)
        .join(" ");
      const match = matchPaletteItem(parsedQuery.tokens, {
        title,
        secondary: subtitle,
        keywords,
      });
      if (!match) continue;
      candidates.push({
        order: order++,
        score: match.score,
        item: {
          id: `acp:workspace:${workspace.id}`,
          kind: "workspace",
          title,
          subtitle,
          titleRanges: match.titleRanges,
          secondaryRanges: match.secondaryRanges,
          run: () => openAcpWorkspaceTab(workspace.id),
        },
      });
    }

    const sortedHarnesses = [...harnesses].sort(
      (a, b) =>
        Number(Boolean(b.enabled)) - Number(Boolean(a.enabled)) ||
        (a.name ?? "").localeCompare(b.name ?? ""),
    );
    for (const harness of sortedHarnesses) {
      const title = harness.name || harness.id;
      const commandLine = [harness.command, ...(harness.args ?? [])]
        .filter(Boolean)
        .join(" ");
      const subtitle = [commandLine, harness.enabled ? "" : disabledLabel]
        .filter(Boolean)
        .join(" · ");
      const keywords = [
        kindKeywords,
        harness.id,
        harness.name,
        harness.preset,
        harness.command,
        ...(harness.args ?? []),
        harness.default_cwd,
        harness.auth_method,
        harness.permission_mode,
        harness.enabled ? "enabled" : "disabled",
        harness.enabled ? "" : disabledLabel,
      ]
        .filter(Boolean)
        .join(" ");
      const match = matchPaletteItem(parsedQuery.tokens, {
        title,
        secondary: subtitle,
        keywords,
      });
      if (!match) continue;
      candidates.push({
        order: order++,
        score: match.score,
        item: {
          id: `acp:harness:${harness.id}`,
          kind: "harness",
          title,
          subtitle,
          titleRanges: match.titleRanges,
          secondaryRanges: match.secondaryRanges,
          run: () => openAcpHarnessesTab(),
        },
      });
    }

    if (parsedQuery.tokens.length > 0) {
      candidates.sort((a, b) => b.score - a.score || a.order - b.order);
    }
    return candidates.map((entry) => entry.item);
  }, [
    scope,
    hasTagFilter,
    acpWorkspaces.workspaces,
    acp.sessions,
    acp.harnesses,
    parsedQuery.tokens,
    t,
  ]);

  // In wiki scope a typed name is also a title the user may want to create,
  // whether or not the search found it.
  const createEntryTitle =
    scope === "wiki" && hasTextQuery ? parsedQuery.text : null;
  const CREATE_ENTRY_ID = "wiki:create";

  // Section caps for interleaved `"all"` view.
  const visibleTabs = useMemo(() => {
    if (scope === "tabs" || expanded.tabs) return tabItems;
    return tabItems.slice(0, CAP_TABS_ALL);
  }, [scope, expanded.tabs, tabItems]);

  const visibleCommands = useMemo(() => {
    if (scope === "commands" || expanded.commands) return commandItems;
    const cap = hasTextQuery ? CAP_COMMANDS_QUERY : CAP_COMMANDS_EMPTY;
    return commandItems.slice(0, cap);
  }, [scope, expanded.commands, commandItems, hasTextQuery]);

  const visibleWiki = useMemo(() => {
    if (scope === "wiki" || hasTagFilter || expanded.wiki) return wikiItems;
    const cap = hasTextQuery ? CAP_WIKI_QUERY : CAP_WIKI_EMPTY;
    return wikiItems.slice(0, cap);
  }, [scope, hasTagFilter, expanded.wiki, wikiItems, hasTextQuery]);

  const hiddenTabsCount = tabItems.length - visibleTabs.length;
  const hiddenCommandsCount = commandItems.length - visibleCommands.length;
  const hiddenWikiCount = wikiItems.length - visibleWiki.length;

  const visibleAgents = useMemo(() => {
    if (scope === "agents" || expanded.agents) return agentItems;
    return agentItems.slice(0, CAP_AGENTS_QUERY);
  }, [scope, expanded.agents, agentItems]);
  const hiddenAgentsCount = agentItems.length - visibleAgents.length;

  const visibleLiterature = useMemo(() => {
    if (scope === "literature" || expanded.literature) return literatureItems;
    const cap = hasTextQuery ? CAP_LITERATURE_QUERY : CAP_LITERATURE_EMPTY;
    return literatureItems.slice(0, cap);
  }, [scope, expanded.literature, literatureItems, hasTextQuery]);
  const hiddenLiteratureCount = literatureItems.length - visibleLiterature.length;

  const visibleAcp = useMemo(() => {
    if (scope === "acp" || expanded.acp) return acpItems;
    const cap = hasTextQuery ? CAP_ACP_QUERY : CAP_ACP_EMPTY;
    return acpItems.slice(0, cap);
  }, [scope, expanded.acp, acpItems, hasTextQuery]);
  const hiddenAcpCount = acpItems.length - visibleAcp.length;

  // Ordered selectable item IDs for controlled cmdk selection.
  const selectableIds = useMemo(() => {
    const ids: string[] = [];
    for (const item of visibleTabs) ids.push(item.id);
    if (hiddenTabsCount > 0) ids.push("more:tabs");
    for (const item of visibleCommands) ids.push(item.id);
    if (hiddenCommandsCount > 0) ids.push("more:commands");
    for (const item of visibleAgents) ids.push(item.id);
    if (hiddenAgentsCount > 0) ids.push("more:agents");
    for (const item of visibleAcp) ids.push(item.id);
    if (hiddenAcpCount > 0) ids.push("more:acp");
    if (createEntryTitle !== null) ids.push(CREATE_ENTRY_ID);
    for (const item of visibleWiki) ids.push(item.id);
    if (hiddenWikiCount > 0) ids.push("more:wiki");
    for (const cell of cellResults) ids.push(`wiki-cell:${cell.id}`);
    if (moreCells && !cellsLoading) ids.push("more:cells");
    for (const item of visibleLiterature) ids.push(item.id);
    if (hiddenLiteratureCount > 0) ids.push("more:literature");
    return ids;
  }, [
    visibleTabs,
    hiddenTabsCount,
    visibleCommands,
    hiddenCommandsCount,
    visibleAgents,
    hiddenAgentsCount,
    visibleAcp,
    hiddenAcpCount,
    createEntryTitle,
    visibleWiki,
    hiddenWikiCount,
    cellResults,
    moreCells,
    cellsLoading,
    visibleLiterature,
    hiddenLiteratureCount,
  ]);

  useEffect(() => {
    if (selectableIds.length === 0) {
      setSelectedValue("");
      return;
    }
    if (!selectedValue || !selectableIds.includes(selectedValue)) {
      setSelectedValue(selectableIds[0]);
    }
  }, [selectableIds, selectedValue]);

  const runAndClose = useCallback((action: () => void) => {
    closePalette();
    action();
  }, []);

  // Digit shortcuts (Ctrl+1..6 / ⌘1..6) for quick tab jump on empty query.
  const showTabDigitShortcuts =
    isQueryEmpty && (scope === "all" || scope === "tabs") && visibleTabs.length > 0;

  useEffect(() => {
    if (!showTabDigitShortcuts) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const mod = isMac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      if (!mod || event.shiftKey || event.altKey) return;
      const digit = Number(event.key);
      if (digit < 1 || digit > 6) return;
      const target = visibleTabs[digit - 1];
      if (!target) return;
      event.preventDefault();
      event.stopPropagation();
      runAndClose(target.run);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [showTabDigitShortcuts, isMac, visibleTabs, runAndClose]);

  const handleQueryChange = (next: string) => {
    // Prefix scope triggers (`>`, `#`, `@`, `&`, `/`) at the start of an empty query in "all" mode.
    if (scope === "all" && query === "" && next.length === 1) {
      if (next === ">") {
        setScope("commands");
        setQuery("");
        return;
      }
      if (next === "#") {
        setScope("wiki");
        setQuery("");
        return;
      }
      if (next === "&") {
        setScope("agents");
        setQuery("");
        return;
      }
      if (next === "@") {
        setScope("tabs");
        setQuery("");
        return;
      }
      if (next === "/") {
        setScope("literature");
        setQuery("");
        return;
      }
      if (next === ":") {
        setScope("acp");
        setQuery("");
        return;
      }
    }
    setQuery(next);
  };

  const toggleTag = useCallback((tag: string) => {
    setSelectedTags((prev) => {
      const key = tag.toLowerCase();
      if (prev.some((item) => item.toLowerCase() === key)) {
        return prev.filter((item) => item.toLowerCase() !== key);
      }
      return [...prev, tag];
    });
  }, []);

  const toggleLiteratureFulltext = useCallback((enabled: boolean) => {
    setLiteratureFulltext(enabled);
    try {
      localStorage.setItem(LITERATURE_FULLTEXT_KEY, enabled ? "1" : "0");
    } catch {
      // Storage can be blocked; the toggle still applies for this open.
    }
  }, []);

  const clearAllFilters = useCallback(() => {
    setScope("all");
    setSelectedTags([]);
    toggleLiteratureFulltext(false);
  }, [toggleLiteratureFulltext]);

  const totalMatches =
    tabItems.length +
    commandItems.length +
    agentItems.length +
    acpItems.length +
    wikiItems.length +
    cellResults.length +
    literatureItems.length +
    (createEntryTitle !== null ? 1 : 0);
  const isSearching = wikiLoading || cellsLoading || agentsLoading || literatureLoading;
  const showWikiSkeleton =
    (((scope === "wiki" || (scope === "all" && hasTagFilter)) &&
      (wikiLoading || (!recentLoaded && isQueryEmpty)) &&
      visibleWiki.length === 0 &&
      createEntryTitle === null) ||
      (scope === "literature" && literatureLoading && visibleLiterature.length === 0));
  const hasAnyRows =
    visibleTabs.length > 0 ||
    visibleCommands.length > 0 ||
    visibleAgents.length > 0 ||
    visibleAcp.length > 0 ||
    visibleWiki.length > 0 ||
    cellResults.length > 0 ||
    visibleLiterature.length > 0 ||
    createEntryTitle !== null;

  const placeholder =
    scope === "commands"
      ? t("palette.placeholderCommands")
      : scope === "wiki"
        ? t("palette.placeholderWiki")
        : scope === "agents"
          ? t("palette.placeholderAgents")
          : scope === "tabs"
          ? t("palette.placeholderTabs")
          : scope === "literature"
            ? t("palette.placeholderLiterature")
          : scope === "acp"
            ? t("palette.placeholderAcp")
          : t("palette.placeholderAll");

  const scopeChipLabel =
    scope === "commands"
      ? t("palette.scopes.commands")
      : scope === "wiki"
        ? t("palette.scopes.wiki")
        : scope === "agents"
          ? t("palette.scopes.agents")
          : scope === "tabs"
            ? t("palette.scopes.tabs")
            : scope === "literature"
              ? t("palette.scopes.literature")
              : scope === "acp"
                ? t("palette.scopes.acp")
              : null;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) closePalette();
      }}
    >
      <DialogContent
        showCloseButton={false}
        className="@container/palette top-[max(0.75rem,env(safe-area-inset-top))] md:top-[min(10%,4rem)] w-[min(820px,94vw)] max-w-[min(820px,94vw)] translate-y-0 gap-0 overflow-hidden rounded-xl! border border-border/75 bg-popover p-0 text-foreground shadow-[0_26px_84px_rgba(0,0,0,0.28),inset_0_1px_0_rgba(255,255,255,0.06)] ring-0 sm:max-w-[min(820px,94vw)] dark:shadow-[0_28px_84px_rgba(0,0,0,0.58),inset_0_1px_0_rgba(255,255,255,0.06)]"
      >
        <DialogHeader className="sr-only">
          <DialogTitle>{t("palette.title")}</DialogTitle>
          <DialogDescription>{t("palette.description")}</DialogDescription>
        </DialogHeader>

        <Command
          shouldFilter={false}
          loop
          value={selectedValue}
          onValueChange={setSelectedValue}
          className="jump-palette-command gap-0 bg-transparent p-0"
          onKeyDown={(event) => {
            // Prevent IME composition confirmation from prematurely running a row.
            if (event.nativeEvent.isComposing && event.key === "Enter") {
              event.stopPropagation();
            }
          }}
        >
          <CommandInput
            ref={inputRef}
            variant="palette"
            autoFocus
            value={query}
            onValueChange={handleQueryChange}
            placeholder={placeholder}
            aria-label={placeholder}
            wrapperClassName="ml-3 mr-[calc(12px+var(--palette-scrollbar-gutter,0px))] mt-3"
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (
                event.key === "Tab" &&
                !event.shiftKey &&
                !event.ctrlKey &&
                !event.metaKey &&
                !event.altKey
              ) {
                if (filterMenuRef.current?.open()) {
                  event.preventDefault();
                }
                return;
              }
              if (event.key === "Backspace" && query === "") {
                if (scope !== "all") {
                  event.preventDefault();
                  setScope("all");
                } else if (selectedTags.length > 0) {
                  event.preventDefault();
                  setSelectedTags((prev) => prev.slice(0, -1));
                }
              }
            }}
            leading={
              scopeChipLabel ? (
                <button
                  type="button"
                  tabIndex={-1}
                  aria-label={t("palette.clearScopeAria", { scope: scopeChipLabel })}
                  className="mr-2 inline-flex shrink-0 items-center gap-1 rounded-md bg-accent px-1.5 py-0.5 text-[12px] font-medium text-foreground hover:bg-accent/80"
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    setScope("all");
                    focusInput();
                  }}
                >
                  <span>{scopeChipLabel}</span>
                  <X className="size-3 text-muted-foreground" aria-hidden="true" />
                </button>
              ) : null
            }
            trailing={
              <div className="flex shrink-0 items-center">
                {isSearching ? (
                  <Loader2
                    className="mr-1 size-3.5 animate-spin text-muted-foreground/75"
                    aria-label={t("palette.searchingWiki")}
                  />
                ) : null}
                <PaletteFilterMenu
                  ref={filterMenuRef}
                  scope={scope}
                  selectedTags={selectedTags}
                  availableTags={availableTags}
                  onScopeChange={(nextScope) => {
                    setScope(nextScope);
                    setExpanded({
                      tabs: false,
                      commands: false,
                      agents: false,
                      acp: false,
                      wiki: false,
                      literature: false,
                    });
                  }}
                  onToggleTag={toggleTag}
                  onClearAll={clearAllFilters}
                  onRequestInputFocus={focusInput}
                  literatureFulltext={literatureFulltext}
                  onLiteratureFulltextChange={toggleLiteratureFulltext}
                  portalContainer={null}
                />
              </div>
            }
          />

          <PaletteFilterChips
            selectedTags={selectedTags}
            inlineTags={parsedQuery.inlineTags}
            onRemoveTag={toggleTag}
            onClearTags={() => setSelectedTags([])}
          />

          <CommandList ref={listRef} variant="palette" animateHeight>
            {showWikiSkeleton ? (
              <PaletteLoadingSkeleton />
            ) : !hasAnyRows ? (
              <PaletteEmptyState
                title={
                  scope === "wiki" || hasTagFilter
                    ? t("palette.emptyWiki")
                    : scope === "tabs"
                      ? t("palette.emptyTabs")
                      : scope === "commands"
                        ? t("palette.emptyCommands")
                        : scope === "agents"
                          ? t("palette.emptyAgents")
                          : scope === "literature"
                            ? t("palette.emptyLiterature")
                            : scope === "acp"
                              ? t("palette.emptyAcp")
                            : t("palette.empty")
                }
                subtitle={
                  hasTagFilter
                    ? t("palette.emptyTagsHint")
                    : t("palette.emptyHint")
                }
              />
            ) : (
              <>
                {visibleTabs.length > 0 ? (
                  <>
                    <PaletteSectionHeader
                      label={t("palette.sections.tabs")}
                      count={tabItems.length}
                    />
                    {visibleTabs.map((item, index) => (
                      <PaletteTabRow
                        key={item.id}
                        item={item}
                        digitShortcut={
                          showTabDigitShortcuts && index < 6 ? index + 1 : undefined
                        }
                        isMac={isMac}
                        onSelect={() => runAndClose(item.run)}
                      />
                    ))}
                    {hiddenTabsCount > 0 ? (
                      <PaletteSeeMoreRow
                        value="more:tabs"
                        label={t("palette.moreTabs", { count: hiddenTabsCount })}
                        onSelect={() => {
                          setExpanded((prev) => ({ ...prev, tabs: true }));
                          focusInput();
                        }}
                      />
                    ) : null}
                  </>
                ) : null}

                {visibleCommands.length > 0 ? (
                  <>
                    <PaletteSectionHeader
                      label={t("palette.sections.commands")}
                      count={commandItems.length}
                    />
                    {visibleCommands.map((item) => (
                      <PaletteCommandRow
                        key={item.id}
                        item={item}
                        isMac={isMac}
                        onSelect={() => runAndClose(item.command.run)}
                      />
                    ))}
                    {hiddenCommandsCount > 0 ? (
                      <PaletteSeeMoreRow
                        value="more:commands"
                        label={t("palette.moreCommands", { count: hiddenCommandsCount })}
                        onSelect={() => {
                          setExpanded((prev) => ({ ...prev, commands: true }));
                          focusInput();
                        }}
                      />
                    ) : null}
                  </>
                ) : null}

                {visibleAgents.length > 0 ? (
                  <>
                    <PaletteSectionHeader
                      label={t("palette.sections.agents")}
                      count={agentItems.length}
                    />
                    {visibleAgents.map((item) => (
                      <PaletteAgentRow
                        key={item.id}
                        item={item}
                        onSelect={() => runAndClose(() => onOpenAgent(item.agent))}
                      />
                    ))}
                    {hiddenAgentsCount > 0 ? (
                      <PaletteSeeMoreRow
                        value="more:agents"
                        label={t("palette.moreAgents", { count: hiddenAgentsCount })}
                        onSelect={() => {
                          setExpanded((prev) => ({ ...prev, agents: true }));
                          focusInput();
                        }}
                      />
                    ) : null}
                  </>
                ) : null}

                {visibleAcp.length > 0 ? (
                  <>
                    <PaletteSectionHeader
                      label={t("palette.sections.acp")}
                      count={acpItems.length}
                    />
                    {visibleAcp.map((item) => (
                      <PaletteAcpRow
                        key={item.id}
                        item={item}
                        onSelect={() => runAndClose(item.run)}
                      />
                    ))}
                    {hiddenAcpCount > 0 ? (
                      <PaletteSeeMoreRow
                        value="more:acp"
                        label={t("palette.moreAcp", { count: hiddenAcpCount })}
                        onSelect={() => {
                          setExpanded((prev) => ({ ...prev, acp: true }));
                          focusInput();
                        }}
                      />
                    ) : null}
                  </>
                ) : null}

                {visibleWiki.length > 0 || createEntryTitle !== null ? (
                  <>
                    <PaletteSectionHeader
                      label={
                        hasTextQuery || hasTagFilter
                          ? t("palette.sections.wiki")
                          : t("palette.sections.wikiRecent")
                      }
                      count={wikiItems.length}
                    />
                    {createEntryTitle !== null ? (
                      <PaletteCreateEntryRow
                        title={createEntryTitle}
                        onSelect={() =>
                          runAndClose(() => void createWikiEntry(createEntryTitle))
                        }
                      />
                    ) : null}
                    {visibleWiki.map((item) => (
                      <PaletteWikiRow
                        key={item.id}
                        item={item}
                        onSelect={() =>
                          runAndClose(() =>
                            openWikiEntryEditor(item.entry.id, { title: item.entry.title }),
                          )
                        }
                      />
                    ))}
                    {hiddenWikiCount > 0 ? (
                      <PaletteSeeMoreRow
                        value="more:wiki"
                        label={t("palette.moreWiki", { count: hiddenWikiCount })}
                        onSelect={() => {
                          setExpanded((prev) => ({ ...prev, wiki: true }));
                          focusInput();
                        }}
                      />
                    ) : null}
                  </>
                ) : null}

                {cellResults.length > 0 && (
                  <>
                    <PaletteSectionHeader label={t("wiki:cellLibrary.results")} count={cellResults.length} />
                    {cellResults.map((cell) => {
                      const title = cell.title || cell.preview || t("wiki:cellLibrary.untitled");
                      return (
                        <CommandItem
                          key={cell.id}
                          value={`wiki-cell:${cell.id}`}
                          shape="palette-row"
                          onSelect={() => runAndClose(() => openWikiCell(cell.id, title))}
                        >
                          <FileText className="size-3.5 shrink-0 text-muted-foreground" />
                          <span className="min-w-0 flex-1 truncate text-sm">{title}</span>
                          <span className="shrink-0 text-xs text-muted-foreground">{cell.kind}</span>
                        </CommandItem>
                      );
                    })}
                    {moreCells && !cellsLoading && (
                      <PaletteSeeMoreRow
                        value="more:cells"
                        label={t("wiki:cellLibrary.more")}
                        onSelect={() => setCellPage({ key: cellSearchKey, offset: cellResults.length })}
                      />
                    )}
                  </>
                )}

                {visibleLiterature.length > 0 ? (
                  <>
                    <PaletteSectionHeader
                      label={
                        hasTextQuery
                          ? t("palette.sections.literature")
                          : t("palette.sections.literatureRecent")
                      }
                      count={literatureItems.length}
                    />
                    {visibleLiterature.map((item) => (
                      <PaletteLiteratureRow
                        key={item.id}
                        item={item}
                        onSelect={() =>
                          runAndClose(() =>
                            openBibRecordEditor({ articleId: item.result.hit.article_id }),
                          )
                        }
                      />
                    ))}
                    {hiddenLiteratureCount > 0 ? (
                      <PaletteSeeMoreRow
                        value="more:literature"
                        label={t("palette.moreLiterature", { count: hiddenLiteratureCount })}
                        onSelect={() => {
                          setExpanded((prev) => ({ ...prev, literature: true }));
                          focusInput();
                        }}
                      />
                    ) : null}
                  </>
                ) : null}
              </>
            )}
          </CommandList>

          <div
            data-slot="palette-footer"
            className="hidden md:flex items-center justify-between gap-3 border-t border-border/60 py-2.5 pl-[22px] pr-[calc(22px+var(--palette-scrollbar-gutter,0px))] text-[10px] text-muted-foreground/85"
          >
            <span className="hidden truncate tabular-nums @[460px]/palette:inline">
              {literatureLoading && !wikiLoading && !agentsLoading
                ? t("palette.searchingLiterature")
                : agentsLoading && !wikiLoading
                ? t("palette.searchingAgents")
                : wikiLoading
                ? t("palette.searchingWiki")
                : t("palette.resultSummary", { count: totalMatches })}
            </span>
            <div className="ml-auto flex flex-wrap items-center justify-end gap-x-2 gap-y-1">
              <span className="inline-flex items-center gap-[3px] whitespace-nowrap">
                <FooterKey>Enter</FooterKey>
                <span>{t("palette.footer.open")}</span>
              </span>
              <span className="inline-flex items-center gap-[3px] whitespace-nowrap">
                <FooterKey>Esc</FooterKey>
                <span>{t("palette.footer.close")}</span>
              </span>
              <span className="inline-flex items-center gap-[3px] whitespace-nowrap">
                <FooterKey>↑↓</FooterKey>
                <span>{t("palette.footer.move")}</span>
              </span>
              <span className="inline-flex items-center gap-[3px] whitespace-nowrap">
                <FooterKey>Tab</FooterKey>
                <span>{t("palette.footer.filter")}</span>
              </span>
              {scope !== "all" ? (
                <span className="inline-flex items-center gap-[3px] whitespace-nowrap">
                  <FooterKey>⌫</FooterKey>
                  <span>{t("palette.footer.showAll")}</span>
                </span>
              ) : (
                <>
                  <span className="hidden items-center gap-[3px] whitespace-nowrap @[520px]/palette:inline-flex">
                    <FooterKey>&gt;</FooterKey>
                    <span>{t("palette.footer.commands")}</span>
                  </span>
                  <span className="hidden items-center gap-[3px] whitespace-nowrap @[520px]/palette:inline-flex">
                    <FooterKey>#</FooterKey>
                    <span>{t("palette.footer.wiki")}</span>
                  </span>
                  <span className="hidden items-center gap-[3px] whitespace-nowrap @[520px]/palette:inline-flex">
                    <FooterKey>&</FooterKey>
                    <span>{t("palette.footer.agents")}</span>
                  </span>
                  <span className="hidden items-center gap-[3px] whitespace-nowrap @[520px]/palette:inline-flex">
                    <FooterKey>/</FooterKey>
                    <span>{t("palette.footer.literature")}</span>
                  </span>
                  <span className="hidden items-center gap-[3px] whitespace-nowrap @[520px]/palette:inline-flex">
                    <FooterKey>:</FooterKey>
                    <span>{t("palette.footer.acp")}</span>
                  </span>
                </>
              )}
            </div>
          </div>
        </Command>
      </DialogContent>
    </Dialog>
  );
}

/** Shared button style for a title-bar command center trigger. */
export function CommandCenterButton({ onClick }: { onClick: () => void }) {
  const { t } = useTranslation("workbench");
  const isMac = useMemo(() => isMacPlatform(), []);
  return (
    <Button
      variant="outline"
      size="sm"
      className="h-7 w-64 justify-start gap-2 px-2.5 text-xs text-muted-foreground max-sm:w-full"
      onClick={onClick}
      aria-label={t("commandCenter.aria")}
      title={t("commandCenter.title")}
    >
      <Search className="size-3.5 shrink-0 opacity-60" aria-hidden="true" />
      <span className="truncate">{t("commandCenter.placeholder")}</span>
      <kbd className="ml-auto shrink-0 rounded border bg-muted px-1 font-mono text-[10px] text-muted-foreground">
        {isMac ? "⌘ K" : "Ctrl K"}
      </kbd>
    </Button>
  );
}
