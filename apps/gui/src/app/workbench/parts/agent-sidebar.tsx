import { useState } from "react";
import { useTranslation } from "react-i18next";
import { History, List, Plus, SlidersHorizontal } from "lucide-react";
import { AgentInspector, openAgentDialog } from "@/features/agent";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useContainerSidebar } from "@/components/ui/container-sidebar";
import { useWorkbenchRuntime } from "../runtime-context";
import { AgentListPanel } from "./agent-list-panel";

export function AgentSidebar({
  onSpawn,
  agentPath,
  initialView = "list",
}: {
  onSpawn: () => void;
  agentPath?: string;
  initialView?: "list" | "overview";
}) {
  const { t } = useTranslation("workbench");
  const runtime = useWorkbenchRuntime();
  const sidebar = useContainerSidebar();
  const [view, setView] = useState<"list" | "overview">(initialView);
  const inspectedAgent = agentPath ?? runtime.activeAgent;

  return (
    <div role="group" aria-label={t("agentSidebar.groupAria")} className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-9 shrink-0 items-center gap-0.5 border-b px-2">
        <div role="tablist" aria-label={t("agentSidebar.tabsAria")} className="flex items-center gap-0.5">
          {(
            [
              { id: "list", label: t("agentSidebar.list"), icon: List },
              { id: "overview", label: t("agentSidebar.overview"), icon: SlidersHorizontal },
            ] as const
          ).map((tab) => (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={view === tab.id}
              aria-controls={`agent-sidebar-${tab.id}`}
              tabIndex={view === tab.id ? 0 : -1}
              aria-label={tab.label}
              title={tab.label}
              className={cn(
                "grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground",
                view === tab.id && "bg-secondary text-secondary-foreground",
              )}
              onClick={() => setView(tab.id)}
              onKeyDown={(event) => {
                if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
                event.preventDefault();
                const next = tab.id === "list" ? "overview" : "list";
                setView(next);
                event.currentTarget.parentElement
                  ?.querySelector<HTMLButtonElement>(`[aria-controls="agent-sidebar-${next}"]`)
                  ?.focus();
              }}
            >
              <tab.icon className="size-4" />
            </button>
          ))}
        </div>
        <span className="flex-1" />
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("agentSidebar.resume")}
          title={t("agentSidebar.resume")}
          onClick={() => { sidebar.closeIfDrawer(); openAgentDialog("resume"); }}
        >
          <History />
        </Button>
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("agentSidebar.create")}
          title={t("agentSidebar.create")}
          onClick={() => { sidebar.closeIfDrawer(); onSpawn(); }}
        >
          <Plus />
        </Button>
      </div>
      <AgentListPanel runtime={runtime} active={view === "list"} />
      <div
        id="agent-sidebar-overview"
        role="tabpanel"
        aria-label={t("agentSidebar.overview")}
        hidden={view !== "overview"}
        className={cn("min-h-0 flex-1 flex-col overflow-hidden", view === "overview" ? "flex" : "hidden")}
      >
        <AgentInspector
          activeAgent={inspectedAgent}
          activeInfo={
            runtime.agents.find((agent) => agent.path === inspectedAgent) ??
            (runtime.agentModels[inspectedAgent]
              ? { path: inspectedAgent, agent_id: null, status: "Idle", ...runtime.agentModels[inspectedAgent] }
              : undefined)
          }
          status={runtime.statuses[inspectedAgent]}
          plan={runtime.plans[inspectedAgent] ?? null}
          usage={runtime.usage[inspectedAgent] ?? null}
          display={runtime.display}
          inspectorOpen={view === "overview"}
          onToggleDisplay={(key) => void runtime.toggleDisplay(key)}
          onOpenCopy={() => openAgentDialog("copy")}
          onOpenHistory={() => openAgentDialog("history")}
          onRefreshHistory={runtime.refreshHistory}
        />
      </div>
    </div>
  );
}
