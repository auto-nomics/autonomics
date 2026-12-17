/**
 * Formatting for external harness account usage (Orca `usage-percentage-display`,
 * `rate-limit-reset-format`, `prepaid-balance-format`).
 */

import type {
  AccountUsageState,
  PrepaidBalance,
  RateLimitWindow,
  UsagePercentageDisplay,
  UsageWindowPreference,
} from "./acp-types";

/** A percentage into `0..100`. */
export function clampUsedPercent(usedPercent: number): number {
  if (!Number.isFinite(usedPercent)) return 0;
  return Math.min(100, Math.max(0, usedPercent));
}

/** The number to show. The used percentage is rounded first, so the two
 *  displays of one reading always add up to 100. */
export function getDisplayedUsagePercentage(
  usedPercent: number,
  display: UsagePercentageDisplay,
): number {
  const used = Math.round(clampUsedPercent(usedPercent));
  return display === "remaining" ? 100 - used : used;
}

/** `42m`, `3h 15m`, `2d 4h`: when the window resets. */
export function formatResetCountdown(
  resetsAt: number | null | undefined,
  now: number = Date.now(),
): string | null {
  if (!resetsAt || !Number.isFinite(resetsAt)) return null;
  const remaining = resetsAt - now;
  if (remaining <= 0) return null;
  const minutes = Math.floor(remaining / 60_000);
  if (minutes < 60) return `${Math.max(1, minutes)}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) {
    const rest = minutes % 60;
    return rest ? `${hours}h ${rest}m` : `${hours}h`;
  }
  const days = Math.floor(hours / 24);
  const dayRest = hours % 24;
  return dayRest ? `${days}d ${dayRest}h` : `${days}d`;
}

const CURRENCY_SYMBOLS: Record<string, string> = { USD: "$", CNY: "¥", EUR: "€", GBP: "£", JPY: "¥" };

/** `$12.40`, `¥88.50`; an unknown currency is spelled out. */
export function formatMoney(code: string | null | undefined, amount: number): string {
  const currency = (code ?? "USD").toUpperCase();
  const symbol = CURRENCY_SYMBOLS[currency] ?? `${currency} `;
  return `${symbol}${amount.toFixed(2)}`;
}

/** The balance to show in the status bar: the first currency's. */
export function formatPrepaidBalance(balance: PrepaidBalance | null | undefined): string | null {
  const first = balance?.entries?.[0];
  if (!first) return null;
  return formatMoney(first.currency_code, first.total);
}

/** Every currency of a balance, one per line. */
export function formatPrepaidBalanceLines(balance: PrepaidBalance | null | undefined): string[] {
  return (balance?.entries ?? []).map((entry) => {
    const parts = [formatMoney(entry.currency_code, entry.total)];
    if (entry.granted > 0) parts.push(`granted ${formatMoney(entry.currency_code, entry.granted)}`);
    if (entry.topped_up > 0) parts.push(`topped up ${formatMoney(entry.currency_code, entry.topped_up)}`);
    return parts.join(" · ");
  });
}

/** `normal` under 75% used, `warn` to 90%, then `critical`. */
export function getUsageTone(usedPercent: number): "normal" | "warn" | "critical" {
  const used = clampUsedPercent(usedPercent);
  if (used >= 90) return "critical";
  if (used >= 75) return "warn";
  return "normal";
}

export const USAGE_TONE_CLASS: Record<"normal" | "warn" | "critical", string> = {
  normal: "bg-primary",
  warn: "bg-amber-500",
  critical: "bg-red-500",
};

export const USAGE_TONE_TEXT_CLASS: Record<"normal" | "warn" | "critical", string> = {
  normal: "text-foreground",
  warn: "text-amber-600 dark:text-amber-400",
  critical: "text-red-600 dark:text-red-400",
};

/** The icon preset a provider reuses in the harness icon set. */
export function providerToIconPreset(provider: string): string {
  switch (provider) {
    case "claude":
      return "claude-code";
    case "opencode-go":
      return "opencode";
    case "minimax":
      return "minimax-code";
    default:
      return provider;
  }
}

type RateLimitBucketLike = RateLimitWindow & { name: string };

/** The windows and buckets of a reading, shortest first. */
export function usageWindows(snapshot: {
  session?: RateLimitWindow | null;
  fable_weekly?: RateLimitWindow | null;
  weekly?: RateLimitWindow | null;
  monthly?: RateLimitWindow | null;
  buckets?: RateLimitBucketLike[];
}): { label: string; window: RateLimitWindow }[] {
  const out: { label: string; window: RateLimitWindow }[] = [];
  const push = (label: string, window: RateLimitWindow | null | undefined) => {
    if (window && Number.isFinite(window.used_percent)) out.push({ label, window });
  };
  push("session", snapshot.session);
  push("fable_weekly", snapshot.fable_weekly);
  push("weekly", snapshot.weekly);
  push("monthly", snapshot.monthly);
  for (const bucket of snapshot.buckets ?? []) push(bucket.name, bucket);
  return out;
}

/** Whether a reading holds anything to show. */
export function usageHasData(snapshot: {
  session?: RateLimitWindow | null;
  fable_weekly?: RateLimitWindow | null;
  weekly?: RateLimitWindow | null;
  monthly?: RateLimitWindow | null;
  buckets?: unknown[];
  prepaid_balance?: unknown;
  extra_usage?: { enabled?: boolean } | null;
}): boolean {
  return Boolean(
    snapshot.session ||
      snapshot.fable_weekly ||
      snapshot.weekly ||
      snapshot.monthly ||
      snapshot.buckets?.length ||
      snapshot.prepaid_balance ||
      snapshot.extra_usage?.enabled === true,
  );
}

/** The percentage a status-bar chip shows: the shortest window's, or the
 *  first bucket's. */
export function headlineUsagePercent(snapshot: {
  session?: RateLimitWindow | null;
  fable_weekly?: RateLimitWindow | null;
  weekly?: RateLimitWindow | null;
  monthly?: RateLimitWindow | null;
  buckets?: RateLimitWindow[];
}): number | null {
  const first =
    snapshot.session ??
    snapshot.fable_weekly ??
    snapshot.weekly ??
    snapshot.monthly ??
    snapshot.buckets?.[0];
  return first ? clampUsedPercent(first.used_percent) : null;
}

/** The window a status bar chip shows: the one the user picked for this
 *  account when it reports it, otherwise the shortest. */
export function preferredUsageWindow(
  snapshot: Parameters<typeof usageWindows>[0],
  preference: UsageWindowPreference | undefined,
): { label: string; window: RateLimitWindow } | null {
  return sortUsageWindows(snapshot, preference)[0] ?? null;
}

/** Whether a window is the one the user picked. */
function isPicked(
  entry: { label: string },
  preference: UsageWindowPreference | undefined,
): boolean {
  if (!preference || preference === "auto") return false;
  return typeof preference === "string"
    ? entry.label === preference
    : entry.label === preference.bucket;
}

/** The windows with the picked one first. */
export function sortUsageWindows(
  snapshot: Parameters<typeof usageWindows>[0],
  preference: UsageWindowPreference | undefined,
): { label: string; window: RateLimitWindow; picked: boolean }[] {
  const windows = usageWindows(snapshot);
  const picked = windows.findIndex((entry) => isPicked(entry, preference));
  if (picked < 0) return windows.map((entry) => ({ ...entry, picked: false }));
  const ordered = [windows[picked], ...windows.filter((_, i) => i !== picked)];
  return ordered.map((entry, i) => ({ ...entry, picked: i === 0 }));
}

/** The preference that shows `label` for an account; `auto` resets it. */
export function windowPreferenceFor(
  snapshot: Parameters<typeof usageWindows>[0],
  label: string | undefined,
): UsageWindowPreference {
  const windows = usageWindows(snapshot);
  const shortest = windows[0]?.label;
  if (!label || label === shortest) return "auto";
  return label === "session" || label === "weekly" || label === "monthly"
    ? label
    : { bucket: label };
}

/** The translation key of a provider's display name. */
export function providerUsageKey(provider: string): string {
  return `usage.providers.${provider}`;
}

/** Whether tracking is on for a provider. Missing entries mean on. */
export function usageTracked(state: AccountUsageState, provider: string): boolean {
  return state.preferences.enabled_providers?.[provider] !== false;
}
