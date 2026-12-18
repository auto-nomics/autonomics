// One commit row of the Source Control Graph, laid out after VS Code's
// `HistoryItemRenderer` and its `.label-container` ref badges: graph, commit
// subject/author, then reference pills.
//
// Its menu is `scm/historyItem/context`: Checkout (Detached), Create Branch,
// Create Tag, Cherry Pick, Copy Commit Hash and Message. A reference pill has
// the menu of `scm/historyItemRef/context`: Checkout, Delete Branch or Tag.
// Clicking the row shows what the commit changed.
import { useTranslation } from "react-i18next";
import { Cloud, GitBranch, Tag } from "lucide-react";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { AcpGitHistoryGraphSvg } from "./git-history-graph-svg";
import { graphColor } from "./git-history-graph-svg";
import type { GitHistoryItemRef, GitHistoryItemViewModel } from "./git-history-graph";

function RefIcon(props: { reference: GitHistoryItemRef }) {
  const category = props.reference.category;
  if (category === "tags") {
    return <Tag aria-hidden className="size-3 shrink-0" />;
  }
  if (category === "remote branches") {
    return <Cloud aria-hidden className="size-3 shrink-0" />;
  }
  return <GitBranch aria-hidden className="size-3 shrink-0" />;
}

type RefBadgeGroup = {
  color: string;
  references: GitHistoryItemRef[];
  showDescription: boolean;
};

function groupHistoryRefs(references: GitHistoryItemRef[]): RefBadgeGroup[] {
  if (references.length === 0) return [];
  const sorted = references.slice().sort((a, b) => {
    if (a.color && !b.color) return -1;
    if (!a.color && b.color) return 1;
    return 0;
  });
  const groups: RefBadgeGroup[] = [];
  const first = sorted[0]!;
  if (first.color) {
    // The first colored reference shows its name, as in VS Code.
    groups.push({
      color: first.color,
      references: [first],
      showDescription: true,
    });
  }
  const renderedFirst = first.color ? 1 : 0;
  const rest = sorted.slice(renderedFirst).filter((ref) => ref.color !== undefined);
  for (const ref of rest) {
    const color = ref.color!;
    const existing = groups.find(
      (group) =>
        !group.showDescription &&
        group.color === color &&
        group.references[0]!.category === ref.category,
    );
    if (existing) {
      existing.references.push(ref);
    } else {
      groups.push({ color, references: [ref], showDescription: false });
    }
  }
  return groups;
}

export function AcpGitHistoryRow(props: {
  viewModel: GitHistoryItemViewModel;
  /** The row's commit details are shown under it. */
  expanded?: boolean;
  onToggle?: (id: string) => void;
  onCheckout: (reference: string, detached: boolean) => void;
  onCreateBranch: (commit: string) => void;
  onCreateTag: (commit: string) => void;
  onCherryPick: (commit: string) => void;
  onDeleteRef: (reference: GitHistoryItemRef) => void;
}) {
  const { t } = useTranslation("acp");
  const { viewModel } = props;
  const item = viewModel.historyItem;
  const isHead = viewModel.kind === "HEAD";
  const badges = groupHistoryRefs(item.references);
  const title = [
    item.subject,
    item.author,
    item.short_id,
    `${item.stats.insertions} insertions(+), ${item.stats.deletions} deletions(-)`,
  ]
    .filter(Boolean)
    .join(" · ");
  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      // Without the clipboard the text is at least in the row's title.
    }
  };

  const row = (
    <div
      data-testid="acp-git-history-commit"
      data-commit-id={item.id}
      data-current={isHead ? "true" : undefined}
      aria-expanded={props.expanded ?? false}
      title={title}
      className="group flex min-h-[22px] cursor-pointer items-center pr-3 hover:bg-accent/60"
      onClick={() => props.onToggle?.(item.id)}
    >
      <div className="flex shrink-0 items-center pl-2">
        <AcpGitHistoryGraphSvg viewModel={viewModel} />
      </div>
      <div className="ml-1 flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden">
        <span
          className={cn(
            "min-w-0 flex-1 truncate text-xs text-foreground",
            isHead && "font-semibold",
          )}
        >
          {item.subject}
        </span>
        {item.author ? (
          <span className="max-w-[88px] shrink-0 truncate text-[11px] text-muted-foreground">
            {item.author}
          </span>
        ) : null}
      </div>
      {badges.length > 0 ? (
        <div className="ml-1 flex shrink-0 items-center gap-1">
          {badges.map((badge) => {
            const first = badge.references[0]!;
            return (
              <DropdownMenu key={`${badge.color}-${badge.references.map((ref) => ref.id).join(",")}`}>
                <DropdownMenuTrigger
                  render={
                    <span
                      data-testid="acp-git-history-ref"
                      tabIndex={0}
                      title={badge.references.map((ref) => ref.name).join(", ")}
                      className="flex cursor-pointer items-center rounded-[10px] leading-[18px] text-[var(--background)]"
                      style={{ backgroundColor: graphColor(badge.color as never) }}
                    >
                      <span className="flex items-center gap-0.5 px-1">
                        <RefIcon reference={first} />
                        {badge.references.length > 1 ? (
                          <span className="text-xs font-medium tabular-nums">
                            {badge.references.length}
                          </span>
                        ) : null}
                      </span>
                      {badge.showDescription ? (
                        <span className="max-w-[100px] truncate pr-1.5 text-xs">
                          {first.name}
                        </span>
                      ) : null}
                    </span>
                  }
                />
                <DropdownMenuContent align="end" data-testid="acp-git-history-ref-menu">
                  {first.category === "branches" ? (
                    <DropdownMenuItem
                      onClick={(event) => {
                        event.stopPropagation();
                        props.onCheckout(first.name, false);
                      }}
                    >
                      {t("workspace.git.checkout")}
                    </DropdownMenuItem>
                  ) : null}
                  <DropdownMenuItem
                    variant="destructive"
                    disabled={first.category === "tags" || isHead}
                    onClick={(event) => {
                      event.stopPropagation();
                      props.onDeleteRef(first);
                    }}
                  >
                    {first.category === "tags"
                      ? t("workspace.git.deleteTag")
                      : t("workspace.git.deleteBranch")}
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            );
          })}
        </div>
      ) : null}
    </div>
  );

  return (
    <ContextMenu>
      <ContextMenuTrigger render={row} />
      <ContextMenuContent data-testid="acp-git-commit-menu">
        <ContextMenuItem onClick={() => props.onCheckout(item.id, true)}>
          {t("workspace.git.checkoutDetached")}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => props.onCreateBranch(item.id)}>
          {t("workspace.git.createBranch")}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => props.onCreateTag(item.id)}>
          {t("workspace.git.createTag")}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => props.onCherryPick(item.id)}>
          {t("workspace.git.cherryPick")}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem onClick={() => void copy(item.id)}>
          {t("workspace.git.copyHash")}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => void copy(item.subject)}>
          {t("workspace.git.copyMessage")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
