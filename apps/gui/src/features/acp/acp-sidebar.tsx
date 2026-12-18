import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  List,
  FolderOpen,
  FolderPlus,
  FolderTree,
  RefreshCw,
  Settings2,
  ShieldAlert,
  SlidersHorizontal,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { HoverCard, HoverCardContent, HoverCardTrigger } from "@/components/ui/hover-card";
import { ScrollArea } from "@/components/ui/scroll-area";
import { useActiveEditorContext } from "@/app/workbench/active-editor-context";
import { useContainerSidebar } from "@/components/ui/container-sidebar";
import { cn } from "@/lib/utils";
import { deleteAcpSession, stopAcpSession } from "./acp-api";
import {
  closeAcpSessionTab,
  ensureAcpLoaded,
  openAcpHarnessesTab,
  openAcpSessionTab,
  openAcpWorkspaceTab,
  refreshAcpOverview,
  useAcpState,
} from "./acp-store";
import { AcpInspector, reportAcpError, reportAcpSessionError } from "./acp-inspector";
import { AcpSessionRow, AcpWorkspaceTree } from "./acp-workspace-tree";
import type { AcpWorkspace } from "./acp-types";
import { NewAcpWorktreeDialog, NewAcpWorkspaceDialog } from "./acp-workspace-dialogs";
import { AcpHarnessPicker } from "./acp-harness-picker";
import { ensureAcpWorkspacesLoaded, refreshAcpWorkspaces, useAcpWorkspaces } from "./acp-workspace-store";


type SidebarView = "list" | "workspaces" | "overview";

const SIDEBAR_TABS = [
  { id: "workspaces", labelKey: "sidebar.tabs.workspaces", icon: FolderTree },
  { id: "list", labelKey: "sidebar.tabs.list", icon: List },
  { id: "overview", labelKey: "sidebar.tabs.overview", icon: SlidersHorizontal },
] as const;

import { NewAcpSessionDialog } from "./acp-launch-dialog";

export { NewAcpSessionDialog };

export function AcpSidebar(props: {
  headerEnd?: ReactNode;
  sessionId?: string | null;
  focusWorkspaceId?: string | null;
  focusWorkspaceNonce?: number;
}) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const { editor } = useActiveEditorContext();
  const { closeIfDrawer } = useContainerSidebar();
  const [view, setView] = useState<SidebarView>("workspaces");
  const [newOpen, setNewOpen] = useState(false);
  const [creatingHarnessId, setCreatingHarnessId] = useState<string | null>(null);
  const [inspectedWorkspaceId, setInspectedWorkspaceId] = useState<string | null>(null);
  const [toggled, setToggled] = useState<Record<string, boolean | undefined>>({});
  const [newWorkspaceKind, setNewWorkspaceKind] = useState<"managed" | "local" | null>(null);
  const [worktreeParent, setWorktreeParent] = useState<AcpWorkspace | null>(null);
  const [newWorkspaceId, setNewWorkspaceId] = useState<string | undefined>(undefined);
  const workspaceState = useAcpWorkspaces();
  const inspectedSessionId =
    props.sessionId !== undefined
      ? props.sessionId
      : editor?.kind === "acp-session"
        ? String(editor.params.sessionId ?? "") || null
        : null;
  // In a session tab the settings inspector lives in the right-hand sidebar,
  // so the navigation sidebar keeps only the workspace tree and session list.
  const sessionScoped = props.sessionId !== undefined;
  const tabs = sessionScoped
    ? SIDEBAR_TABS.filter((tab) => tab.id !== "overview")
    : SIDEBAR_TABS;

  useEffect(() => {
    ensureAcpLoaded();
    void ensureAcpWorkspacesLoaded();
  }, []);

  // A palette pick (or other opener) focuses one workspace in the inspector.
  useEffect(() => {
    if (!props.focusWorkspaceId || !props.focusWorkspaceNonce) return;
    setInspectedWorkspaceId(props.focusWorkspaceId);
    setView("overview");
  }, [props.focusWorkspaceId, props.focusWorkspaceNonce]);

  const activeSessionId = editor?.kind === "acp-session" ? String(editor.params.sessionId ?? "") : null;
  // The workspace tab hangs each workspace's sessions under it.
  const groups = useMemo(
    () =>
      (workspaceState.workspaces ?? []).map((workspace) => ({
        workspace,
        sessions: acp.sessions.filter((session) => session.workspace_id === workspace.id),
      })),
    [workspaceState.workspaces, acp.sessions],
  );

  // A one-click session runs where the user is: the active session's workspace, else the harness default.
  const activeWorkspace = useMemo(() => {
    const session = acp.sessions.find((item) => item.id === activeSessionId);
    if (session?.workspace_id) {
      const bound = (workspaceState.workspaces ?? []).find((item) => item.id === session.workspace_id);
      if (bound) return bound;
    }
    return undefined;
  }, [acp.sessions, activeSessionId, workspaceState.workspaces]);

  const openCustomDialog = (workspaceId?: string) => {
    setNewWorkspaceId(workspaceId);
    setNewOpen(true);
  };

  const totalPending = acp.sessions.reduce(
    (sum, s) => sum + (s.pending_permissions_count || 0),
    0,
  );

  return (
    <div
      role="group"
      aria-label={t("sidebar.title")}
      className="flex min-h-0 flex-1 flex-col"
    >
      {/* Same tab strip as the agent sidebar: workspace tree / session list / inspector. */}
      <div className="flex h-9 shrink-0 items-center gap-0.5 border-b px-2">
        <div role="tablist" aria-label={t("sidebar.tabsAria")} className="flex items-center gap-0.5">
          {tabs.map(tab => {
            const label = t(tab.labelKey);
            return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={view === tab.id}
              aria-controls={`acp-sidebar-${tab.id}`}
              tabIndex={view === tab.id ? 0 : -1}
              aria-label={label}
              title={label}
              data-acp-sidebar-tab={tab.id}
              className={cn("grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground", view === tab.id && "bg-secondary text-secondary-foreground")}
              onClick={() => setView(tab.id)}
              onKeyDown={(event) => {
                if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
                event.preventDefault();
                const step = event.key === "ArrowRight" ? 1 : tabs.length - 1;
                const index = (tabs.findIndex((item) => item.id === tab.id) + step) % tabs.length;
                const next = tabs[index];
                setView(next.id);
                event.currentTarget.parentElement
                  ?.querySelector<HTMLButtonElement>(`[aria-controls="acp-sidebar-${next.id}"]`)
                  ?.focus();
              }}
            >
              <tab.icon className="size-4" />
            </button>
            );
          })}
        </div>
        <span className="flex-1" />
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("sidebar.manageHarnesses")}
          title={t("sidebar.manageHarnesses")}
          onClick={() => {
            openAcpHarnessesTab();
            closeIfDrawer();
          }}
        >
          <Settings2 className="size-4" />
        </Button>
        <AcpHarnessPicker
          harnesses={acp.harnesses}
          workspace={activeWorkspace}
          creatingHarnessId={creatingHarnessId}
          onCreatingChange={setCreatingHarnessId}
          onLaunched={closeIfDrawer}
          onCustom={() => openCustomDialog(activeWorkspace?.id)}
          label={t("sidebar.newSession")}
          iconClassName="size-4"
          className="size-8 [&_svg]:size-4"
        />
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("sidebar.refresh")}
          title={t("sidebar.refresh")}
          onClick={() => void refreshAcpOverview()}
        >
          <RefreshCw className={cn("size-3.5", acp.loading && "animate-spin")} />
        </Button>
        {props.headerEnd}
      </div>

      {totalPending > 0 && (
        <div className="shrink-0 border-b bg-amber-500/10 px-2.5 py-2">
          <div className="flex items-center gap-1.5 text-xs font-medium text-amber-700 dark:text-amber-300">
            <ShieldAlert className="size-3.5 shrink-0" />
            <span>{t("sidebar.pendingPermissions", { count: totalPending })}</span>
          </div>
        </div>
      )}

      <div
        id="acp-sidebar-list"
        role="tabpanel"
        aria-label={t("sidebar.tabs.list")}
        hidden={view !== "list"}
        className={cn("min-h-0 flex-1 flex-col", view === "list" ? "flex" : "hidden")}
      >
        <ScrollArea className="min-h-0 flex-1">
          <div className="flex flex-col gap-3 p-2">
            {acp.error && (
              <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
                {acp.error}
              </p>
            )}

            <div>
              <div className="mb-1 flex items-center justify-between px-1">
                <span className="text-[11px] font-medium text-muted-foreground uppercase">
                  {t("sidebar.sessionsSection")} ({acp.sessions.length})
                </span>
              </div>
              {acp.sessions.length === 0 ? (
                <div className="rounded-lg border border-dashed p-3 text-xs">
                  <p className="font-medium">{t("sidebar.noSessionsTitle")}</p>
                  <p className="mt-1 text-muted-foreground">{t("sidebar.noSessionsDesc")}</p>
                </div>
              ) : (
                // Same row shape and context menu as the agent list.
                <div role="list" aria-label={t("sidebar.sessionsSection")}>
                  {acp.sessions.map(session => (
                  <AcpSessionRow
                    session={session}
                    active={activeSessionId === session.id}
                    harnesses={acp.harnesses}
                    onOpen={(target) => {
                    openAcpSessionTab(target.id, target.title);
                    }}
                    onStop={(target) =>
                    void stopAcpSession(target.id).then(() => refreshAcpOverview()).catch((cause) => reportAcpSessionError(target.id, cause))
                    }
                    onDelete={(target) =>
                    void deleteAcpSession(target.id).then(() => { closeAcpSessionTab(target.id); return refreshAcpOverview(); }).catch(reportAcpError)
                    }
                  />
                  ))}
                </div>
              )}
            </div>
          </div>
        </ScrollArea>
      </div>

      {/* Workspaces have their own tab: the sessions of each hang under it. */}
      <div
        id="acp-sidebar-workspaces"
        role="tabpanel"
        aria-label={t("sidebar.tabs.workspaces")}
        hidden={view !== "workspaces"}
        className={cn("min-h-0 flex-1 flex-col", view === "workspaces" ? "flex" : "hidden")}
      >
        <ScrollArea className="min-h-0 flex-1">
          <div className="flex flex-col gap-3 p-2">
            {acp.error && (
              <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
                {acp.error}
              </p>
            )}

            <AcpWorkspaceTree
              groups={groups}
              toggled={toggled}
              onToggle={(id) => setToggled((current) => ({ ...current, [id]: !current[id] }))}
              onInspect={(id) => {
                // Session tab: workspace details open in the workspace tab;
                // the session inspector lives in the right-hand sidebar.
                if (sessionScoped) {
                  openAcpWorkspaceTab(id);
                  return;
                }
                setInspectedWorkspaceId(id);
                setView("overview");
              }}
              inspectedWorkspaceId={inspectedSessionId ? null : inspectedWorkspaceId}
              activeSessionId={activeSessionId}
              harnesses={acp.harnesses}
              renderSession={(session) => (
                                <AcpSessionRow
                                  session={session}
                                  nested
                                  active={activeSessionId === session.id}
                                  harnesses={acp.harnesses}
                                  onOpen={(target) => {
                                  openAcpSessionTab(target.id, target.title);
                                  }}
                                  onStop={(target) =>
                                  void stopAcpSession(target.id).then(() => refreshAcpOverview()).catch((cause) => reportAcpSessionError(target.id, cause))
                                  }
                                  onDelete={(target) =>
                                  void deleteAcpSession(target.id).then(() => { closeAcpSessionTab(target.id); return refreshAcpOverview(); }).catch(reportAcpError)
                                  }
                                />
              )}
              renderNewSessionPicker={(workspace) => (
                <AcpHarnessPicker
                  harnesses={acp.harnesses}
                  workspace={workspace}
                  creatingHarnessId={creatingHarnessId}
                  onCreatingChange={setCreatingHarnessId}
                  onLaunched={closeIfDrawer}
                  onCustom={() => openCustomDialog(workspace.id)}
                  label={t("workspace.newSession")}
                  className="opacity-0 group-hover:opacity-100 focus-visible:opacity-100 data-popup-open:opacity-100"
                />
              )}
              onNewWorktree={setWorktreeParent}
              actions={
                <>
                  {[
                    {
                      testId: "acp-new-managed-workspace",
                      labelKey: "sidebar.newWorkspace",
                      titleKey: "workspace.newManaged",
                      descriptionKey: "workspace.newManagedDesc",
                      Icon: FolderPlus,
                      open: () => setNewWorkspaceKind("managed"),
                    },
                    {
                      testId: "acp-register-local-workspace",
                      labelKey: "sidebar.openLocalFolder",
                      titleKey: "workspace.registerLocal",
                      descriptionKey: "workspace.registerLocalDesc",
                      Icon: FolderOpen,
                      open: () => setNewWorkspaceKind("local"),
                    },
                  ].map((action) => (
                    // Hovering lights the icon up and says what the action does.
                    <HoverCard key={action.testId}>
                      <HoverCardTrigger
                        render={
                          <Button
                            size="icon-xs"
                            variant="ghost"
                            className="text-muted-foreground transition-colors hover:bg-accent hover:text-foreground data-popup-open:bg-accent data-popup-open:text-foreground"
                            aria-label={t(action.labelKey)}
                            data-testid={action.testId}
                            onClick={action.open}
                          >
                            <action.Icon className="size-3.5" />
                          </Button>
                        }
                      />
                      <HoverCardContent side="bottom" align="start" className="w-60 space-y-1 p-2.5 text-xs" data-testid={`${action.testId}-hint`}>
                        <div className="font-medium">{t(action.titleKey)}</div>
                        <p className="text-muted-foreground">{t(action.descriptionKey)}</p>
                      </HoverCardContent>
                    </HoverCard>
                  ))}
                </>
              }
            />

            {groups.length === 0 && (
              <div className="rounded-lg border border-dashed p-3 text-xs">
                <p className="font-medium">{t("sidebar.noWorkspacesTitle")}</p>
                <p className="mt-1 text-muted-foreground">{t("sidebar.noWorkspacesDesc")}</p>
              </div>
            )}
          </div>
        </ScrollArea>
      </div>

      {!sessionScoped && (
        <div
          id="acp-sidebar-overview"
          role="tabpanel"
          aria-label={t("sidebar.tabs.overview")}
          hidden={view !== "overview"}
          className={cn("min-h-0 flex-1 flex-col overflow-hidden", view === "overview" ? "flex" : "hidden")}
        >
          <AcpInspector
            sessionId={inspectedSessionId}
            workspaceId={inspectedSessionId ? null : inspectedWorkspaceId}
            onNewSession={openCustomDialog}
            onNewWorktree={(workspaceId) => setWorktreeParent((workspaceState.workspaces ?? []).find((item) => item.id === workspaceId) ?? null)}
          />
        </div>
      )}

      <NewAcpSessionDialog
        open={newOpen}
        onOpenChange={(open) => {
          setNewOpen(open);
          if (!open) {
            setCreatingHarnessId(null);
            setNewWorkspaceId(undefined);
          }
        }}
        initialWorkspaceId={newWorkspaceId}
        onCreatingChange={setCreatingHarnessId}
      />
      <NewAcpWorkspaceDialog
        open={newWorkspaceKind !== null}
        kind={newWorkspaceKind ?? "managed"}
        onOpenChange={(open) => { if (!open) setNewWorkspaceKind(null); }}
        onCreated={(workspace) => {
          void refreshAcpWorkspaces().then(() => {
            setInspectedWorkspaceId(workspace.id);
            setView("overview");
          });
        }}
      />
      <NewAcpWorktreeDialog
        open={worktreeParent !== null}
        parent={worktreeParent}
        onOpenChange={(open) => { if (!open) setWorktreeParent(null); }}
        onCreated={(workspace) => {
          void refreshAcpWorkspaces().then(() => {
            setInspectedWorkspaceId(workspace.id);
          });
        }}
      />
    </div>
  );
}
