// The workspace tab of the ACP sidebar: each workspace with the sessions
// opened in it under it. The sessions in no workspace have their own tab.
import { Fragment, type ReactNode } from "react";
import { ChevronDown, ChevronRight, Folder, FolderOpen, GitFork } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/badge";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { AgentStatusIcon, leafName } from "@/features/agent";
import { cn } from "@/lib/utils";
import type { AcpWorkspace, SessionSummary } from "./acp-types";
import { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
import { acpAgentStatus } from "./acp-transcript";

export type AcpWorkspaceGroup = { workspace: AcpWorkspace; sessions: SessionSummary[] };

/** What resolves a session row's harness icon: the configured harnesses. */
export type AcpHarnessLookup = Parameters<typeof resolveHarnessIconProps>[1];

/** One session row: the same shape and context menu as the agent list. */
export function AcpSessionRow(props: {
  session: SessionSummary;
  active: boolean;
  /** Indented under a workspace rather than listed at the top level. */
  nested?: boolean;
  harnesses: AcpHarnessLookup;
  onOpen: (session: SessionSummary) => void;
  onStop: (session: SessionSummary) => void;
  onDelete: (session: SessionSummary) => void;
}) {
  const { t } = useTranslation("acp");
  const { session } = props;
  return (
    <ContextMenu>
      <ContextMenuTrigger render={
        <button
          type="button"
          role="listitem"
          aria-label={t("sidebar.openSession", { title: session.title, status: t(`status.${session.status}`) })}
          aria-current={props.active ? "true" : undefined}
          data-acp-session-row={session.id}
          data-context-drop={`acp:${session.id}`}
          data-workspace={session.workspace_id ?? ""}
          className={cn("flex w-full items-start gap-2 rounded-sm py-1.5 text-left text-xs text-muted-foreground hover:bg-accent hover:text-foreground", props.nested ? "pl-6 pr-2" : "px-2", props.active && "bg-accent text-foreground")}
          onClick={() => props.onOpen(session)}
        >
          <span className="mt-0.5 shrink-0">
            <AgentStatusIcon status={acpAgentStatus(session.status)} />
          </span>
          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="flex min-w-0 items-center gap-1.5">
              <AcpAgentIcon {...resolveHarnessIconProps(session, props.harnesses)} variant="inline" size={13} />
              {session.forked_from && <GitFork aria-hidden className="size-3 shrink-0 text-muted-foreground" />}
              <span className="min-w-0 flex-1 truncate text-[13px] font-medium text-foreground/90 md:text-xs md:text-inherit">{session.title}</span>
              {session.pending_permissions_count > 0 && (
                <Badge variant="destructive" className="h-4 shrink-0 px-1 text-[10px]">
                  {session.pending_permissions_count}
                </Badge>
              )}
            </span>
            <span className="flex min-w-0 items-center gap-1 text-[11px] md:text-[10px] tabular-nums text-muted-foreground/80">
              <span className="truncate">{session.harness_name}</span>
              <span aria-hidden>·</span>
              <span className="truncate">{leafName(session.cwd || "") || session.cwd}</span>
            </span>
          </span>
        </button>
      } />
      <ContextMenuContent>
        <ContextMenuItem disabled={!session.live} onClick={() => props.onStop(session)}>
          {t("sidebar.stopProcess")}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem variant="destructive" onClick={() => props.onDelete(session)}>
          {t("sidebar.deleteSession")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

export function AcpWorkspaceTree(props: {
  groups: AcpWorkspaceGroup[];
  /** Per workspace, whether the user flipped it away from its default. */
  toggled: Record<string, boolean | undefined>;
  onToggle: (workspaceId: string) => void;
  onInspect: (workspaceId: string) => void;
  inspectedWorkspaceId: string | null;
  activeSessionId: string | null;
  harnesses: AcpHarnessLookup;
  /** A session row, indented under its workspace. */
  renderSession: (session: SessionSummary) => ReactNode;
  /** Unfolds the harness picker; picking one starts a session here outright. */
  renderNewSessionPicker: (workspace: AcpWorkspace) => ReactNode;
  onNewWorktree: (workspace: AcpWorkspace) => void;
  /** Shown at the right end of the section heading: the ways to add one. */
  actions?: ReactNode;
}) {
  const { t } = useTranslation("acp");
  const expanded = (group: AcpWorkspaceGroup) =>
    // Open while it has sessions to show; a workspace none ran in yet starts closed.
    props.toggled[group.workspace.id] ?? group.sessions.length > 0;
  return (
    <div>
      <div className="mb-1 flex items-center justify-between px-1">
        <span className="text-[11px] font-medium text-muted-foreground uppercase">
          {t("sidebar.workspacesSection")} ({props.groups.length})
        </span>
        <span className="flex items-center gap-0.5">{props.actions}</span>
      </div>
      <div role="tree" aria-label={t("sidebar.workspacesSection")} data-testid="acp-workspace-tree">
        {props.groups.map((group) => {
          const { workspace } = group;
          const open = expanded(group);
          const Icon = workspace.kind === "worktree" ? GitFork : open ? FolderOpen : Folder;
          return (
            <div key={workspace.id} role="treeitem" aria-expanded={open} data-acp-workspace-row={workspace.id}>
              <ContextMenu>
                <ContextMenuTrigger render={
                  <div
                    className={cn(
                      "group flex w-full items-center gap-1 rounded-sm pr-1 text-left text-xs",
                      props.inspectedWorkspaceId === workspace.id ? "bg-accent text-foreground" : "text-muted-foreground hover:bg-accent hover:text-foreground",
                    )}
                  >
                    <button
                      type="button"
                      aria-label={open ? t("sidebar.collapseWorkspace", { name: workspace.name }) : t("sidebar.expandWorkspace", { name: workspace.name })}
                      className="grid size-5 shrink-0 place-items-center rounded-sm hover:text-foreground"
                      onClick={() => props.onToggle(workspace.id)}
                    >
                      {open ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}
                    </button>
                    <button
                      type="button"
                      className={cn("flex min-w-0 flex-1 items-center gap-1.5 rounded-sm py-1.5 text-left", workspace.archived && "opacity-60")}
                      title={workspace.root_path}
                      data-acp-workspace-open={workspace.id}
                      onClick={() => props.onInspect(workspace.id)}
                    >
                      <Icon aria-hidden className="size-3.5 shrink-0" />
                      <span className="min-w-0 flex-1 truncate font-medium">{workspace.name}</span>
                      <Badge variant="outline" className="shrink-0 px-1 py-0 text-[9px]">{t(`workspace.kind.${workspace.kind}`)}</Badge>
                      <span className="shrink-0 text-[10px] tabular-nums text-muted-foreground/80">{group.sessions.length}</span>
                    </button>
                    {props.renderNewSessionPicker(workspace)}
                  </div>
                } />
                <ContextMenuContent>
                  <ContextMenuItem onClick={() => props.onInspect(workspace.id)}>{t("sidebar.openWorkspace")}</ContextMenuItem>
                  <ContextMenuItem onClick={() => props.onNewWorktree(workspace)}>{t("workspace.newWorktree")}</ContextMenuItem>
                </ContextMenuContent>
              </ContextMenu>
              {open && (
                <div role="group" className="ml-2 border-l">
                  {group.sessions.length === 0 ? (
                    <button
                      type="button"
                      className="w-full rounded-sm px-2 py-1 text-left text-[11px] text-muted-foreground/80 hover:text-foreground"
                      onClick={() => props.onInspect(workspace.id)}
                    >
                      {t("sidebar.workspaceNoSessions")}
                    </button>
                  ) : (
                    group.sessions.map((session) => (
                      <Fragment key={session.id}>{props.renderSession(session)}</Fragment>
                    ))
                  )}
                </div>
              )}
            </div>
          );
        })}
      </div>

    </div>
  );
}
