import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeftRight, ExternalLink, File, FolderOpen, GitFork } from "lucide-react";
import { toast } from "sonner";
import { useWorkbenchRuntime } from "@/app/workbench/runtime-context";
import { AgentComposer, AgentStatusIcon, AgentTranscript, QueuedMessages, summarizeReportedUsage, type AgentFileLink, type SlashCommandItem } from "@/features/agent";
import {
  combineResources, DraftContextAttachments, parseContextMessage, restoreFailedContextDraft,
  serializeContext, splitContextImages, useContextBasket, type ContextResource,
} from "@/features/context";
import type { ChatItem, QueuedMessage } from "@/types";
import { useAgentContextBinding } from "@/app/workbench/agent-context-binding";
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel } from "@/components/ui/dropdown-menu";
import { openAcpWorkspaceFileOnDesktop, type AcpFileOpenAction } from "@/gateway";
import {
  cancelAcpTurn,
  handoffAcpSession,
  forkAcpSession,
  restartAcpSession,
  renameAcpSession,
  setAcpConfigOption,
  setAcpModel,
  startAcpSession,
  stopAcpSession,
  updateAcpSession,
} from "./acp-api";
import { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
import { AcpHandOffMenu, type HandOffPoint } from "./acp-hand-off-menu";
import { acpEffortSource, acpModelSource, reportAcpSessionError } from "./acp-inspector";
import { AcpQuestionCard } from "./acp-question-card";
import { AcpPermissionGate } from "./acp-permission-gate";
import { acpAgentStatus, acpMessages } from "./acp-transcript";
import {
  applyAcpEvent,
  cacheAcpSessionDetail,
  discoverAcpSessionCommands,
  ensureAcpLoaded,
  loadAcpSessionDetail,
  openAcpSessionTab,
  submitAcpPrompt,
  useAcpState,
} from "./acp-store";
import { fetchAcpWorkspaceFiles, searchAcpWorkspaceFiles } from "./acp-workspace-api";
import { isAcpFileLink, resolveAcpFileLink } from "./acp-file-links";
import { openAcpWorkspaceFile } from "./acp-workspace-file-opener";
import type { PermissionMode, SessionDetail } from "./acp-types";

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
  const [startingSessionId, setStartingSessionId] = useState<string>();
  const sessionStarts = useRef(new Map<string, Promise<void>>());
  const [stoppingSessionId, setStoppingSessionId] = useState<string>();
  const sessionStops = useRef(new Set<string>());
  const inFlightAttachments = useRef(new Set<ContextResource>());
  const [probingCommands, setProbingCommands] = useState(false);
  const [forking, setForking] = useState(false);
  const forkingRef = useRef(false);

  const runFork = useCallback(
    async (through?: { seq?: number; turnId?: string }) => {
      if (forkingRef.current) return;
      forkingRef.current = true;
      setForking(true);
      try {
        const forked = await forkAcpSession(detail.id, {
          ...(through?.seq !== undefined ? { through_seq: through.seq } : {}),
          ...(through?.turnId ? { through_turn_id: through.turnId } : {}),
        });
        cacheAcpSessionDetail(forked);
        openAcpSessionTab(forked.id, forked.title);
      } catch (cause) {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      } finally {
        forkingRef.current = false;
        setForking(false);
      }
    },
    [detail.id],
  );
  // Hand the conversation through a message to another harness: a new chat
  // starts there with everything up to that message as context. The source
  // chat is left as it is, so this needs no idle session.
  const runHandoff = useCallback(
    async (harnessId: string, point: HandOffPoint) => {
      try {
        const handed = await handoffAcpSession(detail.id, harnessId, point);
        cacheAcpSessionDetail(handed);
        openAcpSessionTab(handed.id, handed.title);
      } catch (cause) {
        reportAcpSessionError(detail.id, cause);
      }
    },
    [detail.id],
  );

  // Where a hand-off through each message ends. An assistant row hands off
  // through its own finished response; a user row through the finished
  // response before it, so the question is asked anew over there.
  const handOffPoints = useMemo(() => {
    const points = new Map<number, HandOffPoint>();
    const settledTurns = new Set<string>();
    for (const event of detail.events) {
      if (event.turn_id && (event.kind === "turn_end" || event.kind === "error")) {
        settledTurns.add(event.turn_id);
      }
    }
    let previous: { turnId: string } | null = null;
    for (const event of detail.events) {
      if (event.kind === "user_prompt" && previous) {
        points.set(event.seq * 4, { through_turn_id: previous.turnId });
      }
      if (event.kind === "assistant_message" && event.turn_id && settledTurns.has(event.turn_id)) {
        previous = { turnId: event.turn_id };
      }
    }
    return points;
  }, [detail.events]);
  const renderHandOff = useCallback(
    (message: ChatItem) => {
      const point =
        message.sourceSeq === undefined
          ? undefined
          : message.forkable
            ? { through_seq: message.sourceSeq }
            : handOffPoints.get(message.id);
      if (!point) return undefined;
      return (
        <AcpHandOffMenu
          sessionId={detail.id}
          point={point}
          harnesses={acpState.harnesses}
          currentHarnessId={detail.harness_id}
          onHandedOff={runHandoff}
        />
      );
    },
    [acpState.harnesses, detail.harness_id, detail.id, handOffPoints, runHandoff],
  );

  const handleForkResponse = useCallback(
    (message: ChatItem) => {
      if (message.sourceSeq === undefined) return;
      void runFork({ seq: message.sourceSeq, turnId: message.turnId });
    },
    [runFork],
  );
  const handleOpenForkSource = useCallback((sourceId: string) => {
    openAcpSessionTab(sourceId);
  }, []);

  const transcript = useMemo(
    () =>
      acpMessages(detail.events, stream, {
        sessionStatus: detail.status,
        lastError: detail.status === "error" ? detail.last_error : null,
        localErrors,
        forkedFrom: detail.forked_from,
        harnesses: acpState.harnesses,
      }),
    [detail.events, detail.forked_from, detail.last_error, detail.status, localErrors, stream, acpState.harnesses],
  );

  // Map harness-reported commands & disk-scanned skills plus session lifecycle
  // commands into the composer's Orca-style slash command catalog.
  const slashCommands = useMemo<SlashCommandItem[]>(() => {
    const items: SlashCommandItem[] = detail.available_commands.map((command) => ({
      name: command.name,
      kind: command.kind,
      invokePrefix: command.invoke_prefix,
      invokeName: command.invoke_name,
      description: command.description,
      inputHint: command.input_hint,
      builtin: command.builtin,
    }));
    const hasRestart = items.some((item) => item.name.toLowerCase() === "restart");
    if (!hasRestart) {
      items.push({
        name: "restart",
        kind: "command",
        description: t("session.slashRestartDesc"),
        builtin: true,
        onRun: async () => {
          try {
            const restarted = await restartAcpSession(detail.id);
            cacheAcpSessionDetail(restarted);
          } catch (cause) {
            reportAcpSessionError(detail.id, cause);
          }
        },
      });
    }
    const hasFork = items.some((item) => item.name.toLowerCase() === "fork");
    if (!hasFork && !forking) {
      items.push({
        name: "fork",
        kind: "command",
        description: t("session.slashForkDesc"),
        builtin: true,
        onRun: () => {
          void runFork();
        },
      });
    }
    const hasRename = items.some((item) => item.name.toLowerCase() === "rename");
    if (!hasRename) {
      items.push({
        name: "rename",
        kind: "command",
        description: t("session.renameTitle"),
        inputHint: t("session.renameInputHint"),
        builtin: true,
        onRun: async (args) => {
          const title = args.trim();
          if (!title) {
            toast.error(t("session.renameEmptyError"));
            return;
          }
          try {
            await renameAcpSession(detail.id, title);
            await loadAcpSessionDetail(detail.id);
          } catch (cause) {
            reportAcpSessionError(detail.id, cause);
          }
        },
      });
    }
    return items;
  }, [detail.available_commands, detail.id, forking, runFork, t]);

  const handleSlashOpen = () => {
    if (detail.live) return;
    setProbingCommands(true);
    void discoverAcpSessionCommands(detail.id, true).finally(() => {
      setProbingCommands(false);
    });
  };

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

  // Resolve the document binding at send time so it reflects live editor state.
  const binding = useAgentContextBinding(`acp:${detail.id}`);
  const basket = useContextBasket()?.forScope(`acp:${detail.id}`, detail.title);

  const handleSend = async (textOverride?: string) => {
    const sent = textOverride ?? draft;
    const assigned = (basket?.resources ?? []).filter(item => !inFlightAttachments.current.has(item));
    const parsed = parseContextMessage(sent);
    const bound = binding.getResource();
    const resources = combineResources(combineResources(parsed?.resources ?? [], assigned), bound ? [bound] : []);
    const { attachments, references } = splitContextImages(resources);
    if (attachments.length !== resources.filter(item => item.kind === "image").length) {
      reportAcpSessionError(detail.id, t("agent:image.unsupported"));
      return;
    }
    if (attachments.length > 16 || attachments.some(item => item.data.length > Math.ceil(8 * 1024 * 1024 / 3) * 4)) {
      reportAcpSessionError(detail.id, t("agent:image.totalTooLarge"));
      return;
    }
    const body = (parsed?.text ?? sent).trim() + serializeContext(references);
    if (!body && !attachments.length) return;
    assigned.forEach(item => inFlightAttachments.current.add(item));
    setDraft("");
    try {
      await submitAcpPrompt(detail.id, body, attachments);
      basket?.clearSent(assigned);
    } catch (cause) {
      // A failed POST keeps the request, images included, for retry; the
      // the bound document will be resolved again on retry.
      setDraft((current) =>
        current.trim() ? restoreFailedContextDraft(current, sent) : sent,
      );
      reportAcpSessionError(detail.id, cause);
    } finally {
      assigned.forEach(item => inFlightAttachments.current.delete(item));
    }
  };

  const workspaceId = detail.workspace_id;
  const [fileLinkMenu, setFileLinkMenu] = useState<{ href: string; path: string; anchor: HTMLAnchorElement } | null>(null);
  const nativeFileActions = typeof window !== "undefined" && Boolean(window.autonomicsDesktop?.openAcpWorkspaceFile);
  const openNativeFile = useCallback((path: string, action: AcpFileOpenAction) => {
    if (!workspaceId) return;
    void openAcpWorkspaceFileOnDesktop(workspaceId, path, action)
      .catch((error: unknown) => toast.error(t("session.fileLinkSystemError", { error: String(error) })));
  }, [t, workspaceId]);

  const openMessageFileLink = useCallback((href: string) => {
    const target = resolveAcpFileLink(href, detail.cwd);
    if (!workspaceId || !target) {
      toast.error(t("session.fileLinkOutsideWorkspace"));
      return;
    }
    const slash = target.path.lastIndexOf("/");
    void fetchAcpWorkspaceFiles(workspaceId, slash < 0 ? "" : target.path.slice(0, slash))
      .then((files) => {
        const file = files.find((entry) => entry.path === target.path && !entry.is_dir);
        if (!file) throw new Error(t("session.fileLinkNotFound", { path: target.path }));
        openAcpWorkspaceFile({ workspaceId, ...target, writable: file.writable });
      })
      .catch((error: unknown) => toast.error(String(error)));
  }, [detail.cwd, t, workspaceId]);

  const describeFileLink = useCallback((href: string): AgentFileLink | undefined => {
    if (!isAcpFileLink(href)) return undefined;
    const target = resolveAcpFileLink(href, detail.cwd);
    if (!workspaceId || !target) return { address: href, hint: t("session.fileLinkOutsideWorkspace") };

    const cwd = detail.cwd.replace(/[/\\]+$/, "");
    const separator = /^[a-z]:\\|^\\\\/i.test(detail.cwd) ? "\\" : "/";
    const path = cwd + separator + target.path.replaceAll("/", separator);
    const location = target.position
      ? `:${target.position.lineNumber}${target.position.column > 1 ? `:${target.position.column}` : ""}`
      : "";
    const actions = [{ label: t("session.fileLinkOpen"), run: () => openMessageFileLink(href) }];
    if (window.autonomicsDesktop?.openAcpWorkspaceFile) {
      actions.push(
        { label: t("session.fileLinkDefaultApp"), run: () => openNativeFile(target.path, "default_app") },
        { label: t("session.fileLinkContainingFolder"), run: () => openNativeFile(target.path, "containing_folder") },
      );
    }
    return { address: path + location, actions };
  }, [detail.cwd, openMessageFileLink, openNativeFile, t, workspaceId]);

  const showFileLinkMenu = useCallback((href: string, anchor: HTMLAnchorElement) => {
    if (!workspaceId || !isAcpFileLink(href)) return false;
    const target = resolveAcpFileLink(href, detail.cwd);
    if (!target) return false;
    setFileLinkMenu({ href, path: target.path, anchor });
    return true;
  }, [detail.cwd, workspaceId]);

  const searchWorkspaceFiles = useCallback((query: string, signal: AbortSignal) =>
    workspaceId ? searchAcpWorkspaceFiles(workspaceId, query, signal) : Promise.resolve([]),
  [workspaceId]);

  const startHarness = () => {
    const id = detail.id;
    const pending = sessionStarts.current.get(id);
    if (pending) return pending;

    setStartingSessionId(id);
    const start = startAcpSession(id)
      .then(cacheAcpSessionDetail)
      .catch((cause: unknown) => {
        reportAcpSessionError(id, cause);
        throw cause;
      })
      .finally(() => {
        sessionStarts.current.delete(id);
        setStartingSessionId((current) => current === id ? undefined : current);
      });
    sessionStarts.current.set(id, start);
    return start;
  };

  const stopHarness = async () => {
    const id = detail.id;
    if (sessionStops.current.has(id)) return;
    sessionStops.current.add(id);
    setStoppingSessionId(id);
    try {
      const session = await stopAcpSession(id);
      applyAcpEvent({ kind: "session_updated", session });
    } catch (cause) {
      reportAcpSessionError(id, cause);
    } finally {
      sessionStops.current.delete(id);
      setStoppingSessionId((current) => current === id ? undefined : current);
    }
  };

  const harnessStarting = startingSessionId === detail.id || detail.status === "starting";
  const harnessActivation = harnessStarting
    ? { label: t("session.harnessStarting", { name: detail.harness_name }), pending: true as const }
    : !detail.live
      ? {
        label: t("session.harnessStart", { name: detail.harness_name }),
        onActivate: () => void startHarness().catch(NOOP),
      }
      : undefined;

  const permissions = detail.pending_permissions.filter((request) => !request.question);
  const questions = detail.pending_permissions
    .filter((request) => request.question)
    .sort((a, b) => a.created_at - b.created_at || a.request_id.localeCompare(b.request_id))
    .map((request) => <AcpQuestionCard key={request.request_id} request={request} />);
  const composer = showComposer ? (
    <AgentComposer
      hasAssignedContext={Boolean(basket?.resources.length)}
      onPasteContext={basket?.addMany}
      activeAgent={detail.id}
      searchWorkspaceFiles={workspaceId ? searchWorkspaceFiles : undefined}
      draft={draft}
      promptSuggestion={detail.live && detail.status === "idle" && !queuedMessages.length ? detail.prompt_suggestion : null}
      pendingQuestions={questions.length ? questions : undefined}
      replaceCancelWithSend
      busy={null}
      streamingActive={Boolean(stream?.text || stream?.thought)}
      status={status}
      activation={stoppingSessionId === detail.id
        ? { label: t("session.harnessStopping", { name: detail.harness_name }), pending: true }
        : harnessActivation}
      emptyDraftAction={detail.live && detail.status === "idle" && !queuedMessages.length
        ? { label: t("session.stop"), onActivate: () => void stopHarness() }
        : undefined}
      currentModelSpec={currentModelName ? `${ACP_MODEL_SPEC}:${currentModelName}` : null}
      modelCatalog={models ? models.choices.map((choice) => toModelRow(choice.name)) : []}
      modelGroups={[]}
      groupModelsByProvider={false}
      onLoadModelCatalog={async () => {
        if (sessionStops.current.has(detail.id) || models || (detail.live && detail.status !== "starting")) return;
        await startHarness();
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
      contextUsage={summarizeReportedUsage(detail.usage?.used, detail.usage?.size)}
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
      permission={detail.selection_only ? undefined : { value: detail.permission_mode, label: t(`permissions.${detail.permission_mode}`) }}
      permissionOptions={detail.selection_only ? [] : PERMISSION_MODES.map((mode) => ({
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
      showCompact={!detail.selection_only && detail.available_commands.some((command) => command.name === "compact")}
      // Pasted images go out as native ACP image blocks (saved to a file and
      // referenced by path when the harness lacks `promptCapabilities.image`).
      contextControl={binding.control}
      contextAttachments={<DraftContextAttachments resources={basket?.resources ?? []} onRemove={item => basket?.remove(item)}>{binding.attachments}</DraftContextAttachments>}
      onDraftChange={setDraft}
      onSend={(textOverride) => void handleSend(textOverride)}
      onCancel={() =>
        void cancelAcpTurn(detail.id).catch((cause) => reportAcpSessionError(detail.id, cause))
      }
      onCompact={() =>
        void submitAcpPrompt(detail.id, "/compact").catch((cause) =>
          reportAcpSessionError(detail.id, cause),
        )
      }
      slashCommands={slashCommands}
      slashLoading={probingCommands}
      onSlashOpen={handleSlashOpen}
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
      data-context-drop={basket?.scope ?? undefined}
    >
      {/* Same thin status row as `AgentWorkspace`. */}
      <div className="tab-header flex items-center gap-1.5 md:gap-2 overflow-hidden border-b px-2 md:px-1.5 text-xs text-muted-foreground">
        {headerStart}
        <AgentStatusIcon status={status} />
        {detail.forked_from && (
          <GitFork
            aria-hidden
            className="size-3 shrink-0 text-muted-foreground"
          />
        )}
        <span className="min-w-0 truncate font-medium text-foreground">{detail.title}</span>
        {detail.selection_only && <span className="shrink-0 rounded bg-primary/10 px-1.5 text-[10px] text-primary">
          {t("context:assistant.restricted")}
        </span>}
        <span className="shrink-0">·</span>
        <span
          className="inline-flex max-w-36 shrink-0 items-center gap-1.5 sm:max-w-none"
          title={detail.cwd}
          data-acp-harness-badge=""
        >
          <AcpAgentIcon {...harnessIcon} variant="inline" size={14} />
          <span className="truncate">{detail.harness_name}</span>
        </span>
        {detail.handoff?.context_pending && (
          <span
            className="inline-flex min-w-0 max-w-48 shrink items-center gap-1 text-primary sm:max-w-none"
            title={t("session.handoffPending", { name: detail.harness_name })}
            data-acp-handoff-pending=""
          >
            <ArrowLeftRight aria-hidden className="size-3 shrink-0" />
            <span className="truncate">{t("session.handoffPending", { name: detail.harness_name })}</span>
          </span>
        )}
        <span className="hidden sm:inline">·</span>
        <span className="hidden truncate sm:inline">{currentModelName ?? t("agent:header.noModel")}</span>
        <span className="hidden sm:inline">·</span>
        <span className="hidden shrink-0 sm:inline">
          {detail.status === "waiting_permission" && questions.length && !permissions.length
            ? t("question.waiting")
            : t(`status.${detail.status}`)}
        </span>
        {headerActions && <div className="ml-auto flex shrink-0 items-center gap-1">{headerActions}</div>}
      </div>

      <DropdownMenu open={fileLinkMenu !== null} onOpenChange={(open) => { if (!open) setFileLinkMenu(null); }}>
        {fileLinkMenu && <DropdownMenuContent
          anchor={fileLinkMenu.anchor}
          finalFocus={() => fileLinkMenu.anchor}
          className="w-max min-w-52 max-w-80"
        >
          <DropdownMenuGroup>
            <DropdownMenuLabel className="truncate font-mono text-muted-foreground" title={fileLinkMenu.path}>
              {fileLinkMenu.path}
            </DropdownMenuLabel>
            <DropdownMenuItem onClick={() => openMessageFileLink(fileLinkMenu.href)}>
              <File />{t("session.fileLinkOpen")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={!nativeFileActions} onClick={() => openNativeFile(fileLinkMenu.path, "default_app")}>
              <ExternalLink />{t("session.fileLinkDefaultApp")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={!nativeFileActions} onClick={() => openNativeFile(fileLinkMenu.path, "containing_folder")}>
              <FolderOpen />{t("session.fileLinkContainingFolder")}
            </DropdownMenuItem>
          </DropdownMenuGroup>
          {!nativeFileActions && <p className="px-1.5 py-1 text-xs font-normal text-muted-foreground">
            {t("session.fileLinkDesktopOnly")}
          </p>}
        </DropdownMenuContent>}
      </DropdownMenu>

      {/* Shared agent transcript: same message rows, trace grouping, work
          containers, markdown, code copy and scroll-to-bottom behavior. */}
      <AgentTranscript
        messages={transcript.messages}
        historyLoading={false}
        streaming={transcript.streaming}
        status={status}
        onFork={handleForkResponse}
        renderHandOff={detail.selection_only ? undefined : renderHandOff}
        onOpenForkSource={handleOpenForkSource}
        resolveFileLink={describeFileLink}
        onFileLinkContextMenu={showFileLinkMenu}
        workingLabel={t("agent:work.waitingFor", { agent: detail.harness_name })}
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
            {!showComposer && questions}
            {permissions.map((permission, index) => (
              <AcpPermissionGate
                key={permission.request_id}
                permission={permission}
                sessionId={detail.id}
                queueIndex={index}
                queueTotal={permissions.length}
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
  headerActions?: ReactNode;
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
          <div className="tab-header flex items-center gap-2 border-b px-1.5 text-xs text-muted-foreground">
            {props.headerStart}
          </div>
        )}
        <div className="grid min-h-0 flex-1 place-items-center px-6 text-sm text-muted-foreground">
          {loading ? t("session.loading") : t("session.notFound")}
        </div>
      </div>
    );
  }

  return (
    <AcpSessionBody
      detail={detail}
      headerStart={props.headerStart}
      headerActions={props.headerActions}
    />
  );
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
