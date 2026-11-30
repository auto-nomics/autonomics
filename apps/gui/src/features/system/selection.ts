/** Selection-string helpers shared by the settings page and the agent
 *  pickers. A selection is `provider:model` or `group:<id>`. */

export const GROUP_SPEC_PREFIX = "group:";

/** The group a selection names, or `null` for a plain model. */
export function selectedGroup(spec: string | null | undefined, groups: { id: string; name: string }[]) {
  const id = spec?.startsWith(GROUP_SPEC_PREFIX) ? spec.slice(GROUP_SPEC_PREFIX.length) : null;
  return id ? groups.find(group => group.id === id) ?? null : null;
}

/** `group:<id>` for a group. */
export function groupSpec(group: { id: string }) {
  return `${GROUP_SPEC_PREFIX}${group.id}`;
}

/** `provider:model` for a model row. */
export function modelSpec(model: { provider_name: string; model_name: string }) {
  return `${model.provider_name}:${model.model_name}`;
}

/** The last `:` segment of a model spec — the short display name. */
export function shortName(spec: string | null | undefined) {
  return spec ? (spec.split(":").filter(Boolean).pop() ?? spec) : null;
}
