/**
 * Editor kinds. Every feature container (bibliography, manuscripts,
 * subscriptions, reader, wiki, agent chat, ACP, config) lives in the
 * editor area and independently manages its own collapsible sidebar on demand.
 */

import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { toast } from "sonner";
import {
  ArrowLeft,
  ArrowRight,
  BookOpen,
  Bot,
  Compass,
  Database,
  FilePlus2,
  FileText,
  Library,
  Network,
  NotebookText,
  PanelLeft,
  PanelRight,
  Plus,
  Rss,
  Settings,
  SlidersHorizontal,
  Terminal,
} from "lucide-react";
import { AcpSessionTabIcon, AcpSessionView, AcpSettingsSidebar, AcpSidebar, openAcpHarnessesTab, registerAcpOpeners } from "@/features/acp";
import type { BibliographyWorkspace } from "@/features/bibliography";
import { DatalakeView } from "@/features/datalake";
import { BibliographyView } from "@/features/bibliography";
import { BrowserPane } from "@/features/browser";
import { registerBibRecordOpener } from "@/features/bibliography/bib-record-opener";
import {
  HomeView,
  PAGE_SIZE,
  WikiEntrySurface,
  WikiSidebarView,
  createWikiEntry,
  listEntries,
  useWikiRevision,
  type EntrySummary,
} from "@/features/wiki";
import { WikiCellTab, registerWikiCellOpener } from "@/features/wiki";
import { registerWikiOpener, resolveTitleCached } from "@/features/wiki/wiki-state";
import { findWikiDocument } from "@/features/wiki/wiki-document";
import { getEntryDemoDiagnostics } from "@/features/wiki/demo-diagnostics";
import { leafName } from "@/features/agent";
import { ConfigView } from "@/features/system";
import { Button } from "@/components/ui/button";
import { ContainerSidebarLayout } from "@/components/ui/container-sidebar";
import { setAgentSlot } from "./agent-slot-registry";
import { boundedContextText } from "./editor-context-snapshots";
import { registerEditorKind, editorKind, type EditorContext } from "./editor-registry";
import { registerAcpWorkspaceFileEditorKind } from "./editors/acp-workspace-file-editor";
import { registerAttachmentViewerEditorKind } from "./editors/attachment-viewer-editor";
import { registerReaderEditorKind } from "./editors/reader-editor";
import { AgentSidebar } from "./parts/agent-sidebar";
import { useOpenSpawnAgentDialog, useWorkbenchRuntime } from "./runtime-context";
import { useEditorSidebarToggle } from "./sidebar-toggle-registry";
import { openBibliographyRecordEditor } from "./static-commands";
import { WikiLocalGraph } from "./wiki-local-graph";
import {
  activateEditorById,
  allGroups,
  closeEditor,
  editorKey,
  getWorkbenchState,
  openConfigEditor,
  openEditor,
  openWikiEntryEditor,
  patchEditorParams,
  patchEditorState,
  pruneUnknownEditors,
  useWorkbenchState,
  type WikiEntryEditorState,
} from "./workbench-store";

// ---------------------------------------------------------------------------
// Bibliography / config (adapted feature views)
// ---------------------------------------------------------------------------

function BibliographyEditorBody({ editor }: EditorContext) {
  const workspace: BibliographyWorkspace = ["library", "discover", "subscriptions", "manuscripts"].includes(
    String(editor.params.workspace),
  )
    ? (editor.params.workspace as BibliographyWorkspace)
    : "library";
  const focusArticleId = workspace === "library" ? String(editor.params.articleId ?? "") || null : null;
  const focusNonce = workspace === "library" ? Number(editor.params.focusNonce ?? 0) || null : null;
  const groups = useWorkbenchState().groups;
  const active = allGroups(groups).some(([, group]) => group.activeId === editor.id);
  return (
    <section
      aria-label={i18n.t("workbench:bibViews.workspaceAria")}
      className="flex min-h-0 min-w-0 flex-1 flex-col"
    >
      <BibliographyView
        workspace={workspace}
        active={active}
        focusArticleId={focusArticleId}
        focusNonce={focusNonce}
      />
    </section>
  );
}

function ConfigEditorBody({ editor, initialTab }: { editor?: EditorContext["editor"]; initialTab?: string }) {
  const runtime = useWorkbenchRuntime();
  const state = editor?.state as { tab?: string; tabNonce?: number } | null | undefined;
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <ConfigView
        activeAgent={runtime.activeAgent}
        display={runtime.display}
        saveDisplay={runtime.saveDisplay}
        initialTab={initialTab}
        requestedTab={state?.tab}
        requestedTabNonce={state?.tabNonce}
      />
    </div>
  );
}

// ---------------------------------------------------------------------------
// ACP workspace & session tabs
// ---------------------------------------------------------------------------

function AcpWorkspaceBody({ editor }: EditorContext) {
  const { t } = useTranslation(["workbench", "acp"]);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  useEditorSidebarToggle(editor.id, () => setSidebarOpen((open) => !open));
  const focusWorkspaceId =
    typeof editor.params.workspaceId === "string" ? editor.params.workspaceId : null;
  const focusWorkspaceNonce = Number(editor.params.focusNonce ?? 0) || 0;
  useEffect(() => {
    if (focusWorkspaceNonce > 0) setSidebarOpen(true);
  }, [focusWorkspaceNonce]);
  return (
    <ContainerSidebarLayout
      open={sidebarOpen}
      onOpenChange={setSidebarOpen}
      sidebarLabel={t("workbench:views.acp")}
      storageKey="autonomics.acp.sidebar.width"
      defaultWidth={260}
      openInitiallyAsDrawer
      sidebar={
        <AcpSidebar
          focusWorkspaceId={focusWorkspaceId}
          focusWorkspaceNonce={focusWorkspaceNonce}
        />
      }
    >
      <div className="tab-header flex items-center gap-2 border-b px-2">
        <Button
          size="icon-sm"
          variant={sidebarOpen ? "secondary" : "ghost"}
          aria-label={t("workbench:commands.toggleSidebar")}
          aria-pressed={sidebarOpen}
          onClick={() => setSidebarOpen((open) => !open)}
        >
          <PanelLeft />
        </Button>
        <Terminal className="size-4 text-muted-foreground" />
        <span className="text-xs font-medium">{t("workbench:views.acp")}</span>
        <span className="flex-1" />
        <Button size="sm" variant="outline" onClick={openAcpHarnessesTab}>
          <SlidersHorizontal className="size-3.5" />
          {t("acp:sidebar.manageHarnesses")}
        </Button>
      </div>
      <div className="grid min-h-0 flex-1 place-items-center p-8 text-center">
        <div className="max-w-sm space-y-2">
          <p className="text-sm font-medium">{t("acp:sidebar.title")}</p>
          <p className="text-xs text-muted-foreground">{t("acp:sidebar.noSessionsDesc")}</p>
        </div>
      </div>
    </ContainerSidebarLayout>
  );
}

function AcpSessionEditorBody({ editor, tab }: EditorContext) {
  const { t } = useTranslation(["workbench", "acp"]);
  const sessionId = String(editor.params.sessionId ?? "");
  const [sidebarOpen, setSidebarOpen] = useState(true);
  // Session settings dock on the right; the left sidebar stays navigation.
  const [settingsOpen, setSettingsOpen] = useState(true);
  useEditorSidebarToggle(editor.id, () => setSidebarOpen((open) => !open));
  const onTitleChange = useCallback(
    (title: string) => {
      tab?.setTitle(title);
      const current = (editor.state as { title?: string } | null)?.title;
      if (current !== title) patchEditorState(editor.id, { title });
    },
    [editor.id, editor.state, tab],
  );
  return (
    <ContainerSidebarLayout
      open={sidebarOpen}
      onOpenChange={setSidebarOpen}
      sidebarLabel={t("views.acp")}
      storageKey="autonomics.acp.sidebar.width"
      defaultWidth={260}
      openInitiallyAsDrawer
      sidebar={<AcpSidebar sessionId={sessionId} />}
      rightOpen={settingsOpen}
      onRightOpenChange={setSettingsOpen}
      rightSidebarLabel={t("acp:rightSidebar.title")}
      rightStorageKey="autonomics.acp.settingsSidebar.width"
      rightDefaultWidth={280}
      rightSidebar={<AcpSettingsSidebar sessionId={sessionId} />}
    >
      <AcpSessionView
        sessionId={sessionId}
        onTitleChange={onTitleChange}
        headerStart={
          <Button
            size="icon-xs"
            variant={sidebarOpen ? "secondary" : "ghost"}
            aria-label={t("commands.toggleSidebar")}
            aria-pressed={sidebarOpen}
            title={t("commands.toggleSidebar")}
            onClick={() => setSidebarOpen((open) => !open)}
          >
            <PanelLeft />
          </Button>
        }
        headerActions={
          <Button
            size="icon-xs"
            variant={settingsOpen ? "secondary" : "ghost"}
            aria-label={t("acp:rightSidebar.toggle")}
            aria-pressed={settingsOpen}
            title={t("acp:rightSidebar.toggle")}
            onClick={() => setSettingsOpen((open) => !open)}
          >
            <PanelRight />
          </Button>
        }
      />
    </ContainerSidebarLayout>
  );
}

// ---------------------------------------------------------------------------
// Agent workspace & chat tabs
// ---------------------------------------------------------------------------

function AgentsWorkspaceBody({ editor }: EditorContext) {
  const { t } = useTranslation(["workbench", "agent"]);
  const openSpawn = useOpenSpawnAgentDialog();
  const [sidebarOpen, setSidebarOpen] = useState(true);
  useEditorSidebarToggle(editor.id, () => setSidebarOpen((open) => !open));
  return (
    <ContainerSidebarLayout
      open={sidebarOpen}
      onOpenChange={setSidebarOpen}
      sidebarLabel={t("workbench:views.agents")}
      storageKey="autonomics.agents.sidebar.width"
      defaultWidth={260}
      openInitiallyAsDrawer
      sidebar={<AgentSidebar onSpawn={openSpawn} />}
    >
      <div className="tab-header flex items-center gap-2 border-b px-2">
        <Button
          size="icon-sm"
          variant={sidebarOpen ? "secondary" : "ghost"}
          aria-label={t("workbench:commands.toggleSidebar")}
          aria-pressed={sidebarOpen}
          onClick={() => setSidebarOpen((open) => !open)}
        >
          <PanelLeft />
        </Button>
        <Bot className="size-4 text-muted-foreground" />
        <span className="text-xs font-medium">{t("workbench:views.agents")}</span>
        <span className="flex-1" />
        <Button size="sm" variant="outline" onClick={openSpawn}>
          <Plus className="size-3.5" />
          {t("workbench:commands.newAgent")}
        </Button>
      </div>
      <div className="grid min-h-0 flex-1 place-items-center p-8 text-center">
        <div className="max-w-sm space-y-3">
          <p className="text-sm text-muted-foreground">{t("agent:workspace.selectAgent")}</p>
          <Button size="sm" onClick={openSpawn}>
            <Plus className="size-3.5" />
            {t("workbench:commands.newAgent")}
          </Button>
        </div>
      </div>
    </ContainerSidebarLayout>
  );
}

function AgentEditorBody({ editor }: EditorContext) {
  const { t } = useTranslation("workbench");
  const path = String(editor.params.path ?? "");
  const openSpawn = useOpenSpawnAgentDialog();
  const [sidebarOpen, setSidebarOpen] = useState(false);
  useEditorSidebarToggle(editor.id, () => setSidebarOpen((open) => !open));
  // Stable ref callback: an inline closure would detach/attach on every
  // render and emit through the registry — force-re-rendering the whole
  // shell — forever.
  const setSlot = useCallback((node: HTMLDivElement | null) => setAgentSlot(path, node), [path]);
  // Each visible agent group receives its own portaled workspace alongside
  // its own independent collapsible sidebar.
  return (
    <ContainerSidebarLayout
      open={sidebarOpen}
      onOpenChange={setSidebarOpen}
      sidebarLabel={t("views.agents")}
      storageKey="autonomics.agents.sidebar.width"
      defaultWidth={260}
      sidebar={<AgentSidebar agentPath={path} onSpawn={openSpawn} />}
    >
      <div
        ref={setSlot}
        className="flex min-h-0 min-w-0 flex-1 flex-col"
        data-agent-slot={path}
      />
    </ContainerSidebarLayout>
  );
}

// ---------------------------------------------------------------------------
// Wiki workspace & entry editor tabs
// ---------------------------------------------------------------------------

function stateOf(editor: EditorContext["editor"]): WikiEntryEditorState {
  return (
    (editor.state as WikiEntryEditorState | null) ?? {
      stack: [{ kind: "entry", entryId: String(editor.params.entryId ?? ""), title: "" }],
      cursor: 0,
      mode: "read",
      title: "",
    }
  );
}

function WikiWorkspaceBody({ editor }: EditorContext) {
  const { t } = useTranslation(["workbench", "wiki"]);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [entries, setEntries] = useState<EntrySummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [hasMore, setHasMore] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const revision = useWikiRevision();

  useEditorSidebarToggle(editor.id, () => setSidebarOpen((open) => !open));

  const loadPage = useCallback(async (offset = 0) => {
    if (offset === 0) setLoading(true);
    else setLoadingMore(true);
    try {
      const page = await listEntries({ limit: PAGE_SIZE, offset });
      setEntries((prev) => (offset > 0 ? [...prev, ...page] : page));
      setHasMore(page.length === PAGE_SIZE);
    } catch (error) {
      toast.error((error as Error).message);
    } finally {
      setLoading(false);
      setLoadingMore(false);
    }
  }, []);

  useEffect(() => {
    void loadPage(0);
  }, [loadPage, revision]);

  return (
    <ContainerSidebarLayout
      open={sidebarOpen}
      onOpenChange={setSidebarOpen}
      sidebarLabel={t("workbench:views.wiki")}
      storageKey="autonomics.wiki.sidebar.width"
      defaultWidth={240}
      sidebar={<WikiSidebarView graph={<WikiLocalGraph />} />}
    >
      <div className="tab-header flex items-center gap-2 border-b px-2">
        <Button
          size="icon-sm"
          variant={sidebarOpen ? "secondary" : "ghost"}
          aria-label={t("workbench:commands.toggleSidebar")}
          aria-pressed={sidebarOpen}
          onClick={() => setSidebarOpen((open) => !open)}
        >
          <PanelLeft />
        </Button>
        <BookOpen className="size-4 text-muted-foreground" />
        <span className="text-xs font-medium">{t("workbench:views.wiki")}</span>
        <span className="flex-1" />
        <Button size="sm" variant="ghost" onClick={() => openEditor({ kind: "wiki-graph" })}>
          <Network className="size-3.5" />
          {t("workbench:views.wikiGraph")}
        </Button>
        <Button size="sm" variant="outline" onClick={() => void createWikiEntry()}>
          <FilePlus2 className="size-3.5" />
          {t("wiki:sidebar.newEntry")}
        </Button>
      </div>
      <HomeView
        entries={entries}
        loading={loading}
        hasMore={hasMore}
        loadingMore={loadingMore}
        onLoadMore={() => void loadPage(entries.length)}
        onOpen={(id, title) => openWikiEntryEditor(id, { title })}
      />
    </ContainerSidebarLayout>
  );
}

function WikiEntryEditorBody({ editor, tab }: EditorContext) {
  const entryId = String(editor.params.entryId ?? "");
  const [sidebarOpen, setSidebarOpen] = useState(false);
  useEditorSidebarToggle(editor.id, () => setSidebarOpen((open) => !open));
  const state = stateOf(editor);
  const current = state.stack[state.cursor] ?? { kind: "entry" as const, entryId, title: state.title };

  // Keep the tab title current across initial open, in-tab navigation, and history steps.
  useEffect(() => {
    if (current.title) tab?.setTitle(current.title);
    let cancelled = false;
    void resolveTitleCached(current.entryId).then((title) => {
      if (cancelled || !title) return;
      tab?.setTitle(title);
      const snapshot = stateOf(editor);
      if (snapshot.title === title) return;
      patchEditorState(editor.id, { ...snapshot, title });
    });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current.entryId, current.title, tab]);

  const push = useCallback(
    (nextId: string, title?: string) => {
      if (nextId === current.entryId) return;
      if (editorKind(editor.kind)?.confirmLeave?.(editor)) return;
      const snapshot = stateOf(editor);
      const stack = [
        ...snapshot.stack.slice(0, snapshot.cursor + 1),
        { kind: "entry" as const, entryId: nextId, title: title ?? "" },
      ];
      patchEditorState(editor.id, { ...snapshot, stack, cursor: stack.length - 1, mode: "read" });
    },
    [current.entryId, editor],
  );

  const step = useCallback(
    (delta: -1 | 1) => {
      const snapshot = stateOf(editor);
      const next = snapshot.cursor + delta;
      if (next < 0 || next >= snapshot.stack.length) return;
      if (editorKind(editor.kind)?.confirmLeave?.(editor)) return;
      patchEditorState(editor.id, { ...snapshot, cursor: next, mode: "read" });
    },
    [editor],
  );

  const canBack = state.cursor > 0;
  const canForward = state.cursor < state.stack.length - 1;

  return (
    <ContainerSidebarLayout
      open={sidebarOpen}
      onOpenChange={setSidebarOpen}
      sidebarLabel={i18n.t("workbench:views.wiki")}
      storageKey="autonomics.wiki.sidebar.width"
      defaultWidth={240}
      sidebar={<WikiSidebarView graph={<WikiLocalGraph />} />}
    >
      <section aria-label={i18n.t("workbench:views.wiki")} className="flex min-h-0 min-w-0 flex-1 flex-col">
        <WikiEntrySurface
          navigation={
            <span className="flex shrink-0 items-center gap-0.5">
              <button
                type="button"
                aria-label={i18n.t("workbench:commands.toggleSidebar")}
                aria-pressed={sidebarOpen}
                title={i18n.t("workbench:commands.toggleSidebar")}
                onClick={() => setSidebarOpen((open) => !open)}
                className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
              >
                <PanelLeft className="size-3.5" />
              </button>
              <button
                type="button"
                aria-label={i18n.t("workbench:navigation.back")}
                title={i18n.t("workbench:navigation.back")}
                disabled={!canBack}
                onClick={() => step(-1)}
                className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
              >
                <ArrowLeft className="size-3.5" />
              </button>
              <button
                type="button"
                aria-label={i18n.t("workbench:navigation.forward")}
                title={i18n.t("workbench:navigation.forward")}
                disabled={!canForward}
                onClick={() => step(1)}
                className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
              >
                <ArrowRight className="size-3.5" />
              </button>
            </span>
          }
          key={current.entryId}
          entryId={current.entryId}
          onNavigate={(nextId, title, newTab) => {
            // Plain clicks push the current tab's history; ctrl/middle clicks
            // and dock rows with explicit new-tab open a separate editor.
            if (newTab) {
              openWikiEntryEditor(nextId, { title });
              return;
            }
            if (nextId === current.entryId) return; // self-link
            push(nextId, title);
          }}
          onDeleted={() => closeEditor(editor.id)}
        />
      </section>
    </ContainerSidebarLayout>
  );
}

function DataLakeEditorBody({ editor }: EditorContext) {
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <DatalakeView
        editorId={editor.id}
        initialAssetId={String(editor.params.assetId ?? "") || null}
        initialWikiEntryId={String(editor.params.wikiEntryId ?? "") || null}
      />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Registration + bridges
// ---------------------------------------------------------------------------

function BrowserEditorBody() {
  const { activeAgent } = useWorkbenchRuntime();
  const { groups } = useWorkbenchState();
  const sessions = allGroups(groups).flatMap(([, group]) => group.editors
    .filter((editor) => editor.kind === "acp-session")
    .map((editor) => ({
      id: String(editor.params.sessionId),
      label: editorKind(editor.kind)?.title(editor) ?? String(editor.params.sessionId),
    })));
  return <BrowserPane activeAgent={activeAgent} sessions={sessions} />;
}

let registered = false;

/** Idempotent registration; imported by the shell for side effects. */
export function registerWorkbenchEditorKinds(): void {
  if (registered) return;
  registered = true;

  registerEditorKind({
    kind: "browser",
    title: () => "Browser",
    body: BrowserEditorBody,
    mount: "ephemeral",
    onClose: () => {
      void window.autonomicsBrowser?.command("close").catch(console.error);
    },
  });

  // Wiki opener bridge: feature code calls openWikiEntry, we open tabs.
  registerWikiOpener((entryId, options) => {
    openWikiEntryEditor(entryId, { title: options.title, mode: options.mode, forceNew: options.forceNew });
  });

  registerEditorKind({
    kind: "agents",
    title: () => i18n.t("workbench:views.agents"),
    name: () => "Agents",
    icon: () => Bot,
    body: AgentsWorkspaceBody,
    mount: "keep-alive",
  });
  registerEditorKind({
    kind: "agent",
    title: (editor) => leafName(String(editor.params.path ?? "")),
    // Long name doubles as the tab's title attribute (full path) so tests
    // and tooltips can target agents by path.
    name: (editor) => String(editor.params.path ?? ""),
    icon: () => Bot,
    body: AgentEditorBody,
    mount: "keep-alive",
    hideMode: "visibility",
  });
  registerEditorKind({
    kind: "wiki",
    title: () => i18n.t("workbench:views.wiki"),
    name: () => "Wiki",
    icon: () => BookOpen,
    body: WikiWorkspaceBody,
    mount: "keep-alive",
  });
  registerWikiCellOpener((cellId, title) => {
    const editorId = openEditor({ kind: "wiki-cell", params: { cellId }, state: { title } });
    if (title) patchEditorState(editorId, { title });
  });
  registerEditorKind({
    kind: "wiki-cell",
    mount: "keep-alive",
    title: (editor) => (editor.state as { title?: string } | null)?.title || i18n.t("wiki:cellLibrary.untitled"),
    icon: () => FileText,
    body: ({ editor }) => (
      <WikiCellTab
        key={String(editor.params.cellId)}
        id={String(editor.params.cellId)}
        onTitle={(title) => {
          if ((editor.state as { title?: string } | null)?.title !== title) patchEditorState(editor.id, { title });
        }}
      />
    ),
  });
  registerEditorKind({
    kind: "wiki-entry",
    resource: (editor) => {
      const state = stateOf(editor);
      return `wiki:${state.stack[state.cursor]?.entryId ?? editor.params.entryId}`;
    },
    supportsMultipleViews: true,
    agentContext: (editor) => {
      const state = stateOf(editor);
      const current = state.stack[state.cursor];
      const entryId = current?.entryId ?? String(editor.params.entryId ?? "");
      const document = findWikiDocument(entryId);
      const title = document?.state.entry.title || current?.title || state.title;
      const demoDiagnostics = getEntryDemoDiagnostics(entryId);
      return {
        title,
        entryId,
        mode: state.mode,
        ...(document ? boundedContextText(document.state.content) : {}),
        ...(demoDiagnostics.length ? { demoDiagnostics: JSON.stringify(demoDiagnostics) } : {}),
        scope: document ? "知识词条当前内容，包含未保存的修改（最多 24000 字符）" : "知识词条标识与阅读状态",
      };
    },
    title: (editor) => {
      const state = editor.state as WikiEntryEditorState | null;
      const current = state?.stack[state.cursor];
      return current?.title || state?.title || i18n.t("workbench:editorKinds.untitledEntry");
    },
    name: (editor) => String(editor.params.entryId ?? ""),
    icon: () => NotebookText,
    body: WikiEntryEditorBody,
    // Keep-alive: unsaved editor drafts survive tab switches; the
    // confirmLeave veto guards closing while editing.
    mount: "keep-alive",
    confirmLeave: (editor) => {
      const state = editor.state as WikiEntryEditorState | null;
      if (state?.mode !== "edit") return false;
      const id = state.stack[state.cursor]?.entryId ?? String(editor.params.entryId ?? "");
      const model = findWikiDocument(id);
      if (!model) return false;
      const otherViews = allGroups(getWorkbenchState().groups)
        .flatMap(([, group]) => group.editors)
        .some((item) => {
          if (item.id === editor.id || item.kind !== "wiki-entry") return false;
          const other = item.state as WikiEntryEditorState | null;
          return (
            (other?.stack[other.cursor]?.entryId ?? String(item.params.entryId ?? "")) === id &&
            other?.mode === "edit"
          );
        });
      if (otherViews) return false;
      if (model.state.saving) return true;
      if (!model.dirty) return false;
      if (!window.confirm(i18n.t("workbench:editorKinds.entryEditing"))) return true;
      const entry = model.state.entry;
      model.update({
        title: entry.title,
        alias: entry.alias.join(", "),
        tags: entry.tags.join(", "),
        content: entry.content,
      });
      return false;
    },
    commands: (editor) => [
      { id: "wiki-entry.close", title: i18n.t("workbench:commands.closeWikiEntry"), run: () => closeEditor(editor.id) },
    ],
  });
  registerEditorKind({
    kind: "wiki-graph",
    title: () => i18n.t("workbench:views.wikiGraph"),
    name: () => i18n.t("workbench:editorKinds.wikiGraphName"),
    icon: () => Network,
    body: WikiLocalGraph,
    mount: "keep-alive",
  });
  registerEditorKind({
    kind: "bibliography",
    title: (editor) =>
      ({
        manuscripts: i18n.t("workbench:bibViews.manuscripts"),
        discover: i18n.t("workbench:bibViews.discover"),
        subscriptions: i18n.t("workbench:bibViews.subscriptions"),
      })[String(editor.params.workspace)] ?? i18n.t("workbench:views.bibliography"),
    name: (editor) =>
      ({
        manuscripts: "Manuscripts",
        discover: "Discover",
        subscriptions: "Subscriptions",
      })[String(editor.params.workspace)] ?? "Bibliography",
    icon: (editor) =>
      ({
        manuscripts: FileText,
        discover: Compass,
        subscriptions: Rss,
      })[String(editor.params.workspace)] ?? Library,
    body: BibliographyEditorBody,
    mount: "keep-alive",
  });
  // Bibliography record opener bridge: agent bib:// links focus the library
  // tab on a record without spawning one tab per article.
  registerBibRecordOpener((spec) => {
    openBibliographyRecordEditor(spec.articleId);
  });
  registerEditorKind({
    kind: "datalake",
    title: () => i18n.t("workbench:views.datalake"),
    name: () => "Data Lake",
    icon: () => Database,
    body: DataLakeEditorBody,
    mount: "keep-alive",
  });
  registerEditorKind({
    kind: "config",
    title: () => i18n.t("workbench:activityBar.configTitle"),
    name: () => "Settings",
    icon: () => Settings,
    body: ({ editor }) => <ConfigEditorBody editor={editor} />,
    mount: "keep-alive",
  });
  // Reader editor kind lives in editors/reader-editor.tsx (registers its
  // opener bridge too).
  registerReaderEditorKind();
  // Non-PDF attachments (images, tables, media, arbitrary files) open in the
  // attachment viewer kind.
  registerAttachmentViewerEditorKind();
  registerAcpWorkspaceFileEditorKind();

  // Independent external ACP harnesses & sessions
  let acpWorkspaceFocusSeq = 0;
  registerAcpOpeners({
    openSession: (sessionId, title) => {
      openEditor({
        kind: "acp-session",
        params: { sessionId },
        state: title ? { title } : undefined,
      });
    },
    openWorkspace: (workspaceId) => {
      const focusNonce = ++acpWorkspaceFocusSeq;
      const existing = allGroups(getWorkbenchState().groups)
        .flatMap(([, group]) => group.editors)
        .find((editor) => editor.kind === "acp");
      if (existing) {
        patchEditorParams(existing.id, { workspaceId, focusNonce });
        activateEditorById(existing.id);
      } else {
        const id = openEditor({ kind: "acp" });
        patchEditorParams(id, { workspaceId, focusNonce });
      }
    },
    openHarnesses: () => {
      openConfigEditor("acp");
    },
    openUsage: () => {
      openConfigEditor("acp-usage");
    },
    closeSession: (sessionId) => {
      closeEditor(`acp-session:${editorKey({ sessionId })}`);
    },
  });

  registerEditorKind({
    kind: "acp",
    title: () => i18n.t("workbench:views.acp"),
    name: () => "ACP",
    icon: () => Terminal,
    body: AcpWorkspaceBody,
    mount: "keep-alive",
  });

  registerEditorKind({
    kind: "acp-harnesses",
    title: () => i18n.t("workbench:editorKinds.acpHarnesses"),
    name: () => "ACP Harnesses",
    icon: () => SlidersHorizontal,
    body: () => <ConfigEditorBody initialTab="acp" />,
    mount: "keep-alive",
  });

  registerEditorKind({
    kind: "acp-session",
    title: (editor) =>
      (editor.state as { title?: string } | null)?.title ||
      i18n.t("workbench:editorKinds.acpSession"),
    name: (editor) =>
      (editor.state as { title?: string } | null)?.title ||
      String(editor.params.sessionId ?? ""),
    icon: () => Terminal,
    renderIcon: (editor) => <AcpSessionTabIcon sessionId={String(editor.params.sessionId ?? "")} />,
    body: AcpSessionEditorBody,
    mount: "keep-alive",
  });

  pruneUnknownEditors();
}
