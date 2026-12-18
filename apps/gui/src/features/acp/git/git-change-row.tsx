// One changed-file row, after VS Code's resource rows of the Source Control
// view: a file icon tinted by status, name and directory hint, line counts,
// the status letter, and on hover the row's inline actions (open the diff,
// stage or unstage, discard). The right-click menu lists the same actions
// with "Add to .gitignore" and copying the path.
import { useTranslation } from "react-i18next";
import { Eye, FilePenLine, RotateCcw, Trash2 } from "lucide-react";
import { FileEntryIcon } from "@/components/file-manager/file-icon";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { cn } from "@/lib/utils";
import type { AcpGitChangedFile } from "./git-api";
import { AcpGitDiffLineCounts } from "./git-diff-line-counts";
import { gitStatusColor, gitStatusLabel, splitGitPath } from "./git-status";

/** Which group a file is listed in, and so which two of its versions the
 * row's diff compares and which action moves it out of the group. */
export type GitChangeSide = "merge" | "staged" | "unstaged" | "untracked";

/** The status a row shows: the one that belongs to its group. */
export function sideStatus(entry: AcpGitChangedFile, side: GitChangeSide): string {
  if (side === "staged") return entry.staged_status ?? entry.status;
  if (side === "merge") return "conflicted";
  return entry.unstaged_status ?? entry.status;
}

export function sideCounts(entry: AcpGitChangedFile, side: GitChangeSide) {
  if (side === "staged") {
    return { added: entry.staged_additions ?? undefined, removed: entry.staged_deletions ?? undefined };
  }
  return { added: entry.additions ?? undefined, removed: entry.deletions ?? undefined };
}

export const CONFLICT_COLOR = "var(--warning)";

export function statusColor(status: string): string {
  return status === "conflicted" ? CONFLICT_COLOR : gitStatusColor(status);
}

export function AcpGitChangeRow(props: {
  entry: AcpGitChangedFile;
  side: GitChangeSide;
  selected: boolean;
  disabled?: boolean;
  onOpen: (entry: AcpGitChangedFile) => void;
  /** Stage, for the rows that can be staged; unstage, for the staged ones. */
  onMove: (entry: AcpGitChangedFile) => void;
  onDiscard: (entry: AcpGitChangedFile) => void;
  onIgnore: (entry: AcpGitChangedFile) => void;
  onCopyPath: (entry: AcpGitChangedFile) => void;
}) {
  const { t } = useTranslation("acp");
  const { entry, side, selected } = props;
  const { fileName, dir } = splitGitPath(entry.path);
  const status = sideStatus(entry, side);
  const statusName =
    status === "conflicted"
      ? t("workspace.fileStatus.conflicted", { defaultValue: "Conflict" })
      : t(`workspace.fileStatus.${status}`, { defaultValue: status });
  const color = statusColor(status);
  const { added, removed } = sideCounts(entry, side);
  const moveLabel = side === "staged" ? t("workspace.git.unstage") : t("workspace.git.stage");
  const MoveIcon = side === "staged" ? Trash2 : FilePenLine;
  const actionClass =
    "grid size-5 shrink-0 place-items-center rounded-sm text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 hover:bg-accent hover:text-foreground";
  const stop = (action: () => void) => (event: React.MouseEvent) => {
    event.stopPropagation();
    action();
  };

  // A row, not a button: it holds the inline action buttons.
  const row = (
    <div
      role="button"
      tabIndex={0}
      data-testid="source-control-entry"
      data-source-control-path={entry.path}
      data-source-control-area={side}
      data-current={selected ? "true" : undefined}
      aria-expanded={selected}
      aria-label={`${entry.path} (${statusName})`}
      title={entry.original_path ? `${entry.original_path} → ${entry.path}` : entry.path}
      className={cn(
        "group relative flex w-full cursor-pointer items-center gap-1.5 py-1 pr-3 pl-3 text-left transition-colors",
        selected ? "bg-accent/60" : "hover:bg-accent",
      )}
      onClick={() => props.onOpen(entry)}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          props.onOpen(entry);
        }
      }}
    >
      <FileEntryIcon
        path={entry.path}
        isDir={false}
        className="size-3.5 shrink-0"
        style={{ color }}
      />
      <span className="min-w-0 flex-1 truncate text-xs">
        <span className="text-foreground">
          {entry.original_path ? <span className="text-muted-foreground">{entry.original_path} → </span> : null}
          {fileName}
        </span>
        {dir ? <span className="ml-1.5 text-[11px] text-muted-foreground">{dir}</span> : null}
      </span>
      <span className="flex shrink-0 items-center gap-0.5">
        <AcpGitDiffLineCounts added={added} removed={removed} />
        <span className="w-4 text-center text-[10px] font-bold" style={{ color }}>
          {status === "conflicted" ? "!" : gitStatusLabel(status)}
        </span>
        <span className="flex items-center" data-testid="source-control-inline-actions">
          {side !== "merge" ? (
            <button
              type="button"
              aria-label={moveLabel}
              title={moveLabel}
              disabled={props.disabled}
              data-git-action={side === "staged" ? "unstage" : "stage"}
              className={actionClass}
              onClick={stop(() => props.onMove(entry))}
            >
              <MoveIcon className="size-3" />
            </button>
          ) : null}
          {side === "unstaged" || side === "untracked" ? (
            <button
              type="button"
              aria-label={t("workspace.git.discard")}
              title={t("workspace.git.discard")}
              disabled={props.disabled}
              data-git-action="discard"
              className={actionClass}
              onClick={stop(() => props.onDiscard(entry))}
            >
              <RotateCcw className="size-3" />
            </button>
          ) : null}
        </span>
      </span>
    </div>
  );

  return (
    <ContextMenu>
      <ContextMenuTrigger render={row} />
      <ContextMenuContent data-testid="acp-git-row-menu">
        <ContextMenuItem onClick={() => props.onOpen(entry)}>
          <Eye className="size-3.5" />
          {t("workspace.git.openChanges")}
        </ContextMenuItem>
        {side !== "merge" ? (
          <ContextMenuItem disabled={props.disabled} onClick={() => props.onMove(entry)}>
            {moveLabel}
          </ContextMenuItem>
        ) : null}
        {side === "unstaged" || side === "untracked" ? (
          <ContextMenuItem
            variant="destructive"
            disabled={props.disabled}
            data-git-action="discard"
            onClick={() => props.onDiscard(entry)}
          >
            {t("workspace.git.discard")}
          </ContextMenuItem>
        ) : null}
        {side === "unstaged" || side === "untracked" ? (
          <ContextMenuItem onClick={() => props.onIgnore(entry)}>
            {t("workspace.git.ignore")}
          </ContextMenuItem>
        ) : null}
        <ContextMenuSeparator />
        <ContextMenuItem onClick={() => props.onCopyPath(entry)}>
          {t("workspace.git.copyPath")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

