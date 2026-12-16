import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, ExternalLink } from "lucide-react";
import { toast } from "sonner";
import { gatewayRequest } from "@/gateway";
import type { GeminiAuthUrlResponse, GeminiOAuthCapabilities } from "@/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

type GeminiOAuthType = "google_one" | "code_assist" | "ai_studio" | "antigravity";

const TIER_OPTIONS: Record<GeminiOAuthType, Array<{ value: string; labelKey: string }>> = {
  google_one: [
    { value: "google_one_free", labelKey: "config.gemini.tiers.googleOneFree" },
    { value: "google_ai_pro", labelKey: "config.gemini.tiers.googleAiPro" },
    { value: "google_ai_ultra", labelKey: "config.gemini.tiers.googleAiUltra" },
  ],
  antigravity: [
    { value: "google_one_free", labelKey: "config.gemini.tiers.googleOneFree" },
    { value: "google_ai_pro", labelKey: "config.gemini.tiers.googleAiPro" },
    { value: "google_ai_ultra", labelKey: "config.gemini.tiers.googleAiUltra" },
  ],
  code_assist: [
    { value: "gcp_standard", labelKey: "config.gemini.tiers.gcpStandard" },
    { value: "gcp_enterprise", labelKey: "config.gemini.tiers.gcpEnterprise" },
  ],
  ai_studio: [
    { value: "aistudio_free", labelKey: "config.gemini.tiers.aiStudioFree" },
    { value: "aistudio_paid", labelKey: "config.gemini.tiers.aiStudioPaid" },
  ],
};

function parseCallbackInput(raw: string): { code: string; state: string | null } {
  const trimmed = raw.trim();
  if (!trimmed) return { code: "", state: null };
  try {
    const parsed = new URL(trimmed);
    const code = parsed.searchParams.get("code");
    const state = parsed.searchParams.get("state");
    if (code) return { code, state };
  } catch {
    if (trimmed.includes("code=")) {
      const query = trimmed.includes("?") ? trimmed.slice(trimmed.indexOf("?") + 1) : trimmed;
      const params = new URLSearchParams(query);
      const code = params.get("code");
      const state = params.get("state");
      if (code) return { code, state };
    }
  }
  return { code: trimmed, state: null };
}

export function GeminiOAuthPanel({
  initialOAuthType = "google_one",
  initialProjectId = "",
  onCompleted,
  onCancel,
}: {
  initialOAuthType?: string | null;
  initialProjectId?: string | null;
  onCompleted: () => Promise<void>;
  onCancel: () => void;
}) {
  const { t } = useTranslation("system");
  const normalizedInitial: GeminiOAuthType =
    initialOAuthType === "code_assist" ||
    initialOAuthType === "ai_studio" ||
    initialOAuthType === "antigravity"
      ? initialOAuthType
      : "google_one";

  const [oauthType, setOAuthType] = useState<GeminiOAuthType>(normalizedInitial);
  const [tierId, setTierId] = useState<string>(TIER_OPTIONS[normalizedInitial][0].value);
  const [projectId, setProjectId] = useState(initialProjectId ?? "");
  const [capabilities, setCapabilities] = useState<GeminiOAuthCapabilities | null>(null);
  const [authSession, setAuthSession] = useState<GeminiAuthUrlResponse | null>(null);
  const [callbackInput, setCallbackInput] = useState("");
  const [copied, setCopied] = useState(false);
  const [generating, setGenerating] = useState(false);
  const [exchanging, setExchanging] = useState(false);

  useEffect(() => {
    let active = true;
    void gatewayRequest("GET", "/model-config/gemini/oauth/capabilities")
      .then((res) => {
        if (active) setCapabilities(res as GeminiOAuthCapabilities);
      })
      .catch(() => {
        // Non-fatal: defaults to disabling AI Studio custom OAuth until known.
      });
    return () => {
      active = false;
    };
  }, []);

  const selectOAuthType = (next: GeminiOAuthType) => {
    setOAuthType(next);
    setTierId(TIER_OPTIONS[next][0].value);
    setAuthSession(null);
    setCallbackInput("");
  };

  const generateUrl = async () => {
    setGenerating(true);
    try {
      const response = (await gatewayRequest("POST", "/model-config/gemini/oauth/auth-url", {
        oauth_type: oauthType,
        project_id: oauthType === "code_assist" && projectId.trim() ? projectId.trim() : null,
        tier_id: tierId,
      })) as GeminiAuthUrlResponse;
      setAuthSession(response);
      toast.info(t("config.gemini.urlGenerated"));
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setGenerating(false);
    }
  };

  const copyAuthUrl = async () => {
    if (!authSession) return;
    try {
      await navigator.clipboard.writeText(authSession.auth_url);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      toast.error(t("config.gemini.copyFailed"));
    }
  };

  const exchangeCode = async () => {
    if (!authSession) return;
    const { code, state } = parseCallbackInput(callbackInput);
    if (!code) {
      toast.error(t("config.gemini.codeRequired"));
      return;
    }
    setExchanging(true);
    try {
      await gatewayRequest("POST", "/model-config/gemini/oauth/exchange-code", {
        session_id: authSession.session_id,
        code,
        state: state ?? authSession.state,
        oauth_type: oauthType,
        tier_id: tierId,
        project_id: oauthType === "code_assist" && projectId.trim() ? projectId.trim() : null,
      });
      await onCompleted();
      toast.success(t("config.gemini.loginSucceeded"));
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setExchanging(false);
    }
  };

  const aiStudioEnabled = capabilities?.ai_studio_oauth_enabled ?? false;
  const parsedPreview = parseCallbackInput(callbackInput);

  return (
    <div className="grid gap-3 rounded-md border bg-muted/20 p-3">
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-sm font-medium">{t("config.gemini.panelTitle")}</h4>
        <Button type="button" size="xs" variant="ghost" onClick={onCancel}>
          {t("config.cancel")}
        </Button>
      </div>

      <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
        {(["google_one", "code_assist", "ai_studio", "antigravity"] as const).map((mode) => {
          const disabled = mode === "ai_studio" && !aiStudioEnabled;
          const active = oauthType === mode;
          return (
            <button
              key={mode}
              type="button"
              disabled={disabled}
              onClick={() => selectOAuthType(mode)}
              className={[
                "flex flex-col items-start gap-1 rounded-md border p-2.5 text-left text-xs transition-colors",
                active ? "border-primary bg-primary/5" : "border-border bg-background hover:bg-accent/50",
                disabled ? "cursor-not-allowed opacity-60" : "",
              ].join(" ")}
            >
              <div className="flex w-full items-center justify-between gap-1">
                <span className="font-medium text-foreground">
                  {t(`config.gemini.types.${mode}.label`)}
                </span>
                {disabled && <Badge variant="secondary">{t("config.gemini.notConfigured")}</Badge>}
              </div>
              <span className="text-muted-foreground">
                {t(`config.gemini.types.${mode}.hint`)}
              </span>
            </button>
          );
        })}
      </div>

      {!aiStudioEnabled && (
        <p className="text-xs text-muted-foreground">
          {t("config.gemini.aiStudioEnvHint", {
            redirectUri: capabilities?.required_redirect_uris?.[0] ?? "http://localhost:1455/auth/callback",
          })}
        </p>
      )}

      <div className="grid gap-3 sm:grid-cols-2">
        <div className="grid gap-1.5">
          <span className="text-xs text-muted-foreground">{t("config.gemini.tierLabel")}</span>
          <Select
            value={tierId}
            onValueChange={(value) => {
              if (value) setTierId(value);
            }}
          >
            <SelectTrigger aria-label={t("config.gemini.tierLabel")} className="w-full">
              <SelectValue>
                {() => {
                  const found = TIER_OPTIONS[oauthType].find((opt) => opt.value === tierId);
                  return found ? t(found.labelKey) : tierId;
                }}
              </SelectValue>
            </SelectTrigger>
            <SelectContent align="start" alignItemWithTrigger={false}>
              {TIER_OPTIONS[oauthType].map((opt) => (
                <SelectItem key={opt.value} value={opt.value}>
                  {t(opt.labelKey)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>

        {oauthType === "code_assist" && (
          <label className="grid gap-1.5">
            <span className="text-xs text-muted-foreground">{t("config.gemini.projectIdLabel")}</span>
            <Input
              value={projectId}
              placeholder="my-gcp-project"
              onChange={(event) => setProjectId(event.target.value)}
            />
          </label>
        )}
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" size="sm" disabled={generating} onClick={() => void generateUrl()}>
          {generating
            ? t("config.gemini.generating")
            : authSession
              ? t("config.gemini.regenerateUrl")
              : t("config.gemini.generateUrl")}
        </Button>
        {authSession && (
          <>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => window.open(authSession.auth_url, "_blank", "noopener")}
            >
              <ExternalLink className="size-3.5" /> {t("config.gemini.openBrowser")}
            </Button>
            <Button type="button" size="sm" variant="outline" onClick={() => void copyAuthUrl()}>
              {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}{" "}
              {copied ? t("config.gemini.copied") : t("config.gemini.copyUrl")}
            </Button>
          </>
        )}
      </div>

      {authSession && (
        <div className="grid gap-2.5 border-t pt-3">
          <label className="grid gap-1">
            <span className="text-xs text-muted-foreground">{t("config.gemini.authUrlLabel")}</span>
            <Input readOnly value={authSession.auth_url} className="font-mono text-xs" />
          </label>
          <label className="grid gap-1">
            <span className="text-xs text-muted-foreground">{t("config.gemini.callbackInputLabel")}</span>
            <textarea
              rows={2}
              value={callbackInput}
              placeholder={t("config.gemini.callbackInputPlaceholder")}
              onChange={(event) => setCallbackInput(event.target.value)}
              className="w-full rounded-md border border-input bg-background px-2 py-1.5 font-mono text-xs"
            />
          </label>
          {parsedPreview.code && parsedPreview.state && (
            <p className="text-xs text-muted-foreground">
              {t("config.gemini.parsedCallbackHint")}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Button
              type="button"
              size="sm"
              disabled={exchanging || !callbackInput.trim()}
              onClick={() => void exchangeCode()}
            >
              {exchanging ? t("config.gemini.exchanging") : t("config.gemini.completeLogin")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
