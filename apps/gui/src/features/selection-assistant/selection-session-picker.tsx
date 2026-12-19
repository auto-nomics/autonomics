import { useState } from "react";
import { Bookmark, Plus } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  cacheAcpSessionDetail, createAcpSelectionSession, createAcpSession, openAcpHarnessesTab,
  useAcpState, type SelectionIntent, type SessionSummary,
} from "@/features/acp";
import type { SelectionAssistantSource } from "@/features/context";

const recentSessions = new Map<string, string>();
const documentSessions = new Map<string, string>();

export function sourceWorkspace(source: SelectionAssistantSource) {
  const workspace = source.resource.location?.workspaceId;
  return typeof workspace === "string" ? workspace : undefined;
}

function sourceDocument(source: SelectionAssistantSource) {
  return source.resource.location?.uri ?? source.resource.source;
}

function recentKey(source: SelectionAssistantSource, mode: SelectionIntent) {
  return JSON.stringify([sourceWorkspace(source) ?? sourceDocument(source), mode]);
}

export function recommendedSession(source: SelectionAssistantSource, mode: SelectionIntent, sessions: SessionSummary[]) {
  const doc = sourceDocument(source);
  const workspace = sourceWorkspace(source);
  const candidates = [documentSessions.get(doc), recentSessions.get(recentKey(source, mode))];
  return candidates.find(id => sessions.some(session =>
    session.id === id && (mode === "ask" || session.selection_only) &&
    (id === documentSessions.get(doc) || (session.workspace_id ?? undefined) === workspace))) ?? "";
}

export function rememberSelectionSession(source: SelectionAssistantSource, session: SessionSummary, mode: SelectionIntent) {
  if ((session.workspace_id ?? undefined) === sourceWorkspace(source)) recentSessions.set(recentKey(source, mode), session.id);
}

export function SelectionSessionPicker({ source, intent, value, onChange }: {
  source: SelectionAssistantSource;
  intent: SelectionIntent;
  value: string;
  onChange: (session: SessionSummary | undefined) => void;
}) {
  const { t } = useTranslation("context");
  const acp = useAcpState();
  const workspace = sourceWorkspace(source);
  const document = sourceDocument(source);
  const [creating, setCreating] = useState(false);
  const [harness, setHarness] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [pinned, setPinned] = useState(() => documentSessions.get(document));
  const rewrite = intent === "rewrite";
  const sessions = acp.sessions.filter(item => !rewrite || item.selection_only);
  const selected = sessions.find(item => item.id === value);
  const harnesses = acp.harnesses.filter(item => item.enabled && (!rewrite || item.preset === "claude-code"));
  const harnessId = harnesses.some(item => item.id === harness) ? harness : harnesses.length === 1 ? harnesses[0].id : "";
  const isLocal = (session: SessionSummary) => (session.workspace_id ?? undefined) === workspace;
  const options = (items: SessionSummary[]) => [...items].sort((a, b) => b.updated_at - a.updated_at).map(item => (
    <option value={item.id} key={item.id}>{item.title}{item.selection_only ? " · " + t("assistant.restricted") : ""}</option>
  ));

  async function create() {
    if (!harnessId || saving) return;
    setSaving(true);
    setError("");
    const input = { harness_id: harnessId, workspace_id: workspace, title: t("assistant.selectionSession", { title: source.resource.title.slice(0, 80) }) };
    try {
      const detail = rewrite ? await createAcpSelectionSession(input) : await createAcpSession(input);
      cacheAcpSessionDetail(detail);
      rememberSelectionSession(source, detail, intent);
      onChange(detail);
      setCreating(false);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  }

  return <div className="space-y-2">
    <div className="flex items-center gap-1.5">
      <select aria-label={t("assistant.target")} value={selected?.id ?? ""}
        className="h-8 min-w-0 flex-1 truncate rounded-md border bg-background px-2 text-xs"
        onChange={event => onChange(sessions.find(item => item.id === event.target.value))}>
        <option value="">{t("assistant.choose")}</option>
        {options(sessions.filter(isLocal))}
        {sessions.some(item => !isLocal(item)) && <optgroup label={t("assistant.otherWorkspace")}>{options(sessions.filter(item => !isLocal(item)))}</optgroup>}
      </select>
      <Button type="button" size="icon-sm" variant="ghost" disabled={!selected}
        aria-pressed={Boolean(selected && pinned === selected.id)}
        aria-label={t(pinned === selected?.id && selected ? "assistant.unpin" : "assistant.pin")}
        title={t(pinned === selected?.id && selected ? "assistant.pinned" : "assistant.pin")}
        onClick={() => {
          if (!selected) return;
          if (pinned === selected.id) {
            documentSessions.delete(document);
            setPinned(undefined);
          } else {
            documentSessions.set(document, selected.id);
            setPinned(selected.id);
          }
        }}><Bookmark className={selected && pinned === selected.id ? "fill-current" : ""} /></Button>
      <Button type="button" size="icon-sm" variant="ghost" aria-expanded={creating}
        aria-label={t(rewrite ? "assistant.createRestricted" : "assistant.create")}
        title={t(rewrite ? "assistant.createRestricted" : "assistant.create")}
        onClick={() => setCreating(value => !value)}><Plus /></Button>
    </div>
    <p className="text-xs text-muted-foreground">
      {acp.error || (selected ? t(selected.selection_only ? "assistant.restrictedInfo" : "assistant.inheritsPermissions") :
        t(rewrite ? "assistant.rewriteOnly" : "assistant.noSession"))}
    </p>
    {creating && <div className="space-y-2 rounded-md border bg-muted/30 p-2">
      {harnesses.length ? <div className="flex flex-wrap items-center gap-2">
        <select aria-label={t("assistant.chooseHarness")} value={harnessId} onChange={event => setHarness(event.target.value)}
          className="h-8 min-w-0 flex-1 rounded-md border bg-background px-2 text-xs">
          <option value="">{t("assistant.chooseHarness")}</option>
          {harnesses.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
        </select>
        <Button type="button" size="sm" disabled={saving || !harnessId} onClick={() => void create()}>
          {t(rewrite ? "assistant.createRestricted" : "assistant.create")}
        </Button>
      </div> : <>
        <p className="text-xs text-muted-foreground">{t(rewrite ? "assistant.noRestrictedHarness" : "assistant.noHarness")}</p>
        <Button type="button" size="xs" variant="outline" onClick={openAcpHarnessesTab}>{t("assistant.openHarnesses")}</Button>
      </>}
      {error && <p role="alert" className="break-words text-xs text-destructive">{error}</p>}
    </div>}
  </div>;
}

