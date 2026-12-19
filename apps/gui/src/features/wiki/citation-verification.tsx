import { ListChecks } from "lucide-react";
import { useEffect, useRef, useState, type RefObject } from "react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import {
  cacheAcpSessionDetail,
  createAcpSession,
  ensureAcpLoaded,
  ensureAcpWorkspacesLoaded,
  fetchAcpWorkspaceSystemSkills,
  openAcpSessionTab,
  submitAcpPrompt,
  useAcpState,
  useAcpWorkspaces,
} from "@/features/acp";
import type { WikiEntry } from "./wiki-types";

const selectClass = "w-full rounded-md border bg-background px-2 py-1.5 text-sm text-foreground";

export function CitationVerification({ entry }: { entry: Pick<WikiEntry, "id" | "title"> }) {
  const { t } = useTranslation("wiki");
  const [open, setOpen] = useState(false);
  const sending = useRef(false);
  return (
    <Dialog open={open} onOpenChange={next => {
      if (!sending.current) setOpen(next);
    }}>
      <Button size="icon-sm" variant="ghost" aria-label={t("citationVerification.title")}
        title={t("citationVerification.title")} data-testid="wiki-verify-citations" onClick={() => setOpen(true)}>
        <ListChecks className="h-3.5 w-3.5" />
      </Button>
      <DialogContent className="max-w-sm" data-testid="wiki-citation-verification">
        <DialogHeader>
          <DialogTitle>{t("citationVerification.title")}</DialogTitle>
          <DialogDescription>{t("citationVerification.description", { title: entry.title })}</DialogDescription>
        </DialogHeader>
        {open && <VerificationForm key={entry.id} entry={entry} sending={sending} onStarted={() => setOpen(false)} />}
      </DialogContent>
    </Dialog>
  );
}

function VerificationForm({ entry, sending, onStarted }: {
  entry: Pick<WikiEntry, "id" | "title">;
  sending: RefObject<boolean>;
  onStarted: () => void;
}) {
  const { t } = useTranslation("wiki");
  const acp = useAcpState();
  const workspaces = useAcpWorkspaces();
  const [workspaceId, setWorkspaceId] = useState("");
  const [harnessId, setHarnessId] = useState("");
  const [bindings, setBindings] = useState<{ workspaceId: string; harnesses: string[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const managed = workspaces.workspaces?.filter(workspace => workspace.kind === "managed" && !workspace.archived);
  const workspace = managed?.find(item => item.id === workspaceId) ?? managed?.[0];
  const selectedWorkspaceId = workspace?.id;
  const harnesses = bindings?.workspaceId === selectedWorkspaceId && bindings
    ? acp.harnesses.filter(harness => harness.enabled && bindings.harnesses.includes(harness.id)
      && (harness.preset === "codex" || harness.preset === "claude-code"))
    : [];
  const harness = harnesses.find(item => item.id === harnessId)
    ?? harnesses.find(item => item.id === workspace?.default_harness_id)
    ?? harnesses[0];

  useEffect(() => {
    ensureAcpLoaded();
    void ensureAcpWorkspacesLoaded();
  }, []);

  useEffect(() => {
    if (!selectedWorkspaceId) return;
    const controller = new AbortController();
    setBindings(null);
    void fetchAcpWorkspaceSystemSkills(selectedWorkspaceId, controller.signal).then(
      skills => {
        if (controller.signal.aborted) return;
        const evidence = skills.find(skill => skill.skill_id === "autonomics-evidence" && skill.version);
        setBindings({ workspaceId: selectedWorkspaceId, harnesses: evidence?.harness_ids ?? [] });
      },
      cause => {
        if (!controller.signal.aborted) setError(cause instanceof Error ? cause.message : String(cause));
      },
    );
    return () => controller.abort();
  }, [selectedWorkspaceId, acp.skillsRevision]);

  async function start() {
    if (!workspace || !harness || sending.current) return;
    sending.current = true;
    setPending(true);
    setError(null);
    let created = false;
    try {
      const session = await createAcpSession({
        workspace_id: workspace.id,
        harness_id: harness.id,
        wiki_entry_id: entry.id,
        research_task: "verify_citations",
        title: t("citationVerification.sessionTitle", { title: entry.title }),
      });
      created = true;
      cacheAcpSessionDetail(session);
      openAcpSessionTab(session.id, session.title);
      onStarted();
      await submitAcpPrompt(session.id, t("citationVerification.prompt", { id: entry.id }));
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      if (created) toast.error(message);
      else setError(message);
    } finally {
      sending.current = false;
      setPending(false);
    }
  }

  const loadError = error ?? workspaces.error ?? acp.error;
  return (
    <div className="space-y-3">
      {managed?.length === 0 && <p className="text-sm text-muted-foreground">{t("citationVerification.noWorkspaces")}</p>}
      {workspace && (
        <label className="block space-y-1 text-sm">
          <span>{t("citationVerification.workspace")}</span>
          <select className={selectClass} value={workspace.id} disabled={pending} onChange={event => {
            setWorkspaceId(event.target.value);
            setHarnessId("");
            setError(null);
          }}>
            {managed?.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
          </select>
        </label>
      )}
      {workspace && bindings?.workspaceId === workspace.id && acp.loaded && harnesses.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("citationVerification.noBindings")}</p>
      )}
      {harness && (
        <label className="block space-y-1 text-sm">
          <span>{t("citationVerification.harness")}</span>
          <select className={selectClass} value={harness.id} disabled={pending} onChange={event => setHarnessId(event.target.value)}>
            {harnesses.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
          </select>
        </label>
      )}
      {loadError && <p role="alert" className="text-sm text-destructive">{loadError}</p>}
      <Button className="w-full" disabled={!harness || pending} onClick={() => void start()}>
        {pending ? t("citationVerification.starting") : t("citationVerification.start")}
      </Button>
    </div>
  );
}
