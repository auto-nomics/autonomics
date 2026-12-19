import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUp, Check, Copy, ExternalLink, LoaderCircle, Minus, PencilLine, Sparkles, Square } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { GatewayHttpError, newGatewayRequestId } from "@/gateway";
import {
  AcpPermissionGate, cancelAcpSelectionTurn, ensureAcpLoaded, loadAcpSessionDetail,
  openAcpSessionTab, submitAcpPrompt, useAcpState, type AcpPromptAttachment, type SelectionIntent,
} from "@/features/acp";
import { AssistantMarkdown } from "@/features/agent";
import {
  parseSelectionReplacement, resourceKey, SELECTION_ASSISTANT_MAX_CHARS, serializeContext, splitContextImages, useContextBasket,
  type SelectionAssistantSource,
} from "@/features/context";
import { SelectionDiff } from "./selection-diff";
import { selectionResult } from "./selection-result";
import { recommendedSession, rememberSelectionSession, SelectionSessionPicker } from "./selection-session-picker";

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
  const input = useRef<HTMLTextAreaElement>(null);
  const sending = useRef(false);
  const [sessionChoices, setSessionChoices] = useState<Partial<Record<SelectionIntent, string>>>({});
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
  const targetId = sessionChoices[intent] ?? recommendedSession(source, intent, acp.sessions);
  const session = acp.sessions.find(item => item.id === (request?.sessionId ?? targetId));
  const detail = request ? acp.details[request.sessionId] : undefined;
  const stream = request ? acp.streaming[request.sessionId] : undefined;
  const events = detail?.events ?? EMPTY_EVENTS;
  const result = useMemo(() => request ? selectionResult(events, request.id) : null, [events, request]);
  const finished = result?.reason !== undefined || result?.error !== undefined;
  const accepted = request?.status === "accepted" || Boolean(result?.accepted);
  const running = request !== null && !finished && (accepted || request.status === "sending");
  const answer = (result?.text ?? "") + (running && request && stream?.turnId === request.id
    ? (result?.text ? "\n\n" : "") + stream.text : "");
  const responseIntent = request?.intent ?? intent;
  const cleanEnd = result?.reason === "end_turn" && !result.error && !stopRequested;
  const isSuggestion = responseIntent === "rewrite" && cleanEnd && !result?.usedTools && Boolean(source.edit);
  const rawReplacement = useMemo(() => isSuggestion ? parseSelectionReplacement(answer) : null, [isSuggestion, answer]);
  const replacement = rawReplacement === null ? null : source.edit?.normalize(rawReplacement) ?? rawReplacement;
  const permissions = detail?.pending_permissions.filter(item => item.turn_id === request?.id) ?? [];
  const sessionBusy = session?.status === "running" || session?.status === "waiting_permission" || session?.status === "starting";
  const needInstruction = !running && !finished && !applied;
  const status = running ? "running" : finished || applied ? "result" : "idle";

  useEffect(() => ensureAcpLoaded(), []);
  useEffect(() => onStatus(status), [onStatus, status]);
  useEffect(() => {
    if (request && acp.loaded && !session && !finished) {
      setRequest(null);
      setSessionChoices(choices => ({ ...choices, [request.intent]: "" }));
      setError(t("assistant.deleted"));
    }
  }, [acp.loaded, finished, request, session, t]);
  useEffect(() => {
    if (visible && needInstruction) input.current?.focus({ preventScroll: true });
  }, [needInstruction, visible, intent]);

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

  function perform(submission: Request) {
    if (sending.current) return;
    sending.current = true;
    setCopied(false);
    setError("");
    setStopRequested(false);
    setRequest({ ...submission, status: "sending" });
    void (async () => {
      try {
        // Hydrate the cache even if the chat has never been opened.
        await loadAcpSessionDetail(submission.sessionId);
        const receipt = await submitAcpPrompt(submission.sessionId, submission.text, submission.attachments,
          { request_id: submission.id, intent: submission.intent });
        if (receipt?.turn_id !== submission.id || receipt.queued) throw new Error(t("assistant.uncertain"));
        setRequest({ ...submission, status: "accepted" });
      } catch (cause) {
        const message = cause instanceof Error ? cause.message : String(cause);
        if (cause instanceof GatewayHttpError && cause.status < 500 &&
          !(cause.status === 409 && submission.status === "uncertain")) {
          setError(cause.status === 409 ? t("assistant.busy") : cause.status === 404 ? t("assistant.deleted") : message);
          setRequest(null);
        } else {
          setError(message);
          setRequest({ ...submission, status: "uncertain" });
        }
      } finally {
        sending.current = false;
        void loadAcpSessionDetail(submission.sessionId);
      }
    })();
  }

  function send() {
    if (!instruction.trim() || !session || running || sessionBusy || tooLong || (rewrite && (!session.selection_only || stale))) return;
    const resources = [sourceResource, ...(tray?.resources ?? []).filter(item => selectedItems.includes(resourceKey(item)) && resourceKey(item) !== resourceKey(sourceResource))];
    const { attachments, references } = splitContextImages(resources);
    if (attachments.length !== resources.filter(item => item.kind === "image").length) {
      setError(t("assistant.invalidImage"));
      return;
    }
    const text = instruction.trim() + serializeContext(references);
    if (new TextEncoder().encode(text).length > 256 * 1024 || attachments.length > 16 ||
      attachments.some(item => item.data.length > Math.ceil(8 * 1024 * 1024 / 3) * 4)) {
      setError(t("assistant.longAttachment"));
      return;
    }
    rememberSelectionSession(source, session, intent);
    setSessionChoices(choices => ({ ...choices, [intent]: session.id }));
    perform({ id: newGatewayRequestId(), sessionId: session.id, text, attachments, intent, status: "sending" });
  }

  async function stop() {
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
    if (next !== intent && session?.selection_only) {
      setSessionChoices(choices => choices[next] === undefined ? { ...choices, [next]: session.id } : choices);
    }
    setRequest(null);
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
    <div className="flex items-center gap-2 border-b px-3 py-2">
      {rewrite ? <PencilLine className="size-4 shrink-0 text-primary" aria-hidden /> : <Sparkles className="size-4 shrink-0 text-primary" aria-hidden />}
      <strong className="min-w-0 truncate text-sm">{t(rewrite ? "assistant.modeRewrite" : "assistant.modeAsk")}</strong>
      <div className="ml-auto flex min-w-0 items-center gap-1">
        {session && (running || finished) && <span className="truncate text-xs text-muted-foreground" title={session.title}>{session.title}</span>}
        {session && <Button type="button" size="icon-xs" variant="ghost" aria-label={t("assistant.history")} title={t("assistant.history")} onClick={openHistory}><ExternalLink /></Button>}
        <Button type="button" size="icon-xs" variant="ghost" aria-label={t("assistant.fold")} title={t("assistant.fold")} onClick={onFold}><Minus /></Button>
      </div>
    </div>
    <div className="min-h-0 space-y-3 overflow-y-auto p-3">
      <details>
        <summary className="cursor-pointer truncate text-xs text-muted-foreground" aria-label={t("assistant.source")} title={sourceLabel}>{sourceLabel}</summary>
        <p className="mt-1 break-all text-xs">{sourceResource.source}</p>
        {location && <pre className="mt-1 max-h-28 overflow-auto whitespace-pre-wrap break-all text-xs text-muted-foreground">{JSON.stringify(location, null, 2)}</pre>}
        {sourceResource.kind === "image"
          ? <img className="mt-2 max-h-24 rounded object-contain" src={sourceResource.content} alt={sourceResource.title} />
          : <pre className="mt-2 max-h-24 overflow-auto whitespace-pre-wrap break-words rounded border bg-muted/30 p-2 text-xs">{sourceResource.content.slice(0, SELECTION_ASSISTANT_MAX_CHARS)}</pre>}
      </details>
      {applied ? <p role="status" className="flex items-center gap-1.5 text-sm"><Check className="size-4 text-primary" />{t("assistant.applied")}</p>
        : needInstruction && request?.status !== "uncertain" ? <>
          <SelectionSessionPicker source={source} intent={intent} value={targetId}
            onChange={selected => {
              setSessionChoices(choices => ({ ...choices, [intent]: selected?.id ?? "" }));
              setError("");
            }} />
          {source.edit && <div className="flex gap-1">
            <Button type="button" size="xs" aria-pressed={!rewrite} variant={!rewrite ? "secondary" : "ghost"} onClick={() => editAgain("ask", true)}>{t("assistant.ask")}</Button>
            <Button type="button" size="xs" aria-pressed={rewrite} variant={rewrite ? "secondary" : "ghost"} onClick={() => editAgain("rewrite", true)}>{t("assistant.rewrite")}</Button>
          </div>}
          <textarea ref={input} aria-label={t("assistant.input")} placeholder={t(rewrite ? "assistant.instructions" : "assistant.question")}
            rows={2} maxLength={SELECTION_ASSISTANT_MAX_CHARS} value={instruction} onChange={event => setInstruction(event.target.value)}
            className="w-full resize-y rounded-md border bg-background p-2 text-sm placeholder:text-muted-foreground focus-visible:outline-2 focus-visible:outline-ring"
            onKeyDown={event => {
              if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && !event.nativeEvent.isComposing) { event.preventDefault(); send(); }
            }} />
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
          {sessionBusy && <p role="status" className="text-xs text-muted-foreground">{t("assistant.busy")}</p>}
        </> : null}
      {running && <>
        {responseIntent === "ask" && answer ? <AssistantMarkdown text={answer} streaming /> : <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
          <LoaderCircle className="size-3.5 motion-safe:animate-spin" />{t(accepted ? "assistant.working" : "assistant.submitting")}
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
    <div className="flex shrink-0 flex-wrap justify-end gap-1.5 border-t px-3 py-2">
      {running && <Button type="button" size="xs" variant="outline" disabled={!accepted || stopping || stopRequested} onClick={() => void stop()}><Square />{t(stopping || stopRequested ? "assistant.stopping" : "assistant.stop")}</Button>}
      {!running && !finished && request?.status === "uncertain" && <>
        <Button type="button" variant="ghost" size="xs" onClick={() => void loadAcpSessionDetail(request.sessionId)}>{t("assistant.refresh")}</Button>
        <Button type="button" size="xs" onClick={() => perform(request)}>{t("assistant.retry")}</Button>
      </>}
      {!running && (!rewrite || !stale || applied)
        && <Button type="button" size="xs" variant="ghost" onClick={onDiscard}>{t("assistant.discard")}</Button>}
      {needInstruction && request?.status !== "uncertain" && !(rewrite && stale) && <Button type="button" size="xs"
        disabled={!instruction.trim() || !session || tooLong || sessionBusy || (rewrite && !session.selection_only)}
        onClick={send}><ArrowUp />{t(rewrite ? "assistant.generate" : "assistant.send")}</Button>}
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
    </div>
  </>;
}

