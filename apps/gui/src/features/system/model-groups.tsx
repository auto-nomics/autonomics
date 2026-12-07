import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDown, ArrowUp, Layers, Plus, X } from "lucide-react";
import type { ModelGroup, ModelRow, ProviderRow } from "@/types";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Badge } from "@/components/ui/badge";
import { gatewayRequest } from "@/gateway";
import { cn } from "@/lib/utils";
import { groupSpec } from "./selection";

export type GroupStatus = { kind: "ok" | "error"; text: string } | null;

/** A group being created or edited. */
export type GroupDraft = {
  id: string | null;
  name: string;
  strategy: ModelGroup["strategy"];
  members: { provider_name: string; model_name: string; weight: number }[];
};

const inputClass = "h-8 w-full rounded-md border border-input bg-background px-2 text-sm";

export function emptyDraft(providers: ProviderRow[], models: ModelRow[]): GroupDraft {
  const first = models[0];
  return {
    id: null,
    name: "",
    strategy: "failover",
    members: [{ provider_name: first?.provider_name ?? providers[0]?.name ?? "", model_name: first?.model_name ?? "", weight: 1 }],
  };
}

export function draftFromGroup(group: ModelGroup): GroupDraft {
  return {
    id: group.id,
    name: group.name,
    strategy: group.strategy,
    members: group.members.map(member => ({ provider_name: member.provider_name, model_name: member.model_name, weight: member.weight })),
  };
}

/** Strategy groups: create, reorder and weight members, set one as the
 *  default, delete. Member rows are plain selects so a group only ever
 *  references models the catalogue already knows. */
export function ModelGroupsEditor({ providers, models, groups, activeModel, draft, onDraftChange, onSaved, onSetActive, setStatus }: {
  providers: ProviderRow[];
  models: ModelRow[];
  groups: ModelGroup[];
  activeModel: string | null;
  draft: GroupDraft | null;
  onDraftChange: (draft: GroupDraft | null) => void;
  /** Reloads the catalogue after a create, replace or delete. */
  onSaved: () => Promise<unknown>;
  onSetActive: (spec: string) => Promise<void>;
  setStatus: (status: GroupStatus) => void;
}) {
  const { t } = useTranslation("system");
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const modelsFor = (provider: string) => models.filter(model => model.provider_name === provider);

  const save = async () => {
    if (!draft) return;
    setSaving(true);
    try {
      const body = { name: draft.name.trim(), strategy: draft.strategy, members: draft.members };
      await gatewayRequest(draft.id ? "PUT" : "POST", `/model-config/groups${draft.id ? `/${encodeURIComponent(draft.id)}` : ""}`, body);
      await onSaved();
      onDraftChange(null);
      setStatus({ kind: "ok", text: draft.id ? t("config.groupSaved", { name: body.name }) : t("config.groupCreated", { name: body.name }) });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    } finally {
      setSaving(false);
    }
  };

  const remove = async (group: ModelGroup) => {
    if (confirmDelete !== group.id) return setConfirmDelete(group.id);
    try {
      await gatewayRequest("DELETE", `/model-config/groups/${encodeURIComponent(group.id)}`);
      await onSaved();
      setConfirmDelete(null);
      setStatus({ kind: "ok", text: t("config.groupDeleted", { name: group.name }) });
    } catch (cause) {
      // A group still selected somewhere is refused; the daemon's message
      // names the references.
      setConfirmDelete(null);
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const move = (index: number, delta: number) => {
    if (!draft) return;
    const target = index + delta;
    if (target < 0 || target >= draft.members.length) return;
    const members = [...draft.members];
    [members[index], members[target]] = [members[target], members[index]];
    onDraftChange({ ...draft, members });
  };

  return <section data-model-groups="" aria-label={t("config.groups")} className="space-y-3">
    <div className="space-y-1 px-1">
      <h2 className="text-sm font-semibold">{t("config.groups")}</h2>
      <p className="text-xs text-muted-foreground">{t("config.groupsHint")}</p>
    </div>
    {groups.length === 0 && !draft && <Card className="p-4 text-sm text-muted-foreground">{t("config.noGroups")}</Card>}
    {groups.map(group => {
      const spec = groupSpec(group);
      const active = activeModel === spec;
      return <Card key={group.id} data-group-row={group.id} className="p-3">
        <div className="flex flex-wrap items-center gap-2">
          <Layers className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span className="min-w-0 flex-1 truncate text-sm font-medium" data-group-name>{group.name}</span>
          <Badge variant="secondary">{t(group.strategy === "failover" ? "config.strategyFailover" : "config.strategyWeighted")}</Badge>
          <Button data-group-activate="" size="xs" variant={active ? "secondary" : "outline"} disabled={active} onClick={() => void onSetActive(spec)}>
            {active ? t("config.active") : t("config.activate")}
          </Button>
          <Button size="xs" variant="ghost" onClick={() => { setConfirmDelete(null); onDraftChange(draftFromGroup(group)); }}>{t("config.edit")}</Button>
          <Button size="xs" variant={confirmDelete === group.id ? "destructive" : "ghost"} onClick={() => void remove(group)}>
            {confirmDelete === group.id ? t("config.confirm") : t("config.delete")}
          </Button>
        </div>
        <ol data-group-members="" className="mt-2 flex flex-wrap gap-1.5" aria-label={t("config.members")}>
          {group.members.map((member, index) => <li key={`${member.provider_name}:${member.model_name}`} data-group-member="" data-resolvable={member.resolvable ? "true" : "false"} title={member.reason ?? spec}
            className={cn("rounded border px-1.5 py-0.5 font-mono text-xs", member.resolvable ? "bg-background" : "border-destructive/40 text-destructive")}>
            {index + 1}. {member.provider_name}:{member.model_name}
            {group.strategy === "weighted" && <span className="text-muted-foreground"> ×{member.weight}</span>}
            {!member.resolvable && <span className="font-sans"> — {t("config.memberUnavailable")}</span>}
          </li>)}
        </ol>
      </Card>;
    })}

    {draft && <Card className="p-3"><form data-group-form="" className="grid gap-3" onSubmit={event => { event.preventDefault(); void save(); }}>
      <h3 className="text-sm font-medium">{draft.id ? t("config.editGroup") : t("config.newGroup")}</h3>
      <label className="grid gap-1.5">
        <span className="text-xs text-muted-foreground">{t("config.groupName")}</span>
        <Input data-group-name-input="" required value={draft.name} onChange={event => onDraftChange({ ...draft, name: event.target.value })} />
      </label>
      <label className="grid gap-1.5">
        <span className="text-xs text-muted-foreground">{t("config.groupStrategy")}</span>
        <select data-group-strategy="" className={cn(inputClass, "appearance-none")} value={draft.strategy} onChange={event => onDraftChange({ ...draft, strategy: event.target.value as GroupDraft["strategy"] })}>
          <option value="failover">{t("config.strategyFailover")}</option>
          <option value="weighted">{t("config.strategyWeighted")}</option>
        </select>
      </label>
      <div className="space-y-1.5">
        <span className="text-xs text-muted-foreground">{draft.strategy === "failover" ? t("config.membersOrdered") : t("config.membersWeighted")}</span>
        {draft.members.map((member, index) => {
          const choices = modelsFor(member.provider_name);
          // Keep a member whose model left the catalogue selectable, so
          // editing a group never silently drops it.
          const known = choices.some(model => model.model_name === member.model_name);
          return <div key={index} data-group-member-row="" className="flex flex-wrap items-center gap-2">
            <span className="w-5 text-right font-mono text-xs text-muted-foreground">{index + 1}</span>
            <select aria-label={t("config.memberProvider")} className={cn(inputClass, "w-40")} value={member.provider_name}
              onChange={event => {
                const provider_name = event.target.value;
                const model_name = modelsFor(provider_name)[0]?.model_name ?? "";
                onDraftChange({ ...draft, members: draft.members.map((entry, at) => at === index ? { ...entry, provider_name, model_name } : entry) });
              }}>
              {!providers.some(provider => provider.name === member.provider_name) && <option value={member.provider_name}>{member.provider_name}</option>}
              {providers.map(provider => <option key={provider.name} value={provider.name}>{provider.name}</option>)}
            </select>
            <select aria-label={t("config.memberModel")} className={cn(inputClass, "min-w-48 flex-1")} value={member.model_name}
              onChange={event => onDraftChange({ ...draft, members: draft.members.map((entry, at) => at === index ? { ...entry, model_name: event.target.value } : entry) })}>
              {!known && <option value={member.model_name}>{member.model_name}</option>}
              {choices.map(model => <option key={model.model_name} value={model.model_name}>{model.model_name}</option>)}
            </select>
            {draft.strategy === "weighted" && <input aria-label={t("config.memberWeight")} type="number" min={1} className={cn(inputClass, "w-20")} value={member.weight}
              onChange={event => onDraftChange({ ...draft, members: draft.members.map((entry, at) => at === index ? { ...entry, weight: Math.max(1, Number(event.target.value) || 1) } : entry) })} />}
            <Button type="button" size="icon-xs" variant="ghost" aria-label={t("config.moveUp")} disabled={index === 0} onClick={() => move(index, -1)}><ArrowUp /></Button>
            <Button type="button" size="icon-xs" variant="ghost" aria-label={t("config.moveDown")} disabled={index === draft.members.length - 1} onClick={() => move(index, 1)}><ArrowDown /></Button>
            <Button type="button" size="icon-xs" variant="ghost" aria-label={t("config.removeMember")} disabled={draft.members.length === 1} onClick={() => onDraftChange({ ...draft, members: draft.members.filter((_, at) => at !== index) })}><X /></Button>
          </div>;
        })}
        <Button type="button" size="xs" variant="outline" onClick={() => onDraftChange({ ...draft, members: [...draft.members, { provider_name: providers[0]?.name ?? "", model_name: "", weight: 1 }] })}><Plus /> {t("config.addMember")}</Button>
      </div>
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" size="sm" onClick={() => onDraftChange(null)}>{t("config.cancel")}</Button>
        <Button type="submit" size="sm" disabled={saving || !draft.members.every(member => member.provider_name && member.model_name)}>{saving ? t("config.saving") : t("config.saveGroup")}</Button>
      </div>
    </form></Card>}
    {!draft && <div><Button data-group-new="" size="sm" variant="outline" onClick={() => onDraftChange(emptyDraft(providers, models))}><Plus /> {t("config.newGroup")}</Button></div>}
  </section>;
}
