import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowDown, ArrowUp, Layers, Plus, X } from "lucide-react";
import { toast } from "sonner";
import type { ModelGroup, ModelRow, ProviderRow } from "@/types";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Badge } from "@/components/ui/badge";
import { gatewayRequest } from "@/gateway";
import { cn } from "@/lib/utils";
import { groupSpec } from "./selection";
import { SettingsCard, SettingsCardFooter, SettingsEmptyRow, SettingsSection } from "./settings-layout";

/** A group being created or edited. */
export type GroupDraft = {
  id: string | null;
  name: string;
  strategy: ModelGroup["strategy"];
  members: { provider_name: string; model_name: string; weight: number }[];
};

const inputClass = "h-9 sm:h-8 w-full rounded-md border border-input bg-background px-2 text-sm";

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
    members: group.members.map((member) => ({ provider_name: member.provider_name, model_name: member.model_name, weight: member.weight })),
  };
}

/** Strategy groups: create, reorder and weight members, set one as the
 *  default, delete. Member rows are plain selects so a group only ever
 *  references models the catalogue already knows. */
export function ModelGroupsEditor({
  providers,
  models,
  groups,
  activeModel,
  draft,
  onDraftChange,
  onSaved,
  onSetActive,
}: {
  providers: ProviderRow[];
  models: ModelRow[];
  groups: ModelGroup[];
  activeModel: string | null;
  draft: GroupDraft | null;
  onDraftChange: (draft: GroupDraft | null) => void;
  /** Reloads the catalogue after a create, replace or delete. */
  onSaved: () => Promise<unknown>;
  onSetActive: (spec: string) => Promise<void>;
}) {
  const { t } = useTranslation("system");
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const modelsFor = (provider: string) => models.filter((model) => model.provider_name === provider);

  const save = async () => {
    if (!draft) return;
    setSaving(true);
    try {
      const body = { name: draft.name.trim(), strategy: draft.strategy, members: draft.members };
      await gatewayRequest(draft.id ? "PUT" : "POST", `/model-config/groups${draft.id ? `/${encodeURIComponent(draft.id)}` : ""}`, body);
      await onSaved();
      onDraftChange(null);
      toast.success(draft.id ? t("config.groupSaved", { name: body.name }) : t("config.groupCreated", { name: body.name }));
    } catch (cause) {
      toast.error(String(cause));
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
      toast.success(t("config.groupDeleted", { name: group.name }));
    } catch (cause) {
      // A group still selected somewhere is refused; the daemon's message
      // names the references.
      setConfirmDelete(null);
      toast.error(String(cause));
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

  return (
    <div data-model-groups="" data-setting-id="strategy-groups" aria-label={t("config.groups")}>
      <SettingsSection
        id="strategy-groups"
        heading={t("config.groups")}
        description={t("config.groupsHint")}
        action={
          !draft ? (
            <Button
              data-group-new=""
              size="sm"
              variant="secondary"
              className="border border-border/60"
              onClick={() => onDraftChange(emptyDraft(providers, models))}
            >
              <Plus /> {t("config.newGroup")}
            </Button>
          ) : null
        }
      >
        <SettingsCard>
          {groups.length === 0 && !draft && (
            <SettingsEmptyRow>{t("config.noGroups")}</SettingsEmptyRow>
          )}
          {groups.map((group) => {
            const spec = groupSpec(group);
            const active = activeModel === spec;
            return (
              <div key={group.id} data-group-row={group.id} className="px-4 py-3.5 sm:px-5 sm:py-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex min-w-0 flex-1 items-center gap-2">
                    <Layers className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                    <span className="min-w-0 truncate text-sm font-medium text-foreground" data-group-name>
                      {group.name}
                    </span>
                    <Badge variant="secondary" className="shrink-0">
                      {t(group.strategy === "failover" ? "config.strategyFailover" : "config.strategyWeighted")}
                    </Badge>
                  </div>
                  <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                    <Button
                      data-group-activate=""
                      size="xs"
                      variant={active ? "secondary" : "outline"}
                      disabled={active}
                      onClick={() => void onSetActive(spec)}
                    >
                      {active ? t("config.active") : t("config.activate")}
                    </Button>
                    <Button
                      size="xs"
                      variant="ghost"
                      onClick={() => {
                        setConfirmDelete(null);
                        onDraftChange(draftFromGroup(group));
                      }}
                    >
                      {t("config.edit")}
                    </Button>
                    <Button
                      size="xs"
                      variant={confirmDelete === group.id ? "destructive" : "ghost"}
                      onClick={() => void remove(group)}
                    >
                      {confirmDelete === group.id ? t("config.confirm") : t("config.delete")}
                    </Button>
                  </div>
                </div>
                <ol data-group-members="" className="mt-2.5 flex flex-wrap gap-1.5" aria-label={t("config.members")}>
                  {group.members.map((member, index) => (
                    <li
                      key={`${member.provider_name}:${member.model_name}`}
                      data-group-member=""
                      data-resolvable={member.resolvable ? "true" : "false"}
                      title={member.reason ?? spec}
                      className={cn(
                        "rounded-md border px-2 py-0.5 font-mono text-xs",
                        member.resolvable
                          ? "border-border/70 bg-background text-foreground"
                          : "border-destructive/40 bg-destructive/5 text-destructive",
                      )}
                    >
                      {index + 1}. {member.provider_name}:{member.model_name}
                      {group.strategy === "weighted" && (
                        <span className="text-muted-foreground"> ×{member.weight}</span>
                      )}
                      {!member.resolvable && (
                        <span className="font-sans"> — {t("config.memberUnavailable")}</span>
                      )}
                    </li>
                  ))}
                </ol>
              </div>
            );
          })}

          {draft && (
            <form
              data-group-form=""
              onSubmit={(event) => {
                event.preventDefault();
                void save();
              }}
            >
              <div className="grid gap-4 px-4 py-4 sm:px-5">
                <h3 className="text-sm font-medium text-foreground">
                  {draft.id ? t("config.editGroup") : t("config.newGroup")}
                </h3>
                <div className="grid gap-3 sm:grid-cols-2">
                  <label className="grid gap-1.5">
                    <span className="text-xs text-muted-foreground">{t("config.groupName")}</span>
                    <Input
                      data-group-name-input=""
                      required
                      value={draft.name}
                      onChange={(event) => onDraftChange({ ...draft, name: event.target.value })}
                    />
                  </label>
                  <div className="grid gap-1.5">
                    <span className="text-xs text-muted-foreground">{t("config.groupStrategy")}</span>
                    <Select
                      value={draft.strategy}
                      onValueChange={(value) => {
                        if (value === "failover" || value === "weighted") {
                          onDraftChange({ ...draft, strategy: value });
                        }
                      }}
                    >
                      <SelectTrigger
                        data-group-strategy=""
                        aria-label={t("config.groupStrategy")}
                        className="w-full"
                      >
                        <SelectValue>
                          {() =>
                            draft.strategy === "weighted"
                              ? t("config.strategyWeighted")
                              : t("config.strategyFailover")
                          }
                        </SelectValue>
                      </SelectTrigger>
                      <SelectContent align="start" alignItemWithTrigger={false}>
                        <SelectItem value="failover">{t("config.strategyFailover")}</SelectItem>
                        <SelectItem value="weighted">{t("config.strategyWeighted")}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                </div>
                <div className="space-y-2">
                  <span className="block text-xs text-muted-foreground">
                    {draft.strategy === "failover" ? t("config.membersOrdered") : t("config.membersWeighted")}
                  </span>
                  {draft.members.map((member, index) => {
                    const choices = modelsFor(member.provider_name);
                    // Keep a member whose model left the catalogue selectable, so
                    // editing a group never silently drops it.
                    const known = choices.some((model) => model.model_name === member.model_name);
                    return (
                      <div key={index} data-group-member-row="" className="flex flex-wrap items-center gap-2">
                        <span className="w-5 text-right font-mono text-xs text-muted-foreground">
                          {index + 1}
                        </span>
                        <Select
                          value={member.provider_name}
                          onValueChange={(provider_name) => {
                            if (!provider_name) return;
                            const model_name = modelsFor(provider_name)[0]?.model_name ?? "";
                            onDraftChange({
                              ...draft,
                              members: draft.members.map((entry, at) =>
                                at === index ? { ...entry, provider_name, model_name } : entry,
                              ),
                            });
                          }}
                        >
                          <SelectTrigger
                            data-member-provider=""
                            aria-label={t("config.memberProvider")}
                            className="w-full sm:w-40"
                          >
                            <SelectValue>{() => member.provider_name}</SelectValue>
                          </SelectTrigger>
                          <SelectContent align="start" alignItemWithTrigger={false}>
                            {!providers.some((provider) => provider.name === member.provider_name) && (
                              <SelectItem value={member.provider_name}>
                                {member.provider_name}
                              </SelectItem>
                            )}
                            {providers.map((provider) => (
                              <SelectItem key={provider.name} value={provider.name}>
                                {provider.name}
                              </SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                        <Select
                          value={member.model_name}
                          onValueChange={(model_name) => {
                            if (!model_name) return;
                            onDraftChange({
                              ...draft,
                              members: draft.members.map((entry, at) =>
                                at === index ? { ...entry, model_name } : entry,
                              ),
                            });
                          }}
                        >
                          <SelectTrigger
                            data-member-model=""
                            aria-label={t("config.memberModel")}
                            className="w-full sm:min-w-44 sm:flex-1"
                          >
                            <SelectValue>{() => member.model_name}</SelectValue>
                          </SelectTrigger>
                          <SelectContent align="start" alignItemWithTrigger={false}>
                            {!known && (
                              <SelectItem value={member.model_name}>
                                {member.model_name}
                              </SelectItem>
                            )}
                            {choices.map((model) => (
                              <SelectItem key={model.model_name} value={model.model_name}>
                                {model.model_name}
                              </SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                        {draft.strategy === "weighted" && (
                          <input
                            aria-label={t("config.memberWeight")}
                            type="number"
                            min={1}
                            className={cn(inputClass, "w-20")}
                            value={member.weight}
                            onChange={(event) =>
                              onDraftChange({
                                ...draft,
                                members: draft.members.map((entry, at) =>
                                  at === index
                                    ? { ...entry, weight: Math.max(1, Number(event.target.value) || 1) }
                                    : entry,
                                ),
                              })
                            }
                          />
                        )}
                        <Button
                          type="button"
                          size="icon-xs"
                          variant="ghost"
                          aria-label={t("config.moveUp")}
                          disabled={index === 0}
                          onClick={() => move(index, -1)}
                        >
                          <ArrowUp />
                        </Button>
                        <Button
                          type="button"
                          size="icon-xs"
                          variant="ghost"
                          aria-label={t("config.moveDown")}
                          disabled={index === draft.members.length - 1}
                          onClick={() => move(index, 1)}
                        >
                          <ArrowDown />
                        </Button>
                        <Button
                          type="button"
                          size="icon-xs"
                          variant="ghost"
                          aria-label={t("config.removeMember")}
                          disabled={draft.members.length === 1}
                          onClick={() =>
                            onDraftChange({
                              ...draft,
                              members: draft.members.filter((_, at) => at !== index),
                            })
                          }
                        >
                          <X />
                        </Button>
                      </div>
                    );
                  })}
                  <div>
                    <Button
                      type="button"
                      size="xs"
                      variant="outline"
                      onClick={() =>
                        onDraftChange({
                          ...draft,
                          members: [
                            ...draft.members,
                            { provider_name: providers[0]?.name ?? "", model_name: "", weight: 1 },
                          ],
                        })
                      }
                    >
                      <Plus /> {t("config.addMember")}
                    </Button>
                  </div>
                </div>
              </div>
              <SettingsCardFooter className="border-t border-border/60">
                <Button type="button" variant="ghost" size="sm" onClick={() => onDraftChange(null)}>
                  {t("config.cancel")}
                </Button>
                <Button
                  type="submit"
                  size="sm"
                  disabled={saving || !draft.members.every((member) => member.provider_name && member.model_name)}
                >
                  {saving ? t("config.saving") : t("config.saveGroup")}
                </Button>
              </SettingsCardFooter>
            </form>
          )}
        </SettingsCard>
      </SettingsSection>
    </div>
  );
}
