// ACP session inspector: overview, plan, session settings, MCP servers,
// view toggles and actions. Shared by the left workspace inspector and the
// right session-settings sidebar, built from the same agent components.
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { RefreshCw, Server, Square, Terminal } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { useWorkbenchRuntime } from "@/app/workbench/runtime-context";
import { AgentPlan, InspectorHeading, InspectorViewToggles } from "@/features/agent";
import {
  fetchAcpSessionMcp,
  restartAcpSession,
  setAcpConfigOption,
  setAcpMode,
  setAcpModel,
  stopAcpSession,
  updateAcpSession,
} from "./acp-api";
import { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
import { loadAcpSessionDetail, recordAcpSessionError, useAcpState } from "./acp-store";
import { AcpRemoteTargets } from "./acp-remote-targets";
import { AcpWorkspacePanel } from "./acp-workspace-panel";
import { useAcpWorkspaces } from "./acp-workspace-store";
import type {
  ConfigOption,
  McpAccessMode,
  PermissionMode,
  SessionDetail,
  SessionMcpView,
} from "./acp-types";

export function reportAcpError(cause: unknown) {
  toast.error(cause instanceof Error ? cause.message : String(cause));
}

/** Surface an ACP session error inside that session's message list as well as
 *  a toast notification so errors remain visible in context. */
export function reportAcpSessionError(sessionId: string, cause: unknown) {
  const message = recordAcpSessionError(sessionId, cause);
  toast.error(message);
}

/** The session's model: a `model` config option when the harness exposes
 *  one, else the legacy `session/set_model` state. */
export function acpModelSource(detail: SessionDetail) {
  const option = detail.config_options.find((opt) => opt.category === "model" || opt.id === "model");
  if (option && (option.options.length > 0 || !detail.models?.available_models.length)) {
    const nameCounts = new Map<string, number>();
    for (const choice of option.options) {
      nameCounts.set(choice.name, (nameCounts.get(choice.name) ?? 0) + 1);
    }
    return {
      kind: "config" as const,
      optionId: option.id,
      current: option.current_value,
      // The composer pill lists and returns choice names; `value` is the wire id.
      // Disambiguate colliding display names across groups so selection stays exact.
      choices: option.options.map((choice) => ({
        name:
          (nameCounts.get(choice.name) ?? 0) > 1 && choice.group
            ? `${choice.name} (${choice.group})`
            : choice.name,
        value: choice.value,
      })),
    };
  }
  if (detail.models?.available_models.length) {
    return {
      kind: "legacy" as const,
      current: detail.models.current_model_id,
      choices: detail.models.available_models.map((model) => ({ name: model.name, value: model.model_id })),
    };
  }
  return null;
}

/** The session's reasoning/effort config option, when the harness exposes one
 *  (ACP `thought_level` category or `effort` / `reasoning_effort` id). */
export function acpEffortSource(detail: SessionDetail) {
  const option = detail.config_options.find(
    (opt) =>
      opt.category === "thought_level" ||
      opt.id === "thought_level" ||
      opt.id === "effort" ||
      opt.id === "reasoning_effort",
  );
  if (!option || option.options.length === 0) return null;
  return {
    optionId: option.id,
    current: option.current_value,
    choices: option.options.map((choice) => ({
      value: choice.value,
      label: choice.name,
      hint: choice.description ?? undefined,
    })),
  };
}

const selectClass = "h-9 md:h-7 w-full min-w-0 rounded-md px-2 text-xs";

type SelectOption = { value: string; label: string };

function SettingRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-2">
      <span className="shrink-0">{label}</span>
      {children}
    </div>
  );
}

function SelectSetting({ label, value, disabled, onChange, options }: {
  label: string;
  value: string;
  disabled: boolean;
  onChange: (value: string) => void;
  options: SelectOption[];
}) {
  return (
    <div className="flex flex-col gap-1 sm:flex-row sm:items-center sm:justify-between sm:gap-2">
      <span className="shrink-0 text-muted-foreground sm:text-foreground">{label}</span>
      <Select items={options} value={value} disabled={disabled} onValueChange={(next) => onChange(next as string)}>
        <SelectTrigger aria-label={label} title={label} className={selectClass}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {options.map((option) => (
            <SelectItem key={option.value} value={option.value}>{option.label}</SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

function DiagnosticsDialog({ detail, open, onOpenChange }: { detail: SessionDetail; open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation("acp");
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("session.diagnosticsTitle")}</DialogTitle>
          <DialogDescription className="font-mono">{detail.harness_name} · {detail.cwd}</DialogDescription>
        </DialogHeader>
        {detail.stderr.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("session.diagnosticsEmpty")}</p>
        ) : (
          <pre className="max-h-80 overflow-auto rounded-lg border bg-muted/40 p-3 font-mono text-xs whitespace-pre-wrap text-muted-foreground">
            {detail.stderr.join("\n")}
          </pre>
        )}
      </DialogContent>
    </Dialog>
  );
}

/** Session-level controls for the open ACP session; renders the same
 *  "nothing selected" placeholder as the agent inspector when none is open. */
export function AcpInspector(props: {
  sessionId: string | null;
  /** The workspace shown when no session is selected. */
  workspaceId?: string | null;
  onNewSession?: (workspaceId: string) => void;
  onNewWorktree?: (workspaceId: string) => void;
  /** The right settings sidebar splits the workspace file browser into its own tab. */
  workspacePanelSection?: "settings";
}) {
  const { t } = useTranslation(["acp", "agent"]);
  const { sessionId, workspaceId } = props;
  const acp = useAcpState();
  const workspaceState = useAcpWorkspaces();
  const inspectedWorkspace = workspaceId
    ? (workspaceState.workspaces ?? []).find((item) => item.id === workspaceId)
    : undefined;
  const runtime = useWorkbenchRuntime();
  const detail = sessionId ? acp.details[sessionId] : undefined;
  const [busy, setBusy] = useState(false);
  const [diagOpen, setDiagOpen] = useState(false);
  const [mcpView, setMcpView] = useState<SessionMcpView | null>(null);

  const hasDetail = Boolean(detail);

  useEffect(() => {
    if (sessionId && !hasDetail) void loadAcpSessionDetail(sessionId);
  }, [sessionId, hasDetail]);

  useEffect(() => {
    if (!sessionId) {
      setMcpView(null);
      return;
    }
    let active = true;
    void fetchAcpSessionMcp(sessionId)
      .then((view) => {
        if (active) setMcpView(view);
      })
      .catch(() => {
        if (active) setMcpView(null);
      });
    return () => {
      active = false;
    };
  }, [sessionId, acp.mcpRevision, detail?.live, detail?.attach_mcp]);

  if (!sessionId) {
    // A workspace with no session yet is inspected on its own.
    if (inspectedWorkspace) {
      return (
        <ScrollArea className="min-h-0 flex-1" contentClassName="space-y-4 p-3">
          <AcpWorkspacePanel
            workspace={inspectedWorkspace}
            reloadKey={workspaceState.filesRevision[inspectedWorkspace.id] ?? 0}
            onNewSession={props.onNewSession}
            onNewWorktree={props.onNewWorktree}
          />
        </ScrollArea>
      );
    }
    return (
      <ScrollArea className="min-h-0 flex-1" contentClassName="space-y-4 p-3">
        <div className="rounded-md border border-dashed p-2 text-xs text-muted-foreground">
          {t("agent:inspector.noAgentSelected")}
        </div>
      </ScrollArea>
    );
  }
  if (!detail) {
    return <div className="p-3 text-xs text-muted-foreground">{t("acp:session.loading")}</div>;
  }

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await action();
    } catch (cause) {
      reportAcpSessionError(detail.id, cause);
    } finally {
      setBusy(false);
    }
  };
  const models = acpModelSource(detail);
  const hasModeConfigOption = detail.config_options.some((opt) => opt.category === "mode" || opt.id === "mode");
  const harnessIcon = resolveHarnessIconProps(detail, acp.harnesses);
  const sessionWorkspace = detail.workspace_id
    ? (workspaceState.workspaces ?? []).find((item) => item.id === detail.workspace_id)
    : undefined;
  // A harness changes files while it runs: the listing follows each finished
  // tool call, each status change, and every change made from this panel.
  const toolCalls = detail.events.filter((event) => event.kind === "tool_call").length;
  const sessionFilesKey = `${workspaceState.filesRevision[detail.workspace_id ?? ""] ?? 0}:${detail.status}:${toolCalls}`;

  return (
    <>
      <ScrollArea className="min-h-0 flex-1" contentClassName="space-y-4 p-3">
        <section>
          <InspectorHeading>{t("agent:inspector.overview")}</InspectorHeading>
          <Card className="p-2.5 text-xs">
            <div className="truncate" title={detail.title}>{detail.title}</div>
            <div className="mt-1.5 space-y-1 text-muted-foreground">
              <div className="flex justify-between gap-2">
                <span className="shrink-0">{t("inspector.harness")}</span>
                <span
                  className="inline-flex min-w-0 items-center gap-1.5"
                  title={detail.agent_info ? `${detail.agent_info.title || detail.agent_info.name} ${detail.agent_info.version ?? ""}` : undefined}
                >
                  <AcpAgentIcon {...harnessIcon} variant="inline" size={13} />
                  <span className="truncate">{detail.harness_name}</span>
                </span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="shrink-0">{t("agent:inspector.model")}</span>
                <span className="truncate">{models?.choices.find((choice) => choice.value === models.current)?.name ?? models?.current ?? "—"}</span>
              </div>
              <div className="flex justify-between gap-2">
                <span className="shrink-0">{t("agent:inspector.status")}</span>
                <span className="truncate">{t(`status.${detail.status}`)}</span>
              </div>
              {detail.usage?.used != null && detail.usage.size != null && (
                <div className="flex justify-between gap-2">
                  <span className="shrink-0">{t("inspector.context")}</span>
                  <span className="shrink-0 tabular-nums">
                    {t("session.usageLabel", { used: detail.usage.used.toLocaleString(), size: detail.usage.size.toLocaleString() })}
                  </span>
                </div>
              )}
              {detail.usage?.cost_amount != null && (
                <div className="flex justify-between gap-2">
                  <span className="shrink-0">{t("inspector.cost")}</span>
                  <span className="shrink-0 tabular-nums">{detail.usage.cost_amount.toFixed(4)} {detail.usage.cost_currency ?? "USD"}</span>
                </div>
              )}
              <div className="flex justify-between gap-2">
                <span className="shrink-0">{t("inspector.cwd")}</span>
                <span className="truncate" title={[detail.cwd, ...detail.additional_dirs].join("\n")}>
                  {detail.cwd}
                  {detail.additional_dirs.length > 0 && ` (+${detail.additional_dirs.length})`}
                </span>
              </div>
            </div>
          </Card>
        </section>

        {sessionWorkspace && (
          <AcpWorkspacePanel
            key={sessionWorkspace.id}
            compact
            section={props.workspacePanelSection}
            includeGit={props.workspacePanelSection !== "settings"}
            workspace={sessionWorkspace}
            reloadKey={sessionFilesKey}
          />
        )}

        <AgentPlan steps={detail.plan.map((entry) => ({ step: entry.content, status: entry.status }))} />

        <section>
          <InspectorHeading>{t("inspector.sessionSettings")}</InspectorHeading>
          <Card size="sm" className="gap-0 py-0">
            <CardContent className="space-y-2.5 p-2.5 text-xs">
              {detail.config_options.map((option: ConfigOption) => (
                <SelectSetting
                  key={option.id}
                  label={option.name}
                  value={option.current_value}
                  disabled={busy || detail.status === "running" || detail.status === "starting"}
                  onChange={(value) => void run(() => setAcpConfigOption(detail.id, option.id, value))}
                  options={option.options.map((choice) => ({ value: choice.value, label: choice.name }))}
                />
              ))}
              {models?.kind === "legacy" && detail.models && detail.models.available_models.length > 0 && (
                <SelectSetting
                  label={t("session.modelLabel")}
                  value={detail.models.current_model_id}
                  disabled={busy || detail.status === "running" || detail.status === "starting"}
                  onChange={(value) => void run(() => setAcpModel(detail.id, value))}
                  options={detail.models.available_models.map((model) => ({ value: model.model_id, label: model.name }))}
                />
              )}
              {!hasModeConfigOption && detail.modes && detail.modes.available_modes.length > 0 && (
                <SelectSetting
                  label={t("session.modeLabel")}
                  value={detail.modes.current_mode_id}
                  disabled={busy || detail.status === "running" || detail.status === "starting"}
                  onChange={(value) => void run(() => setAcpMode(detail.id, value))}
                  options={detail.modes.available_modes.map((mode) => ({ value: mode.id, label: mode.name }))}
                />
              )}
              <SelectSetting
                label={t("newSessionDialog.permissionMode")}
                value={detail.permission_mode}
                disabled={busy}
                onChange={(value) => void run(() => updateAcpSession(detail.id, { permission_mode: value as PermissionMode }))}
              options={[
                { value: "ask", label: t("permissions.ask") },
                { value: "auto_allow_workspace", label: t("permissions.auto_allow_workspace") },
                { value: "auto_allow_all", label: t("permissions.auto_allow_all") },
              ]}
            />
              <SettingRow label={t("newSessionDialog.attachMcp")}>
                <Switch
                  size="sm"
                  aria-label={t("newSessionDialog.attachMcp")}
                  checked={detail.attach_mcp}
                  disabled={busy}
                  onCheckedChange={(checked) => void run(() => updateAcpSession(detail.id, { attach_mcp: Boolean(checked) }))}
                />
              </SettingRow>
              {detail.attach_mcp && (
                <SelectSetting
                  label={t("mcpAccess.label")}
                  value={detail.mcp_access ?? "read_only"}
                  disabled={busy}
                  onChange={(value) =>
                    void run(() =>
                      updateAcpSession(detail.id, { mcp_access: value as McpAccessMode }),
                    )
                  }
                options={[
                  { value: "read_only", label: t("mcpAccess.read_only") },
                  { value: "curate", label: t("mcpAccess.curate") },
                  { value: "full", label: t("mcpAccess.full") },
                ]}
              />
              )}
            </CardContent>
          </Card>
        </section>

        <section data-testid="acp-session-mcp-tray">
          <InspectorHeading>{t("inspector.mcpServers")}</InspectorHeading>
          <Card size="sm" className="gap-0 py-0">
            <CardContent className="space-y-2 p-2.5 text-xs">
              {mcpView?.ignores_session_mcp ? (
                <p className="text-[11px] text-muted-foreground">{mcpView.ignores_session_mcp}</p>
              ) : !mcpView || mcpView.servers.length === 0 ? (
                <p className="text-[11px] text-muted-foreground">{t("inspector.mcpEmpty")}</p>
              ) : (
                <div className="space-y-1.5">
                  {mcpView.servers.map((srv) => (
                    <div
                      key={`${srv.source ?? "other"}:${srv.name}`}
                      className="flex items-center justify-between gap-2"
                    >
                      <div className="flex min-w-0 items-center gap-1.5">
                        <Server className="size-3 shrink-0 text-muted-foreground" />
                        <span className="truncate font-mono text-[11px]">{srv.name}</span>
                        {srv.source && (
                          <span className="text-[10px] text-muted-foreground">{srv.source}</span>
                        )}
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        {srv.change && (
                          <Badge variant="destructive" className="px-1 py-0 text-[9px]">
                            {t(`inspector.mcpDrift.${srv.change}`)}
                          </Badge>
                        )}
                        <Badge variant="outline" className="px-1 py-0 text-[9px]">
                          {t(`inspector.mcpStatus.${srv.status}`)}
                        </Badge>
                      </div>
                    </div>
                  ))}
                </div>
              )}
              {detail.attach_mcp && !mcpView?.ignores_session_mcp && (
                <AcpRemoteTargets key={detail.id} sessionId={detail.id} />
              )}
              {mcpView?.restart_recommended && (
                <Button
                  size="xs"
                  variant="secondary"
                  className="w-full"
                  disabled={busy}
                  onClick={() =>
                    void run(async () => {
                      await restartAcpSession(detail.id);
                      await loadAcpSessionDetail(detail.id);
                      const next = await fetchAcpSessionMcp(detail.id);
                      setMcpView(next);
                    })
                  }
                >
                  <RefreshCw className="size-3" />
                  {t("inspector.restartToApplyMcp")}
                </Button>
              )}
            </CardContent>
          </Card>
        </section>

        <InspectorViewToggles
          display={runtime.display}
          onToggleDisplay={(key) => void runtime.toggleDisplay(key)}
        />

        <section>
          <InspectorHeading>{t("agent:inspector.actions")}</InspectorHeading>
          <Card size="sm" className="gap-0 py-0">
            <CardContent className="p-1.5">
              <div className="grid grid-cols-2 gap-1.5">
                <Button size="xs" variant="secondary" onClick={() => setDiagOpen(true)}>
                  <Terminal />{t("session.diagnostics")}
                  {detail.stderr.length > 0 && <span className="tabular-nums text-muted-foreground">{detail.stderr.length}</span>}
                </Button>
                {detail.live && (
                  <Button size="xs" variant="secondary" disabled={busy} onClick={() => void run(() => stopAcpSession(detail.id))}>
                    <Square />{t("session.stop")}
                  </Button>
                )}
              </div>
            </CardContent>
          </Card>
        </section>
      </ScrollArea>
      <DiagnosticsDialog detail={detail} open={diagOpen} onOpenChange={setDiagOpen} />
    </>
  );
}
