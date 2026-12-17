import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  Bot,
  GitFork,
  List,
  Plus,
  Radar,
  RefreshCw,
  Settings2,
  ShieldAlert,
  SlidersHorizontal,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { ScrollArea } from "@/components/ui/scroll-area";
import { useActiveEditorContext } from "@/app/workbench/active-editor-context";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { useContainerSidebar } from "@/components/ui/container-sidebar";
import { cn } from "@/lib/utils";
import { deleteAcpSession, discoverAcpHarnesses, stopAcpSession } from "./acp-api";
import {
  closeAcpSessionTab,
  ensureAcpLoaded,
  openAcpHarnessesTab,
  openAcpSessionTab,
  refreshAcpOverview,
  useAcpState,
} from "./acp-store";
import { AgentStatusIcon, leafName } from "@/features/agent";
import { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
import { AcpInspector, reportAcpError, reportAcpSessionError } from "./acp-inspector";
import { acpAgentStatus } from "./acp-transcript";


type SidebarView = "list" | "harnesses" | "overview";

const SIDEBAR_TABS = [
  { id: "list", labelKey: "sidebar.tabs.list", icon: List },
  { id: "harnesses", labelKey: "sidebar.tabs.harnesses", icon: Bot },
  { id: "overview", labelKey: "sidebar.tabs.overview", icon: SlidersHorizontal },
] as const;

import { NewAcpSessionDialog } from "./acp-launch-dialog";

export { NewAcpSessionDialog };

export function AcpSidebar(props: { headerEnd?: ReactNode; sessionId?: string | null }) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const { editor } = useActiveEditorContext();
  const { closeIfDrawer } = useContainerSidebar();
  const [view, setView] = useState<SidebarView>("list");
  const [newOpen, setNewOpen] = useState(false);
  // Harness preselected for the next new-session dialog; cleared for the generic "+" flow.
  const [newHarnessId, setNewHarnessId] = useState<string | undefined>(undefined);
  const [creatingHarnessId, setCreatingHarnessId] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const inspectedSessionId =
    props.sessionId !== undefined
      ? props.sessionId
      : editor?.kind === "acp-session"
        ? String(editor.params.sessionId ?? "") || null
        : null;

  useEffect(() => {
    ensureAcpLoaded();
  }, []);

  const handleScanLocal = async () => {
    if (scanning) return;
    setScanning(true);
    try {
      const result = await discoverAcpHarnesses();
      await refreshAcpOverview();
      if (result.added.length > 0) {
        toast.success(
          t("harnesses.discoveredToast", {
            scanned: result.scanned,
            added: result.added.length,
            skipped: result.skipped_existing.length,
          }),
        );
      } else {
        toast.message(t("harnesses.discoveredNone", { scanned: result.scanned }));
      }
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setScanning(false);
    }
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
      {/* Same tab strip as the agent sidebar: session list / session inspector. */}
      <div className="flex h-9 shrink-0 items-center gap-0.5 border-b px-2">
        <div role="tablist" aria-label={t("sidebar.tabsAria")} className="flex items-center gap-0.5">
          {SIDEBAR_TABS.map(tab => {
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
                const step = event.key === "ArrowRight" ? 1 : SIDEBAR_TABS.length - 1;
                const index = (SIDEBAR_TABS.findIndex((item) => item.id === tab.id) + step) % SIDEBAR_TABS.length;
                const next = SIDEBAR_TABS[index];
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
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("sidebar.newSession")}
          title={t("sidebar.newSession")}
          onClick={() => { setNewHarnessId(undefined); setNewOpen(true); }}
        >
          <Plus className="size-4" />
        </Button>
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
                  {acp.sessions.map(session => {
                    const harnessIcon = resolveHarnessIconProps(session, acp.harnesses);
                    return (
                    <ContextMenu key={session.id}>
                      <ContextMenuTrigger render={
                        <button
                          type="button"
                          role="listitem"
                          aria-label={t("sidebar.openSession", { title: session.title, status: t(`status.${session.status}`) })}
                          aria-current={editor?.kind === "acp-session" && String(editor.params.sessionId ?? "") === session.id ? "true" : undefined}
                          className={cn("flex w-full items-start gap-2 rounded-sm px-2 py-2 md:py-1.5 text-left text-xs text-muted-foreground hover:bg-accent hover:text-foreground", editor?.kind === "acp-session" && String(editor.params.sessionId ?? "") === session.id && "bg-accent text-foreground")}
                          onClick={() => {
                            openAcpSessionTab(session.id, session.title);
                            closeIfDrawer();
                          }}
                        >
                          <span className="mt-0.5 shrink-0">
                            <AgentStatusIcon status={acpAgentStatus(session.status)} />
                          </span>
                          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                            <span className="flex min-w-0 items-center gap-1.5">
                              <AcpAgentIcon {...harnessIcon} variant="inline" size={13} />
                              {session.forked_from && (
                                <GitFork aria-hidden className="size-3 shrink-0 text-muted-foreground" />
                              )}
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
                              <span className="truncate">{leafName(session.cwd) || session.cwd}</span>
                            </span>
                          </span>
                        </button>
                      } />
                      <ContextMenuContent>
                        <ContextMenuItem disabled={!session.live} onClick={() => void stopAcpSession(session.id).then(() => refreshAcpOverview()).catch((cause) => reportAcpSessionError(session.id, cause))}>
                          {t("sidebar.stopProcess")}
                        </ContextMenuItem>
                        <ContextMenuSeparator />
                        <ContextMenuItem variant="destructive" onClick={() => void deleteAcpSession(session.id).then(() => { closeAcpSessionTab(session.id); return refreshAcpOverview(); }).catch(reportAcpError)}>
                          {t("sidebar.deleteSession")}
                        </ContextMenuItem>
                      </ContextMenuContent>
                    </ContextMenu>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        </ScrollArea>
      </div>

      {/* Configured harnesses get their own tab so the session list stays short. */}
      <div
        id="acp-sidebar-harnesses"
        role="tabpanel"
        aria-label={t("sidebar.tabs.harnesses")}
        hidden={view !== "harnesses"}
        className={cn("min-h-0 flex-1 flex-col", view === "harnesses" ? "flex" : "hidden")}
      >
        <ScrollArea className="min-h-0 flex-1">
            <div className="flex flex-col gap-3 p-2">
            <div>
              <div className="mb-1 flex items-center justify-between px-1">
                <span className="text-[11px] font-medium text-muted-foreground uppercase">
                  {t("sidebar.harnessesSection")} ({acp.harnesses.length})
                </span>
              </div>
              {acp.harnesses.length === 0 ? (
                <div className="rounded-lg border border-dashed p-3 text-xs">
                  <p className="font-medium">{t("sidebar.noHarnessesTitle")}</p>
                  <p className="mt-1 text-muted-foreground">{t("sidebar.noHarnessesDesc")}</p>
                  <div className="mt-2.5 flex flex-col gap-1.5">
                    <Button size="sm" className="w-full" disabled={scanning} onClick={() => void handleScanLocal()}>
                      <Radar className={cn("size-3.5", scanning && "animate-spin")} />
                      {scanning ? t("sidebar.scanning") : t("sidebar.scanLocal")}
                    </Button>
                    <Button size="sm" variant="outline" className="w-full" onClick={openAcpHarnessesTab}>
                      <SlidersHorizontal className="size-3.5" />
                      {t("sidebar.configureHarness")}
                    </Button>
                  </div>
                </div>
              ) : (
                <div role="list" aria-label={t("sidebar.harnessesSection")}>
                  {acp.harnesses.map(harness => {
                    // Enabled harness: primary click starts a session with its defaults.
                    // Disabled harness: it cannot start one, so the click goes to its config.
                    const label = harness.enabled
                      ? t("sidebar.newSessionWith", { name: harness.name })
                      : t("sidebar.configureHarness");
                    const item = (
                      <button
                        key={harness.id}
                        type="button"
                        role="listitem"
                        aria-label={label}
                        title={label}
                        disabled={creatingHarnessId === harness.id}
                        onClick={() => {
                          if (!harness.enabled) {
                            openAcpHarnessesTab();
                            closeIfDrawer();
                            return;
                          }
                          setNewHarnessId(harness.id);
                          setNewOpen(true);
                        }}
                        className={cn(
                          "flex w-full items-center gap-2 rounded-sm px-2 py-2 md:py-1.5 text-left text-xs text-muted-foreground hover:bg-accent hover:text-foreground",
                          !harness.enabled && "opacity-60",
                          creatingHarnessId === harness.id && "pointer-events-none opacity-60",
                        )}
                      >
                        <AcpAgentIcon
                          preset={harness.preset}
                          name={harness.name}
                          variant="inline"
                          size={14}
                          dimmed={!harness.enabled}
                          custom={!harness.preset}
                        />
                        <span className="min-w-0 flex-1 truncate">{harness.name}</span>
                        {!harness.enabled && (
                          <Badge variant="outline" className="text-[10px]">{t("sidebar.disabled")}</Badge>
                        )}
                      </button>
                    );
                    // Config stays reachable from the row's context menu.
                    return (
                      <ContextMenu key={harness.id}>
                        <ContextMenuTrigger render={item} />
                        <ContextMenuContent>
                          {harness.enabled && (
                            <ContextMenuItem onClick={() => { setNewHarnessId(harness.id); setNewOpen(true); }}>
                              {t("sidebar.newSession")}
                            </ContextMenuItem>
                          )}
                          {harness.enabled && <ContextMenuSeparator />}
                          <ContextMenuItem onClick={openAcpHarnessesTab}>{t("sidebar.configureHarness")}</ContextMenuItem>
                        </ContextMenuContent>
                      </ContextMenu>
                    );
                  })}
                </div>
              )}
            </div>
            </div>
        </ScrollArea>
      </div>

      <div
        id="acp-sidebar-overview"
        role="tabpanel"
        aria-label={t("sidebar.tabs.overview")}
        hidden={view !== "overview"}
        className={cn("min-h-0 flex-1 flex-col overflow-hidden", view === "overview" ? "flex" : "hidden")}
      >
        <AcpInspector sessionId={inspectedSessionId} />
      </div>

      <NewAcpSessionDialog
        open={newOpen}
        onOpenChange={(open) => {
          setNewOpen(open);
          if (!open) setCreatingHarnessId(null);
        }}
        initialHarnessId={newHarnessId}
        onCreatingChange={setCreatingHarnessId}
      />
    </div>
  );
}
