import { memo, type MouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, CircleAlert, Download, Loader2, Pencil, Trash2 } from "lucide-react";
import { toast } from "sonner";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { FileType, getFileType } from "@/components/reui/file-type";
import { cn } from "@/lib/utils";
import { FileEntryIcon } from "./file-icon";
import { leafName, type DirCacheEntry, type FlatNode, type FileTreeNode } from "./tree";
import type { FileManagerSource, FileTreeDecoration } from "./types";

export const FILE_TREE_ROW_HEIGHT = 26;

function formatSize(bytes?: number): string {
  if (bytes == null || !Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1024) return `${bytes} B`;

  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}

const modifiedFormatter = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "short",
});

function formatModified(timestamp?: number | null): string {
  if (timestamp == null) return "";
  const date = new Date(timestamp * 1000);
  return Number.isNaN(date.getTime()) ? "" : modifiedFormatter.format(date);
}

interface FileTreeRowProps {
  node: FileTreeNode;
  showFileDetails?: boolean;
  decoration?: FileTreeDecoration;
  id: string;
  index: number;
  top: number;
  isSelected: boolean;
  isDirExpanded: boolean;
  dirState?: DirCacheEntry;
  writable: boolean;
  dropTarget: boolean;
  source: FileManagerSource;
  openFilesOnClick?: boolean;
  onClick: (node: FlatNode) => void;
  onOpen: (node: FlatNode) => void;
  onContextSelect: (node: FlatNode) => void;
  onToggle: (event: MouseEvent, node: FlatNode) => void;
  onRename: (node: FlatNode) => void;
  onDelete: (node: FlatNode) => void;
}

export const FileTreeRow = memo(function FileTreeRow({
  node, showFileDetails, decoration, id, index, top, isSelected, isDirExpanded, dirState, writable,
  dropTarget, source, openFilesOnClick, onClick, onOpen, onContextSelect,
  onToggle, onRename, onDelete,
}: FileTreeRowProps) {
  const { t } = useTranslation("file-manager");
  const name = leafName(node.path);
  const modified = showFileDetails ? formatModified(node.entry.modifiedAt) : "";
  const loading = Boolean(dirState?.loading);
  const loadError = dirState?.error ?? null;
  const protectedEntry = node.entry.writable === false;
  const rowDrop = node.entry.isDir ? node.path : node.parentPath;
  const hasDownload = !node.entry.isDir && Boolean(source.download);
  const hasRename = writable && Boolean(source.rename);
  const hasDelete = writable && Boolean(source.delete);
  const hasMenu = hasDownload || hasRename || hasDelete;
  const rowButton = (
    <button
      type="button"
      role="treeitem"
      id={id}
      tabIndex={-1}
      aria-level={node.depth + 1}
      aria-posinset={node.position}
      aria-setsize={node.siblingCount}
      aria-expanded={node.entry.isDir && !node.searchResult ? isDirExpanded : undefined}
      aria-selected={isSelected}
      data-file-row={node.path}
      data-file-id={`:/${node.path}`}
      data-file-explorer-drop-dir={rowDrop}
      className={cn(
        "flex w-full items-center gap-1 px-2 text-left text-xs outline-none transition-colors focus-visible:bg-accent",
        isSelected
          ? "bg-accent text-accent-foreground"
          : "hover:bg-accent/60 hover:text-foreground",
        protectedEntry && "text-muted-foreground",
      )}
      style={{ height: FILE_TREE_ROW_HEIGHT }}
      onClick={(event) => {
        if (event.detail <= 1 || !openFilesOnClick || node.entry.isDir) onClick(node);
      }}
      onDoubleClick={() => {
        if (!openFilesOnClick || node.entry.isDir) onOpen(node);
      }}
      onContextMenu={(event) => {
        if (!hasMenu) {
          event.preventDefault();
          return;
        }
        if (!isSelected) {
          onContextSelect(node);
        }
      }}
    >
      {node.depth > 0 && (
        <span
          aria-hidden
          className="-mr-1 h-full shrink-0"
          style={{
            width: node.depth * 16,
            backgroundImage: "linear-gradient(to right, var(--border) 1px, transparent 1px)",
            backgroundSize: "16px 100%",
            backgroundPosition: "6px 0",
          }}
        />
      )}
      {node.searchResult ? (
        <span className="size-3 shrink-0" />
      ) : node.entry.isDir ? (
        <span
          role="button"
          tabIndex={-1}
          aria-label={isDirExpanded ? t("collapseFolder") : t("expandFolder")}
          className="grid size-3 shrink-0 place-items-center rounded-sm text-muted-foreground hover:text-foreground"
          onClick={(event) => onToggle(event, node)}
        >
          <ChevronRight
            aria-hidden
            className={cn(
              "size-3 transition-transform",
              isDirExpanded && "rotate-90",
            )}
          />
        </span>
      ) : (
        <span className="size-3 shrink-0" />
      )}
      {loading ? (
        <Loader2 aria-hidden className="size-4.5 shrink-0 animate-spin text-muted-foreground" />
      ) : loadError ? (
        <CircleAlert aria-hidden className="size-4.5 shrink-0 text-destructive" />
      ) : node.entry.isDir ? (
        <FileEntryIcon path={node.path} isDir open={isDirExpanded} className="size-4.5" />
      ) : (
        <FileType type={getFileType(name)} size="mini" aria-hidden />
      )}
      <span className="min-w-0 flex-1 truncate">
        {name}
        {node.searchResult && node.parentPath ? (
          <span className="ml-1.5 text-[10px] text-muted-foreground">
            {node.parentPath}
          </span>
        ) : null}
      </span>
      {loadError ? (
        <span className="w-0 flex-1 truncate text-destructive" title={loadError}>
          {loadError}
        </span>
      ) : null}
      {decoration && (
        <span
          className="w-4 shrink-0 text-center text-[10px] font-semibold"
          style={{ color: decoration.color }}
          title={decoration.label}
          aria-label={decoration.label}
          role="img"
          data-file-decoration={decoration.badge}
        >
          {decoration.badge}
        </span>
      )}
      {showFileDetails && (
        <>
          <span className="w-16 shrink-0 truncate text-right text-[10px] tabular-nums text-muted-foreground" data-file-size>
            {node.entry.isDir ? "" : formatSize(node.entry.size)}
          </span>
          <span className="w-28 shrink-0 truncate text-right text-[10px] tabular-nums text-muted-foreground sm:w-40" title={modified || undefined} data-file-modified>
            {modified}
          </span>
        </>
      )}
    </button>
  );
  return (
    <div
      role="none"
      data-index={index}
      className={cn(
        "absolute left-0 right-0",
        dropTarget && "bg-accent/60",
      )}
      style={{ transform: `translateY(${top}px)` }}
    >
      {hasMenu ? (
        <ContextMenu>
          <ContextMenuTrigger render={rowButton} />
          <ContextMenuContent data-testid="file-manager-context-menu">
            {hasDownload && (
              <ContextMenuItem
                onClick={() => {
                  void Promise.resolve()
                    .then(() => source.download?.(node.path))
                    .catch((cause) => toast.error(cause instanceof Error ? cause.message : String(cause)));
                }}
              >
                <Download className="size-3.5" />
                {t("download")}
              </ContextMenuItem>
            )}
            {hasRename && (
              <ContextMenuItem onClick={() => onRename(node)}>
                <Pencil className="size-3.5" />
                {t("rename")}
              </ContextMenuItem>
            )}
            {hasDelete && (
              <>
                {(hasRename || hasDownload) && <ContextMenuSeparator />}
                <ContextMenuItem variant="destructive" onClick={() => onDelete(node)}>
                  <Trash2 className="size-3.5" />
                  {t("delete")}
                </ContextMenuItem>
              </>
            )}
          </ContextMenuContent>
        </ContextMenu>
      ) : (
        rowButton
      )}
    </div>
  );
});
