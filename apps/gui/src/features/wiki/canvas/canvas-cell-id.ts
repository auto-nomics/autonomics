export const LEGACY_ID_PREFIX = "__legacy__:";

export function isTransientId(id?: string | null): boolean {
  return !id || id.startsWith(LEGACY_ID_PREFIX);
}
