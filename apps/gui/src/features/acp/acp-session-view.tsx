import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ShieldAlert, Square } from "lucide-react";
import { useWorkbenchRuntime } from "@/app/workbench/runtime-context";
import { AgentComposer, AgentStatusIcon, AgentTranscript } from "@/features/agent";
import { Button } from "@/components/ui/button";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Command, CommandGroup, CommandItem, CommandList } from "@/components/ui/command";
import {
  cancelAcpTurn,
  respondAcpPermission,
  sendAcpPrompt,
  setAcpConfigOption,
  setAcpModel,
  stopAcpSession,
} from "./acp-api";
import { acpEffortSource, acpModelSource, reportAcpError } from "./acp-inspector";
import { acpAgentStatus, acpMessages } from "./acp-transcript";
import { loadAcpSessionDetail, useAcpState } from "./acp-store";
import type { AvailableCommand, PendingPermission, SessionDetail } from "./acp-types";

/** Namespace prefix for the composer's model pill (`provider:model`). */
const ACP_MODEL_SPEC = "acp";
const NOOP = () => {};
const NOOP_ASYNC = async () => {};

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

/** Pending harness permission request: a decision gate at the tail of the
 *  transcript, built on the shared Alert primitive. */
function PermissionGate({ permission, sessionId, onResolved }: {
  permission: PendingPermission;
  sessionId: string;
  onResolved: () => void;
}) {
  const { t } = useTranslation("acp");
  const [submitting, setSubmitting] = useState(false);
  const answer = async (decision: Parameters<typeof respondAcpPermission>[2]) => {
    if (submitting) return;
    setSubmitting(true);
    try {
      await respondAcpPermission(sessionId, permission.request_id, decision);
      onResolved();
    } catch (cause) {
      reportAcpError(cause);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Alert className="border-amber-500/60 bg-amber-500/10 text-amber-900 dark:text-amber-200">
      <ShieldAlert className="text-amber-600 dark:text-amber-400" />
      <AlertTitle>{t("permissions.gateTitle")}</AlertTitle>
      <AlertDescription className="text-foreground">
        <span className="font-medium">{permission.title}</span>
        {permission.locations.length > 0 && (
          <span className="mt-1 block font-mono text-[11px]">
            {permission.locations.map((loc) => `${loc.path}${loc.line != null ? `:${loc.line}` : ""}`).join(" · ")}
          </span>
        )}
        {permission.raw_input !== undefined && permission.raw_input !== null && (
          <pre className="mt-1 max-h-40 overflow-auto rounded border bg-background/80 p-2 font-mono text-[11px] whitespace-pre-wrap break-all text-foreground">
            {typeof permission.raw_input === "string" ? permission.raw_input : JSON.stringify(permission.raw_input, null, 2)}
          </pre>
        )}
      </AlertDescription>
      <div className="col-span-2 mt-1 flex flex-wrap items-center gap-2">
        {permission.options.map((option) => (
          <Button
            key={option.option_id}
            size="xs"
            variant={option.kind.startsWith("allow") ? "default" : option.kind.startsWith("reject") ? "destructive" : "outline"}
            disabled={submitting}
            onClick={() => void answer({ outcome: "selected", option_id: option.option_id })}
          >
            {option.name}
          </Button>
        ))}
        <Button size="xs" variant="ghost" disabled={submitting} onClick={() => void answer({ outcome: "cancelled" })}>
          {t("permissions.cancelDecision")}
        </Button>
      </div>
    </Alert>
  );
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
  const stream = useAcpState().streaming[detail.id];

  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);

  const transcript = useMemo(
    () => acpMessages(detail.events, stream),
    [detail.events, stream],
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
  const busy = detail.status === "running" || detail.status === "starting";

  const handleSend = async () => {
    const text = draft.trim();
    if (!text || sending || busy) return;
    setSending(true);
    setDraft("");
    try {
      await sendAcpPrompt(detail.id, text);
    } catch (cause) {
      setDraft(text);
      reportAcpError(cause);
    } finally {
      setSending(false);
    }
  };

  const composer = showComposer ? (
    <AgentComposer
      activeAgent={detail.id}
      draft={draft}
      busy={sending ? "send" : null}
      streamingActive={Boolean(stream?.text || stream?.thought)}
      status={status}
      currentModelSpec={currentModelName ? `${ACP_MODEL_SPEC}:${currentModelName}` : null}
      modelCatalog={models ? models.choices.map((choice) => toModelRow(choice.name)) : []}
      modelGroups={[]}
      onLoadModelCatalog={NOOP_ASYNC}
      onChangeModel={async (_session, spec) => {
        const choice = models?.choices.find((item) => item.name === spec.slice(`${ACP_MODEL_SPEC}:`.length));
        if (!choice || !models) return;
        if (models.kind === "config") {
          await setAcpConfigOption(detail.id, models.optionId, choice.value).catch(reportAcpError);
          return;
        }
        await setAcpModel(detail.id, choice.value).catch(reportAcpError);
      }}
      agentEffort={effort ? effort.current : undefined}
      effortOptions={effort?.choices}
      onRefreshEffort={NOOP}
      onChangeEffort={async (_session, value) => {
        if (!effort) return;
        await setAcpConfigOption(detail.id, effort.optionId, value).catch(reportAcpError);
      }}
      showEffort={Boolean(effort)}
      showCompact={detail.available_commands.some((command) => command.name === "compact")}
      // The ACP prompt wire is plain text; attachment markup would be sent verbatim.
      imagePaste={false}
      onDraftChange={setDraft}
      onSend={() => void handleSend()}
      onCancel={() => void cancelAcpTurn(detail.id).catch(reportAcpError)}
      onCompact={() => void sendAcpPrompt(detail.id, "/compact").catch(reportAcpError)}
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
      <div className="flex h-8 shrink-0 items-center gap-2 border-b px-1.5 text-xs text-muted-foreground">
        {headerStart}
        {detail.live && (
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("session.stop")}
            title={t("session.stopProcess")}
            onClick={() => void stopAcpSession(detail.id).catch(reportAcpError)}
          >
            <Square className="size-3" />
          </Button>
        )}
        <AgentStatusIcon status={status} />
        <span className="truncate font-medium text-foreground">{detail.title}</span>
        <span>·</span>
        <span className="shrink-0" title={detail.cwd}>{detail.harness_name}</span>
        <span>·</span>
        <span className="truncate">{currentModelName ?? t("agent:header.noModel")}</span>
        <span>·</span>
        <span className="shrink-0">{t(`status.${detail.status}`)}</span>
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
        emptyMessage={emptyMessage ?? `${t("session.emptyTitle")} — ${t("session.emptyHint")}`}
        trailing={
          <>
            {detail.pending_permissions.map((permission) => (
              <PermissionGate
                key={permission.request_id}
                permission={permission}
                sessionId={detail.id}
                onResolved={() => void loadAcpSessionDetail(detail.id)}
              />
            ))}
          </>
        }
      />

      {/* Shared agent composer: send key becomes a cancel key with the status
          ring while a turn is in flight; the model pill switches the
          harness's model; "/" lists the harness's own commands. */}
      {composer &&
        (composerClassName ? (
          <div className={composerClassName} data-acp-cell-composer="">
            {composer}
          </div>
        ) : (
          composer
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
