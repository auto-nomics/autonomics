import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Pin, PinOff, Trash2 } from "lucide-react";
import { cn } from "cn";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { AcpAgentIcon } from "./acp-agent-icon";
import {
  clearAcpUsageCredential,
  saveAcpUsageCredential,
} from "./acp-api";
import {
  ensureAcpAccountUsageLoaded,
  patchAcpAccountUsagePreferences,
  setAcpAccountUsage,
  useAcpState,
} from "./acp-store";
import { providerToIconPreset, providerUsageKey, usageTracked } from "./acp-usage-format";
import {
  USAGE_PROVIDERS,
  type AccountUsageState,
  type UpdateUsagePreferencesRequest,
  type UsageProviderId,
} from "./acp-types";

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

/**
 * Account usage tracking preferences in the unified Settings window: which
 * accounts are tracked and pinned, what the status bar shows, how often it
 * refreshes, the Gemini CLI OAuth switch, and optional credentials.
 */

export function AcpUsageSettings() {
  const { t } = useTranslation("acp");
  const state = useAcpState();
  const usage = state.accountUsage;
  const [notice, setNotice] = useState<string | null>(null);
  const prefs = usage?.preferences;

  useEffect(() => {
    ensureAcpAccountUsageLoaded();
  }, []);

  const onPatch = async (changes: UpdateUsagePreferencesRequest) => {
    setNotice(null);
    try {
      await patchAcpAccountUsagePreferences(changes);
    } catch (error) {
      setNotice(error instanceof Error ? error.message : String(error));
    }
  };
  const toggle = (id: UsageProviderId, value: boolean) =>
    onPatch({ enabled_providers: { [id]: value } });
  const togglePin = (id: UsageProviderId) => {
    const current = prefs?.pinned_providers ?? [];
    return onPatch({
      pinned_providers: current.includes(id) ? current.filter((p) => p !== id) : [...current, id],
    });
  };

  return (
    <div className="flex flex-col gap-4" data-testid="acp-usage-configure-view">
      {notice ? (
        <p role="alert" className="text-[12px] text-destructive" data-testid="acp-usage-settings-notice">
          {notice}
        </p>
      ) : null}
      <section className="flex flex-col gap-1">
        <h4 className="text-[13px] font-medium">{t("usage.configure.providers")}</h4>
        <ul className="flex flex-col">
          {USAGE_PROVIDERS.map((id) => {
            const pinned = prefs?.pinned_providers.includes(id) ?? false;
            return (
              <li key={id} className="flex h-7 items-center gap-2" data-testid={`acp-usage-config-${id}`}>
                <AcpAgentIcon
                  preset={providerToIconPreset(id)}
                  name={t(providerUsageKey(id))}
                  variant="inline"
                  size={13}
                />
                <span className="flex-1 truncate">{t(providerUsageKey(id))}</span>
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
                  checked={usage ? usageTracked(usage, id) : true}
                  disabled={!usage}
                  onCheckedChange={(value) => void toggle(id, value === true)}
                  aria-label={t("usage.track", { provider: t(providerUsageKey(id)) })}
                  data-testid={`acp-usage-config-track-${id}`}
                />
              </li>
            );
          })}
        </ul>
      </section>

      <section className="flex items-center gap-2">
        <span id="acp-usage-poll-label" className="flex-1 text-[11px] text-muted-foreground">
          {t("usage.configure.poll")}
        </span>
        {(() => {
          const pollSeconds = prefs?.poll_interval_secs ?? 300;
          const pollOptions = [...POLL_CHOICES, pollSeconds]
            .filter((value, index, all) => all.indexOf(value) === index)
            .sort((a, b) => a - b);
          return (
            <Select
              value={String(pollSeconds)}
              disabled={!usage}
              onValueChange={(value) => {
                if (!value) return;
                const next = Number(value);
                if (Number.isFinite(next) && next !== pollSeconds) {
                  void onPatch({ poll_interval_secs: next });
                }
              }}
            >
              <SelectTrigger
                size="sm"
                aria-labelledby="acp-usage-poll-label"
                className="min-w-32 text-xs"
                data-testid="acp-usage-poll"
              >
                <SelectValue>
                  {() => t("usage.configure.pollMinutes", { value: Math.round(pollSeconds / 60) })}
                </SelectValue>
              </SelectTrigger>
              <SelectContent align="end" alignItemWithTrigger={false}>
                {pollOptions.map((seconds) => (
                  <SelectItem key={seconds} value={String(seconds)} className="text-xs">
                    {t("usage.configure.pollMinutes", { value: Math.round(seconds / 60) })}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          );
        })()}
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
        <h4 className="text-[13px] font-medium">{t("usage.configure.credentials")}</h4>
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
      { value: "cn-platform", label: "platform.minimax.cn" },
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
  onPatch: (changes: UpdateUsagePreferencesRequest) => Promise<void>;
}) {
  const { t } = useTranslation("acp");
  const fields = CREDENTIAL_FIELDS[provider];
  const saved = usage?.credentials?.[provider];
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [focusedField, setFocusedField] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const site = SITE_CHOICES[provider];
  const dirty = fields.some(({ field }) => (draft[field] ?? "").trim() !== "");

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
      setFocusedField(null);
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
      setFocusedField(null);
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
          name={t(providerUsageKey(provider))}
          variant="inline"
          size={13}
        />
        <span className="flex-1 font-medium">{t(providerUsageKey(provider))}</span>
        <span className="text-[11px] text-muted-foreground" data-testid={`acp-usage-credential-${provider}-status`}>
          {saved?.configured_in_vault
            ? t("usage.configure.savedFields", { fields: saved.saved_fields.join(", ") })
            : t("usage.configure.notSaved")}
        </span>
      </header>
      {site ? (
        <div className="flex items-center gap-2">
          <span
            id={`acp-usage-credential-${provider}-site-label`}
            className="flex-1 text-[11px] text-muted-foreground"
          >
            {t("usage.configure.site")}
          </span>
          {(() => {
            const siteValue = String(usage?.preferences[site.field] ?? site.choices[0].value);
            const siteLabel =
              site.choices.find((choice) => choice.value === siteValue)?.label ?? siteValue;
            return (
              <Select
                value={siteValue}
                disabled={!usage}
                onValueChange={(value) => {
                  if (value && value !== siteValue) {
                    void onPatch({ [site.field]: value } as UpdateUsagePreferencesRequest);
                  }
                }}
              >
                <SelectTrigger
                  size="sm"
                  aria-labelledby={`acp-usage-credential-${provider}-site-label`}
                  className="min-w-44 text-xs"
                  data-testid={`acp-usage-credential-${provider}-site`}
                >
                  <SelectValue>{() => siteLabel}</SelectValue>
                </SelectTrigger>
                <SelectContent align="end" alignItemWithTrigger={false}>
                  {site.choices.map((choice) => (
                    <SelectItem key={choice.value} value={choice.value} className="text-xs">
                      {choice.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            );
          })()}
        </div>
      ) : null}
      {fields.map(({ field, kind }) => {
        const isSaved = saved?.saved_fields.includes(field) ?? false;
        const maskedPreview = isSaved ? (saved?.masked_fields?.[field] ?? "••••••••••••") : undefined;
        const hasDraft = draft[field] !== undefined;
        const showingMask = !hasDraft && isSaved && focusedField !== field;
        return (
          <label key={field} className="flex items-center gap-2">
            <span className="w-24 shrink-0 text-[11px] text-muted-foreground">
              {t(`usage.configure.fields.${field}`)}
            </span>
            <Input
              type={showingMask ? "text" : kind === "password" ? "password" : "text"}
              autoComplete="off"
              spellCheck={false}
              className={cn(
                "h-6 flex-1 text-[11px]",
                showingMask && "font-mono text-muted-foreground",
              )}
              // Show the masked preview while untouched; on focus, clear it so a
              // new value can be typed or pasted immediately.
              placeholder={
                showingMask
                  ? undefined
                  : (maskedPreview ?? (kind === "text" ? t("usage.configure.enter") : undefined))
              }
              value={showingMask ? (maskedPreview ?? "") : (draft[field] ?? "")}
              onFocus={() => setFocusedField(field)}
              onBlur={() => {
                setFocusedField((prev) => (prev === field ? null : prev));
                setDraft((prev) => {
                  if (prev[field] === "") {
                    const { [field]: _ignored, ...rest } = prev;
                    return rest;
                  }
                  return prev;
                });
              }}
              onChange={(event) => setDraft((prev) => ({ ...prev, [field]: event.target.value }))}
              data-masked={showingMask ? "true" : undefined}
              data-testid={`acp-usage-credential-${provider}-${field}`}
            />
          </label>
        );
      })}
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
