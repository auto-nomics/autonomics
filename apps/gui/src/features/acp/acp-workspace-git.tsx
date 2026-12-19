// Git state of one ACP workspace as a source control view, laid out after
// VS Code's Source Control view: a header with the branch, a toolbar with
// pull, push and checkout, the commit message box with its action button,
// then the groups of changes and the commit graph, which share the height
// of the panel. Every operation goes through the workspace's repository on
// the gateway.
import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  FilePenLine,
  GitCommitHorizontal,
  LoaderCircle,
  RefreshCw,
  RotateCcw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import {
  changeAcpGitFiles,
  checkoutAcpGit,
  cherryPickAcpGit,
  createAcpGitBranch,
  createAcpGitTag,
  deleteAcpGitBranch,
  deleteAcpGitTag,
  fetchAcpGitCommit,
  fetchAcpGitCommitDiff,
  fetchAcpGitFileDiff,
  ignoreAcpGitFiles,
  initAcpGit,
  type AcpGitChangedFile,
  type AcpGitCommitDetail,
  type AcpGitDiffSide,
} from "./git/git-api";
import {
  AcpGitChangeRow,
  statusColor,
  type GitChangeSide,
} from "./git/git-change-row";
import { AcpGitTitleActions } from "./git/git-title-actions";
import { AcpGitCommitBox } from "./git/git-commit-box";
import { copyGitText, GitPromptDialog, useGitQuestion } from "./git/git-dialogs";
import { AcpGitEmptyState } from "./git/git-empty-state";
import { AcpGitDiffLineCounts } from "./git/git-diff-line-counts";
import { AcpGitInlineDiff } from "./git/git-inline-diff";
import {
  buildHistoryColorMap,
  toHistoryItemViewModels,
  type GitHistoryItemRef,
} from "./git/git-history-graph";
import { AcpGitHistoryRow } from "./git/git-history-row";
import { AcpGitSectionHeader } from "./git/git-section-header";
import { AcpGitSplitSections } from "./git/git-split-sections";
import { gitStatusLabel, splitGitPath } from "./git/git-status";
import {
  fetchAcpWorkspaceGitHistory,
  type AcpGitHistory,
} from "./acp-workspace-api";
import { useGitRepository, type GitRepository } from "./git/use-git-repository";

function errorMessage(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

/** One diff shown under a row: a file of the working tree, or of a commit. */
type OpenDiff = {
  /** Identifies the row the diff belongs to. */
  key: string;
  path: string;
  side: AcpGitDiffSide;
  /** Set for the file of a commit. */
  commit?: string;
};

const GIT_CHANGE_ROW_HEIGHT = 28;

/** What the diff of a row in a group compares. */
function diffSideOf(side: GitChangeSide): AcpGitDiffSide {
  if (side === "staged") return "staged";
  if (side === "unstaged") return "unstaged";
  return "all";
}

export function AcpWorkspaceGit(props: {
  workspaceId: string;
  enabled?: boolean;
  /** Changes whenever the workspace's files may have changed. */
  reloadKey?: unknown;
  /** Reports whether the workspace is inside a Git repository. */
  onGitChange?: (hasGit: boolean) => void;
}) {
  const { workspaceId } = props;
  const repo = useGitRepository(workspaceId, props.reloadKey, props.enabled ?? true);
  const { t } = repo;
  useEffect(() => {
    if (repo.info !== undefined) props.onGitChange?.(repo.info !== null);
  }, [repo.info, props.onGitChange]);
  const question = useGitQuestion();
  const [filterQuery, setFilterQuery] = useState("");
  const [filterExpanded, setFilterExpanded] = useState(false);
  const [collapsedSections, setCollapsedSections] = useState<ReadonlySet<string>>(new Set());
  const [openDiff, setOpenDiff] = useState<OpenDiff | null>(null);
  const [fromCommit, setFromCommit] = useState<{ kind: "branch" | "tag"; commit: string } | null>(
    null,
  );
  const filterInputRef = useRef<HTMLInputElement>(null);
  const status = repo.status;
  const info = repo.info;

  useEffect(() => {
    setFilterQuery("");
    setFilterExpanded(false);
    setCollapsedSections(new Set());
    setOpenDiff(null);
  }, [workspaceId]);

  useEffect(() => {
    if (!filterExpanded) return;
    filterInputRef.current?.focus();
    filterInputRef.current?.select();
  }, [filterExpanded]);

  const files = useMemo(() => status?.files ?? [], [status]);
  const query = filterQuery.trim().toLowerCase();
  const matches = (file: AcpGitChangedFile) => file.path.toLowerCase().includes(query);
  const groups = useMemo(() => {
    const conflicted = files.filter((file) => file.status === "conflicted");
    const staged = files.filter((file) => file.staged_status && file.status !== "conflicted");
    const unstaged = files.filter(
      (file) =>
        file.unstaged_status &&
        file.unstaged_status !== "untracked" &&
        file.status !== "conflicted",
    );
    const untracked = files.filter((file) => file.unstaged_status === "untracked");
    return { conflicted, staged, unstaged, untracked };
  }, [files]);
  const visible = {
    conflicted: groups.conflicted.filter(matches),
    staged: groups.staged.filter(matches),
    unstaged: groups.unstaged.filter(matches),
    untracked: groups.untracked.filter(matches),
  };
  const hasChanges =
    groups.staged.length + groups.unstaged.length + groups.untracked.length > 0;

  const toggleSection = (id: string) => {
    setCollapsedSections((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleDiff = (diff: OpenDiff) => {
    setOpenDiff((current) => (current?.key === diff.key ? null : diff));
  };

  const move = (action: "stage" | "unstage" | "discard", paths: string[]) =>
    repo.run(t(`workspace.git.${action}All`), () => changeAcpGitFiles(workspaceId, action, paths));

  /** Discarding cannot be taken back, so it is asked about first. */
  const discard = async (paths: string[], labels: string[]) => {
    const title =
      paths.length === 1
        ? t("workspace.git.discardTitle")
        : paths.length === 0
          ? t("workspace.git.discardAllTitle")
          : t("workspace.git.discardTitle");
    const description =
      paths.length === 1
        ? t("workspace.git.discardOneHint", { path: labels[0] ?? "" })
        : t("workspace.git.discardAllHint");
    if (!(await question.ask(title, description, t("workspace.git.discard")))) return;
    const ok = await move("discard", paths);
    void ok;
    setOpenDiff(null);
  };

  const ignore = (paths: string[]) =>
    repo.run(t("workspace.git.ignore"), () => ignoreAcpGitFiles(workspaceId, paths));

  const currentBranch = info?.branch ?? null;
  const detached = info !== null && !currentBranch;
  const anyVisible = Object.values(visible).some((list) => list.length > 0);

  return (
    <div data-testid="acp-workspace-git" className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {info === undefined ? (
        <div className="flex items-center gap-1.5 px-3 py-3 text-xs text-muted-foreground">
          <LoaderCircle className="size-3 motion-safe:animate-spin" />
          {t("workspace.gitLoading")}
        </div>
      ) : info === null ? (
        repo.loadError !== null ? (
          <div className="px-3 py-2">
            <GitReadError message={repo.loadError} onRetry={repo.reload} />
          </div>
        ) : (
          <div className="px-4 py-6">
            <AcpGitEmptyState
              heading={t("workspace.notGitRepo")}
              supportingText={t("workspace.git.initHint")}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="acp-git-init"
              className="mt-3"
              disabled={repo.busy !== null}
              onClick={() =>
                void repo.run(t("workspace.git.initialize"), () => initAcpGit(workspaceId))
              }
            >
              {t("workspace.git.initialize")}
            </Button>
          </div>
        )
      ) : (
        <>
          <div
            data-testid="source-control-header"
            className="flex h-9 shrink-0 items-center gap-1.5 border-b px-3"
          >
            <div className="flex min-w-0 flex-1 items-center gap-1.5">
              {detached ? (
                <span
                  data-testid="source-control-head-identity"
                  tabIndex={0}
                  title={t("workspace.detachedTooltip", { head: info.head_short })}
                  className="flex min-w-0 max-w-full items-center gap-1 rounded-sm text-[10.5px] leading-none font-medium outline-none focus-visible:ring-1 focus-visible:ring-ring"
                  style={{ color: "var(--git-decoration-modified)" }}
                >
                  <GitCommitHorizontal className="size-2.5 shrink-0" aria-hidden="true" />
                  <span className="min-w-0 truncate">
                    {t("workspace.detachedHead", { head: info.head_short })}
                  </span>
                </span>
              ) : (
                <span
                  data-testid="source-control-head-identity"
                  tabIndex={0}
                  title={t("workspace.currentBranch", { branch: currentBranch })}
                  className="block min-w-0 max-w-full truncate rounded-sm font-mono text-[10.5px] font-medium text-foreground/90 outline-none focus-visible:ring-1 focus-visible:ring-ring"
                >
                  {currentBranch}
                </span>
              )}
              {info.ahead != null && info.ahead > 0 ? (
                <span
                  className="shrink-0 text-[10px] tabular-nums text-muted-foreground"
                  title={t("workspace.aheadCount", { count: info.ahead })}
                >
                  ↑{info.ahead}
                </span>
              ) : null}
              {info.behind != null && info.behind > 0 ? (
                <span
                  className="shrink-0 text-[10px] tabular-nums text-muted-foreground"
                  title={t("workspace.behindCount", { count: info.behind })}
                >
                  ↓{info.behind}
                </span>
              ) : null}
            </div>
            <span className="shrink-0 text-[10px] tabular-nums text-muted-foreground">
              {t("workspace.dirtyCount", { count: info.dirty_count })}
            </span>
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              className="relative shrink-0"
              aria-label={
                query ? t("workspace.filterActive", { query: filterQuery }) : t("workspace.filterFiles")
              }
              title={
                query ? t("workspace.filterActive", { query: filterQuery }) : t("workspace.filterFiles")
              }
              aria-expanded={filterExpanded}
              onClick={() => setFilterExpanded((value) => !value)}
            >
              <Search className="size-3.5" />
              {query ? (
                <span className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-foreground" />
              ) : null}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              className="shrink-0"
              aria-label={t("workspace.reload")}
              title={t("workspace.reload")}
              data-testid="acp-git-refresh"
              onClick={repo.reload}
            >
              <RefreshCw className="size-3.5" />
            </Button>
          </div>

          {filterExpanded ? (
            <div className="flex items-center gap-1.5 border-b px-3 py-1.5">
              <div className="flex h-6 min-w-0 flex-1 items-center gap-1.5 rounded-md border border-input bg-background px-2">
                <Search className="size-3 shrink-0 text-muted-foreground/80" />
                <input
                  ref={filterInputRef}
                  data-testid="source-control-filter-input"
                  type="text"
                  value={filterQuery}
                  onChange={(event) => setFilterQuery(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key !== "Escape") return;
                    event.preventDefault();
                    setFilterQuery("");
                    setFilterExpanded(false);
                  }}
                  placeholder={t("workspace.filterPlaceholder")}
                  aria-label={t("workspace.filterPlaceholder")}
                  className="min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted-foreground"
                />
                <button
                  type="button"
                  aria-label={t("workspace.clearFilter")}
                  title={t("workspace.clearFilter")}
                  className="grid size-4 shrink-0 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
                  onClick={() => {
                    setFilterQuery("");
                    setFilterExpanded(false);
                  }}
                >
                  <X className="size-3" />
                </button>
              </div>
            </div>
          ) : null}

          <AcpGitTitleActions workspaceId={workspaceId} repo={repo} />
          <AcpGitCommitBox
            workspaceId={workspaceId}
            repo={repo}
            hasChanges={hasChanges}
            hasStaged={groups.staged.length > 0}
          />

          {repo.loadError !== null ? (
            <div className="px-3 pt-2">
              <GitReadError message={repo.loadError} onRetry={repo.reload} />
            </div>
          ) : null}

          <AcpGitSplitSections
            storageKey="autonomics.acp.gitSectionHeights.v2"
            sections={[
              ...(groups.conflicted.length > 0
                ? [
                    changeSection("merge", "mergeChanges", "merge", visible.conflicted),
                  ]
                : []),
              changeSection("staged", "stagedChanges", "staged", visible.staged),
              changeSection("changes", "changesSection", "unstaged", visible.unstaged),
              changeSection("untracked", "untrackedSection", "untracked", visible.untracked),
              {
                id: "graph",
                collapsed: collapsedSections.has("graph"),
                render: (height) => (
                  <AcpGitHistorySection
                    height={height}
                    collapsed={collapsedSections.has("graph")}
                    onToggle={() => toggleSection("graph")}
                    workspaceId={workspaceId}
                    repo={repo}
                    openDiff={openDiff}
                    onToggleDiff={toggleDiff}
                    onCheckout={(reference, detached) =>
                      void repo.run(t("workspace.git.checkout"), () =>
                        checkoutAcpGit(workspaceId, reference, detached),
                      )
                    }
                    onCreateBranch={(commit) => setFromCommit({ kind: "branch", commit })}
                    onCreateTag={(commit) => setFromCommit({ kind: "tag", commit })}
                    onCherryPick={(commit) =>
                      void repo.run(t("workspace.git.cherryPick"), () =>
                        cherryPickAcpGit(workspaceId, commit),
                      )
                    }
                    onDeleteRef={(reference) => void deleteRef(reference)}
                  />
                ),
              },
            ]}
          />

          {files.length > 0 && query !== "" && !anyVisible ? (
            <p className="px-4 py-3 text-xs text-muted-foreground">
              {t("workspace.noMatchingFilesHint", { query: filterQuery })}
            </p>
          ) : null}
        </>
      )}

      <GitPromptDialog
        open={fromCommit !== null}
        onOpenChange={(open) => {
          if (!open) setFromCommit(null);
        }}
        title={
          fromCommit?.kind === "tag" ? t("workspace.git.createTag") : t("workspace.git.createBranch")
        }
        fields={[
          { key: "name", label: t("workspace.git.nameLabel"), required: true },
          ...(fromCommit?.kind === "tag"
            ? [{ key: "message", label: t("workspace.git.messageLabel"), multiline: true }]
            : []),
        ]}
        submitLabel={
          fromCommit?.kind === "tag" ? t("workspace.git.createTag") : t("workspace.git.createBranch")
        }
        onSubmit={async (values) => {
          try {
            if (fromCommit?.kind === "tag") {
              await createAcpGitTag(workspaceId, {
                name: values.name ?? "",
                from: fromCommit.commit,
                message: values.message || null,
              });
            } else {
              await createAcpGitBranch(workspaceId, {
                name: values.name ?? "",
                from: fromCommit?.commit ?? null,
                checkout: true,
              });
            }
          } finally {
            repo.reload();
          }
        }}
      />
      {question.element}
    </div>
  );

  /** A reference pill's delete, asked about first. */
  async function deleteRef(reference: GitHistoryItemRef) {
    const isTag = reference.category === "tags";
    const remote = reference.category === "remote branches" ? reference.name.split("/")[0] : null;
    const name = remote ? reference.name.slice(remote.length + 1) : reference.name;
    const title = isTag
      ? t("workspace.git.deleteTagTitle", { name })
      : t("workspace.git.deleteBranchTitle", { name: reference.name });
    if (!(await question.ask(title, t("workspace.git.deleteBranchHint"), t("workspace.git.delete")))) {
      return;
    }
    await repo.run(t("workspace.git.delete"), async () => {
      if (isTag) await deleteAcpGitTag(workspaceId, { name });
      else {
        await deleteAcpGitBranch(
          workspaceId,
          remote ? { name, remote, force: true } : { name, force: true },
        );
      }
    });
  }

  /** One group of changed files as a view of the split. Empty or not, it
   * keeps its header, as the groups of VS Code's view do. */
  function changeSection(
    id: string,
    labelKey: string,
    side: GitChangeSide,
    entries: AcpGitChangedFile[],
  ) {
    return {
      id,
      collapsed: collapsedSections.has(id),
      entries,
      render: (height: number) => (
        <AcpGitChangeSection
          id={id}
          workspaceId={workspaceId}
          height={height}
          label={t(`workspace.${labelKey}`)}
          side={side}
          entries={entries}
          allPaths={({
            merge: groups.conflicted,
            staged: groups.staged,
            changes: groups.unstaged,
            untracked: groups.untracked,
          } as Record<string, AcpGitChangedFile[]>)[id]!.map((file) => file.path)}
          collapsed={collapsedSections.has(id)}
          onToggle={() => toggleSection(id)}
          openDiff={openDiff}
          onToggleDiff={toggleDiff}
          busy={repo.busy !== null}
          onStage={(paths) => move("stage", paths)}
          onUnstage={(paths) => move("unstage", paths)}
          onDiscard={(paths) => discard(paths, paths)}
          onIgnore={ignore}
          status={status}
        />
      ),
    };
  }
}

type DiffState = { key: string; loading: boolean; text: string | null; error: string | null };

/** The text of the diff under a row; it follows the working tree, so it is
 * read again whenever the status was reloaded or a retry is asked for. */
function useOpenDiff(
  workspaceId: string,
  openDiff: OpenDiff | null,
  reloadToken: unknown,
) {
  const [state, setState] = useState<DiffState | null>(null);
  const [nonce, setNonce] = useState(0);
  useEffect(() => {
    if (!openDiff) {
      setState(null);
      return;
    }
    let active = true;
    const current = openDiff;
    setState({ key: current.key, loading: true, text: null, error: null });
    const request = current.commit
      ? fetchAcpGitCommitDiff(workspaceId, current.commit, current.path)
      : fetchAcpGitFileDiff(workspaceId, current.path, current.side).then((result) => result?.diff ?? null);
    void request
      .then((text) => {
        if (active) setState({ key: current.key, loading: false, text, error: null });
      })
      .catch((cause) => {
        if (active) {
          setState({ key: current.key, loading: false, text: null, error: errorMessage(cause) });
        }
      });
    return () => {
      active = false;
    };
  }, [workspaceId, openDiff, reloadToken, nonce]);
  return { state: openDiff && state?.key === openDiff.key ? state : null, retry: () => setNonce((value) => value + 1) };
}

// One view of the split layout: a fixed header and a body that scrolls once
// the split gives it less height than its content. Both parts are measured so
// the split can hand out height; a view without body height keeps its header.
function AcpGitSplitView(props: {
  id: string;
  label: string;
  count: number;
  countTitle?: string;
  /** Total height handed out by the split; the header is taken out of it. */
  height: number;
  collapsed: boolean;
  onToggle: () => void;
  /** The group's inline actions, shown on hover next to its count. */
  actions?: ReactNode;
  scrollRef?: Ref<HTMLDivElement>;
  children: ReactNode;
}) {
  return (
    <div data-acp-git-section={props.id} className="flex min-h-0 flex-col" style={{ height: props.height }}>
      <div data-git-measure={`header:${props.id}`} className="shrink-0">
        <AcpGitSectionHeader
          label={props.label}
          count={props.count}
          countTitle={props.countTitle}
          collapsed={props.collapsed}
          onToggle={props.onToggle}
          actions={props.actions}
        />
      </div>
      {/* Always mounted so the split can measure the content; a zero-height
          view clips it instead of unmounting, which would keep state. */}
      <div ref={props.scrollRef} className="min-h-0 flex-1 overflow-auto">
        <div data-git-measure={`body:${props.id}`}>{props.children}</div>
      </div>
    </div>
  );
}

/** The inline actions of a group's header, as VS Code shows them on hover. */
function GroupAction(props: { label: string; onClick: () => void; disabled?: boolean; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-label={props.label}
      title={props.label}
      disabled={props.disabled}
      onClick={(event) => {
        event.stopPropagation();
        props.onClick();
      }}
      className="grid size-5 shrink-0 place-items-center rounded-sm text-muted-foreground opacity-0 transition-opacity group-hover/section:opacity-100 focus-visible:opacity-100 hover:bg-accent hover:text-foreground disabled:opacity-0"
    >
      {props.children}
    </button>
  );
}

function AcpGitChangeSection(props: {
  id: string;
  workspaceId: string;
  height: number;
  label: string;
  side: GitChangeSide;
  entries: AcpGitChangedFile[];
  /** Every path of the group, whatever the filter shows. */
  allPaths: string[];
  collapsed: boolean;
  onToggle: () => void;
  openDiff: OpenDiff | null;
  onToggleDiff: (diff: OpenDiff) => void;
  busy: boolean;
  onStage: (paths: string[]) => Promise<boolean>;
  onUnstage: (paths: string[]) => Promise<boolean>;
  onDiscard: (paths: string[]) => Promise<void>;
  onIgnore: (paths: string[]) => Promise<boolean>;
  status: ReturnType<typeof useGitRepository>["status"];
}) {
  const { t } = useTranslation("acp");
  const { id, side, entries } = props;
  const diff = useOpenDiff(props.workspaceId, props.openDiff?.key.startsWith(`${id}:`) ? props.openDiff : null, props.status);
  const scrollRef = useRef<HTMLDivElement>(null);
  const getItemKey = useCallback((index: number) => entries[index]!.path, [entries]);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: entries.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => GIT_CHANGE_ROW_HEIGHT,
    // A hidden tab reports zero height before its scroll viewport resizes.
    measureElement: (element) => element.offsetHeight || GIT_CHANGE_ROW_HEIGHT,
    getItemKey,
    overscan: 8,
    useFlushSync: false,
  });
  const keyOf = (entry: AcpGitChangedFile) => `${id}:${entry.path}`;
  const stageable = side === "unstaged" || side === "untracked";
  const actions =
    side === "merge" ? undefined : (
      <>
        {stageable ? (
          <>
            <GroupAction
              label={t("workspace.git.discardAll")}
              disabled={props.busy || props.allPaths.length === 0}
              onClick={() => void props.onDiscard(props.allPaths)}
            >
              <RotateCcw className="size-3" />
            </GroupAction>
            <GroupAction
              label={t("workspace.git.stageAll")}
              disabled={props.busy || props.allPaths.length === 0}
              onClick={() => void props.onStage(props.allPaths)}
            >
              <FilePenLine className="size-3" />
            </GroupAction>
          </>
        ) : null}
        {side === "staged" ? (
          <GroupAction
            label={t("workspace.git.unstageAll")}
            disabled={props.busy || props.allPaths.length === 0}
            onClick={() => void props.onUnstage(props.allPaths)}
          >
            <Trash2 className="size-3" />
          </GroupAction>
        ) : null}
      </>
    );
  return (
    <AcpGitSplitView
      id={id}
      label={props.label}
      count={props.entries.length}
      height={props.height}
      collapsed={props.collapsed}
      onToggle={props.onToggle}
      actions={actions}
      scrollRef={scrollRef}
    >
      <div className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map((row) => {
          const entry = entries[row.index]!;
          const key = keyOf(entry);
          const selected = props.openDiff?.key === key;
          return (
            <div
              key={row.key}
              data-index={row.index}
              ref={virtualizer.measureElement}
              className="absolute inset-x-0 top-0 flow-root"
              style={{ transform: `translateY(${row.start}px)` }}
            >
              <AcpGitChangeRow
                entry={entry}
                side={side}
                selected={selected}
                disabled={props.busy}
                onOpen={() => props.onToggleDiff({ key, path: entry.path, side: diffSideOf(side) })}
                onMove={(file) =>
                  void (side === "staged"
                    ? props.onUnstage([file.path])
                    : props.onStage([file.path]))
                }
                onDiscard={(file) => void props.onDiscard([file.path])}
                onIgnore={(file) => void props.onIgnore([file.path])}
                onCopyPath={(file) => void copyGitText(file.path)}
              />
              {selected ? (
                <AcpGitInlineDiff
                  loading={!diff.state || diff.state.loading}
                  text={diff.state?.text ?? null}
                  error={diff.state?.error ?? null}
                  onRetry={diff.retry}
                />
              ) : null}
            </div>
          );
        })}
      </div>
    </AcpGitSplitView>
  );
}

// Commit history with the swimlane graph. Pages grow from the default page
// up to the gateway's maximum; the backend clamps the limit.
const HISTORY_PAGE_STEP = 50;

function AcpGitHistorySection(props: {
  height: number;
  collapsed: boolean;
  onToggle: () => void;
  workspaceId: string;
  repo: GitRepository;
  openDiff: OpenDiff | null;
  onToggleDiff: (diff: OpenDiff) => void;
  onCheckout: (reference: string, detached: boolean) => void;
  onCreateBranch: (commit: string) => void;
  onCreateTag: (commit: string) => void;
  onCherryPick: (commit: string) => void;
  onDeleteRef: (reference: GitHistoryItemRef) => void;
}) {
  const { t } = props.repo;
  const { workspaceId, openDiff } = props;
  const [history, setHistory] = useState<AcpGitHistory | null | undefined>(undefined);
  const [limit, setLimit] = useState(HISTORY_PAGE_STEP);
  const [error, setError] = useState<string | null>(null);
  // The commit whose files are shown under its row.
  const expandedCommit = openDiff?.commit ?? null;

  useEffect(() => {
    setHistory(undefined);
    setLimit(HISTORY_PAGE_STEP);
  }, [workspaceId]);

  // Follows the status: every operation and refresh reloads it.
  const status = props.repo.status;
  useEffect(() => {
    if (!status) return;
    let active = true;
    setError(null);
    void fetchAcpWorkspaceGitHistory(workspaceId, limit)
      .then((result) => {
        if (active) setHistory(result);
      })
      .catch((cause) => {
        if (!active) return;
        setHistory(null);
        setError(errorMessage(cause));
      });
    return () => {
      active = false;
    };
  }, [workspaceId, status, limit]);

  const commits = history?.commits ?? [];
  const viewModels = useMemo(
    () =>
      toHistoryItemViewModels(
        commits,
        buildHistoryColorMap(
          commits.flatMap((commit) => commit.references),
          history?.current_ref,
          history?.remote_ref,
        ),
        history?.current_ref,
        history?.remote_ref,
      ),
    [history],
  );

  return (
    <AcpGitSplitView
      id="graph"
      label={t("workspace.graphSection")}
      count={viewModels.length}
      countTitle={history?.has_more ? t("workspace.moreCommits") : undefined}
      height={props.height}
      collapsed={props.collapsed}
      onToggle={props.onToggle}
    >
      {error !== null ? (
        <div className="px-3 py-2">
          <GitReadError message={error} onRetry={props.repo.reload} />
        </div>
      ) : history === undefined ? (
        <div className="flex items-center gap-1.5 px-3 py-3 text-xs text-muted-foreground">
          <LoaderCircle className="size-3 motion-safe:animate-spin" />
          {t("workspace.historyLoading")}
        </div>
      ) : viewModels.length === 0 ? (
        <AcpGitEmptyState
          heading={t("workspace.noCommits")}
          supportingText={t("workspace.noCommitsHint")}
        />
      ) : (
        <>
          <div data-testid="acp-git-history-graph">
            {viewModels.map((viewModel) => (
              <Fragment key={viewModel.historyItem.id}>
                <AcpGitHistoryRow
                  viewModel={viewModel}
                  expanded={expandedCommit === viewModel.historyItem.id}
                  onToggle={(commit) =>
                    props.onToggleDiff(
                      expandedCommit === commit
                        ? { key: "none", path: "", side: "all" }
                        : { key: `graph:${commit}`, path: "", side: "all", commit },
                    )
                  }
                  onCheckout={props.onCheckout}
                  onCreateBranch={props.onCreateBranch}
                  onCreateTag={props.onCreateTag}
                  onCherryPick={props.onCherryPick}
                  onDeleteRef={props.onDeleteRef}
                />
                {expandedCommit === viewModel.historyItem.id ? (
                  <AcpGitCommitFiles
                    workspaceId={workspaceId}
                    commit={viewModel.historyItem.id}
                    openDiff={openDiff}
                    onToggleDiff={props.onToggleDiff}
                  />
                ) : null}
              </Fragment>
            ))}
          </div>
          {history?.has_more ? (
            <div className="flex justify-center py-1.5">
              <Button
                variant="ghost"
                size="xs"
                onClick={() => setLimit((value) => value + HISTORY_PAGE_STEP)}
              >
                {t("workspace.loadMoreCommits")}
              </Button>
            </div>
          ) : null}
        </>
      )}
    </AcpGitSplitView>
  );
}

/** What a commit changed, shown under its row as VS Code's history item
 * details are; a file's diff opens under the file. */
function AcpGitCommitFiles(props: {
  workspaceId: string;
  commit: string;
  openDiff: OpenDiff | null;
  onToggleDiff: (diff: OpenDiff) => void;
}) {
  const { t } = useTranslation("acp");
  const [detail, setDetail] = useState<AcpGitCommitDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    setError(null);
    void fetchAcpGitCommit(props.workspaceId, props.commit)
      .then((result) => {
        if (active) setDetail(result);
      })
      .catch((cause) => {
        if (active) setError(errorMessage(cause));
      });
    return () => {
      active = false;
    };
  }, [props.workspaceId, props.commit]);
  const fileDiff = useOpenDiff(
    props.workspaceId,
    props.openDiff?.commit === props.commit && props.openDiff.path !== "" ? props.openDiff : null,
    detail,
  );
  return (
    <div data-testid="acp-git-commit-detail" className="ml-7 mr-3 mb-1 rounded-md border border-border/70">
      {error !== null ? (
        <pre className="overflow-auto px-2 py-1.5 font-mono text-[10px] whitespace-pre-wrap text-muted-foreground">
          {error}
        </pre>
      ) : detail === null ? (
        <div className="flex items-center gap-1.5 px-2 py-2 text-xs text-muted-foreground">
          <LoaderCircle className="size-3 motion-safe:animate-spin" />
          {t("workspace.historyLoading")}
        </div>
      ) : (
        <>
          <div className="border-b border-border/70 px-2 py-1.5">
            <div className="text-xs text-foreground">{detail.subject}</div>
            {detail.body ? (
              <pre className="mt-1 max-h-24 overflow-auto font-sans text-[11px] whitespace-pre-wrap text-muted-foreground">
                {detail.body}
              </pre>
            ) : null}
            <div className="mt-1 text-[11px] text-muted-foreground">
              {detail.author_name} · {detail.id.slice(0, 7)}
            </div>
          </div>
          {detail.files.map((file) => {
            const key = `graph:${props.commit}:${file.path}`;
            const selected = props.openDiff?.key === key;
            const { fileName, dir } = splitGitPath(file.path);
            const color = statusColor(file.status);
            return (
              <Fragment key={file.path}>
                <button
                  type="button"
                  data-testid="acp-git-commit-file"
                  data-commit-file={file.path}
                  aria-expanded={selected}
                  title={file.original_path ? `${file.original_path} → ${file.path}` : file.path}
                  className={cn(
                    "flex w-full cursor-pointer items-center gap-1.5 px-2 py-1 text-left hover:bg-accent",
                    selected && "bg-accent/60",
                  )}
                  onClick={() =>
                    props.onToggleDiff(
                      selected
                        ? { key: "none", path: "", side: "all" }
                        : { key, path: file.path, side: "all", commit: props.commit },
                    )
                  }
                >
                  <span className="min-w-0 flex-1 truncate text-xs">
                    <span className="text-foreground">{fileName}</span>
                    {dir ? <span className="ml-1.5 text-[11px] text-muted-foreground">{dir}</span> : null}
                  </span>
                  <AcpGitDiffLineCounts added={file.additions ?? undefined} removed={file.deletions ?? undefined} />
                  <span className="w-4 text-center text-[10px] font-bold" style={{ color }}>
                    {gitStatusLabel(file.status)}
                  </span>
                </button>
                {selected ? (
                  <AcpGitInlineDiff
                    loading={!fileDiff.state || fileDiff.state.loading}
                    text={fileDiff.state?.text ?? null}
                    error={fileDiff.state?.error ?? null}
                    onRetry={fileDiff.retry}
                  />
                ) : null}
              </Fragment>
            );
          })}
        </>
      )}
    </div>
  );
}

function GitReadError(props: { message: string; onRetry: () => void }) {
  const { t } = useTranslation("acp");
  return (
    <div className="flex flex-col gap-1 rounded-md border border-warning/30 bg-warning/10 px-3 py-2">
      <div className="flex items-start gap-2">
        <AlertTriangle className="mt-px size-4 shrink-0 text-warning" aria-hidden="true" />
        <span className="min-w-0 flex-1 text-xs text-foreground">
          {t("workspace.gitReadFailed")}
        </span>
      </div>
      {props.message ? (
        <pre className="max-h-24 overflow-auto font-mono text-[10px] break-words whitespace-pre-wrap text-muted-foreground">
          {props.message}
        </pre>
      ) : null}
      <div className="flex justify-end">
        <Button variant="outline" size="xs" onClick={props.onRetry}>
          {t("workspace.retry")}
        </Button>
      </div>
    </div>
  );
}
