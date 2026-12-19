import { useEffect, useMemo, useRef, useState } from "react";
import { Check, Copy, ExternalLink, LoaderCircle, PencilLine, Square, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { openConfigEditor } from "@/app/workbench/workbench-store";
import { Button } from "@/components/ui/button";
import { gatewayRequest, GatewayHttpError, newGatewayRequestId } from "@/gateway";
import {
  AcpPermissionGate, cacheAcpSessionDetail, cancelAcpSelectionTurn, configureAcpSessionModel, createAcpSelectionSession, createAcpSession, deleteAcpSession, ensureAcpLoaded, loadAcpSessionDetail,
  openAcpSessionTab, submitAcpPrompt, useAcpState, type AcpPromptAttachment, type SelectionIntent,
} from "@/features/acp";
import { AgentComposer, AssistantMarkdown } from "@/features/agent";
import {
  parseContextMessage, parseSelectionReplacement, resourceKey, SELECTION_ASSISTANT_MAX_CHARS, serializeContext, splitContextImages, useContextBasket,
  type ContextResource, type SelectionAssistantSource,
} from "@/features/context";
import { SelectionDiff } from "./selection-diff";
import { selectionResult } from "./selection-result";
import { useSelectionExecution, useRewriteReadTools, useTextRewrite } from "./selection-harness-settings";

const EMPTY_EVENTS = [] as const;

type Request = {
  id: string;
  sessionId: string;
  intent: SelectionIntent;
  text: string;
  attachments: AcpPromptAttachment[];
  status: "sending" | "accepted" | "uncertain";
};

export function SelectionConversation({ source, intent, visible, onIntentChange, onFold, onDiscard, onStatus }: {
  source: SelectionAssistantSource;
  intent: SelectionIntent;
  visible: boolean;
  onIntentChange: (mode: SelectionIntent) => void;
  onFold: () => void;
  onDiscard: () => void;
  onStatus: (status: "idle" | "running" | "result") => void;
}) {
  const { t } = useTranslation("context");
  const acp = useAcpState();
  const tray = useContextBasket();
  const sending = useRef(false);
  const readTools = useRewriteReadTools();
  const textRewrite = useTextRewrite();
  const textAbort = useRef<AbortController | null>(null);
  const [textRunning, setTextRunning] = useState(false);
  const [textResult, setTextResult] = useState<{ text: string; reason: "end_turn" | "cancelled" } | null>(null);
  useEffect(() => () => textAbort.current?.abort(), []);
  const { harness, model } = useSelectionExecution(intent);
  const [creating, setCreating] = useState(false);
  const [priorExchange, setPriorExchange] = useState<ContextResource>();
  const [instruction, setInstruction] = useState("");
  const [selectedItems, setSelectedItems] = useState<string[]>([]);
  const [request, setRequest] = useState<Request | null>(null);
  const [error, setError] = useState("");
  const [applied, setApplied] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [stopRequested, setStopRequested] = useState(false);
  const [copied, setCopied] = useState(false);
  const [conflict, setConflict] = useState<{ text: string | null } | null>(null);

  const stale = conflict !== null;
  const sourceResource = source.resource;
  const tooLong = sourceResource.kind !== "image" && sourceResource.content.length > SELECTION_ASSISTANT_MAX_CHARS;
  const rewrite = intent === "rewrite";
  const direct = rewrite && textRewrite.enabled;
  const session = acp.sessions.find(item => item.id === request?.sessionId);
  const detail = request ? acp.details[request.sessionId] : undefined;
  const stream = request ? acp.streaming[request.sessionId] : undefined;
  const events = detail?.events ?? EMPTY_EVENTS;
  const allowReadTools = detail?.selection_read_tools;
  const acpResult = useMemo(() => request ? selectionResult(events, request.id, allowReadTools) : null,
    [events, request, allowReadTools]);
  const result = textResult ? { ...textResult, error: undefined, accepted: true, usedTools: false } : acpResult;
  const finished = result?.reason !== undefined || result?.error !== undefined;
  const accepted = request?.status === "accepted" || Boolean(result?.accepted);
  const running = textRunning || creating || (request !== null && !finished && (accepted || request.status === "sending"));
  const answer = (result?.text ?? "") + (running && request && stream?.turnId === request.id
    ? (result?.text ? "\n\n" : "") + stream.text : "");
  const responseIntent = request?.intent ?? intent;
  const cleanEnd = result?.reason === "end_turn" && !result.error && !stopRequested;
  const isSuggestion = responseIntent === "rewrite" && cleanEnd && !result?.usedTools && Boolean(source.edit);
  const rawReplacement = useMemo(() => isSuggestion ? parseSelectionReplacement(answer) : null, [isSuggestion, answer]);
  const replacement = rawReplacement === null ? null : source.edit?.normalize(rawReplacement) ?? rawReplacement;
  const permissions = detail?.pending_permissions.filter(item => item.turn_id === request?.id) ?? [];
  const needInstruction = !running && !finished && !applied;
  const composerDraft = parseContextMessage(instruction);
  const instructionText = (composerDraft?.text ?? instruction).trim();
  const canSend = Boolean(instructionText && (direct ? textRewrite.model : harness) && needInstruction && request?.status !== "uncertain" &&
    !tooLong && (!rewrite || !stale));
  const status = running ? "running" : finished || applied ? "result" : "idle";

  useEffect(() => ensureAcpLoaded(), []);
  useEffect(() => onStatus(status), [onStatus, status]);
  useEffect(() => {
    if (request && acp.loaded && !session && !finished) {
      setRequest(null);
      setError(t("assistant.deleted"));
    }
  }, [acp.loaded, finished, request, session, t]);

  useEffect(() => {
    if (!request || finished) return;
    let inFlight = false;
    const refresh = async () => {
      if (inFlight) return;
      inFlight = true;
      await loadAcpSessionDetail(request.sessionId);
      inFlight = false;
    };
    const timer = window.setInterval(() => void refresh(), 5000);
    window.addEventListener("online", refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("online", refresh);
    };
  }, [finished, request]);

  useEffect(() => {
    const edit = source.edit;
    if (!edit) return;
    const update = () => setConflict(edit.isCurrent() ? null : { text: edit.currentText() });
    update();
    return edit.subscribe(update);
  }, [source.edit]);

  async function perform(submission: Omit<Request, "sessionId"> & { sessionId?: string }) {
    if (sending.current || (!submission.sessionId && !harness)) return;
    sending.current = true;
    setCopied(false);
    setError("");
    setStopRequested(false);
    let pending: Request | undefined;
    try {
      let sessionId = submission.sessionId;
      if (!sessionId && harness) {
        setCreating(true);
        const workspace = sourceResource.location?.workspaceId;
        const input = {
          harness_id: harness.id,
          workspace_id: typeof workspace === "string" ? workspace : undefined,
          title: t("assistant.selectionSession", { title: sourceResource.title.slice(0, 80) }),
        };
        const created = submission.intent === "rewrite"
          ? await createAcpSelectionSession({ ...input, selection_read_tools: readTools })
          : await createAcpSession(input);
        cacheAcpSessionDetail(created);
        if (model) {
          try {
            cacheAcpSessionDetail(await configureAcpSessionModel(created, model, t("assistant.modelUnavailable", { model })));
          } catch (cause) {
            // This session has not received a prompt. Remove it if setup fails.
            await deleteAcpSession(created.id).catch(() => {});
            throw cause;
          }
        }
        sessionId = created.id;
        if (submission.intent === "rewrite" && !source.edit?.isCurrent()) return;
      }
      if (!sessionId) return;
      pending = { ...submission, sessionId, status: "sending" };
      setRequest(pending);
      setCreating(false);
      const receipt = await submitAcpPrompt(sessionId, pending.text, pending.attachments,
        { request_id: pending.id, intent: pending.intent });
      if (receipt?.turn_id !== pending.id || receipt.queued) throw new Error(t("assistant.uncertain"));
      setRequest({ ...pending, status: "accepted" });
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      if (!pending || (cause instanceof GatewayHttpError && cause.status < 500 &&
          !(cause.status === 409 && submission.status === "uncertain"))) {
        setError(pending && cause instanceof GatewayHttpError && cause.status === 404 ? t("assistant.deleted") : message);
        setRequest(null);
      } else {
        setError(message);
        setRequest({ ...pending, status: "uncertain" });
      }
    } finally {
      setCreating(false);
      sending.current = false;
      if (pending) void loadAcpSessionDetail(pending.sessionId);
    }
  }

  async function generateTextRewrite(text: string) {
    if (!textRewrite.model || sending.current) return;
    const controller = new AbortController();
    textAbort.current = controller;
    sending.current = true;
    setTextRunning(true);
    setError("");
    setCopied(false);
    try {
      const result: { replacement: string } = await gatewayRequest(
        "POST", "/selection/rewrite", { ...textRewrite.model, text }, { signal: controller.signal },
      );
      controller.signal.throwIfAborted();
      setTextResult({ text: JSON.stringify(result), reason: "end_turn" });
    } catch (cause) {
      if (controller.signal.aborted) setTextResult({ text: "", reason: "cancelled" });
      else setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      textAbort.current = null;
      sending.current = false;
      setTextRunning(false);
    }
  }

  function send() {
    if (!canSend) return;
    const related = new Map([
      ...(composerDraft?.resources ?? []),
      ...(tray?.resources ?? []).filter(item => selectedItems.includes(resourceKey(item))),
    ].map(item => [resourceKey(item), item]));
    related.delete(resourceKey(sourceResource));
    const resources = [sourceResource, ...related.values()];
    if (priorExchange) resources.push(priorExchange);
    const { attachments, references } = splitContextImages(resources);
    if (attachments.length !== resources.filter(item => item.kind === "image").length) {
      setError(t("assistant.invalidImage"));
      return;
    }
    const text = instructionText + serializeContext(references);
    if (new TextEncoder().encode(text).length > 256 * 1024 || attachments.length > 16 ||
      attachments.some(item => item.data.length > Math.ceil(8 * 1024 * 1024 / 3) * 4)) {
      setError(t("assistant.longAttachment"));
      return;
    }
    if (direct) {
      if (attachments.length) {
        setError(t("assistant.textRewriteNoImages"));
        return;
      }
      void generateTextRewrite(text);
    } else {
      void perform({ id: newGatewayRequestId(), text, attachments, intent, status: "sending" });
    }
  }

  async function stop() {
    if (textAbort.current) {
      textAbort.current.abort();
      return;
    }
    if (!request || stopping || !accepted || !running) return;
    setStopping(true);
    setError("");
    try {
      await cancelAcpSelectionTurn(request.sessionId, request.id);
      setStopRequested(true);
      await loadAcpSessionDetail(request.sessionId);
    } catch (cause) {
      if (!(cause instanceof GatewayHttpError && cause.status === 409)) setError(cause instanceof Error ? cause.message : String(cause));
      await loadAcpSessionDetail(request.sessionId);
    } finally {
      setStopping(false);
    }
  }

  function editAgain(next: SelectionIntent, keepInstruction: boolean) {
    if (answer && cleanEnd) {
      const original = request?.text ?? instruction;
      const previousQuestion = (parseContextMessage(original)?.text ?? original).slice(0, SELECTION_ASSISTANT_MAX_CHARS);
      setPriorExchange({
        kind: "evidence",
        id: request?.id ?? newGatewayRequestId(),
        title: t("assistant.previousExchange"),
        scope: t("assistant.previousExchange"),
        source: request ? "acp:" + request.sessionId : t("assistant.rewriteViaText"),
        content: previousQuestion + "\n\n" + answer.slice(0, SELECTION_ASSISTANT_MAX_CHARS),
      });
    }
    setRequest(null);
    setTextResult(null);
    setError("");
    setConfirmDelete(false);
    if (!keepInstruction) setInstruction("");
    onIntentChange(next);
  }

  function apply() {
    if (replacement === null || !source.edit || applied || replacement === sourceResource.content) return;
    if (!source.edit.isCurrent()) {
      setConflict({ text: source.edit.currentText() });
      return;
    }
    if (!replacement && !confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    if (!source.edit.apply(replacement)) {
      setConflict({ text: source.edit.currentText() });
      return;
    }
    setApplied(true);
    source.focus?.();
  }

  const openHistory = () => {
    if (!session) return;
    onFold();
    openAcpSessionTab(session.id, session.title);
  };

  const location = sourceResource.location;
  const rangeList = Array.isArray(location?.ranges) ? location.ranges : [];
  const line = rangeList[0]?.startLineNumber;
  const position = typeof location?.page === "number" ? t("assistant.page", { page: location.page })
    : typeof line === "number" ? t("assistant.line", { line }) : "";
  const sourceLabel = [sourceResource.title, position].filter(Boolean).join(" · ");

  return <>
    <div className="min-h-0 space-y-2 overflow-y-auto p-3">
      <div className="flex items-start gap-1">
        <details className="min-w-0 flex-1 pt-1">
          <summary className="cursor-pointer truncate text-xs text-muted-foreground" aria-label={t("assistant.source")} title={sourceLabel}>{sourceLabel}</summary>
          <p className="mt-1 break-all text-xs">{sourceResource.source}</p>
          {location && <pre className="mt-1 max-h-28 overflow-auto whitespace-pre-wrap break-all text-xs text-muted-foreground">{JSON.stringify(location, null, 2)}</pre>}
          {sourceResource.kind === "image"
            ? <img className="mt-2 max-h-24 rounded object-contain" src={sourceResource.content} alt={sourceResource.title} />
            : <pre className="mt-2 max-h-24 overflow-auto whitespace-pre-wrap break-words rounded border bg-muted/30 p-2 text-xs">{sourceResource.content.slice(0, SELECTION_ASSISTANT_MAX_CHARS)}</pre>}
        </details>
        {session && (running || finished) && <Button type="button" size="icon-xs" variant="ghost"
          aria-label={t("assistant.history")} title={t("assistant.history")} onClick={openHistory}><ExternalLink /></Button>}
        {!running && <Button type="button" size="icon-xs" variant="ghost"
          aria-label={t("assistant.discard")} title={t("assistant.discard")} onClick={onDiscard}><X /></Button>}
      </div>
      {applied ? <p role="status" className="flex items-center gap-1.5 text-sm"><Check className="size-4 text-primary" />{t("assistant.applied")}</p>
        : needInstruction && request?.status !== "uncertain" ? <>
          {(direct ? !textRewrite.model : !harness && (acp.loaded || acp.error)) && <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            {!direct && acp.error ? <span role="alert" className="text-destructive">{acp.error}</span> : <span>{t(direct ? "assistant.chooseTextModel" : "assistant.configureHarness")}</span>}
            <Button type="button" size="xs" variant="outline" onClick={() => { onFold(); openConfigEditor("general"); }}>
              {t("assistant.openSelectionSettings")}
            </Button>
          </div>}
          {!!tray?.resources.length && <details className="text-xs">
            <summary className="cursor-pointer text-muted-foreground">{t("assistant.related")}{selectedItems.length ? " (" + selectedItems.length + ")" : ""}</summary>
            <div className="mt-1 max-h-24 space-y-1 overflow-y-auto">
              {tray.resources.filter(item => resourceKey(item) !== resourceKey(sourceResource)).map(item => {
                const key = resourceKey(item);
                return <label key={key} className="flex items-center gap-1.5">
                  <input type="checkbox" checked={selectedItems.includes(key)}
                    onChange={event => setSelectedItems(items => event.target.checked ? [...items, key] : items.filter(value => value !== key))} />
                  <span className="truncate">{item.title}</span>
                </label>;
              })}
            </div>
          </details>}
          {tooLong && <p role="alert" className="text-xs text-destructive">{t("assistant.tooLong", { limit: SELECTION_ASSISTANT_MAX_CHARS })}</p>}
        </> : null}
      {running && <>
        {responseIntent === "ask" && answer ? <AssistantMarkdown text={answer} streaming /> : <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
          <LoaderCircle className="size-3.5 motion-safe:animate-spin" />{t(textRunning ? "assistant.generatingTextRewrite" : creating ? "assistant.creatingSession" : accepted ? "assistant.working" : "assistant.submitting")}
        </p>}
        {request && permissions.map(permission => <AcpPermissionGate key={permission.request_id} permission={permission}
          sessionId={request.sessionId} onResolved={() => { void loadAcpSessionDetail(request.sessionId); }} />)}
        {detail?.status === "waiting_permission" && !permissions.length && <p className="text-xs text-muted-foreground">{t("assistant.permissionElsewhere")}</p>}
      </>}
      {request?.status === "uncertain" && !running && !finished && <p role="status" className="text-xs text-muted-foreground">{t("assistant.uncertain")}</p>}
      {finished && !applied && <>
        {!cleanEnd && <p role="status" className="text-xs text-muted-foreground">
          {result?.error || t(result?.reason === "cancelled" || stopRequested ? "assistant.stopped" : "assistant.interrupted")}
        </p>}
        {responseIntent === "ask" && answer && <AssistantMarkdown text={answer} streaming={false} />}
        {responseIntent === "rewrite" && replacement !== null && (replacement === sourceResource.content ?
          <p className="text-sm text-muted-foreground">{t("assistant.same")}</p> : <>
            {replacement === "" && <p className="text-xs text-destructive">{t("assistant.delete")}</p>}
            <SelectionDiff original={sourceResource.content} replacement={replacement} />
          </>)}
        {responseIntent === "rewrite" && replacement === null && <>
          {cleanEnd && <p role="alert" className="text-xs text-destructive">{t("assistant.invalid")}</p>}
          {answer && <pre className="max-h-36 overflow-auto whitespace-pre-wrap break-words text-xs">{answer}</pre>}
        </>}
      </>}
      {rewrite && conflict && !applied && <>
        <p role="alert" className="text-xs text-destructive">{t("assistant.conflict")}</p>
        {conflict.text !== null && <details>
          <summary className="cursor-pointer text-xs text-muted-foreground">{t("assistant.currentText")}</summary>
          <pre className="mt-1 max-h-24 overflow-auto whitespace-pre-wrap break-words rounded border bg-muted/30 p-2 text-xs">{conflict.text}</pre>
        </details>}
      </>}
      {error && <p role="alert" className="break-words text-xs text-destructive">{error}</p>}
    </div>
    {needInstruction && request?.status !== "uncertain" && <AgentComposer
      activeAgent={intent}
      draft={instruction}
      busy={null}
      streamingActive={false}
      inputLabel={t("assistant.input")}
      placeholder={t(rewrite ? "assistant.instructions" : "assistant.question")}
      focusInput={visible}
      sendDisabled={!canSend}
      onDraftChange={setInstruction}
      onSend={send}
      onCancel={() => void stop()}
    />}
    {(textRunning || (running && request) || request?.status === "uncertain" || (finished && !applied) || (rewrite && stale && !applied)) &&
    <div className="flex shrink-0 flex-wrap justify-end gap-1.5 border-t px-3 py-2">
      {(textRunning || (running && request)) && <Button type="button" size="xs" variant="outline" disabled={(!textRunning && !accepted) || stopping || stopRequested} onClick={() => void stop()}><Square />{t(stopping || stopRequested ? "assistant.stopping" : "assistant.stop")}</Button>}
      {!running && !finished && request?.status === "uncertain" && <>
        <Button type="button" variant="ghost" size="xs" onClick={() => void loadAcpSessionDetail(request.sessionId)}>{t("assistant.refresh")}</Button>
        <Button type="button" size="xs" onClick={() => void perform(request)}>{t("assistant.retry")}</Button>
      </>}
      {finished && !applied && <>
        {answer && <Button type="button" size="icon-xs" variant="ghost" aria-label={t("assistant.copy")} title={t("assistant.copy")}
          onClick={() => { void navigator.clipboard.writeText(replacement ?? answer).then(() => setCopied(true), () => {}); }}>
          {copied ? <Check /> : <Copy />}
        </Button>}
        {responseIntent === "ask" ? <>
          <Button type="button" size="xs" variant="outline" onClick={() => editAgain("ask", false)}>{t("assistant.followup")}</Button>
          {source.edit && !stale && <Button type="button" size="xs" onClick={() => editAgain("rewrite", false)}>
            <PencilLine />{t("assistant.rewrite")}
          </Button>}
        </>
          : <Button type="button" size="xs" variant="outline" disabled={stale}
            onClick={() => editAgain("rewrite", replacement === null)}>{t(replacement === null ? "assistant.regenerate" : "assistant.refine")}</Button>}
        {replacement !== null && replacement !== sourceResource.content && !stale
          && <Button type="button" size="xs" variant={confirmDelete ? "destructive" : "default"} onClick={apply}>
            <Check />{t(confirmDelete ? "assistant.applyDelete" : "assistant.apply")}
          </Button>}
      </>}
      {rewrite && stale && !applied && !running && <Button type="button" size="xs" onClick={onDiscard}>{t("assistant.reselect")}</Button>}
    </div>}
  </>;
}

