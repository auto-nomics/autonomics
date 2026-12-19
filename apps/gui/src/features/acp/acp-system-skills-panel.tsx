import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  applyAcpSystemSkill,
  fetchAcpSystemSkills,
  fetchAcpWorkspaceSystemSkills,
  previewAcpSystemSkill,
} from "./acp-api";
import { ensureAcpLoaded, useAcpState } from "./acp-store";
import type {
  AcpSystemSkill,
  AcpSystemSkillPreview,
  AcpSystemSkillRequest,
  AcpSystemSkillState,
  HarnessConfig,
} from "./acp-types";
import { ensureAcpWorkspacesLoaded, useAcpWorkspaces } from "./acp-workspace-store";

const selectClass = "w-full rounded-md border bg-background px-2 py-1.5 text-foreground";

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

export function AcpSystemSkillsPanel() {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const workspaceState = useAcpWorkspaces();
  const [catalog, setCatalog] = useState<AcpSystemSkill[]>([]);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [workspaceId, setWorkspaceId] = useState("");
  const workspaces = workspaceState.workspaces?.filter(
    (workspace) => workspace.kind === "managed" && !workspace.archived,
  );
  const workspace = workspaces?.find((item) => item.id === workspaceId) ?? workspaces?.[0];

  useEffect(() => {
    ensureAcpLoaded();
    void ensureAcpWorkspacesLoaded();
    const controller = new AbortController();
    void fetchAcpSystemSkills(controller.signal).then(setCatalog, (cause) => {
      if (!controller.signal.aborted) setCatalogError(errorText(cause));
    });
    return () => controller.abort();
  }, []);

  return (
    <section className="space-y-3 rounded-xl border bg-card p-3.5 text-xs" data-testid="acp-system-skills">
      <h4 className="font-medium">{t("skills.system.title")}</h4>
      {(catalogError || workspaceState.error) && (
        <p role="alert" className="text-destructive">{catalogError ?? workspaceState.error}</p>
      )}
      {workspaces?.length === 0 && (
        <p className="text-muted-foreground">{t("skills.system.noWorkspaces")}</p>
      )}
      {workspace && (
        <>
          <label className="block max-w-sm space-y-1">
            <span className="text-muted-foreground">{t("skills.system.workspace")}</span>
            <select className={selectClass} value={workspace.id} onChange={(event) => setWorkspaceId(event.target.value)}>
              {workspaces?.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}
            </select>
          </label>
          {catalog.length > 0 && (
            <WorkspaceSystemSkills key={workspace.id} workspaceId={workspace.id} catalog={catalog}
              harnesses={acp.harnesses} skillsRevision={acp.skillsRevision} />
          )}
        </>
      )}
    </section>
  );
}

function WorkspaceSystemSkills({ workspaceId, catalog, harnesses, skillsRevision }: {
  workspaceId: string;
  catalog: AcpSystemSkill[];
  harnesses: HarnessConfig[];
  skillsRevision: number;
}) {
  const { t } = useTranslation("acp");
  const [bindings, setBindings] = useState<AcpSystemSkillState[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const [skillId, setSkillId] = useState("");
  const skill = catalog.find((item) => item.id === skillId) ?? catalog[0];
  const binding = bindings?.find((item) => item.skill_id === skill.id);

  useEffect(() => {
    const controller = new AbortController();
    void fetchAcpWorkspaceSystemSkills(workspaceId, controller.signal).then((states) => {
      if (controller.signal.aborted) return;
      setBindings(states);
      setError(null);
    }, (cause) => {
      if (!controller.signal.aborted) setError(errorText(cause));
    });
    return () => controller.abort();
  }, [workspaceId, skillsRevision, refresh]);

  return (
    <>
      <label className="block max-w-sm space-y-1">
        <span className="text-muted-foreground">{t("skills.system.skill")}</span>
        <select className={selectClass} value={skill.id} onChange={(event) => setSkillId(event.target.value)}>
          {catalog.map((item) => <option key={item.id} value={item.id}>{item.id}</option>)}
        </select>
      </label>
      {error && <p role="alert" className="text-destructive">{error}</p>}
      {bindings && (
        <SystemSkillEditor key={`${skill.id}:${binding?.revision ?? ""}`} workspaceId={workspaceId} skill={skill}
          harnesses={harnesses} binding={binding} refresh={() => setRefresh((count) => count + 1)}
          onApplied={(state) => setBindings((previous) => [
            ...(previous?.filter((item) => item.skill_id !== state.skill_id) ?? []),
            state,
          ])} />
      )}
    </>
  );
}

function SystemSkillEditor({ workspaceId, skill, harnesses, binding, refresh, onApplied }: {
  workspaceId: string;
  skill: AcpSystemSkill;
  harnesses: HarnessConfig[];
  binding?: AcpSystemSkillState;
  refresh: () => void;
  onApplied: (state: AcpSystemSkillState) => void;
}) {
  const { t } = useTranslation("acp");
  const [selected, setSelected] = useState(binding?.harness_ids ?? []);
  const [pending, setPending] = useState(false);
  const [preview, setPreview] = useState<{ result: AcpSystemSkillPreview; request: AcpSystemSkillRequest } | null>(null);
  const eligible = harnesses.filter((harness) =>
    harness.enabled && (harness.preset === "codex" || harness.preset === "claude-code"),
  );
  const inactiveIds = (binding?.harness_ids ?? []).filter((id) => !eligible.some((harness) => harness.id === id));
  const changed = selected.length !== (binding?.harness_ids.length ?? 0)
    || selected.some((id) => !binding?.harness_ids.includes(id));
  const previewResult = preview?.result;
  const placementConflicts = new Set(previewResult?.placements
    .filter((item) => item.conflict)
    .map((item) => `${item.path}: ${item.conflict}`));
  const globalConflicts = previewResult?.conflicts.filter((conflict) => !placementConflicts.has(conflict)) ?? [];

  function toggleHarness(id: string, checked: boolean) {
    setPreview(null);
    setSelected((previous) => checked ? [...previous, id] : previous.filter((item) => item !== id));
  }

  async function previewChange(action: AcpSystemSkillRequest["action"], version?: string) {
    const request = { skill_id: skill.id, harness_ids: selected, action, version };
    setPending(true);
    setPreview(null);
    try {
      const result = await previewAcpSystemSkill(workspaceId, request);
      if (result.current.revision !== (binding?.revision ?? null)) {
        toast.error(t("skills.system.changed"));
        refresh();
        return;
      }
      setPreview({ result, request });
    } catch (cause) {
      toast.error(errorText(cause));
    } finally {
      setPending(false);
    }
  }

  async function apply() {
    if (!preview) return;
    setPending(true);
    try {
      const state = await applyAcpSystemSkill(workspaceId, {
        ...preview.request,
        revision: preview.result.current.revision,
      });
      onApplied(state);
      toast.success(t("skills.system.applied"));
    } catch (cause) {
      toast.error(errorText(cause));
      refresh();
    } finally {
      setPending(false);
      setPreview(null);
    }
  }

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap gap-x-4 gap-y-1 text-muted-foreground">
        <span>{t("skills.system.installedVersion", { version: binding?.version ?? t("skills.system.notInstalled") })}</span>
        <span>{t("skills.system.bundledVersion", { version: skill.version })}</span>
      </div>
      <fieldset disabled={pending} className="space-y-1">
        <legend className="pb-1 font-medium">{t("skills.system.harnesses")}</legend>
        {eligible.length === 0 && <p className="text-muted-foreground">{t("skills.system.noHarnesses")}</p>}
        {eligible.map((harness) => (
          <label key={harness.id} className="flex items-center gap-2">
            <input type="checkbox" checked={selected.includes(harness.id)}
              onChange={(event) => toggleHarness(harness.id, event.target.checked)} />
            <span>{harness.name}</span>
          </label>
        ))}
        {inactiveIds.map((id) => (
          <label key={id} className="flex items-center gap-2 text-muted-foreground">
            <input type="checkbox" checked={selected.includes(id)} disabled={!selected.includes(id)}
              onChange={(event) => toggleHarness(id, event.target.checked)} />
            <span>{t("skills.system.unavailableHarness", { name: harnesses.find((harness) => harness.id === id)?.name ?? id })}</span>
          </label>
        ))}
      </fieldset>
      <p className="text-muted-foreground">{t("skills.system.sharedVisibility")}</p>
      <div className="flex flex-wrap gap-2">
        <Button type="button" size="xs" variant="outline" disabled={pending || (!changed && !binding?.version)}
          onClick={() => void previewChange("set")}>{t("skills.system.preview")}</Button>
        {binding?.version && binding.version !== skill.version && selected.length > 0 && (
          <Button type="button" size="xs" variant="outline" disabled={pending || changed}
            onClick={() => void previewChange("set", skill.version)}>{t("skills.system.previewUpdate", { version: skill.version })}</Button>
        )}
        {binding?.previous_version && (
          <Button type="button" size="xs" variant="outline" disabled={pending || changed}
            onClick={() => void previewChange("rollback")}>{t("skills.system.previewRollback", { version: binding.previous_version })}</Button>
        )}
      </div>
      {previewResult && (
        <div aria-live="polite" className="space-y-2 rounded-md border p-2" data-testid="acp-system-skill-preview">
          <div className="font-medium">
            {previewResult.version
              ? t("skills.system.previewVersion", { version: previewResult.version })
              : t("skills.system.previewRemoval")}
          </div>
          {previewResult.version && skill.required_tools.length > 0 && (
            <p className="flex flex-wrap items-baseline gap-x-2 text-muted-foreground">
              <span>{t("skills.system.requiredTools")}</span>
              <code>{skill.required_tools.join(", ")}</code>
            </p>
          )}
          <ul className="space-y-1">
            {previewResult.placements.map((placement) => (
              <li key={`${placement.provider}:${placement.path}`} className="break-all">
                <span>{t(`skills.system.placement.${placement.action}`)} · {placement.provider}</span>{" "}
                <code className="text-muted-foreground">{placement.path}</code>
                {placement.conflict && <div className="text-destructive">{placement.conflict}</div>}
              </li>
            ))}
          </ul>
          {globalConflicts.length > 0 && (
            <ul className="space-y-1 text-destructive">
              {globalConflicts.map((conflict, index) => <li key={index}>{conflict}</li>)}
            </ul>
          )}
          <Button type="button" size="xs"
            disabled={pending || globalConflicts.length > 0 || placementConflicts.size > 0}
            onClick={() => void apply()}>{t("skills.system.apply")}</Button>
        </div>
      )}
    </div>
  );
}
