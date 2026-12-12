/**
 * Activity bar: the 44px icon rail. Top = sidebar containers (literature,
 * knowledge base, agent overview); bottom = panel toggle and settings.
 * Clicking the active container icon hides the side bar (VSCode
 * behavior); clicking it again reveals it.
 */

import { useTranslation } from "react-i18next";
import { BookOpen, FileText, Bot, Compass, FolderCode, FolderTree, Library, LogOut, Monitor, Moon, PanelBottom, PanelLeft, Rss, Search, Settings, Sun } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { setContainer, setSidebarCollapsed, openEditor, useWorkbenchState, type ContainerId } from "../workbench-store";
import { useActiveEditorContext } from "../active-editor-context";
import { openBibliographyEditor } from "../static-commands";
import { openPalette } from "../command-registry";
import { useTheme } from "@/hooks/use-theme";
import { cycleThemeMode } from "@/lib/theme";
import { isTauri } from "@/lib/is-tauri";
import { WindowControls } from "./window-controls";
import { useWorkbenchViews } from "../view-registry";
import { moveWorkbenchView, useViewLayout, workbenchViewLocation } from "../view-layout";
import { setPanelVisible } from "../workbench-store";
import { useAcpPendingPermissionCount } from "@/features/acp";

function RailButton(props: {
  label: string;
  title: string;
  icon: LucideIcon;
  active?: boolean;
  pressed?: boolean;
  badge?: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      size="icon"
      variant="ghost"
      className={cn(
        "relative size-10 shrink-0 rounded-none text-muted-foreground",
        // VSCode-style active marker: a 2px accent bar on the left edge.
        props.active && "text-foreground shadow-[inset_2px_0_0_0] shadow-primary",
      )}
      aria-label={props.label}
      aria-current={props.active ? "page" : undefined}
      aria-pressed={props.pressed}
      title={props.title}
      onClick={props.onClick}
    >
      <props.icon className="size-5" />
      {props.badge && <span aria-hidden className="absolute right-1.5 top-1.5 size-2 rounded-full bg-primary" />}
    </Button>
  );
}

export function ActivityBar(props: {
  mobile: boolean;
  onToggleSidebar: () => void;
  onTogglePanel: () => void;
  onLogout: () => void;
}) {
  const { t } = useTranslation("workbench");
  const state = useWorkbenchState();
  const views = useWorkbenchViews();
  const viewLayout = useViewLayout();
  const { mode } = useTheme();
  const theme = mode === "light" ? { icon: Sun, label: t("theme.light") } : mode === "dark" ? { icon: Moon, label: t("theme.dark") } : { icon: Monitor, label: t("theme.system") };
  const collapsed = state.sidebar.collapsed;

  const containerClick = (container: ContainerId) => {
    // Rail container clicks ALWAYS reveal the side bar with that
    // container — collapsing is the title-bar button / Ctrl+B's job. This
    // keeps repeated clicks idempotent (browse lists stay reachable).
    setContainer(container);
    setSidebarCollapsed(false);
    if (container === "bibliography") openBibliographyEditor();
    if (container === "projects") openEditor({ kind: "plugin-projects" });
  };

  const { editor: activeEditor } = useActiveEditorContext();
  const activeWorkspace = activeEditor?.kind === "bibliography" ? (activeEditor.params.workspace ?? "library") : null;
  const bibActive = !collapsed && state.sidebar.container === "bibliography" && (activeWorkspace === "library" || activeWorkspace === null);
  const wikiActive = !collapsed && state.sidebar.container === "wiki";
  const agentsActive = !collapsed && state.sidebar.container === "agents";
  const vfsActive = !collapsed && state.sidebar.container === "vfs";
  const pendingNotices = state.panel.unreadNotices > 0 && (!state.panel.visible || state.panel.tab !== "notices");
  const pendingAcpApprovals = useAcpPendingPermissionCount();

  return (
    <nav
      aria-label={t("activityBar.navAria")}
      className={cn("flex w-11 min-h-0 shrink-0 flex-col items-center overflow-y-auto border-r bg-sidebar py-1 text-sidebar-foreground", props.mobile && "hidden")}
    >
      <div className="flex flex-col items-center gap-0.5">
        <RailButton
          label={t("views.bibliography")}
          title={t("views.bibliography")}
          icon={Library}
          active={bibActive}
          onClick={() => containerClick("bibliography")}
        />
        <RailButton label={t("bibViews.manuscripts")} title={t("bibViews.manuscripts")} icon={FileText} active={activeWorkspace === "manuscripts"} onClick={() => openBibliographyEditor("manuscripts")} />
        <RailButton label={t("bibViews.discover")} title={t("bibViews.discover")} icon={Compass} active={activeWorkspace === "discover"} onClick={() => openBibliographyEditor("discover")} />
        <RailButton label={t("bibViews.subscriptions")} title={t("bibViews.subscriptions")} icon={Rss} active={activeWorkspace === "subscriptions"} onClick={() => openBibliographyEditor("subscriptions")} />
        <RailButton
          label={t("views.wiki")}
          title={t("activityBar.wikiTitle")}
          icon={BookOpen}
          active={wikiActive}
          onClick={() => containerClick("wiki")}
        />
        <RailButton label={t("views.projects")} title={t("views.projects")} icon={FolderCode} active={!collapsed && state.sidebar.container === "projects"} onClick={() => containerClick("projects")} />
        <RailButton
          label={t("activityBar.vfsLabel")}
          title={t("activityBar.vfsTitle")}
          icon={FolderTree}
          active={vfsActive}
          onClick={() => containerClick("vfs")}
        />
        <RailButton
          label={t("views.agents")}
          title={t("activityBar.agentsTitle")}
          icon={Bot}
          active={agentsActive}
          onClick={() => containerClick("agents")}
        />
        {views.filter(view => !["bibliography", "wiki", "projects", "vfs", "agents"].includes(view.id)).map(view => <RailButton key={view.id} label={view.title} title={view.title} icon={view.icon ?? Library} active={!collapsed && state.sidebar.container === view.id} badge={view.id === "acp" && pendingAcpApprovals > 0} onClick={() => {
          const location = workbenchViewLocation(view.id, viewLayout);
          moveWorkbenchView(view.id, location);
          if (location === "primarySidebar") {
            setContainer(view.id);
            setSidebarCollapsed(false);
          } else if (location === "panel") {
            setPanelVisible(true);
          }
        }} />)}
      </div>
      <div data-tauri-drag-region="" className="min-h-2 w-full flex-1" />
      <div className="flex shrink-0 flex-col items-center gap-0.5">
        <RailButton label={t("activityBar.search")} title={t("activityBar.searchTitle")} icon={Search} onClick={() => openPalette("all")} />
        <RailButton label={collapsed ? t("activityBar.expandSidebar") : t("activityBar.collapseSidebar")} title={collapsed ? t("activityBar.expandSidebarTitle") : t("activityBar.collapseSidebarTitle")} icon={PanelLeft} onClick={props.onToggleSidebar} />
        <RailButton
          label={t("activityBar.togglePanel")}
          title={t("activityBar.panelTitle")}
          icon={PanelBottom}
          pressed={state.panel.visible}
          active={state.panel.visible}
          badge={pendingNotices}
          onClick={props.onTogglePanel}
        />
        <RailButton label={t("activityBar.configTitle")} title={t("activityBar.configTitle")} icon={Settings} onClick={() => openEditor({ kind: "config" })} />
        <RailButton label={t("activityBar.themeLabel", { mode: theme.label })} title={t("activityBar.themeTitle", { mode: theme.label })} icon={theme.icon} onClick={cycleThemeMode} />
        <RailButton label={t("activityBar.logout")} title={t("activityBar.logout")} icon={LogOut} onClick={props.onLogout} />
        {isTauri && <WindowControls vertical />}
      </div>
    </nav>
  );
}
