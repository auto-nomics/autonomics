/**
 * External harness account usage in the status bar (Orca `StatusBar` usage
 * segment and `UsagePopover`): one chip per tracked account showing the quota
 * window the user picked (the shortest one by default), opening a popover with every window, the reset
 * countdowns, and the tracking preferences.
 */

import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  Loader2,
  Pin,
  PinOff,
  RefreshCw,
  Settings2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { AcpAgentIcon } from "./acp-agent-icon";
import {
  refreshAcpAccountUsage,
  updateAcpUsagePreferences,
} from "./acp-api";
import {
  ensureAcpAccountUsageLoaded,
  openAcpUsageSettings,
  setAcpAccountUsage,
  useAcpState,
} from "./acp-store";
import {
  USAGE_TONE_CLASS,
  USAGE_TONE_TEXT_CLASS,
  formatMoney,
  formatPrepaidBalance,
  formatPrepaidBalanceLines,
  formatResetCountdown,
  getDisplayedUsagePercentage,
  getUsageTone,
  preferredUsageWindow,
  windowPreferenceFor,
  sortUsageWindows,
  usageTracked,
  providerToIconPreset,
  providerUsageKey,
  usageHasData,
  usageWindows,
} from "./acp-usage-format";
import {
  USAGE_PROVIDERS,
  type AccountUsageState,
  type ProviderUsageSnapshot,
  type UsagePercentageDisplay,
  type UsageWindowPreference,
  type UsageProviderId,
} from "./acp-types";

/** The accounts the status bar shows: pinned accounts first, then every other
 * tracked account with a reading. No fixed cap — all configured accounts fit. */
function chipProviders(state: AccountUsageState | null): UsageProviderId[] {
  if (!state) return [];
  const pinned: UsageProviderId[] = [];
  const seen = new Set<UsageProviderId>();
  for (const id of state.preferences.pinned_providers) {
    const snapshot = state.providers[id];
    if (
      !seen.has(id) &&
      usageTracked(state, id) &&
      snapshot &&
      snapshot.status !== "idle"
    ) {
      seen.add(id);
      pinned.push(id);
    }
  }
  const unpinned = USAGE_PROVIDERS.filter((id) => {
    if (seen.has(id) || !usageTracked(state, id)) return false;
    const snapshot = state.providers[id];
    return !!snapshot && snapshot.status !== "idle" && usageHasData(snapshot);
  });
  return [...pinned, ...unpinned];
}

/** `5h`, `7d`, `30d`: the name of a window. Buckets keep their own name. */
function windowLabel(label: string): string {
  switch (label) {
    case "session":
      return "5h";
    case "fable_weekly":
      return "7d Fable";
    case "weekly":
      return "7d";
    case "monthly":
      return "30d";
    default:
      return label;
  }
}

/** The text of one status-bar chip. */
function chipText(
  snapshot: ProviderUsageSnapshot,
  mode: "compact" | "verbose",
  display: UsagePercentageDisplay,
  windowPreference: UsageWindowPreference | undefined,
): string | null {
  const windows = usageWindows(snapshot);
  if (!windows.length && snapshot.prepaid_balance) {
    return formatPrepaidBalance(snapshot.prepaid_balance);
  }
  if (!windows.length) return null;
  const ordered = sortUsageWindows(snapshot, windowPreference);
  const shown = mode === "verbose" ? ordered.slice(0, 2) : ordered.slice(0, 1);
  return shown
    .map(({ label, window }) => {
      const percent = getDisplayedUsagePercentage(window.used_percent, display);
      return mode === "verbose" ? `${windowLabel(label)} ${percent}%` : `${percent}%`;
    })
    .join(" · ");
}

export function AcpUsageStatusSegment() {
  const { t } = useTranslation("acp");
  const state = useAcpState();
  const usage = state.accountUsage;
  const [open, setOpen] = useState(false);

  useEffect(() => {
    ensureAcpAccountUsageLoaded();
  }, []);

  const chips = chipProviders(usage);
  const display = usage?.preferences.percentage_display ?? "used";
  const mode = usage?.preferences.status_bar_mode ?? "compact";

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        render={
          <button
            type="button"
            className="inline-flex h-5 shrink-0 items-center gap-1 rounded px-1 text-[11px] tabular-nums text-sidebar-foreground/80 outline-hidden hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-ring"
            title={t("usage.title")}
            aria-label={t("usage.ariaLabel")}
            data-testid="acp-usage-trigger"
          />
        }
      >
        {chips.length ? (
          chips.map((id) => {
            const snapshot = usage?.providers[id];
            if (!snapshot) return null;
            const chosen = preferredUsageWindow(
              snapshot,
              usage?.preferences.status_bar_windows?.[id],
            );
            const percent = chosen ? chosen.window.used_percent : null;
            const tone = percent === null ? "normal" : getUsageTone(percent);
            const troubled =
              snapshot.status === "error" || snapshot.metadata?.stale === true;
            const shown = percent === null ? null : getDisplayedUsagePercentage(percent, display);
            return (
              <span
                key={id}
                className="inline-flex items-center gap-0.5"
                data-testid={`acp-usage-chip-${id}`}
                data-tone={tone}
                data-window={chosen?.label ?? undefined}
                data-troubled={troubled ? "true" : undefined}
                title={`${t(providerUsageKey(id))}${snapshot.error ? ` — ${snapshot.error}` : ""}`}
              >
                <AcpAgentIcon
                  preset={providerToIconPreset(id)}
                  name={t(providerUsageKey(id))}
                  variant="inline"
                  size={12}
                />
                {chipText(snapshot, mode, display, usage?.preferences.status_bar_windows?.[id]) ?? (shown !== null ? `${shown}%` : "—")}
                {troubled ? (
                  <span
                    aria-hidden
                    className="ml-0.5 size-1.5 rounded-full bg-amber-500"
                    data-testid={`acp-usage-chip-${id}-warn`}
                  />
                ) : null}
              </span>
            );
          })
        ) : (
          <span className="inline-flex items-center gap-1">
            <span aria-hidden className="size-3 text-muted-foreground">
              <GaugeIcon />
            </span>
            {t("usage.empty")}
          </span>
        )}
        {usage?.refreshing ? (
          <Loader2 aria-hidden className="size-3 animate-spin text-muted-foreground" />
        ) : null}
      </PopoverTrigger>
      <PopoverContent
        side="top"
        align="end"
        className="w-[420px] max-w-[calc(100vw-32px)] p-0"
        data-testid="acp-usage-popover"
      >
        <UsagePopoverBody
          usage={usage}
          onRefreshed={setAcpAccountUsage}
          onOpenSettings={() => {
            setOpen(false);
            openAcpUsageSettings();
          }}
        />
      </PopoverContent>
    </Popover>
  );
}

/** A small gauge, drawn inline so the idle segment needs no image asset. */
function GaugeIcon() {
  return (
    <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden>
      <path d="M2.5 11.5a6 6 0 1 1 11 0" strokeLinecap="round" />
      <path d="M8 11.5 11 7" strokeLinecap="round" />
    </svg>
  );
}

function UsagePopoverBody({
  usage,
  onRefreshed,
  onOpenSettings,
}: {
  usage: AccountUsageState | null;
  onOpenSettings: () => void;
  onRefreshed: (state: AccountUsageState) => void;
}) {
  const { t } = useTranslation("acp");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const patch = async (changes: Parameters<typeof updateAcpUsagePreferences>[0]) => {
    setBusy(true);
    setNotice(null);
    try {
      onRefreshed(await updateAcpUsagePreferences(changes));
    } catch (error) {
      setNotice(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const refresh = async (provider?: UsageProviderId) => {
    setBusy(true);
    setNotice(null);
    try {
      onRefreshed(await refreshAcpAccountUsage(provider));
    } catch (error) {
      setNotice(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const display = usage?.preferences.percentage_display ?? "used";
  const mode = usage?.preferences.status_bar_mode ?? "compact";

  return (
    <div className="flex flex-col gap-2 text-[12px]">
      <div className="flex items-center gap-1 border-b px-3 py-2">
        <span className="mr-auto font-medium">{t("usage.title")}</span>
        <Segmented
          value={display}
          onPick={(value) => void patch({ percentage_display: value })}
          options={[
            { value: "used", label: t("usage.display.used") },
            { value: "remaining", label: t("usage.display.remaining") },
          ]}
          testId="acp-usage-display"
        />
        <Segmented
          value={mode}
          onPick={(value) => void patch({ status_bar_mode: value })}
          options={[
            { value: "compact", label: t("usage.mode.compact") },
            { value: "verbose", label: t("usage.mode.verbose") },
          ]}
          testId="acp-usage-mode"
        />
        <Button
          variant="ghost"
          size="icon-sm"
          className="shrink-0"
          disabled={busy || usage?.refreshing === true}
          onClick={() => void refresh()}
          aria-label={t("usage.refresh")}
          title={t("usage.refresh")}
          data-testid="acp-usage-refresh"
        >
          {usage?.refreshing ? (
            <Loader2 className="animate-spin" />
          ) : (
            <RefreshCw />
          )}
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          className="shrink-0"
          onClick={onOpenSettings}
          aria-label={t("usage.configure")}
          title={t("usage.configure")}
          data-testid="acp-usage-configure"
        >
          <Settings2 />
        </Button>
      </div>
      {notice ? (
        <p
          role="alert"
          className="px-3 text-[11px] text-destructive"
          data-testid="acp-usage-notice"
        >
          {notice}
        </p>
      ) : null}
      <OverviewView usage={usage} display={display} onRefresh={refresh} onPatch={patch} />
    </div>
  );
}

function Segmented<T extends string>({
  value,
  onPick,
  options,
  testId,
}: {
  value: T;
  options: { value: T; label: string }[];
  onPick: (value: T) => void;
  testId: string;
}) {
  return (
    <div
      className="inline-flex h-6 items-center rounded-md bg-muted p-0.5 text-[11px]"
      data-testid={testId}
    >
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          className={cn(
            "h-5 rounded px-1.5 outline-hidden hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring",
            option.value === value
              ? "bg-background font-medium text-foreground shadow-sm"
              : "text-muted-foreground",
          )}
          aria-pressed={option.value === value}
          onClick={() => onPick(option.value)}
          data-testid={`${testId}-${option.value}`}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

function OverviewView({
  usage,
  display,
  onRefresh,
  onPatch,
}: {
  usage: AccountUsageState | null;
  display: UsagePercentageDisplay;
  onRefresh: (provider?: UsageProviderId) => Promise<void>;
  onPatch: (changes: Parameters<typeof updateAcpUsagePreferences>[0]) => Promise<void>;
}) {
  const { t } = useTranslation("acp");
  const active = useMemo(
    () =>
      USAGE_PROVIDERS.filter((id) => {
        const snapshot = usage?.providers[id];
        return (
          !!usage &&
          usageTracked(usage, id) &&
          !!snapshot &&
          snapshot.status !== "unavailable" &&
          snapshot.status !== "idle"
        );
      }),
    [usage],
  );
  const away = useMemo(
    () =>
      USAGE_PROVIDERS.filter((id) => {
        const snapshot = usage?.providers[id];
        return !!usage && usageTracked(usage, id) && snapshot?.status === "unavailable";
      }),
    [usage],
  );

  return (
    <div className="flex max-h-[60vh] flex-col overflow-y-auto px-3 pb-2.5" data-testid="acp-usage-overview">
      {active.length ? (
        <div className="divide-y divide-border/40">
          {active.map((id) => (
            <ProviderCard
              key={id}
              usage={usage!}
              provider={id}
              display={display}
              onRefresh={onRefresh}
              onPatch={onPatch}
            />
          ))}
        </div>
      ) : null}
      {away.length ? (
        <details className="border-t border-border/40 pt-2" data-testid="acp-usage-away">
          <summary className="cursor-pointer select-none text-[11px] text-muted-foreground">
            {t("usage.away", { count: away.length })}
          </summary>
          <ul className="mt-1.5 flex flex-col gap-1.5">
            {away.map((id) => (
              <li key={id} className="flex items-start gap-2 text-[11px]">
                <AcpAgentIcon
                  preset={providerToIconPreset(id)}
                  name={t(providerUsageKey(id))}
                  variant="inline"
                  size={12}
                  dimmed
                />
                <span className="min-w-0 flex-1">
                  <span className="font-medium">{t(providerUsageKey(id))}</span>
                  <span className="text-muted-foreground"> — {usage?.providers[id]?.error}</span>
                </span>
              </li>
            ))}
          </ul>
          <p className="mt-1.5 text-[11px] text-muted-foreground">{t("usage.awayHint")}</p>
        </details>
      ) : null}
      {!active.length && !away.length ? (
        <p className="py-3 text-center text-[11px] text-muted-foreground" data-testid="acp-usage-none">
          {t("usage.none")}
        </p>
      ) : null}
      <p className="pt-2 text-[11px] text-muted-foreground">
        {t("usage.updatedAt", {
          value: usage?.last_full_refresh_at
            ? new Date(usage.last_full_refresh_at).toLocaleTimeString()
            : t("usage.never"),
        })}
      </p>
    </div>
  );
}

function ProviderCard({
  usage,
  provider,
  display,
  onRefresh,
  onPatch,
}: {
  usage: AccountUsageState;
  provider: UsageProviderId;
  display: UsagePercentageDisplay;
  onRefresh: (provider?: UsageProviderId) => Promise<void>;
  onPatch: (changes: Parameters<typeof updateAcpUsagePreferences>[0]) => Promise<void>;
}) {
  const { t } = useTranslation("acp");
  const snapshot = usage.providers[provider]!;
  const windowPreference = usage.preferences.status_bar_windows?.[provider];
  const windows = useMemo(
    () => sortUsageWindows(snapshot, windowPreference),
    [snapshot, windowPreference],
  );
  const pinned = usage.preferences.pinned_providers.includes(provider);
  const stale = snapshot.metadata?.stale === true;
  const toneOf = (used: number) => getUsageTone(used);

  const togglePin = () => {
    const next = pinned
      ? usage.preferences.pinned_providers.filter((id) => id !== provider)
      : [...usage.preferences.pinned_providers, provider];
    return onPatch({ pinned_providers: next });
  };

  return (
    <section
      className="flex flex-col gap-1 py-2.5 first:pt-1 last:pb-2"
      data-testid={`acp-usage-card-${provider}`}
      data-status={snapshot.status}
    >
      <header className="flex items-center gap-1.5">
        <AcpAgentIcon
          preset={providerToIconPreset(provider)}
          name={t(providerUsageKey(provider))}
          variant="inline"
          size={14}
        />
        <span className="truncate font-medium">{t(providerUsageKey(provider))}</span>
        {snapshot.plan_type ? (
          <span className="shrink-0 rounded bg-muted px-1 py-px text-[10px] text-muted-foreground">
            {snapshot.plan_type}
          </span>
        ) : null}
        {snapshot.metadata?.account_label ? (
          <span className="truncate text-[11px] text-muted-foreground">
            {snapshot.metadata.account_label}
          </span>
        ) : null}
        <Button
          variant="ghost"
          size="icon-sm"
          className="ml-auto shrink-0"
          aria-pressed={pinned}
          aria-label={pinned ? t("usage.unpin") : t("usage.pin")}
          title={pinned ? t("usage.unpin") : t("usage.pin")}
          onClick={() => void togglePin()}
          data-testid={`acp-usage-pin-${provider}`}
        >
          {pinned ? <PinOff /> : <Pin />}
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          className="shrink-0"
          aria-label={t("usage.refreshOne", { provider: t(providerUsageKey(provider)) })}
          title={t("usage.refresh")}
          onClick={() => void onRefresh(provider)}
          data-testid={`acp-usage-refresh-${provider}`}
        >
          <RefreshCw />
        </Button>
      </header>

      {windows.map(({ label, window, picked }) => {
        const used = window.used_percent;
        const shown = getDisplayedUsagePercentage(used, display);
        const tone = toneOf(used);
        const countdown = formatResetCountdown(window.resets_at) ?? window.reset_description;
        const name = windowLabel(label);
        return (
          <button
            key={label}
            type="button"
            className={cn(
              "group -mx-1.5 flex w-[calc(100%+0.75rem)] cursor-pointer items-center gap-2 rounded-md border-0 px-1.5 py-1 text-left outline-hidden transition-colors hover:bg-muted/80 focus-visible:ring-1 focus-visible:ring-ring",
              picked && "bg-muted/50",
            )}
            title={t("usage.showWindow", { window: name })}
            aria-label={t("usage.showWindow", { window: name })}
            aria-pressed={picked}
            onClick={() =>
              void onPatch({
                status_bar_windows: {
                  [provider]: windowPreferenceFor(snapshot, picked ? undefined : label),
                },
              })
            }
            data-testid={`acp-usage-window-${provider}-${label}`}
          >
            <span
              className={cn(
                "w-24 shrink-0 truncate text-[11px] transition-colors group-hover:text-foreground",
                picked ? "font-semibold text-foreground" : "text-muted-foreground",
              )}
            >
              {name}
            </span>
            <span className="h-1.5 flex-1 overflow-hidden rounded-full bg-muted">
              <span
                className={cn("block h-full rounded-full", USAGE_TONE_CLASS[tone])}
                style={{ width: `${Math.min(100, Math.max(0, display === "used" ? used : 100 - used))}%` }}
              />
            </span>
            <span className={cn("w-9 shrink-0 text-right font-medium tabular-nums", USAGE_TONE_TEXT_CLASS[tone])}>
              {shown}%
            </span>
            <span className="relative h-3.5 w-14 shrink-0 text-right text-[10px] text-muted-foreground">
              <span className="absolute inset-0 truncate transition-opacity group-hover:opacity-0">
                {countdown ?? ""}
              </span>
              {/* Hover feedback: what clicking this row does. */}
              <span
                aria-hidden
                className={cn(
                  "absolute inset-0 truncate font-medium text-foreground opacity-0 transition-opacity group-hover:opacity-100",
                  picked && "text-primary",
                )}
              >
                {picked ? t("usage.shownInStatusBar") : t("usage.showInStatusBar")}
              </span>
            </span>
          </button>
        );
      })}

      {snapshot.extra_usage?.spend_limit && snapshot.extra_usage.spent != null ? (
        <div className="flex items-center gap-2 text-[11px]" data-testid={`acp-usage-extra-${provider}`}>
          <span className="w-20 shrink-0 truncate text-muted-foreground">{t("usage.extraUsage")}</span>
          <span className="flex-1 text-muted-foreground">
            {formatMoney(snapshot.extra_usage.currency_code, snapshot.extra_usage.spent)}
            {" / "}
            {formatMoney(snapshot.extra_usage.currency_code, snapshot.extra_usage.spend_limit)}
          </span>
        </div>
      ) : null}
      {snapshot.prepaid_balance?.entries.length ? (
        <div className="flex items-start gap-2 text-[11px]" data-testid={`acp-usage-balance-${provider}`}>
          <span className="w-20 shrink-0 truncate text-muted-foreground">{t("usage.balance")}</span>
          <span className="flex flex-1 flex-col tabular-nums">
            {formatPrepaidBalanceLines(snapshot.prepaid_balance).map((line) => (
              <span key={line}>{line}</span>
            ))}
          </span>
        </div>
      ) : null}

      {snapshot.status === "error" && snapshot.error ? (
        <p
          className="flex items-start gap-1 text-[11px] text-amber-600 dark:text-amber-400"
          data-testid={`acp-usage-error-${provider}`}
        >
          <AlertTriangle className="mt-px size-3 shrink-0" />
          <span>
            {stale ? t("usage.stale", { error: snapshot.error }) : snapshot.error}
          </span>
        </p>
      ) : null}
    </section>
  );
}
