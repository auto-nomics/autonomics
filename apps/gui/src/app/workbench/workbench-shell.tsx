/**
 * Workbench shell: activity bar / editor area / bottom panel / status bar.
 *
 * Every workspace (bibliography, manuscripts, reader, wiki, VFS, agent chat,
 * ACP, config) lives in the editor area as tabs and independently maintains
 * its own sidebar on demand — there is no global workbench sidebar or
 * container-binding mechanism.
 *
 * Panel-count stability: the center ResizablePanelGroup always mounts its
 * two panels; hiding the bottom panel collapses it to 0% (collapse →
 * expand, never unmount), so editor bodies never churn.
 *
 * Agent tab sync: the runtime's openTabs/activeAgent (persisted view
 * windows) mirror the workbench agent tabs — opening/selecting in one
 * place converges in the other.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import type { PanelImperativeHandle } from "react-resizable-panels";
import { useTranslation } from "react-i18next";
import { gatewayRequest } from "@/gateway";
import i18n from "@/i18n";
import { appAlert } from "@/app/app-alert-dialog";
import { AgentWorkspace, AgentDialogs, SpawnAgentDialog, leafName } from "@/features/agent";
import { ContextBasketScope, parseContextMessage, serializeContext, useAgentContextDraft } from "@/features/context";
import { SelectionAssistant } from "@/features/selection-assistant";
import { registerWikiSearchOpener } from "@/features/wiki/wiki-state";
import { useMediaQuery } from "@/hooks/use-media-query";
import { cn } from "@/lib/utils";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { useAgentContextBinding } from "./agent-context-binding";
import { useAgentSlot } from "./agent-slot-registry";
import { CommandPalette } from "./command-palette";
import { openPalette, registerCommands } from "./command-registry";
import { registerWorkbenchEditorKinds } from "./editor-kinds";
import { useWorkbenchKeybindings } from "./keybindings";
import { toggleEditorSidebar } from "./sidebar-toggle-registry";
import { ActivityBar } from "./parts/activity-bar";
import { BottomPanel } from "./parts/bottom-panel";
import { EditorArea } from "./parts/editor-area";
import { MobileAppBar, MobileMoreSheet, MobileNavBar, MobilePanelSheet, MobileTabSwitcher, useMobileSheets } from "./parts/mobile-shell";
import { StatusBar } from "./parts/status-bar";
import { WorkbenchRuntimeContext, WorkbenchSpawnContext, type AgentRuntime } from "./runtime-context";
import { openBibliographyEditor } from "./static-commands";
import "./static-commands";
import {
  activateEditorById,
  allGroups,
  agentEditorId,
  bumpUnreadNotices,
  clearUnreadNotices,
  closeEditor,
  getGroup,
  getWorkbenchState,
  openAgentEditor,
  openEditor,
  setPanelHeight,
  setPanelVisible,
  togglePanel,
  useWorkbenchState,
} from "./workbench-store";

// Editor kinds and wiki search bridge register once at module load.
registerWorkbenchEditorKinds();
registerWikiSearchOpener(() => openPalette("wiki"));

/** One workspace per visible agent group, with agent-scoped input and context. */
function AgentWorkspaceHost({
  path,
  visible,
  runtime,
  onSpawn,
  onToggleSidebar,
  sidebarOpen,
}: {
  path: string;
  visible: boolean;
  runtime: AgentRuntime;
  onSpawn: () => void;
  onToggleSidebar?: () => void;
  sidebarOpen?: boolean;
}) {
  const slot = useAgentSlot(path);
  const contextId = runtime.activeContexts[path] ?? runtime.contexts[path]?.id ?? null;
  const scope = JSON.stringify([path, contextId]);
  const binding = useAgentContextBinding(scope);
  useAgentContextDraft(path, contextId);
  useEffect(() => {
    if (visible && contextId) void runtime.ensureAgentHistory(path, contextId);
  }, [contextId, path, visible, runtime.ensureAgentHistory]);
  const refreshEffort = useCallback(() => {
    if (visible) void runtime.refreshAgentEffort(path);
  }, [runtime.refreshAgentEffort, path, visible]);
  const select = (target: string) => {
    runtime.selectAgent(target);
    openAgentEditor(target);
  };
  return (
    <ContextBasketScope scope={scope} label={leafName(path)}>
      <AgentWorkspace
        contextControl={binding.control}
        contextAttachments={binding.attachments}
        dockedSlot={slot}
        active={visible}
        sidebarOpen={sidebarOpen}
        onToggleSidebar={onToggleSidebar}
        agents={
          runtime.agents.some((agent) => agent.path === path)
            ? runtime.agents
            : [...runtime.agents, { path, agent_id: null, status: "Idle", ...runtime.agentModels[path] }]
        }
        activeAgent={path}
        statuses={runtime.statuses}
        messages={runtime.messages[path] ?? []}
        historyLoading={runtime.historyLoading[path] ?? false}
        queuedMessages={runtime.queuedMessages[path] ?? []}
        streaming={runtime.streaming[path] ?? null}
        usage={runtime.usage[path] ?? null}
        display={runtime.display}
        draft={runtime.drafts[path] ?? ""}
        busy={runtime.sendingPaths[path] ? "send" : runtime.busy === "send" ? null : runtime.busy}
        onDraftChange={(value) => runtime.setDraftFor(path, value)}
        onSendMessage={(context) => {
          const attached = parseContextMessage(context ?? "")?.resources ?? [];
          const bound = binding.getResource();
          const extras = bound ? [bound] : [];
          return runtime.sendMessageTo(path, extras.length ? serializeContext([...attached, ...extras]) : context);
        }}
        onCancel={() =>
          void gatewayRequest("POST", `/agents/${path}/cancel`).catch(
            (cause) =>
              void appAlert({
                title: i18n.t("common:alert.operationFailed"),
                description: String(cause),
                destructive: true,
              }),
          )
        }
        onBranch={(role, text) =>
          void runtime
            .branchFrom(path, role, text)
            // Select, then open: the same way a click in the agent list opens one.
            .then((branchPath) => {
              if (branchPath) select(branchPath);
            })
            .catch(
              (cause) =>
                void appAlert({
                  title: i18n.t("common:alert.operationFailed"),
                  description: String(cause),
                  destructive: true,
                }),
            )
        }
        onCompact={() =>
          void gatewayRequest("POST", `/agents/${path}/compact`).catch(
            (cause) =>
              void appAlert({
                title: i18n.t("common:alert.operationFailed"),
                description: String(cause),
                destructive: true,
              }),
          )
        }
        modelCatalog={runtime.modelCatalog}
        modelGroups={runtime.modelGroups}
        modelInfo={runtime.agentModels[path]}
        onLoadModelCatalog={runtime.loadModelCatalog}
        onChangeModel={runtime.setAgentModel}
        agentEffort={runtime.agentEfforts[path]}
        onRefreshEffort={refreshEffort}
        onChangeEffort={runtime.setAgentEffort}
        onSelectAgent={select}
        openTabs={runtime.openTabs}
        onCloseAgent={runtime.closeTab}
        onSpawn={onSpawn}
        storedAgents={runtime.storedAgents}
        onSearchStoredAgents={(query) => void runtime.refreshStoredAgents(query)}
        onResumeAgent={(agent) => {
          void runtime
            .resumeAgent(agent)
            .then(() =>
              openAgentEditor(runtime.agents.find((item) => item.agent_id === agent.id)?.path ?? agent.name),
            )
            .catch(
              (cause) =>
                void appAlert({
                  title: i18n.t("common:alert.operationFailed"),
                  description: String(cause),
                  destructive: true,
                }),
            );
        }}
      />
    </ContextBasketScope>
  );
}

export function WorkbenchShell({ runtime }: { runtime: AgentRuntime }) {
  const { t, i18n } = useTranslation("workbench");
  const state = useWorkbenchState();
  const isDesktop = useMediaQuery("(min-width: 768px)");
  const mobile = !isDesktop;
  const sheets = useMobileSheets();
  useEffect(() => {
    const browser = window.autonomicsBrowser;
    if (!browser) return;
    const unsubscribe = browser.onOpen(() => openEditor({ kind: "browser" }));
    function openWebLink(event: MouseEvent) {
      if (event.defaultPrevented || event.button !== 0 || !(event.target instanceof Element)) return;
      const link = event.target.closest<HTMLAnchorElement>("a[href]");
      if (!link || link.hasAttribute("download")) return;
      if ((link.protocol !== "http:" && link.protocol !== "https:") ||
          link.origin === window.location.origin) return;
      event.preventDefault();
      window.open(link.href, "_blank", "noopener,noreferrer");
    }
    document.addEventListener("click", openWebLink);
    return () => {
      document.removeEventListener("click", openWebLink);
      unsubscribe();
    };
  }, []);
  // Entering the phone layout starts with the content: a panel left open on
  // desktop must not greet a phone user as a modal sheet.
  useEffect(() => {
    if (mobile && getWorkbenchState().panel.visible) setPanelVisible(false);
  }, [mobile]);
  useWorkbenchKeybindings();

  const [spawnOpen, setSpawnOpen] = useState(false);
  const openSpawnDialog = useCallback(() => setSpawnOpen(true), []);

  // Mirror the bottom-panel visibility onto its collapsible panel
  // (collapse → 0%, expand — never unmount, so editor bodies keep their
  // DOM and state). On phones the panel is a bottom sheet instead, so the
  // split stays collapsed.
  const bottomPanelRef = useRef<PanelImperativeHandle | null>(null);
  useEffect(() => {
    const panel = bottomPanelRef.current;
    if (!panel) return;
    if (state.panel.visible && !mobile) {
      if (panel.isCollapsed()) panel.expand();
    } else if (!panel.isCollapsed()) {
      panel.collapse();
    }
  }, [state.panel.visible, mobile]);

  // Unread notice badge: count notices that arrived while the notices tab
  // was not in front.
  const seenNoticesRef = useRef(0);
  const noticesVisible = state.panel.visible && state.panel.tab === "notices";
  useEffect(() => {
    const count = runtime.notices.length;
    if (count > seenNoticesRef.current) {
      const hiddenCount = count - seenNoticesRef.current;
      if (!noticesVisible) bumpUnreadNotices(hiddenCount);
    }
    seenNoticesRef.current = Math.max(count, seenNoticesRef.current);
    if (noticesVisible) clearUnreadNotices();
  }, [runtime.notices.length, noticesVisible]);

  // Agent tab sync (runtime openTabs/activeAgent ⇔ workbench agent tabs).
  useEffect(() => {
    const openTabs = runtime.openTabs;
    const activeAgent = runtime.activeAgent;
    const livePaths = new Set<string>();
    const activePaths = new Set<string>();
    for (const [groupId, group] of allGroups(state.groups)) {
      for (const editor of group?.editors ?? []) {
        if (editor.kind !== "agent") continue;
        const path = String(editor.params.path ?? "");
        livePaths.add(path);
        if (editor.id === group?.activeId) activePaths.add(path);
        void groupId;
      }
    }
    // Open tabs the runtime knows but the strip lacks (openTabs order).
    for (const path of openTabs) {
      if (!livePaths.has(path)) openAgentEditor(path, path === activeAgent);
    }
    // Close tabs the runtime dropped (closeTab from the strip already ran).
    for (const path of livePaths) {
      if (!openTabs.includes(path)) closeEditor(agentEditorId(path));
    }
    // Focus follows the runtime's active agent — but only when an agent
    // tab is already the active editor (tab switching mirrors selection)
    // or nothing is active yet. Opening another kind of editor must not
    // have the sync effect steal focus back to the chat.
    if (activeAgent && openTabs.includes(activeAgent) && !activePaths.has(activeAgent)) {
      const activeGroup = getGroup(state.groups, state.groups.active);
      const activeEditor = activeGroup?.editors.find((editor) => editor.id === activeGroup?.activeId);
      if (!activeEditor || activeEditor.kind === "agent") {
        activateEditorById(agentEditorId(activeAgent));
      }
    }
  }, [runtime.openTabs, runtime.activeAgent, state.groups]);

  const cancel = useCallback(() => {
    void gatewayRequest("POST", `/agents/${runtime.activeAgent}/cancel`).catch(
      (cause) =>
        void appAlert({
          title: i18n.t("common:alert.operationFailed"),
          description: String(cause),
          destructive: true,
        }),
    );
  }, [runtime.activeAgent]);

  const compact = useCallback(() => {
    void gatewayRequest("POST", `/agents/${runtime.activeAgent}/compact`).catch(
      (cause) =>
        void appAlert({
          title: i18n.t("common:alert.operationFailed"),
          description: String(cause),
          destructive: true,
        }),
    );
  }, [runtime.activeAgent]);

  // Runtime-dependent commands (owner "shell-runtime").
  useEffect(
    () =>
      registerCommands("shell-runtime", [
        { id: "agent.new", title: t("commands.newAgent"), category: "agent", keywords: "spawn create start agent", run: openSpawnDialog },
        { id: "agent.cancel", title: t("commands.cancelAgent"), category: "agent", keywords: "stop abort interrupt", run: cancel },
        { id: "agent.compact", title: t("commands.compactConversation"), category: "agent", keywords: "compress summarize context", run: compact },
        { id: "agent.model", title: t("commands.selectModel"), category: "config", keywords: "model provider api key activate", run: () => openEditor({ kind: "config" }) },
        { id: "agent.open", title: t("commands.openAgentTab"), category: "agent", keywords: "open chat transcript window", run: () => openAgentEditor(runtime.activeAgent) },
        { id: "view.thinking", title: t("commands.toggleThinking"), category: "view", keywords: "collapse fold reasoning", run: () => void runtime.toggleDisplay("collapse_thinking") },
        { id: "view.tool-calls", title: t("commands.toggleToolCalls"), category: "view", keywords: "collapse fold function call", run: () => void runtime.toggleDisplay("collapse_tool_calls") },
        { id: "view.tool-results", title: t("commands.toggleToolResults"), category: "view", keywords: "collapse fold output", run: () => void runtime.toggleDisplay("collapse_tool_results") },
        { id: "go.manuscripts", title: t("commands.manuscripts"), category: "research", keywords: "manuscript latex writing overleaf 手稿 写作", run: () => openBibliographyEditor("manuscripts") },
        { id: "go.library", title: t("commands.library"), category: "research", keywords: "papers articles fulltext collections", run: () => openBibliographyEditor("library") },
        { id: "go.discover", title: t("commands.discover"), category: "research", keywords: "federated search sources subscriptions", run: () => openBibliographyEditor("discover") },
        { id: "go.subscriptions", title: t("commands.subscriptions"), category: "research", keywords: "feeds rss atom inbox", run: () => openBibliographyEditor("subscriptions") },
      ]),
    [runtime, cancel, compact, openSpawnDialog, t, i18n.language],
  );

  const logout = useCallback(() => void runtime.logout(), [runtime]);

  const handleCenterLayout = useCallback(
    (layout: Record<string, number>) => {
      const size = layout["workbench-panel"];
      if (state.panel.visible && size >= 15 && size <= 70) setPanelHeight(size);
    },
    [state.panel.visible],
  );

  const activeAgent = runtime.activeAgent;
  const agentEditors = allGroups(state.groups)
    .flatMap(([, group]) =>
      group.editors
        .filter((editor) => editor.kind === "agent")
        .map((editor) => ({
          id: editor.id,
          path: String(editor.params.path ?? ""),
          visible: editor.id === group.activeId,
        })),
    )
    .filter((item) => item.path);

  return (
    <WorkbenchRuntimeContext.Provider value={runtime}>
      <WorkbenchSpawnContext.Provider value={openSpawnDialog}>
        <main
          data-workbench=""
          data-mobile={mobile || undefined}
          className="relative grid h-full w-full min-h-0 min-w-0 grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)_auto] bg-background text-foreground"
        >
          <SelectionAssistant viewKey={getGroup(state.groups, state.groups.active)?.activeId ?? ""} />
          <div className={cn("flex min-h-0 min-w-0", mobile && "flex-col")}>
            {mobile ? (
              <MobileAppBar onOpenTabs={() => sheets.setTabsOpen(true)} />
            ) : (
              <ActivityBar mobile={false} onTogglePanel={togglePanel} onLogout={logout} />
            )}
            <ResizablePanelGroup
              orientation="vertical"
              onLayoutChanged={handleCenterLayout}
              className="min-h-0 min-w-0 flex-1"
            >
              <ResizablePanel id="workbench-editors" minSize="30%" className="flex min-w-0">
                <EditorArea />
              </ResizablePanel>
              <ResizableHandle
                aria-label={t("shell.resizePanel")}
                className={cn((!state.panel.visible || mobile) && "pointer-events-none w-0 opacity-0")}
              />
              <ResizablePanel
                id="workbench-panel"
                panelRef={bottomPanelRef}
                defaultSize={`${state.panel.heightPercent}%`}
                minSize="80px"
                maxSize="70%"
                collapsible
                collapsedSize="0%"
                className="flex min-h-0 min-w-0 flex-col"
              >
                {!mobile && <BottomPanel />}
              </ResizablePanel>
            </ResizablePanelGroup>
          </div>

          {mobile ? <MobileNavBar onMore={() => sheets.setMoreOpen(true)} /> : <StatusBar runtime={runtime} />}
          {mobile && (
            <>
              <MobileTabSwitcher open={sheets.tabsOpen} onOpenChange={sheets.setTabsOpen} />
              <MobileMoreSheet open={sheets.moreOpen} onOpenChange={sheets.setMoreOpen} onLogout={logout} />
              <MobilePanelSheet />
            </>
          )}

          {agentEditors.map(({ id, path, visible }) => (
            <AgentWorkspaceHost
              key={path}
              path={path}
              visible={visible}
              runtime={runtime}
              onSpawn={openSpawnDialog}
              onToggleSidebar={() => {
                toggleEditorSidebar(id);
              }}
            />
          ))}

          <AgentDialogs
            agents={runtime.agents}
            messages={runtime.messages[activeAgent] ?? []}
            onResumeAgent={runtime.resumeAgent}
            onShutdownAgent={runtime.shutdownAgent}
            onCloseTab={runtime.closeTab}
          />

          <SpawnAgentDialog
            open={spawnOpen}
            onOpenChange={setSpawnOpen}
            busy={runtime.busy}
            onSpawnAgent={runtime.spawnAgent}
          />

          <CommandPalette
            onOpenAgent={(agent) => {
              void runtime
                .resumeAgent(agent)
                .then(() =>
                  openAgentEditor(runtime.agents.find((item) => item.agent_id === agent.id)?.path ?? agent.name),
                )
                .catch(
                  (cause) =>
                    void appAlert({
                      title: i18n.t("common:alert.operationFailed"),
                      description: String(cause),
                      destructive: true,
                    }),
                );
            }}
          />
        </main>
      </WorkbenchSpawnContext.Provider>
    </WorkbenchRuntimeContext.Provider>
  );
}
