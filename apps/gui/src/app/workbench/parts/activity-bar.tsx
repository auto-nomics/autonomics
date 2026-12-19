/**
 * Activity bar: application launcher rail (vertical on desktop, compact
 * horizontal bar on mobile). Each workspace icon opens or focuses its
 * corresponding editor container, which independently owns its own sidebar.
 */

import { useTranslation } from "react-i18next";
import {
  BookOpen,
  Bot,
  Compass,
  Database,
  FileText,
  Globe,
  Library,
  LogOut,
  Monitor,
  Moon,
  PanelBottom,
  Rss,
  Search,
  Settings,
  Sun,
  Terminal,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import { Button } from "@/components/ui/button";
import { useTheme } from "@/hooks/use-theme";
import { cycleThemeMode } from "@/lib/theme";
import { useAcpPendingPermissionCount } from "@/features/acp";
import { openPalette } from "../command-registry";
import { useActiveEditorContext } from "../active-editor-context";
import { useWorkbenchRuntime } from "../runtime-context";
import { toggleEditorSidebar } from "../sidebar-toggle-registry";
import { openBibliographyEditor } from "../static-commands";
import { openAgentEditor, openEditor, useWorkbenchState } from "../workbench-store";

function RailButton(props: {
  label: string;
  title: string;
  icon: LucideIcon;
  mobile?: boolean;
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
        props.active &&
          (props.mobile
            ? "text-foreground shadow-[inset_0_-2px_0_0] shadow-primary"
            : "text-foreground shadow-[inset_2px_0_0_0] shadow-primary"),
      )}
      aria-label={props.label}
      aria-current={props.active ? "page" : undefined}
      aria-pressed={props.pressed}
      title={props.title}
      onClick={props.onClick}
    >
      <props.icon className="size-5" />
      {props.badge && (
        <span aria-hidden className="absolute right-1.5 top-1.5 size-2 rounded-full bg-primary" />
      )}
    </Button>
  );
}

export function ActivityBar(props: {
  mobile: boolean;
  onTogglePanel: () => void;
  onLogout: () => void;
}) {
  const { t } = useTranslation("workbench");
  const state = useWorkbenchState();
  const runtime = useWorkbenchRuntime();
  const { mode } = useTheme();
  const theme =
    mode === "light"
      ? { icon: Sun, label: t("theme.light") }
      : mode === "dark"
        ? { icon: Moon, label: t("theme.dark") }
        : { icon: Monitor, label: t("theme.system") };

  const { editor: activeEditor } = useActiveEditorContext();
  const activeWorkspace =
    activeEditor?.kind === "bibliography" ? (activeEditor.params.workspace ?? "library") : null;
  const bibActive = activeWorkspace === "library" || activeEditor?.kind === "reader";
  const wikiActive =
    activeEditor?.kind === "wiki" ||
    activeEditor?.kind === "wiki-entry" ||
    activeEditor?.kind === "wiki-graph";
  const agentsActive = activeEditor?.kind === "agent" || activeEditor?.kind === "agents";
  const acpActive =
    activeEditor?.kind === "acp" ||
    activeEditor?.kind === "acp-session" ||
    activeEditor?.kind === "acp-harnesses";
  const datalakeActive = activeEditor?.kind === "datalake";
  const pendingNotices =
    state.panel.unreadNotices > 0 && (!state.panel.visible || state.panel.tab !== "notices");
  const pendingAcpApprovals = useAcpPendingPermissionCount();

  const openAgents = () => {
    if (activeEditor?.kind === "agent") {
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

  return (
    <nav
      aria-label={t("activityBar.navAria")}
      className={cn(
        "flex shrink-0 items-center bg-sidebar text-sidebar-foreground",
        props.mobile
          ? "h-11 w-full overflow-x-auto border-b px-1"
          : "w-11 min-h-0 flex-col overflow-y-auto border-r py-1",
      )}
    >
      <div className={cn("flex items-center gap-0.5", !props.mobile && "flex-col")}>
        <RailButton
          mobile={props.mobile}
          label={t("views.bibliography")}
          title={t("views.bibliography")}
          icon={Library}
          active={bibActive}
          onClick={() => openBibliographyEditor("library")}
        />
        <RailButton
          mobile={props.mobile}
          label={t("bibViews.manuscripts")}
          title={t("bibViews.manuscripts")}
          icon={FileText}
          active={activeWorkspace === "manuscripts"}
          onClick={() => openBibliographyEditor("manuscripts")}
        />
        <RailButton
          mobile={props.mobile}
          label={t("bibViews.discover")}
          title={t("bibViews.discover")}
          icon={Compass}
          active={activeWorkspace === "discover"}
          onClick={() => openBibliographyEditor("discover")}
        />
        <RailButton
          mobile={props.mobile}
          label={t("bibViews.subscriptions")}
          title={t("bibViews.subscriptions")}
          icon={Rss}
          active={activeWorkspace === "subscriptions"}
          onClick={() => openBibliographyEditor("subscriptions")}
        />
        <RailButton
          mobile={props.mobile}
          label={t("views.wiki")}
          title={t("activityBar.wikiTitle")}
          icon={BookOpen}
          active={wikiActive}
          onClick={() => openEditor({ kind: "wiki" })}
        />
        <RailButton
          mobile={props.mobile}
          label={t("views.agents")}
          title={t("activityBar.agentsTitle")}
          icon={Bot}
          active={agentsActive}
          onClick={openAgents}
        />
        <RailButton
          mobile={props.mobile}
          label={t("views.acp")}
          title={t("views.acp")}
          icon={Terminal}
          active={acpActive}
          badge={pendingAcpApprovals > 0}
          onClick={() => openEditor({ kind: "acp" })}
        />
        <RailButton
          mobile={props.mobile}
          label={t("views.datalake")}
          title={t("views.datalake")}
          icon={Database}
          active={datalakeActive}
          onClick={() => openEditor({ kind: "datalake" })}
        />
        {window.autonomicsBrowser && (
          <RailButton
            mobile={props.mobile}
            label={t("views.browser")}
            title={t("views.browser")}
            icon={Globe}
            active={activeEditor?.kind === "browser"}
            onClick={() => openEditor({ kind: "browser" })}
          />
        )}
      </div>
      <div
        className={props.mobile ? "min-w-2 flex-1" : "min-h-2 w-full flex-1"}
      />
      <div className={cn("flex shrink-0 items-center gap-0.5", !props.mobile && "flex-col")}>
        <RailButton
          mobile={props.mobile}
          label={t("activityBar.search")}
          title={t("activityBar.searchTitle")}
          icon={Search}
          onClick={() => openPalette("all")}
        />
        <RailButton
          mobile={props.mobile}
          label={t("activityBar.togglePanel")}
          title={t("activityBar.panelTitle")}
          icon={PanelBottom}
          pressed={state.panel.visible}
          active={state.panel.visible}
          badge={pendingNotices}
          onClick={props.onTogglePanel}
        />
        <RailButton
          mobile={props.mobile}
          label={t("activityBar.configTitle")}
          title={t("activityBar.configTitle")}
          icon={Settings}
          active={activeEditor?.kind === "config"}
          onClick={() => openEditor({ kind: "config" })}
        />
        <RailButton
          mobile={props.mobile}
          label={t("activityBar.themeLabel", { mode: theme.label })}
          title={t("activityBar.themeTitle", { mode: theme.label })}
          icon={theme.icon}
          onClick={cycleThemeMode}
        />
        <RailButton
          mobile={props.mobile}
          label={t("activityBar.logout")}
          title={t("activityBar.logout")}
          icon={LogOut}
          onClick={props.onLogout}
        />
      </div>
    </nav>
  );
}
