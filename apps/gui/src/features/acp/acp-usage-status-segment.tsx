/**
 * External harness account usage in the status bar (Orca `StatusBar` usage
 * segment and `UsagePopover`): one chip per tracked account showing its
 * shortest quota window, opening a popover with every window, the reset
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
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import { AcpAgentIcon } from "./acp-agent-icon";
import {
  clearAcpUsageCredential,
  refreshAcpAccountUsage,
  saveAcpUsageCredential,
  updateAcpUsagePreferences,
} from "./acp-api";
import {
  ensureAcpAccountUsageLoaded,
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
  headlineUsagePercent,
  providerToIconPreset,
  usageHasData,
  usageWindows,
} from "./acp-usage-format";
import {
  USAGE_PROVIDERS,
  type AccountUsageState,
  type ProviderUsageSnapshot,
  type UsagePercentageDisplay,
  type UsageProviderId,
  type UpdateUsagePreferencesRequest,
} from "./acp-types";

/** How many accounts the status bar shows when none is pinned. */
const AUTO_CHIP_LIMIT = 3;

/** The credential fields each provider takes, and what they mean. */
const CREDENTIAL_FIELDS: Record<UsageProviderId, { field: string; kind: "password" | "text" }[]> = {
  claude: [],
  codex: [],
  gemini: [],
  antigravity: [],
  copilot: [],
  cursor: [],
  kimi: [],
  grok: [],
  muse: [],
  deepseek: [{ field: "api_key", kind: "password" }],
  minimax: [
    { field: "api_key", kind: "password" },
    { field: "cookie", kind: "password" },
    { field: "group_id", kind: "text" },
  ],
  "opencode-go": [
    { field: "api_key", kind: "password" },
    { field: "cookie", kind: "password" },
    { field: "workspace_id", kind: "text" },
  ],
  zcode: [{ field: "api_key", kind: "password" }],
};

const POLL_CHOICES = [60, 300, 900, 1800];

function providerKey(provider: UsageProviderId): string {
  return `usage.providers.${provider}`;
}

/** Whether tracking is on for a provider. Missing entries mean on. */
function tracked(state: AccountUsageState, provider: UsageProviderId): boolean {
  return state.preferences.enabled_providers?.[provider] !== false;
}

/** The accounts the status bar shows. */
function chipProviders(state: AccountUsageState | null): UsageProviderId[] {
  if (!state) return [];
  const pinned = state.preferences.pinned_providers.filter(
    (id) => tracked(state, id) && state.providers[id]?.status !== "idle",
  );
  if (pinned.length) return pinned.slice(0, AUTO_CHIP_LIMIT + 2);
  return USAGE_PROVIDERS.filter(
    (id) => tracked(state, id) && state.providers[id] && usageHasData(state.providers[id]!),
  ).slice(0, AUTO_CHIP_LIMIT);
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
): string | null {
  if (snapshot.prepaid_balance && headlineUsagePercent(snapshot) === null) {
    return formatPrepaidBalance(snapshot.prepaid_balance);
  }
  const windows = usageWindows(snapshot);
  if (!windows.length) return null;
  const shown = mode === "verbose" ? windows.slice(0, 2) : windows.slice(0, 1);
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
  const [view, setView] = useState<"overview" | "configure">("overview");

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
            const percent = headlineUsagePercent(snapshot);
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
                data-troubled={troubled ? "true" : undefined}
                title={`${t(providerKey(id))}${snapshot.error ? ` — ${snapshot.error}` : ""}`}
              >
                <AcpAgentIcon
                  preset={providerToIconPreset(id)}
                  name={t(providerKey(id))}
                  variant="inline"
                  size={12}
                />
                {chipText(snapshot, mode, display) ?? (shown !== null ? `${shown}%` : "—")}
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
          view={view}
          onViewChange={setView}
          onRefreshed={setAcpAccountUsage}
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
  view,
  onViewChange,
  onRefreshed,
}: {
  usage: AccountUsageState | null;
  view: "overview" | "configure";
  onViewChange: (view: "overview" | "configure") => void;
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
          variant={view === "configure" ? "secondary" : "ghost"}
          size="icon-sm"
          className="shrink-0"
          onClick={() => onViewChange(view === "configure" ? "overview" : "configure")}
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
      {view === "configure" ? (
        <ConfigureView usage={usage} onPatch={patch} />
      ) : (
        <OverviewView usage={usage} display={display} onRefresh={refresh} onPatch={patch} />
      )}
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
          tracked(usage, id) &&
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
        return !!usage && tracked(usage, id) && snapshot?.status === "unavailable";
      }),
    [usage],
  );

  return (
    <div className="flex max-h-[60vh] flex-col gap-2 overflow-y-auto px-3 pb-3" data-testid="acp-usage-overview">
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
      {away.length ? (
        <details className="rounded-md border border-border/60 px-2 py-1.5" data-testid="acp-usage-away">
          <summary className="cursor-pointer select-none text-[11px] text-muted-foreground">
            {t("usage.away", { count: away.length })}
          </summary>
          <ul className="mt-1.5 flex flex-col gap-1.5">
            {away.map((id) => (
              <li key={id} className="flex items-start gap-2 text-[11px]">
                <AcpAgentIcon
                  preset={providerToIconPreset(id)}
                  name={t(providerKey(id))}
                  variant="inline"
                  size={12}
                  dimmed
                />
                <span className="min-w-0 flex-1">
                  <span className="font-medium">{t(providerKey(id))}</span>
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
      <p className="text-[11px] text-muted-foreground">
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
  const windows = usageWindows(snapshot);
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
      className="flex flex-col gap-1.5 rounded-md border border-border/60 p-2"
      data-testid={`acp-usage-card-${provider}`}
      data-status={snapshot.status}
    >
      <header className="flex items-center gap-1.5">
        <AcpAgentIcon
          preset={providerToIconPreset(provider)}
          name={t(providerKey(provider))}
          variant="inline"
          size={14}
        />
        <span className="truncate font-medium">{t(providerKey(provider))}</span>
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
          aria-label={t("usage.refreshOne", { provider: t(providerKey(provider)) })}
          title={t("usage.refresh")}
          onClick={() => void onRefresh(provider)}
          data-testid={`acp-usage-refresh-${provider}`}
        >
          <RefreshCw />
        </Button>
      </header>

      {windows.map(({ label, window }) => {
        const used = window.used_percent;
        const shown = getDisplayedUsagePercentage(used, display);
        const tone = toneOf(used);
        const countdown = formatResetCountdown(window.resets_at) ?? window.reset_description;
        return (
          <div
            key={label}
            className="flex items-center gap-2"
            data-testid={`acp-usage-window-${provider}-${label}`}
          >
            <span className="w-20 shrink-0 truncate text-[11px] text-muted-foreground">
              {windowLabel(label)}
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
            <span className="w-14 shrink-0 text-right text-[10px] text-muted-foreground">
              {countdown ?? ""}
            </span>
          </div>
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

function ConfigureView({
  usage,
  onPatch,
}: {
  usage: AccountUsageState | null;
  onPatch: (changes: Parameters<typeof updateAcpUsagePreferences>[0]) => Promise<void>;
}) {
  const { t } = useTranslation("acp");
  const prefs = usage?.preferences;
  const toggle = (id: UsageProviderId, value: boolean) =>
    onPatch({ enabled_providers: { [id]: value } });
  const togglePin = (id: UsageProviderId) => {
    const current = prefs?.pinned_providers ?? [];
    return onPatch({
      pinned_providers: current.includes(id) ? current.filter((p) => p !== id) : [...current, id],
    });
  };

  return (
    <div className="flex max-h-[60vh] flex-col gap-3 overflow-y-auto px-3 pb-3" data-testid="acp-usage-configure-view">
      <section className="flex flex-col gap-1">
        <h4 className="text-[11px] font-medium text-muted-foreground">{t("usage.configure.providers")}</h4>
        <ul className="flex flex-col">
          {USAGE_PROVIDERS.map((id) => {
            const pinned = prefs?.pinned_providers.includes(id) ?? false;
            return (
              <li key={id} className="flex h-7 items-center gap-2" data-testid={`acp-usage-config-${id}`}>
                <AcpAgentIcon
                  preset={providerToIconPreset(id)}
                  name={t(providerKey(id))}
                  variant="inline"
                  size={13}
                />
                <span className="flex-1 truncate">{t(providerKey(id))}</span>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-pressed={pinned}
                  aria-label={pinned ? t("usage.unpin") : t("usage.pin")}
                  title={pinned ? t("usage.unpin") : t("usage.pin")}
                  onClick={() => void togglePin(id)}
                  data-testid={`acp-usage-config-pin-${id}`}
                >
                  {pinned ? <PinOff /> : <Pin />}
                </Button>
                <Switch
                  size="sm"
                  checked={usage ? tracked(usage, id) : true}
                  disabled={!usage}
                  onCheckedChange={(value) => void toggle(id, value === true)}
                  aria-label={t("usage.track", { provider: t(providerKey(id)) })}
                  data-testid={`acp-usage-config-track-${id}`}
                />
              </li>
            );
          })}
        </ul>
      </section>

      <section className="flex items-center gap-2">
        <label htmlFor="acp-usage-poll" className="flex-1 text-[11px] text-muted-foreground">
          {t("usage.configure.poll")}
        </label>
        <select
          id="acp-usage-poll"
          className="h-6 rounded-md border border-input bg-background px-1.5 text-[11px]"
          value={String(prefs?.poll_interval_secs ?? 300)}
          onChange={(event) => void onPatch({ poll_interval_secs: Number(event.target.value) })}
          data-testid="acp-usage-poll"
        >
          {[...POLL_CHOICES, prefs?.poll_interval_secs ?? 300]
            .filter((value, index, all) => all.indexOf(value) === index)
            .sort((a, b) => a - b)
            .map((seconds) => (
              <option key={seconds} value={seconds}>
                {t("usage.configure.pollMinutes", { value: Math.round(seconds / 60) })}
              </option>
            ))}
        </select>
      </section>

      <label className="flex items-start gap-2">
        <span className="flex-1">
          <span className="block text-[11px]">{t("usage.configure.geminiOauth")}</span>
          <span className="block text-[11px] text-muted-foreground">{t("usage.configure.geminiOauthHint")}</span>
        </span>
        <Switch
          size="sm"
          checked={prefs?.gemini_cli_oauth_enabled === true}
          disabled={!usage}
          onCheckedChange={(value) => void onPatch({ gemini_cli_oauth_enabled: value === true })}
          aria-label={t("usage.configure.geminiOauth")}
          data-testid="acp-usage-gemini-oauth"
        />
      </label>

      <section className="flex flex-col gap-2">
        <h4 className="text-[11px] font-medium text-muted-foreground">{t("usage.configure.credentials")}</h4>
        {USAGE_PROVIDERS.filter((id) => CREDENTIAL_FIELDS[id].length).map((id) => (
          <CredentialForm key={id} usage={usage} provider={id} onPatch={onPatch} />
        ))}
      </section>
    </div>
  );
}

const SITE_CHOICES: Partial<Record<UsageProviderId, { field: "minimax_endpoint_mode" | "zcode_site"; choices: { value: string; label: string }[] }>> = {
  minimax: {
    field: "minimax_endpoint_mode",
    choices: [
      { value: "overseas", label: "platform.minimax.io" },
      { value: "cn", label: "www.minimaxi.com" },
    ],
  },
  zcode: {
    field: "zcode_site",
    choices: [
      { value: "zai", label: "api.z.ai" },
      { value: "bigmodel", label: "open.bigmodel.cn" },
    ],
  },
};

function CredentialForm({
  usage,
  provider,
  onPatch,
}: {
  usage: AccountUsageState | null;
  provider: UsageProviderId;
  onPatch: (changes: Parameters<typeof updateAcpUsagePreferences>[0]) => Promise<void>;
}) {
  const { t } = useTranslation("acp");
  const fields = CREDENTIAL_FIELDS[provider];
  const saved = usage?.credentials?.[provider];
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const site = SITE_CHOICES[provider];
  const dirty = fields.some(({ field }) => (draft[field] ?? "") !== "");

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      const fieldsToSend: Record<string, string> = {};
      for (const { field } of fields) {
        const value = draft[field];
        if (value !== undefined) fieldsToSend[field] = value;
      }
      setAcpAccountUsage(await saveAcpUsageCredential(provider, fieldsToSend));
      setDraft({});
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const clear = async () => {
    setBusy(true);
    setError(null);
    try {
      setAcpAccountUsage(await clearAcpUsageCredential(provider));
      setDraft({});
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="flex flex-col gap-1.5 rounded-md border border-border/60 p-2"
      data-testid={`acp-usage-credential-${provider}`}
    >
      <header className="flex items-center gap-1.5">
        <AcpAgentIcon
          preset={providerToIconPreset(provider)}
          name={t(providerKey(provider))}
          variant="inline"
          size={13}
        />
        <span className="flex-1 font-medium">{t(providerKey(provider))}</span>
        <span className="text-[11px] text-muted-foreground" data-testid={`acp-usage-credential-${provider}-status`}>
          {saved?.configured_in_vault
            ? t("usage.configure.savedFields", { fields: saved.saved_fields.join(", ") })
            : t("usage.configure.notSaved")}
        </span>
      </header>
      {site ? (
        <label className="flex items-center gap-2">
          <span className="flex-1 text-[11px] text-muted-foreground">{t("usage.configure.site")}</span>
          <select
            className="h-6 rounded-md border border-input bg-background px-1.5 text-[11px]"
            value={String(usage?.preferences[site.field] ?? site.choices[0].value)}
            onChange={(event) =>
              void onPatch({ [site.field]: event.target.value } as UpdateUsagePreferencesRequest)
            }
            data-testid={`acp-usage-credential-${provider}-site`}
          >
            {site.choices.map((choice) => (
              <option key={choice.value} value={choice.value}>
                {choice.label}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      {fields.map(({ field, kind }) => (
        <label key={field} className="flex items-center gap-2">
          <span className="w-24 shrink-0 text-[11px] text-muted-foreground">
            {t(`usage.configure.fields.${field}`)}
          </span>
          <Input
            type={kind === "password" ? "password" : "text"}
            autoComplete="off"
            spellCheck={false}
            className="h-6 flex-1 text-[11px]"
            placeholder={
              saved?.saved_fields.includes(field) ? t("usage.configure.kept") : t("usage.configure.enter")
            }
            value={draft[field] ?? ""}
            onChange={(event) => setDraft((prev) => ({ ...prev, [field]: event.target.value }))}
            data-testid={`acp-usage-credential-${provider}-${field}`}
          />
        </label>
      ))}
      <div className="flex items-center gap-1.5">
        <Button size="sm" className="h-6 px-2 text-[11px]" disabled={busy || !dirty} onClick={() => void submit()} data-testid={`acp-usage-credential-${provider}-save`}>
          {t("usage.configure.save")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          className="h-6 px-2 text-[11px]"
          disabled={busy || !saved?.configured_in_vault}
          onClick={() => void clear()}
          data-testid={`acp-usage-credential-${provider}-clear`}
        >
          <Trash2 /> {t("usage.configure.clear")}
        </Button>
        {error ? (
          <span role="alert" className="text-[11px] text-destructive">
            {error}
          </span>
        ) : null}
      </div>
    </div>
  );
}
