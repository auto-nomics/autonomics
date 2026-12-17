import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Square } from "lucide-react";
import { useWorkbenchRuntime } from "@/app/workbench/runtime-context";
import { AgentComposer, AgentStatusIcon, AgentTranscript, QueuedMessages } from "@/features/agent";
import type { QueuedMessage } from "@/types";
import { Button } from "@/components/ui/button";
import { Command, CommandGroup, CommandItem, CommandList } from "@/components/ui/command";
import {
  cancelAcpTurn,
  setAcpConfigOption,
  setAcpModel,
  startAcpSession,
  stopAcpSession,
  updateAcpSession,
} from "./acp-api";
import { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
import { acpEffortSource, acpModelSource, reportAcpSessionError } from "./acp-inspector";
import { AcpPermissionGate } from "./acp-permission-gate";
import { acpAgentStatus, acpMessages } from "./acp-transcript";
import {
  cacheAcpSessionDetail,
  ensureAcpLoaded,
  loadAcpSessionDetail,
  submitAcpPrompt,
  useAcpState,
} from "./acp-store";
import type { AvailableCommand, PermissionMode, SessionDetail } from "./acp-types";

/** Namespace prefix for the composer's model pill (`provider:model`). */
const ACP_MODEL_SPEC = "acp";
const NOOP = () => {};

/** Session permission policies, most to least restrictive. */
const PERMISSION_MODES: readonly PermissionMode[] = ["ask", "auto_allow_workspace", "auto_allow_all"];
const PERMISSION_DESCRIPTION_KEYS = {
  ask: "permissions.askDesc",
  auto_allow_workspace: "permissions.autoAllowWorkspaceDesc",
  auto_allow_all: "permissions.autoAllowAllDesc",
} as const;

function toModelRow(name: string) {
  return {
    model_name: name,
    provider_name: ACP_MODEL_SPEC,
    context_length: 0,
    max_output_tokens: 0,
    vision_ability: false,
    supports_function_calling: false,
    supports_streaming: false,
    supports_thinking: false,
    thinking_enabled: false,
    input_token_price: 0,
    output_token_price: 0,
    custom: true,
  };
}

/** Harness slash commands and skills for `/` (and Codex `$`), grouped into
 *  Skills and Commands with exact per-harness invocation syntax. */
function SlashSuggestions({ commands, onPick }: {
  commands: AvailableCommand[];
  onPick: (command: AvailableCommand) => void;
}) {
  const { t } = useTranslation("acp");
  const skills = commands.filter((c) => c.kind === "skill");
  const slash = commands.filter((c) => c.kind !== "skill");
  const formatInvoke = (c: AvailableCommand) =>
    `${c.invoke_prefix ?? "/"}${c.invoke_name ?? c.name}`;
  return (
    <Command className="min-w-0 flex-1">
      <CommandList className="max-h-48">
        {skills.length > 0 && (
          <CommandGroup heading={t("session.skillsGroup")}>
            {skills.map((command) => (
              <CommandItem
                key={`skill:${command.name}`}
                value={`skill:${command.name}`}
                onSelect={() => onPick(command)}
              >
                <span className="font-mono font-medium">{formatInvoke(command)}</span>
                {command.description && (
                  <span className="truncate text-muted-foreground">{command.description}</span>
                )}
              </CommandItem>
            ))}
          </CommandGroup>
        )}
        {slash.length > 0 && (
          <CommandGroup heading={t("session.commandsGroup")}>
            {slash.map((command) => (
              <CommandItem
                key={`cmd:${command.name}`}
                value={`cmd:${command.name}`}
                onSelect={() => onPick(command)}
              >
                <span className="font-mono font-medium">{formatInvoke(command)}</span>
                {command.description && (
                  <span className="truncate text-muted-foreground">{command.description}</span>
                )}
              </CommandItem>
            ))}
          </CommandGroup>
        )}
      </CommandList>
    </Command>
  );
}

/**
 * Status row, transcript, permission gates and composer of one ACP session.
 * Shared by the session editor tab and the wiki `acp` cell.
 */
export function AcpSessionBody({
  detail,
  autoHeight = false,
  showComposer = true,
  contentClassName,
  composerClassName,
  emptyMessage,
  headerStart = null,
  headerActions = null,
}: {
  detail: SessionDetail;
  /** true lets the outer container scroll (canvas card); false uses the
   *  transcript's own ScrollArea (standalone tab & fullscreen/tiled cell). */
  autoHeight?: boolean;
  /** false hides the composer (the wiki `acp` cell shows it only in edit mode). */
  showComposer?: boolean;
  contentClassName?: string;
  composerClassName?: string;
  emptyMessage?: string;
  /** Extra controls at the leading end of the status row. */
  headerStart?: ReactNode;
  /** Extra controls at the trailing end of the status row. */
  headerActions?: ReactNode;
}) {
  const { t } = useTranslation(["acp", "agent"]);
  const runtime = useWorkbenchRuntime();
  const acpState = useAcpState();
  const stream = acpState.streaming[detail.id];
  const localErrors = acpState.localErrors[detail.id];
  const pendingPrompts = acpState.pendingPrompts[detail.id];

  const [draft, setDraft] = useState("");

  const transcript = useMemo(
    () =>
      acpMessages(detail.events, stream, {
        lastError: detail.status === "error" ? detail.last_error : null,
        localErrors,
      }),
    [detail.events, detail.last_error, detail.status, localErrors, stream],
  );

  const slashCommands = useMemo(() => {
    if (!draft.startsWith("/") && !draft.startsWith("$")) return [];
    const prefix = draft[0];
    const query = draft.slice(1).split(/\s+/)[0].toLowerCase();
    return detail.available_commands
      .filter((command) => {
        const expectedPrefix = command.invoke_prefix ?? "/";
        if (prefix === "$" && expectedPrefix !== "$") return false;
        const invokeName = (command.invoke_name ?? command.name).toLowerCase();
        return (
          command.name.toLowerCase().includes(query) ||
          invokeName.includes(query)
        );
      })
      .slice(0, 10);
  }, [detail.available_commands, draft]);

  // Shared agent lifecycle vocabulary: drives the status icon, the composer's
  // send/cancel button and the transcript's work containers.
  const status = acpAgentStatus(detail.status);
  const models = acpModelSource(detail);
  const effort = acpEffortSource(detail);
  const currentModelName =
    models?.choices.find((choice) => choice.value === models.current)?.name ?? models?.current ?? null;
  const queuedMessages = useMemo<QueuedMessage[]>(() => {
    const serverQueued: QueuedMessage[] = (detail.queued_prompts ?? []).map((item) => ({
      id: item.id,
      text: item.text,
      status: "queued",
    }));
    const serverIds = new Set(serverQueued.map((item) => String(item.id)));
    const localPending: QueuedMessage[] = (pendingPrompts ?? [])
      .filter((item) => !item.turnId || !serverIds.has(item.turnId))
      .map((item) => ({
        id: item.localId,
        text: item.text,
        status: item.status,
      }));
    return [...serverQueued, ...localPending];
  }, [detail.queued_prompts, pendingPrompts]);
  const harnessIcon = useMemo(
    () => resolveHarnessIconProps(detail, acpState.harnesses),
    [acpState.harnesses, detail],
  );

  const handleSend = async () => {
    const text = draft.trim();
    if (!text) return;
    setDraft("");
    try {
      await submitAcpPrompt(detail.id, text);
    } catch (cause) {
      setDraft((current) => (current ? `${text}\n\n${current}` : text));
      reportAcpSessionError(detail.id, cause);
    }
  };

  const composer = showComposer ? (
    <AgentComposer
      activeAgent={detail.id}
      draft={draft}
      busy={null}
      streamingActive={Boolean(stream?.text || stream?.thought)}
      status={status}
      currentModelSpec={currentModelName ? `${ACP_MODEL_SPEC}:${currentModelName}` : null}
      modelCatalog={models ? models.choices.map((choice) => toModelRow(choice.name)) : []}
      modelGroups={[]}
      groupModelsByProvider={false}
      onLoadModelCatalog={async () => {
        if (models || (detail.live && detail.status !== "starting")) return;
        try {
          const started = await startAcpSession(detail.id);
          cacheAcpSessionDetail(started);
        } catch (cause) {
          reportAcpSessionError(detail.id, cause);
          throw cause;
        }
      }}
      onChangeModel={async (_session, spec) => {
        const choice = models?.choices.find((item) => item.name === spec.slice(`${ACP_MODEL_SPEC}:`.length));
        if (!choice || !models) return;
        if (models.kind === "config") {
          await setAcpConfigOption(detail.id, models.optionId, choice.value).catch((cause) =>
            reportAcpSessionError(detail.id, cause),
          );
          return;
        }
        await setAcpModel(detail.id, choice.value).catch((cause) =>
          reportAcpSessionError(detail.id, cause),
        );
      }}
      agentEffort={effort ? effort.current : undefined}
      effortOptions={effort?.choices}
      onRefreshEffort={NOOP}
      onChangeEffort={async (_session, value) => {
        if (!effort) return;
        await setAcpConfigOption(detail.id, effort.optionId, value).catch((cause) =>
          reportAcpSessionError(detail.id, cause),
        );
      }}
      showEffort={Boolean(effort)}
      permission={{ value: detail.permission_mode, label: t(`permissions.${detail.permission_mode}`) }}
      permissionOptions={PERMISSION_MODES.map((mode) => ({
        value: mode,
        label: t(`permissions.${mode}`),
        description: t(PERMISSION_DESCRIPTION_KEYS[mode]),
      }))}
      onChangePermission={async (id, value) => {
        try {
          await updateAcpSession(id, { permission_mode: value as PermissionMode });
          // PATCH returns only the summary; re-read so the pill tracks the stored policy.
          await loadAcpSessionDetail(id);
        } catch (cause) {
          reportAcpSessionError(id, cause);
        }
      }}
      showCompact={detail.available_commands.some((command) => command.name === "compact")}
      // The ACP prompt wire is plain text; attachment markup would be sent verbatim.
      imagePaste={false}
      onDraftChange={setDraft}
      onSend={() => void handleSend()}
      onCancel={() =>
        void cancelAcpTurn(detail.id).catch((cause) => reportAcpSessionError(detail.id, cause))
      }
      onCompact={() =>
        void submitAcpPrompt(detail.id, "/compact").catch((cause) =>
          reportAcpSessionError(detail.id, cause),
        )
      }
      contextAttachments={
        slashCommands.length > 0 && (
          <div data-composer-popover="" className="flex min-w-0 flex-1 flex-col gap-1 rounded-md border bg-popover p-1">
            <SlashSuggestions
              commands={slashCommands}
              onPick={(command) =>
                setDraft(`${command.invoke_prefix ?? "/"}${command.invoke_name ?? command.name} `)
              }
            />
          </div>
        )
      }
    />
  ) : null;

  return (
    <div
      className={
        autoHeight
          ? "flex min-h-full min-w-0 flex-col"
          : "flex h-full min-h-0 min-w-0 flex-1 flex-col"
      }
      data-acp-session={detail.id}
    >
      {/* Same thin status row as `AgentWorkspace`. */}
      <div className="flex min-h-9 md:h-8 shrink-0 items-center gap-1.5 md:gap-2 overflow-hidden border-b px-2 md:px-1.5 text-xs text-muted-foreground">
        {headerStart}
        {detail.live && (
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("session.stop")}
            title={t("session.stopProcess")}
            onClick={() =>
              void stopAcpSession(detail.id).catch((cause) =>
                reportAcpSessionError(detail.id, cause),
              )
            }
          >
            <Square className="size-3" />
          </Button>
        )}
        <AgentStatusIcon status={status} />
        <span className="min-w-0 truncate font-medium text-foreground">{detail.title}</span>
        <span className="shrink-0">·</span>
        <span
          className="inline-flex max-w-36 shrink-0 items-center gap-1.5 sm:max-w-none"
          title={detail.cwd}
          data-acp-harness-badge=""
        >
          <AcpAgentIcon {...harnessIcon} variant="inline" size={14} />
          <span className="truncate">{detail.harness_name}</span>
        </span>
        <span className="hidden sm:inline">·</span>
        <span className="hidden truncate sm:inline">{currentModelName ?? t("agent:header.noModel")}</span>
        <span className="hidden sm:inline">·</span>
        <span className="hidden shrink-0 sm:inline">{t(`status.${detail.status}`)}</span>
        {headerActions && <div className="ml-auto flex shrink-0 items-center gap-1">{headerActions}</div>}
      </div>

      {/* Shared agent transcript: same message rows, trace grouping, work
          containers, markdown, code copy and scroll-to-bottom behavior. */}
      <AgentTranscript
        messages={transcript.messages}
        historyLoading={false}
        streaming={transcript.streaming}
        status={status}
        display={runtime.display}
        autoHeight={autoHeight}
        contentClassName={contentClassName}
        emptyMessage={
          emptyMessage ?? (
            <div className="mx-auto flex max-w-md flex-col items-center gap-2.5 py-6 text-center">
              <AcpAgentIcon {...harnessIcon} variant="badge" size={20} />
              <div className="space-y-1">
                <p className="text-sm font-medium text-foreground">
                  {detail.harness_name} · {t("session.emptyTitle")}
                </p>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t("session.emptyHint")}
                </p>
              </div>
            </div>
          )
        }
        trailing={
          <>
            {detail.pending_permissions.map((permission, index) => (
              <AcpPermissionGate
                key={permission.request_id}
                permission={permission}
                sessionId={detail.id}
                queueIndex={index}
                queueTotal={detail.pending_permissions.length}
                onResolved={() => void loadAcpSessionDetail(detail.id)}
              />
            ))}
          </>
        }
      />

      {/* Queued prompts + shared agent composer: users can keep sending while a
          turn is in flight; queued messages drain in FIFO order as each turn ends. */}
      {composer &&
        (composerClassName ? (
          <div className={composerClassName} data-acp-cell-composer="">
            <QueuedMessages messages={queuedMessages} />
            {composer}
          </div>
        ) : (
          <>
            <QueuedMessages messages={queuedMessages} />
            {composer}
          </>
        ))}
    </div>
  );
}

export function AcpSessionView(props: {
  sessionId: string;
  headerStart?: ReactNode;
  onTitleChange?: (title: string) => void;
}) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const detail = acp.details[props.sessionId];
  const loading = acp.detailLoading[props.sessionId] ?? false;

  useEffect(() => {
    ensureAcpLoaded();
    void loadAcpSessionDetail(props.sessionId);
  }, [props.sessionId]);

  useEffect(() => {
    if (detail?.title) props.onTitleChange?.(detail.title);
  }, [detail?.title, props.onTitleChange]);

  if (!detail) {
    return (
      <div className="flex min-h-0 flex-1 flex-col">
        {props.headerStart && (
          <div className="flex h-8 shrink-0 items-center gap-2 border-b px-1.5 text-xs text-muted-foreground">
            {props.headerStart}
          </div>
        )}
        <div className="grid min-h-0 flex-1 place-items-center px-6 text-sm text-muted-foreground">
          {loading ? t("session.loading") : t("session.notFound")}
        </div>
      </div>
    );
  }

  return <AcpSessionBody detail={detail} headerStart={props.headerStart} />;
}

/** Reactive harness icon for an `acp-session` workbench editor tab. */
export function AcpSessionTabIcon({ sessionId }: { sessionId: string }) {
  const acp = useAcpState();
  const session =
    acp.details[sessionId] ?? acp.sessions.find((item) => item.id === sessionId);
  if (!session) {
    return <AcpAgentIcon name="ACP" variant="inline" size={14} custom />;
  }
  const icon = resolveHarnessIconProps(session, acp.harnesses);
  return <AcpAgentIcon {...icon} variant="inline" size={14} />;
}
