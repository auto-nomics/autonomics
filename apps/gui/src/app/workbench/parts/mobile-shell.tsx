/**
 * Mobile workbench chrome (< 768px), replacing the desktop activity rail,
 * editor tab strip, status bar and resizable bottom panel:
 *
 * - MobileAppBar: top app bar — sidebar toggle for the active tab, the
 *   active tab's title (opens the tab switcher), a tab-count button and
 *   search. Mirrors Obsidian mobile's header and the Safari/Chrome mobile
 *   tab button.
 * - MobileNavBar: bottom navigation with the primary destinations plus
 *   "More" (Material 3 navigation bar / iOS tab bar: 3–5 labelled items),
 *   hidden while the on-screen keyboard is up.
 * - MobileTabSwitcher / MobileMoreSheet / MobilePanelSheet: modal bottom
 *   sheets for open tabs, secondary destinations & account actions, and the
 *   events/notices panel.
 */

import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  BookOpen,
  Bot,
  Compass,
  Ellipsis,
  FileText,
  Languages,
  Library,
  LogOut,
  Monitor,
  Moon,
  PanelBottom,
  PanelLeft,
  Rss,
  Search,
  Settings,
  Sun,
  Terminal,
  X,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useTheme } from "@/hooks/use-theme";
import { cycleThemeMode } from "@/lib/theme";
import { useKeyboardOpen } from "@/lib/viewport";
import { languages, setLanguage } from "@/i18n";
import { useAcpPendingPermissionCount } from "@/features/acp";
import { leafName } from "@/features/agent";
import { openPalette } from "../command-registry";
import { useActiveEditorContext } from "../active-editor-context";
import { editorKind } from "../editor-registry";
import { getEditorTitleOverride, useEditorTitleVersion } from "../editor-tab-api";
import { useDirtyDocuments } from "../dirty-documents";
import { useWorkbenchRuntime } from "../runtime-context";
import { toggleEditorSidebar, useHasEditorSidebarToggle } from "../sidebar-toggle-registry";
import { openBibliographyEditor } from "../static-commands";
import {
  activateEditor,
  allGroups,
  closeEditor,
  openAgentEditor,
  openEditor,
  setPanelVisible,
  useWorkbenchState,
  type EditorRef,
  type GroupId,
} from "../workbench-store";
import { ContextTrayPopover } from "./context-tray-popover";
import { BottomPanel } from "./bottom-panel";

/** Which bottom-nav destination the active editor belongs to. */
function useActiveDestination(): string | null {
  const { editor } = useActiveEditorContext();
  if (!editor) return null;
  switch (editor.kind) {
    case "bibliography": {
      const workspace = String(editor.params.workspace ?? "library");
      return workspace === "library" ? "library" : "more";
    }
    case "reader":
      return "library";
    case "wiki":
    case "wiki-entry":
    case "wiki-graph":
      return "wiki";
    case "agent":
    case "agents":
      return "agents";
    case "acp":
    case "acp-session":
    case "acp-harnesses":
      return "acp";
    default:
      return "more";
  }
}

function useEditorTitle() {
  useEditorTitleVersion();
  return (editor: EditorRef) => {
    const kind = editorKind(editor.kind);
    const title = getEditorTitleOverride(editor.id) ?? kind?.title(editor) ?? editor.id;
    const name = getEditorTitleOverride(editor.id) ?? kind?.name?.(editor) ?? title;
    return { title, name, Icon: kind?.icon?.(editor) };
  };
}

function useOpenTabs() {
  const state = useWorkbenchState();
  return allGroups(state.groups).flatMap(([groupId, group]) =>
    group.editors.map((editor) => ({ groupId, editor, active: editor.id === group.activeId && groupId === state.groups.active })),
  );
}

// ---------------------------------------------------------------------------
// Top app bar
// ---------------------------------------------------------------------------

export function MobileAppBar(props: { onOpenTabs: () => void }) {
  const { t } = useTranslation("workbench");
  const { t: tc } = useTranslation();
  const runtime = useWorkbenchRuntime();
  const { editor } = useActiveEditorContext();
  const describe = useEditorTitle();
  const tabs = useOpenTabs();
  const hasSidebar = useHasEditorSidebarToggle(editor?.id);
  const info = editor ? describe(editor) : null;
  const Icon = info?.Icon;

  return (
    <header
      data-mobile-app-bar=""
      className="flex shrink-0 flex-col border-b bg-sidebar pt-safe px-safe text-sidebar-foreground"
    >
      <div className="flex h-12 items-center gap-1 px-1">
        {hasSidebar && editor ? (
          <button
            type="button"
            aria-label={t("commands.toggleSidebar")}
            title={t("commands.toggleSidebar")}
            onClick={() => toggleEditorSidebar(editor.id)}
            className="grid size-10 shrink-0 place-items-center rounded-lg text-muted-foreground active:bg-accent"
          >
            <PanelLeft className="size-5" />
          </button>
        ) : (
          <span className="w-2 shrink-0" />
        )}
        <button
          type="button"
          onClick={props.onOpenTabs}
          aria-label={t("mobile.openTabs")}
          title={info?.name}
          className="flex h-10 min-w-0 flex-1 items-center gap-2 rounded-lg px-2 text-left active:bg-accent"
        >
          {Icon && <Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden />}
          <span className="min-w-0 truncate text-[15px] font-semibold">{info?.title ?? "Autonomics"}</span>
        </button>
        <button
          type="button"
          aria-label={t("activityBar.search")}
          title={t("activityBar.search")}
          onClick={() => openPalette("all")}
          className="grid size-10 shrink-0 place-items-center rounded-lg text-muted-foreground active:bg-accent"
        >
          <Search className="size-5" />
        </button>
        <ContextTrayPopover mobile />
        <button
          type="button"
          data-mobile-tab-count=""
          aria-label={t("mobile.tabCount", { count: tabs.length })}
          title={t("mobile.tabCount", { count: tabs.length })}
          onClick={props.onOpenTabs}
          className="grid size-10 shrink-0 place-items-center rounded-lg active:bg-accent"
        >
          <span className="grid h-[22px] min-w-[22px] place-items-center rounded-md border-2 border-current px-1 text-[11px] font-bold tabular-nums leading-none text-muted-foreground">
            {tabs.length > 99 ? "99+" : tabs.length}
          </span>
        </button>
      </div>
      {!runtime.connected && (
        <div role="status" className="flex items-center gap-2 border-t border-destructive/30 bg-destructive/10 px-3 py-1 text-xs text-destructive">
          <span aria-hidden className="size-2 rounded-full bg-destructive" />
          {tc("workbench.statusbar.disconnected")}
        </div>
      )}
    </header>
  );
}

// ---------------------------------------------------------------------------
// Tab switcher
// ---------------------------------------------------------------------------

export function MobileTabSwitcher(props: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation("workbench");
  const runtime = useWorkbenchRuntime();
  const tabs = useOpenTabs();
  const describe = useEditorTitle();
  const dirtyDocuments = useDirtyDocuments();

  const select = (groupId: GroupId, editor: EditorRef) => {
    activateEditor(groupId, editor.id);
    if (editor.kind === "agent") runtime.selectAgent(String(editor.params.path ?? ""));
    props.onOpenChange(false);
  };
  const close = (editor: EditorRef) => {
    if (editor.kind === "agent") runtime.closeTab(String(editor.params.path ?? ""));
    else closeEditor(editor.id);
  };
  const closeOthers = () => {
    for (const { editor, active } of tabs) {
      if (!active && !editor.pinned) close(editor);
    }
  };

  return (
    <Sheet open={props.open} onOpenChange={props.onOpenChange}>
      <SheetContent side="bottom" showCloseButton={false} className="gap-0 px-0 pb-0" aria-label={t("mobile.openTabs")}>
        <SheetHeader className="flex-row items-center justify-between px-4 pr-2 pb-2">
          <SheetTitle>{t("mobile.tabCount", { count: tabs.length })}</SheetTitle>
          {tabs.length > 1 && (
            <button type="button" onClick={closeOthers} className="h-9 rounded-lg px-3 text-sm text-primary active:bg-accent">
              {t("mobile.closeOthers")}
            </button>
          )}
        </SheetHeader>
        <div role="listbox" aria-label={t("mobile.openTabs")} className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 pb-[max(0.5rem,env(safe-area-inset-bottom))]">
          {tabs.length === 0 && <p className="px-3 py-8 text-center text-sm text-muted-foreground">{t("mobile.noTabs")}</p>}
          {tabs.map(({ groupId, editor, active }) => {
            const { title, name, Icon } = describe(editor);
            const resource = editorKind(editor.kind)?.resource?.(editor);
            const dirty = resource ? dirtyDocuments.includes(resource) : Boolean((editor.state as { dirty?: boolean } | null)?.dirty);
            return (
              <div
                key={editor.id}
                role="option"
                aria-selected={active}
                data-mobile-tab={editor.id}
                className={cn("flex items-center gap-1 rounded-xl", active && "bg-accent")}
              >
                <button
                  type="button"
                  title={name}
                  onClick={() => select(groupId, editor)}
                  className="flex min-h-14 min-w-0 flex-1 items-center gap-3 px-3 py-2 text-left"
                >
                  <span className="grid size-9 shrink-0 place-items-center rounded-lg border bg-background">
                    {Icon ? <Icon className="size-4" aria-hidden /> : null}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-1.5">
                      <span className="truncate text-sm font-medium">{title}</span>
                      {dirty && <span aria-label={t("editorTabs.unsaved")} className="size-1.5 shrink-0 rounded-full bg-current" />}
                    </span>
                    {name !== title && <span className="block truncate text-xs text-muted-foreground">{name}</span>}
                  </span>
                </button>
                <button
                  type="button"
                  aria-label={t("editorTabs.close", { title })}
                  disabled={editor.pinned}
                  onClick={() => close(editor)}
                  className="mr-1 grid size-11 shrink-0 place-items-center rounded-lg text-muted-foreground active:bg-background disabled:opacity-30"
                >
                  <X className="size-4" />
                </button>
              </div>
            );
          })}
        </div>
      </SheetContent>
    </Sheet>
  );
}

// ---------------------------------------------------------------------------
// Bottom navigation
// ---------------------------------------------------------------------------

function NavItem(props: { id: string; label: string; icon: LucideIcon; active: boolean; badge?: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      data-mobile-nav={props.id}
      aria-label={props.label}
      aria-current={props.active ? "page" : undefined}
      onClick={props.onClick}
      className={cn(
        "relative flex h-14 min-w-0 flex-1 flex-col items-center justify-center gap-0.5 text-[11px] font-medium",
        props.active ? "text-primary" : "text-muted-foreground",
      )}
    >
      <span className={cn("relative grid h-7 w-14 place-items-center rounded-full transition-colors", props.active && "bg-primary/12")}>
        <props.icon className="size-5" aria-hidden />
        {props.badge && <span aria-hidden className="absolute right-3 top-0.5 size-2 rounded-full bg-destructive ring-2 ring-sidebar" />}
      </span>
      <span className="max-w-full truncate px-1">{props.label}</span>
    </button>
  );
}

export function MobileNavBar(props: { onMore: () => void }) {
  const { t } = useTranslation("workbench");
  const runtime = useWorkbenchRuntime();
  const state = useWorkbenchState();
  const keyboardOpen = useKeyboardOpen();
  const { editor: activeEditor } = useActiveEditorContext();
  const destination = useActiveDestination();
  const pendingAcp = useAcpPendingPermissionCount();
  const pendingNotices = state.panel.unreadNotices > 0 && !state.panel.visible;

  const openAgents = () => {
    if (activeEditor?.kind === "agent" || activeEditor?.kind === "agents") {
      // Re-tapping the active destination reveals its list (iOS tab-bar convention).
      toggleEditorSidebar(activeEditor.id);
      return;
    }
    const target = runtime.activeAgent || runtime.openTabs[0] || runtime.agents[0]?.path;
    if (target) {
      runtime.selectAgent(target);
      openAgentEditor(target);
    } else {
      openEditor({ kind: "agents" });
    }
  };

  if (keyboardOpen) return null;
  return (
    <nav
      aria-label={t("mobile.navAria")}
      data-mobile-nav-bar=""
      className="flex shrink-0 items-stretch border-t bg-sidebar pb-safe px-safe text-sidebar-foreground"
    >
      <NavItem id="library" label={t("bibViews.library")} icon={Library} active={destination === "library"} onClick={() => openBibliographyEditor("library")} />
      <NavItem id="wiki" label={t("views.wiki")} icon={BookOpen} active={destination === "wiki"} onClick={() => openEditor({ kind: "wiki" })} />
      <NavItem id="agents" label={t("views.agents")} icon={Bot} active={destination === "agents"} onClick={openAgents} />
      <NavItem id="acp" label={t("mobile.acp")} icon={Terminal} active={destination === "acp"} badge={pendingAcp > 0} onClick={() => openEditor({ kind: "acp" })} />
      <NavItem id="more" label={t("mobile.more")} icon={Ellipsis} active={destination === "more"} badge={pendingNotices} onClick={props.onMore} />
    </nav>
  );
}

// ---------------------------------------------------------------------------
// "More" sheet
// ---------------------------------------------------------------------------

function MoreTile(props: { label: string; icon: LucideIcon; active?: boolean; badge?: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={props.onClick}
      aria-current={props.active ? "page" : undefined}
      className={cn(
        "relative flex min-h-20 flex-col items-center justify-center gap-1.5 rounded-xl border bg-background px-1 py-3 text-xs font-medium active:bg-accent",
        props.active && "border-primary text-primary",
      )}
    >
      <props.icon className="size-5" aria-hidden />
      <span className="max-w-full truncate">{props.label}</span>
      {props.badge && <span aria-hidden className="absolute right-2 top-2 size-2 rounded-full bg-destructive" />}
    </button>
  );
}

function MoreRow(props: { icon: LucideIcon; label: string; detail?: ReactNode; destructive?: boolean; onClick?: () => void }) {
  return (
    <button
      type="button"
      onClick={props.onClick}
      className={cn("flex min-h-12 w-full items-center gap-3 px-4 text-left text-sm active:bg-accent", props.destructive && "text-destructive")}
    >
      <props.icon className="size-5 shrink-0 text-muted-foreground" aria-hidden />
      <span className="min-w-0 flex-1 truncate">{props.label}</span>
      {props.detail}
    </button>
  );
}

export function MobileMoreSheet(props: { open: boolean; onOpenChange: (open: boolean) => void; onLogout: () => void }) {
  const { t, i18n } = useTranslation("workbench");
  const { t: tc } = useTranslation();
  const runtime = useWorkbenchRuntime();
  const state = useWorkbenchState();
  const { editor } = useActiveEditorContext();
  const { mode } = useTheme();
  const workspace = editor?.kind === "bibliography" ? String(editor.params.workspace ?? "library") : null;
  const theme =
    mode === "light"
      ? { icon: Sun, label: t("theme.light") }
      : mode === "dark"
        ? { icon: Moon, label: t("theme.dark") }
        : { icon: Monitor, label: t("theme.system") };
  const activeInfo = runtime.agents.find((agent) => agent.path === runtime.activeAgent);
  const go = (action: () => void) => {
    props.onOpenChange(false);
    action();
  };
  const current = i18n.language === "en" ? "en" : "zh";

  return (
    <Sheet open={props.open} onOpenChange={props.onOpenChange}>
      <SheetContent side="bottom" showCloseButton={false} className="gap-0 px-0 pb-0" aria-label={t("mobile.more")}>
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain pb-[max(0.5rem,env(safe-area-inset-bottom))]">
          <SheetHeader className="px-4 pb-3">
            <SheetTitle>{t("mobile.workspaces")}</SheetTitle>
          </SheetHeader>
          <div className="grid grid-cols-4 gap-2 px-4">
            <MoreTile label={t("bibViews.manuscripts")} icon={FileText} active={workspace === "manuscripts"} onClick={() => go(() => openBibliographyEditor("manuscripts"))} />
            <MoreTile label={t("bibViews.discover")} icon={Compass} active={workspace === "discover"} onClick={() => go(() => openBibliographyEditor("discover"))} />
            <MoreTile label={t("bibViews.subscriptions")} icon={Rss} active={workspace === "subscriptions"} onClick={() => go(() => openBibliographyEditor("subscriptions"))} />
            <MoreTile label={t("activityBar.configTitle")} icon={Settings} active={editor?.kind === "config"} onClick={() => go(() => openEditor({ kind: "config" }))} />
          </div>

          <div className="mt-4 border-y">
            <MoreRow
              icon={PanelBottom}
              label={t("mobile.panel")}
              detail={state.panel.unreadNotices > 0 ? <span className="rounded-full bg-destructive px-1.5 text-[11px] font-semibold text-white">{state.panel.unreadNotices}</span> : null}
              onClick={() => go(() => setPanelVisible(true))}
            />
            <MoreRow icon={theme.icon} label={t("mobile.theme")} detail={<span className="text-xs text-muted-foreground">{theme.label}</span>} onClick={cycleThemeMode} />
            <div className="flex min-h-12 items-center gap-3 px-4 text-sm">
              <Languages className="size-5 shrink-0 text-muted-foreground" aria-hidden />
              <span className="min-w-0 flex-1 truncate">{tc("app.language.label")}</span>
              <span role="radiogroup" aria-label={tc("app.language.switch")} className="flex rounded-lg border p-0.5">
                {languages.map((lang) => (
                  <button
                    key={lang.value}
                    type="button"
                    role="radio"
                    aria-checked={lang.value === current}
                    onClick={() => setLanguage(lang.value)}
                    className={cn("h-8 rounded-md px-3 text-xs", lang.value === current ? "bg-accent font-semibold text-foreground" : "text-muted-foreground")}
                  >
                    {lang.label}
                  </button>
                ))}
              </span>
            </div>
            <MoreRow icon={LogOut} label={t("activityBar.logout")} destructive onClick={() => go(props.onLogout)} />
          </div>

          <dl className="space-y-1 px-4 py-3 text-xs text-muted-foreground">
            <div className="flex items-center gap-2">
              <span aria-hidden className={cn("size-2 rounded-full", runtime.connected ? "bg-primary" : "bg-destructive")} />
              <dt className="sr-only">{tc("workbench.statusbar.label")}</dt>
              <dd>{runtime.connected ? tc("workbench.statusbar.connected") : tc("workbench.statusbar.disconnected")}</dd>
            </div>
            {runtime.activeAgent && (
              <div className="flex min-w-0 gap-2">
                <dt className="shrink-0">{t("views.agents")}</dt>
                <dd className="min-w-0 truncate text-foreground/80">
                  {leafName(runtime.activeAgent)} · {activeInfo?.model ?? tc("workbench.statusbar.noModel")}
                </dd>
              </div>
            )}
          </dl>
        </div>
      </SheetContent>
    </Sheet>
  );
}

// ---------------------------------------------------------------------------
// Events / notices panel as a bottom sheet
// ---------------------------------------------------------------------------

export function MobilePanelSheet() {
  const { t } = useTranslation("workbench");
  const state = useWorkbenchState();
  return (
    <Sheet open={state.panel.visible} onOpenChange={(open) => setPanelVisible(open)}>
      <SheetContent side="bottom" showCloseButton={false} className="h-[70dvh] gap-0 p-0 pt-2" aria-label={t("bottomPanel.aria")}>
        <div className="flex min-h-0 flex-1 flex-col">
          <BottomPanel />
        </div>
      </SheetContent>
    </Sheet>
  );
}

/** Mobile chrome state bundled for the shell. */
export function useMobileSheets() {
  const [tabsOpen, setTabsOpen] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  return { tabsOpen, setTabsOpen, moreOpen, setMoreOpen };
}
