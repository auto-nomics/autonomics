import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, ArrowLeftRight, Bot, CircleDashed, ExternalLink } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useWorkbenchRuntime } from "@/app/workbench/runtime-context";
import { openAgentEditor } from "@/app/workbench/workbench-store";
import { appAlert } from "@/app/app-alert-dialog";
import { gatewayRequest } from "@/gateway";
import {
  AgentComposer,
  AgentStatusIcon,
  AgentTranscript,
  QueuedMessages,
  TokenUsageBadge,
  leafName,
  statusLabel,
} from "@/features/agent";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import type { AgentBody } from "./cell-kinds";

function ExistingAgentPicker({
  currentAgentId,
  currentAgentPath,
  saving,
  onSelect,
  onCancel,
}: {
  currentAgentId?: string;
  currentAgentPath?: string;
  saving?: boolean;
  onSelect: (handle: AgentBody) => Promise<boolean>;
  onCancel: () => void;
}) {
  const { t } = useTranslation("agent");
  const runtime = useWorkbenchRuntime();
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    void runtime.refreshStoredAgents("");
    return () => {
      if (searchTimer.current) clearTimeout(searchTimer.current);
    };
  }, [runtime.refreshStoredAgents]);

  const searchStoredDebounced = (query: string) => {
    if (searchTimer.current) clearTimeout(searchTimer.current);
    searchTimer.current = setTimeout(() => {
      void runtime.refreshStoredAgents(query);
    }, 250);
  };

  const livePaths = new Set(runtime.agents.map((agent) => agent.path));
  const storedOnly = runtime.storedAgents.filter((stored) => {
    if (runtime.agents.some((agent) => agent.agent_id === stored.id)) return false;
    return !livePaths.has(stored.name);
  });

  const isCurrent = (id?: string | null, path?: string) =>
    Boolean((currentAgentId && id && currentAgentId === id) || (currentAgentPath && path && currentAgentPath === path));

  return (
    <div className="flex flex-col gap-2 text-sm" data-agent-cell-picker="">
      <div className="overflow-hidden rounded-md border bg-background">
        <Command loop>
          <CommandInput
            autoFocus
            placeholder="搜索并引用现有 Agent…"
            onValueChange={searchStoredDebounced}
          />
          <CommandList className="max-h-60">
            <CommandEmpty>{t("picker.empty")}</CommandEmpty>
            {runtime.agents.length > 0 && (
              <CommandGroup heading={t("picker.runningGroup")}>
                {runtime.agents.map((agent) => {
                  const id = agent.agent_id ?? runtime.storedIds[agent.path] ?? "";
                  return (
                    <CommandItem
                      key={agent.path}
                      disabled={saving}
                      value={`${leafName(agent.path)} ${agent.path}`}
                      data-checked={isCurrent(id, agent.path) ? "true" : undefined}
                      onSelect={() => {
                        void onSelect({ agent_id: id, agent_path: agent.path });
                      }}
                    >
                      <AgentStatusIcon status={runtime.statuses[agent.path]} />
                      <span className="truncate font-medium">{leafName(agent.path) || agent.path}</span>
                      <span title={agent.path} className="min-w-0 truncate pl-2 text-xs text-muted-foreground">
                        {agent.path}
                      </span>
                      {agent.model && (
                        <span className="ml-auto shrink-0 text-[11px] text-muted-foreground">
                          {agent.model}
                        </span>
                      )}
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}
            {storedOnly.length > 0 && (
              <CommandGroup heading={t("picker.storedGroup")}>
                {storedOnly.map((stored) => (
                  <CommandItem
                    key={stored.id}
                    disabled={saving}
                    value={`${leafName(stored.name)} ${stored.name}`}
                    data-checked={isCurrent(stored.id, stored.name) ? "true" : undefined}
                    onSelect={() => {
                      void onSelect({ agent_id: stored.id, agent_path: stored.name });
                    }}
                  >
                    <CircleDashed className="size-3 shrink-0 text-muted-foreground" />
                    <span className="truncate font-medium">{leafName(stored.name) || stored.name}</span>
                    <span title={stored.name} className="min-w-0 truncate pl-2 text-xs text-muted-foreground">
                      {stored.name}
                    </span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}
          </CommandList>
        </Command>
      </div>
      <div className="flex justify-end gap-2">
        <Button type="button" size="sm" variant="ghost" disabled={saving} onClick={onCancel}>
          取消
        </Button>
      </div>
    </div>
  );
}

/**
 * Embedded Agent cell inside a wiki entry.
 *
 * Keeps only the reference handle (`agent_id`, `agent_path`) in `wiki_cells`;
 * full conversation history and execution live in `agent.db` and the runtime
 * store. Reuses `AgentTranscript`, `QueuedMessages` and `AgentComposer` from
 * `@/features/agent`, showing the composer input box ONLY while the cell is in
 * edit mode.
 */
export function AgentCell({
  body,
  editing,
  saving,
  fullscreen = false,
  onStartEdit,
  onCancelEdit,
  onBind,
}: {
  body: AgentBody | null;
  editing: boolean;
  saving: boolean;
  fullscreen?: boolean;
  onStartEdit: () => void;
  onCancelEdit: () => void;
  onBind: (next: AgentBody) => Promise<boolean>;
}) {
  const { t } = useTranslation("agent");
  const runtime = useWorkbenchRuntime();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [picking, setPicking] = useState(false);
  const [missing, setMissing] = useState(false);

  // Close the inline switcher whenever edit mode closes.
  useEffect(() => {
    if (!editing) setPicking(false);
  }, [editing]);

  // Agent cells keep no unsaved document draft (the composer draft lives in
  // the runtime store per agent), so clicking anywhere outside the cell
  // releases edit mode and hides the composer.
  useEffect(() => {
    if (!editing) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      const cell = rootRef.current?.closest("[data-canvas-cell-boundary], [data-cell-kind='agent']") ?? rootRef.current;
      if (cell?.contains(target)) return;
      if (
        target instanceof Element
        && target.closest(
          "[role='dialog'], [role='alertdialog'], [role='menu'], [role='listbox'], [data-slot='popover-content'], [data-slot='dialog-content'], [data-slot='select-content'], [data-slot='dropdown-menu-content']",
        )
      ) {
        return;
      }
      onCancelEdit();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [editing, onCancelEdit]);

  // Follow live renames by stable `agent_id` when available.
  const liveMatch = body?.agent_id
    ? runtime.agents.find((agent) => agent.agent_id === body.agent_id)
    : body?.agent_path
      ? runtime.agents.find((agent) => agent.path === body.agent_path)
      : undefined;
  const storedMatch = body?.agent_id
    ? runtime.storedAgents.find((stored) => stored.id === body.agent_id)
    : undefined;
  const agentPath = liveMatch?.path ?? storedMatch?.name ?? body?.agent_path ?? "";
  const agentId = liveMatch?.agent_id ?? body?.agent_id ?? "";

  useEffect(() => {
    let cancelled = false;
    setMissing(false);
    if (!runtime.connected || !agentPath) return;
    void runtime.ensureAgentContext(agentPath, agentId || undefined).then((result) => {
      if (!cancelled) setMissing(Boolean(result.missing));
    });
    return () => {
      cancelled = true;
    };
  }, [runtime.connected, agentPath, agentId, runtime.ensureAgentContext]);

  const refreshEffort = useCallback(() => {
    if (editing && agentPath && !missing) {
      void runtime.refreshAgentEffort(agentPath);
    }
  }, [editing, agentPath, missing, runtime.refreshAgentEffort]);

  useEffect(() => {
    if (editing && agentPath && !missing) {
      void runtime.refreshAgentEffort(agentPath);
    }
  }, [editing, agentPath, missing, runtime.refreshAgentEffort]);

  const handleSelectAgent = async (handle: AgentBody): Promise<boolean> => {
    const ok = await onBind({ agent_id: handle.agent_id, agent_path: handle.agent_path });
    if (ok) {
      setPicking(false);
      setMissing(false);
    }
    return ok;
  };

  // Unbound cell: read mode invites binding; edit mode opens the existing-agent picker.
  if (!body || !agentPath) {
    if (!editing) {
      return (
        <div className="flex items-center justify-between gap-2 py-1 text-sm">
          <p className="j-PlaceholderContent m-0">空 Agent cell，双击或点击选择引用现有 Agent</p>
          <Button type="button" size="xs" variant="outline" onClick={onStartEdit}>
            <Bot className="size-3.5" />
            选择 Agent
          </Button>
        </div>
      );
    }
    return (
      <div ref={rootRef} className={fullscreen ? "min-h-0 flex-1 overflow-y-auto" : undefined}>
        <ExistingAgentPicker
          saving={saving}
          onSelect={handleSelectAgent}
          onCancel={onCancelEdit}
        />
      </div>
    );
  }

  const status = runtime.statuses[agentPath];
  const running = statusLabel(status);
  const messages = runtime.messages[agentPath] ?? [];
  const historyLoading = runtime.historyLoading[agentPath] ?? false;
  const streaming = runtime.streaming[agentPath] ?? null;
  const queued = runtime.queuedMessages[agentPath] ?? [];
  const usage = runtime.usage[agentPath] ?? null;
  const modelInfo = runtime.agentModels[agentPath];
  const currentModelSpec = liveMatch?.model ?? modelInfo?.model ?? null;
  const displayName = leafName(agentPath) || agentPath;
  const busy = runtime.sendingPaths[agentPath] ? "send" : runtime.busy === "send" ? null : runtime.busy;

  const openInTab = () => {
    runtime.selectAgent(agentPath);
    openAgentEditor(agentPath);
  };

  const handleBranch = (role: "user" | "assistant", text: string) => {
    void runtime
      .branchFrom(agentPath, role, text)
      .then((branchPath) => {
        if (branchPath) {
          runtime.selectAgent(branchPath);
          openAgentEditor(branchPath);
        }
      })
      .catch((cause) =>
        void appAlert({
          title: t("common:alert.operationFailed", { defaultValue: "操作失败" }),
          description: String(cause),
          destructive: true,
        }),
      );
  };

  return (
    <div
      ref={rootRef}
      className={fullscreen ? "flex h-full min-h-0 flex-1 min-w-0 flex-col" : "flex min-h-full min-w-0 flex-col"}
      data-agent-cell={agentPath}
    >
      <div
        className="flex h-8 shrink-0 items-center gap-2 border-b border-border/50 px-1 text-xs text-muted-foreground"
        data-agent-cell-header=""
      >
        <AgentStatusIcon status={status} />
        <span className="truncate font-medium text-foreground" title={agentPath}>
          {displayName}
        </span>
        {displayName !== agentPath && (
          <span className="hidden min-w-0 truncate text-[11px] text-muted-foreground/80 sm:inline" title={agentPath}>
            {agentPath}
          </span>
        )}
        {currentModelSpec && (
          <>
            <span>·</span>
            <span className="shrink-0 truncate max-w-40" title={currentModelSpec}>
              {currentModelSpec}
            </span>
          </>
        )}
        <span>·</span>
        <span className="shrink-0">{missing ? "已删除" : running}</span>
        {usage && <TokenUsageBadge usage={usage} className="hidden shrink-0 md:inline-flex" />}

        <div className="ml-auto flex shrink-0 items-center gap-1">
          {!missing && (
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              title="在独立标签页打开"
              aria-label="在独立标签页打开"
              onClick={openInTab}
            >
              <ExternalLink className="size-3" />
            </Button>
          )}
          {editing && (
            <>
              <Button
                type="button"
                size="xs"
                variant={picking ? "secondary" : "ghost"}
                onClick={() => setPicking((open) => !open)}
              >
                <ArrowLeftRight className="size-3" />
                切换 Agent
              </Button>
              <Button type="button" size="xs" variant="ghost" onClick={onCancelEdit}>
                完成
              </Button>
            </>
          )}
        </div>
      </div>

      {editing && picking ? (
        <div className={fullscreen ? "min-h-0 flex-1 overflow-y-auto p-3" : "p-3"}>
          <ExistingAgentPicker
            currentAgentId={agentId}
            currentAgentPath={agentPath}
            saving={saving}
            onSelect={handleSelectAgent}
            onCancel={() => setPicking(false)}
          />
        </div>
      ) : missing ? (
        <div className={fullscreen ? "flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-3 text-sm" : "flex flex-col gap-2 p-3 text-sm"}>
          <div className="flex items-center gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
            <AlertTriangle className="size-4 shrink-0" />
            <span className="flex-1">引用的 Agent（{agentPath}）在 agent.db 中不存在或已删除。</span>
            {editing ? (
              <Button type="button" size="xs" variant="outline" onClick={() => setPicking(true)}>
                重新选择
              </Button>
            ) : (
              <Button type="button" size="xs" variant="outline" onClick={onStartEdit}>
                切换 Agent
              </Button>
            )}
          </div>
          {body.transcript?.trim() && (
            <div className="max-h-64 overflow-y-auto rounded-md border bg-muted/20 p-3 text-xs whitespace-pre-wrap text-muted-foreground">
              {body.transcript}
            </div>
          )}
        </div>
      ) : (
        <>
          <AgentTranscript
            messages={messages}
            historyLoading={historyLoading}
            streaming={streaming}
            status={status}
            display={runtime.display}
            onBranch={handleBranch}
            emptyMessage={editing ? t("transcript.empty") : "暂无对话记录，双击进入编辑模式发送消息"}
            autoHeight={!fullscreen}
            contentClassName={fullscreen ? "space-y-3 py-3 px-2" : "space-y-3 py-3 px-0"}
          />

          {editing && (
            <div
              className={
                fullscreen
                  ? "shrink-0 pt-2"
                  : "sticky bottom-0 z-10 -mx-3.5 mt-auto -mb-3 shrink-0 bg-card/95 px-3.5 pt-2 pb-3 backdrop-blur-sm"
              }
              data-agent-cell-composer=""
            >
              <QueuedMessages messages={queued} />
              <AgentComposer
                activeAgent={agentPath}
                draft={runtime.drafts[agentPath] ?? ""}
                busy={busy}
                streamingActive={streaming !== null}
                status={status}
                currentModelSpec={currentModelSpec}
                modelCatalog={runtime.modelCatalog}
                modelGroups={runtime.modelGroups}
                modelInfo={modelInfo}
                onLoadModelCatalog={runtime.loadModelCatalog}
                onChangeModel={runtime.setAgentModel}
                agentEffort={runtime.agentEfforts[agentPath]}
                onRefreshEffort={refreshEffort}
                onChangeEffort={runtime.setAgentEffort}
                onDraftChange={(value) => runtime.setDraftFor(agentPath, value)}
                onSend={() => void runtime.sendMessageTo(agentPath)}
                onCancel={() =>
                  void gatewayRequest("POST", `/agents/${agentPath}/cancel`).catch((cause) =>
                    void appAlert({
                      title: t("common:alert.operationFailed", { defaultValue: "操作失败" }),
                      description: String(cause),
                      destructive: true,
                    }),
                  )
                }
                onCompact={() =>
                  void gatewayRequest("POST", `/agents/${agentPath}/compact`).catch((cause) =>
                    void appAlert({
                      title: t("common:alert.operationFailed", { defaultValue: "操作失败" }),
                      description: String(cause),
                      destructive: true,
                    }),
                  )
                }
              />
            </div>
          )}
        </>
      )}
    </div>
  );
}
