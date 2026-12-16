/**
 * Bottom panel: global runtime output tabs (Events and Notices).
 */

import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";
import { useWorkbenchRuntime } from "../runtime-context";
import { setPanelTab, setPanelVisible, useWorkbenchState, type PanelTab } from "../workbench-store";

function EventsView() {
  const { t } = useTranslation("workbench");
  const runtime = useWorkbenchRuntime();
  return (
    <ScrollArea className="min-h-0 flex-1" contentClassName="p-2 font-mono text-[11px]">
      {runtime.frameLog.map((entry, index) => (
        <div key={`${entry.seq}-${index}`} className="flex gap-2 py-px">
          <span className="shrink-0 text-muted-foreground/70">
            {new Date(entry.time).toLocaleTimeString()}
          </span>
          <Badge variant="outline">{entry.kind}</Badge>
          <span className="min-w-0 truncate">{entry.summary}</span>
        </div>
      ))}
      {!runtime.frameLog.length && (
        <div className="p-4 text-xs text-muted-foreground">{t("panel.eventsEmpty")}</div>
      )}
    </ScrollArea>
  );
}

function NoticesView() {
  const { t } = useTranslation("workbench");
  const runtime = useWorkbenchRuntime();
  return (
    <ScrollArea className="min-h-0 flex-1" contentClassName="p-2 text-xs">
      {runtime.notices.map((entry, index) => (
        <div key={`${entry.seq}-${index}`} className="flex gap-2 rounded-md border p-1.5">
          <span className="shrink-0 text-muted-foreground">
            {new Date(entry.time).toLocaleTimeString()}
          </span>
          <span className="min-w-0 break-all">{JSON.stringify(entry.data)}</span>
        </div>
      ))}
      {!runtime.notices.length && (
        <div className="p-4 text-muted-foreground">{t("panel.noticesEmpty")}</div>
      )}
    </ScrollArea>
  );
}

const PANEL_TABS: readonly { id: PanelTab; titleKey: "views.events" | "views.notices" }[] = [
  { id: "events", titleKey: "views.events" },
  { id: "notices", titleKey: "views.notices" },
];

export function BottomPanel() {
  const { t } = useTranslation("workbench");
  const state = useWorkbenchState();
  const activeTab: PanelTab = state.panel.tab === "notices" ? "notices" : "events";

  return (
    <section
      data-bottom-panel=""
      aria-label={t("bottomPanel.aria")}
      className="flex h-full min-h-0 flex-col bg-background"
    >
      <div
        className="flex h-8 shrink-0 items-center gap-1 border-b px-1.5"
        role="tablist"
        aria-label={t("bottomPanel.tabsAria")}
      >
        {PANEL_TABS.map((tab) => {
          const title = t(tab.titleKey);
          const selected = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-label={title}
              aria-selected={selected}
              className={cn(
                "rounded-md px-2 py-0.5 text-xs",
                selected ? "bg-accent text-foreground" : "text-muted-foreground",
              )}
              onClick={() => setPanelTab(tab.id)}
            >
              {title}
              {tab.id === "notices" && state.panel.unreadNotices > 0 && (
                <span className="ml-1">{state.panel.unreadNotices}</span>
              )}
            </button>
          );
        })}
        <span className="flex-1" />
        <Button
          size="icon-xs"
          variant="ghost"
          className="ml-auto"
          aria-label={t("bottomPanel.collapse")}
          onClick={() => setPanelVisible(false)}
        >
          <X />
        </Button>
      </div>
      {activeTab === "notices" ? <NoticesView /> : <EventsView />}
    </section>
  );
}
