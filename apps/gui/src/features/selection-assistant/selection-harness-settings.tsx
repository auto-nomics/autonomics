import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { RefreshCw } from "lucide-react";
import type { ModelRow } from "@/types";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { discoverAcpModels, ensureAcpLoaded, useAcpState, type HarnessConfig, type SelectionIntent } from "@/features/acp";

const READ_TOOLS_KEY = "autonomics.selection-harness.rewrite.read-tools";
const REWRITE_BACKEND_KEY = "autonomics.selection-rewrite.backend";
const REWRITE_MODEL_KEY = "autonomics.selection-rewrite.text-model";
const CHANGE_EVENT = "autonomics:selection-harness";

function harnessKey(intent: SelectionIntent) {
  return "autonomics.selection-harness." + intent;
}

function modelKey(intent: SelectionIntent, harnessId: string) {
  return harnessKey(intent) + ".model." + harnessId;
}

function subscribe(listener: () => void) {
  window.addEventListener(CHANGE_EVENT, listener);
  window.addEventListener("storage", listener);
  return () => {
    window.removeEventListener(CHANGE_EVENT, listener);
    window.removeEventListener("storage", listener);
  };
}

function usePreference(key: string) {
  return useSyncExternalStore(subscribe, () => localStorage.getItem(key) ?? "");
}

function setPreference(key: string, value: string | null) {
  if (value) localStorage.setItem(key, value);
  else localStorage.removeItem(key);
  window.dispatchEvent(new Event(CHANGE_EVENT));
}

export function useRewriteReadTools() {
  return usePreference(READ_TOOLS_KEY) === "1";
}

export function useTextRewrite() {
  const enabled = usePreference(REWRITE_BACKEND_KEY) === "text";
  const value = usePreference(REWRITE_MODEL_KEY);
  let model: { provider: string; model: string } | undefined;
  try {
    const pair: unknown = JSON.parse(value);
    if (Array.isArray(pair) && typeof pair[0] === "string" && typeof pair[1] === "string" && pair[0] && pair[1]) {
      model = { provider: pair[0], model: pair[1] };
    }
  } catch {
    // Missing or stale local preference: prompt for a model.
  }
  return { enabled, model, value };
}

function useEligibleHarnesses(intent: SelectionIntent) {
  const { harnesses } = useAcpState();
  return harnesses.filter(item => item.enabled && (intent === "ask" || (item.preset === "claude-code" || item.preset === "pi")));
}

function selectedHarness(eligible: HarnessConfig[], preferred: string) {
  return preferred ? eligible.find(item => item.id === preferred) : eligible.length === 1 ? eligible[0] : undefined;
}

export function useSelectionExecution(intent: SelectionIntent) {
  const eligible = useEligibleHarnesses(intent);
  const preferred = usePreference(harnessKey(intent));
  const harness = selectedHarness(eligible, preferred);
  const model = usePreference(modelKey(intent, harness?.id ?? ""));
  return { harness, model };
}

function ModelSetting({ intent, harnessId }: { intent: SelectionIntent; harnessId: string }) {
  const { t } = useTranslation("context");
  const preferenceKey = modelKey(intent, harnessId);
  const model = usePreference(preferenceKey);
  const [catalog, setCatalog] = useState<Awaited<ReturnType<typeof discoverAcpModels>>>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);
  const label = t(intent === "ask" ? "assistant.askModel" : "assistant.rewriteModel");

  async function loadModels() {
    if (pending.current) return;
    pending.current = true;
    setLoading(true);
    setError("");
    try {
      setCatalog(await discoverAcpModels(harnessId, intent, t("assistant.modelDiscovery")));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      pending.current = false;
      setLoading(false);
    }
  }

  const choices = catalog ?? [];
  return <div className="space-y-1">
    <div className="flex flex-wrap items-center justify-end gap-2 text-xs">
      <span>{label}</span>
      <Select value={model} onValueChange={value => setPreference(preferenceKey, value)}
        onOpenChange={open => { if (open && catalog === undefined) void loadModels(); }}>
        <SelectTrigger aria-label={label} className="w-44 text-xs">
          <SelectValue>{() => model ? choices.find(choice => choice.value === model)?.name ?? model : t("assistant.defaultModel")}</SelectValue>
        </SelectTrigger>
        <SelectContent align="end" alignItemWithTrigger={false}>
          <SelectItem value="">{t("assistant.defaultModel")}</SelectItem>
          {model && !choices.some(choice => choice.value === model) && <SelectItem value={model} disabled>{model}</SelectItem>}
          {choices.map(choice => <SelectItem key={choice.value} value={choice.value}>{choice.name}</SelectItem>)}
          {loading && <div role="status" className="px-2 py-1.5 text-xs">{t("assistant.loadingModels")}</div>}
          {!loading && catalog?.length === 0 && <div className="px-2 py-1.5 text-xs">{t("assistant.noModels")}</div>}
        </SelectContent>
      </Select>
      <Button size="icon-xs" variant="ghost" aria-label={t("assistant.refreshModels")} disabled={loading} onClick={() => void loadModels()}>
        <RefreshCw />
      </Button>
    </div>
    {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
  </div>;
}

function HarnessSetting({ intent }: { intent: SelectionIntent }) {
  const { t } = useTranslation("context");
  const preferenceKey = harnessKey(intent);
  const preferred = usePreference(preferenceKey);
  const eligible = useEligibleHarnesses(intent);
  const harness = selectedHarness(eligible, preferred);
  const unavailable = preferred && !harness;
  const label = t(intent === "ask" ? "assistant.askHarness" : "assistant.rewriteHarness");
  return <div className="space-y-1.5">
    <div className="flex flex-wrap items-center justify-end gap-2 pr-8 text-xs">
      <span>{label}</span>
      <Select value={preferred} onValueChange={value => setPreference(preferenceKey, value)}>
        <SelectTrigger aria-label={label} className="w-44 text-xs">
          <SelectValue>{() => unavailable ? t("assistant.unavailableHarness") : eligible.find(item => item.id === preferred)?.name ?? t("assistant.autoHarness")}</SelectValue>
        </SelectTrigger>
        <SelectContent align="end" alignItemWithTrigger={false}>
          <SelectItem value="">{t("assistant.autoHarness")}</SelectItem>
          {unavailable && <SelectItem value={preferred} disabled>{t("assistant.unavailableHarness")}</SelectItem>}
          {eligible.map(item => <SelectItem key={item.id} value={item.id}>{item.name}</SelectItem>)}
        </SelectContent>
      </Select>
    </div>
    {harness && <ModelSetting key={harness.id} intent={intent} harnessId={harness.id} />}
  </div>;
}

export function SelectionHarnessSettings({ models }: { models: readonly ModelRow[] }) {
  const { t } = useTranslation("context");
  const readTools = useRewriteReadTools();
  const textRewrite = useTextRewrite();
  useEffect(() => ensureAcpLoaded(), []);
  const options = models.map(item => ({
    value: JSON.stringify([item.provider_name, item.model_name]),
    label: item.provider_name + " · " + item.model_name,
  }));
  const configured = options.find(item => item.value === textRewrite.value);
  return <div className="space-y-3">
    <HarnessSetting intent="ask" />
    <div className="flex flex-wrap items-center justify-end gap-2 pr-8 text-xs">
      <span>{t("assistant.rewriteBackend")}</span>
      <Select value={textRewrite.enabled ? "text" : "acp"}
        onValueChange={value => setPreference(REWRITE_BACKEND_KEY, value === "text" ? value : null)}>
        <SelectTrigger aria-label={t("assistant.rewriteBackend")} className="w-44 text-xs"><SelectValue /></SelectTrigger>
        <SelectContent align="end" alignItemWithTrigger={false}>
          <SelectItem value="acp">{t("assistant.rewriteViaAcp")}</SelectItem>
          <SelectItem value="text">{t("assistant.rewriteViaText")}</SelectItem>
        </SelectContent>
      </Select>
    </div>
    {textRewrite.enabled ? <div className="space-y-1 pr-8">
      <div className="flex flex-wrap items-center justify-end gap-2 text-xs">
        <span>{t("assistant.rewriteTextModel")}</span>
        <Select value={configured?.value ?? ""} onValueChange={value => setPreference(REWRITE_MODEL_KEY, value)}>
          <SelectTrigger aria-label={t("assistant.rewriteTextModel")} className="w-44 text-xs">
            <SelectValue>{() => configured?.label ?? t("assistant.chooseTextModel")}</SelectValue>
          </SelectTrigger>
          <SelectContent align="end" alignItemWithTrigger={false}>
            <SelectItem value="">{t("assistant.chooseTextModel")}</SelectItem>
            {options.map(item => <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>)}
          </SelectContent>
        </Select>
      </div>
      <p className="text-right text-xs text-muted-foreground">{t("assistant.rewriteTextHint")}</p>
    </div> : <>
      <HarnessSetting intent="rewrite" />
      <div className="flex items-center justify-end gap-2 text-xs">
        <div className="space-y-1">
          <div>{t("assistant.rewriteReadTools")}</div>
          <p className="text-muted-foreground">{t("assistant.rewriteReadToolsHint")}</p>
        </div>
        <Switch aria-label={t("assistant.rewriteReadTools")} checked={readTools}
          onCheckedChange={checked => setPreference(READ_TOOLS_KEY, checked ? "1" : null)} />
      </div>
    </>}
  </div>;
}
