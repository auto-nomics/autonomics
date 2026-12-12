import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { gatewayRequest } from "@/gateway";
import { Bot, ChevronDown, Cpu, RefreshCw, Settings2, X } from "lucide-react";
import type {
  AgentRuntimeConfigView,
  AgentRuntimeOverrides,
  CustomModelDraft,
  EmbeddingConfig,
  ModelRow,
  ProviderRow,
  StateSnapshot,
} from "@/types";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Separator } from "@/components/ui/separator";
import { Badge } from "@/components/ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { cn } from "@/lib/utils";
import { ComputeEditorView } from "@/features/hpc";
import { GeminiOAuthPanel } from "./gemini-oauth-panel";
import { GroupDraft, ModelGroupsEditor } from "./model-groups";
import { selectedGroup } from "./selection";

type Catalog = StateSnapshot["model_catalog"];
type DisplaySettings = StateSnapshot["display_settings"];
type Status = { kind: "ok" | "error"; text: string } | null;

/** Harness notices can trail the reply; keep the summary to its first line. */
function probeReply(reply: string | null) {
  return (reply ?? "").split("\n")[0].trimEnd();
}

/** `POST /model-config/providers/{name}/probe` — an ACP harness check. */
type AcpProbe = {
  ok: boolean;
  stage: string;
  command: string;
  protocol_version: number | null;
  models: { currentModelId?: string } | null;
  reply: string | null;
  stop_reason: string | null;
  error: string | null;
};

const inputClass = "h-8 w-full rounded-md border border-input bg-background px-2 text-sm";
const selectClass = `${inputClass} appearance-none`;

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="grid gap-1.5">
      <span className="text-xs text-muted-foreground">{label}</span>
      {children}
    </label>
  );
}

function Toggle({ checked, onChange, label }: { checked: boolean; onChange: (checked: boolean) => void; label: string }) {
  return (
    <label className="flex items-center gap-2 text-sm">
      <input
        type="checkbox"
        checked={checked}
        onChange={(event) => onChange(event.target.checked)}
        className="size-4 accent-[var(--primary)]"
      />
      {label}
    </label>
  );
}

function newModelDraft(provider: string): CustomModelDraft {
  return {
    provider_name: provider,
    original_model_name: null,
    model_name: "",
    context_length: "128000",
    max_output_tokens: "8192",
    vision_ability: false,
    supports_function_calling: true,
    supports_streaming: true,
    supports_thinking: false,
    thinking_enabled: false,
    input_token_price: "0",
    output_token_price: "0",
  };
}

function providerModels(catalog: Catalog, provider: string): ModelRow[] {
  return catalog.models.filter((model) => model.provider_name === provider);
}

function supportsRemoteCatalog(providerType: string) {
  return ["openai", "openrouter", "ollama"].includes(providerType);
}

export function ConfigView({ activeAgent, initialTab = "models" }: { activeAgent: string; initialTab?: string }) {
  const { t } = useTranslation("system");
  const [catalog, setCatalog] = useState<Catalog>({ providers: [], models: [], groups: [], active_model: null });
  const [groupDraft, setGroupDraft] = useState<GroupDraft | null>(null);
  const [display, setDisplay] = useState<DisplaySettings>({
    collapse_thinking: false,
    collapse_tool_calls: false,
    collapse_tool_results: false,
  });
  const [runtime, setRuntime] = useState<AgentRuntimeOverrides>({});
  const [effective, setEffective] = useState<AgentRuntimeConfigView["effective"] | null>(null);
  const [embedding, setEmbedding] = useState<EmbeddingConfig>({
    enabled: true,
    base_url: "http://127.0.0.1:11434",
    model: "qwen3-embedding:0.6b",
    batch_size: 32,
    timeout_secs: 30,
  });
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [credentialProvider, setCredentialProvider] = useState("");
  const [geminiOAuthOpen, setGeminiOAuthOpen] = useState(false);
  const [apiKey, setApiKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [modelForm, setModelForm] = useState<CustomModelDraft | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [catalogBusy, setCatalogBusy] = useState<string | null>(null);
  const [acpProbing, setAcpProbing] = useState<string | null>(null);
  const [acpProbes, setAcpProbes] = useState<Record<string, AcpProbe>>({});
  const [status, setStatus] = useState<Status>(null);
  const [runtimeSaving, setRuntimeSaving] = useState(false);
  const [embeddingSaving, setEmbeddingSaving] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const refreshCatalog = useCallback(async () => {
    const next = await gatewayRequest("GET", "/model-config") as Catalog;
    setCatalog(next);
    return next;
  }, []);

  const loadAll = useCallback(async (agent: string) => {
    setLoading(true);
    setError(null);
    try {
      const [catalogResponse, stateResponse, embeddingResponse] = await Promise.all([
        gatewayRequest("GET", "/model-config"),
        gatewayRequest("GET", "/state"),
        gatewayRequest("GET", "/embedding-config"),
      ]);
      setCatalog(catalogResponse);
      setDisplay(stateResponse.display_settings);
      setEmbedding(embeddingResponse);
      if (agent) {
        const runtimeResponse = await gatewayRequest("GET", `/agents/${agent}/config`) as AgentRuntimeConfigView;
        setRuntime(runtimeResponse.runtime);
        setEffective(runtimeResponse.effective);
      } else {
        setRuntime({});
        setEffective(null);
      }
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadAll(activeAgent);
  }, [activeAgent, loadAll]);

  const modelsFor = useMemo(() => (provider: string) => providerModels(catalog, provider), [catalog]);

  const saveProvider = async (providerName: string) => {
    const provider = catalog.providers.find((item) => item.name === providerName);
    if (!provider) return;
    setStatus({ kind: "ok", text: t("config.savingCredentials") });
    try {
      await gatewayRequest("PUT", "/model-config/provider", {
        name: providerName,
        provider_type: provider.provider_type,
        base_url: baseUrl,
        api_key: apiKey,
      });
      await refreshCatalog();
      setCredentialProvider("");
      setStatus({ kind: "ok", text: t("config.savedCredentials", { provider: providerName }) });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const addAcpProvider = async (name: "acp-deepseek" | "acp-claude-code") => {
    try {
      await gatewayRequest("PUT", "/model-config/provider", {
        name,
        provider_type: "acp",
        base_url: "",
        api_key: "",
      });
      await refreshCatalog();
      setExpanded((previous) => new Set(previous).add(name));
      setStatus({ kind: "ok", text: t("config.acpAdded", { provider: name }) });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  // Starts the provider's harness in the daemon and asks it for a one-word
  // reply, so a missing binary, a failed login and a dead harness each show
  // up as a different failed stage.
  const probeAcpProvider = async (providerName: string) => {
    setAcpProbing(providerName);
    setStatus({ kind: "ok", text: t("config.acpTesting", { provider: providerName }) });
    try {
      const probe = await gatewayRequest("POST", `/model-config/providers/${encodeURIComponent(providerName)}/probe`) as AcpProbe;
      setAcpProbes((current) => ({ ...current, [providerName]: probe }));
      const text = probe.ok
        ? t("config.acpTestOk", { provider: providerName, command: probe.command, reply: probeReply(probe.reply) })
        : t("config.acpTestFailed", {
            provider: providerName,
            stage: t(`config.acpStage.${probe.stage}`),
            error: probe.error ?? probe.stop_reason ?? "",
          });
      setStatus({ kind: probe.ok ? "ok" : "error", text });
    } catch (cause) {
      setAcpProbes((current) => {
        const { [providerName]: _dropped, ...rest } = current;
        return rest;
      });
      setStatus({ kind: "error", text: String(cause) });
    } finally {
      setAcpProbing(null);
    }
  };

  const saveModel = async () => {
    if (!modelForm) return;
    const modelName = modelForm.model_name.trim();
    const contextLength = Number(modelForm.context_length);
    const maxOutput = Number(modelForm.max_output_tokens);
    const inputPrice = Number(modelForm.input_token_price);
    const outputPrice = Number(modelForm.output_token_price);
    if (!modelName) return setStatus({ kind: "error", text: t("config.modelNameRequired") });
    if (!Number.isSafeInteger(contextLength) || contextLength <= 0) return setStatus({ kind: "error", text: t("config.contextLengthPositive") });
    if (!Number.isSafeInteger(maxOutput) || maxOutput <= 0) return setStatus({ kind: "error", text: t("config.maxOutputPositive") });
    if (![inputPrice, outputPrice].every((value) => Number.isFinite(value) && value >= 0)) {
      return setStatus({ kind: "error", text: t("config.pricesNonNegative") });
    }
    setStatus({ kind: "ok", text: t("config.savingModel") });
    try {
      await gatewayRequest("PUT", "/model-config/model", {
        provider_name: modelForm.provider_name,
        original_model_name: modelForm.original_model_name,
        model_name: modelName,
        context_length: contextLength,
        max_output_tokens: maxOutput,
        vision_ability: modelForm.vision_ability,
        supports_function_calling: modelForm.supports_function_calling,
        supports_streaming: modelForm.supports_streaming,
        supports_thinking: modelForm.supports_thinking,
        thinking_enabled: modelForm.thinking_enabled,
        input_token_price: inputPrice,
        output_token_price: outputPrice,
      });
      await refreshCatalog();
      setModelForm(null);
      setStatus({ kind: "ok", text: modelForm.original_model_name ? t("config.modelUpdated", { provider: modelForm.provider_name, model: modelName }) : t("config.modelAdded", { provider: modelForm.provider_name, model: modelName }) });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const deleteModel = async (providerName: string, modelName: string) => {
    const spec = `${providerName}:${modelName}`;
    if (confirmDelete !== spec) return setConfirmDelete(spec);
    try {
      await gatewayRequest(
        "DELETE",
        `/model-config/model?provider_name=${encodeURIComponent(providerName)}&model_name=${encodeURIComponent(modelName)}`,
      );
      await refreshCatalog();
      setConfirmDelete(null);
      setStatus({ kind: "ok", text: t("config.deletedModel", { spec }) });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  // `spec` is a model (`provider:model`) or a strategy group (`group:id`).
  const setActiveModel = async (spec: string) => {
    try {
      await gatewayRequest("PUT", "/model-config/active-model", { spec });
      await refreshCatalog();
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const fetchCatalog = async (provider: ProviderRow) => {
    setCatalogBusy(provider.name);
    setStatus({ kind: "ok", text: t("config.fetchingCatalog", { provider: provider.name }) });
    try {
      await gatewayRequest("POST", `/model-config/providers/${encodeURIComponent(provider.name)}/catalog`, {
        base_url: provider.base_url,
      });
      setStatus({ kind: "ok", text: t("config.fetchingCatalogDaemon", { provider: provider.name }) });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    } finally {
      setCatalogBusy(null);
    }
  };

  const saveRuntime = async () => {
    if (!activeAgent) return;
    setRuntimeSaving(true);
    try {
      const response = await gatewayRequest("PUT", `/agents/${activeAgent}/config`, { runtime }) as AgentRuntimeConfigView;
      setRuntime(response.runtime);
      setEffective(response.effective);
      setStatus({ kind: "ok", text: t("config.agentRuntimeSaved") });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    } finally {
      setRuntimeSaving(false);
    }
  };

  const saveDisplay = async (key: keyof DisplaySettings, value: boolean) => {
    const previous = display[key];
    setDisplay((current) => ({ ...current, [key]: value }));
    try {
      await gatewayRequest("PUT", "/settings", { key, value: value ? "1" : "0" });
    } catch (cause) {
      setDisplay((current) => ({ ...current, [key]: previous }));
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const saveEmbedding = async () => {
    setEmbeddingSaving(true);
    try {
      const response = await gatewayRequest("PUT", "/embedding-config", { config: embedding });
      setEmbedding(response.config ?? embedding);
      setStatus({ kind: "ok", text: t("config.embeddingSaved") });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    } finally {
      setEmbeddingSaving(false);
    }
  };

  const chatgptLogin = async () => {
    try {
      const response = await gatewayRequest("POST", "/model-config/chatgpt/login");
      setStatus({ kind: "ok", text: t("config.authorizeInBrowser", { url: response.url }) });
      window.open(response.url, "_blank", "noopener");
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const refreshChatgpt = async () => {
    try {
      const response = await gatewayRequest("POST", "/model-config/chatgpt/refresh");
      await refreshCatalog();
      setStatus({ kind: response.refreshed ? "ok" : "error", text: response.refreshed ? t("config.tokenRefreshed") : t("config.tokenRefreshNotNeeded") });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const refreshGemini = async () => {
    try {
      const response = await gatewayRequest("POST", "/model-config/gemini/refresh");
      await refreshCatalog();
      setStatus({ kind: response.refreshed ? "ok" : "error", text: response.refreshed ? t("config.tokenRefreshed") : t("config.tokenRefreshNotNeeded") });
    } catch (cause) {
      setStatus({ kind: "error", text: String(cause) });
    }
  };

  const activeGroup = selectedGroup(catalog.active_model, catalog.groups ?? []);

  const runtimeOption = (key: keyof Pick<AgentRuntimeOverrides, "use_memory" | "generate_memory">, option: "inherit" | "on" | "off") => {
    const value = runtime[key];
    const active = option === "inherit" ? value == null : option === "on" ? value === true : value === false;
    return (
      <Button
        key={option}
        type="button"
        size="xs"
        variant={active ? "default" : "ghost"}
        onClick={() => setRuntime((current) => ({ ...current, [key]: option === "inherit" ? null : option === "on" }))}
      >
        {option}
      </Button>
    );
  };

  return (
    <ScrollArea className="min-h-0 flex-1" viewportLabel={t("config.title")}>
      <div className="mx-auto flex w-full max-w-5xl flex-col gap-5 px-1 pb-8 pt-2 sm:px-4 sm:pt-5">
        <header className="space-y-1">
          <h1 className="text-xl font-semibold tracking-tight">{t("config.title")}</h1>
          <p className="text-sm text-muted-foreground">{t("config.subtitle")}</p>
        </header>
        {loading && <Card className="p-4 text-sm text-muted-foreground" role="status">{t("config.loading")}</Card>}
        {error && <Card className="gap-3 p-4 text-sm text-destructive" role="alert"><span>{t("config.loadFailed", { error })}</span><Button className="w-fit" size="sm" variant="outline" onClick={() => void loadAll(activeAgent)}>{t("config.tryAgain")}</Button></Card>}
        {status && (
          <div role={status.kind === "error" ? "alert" : "status"} className={cn(
            "flex items-start justify-between gap-3 rounded-lg border p-3 text-sm",
            status.kind === "ok" ? "border-primary/40 text-foreground" : "border-destructive/40 text-destructive",
          )}>
            <span className="min-w-0 break-words">{status.text}</span>
            <button type="button" aria-label={t("config.dismissNotification")} className="shrink-0 rounded p-0.5 text-muted-foreground hover:text-foreground" onClick={() => setStatus(null)}><X className="size-4" /></button>
          </div>
        )}

        {!loading && !error && <Tabs defaultValue={initialTab} className="gap-5">
          <TabsList className="h-auto max-w-full flex-wrap justify-start gap-1 p-1">
            <TabsTrigger className="px-3 py-1.5" value="models"><Cpu /> {t("config.tabs.models")}</TabsTrigger>
            <TabsTrigger className="px-3 py-1.5" value="agent"><Bot /> {t("config.tabs.agentRuntime")}</TabsTrigger>
            <TabsTrigger className="px-3 py-1.5" value="compute"><Cpu /> {t("config.tabs.computeTargets")}</TabsTrigger>
            <TabsTrigger className="px-3 py-1.5" value="settings"><Settings2 /> {t("config.tabs.settings")}</TabsTrigger>
          </TabsList>

          <TabsContent value="models" className="grid gap-4">
            <Card className="p-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0 space-y-1">
                  <h2 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("config.activeModel")}</h2>
                  <p className="break-all text-base font-medium" data-active-model>
                    {activeGroup
                      ? <><span className="mr-1.5 rounded bg-secondary px-1.5 py-0.5 text-xs font-normal text-secondary-foreground">{t("config.groups")}</span>{activeGroup.name}</>
                      : catalog.active_model ?? t("config.noModelSelected")}
                  </p>
                  <p className="text-xs text-muted-foreground">{t("config.chooseModelBelow")}</p>
                </div>
                <Button size="sm" variant="outline" onClick={() => void refreshCatalog().then(() => setStatus({ kind: "ok", text: t("config.catalogRefreshed") })).catch((cause) => setStatus({ kind: "error", text: String(cause) }))}>
                  <RefreshCw /> {t("config.refreshCatalog")}
                </Button>
              </div>
            </Card>

            <ModelGroupsEditor
              providers={catalog.providers.filter((provider) => provider.provider_type !== "acp")}
              models={catalog.models.filter((model) =>
                !catalog.providers.some((provider) => provider.name === model.provider_name && provider.provider_type === "acp")
              )}
              groups={catalog.groups ?? []}
              activeModel={catalog.active_model}
              draft={groupDraft}
              onDraftChange={setGroupDraft}
              onSaved={refreshCatalog}
              onSetActive={setActiveModel}
              setStatus={setStatus}
            />

            <div className="space-y-1 px-1">
              <div className="flex items-center justify-between gap-2">
                <h2 className="text-sm font-semibold">{t("config.providers")}</h2>
                <div className="flex flex-wrap gap-2">
                  {!catalog.providers.some((provider) => provider.name === "acp-deepseek") && (
                    <Button size="sm" variant="outline" onClick={() => void addAcpProvider("acp-deepseek")}>
                      {t("config.addAcp")}
                    </Button>
                  )}
                  {!catalog.providers.some((provider) => provider.name === "acp-claude-code") && (
                    <Button size="sm" variant="outline" onClick={() => void addAcpProvider("acp-claude-code")}>
                      {t("config.addClaudeAcp")}
                    </Button>
                  )}
                </div>
              </div>
              <p className="text-xs text-muted-foreground">{t("config.providersHint")}</p>
            </div>
            {catalog.providers.length === 0 && <Card className="p-4 text-sm text-muted-foreground">{t("config.noProviders")}</Card>}
            {catalog.providers.map((provider) => {
              const open = expanded.has(provider.name);
              const models = modelsFor(provider.name);
              const token = catalog.openai_token;
              const isAcp = provider.provider_type === "acp";
              return (
                <Card key={provider.id} className="p-0">
                  <button
                    type="button"
                    className="flex w-full items-center gap-3 p-4 text-left transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
                    aria-expanded={open}
                    onClick={() => setExpanded((current) => {
                      const next = new Set(current);
                      if (next.has(provider.name)) next.delete(provider.name);
                      else next.add(provider.name);
                      return next;
                    })}
                  >
                    <span className="min-w-0 flex-1">
                      <strong className="block truncate text-sm">{provider.name}</strong>
                      <span className="text-xs text-muted-foreground">{models.length} {models.length === 1 ? t("config.modelOne") : t("config.modelOther")} · {provider.provider_type}</span>
                    </span>
                    <Badge variant="secondary">{isAcp || provider.api_key ? t("config.configured") : t("config.notConfigured")}</Badge>
                    <ChevronDown aria-hidden="true" className={cn("size-4 shrink-0 text-muted-foreground transition-transform", open && "rotate-180")} />
                  </button>
                  {open && (
                    <div className="space-y-3 border-t p-3">
                      {isAcp && <p className="text-xs text-muted-foreground">{t(provider.name === "acp-claude-code" ? "config.claudeAcpRuntimeHint" : "config.acpRuntimeHint")}</p>}
                      {models.map((model) => {
                        const spec = `${provider.name}:${model.model_name}`;
                        return (
                          <div key={spec} className="flex flex-wrap items-center gap-2 rounded-lg border bg-background p-3">
                            <span className={cn("text-xs", catalog.active_model === spec ? "text-primary" : "text-transparent")}>●</span>
                            <span className="min-w-[8rem] flex-1 break-all text-sm font-medium">{model.model_name}</span>
                            {!isAcp && <span className="text-xs text-muted-foreground">{t("config.ctxCount", { count: model.context_length.toLocaleString() })}</span>}
                            <Button size="xs" variant={catalog.active_model === spec ? "secondary" : "outline"} disabled={catalog.active_model === spec} onClick={() => void setActiveModel(spec)}>
                              {catalog.active_model === spec ? t("config.active") : t("config.activate")}
                            </Button>
                            {model.custom && (
                              <>
                                <Button size="xs" variant="ghost" onClick={() => {
                                  setModelForm({
                                    provider_name: provider.name,
                                    original_model_name: model.model_name,
                                    model_name: model.model_name,
                                    context_length: String(model.context_length),
                                    max_output_tokens: String(model.max_output_tokens),
                                    vision_ability: model.vision_ability,
                                    supports_function_calling: model.supports_function_calling,
                                    supports_streaming: model.supports_streaming,
                                    supports_thinking: model.supports_thinking,
                                    thinking_enabled: model.thinking_enabled,
                                    input_token_price: String(model.input_token_price),
                                    output_token_price: String(model.output_token_price),
                                  });
                                }}>{t("config.edit")}</Button>
                                <Button size="xs" variant={confirmDelete === spec ? "destructive" : "ghost"} onClick={() => void deleteModel(provider.name, model.model_name)}>
                                  {confirmDelete === spec ? t("config.confirm") : t("config.delete")}
                                </Button>
                              </>
                            )}
                          </div>
                        );
                      })}
                      {!models.length && <p className="text-sm text-muted-foreground">{t("config.noModels")}</p>}

                      <div className="flex flex-wrap gap-2">
                        {isAcp && (
                          <Button size="sm" variant="secondary" disabled={acpProbing !== null} onClick={() => void probeAcpProvider(provider.name)}>
                            {acpProbing === provider.name ? t("config.acpTesting", { provider: provider.name }) : t("config.acpTest")}
                          </Button>
                        )}
                        {!isAcp && provider.provider_type !== "openai" && (
                          <Button size="sm" variant="secondary" onClick={() => {
                            const opening = credentialProvider !== provider.name;
                            setCredentialProvider(opening ? provider.name : "");
                            if (opening) {
                              const isOAuthBlob = provider.provider_type === "gemini" && provider.api_key.trim().startsWith("{");
                              setApiKey(isOAuthBlob ? "" : provider.api_key);
                              setBaseUrl(isOAuthBlob ? "https://generativelanguage.googleapis.com" : provider.base_url);
                              if (provider.provider_type === "gemini") setGeminiOAuthOpen(false);
                            }
                          }}>
                            {provider.api_key ? t("config.editApiKey") : t("config.addApiKey")}
                          </Button>
                        )}
                        {!isAcp && <Button size="sm" variant="outline" onClick={() => setModelForm(modelForm?.provider_name === provider.name && !modelForm.original_model_name ? null : newModelDraft(provider.name))}>
                          {modelForm?.provider_name === provider.name && !modelForm.original_model_name ? t("config.cancelAdd") : t("config.addModel")}
                        </Button>}
                        {supportsRemoteCatalog(provider.provider_type) && (
                          <Button size="sm" variant="outline" disabled={catalogBusy === provider.name} onClick={() => void fetchCatalog(provider)}>
                            {catalogBusy === provider.name ? t("config.fetching") : t("config.fetchCatalog")}
                          </Button>
                        )}
                      </div>

                      {isAcp && (() => {
                        const probe = acpProbes[provider.name];
                        if (!probe) return null;
                        return (
                          <div role={probe.ok ? "status" : "alert"} data-acp-probe={probe.ok ? "ok" : "failed"} className={cn("rounded-md border p-3 text-sm", probe.ok ? "border-primary/40" : "border-destructive/40 text-destructive")}>
                            <p className="font-medium">
                              {probe.ok
                                ? t("config.acpTestOk", { provider: provider.name, command: probe.command, reply: probeReply(probe.reply) })
                                : t("config.acpTestFailed", {
                                    provider: provider.name,
                                    stage: t(`config.acpStage.${probe.stage}`),
                                    error: probe.error ?? probe.stop_reason ?? "",
                                  })}
                            </p>
                            <p className="mt-1 text-xs text-muted-foreground">
                              {[
                                t("config.acpProtocol", { version: probe.protocol_version }),
                                probe.models?.currentModelId ? t("config.acpTestModel", { model: probe.models.currentModelId }) : null,
                                probe.stop_reason ? t("config.acpStopReason", { reason: probe.stop_reason }) : null,
                              ].filter(Boolean).join(" · ")}
                            </p>
                          </div>
                        );
                      })()}

                      {provider.provider_type === "openai" && (
                        <div className="flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
                          <span>
                            {!token?.present ? t("config.chatgpt.notSignedIn") : token.expired ? t("config.chatgpt.tokenExpired") : t("config.chatgpt.tokenActive")}
                          </span>
                          <Button size="xs" variant="secondary" onClick={() => void chatgptLogin()}>{t("config.chatgpt.login")}</Button>
                          <Button size="xs" variant="secondary" onClick={() => void refreshChatgpt()}>{t("config.chatgpt.refreshToken")}</Button>
                        </div>
                      )}

                      {provider.provider_type === "gemini" && (() => {
                        const geminiToken = catalog.gemini_token;
                        const detailParts = [geminiToken?.oauth_type, geminiToken?.project_id, geminiToken?.tier_id].filter(Boolean);
                        return (
                          <div className="space-y-2">
                            <div className="flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
                              <span>
                                {!geminiToken?.present
                                  ? t("config.gemini.notSignedIn")
                                  : geminiToken.expired
                                    ? t("config.gemini.tokenExpired")
                                    : t("config.gemini.tokenActive")}
                                {detailParts.length > 0 ? ` (${detailParts.join(" · ")})` : ""}
                              </span>
                              <Button
                                size="xs"
                                variant="secondary"
                                onClick={() => {
                                  setCredentialProvider("");
                                  setGeminiOAuthOpen((prev) => !prev);
                                }}
                              >
                                {geminiToken?.present ? t("config.gemini.reauth") : t("config.gemini.oauthLogin")}
                              </Button>
                              {geminiToken?.present && (
                                <Button size="xs" variant="secondary" onClick={() => void refreshGemini()}>
                                  {t("config.gemini.refreshToken")}
                                </Button>
                              )}
                            </div>
                            {geminiOAuthOpen && (
                              <GeminiOAuthPanel
                                initialOAuthType={geminiToken?.oauth_type}
                                initialProjectId={geminiToken?.project_id}
                                onCompleted={async () => {
                                  await refreshCatalog();
                                  setGeminiOAuthOpen(false);
                                }}
                                onCancel={() => setGeminiOAuthOpen(false)}
                                setStatus={setStatus}
                              />
                            )}
                          </div>
                        );
                      })()}

                      {credentialProvider === provider.name && (
                        <form className="grid gap-3 rounded-md border p-3" onSubmit={(event) => { event.preventDefault(); void saveProvider(provider.name); }}>
                          <Field label={t("config.apiKey")}><Input type="password" value={apiKey} onChange={(event) => setApiKey(event.target.value)} /></Field>
                          <Field label={t("config.baseUrl")}><Input value={baseUrl} onChange={(event) => setBaseUrl(event.target.value)} /></Field>
                          <div className="flex justify-end gap-2">
                            <Button type="button" size="sm" variant="ghost" onClick={() => setCredentialProvider("")}>{t("config.cancel")}</Button>
                            <Button type="submit" size="sm">{t("config.save")}</Button>
                          </div>
                        </form>
                      )}

                      {modelForm?.provider_name === provider.name && (
                        <form className="grid gap-3 rounded-md border p-3" onSubmit={(event) => { event.preventDefault(); void saveModel(); }}>
                          <h4 className="text-sm font-medium">{modelForm.original_model_name ? t("config.editModel", { name: modelForm.original_model_name }) : t("config.addCustomModel")}</h4>
                          <div className="grid gap-3 md:grid-cols-2">
                            <Field label={t("config.modelName")}><Input value={modelForm.model_name} onChange={(event) => setModelForm({ ...modelForm, model_name: event.target.value })} /></Field>
                            <Field label={t("config.contextLength")}><Input type="number" value={modelForm.context_length} onChange={(event) => setModelForm({ ...modelForm, context_length: event.target.value })} /></Field>
                            <Field label={t("config.maxOutput")}><Input type="number" value={modelForm.max_output_tokens} onChange={(event) => setModelForm({ ...modelForm, max_output_tokens: event.target.value })} /></Field>
                            <Field label={t("config.inputPrice")}><Input type="number" value={modelForm.input_token_price} onChange={(event) => setModelForm({ ...modelForm, input_token_price: event.target.value })} /></Field>
                            <Field label={t("config.outputPrice")}><Input type="number" value={modelForm.output_token_price} onChange={(event) => setModelForm({ ...modelForm, output_token_price: event.target.value })} /></Field>
                          </div>
                          <div className="grid gap-2 sm:grid-cols-2">
                            <Toggle label={t("config.vision")} checked={modelForm.vision_ability} onChange={(checked) => setModelForm({ ...modelForm, vision_ability: checked })} />
                            <Toggle label={t("config.functionCalling")} checked={modelForm.supports_function_calling} onChange={(checked) => setModelForm({ ...modelForm, supports_function_calling: checked })} />
                            <Toggle label={t("config.streaming")} checked={modelForm.supports_streaming} onChange={(checked) => setModelForm({ ...modelForm, supports_streaming: checked })} />
                            <Toggle label={t("config.thinkingSupport")} checked={modelForm.supports_thinking} onChange={(checked) => setModelForm({ ...modelForm, supports_thinking: checked })} />
                            <Toggle label={t("config.thinkingEnabled")} checked={modelForm.thinking_enabled} onChange={(checked) => setModelForm({ ...modelForm, thinking_enabled: checked })} />
                          </div>
                          <div className="flex justify-end gap-2">
                            <Button type="button" variant="ghost" size="sm" onClick={() => setModelForm(null)}>{t("config.cancel")}</Button>
                            <Button type="submit" size="sm">{t("config.saveModel")}</Button>
                          </div>
                        </form>
                      )}
                    </div>
                  )}
                </Card>
              );
            })}
          </TabsContent>

          <TabsContent value="compute"><ComputeEditorView embedded /></TabsContent>
          <TabsContent value="agent" className="grid gap-4">
            <Card className="p-4">
              <div className="flex items-center justify-between">
                <h3 className="text-sm font-medium">{t("config.tabs.agentRuntime")}</h3>
                <Badge variant="secondary">{activeAgent || t("config.noAgent")}</Badge>
              </div>
              {!activeAgent ? (
                <p className="mt-3 text-sm text-muted-foreground">{t("config.selectAgentHint")}</p>
              ) : (
                <div className="mt-4 space-y-4">
                  {(["use_memory", "generate_memory"] as const).map((key) => (
                    <div key={key} className="grid items-center gap-2 sm:grid-cols-[220px_1fr_auto]">
                      <span className="text-sm capitalize">{key === "use_memory" ? t("config.useMemory") : t("config.generateMemory")}</span>
                      <div className="inline-flex w-fit rounded-md bg-secondary p-0.5">{["inherit", "on", "off"].map((option) => runtimeOption(key, option as any))}</div>
                      <small className="text-xs text-muted-foreground">
                        {(key === "use_memory" ? effective?.use_memory : effective?.generate_memory) ? t("config.effectiveOn") : t("config.effectiveOff")}
                      </small>
                    </div>
                  ))}
                  <div className="grid items-center gap-2 sm:grid-cols-[220px_1fr_auto]">
                    <span className="text-sm">{t("config.reasoningEffort")}</span>
                    <select
                      className={selectClass}
                      value={runtime.reasoning_effort ?? ""}
                      onChange={(event) => setRuntime({ ...runtime, reasoning_effort: (event.target.value || null) as AgentRuntimeOverrides["reasoning_effort"] })}
                    >
                      {["", "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"].map((value) => (
                        <option key={value || t("config.inherit")} value={value}>{value || t("config.inherit")}</option>
                      ))}
                    </select>
                    <small className="text-xs text-muted-foreground">{effective?.reasoning_effort ? t("config.effectiveValue", { value: effective.reasoning_effort }) : t("config.effectiveModelDefault")}</small>
                  </div>
                  <Separator />
                  <div className="flex justify-between">
                    <Button variant="ghost" size="sm" onClick={() => setRuntime({})}>{t("config.allInherit")}</Button>
                    <Button size="sm" disabled={runtimeSaving} onClick={() => void saveRuntime()}>{runtimeSaving ? t("config.saving") : t("config.save")}</Button>
                  </div>
                </div>
              )}
            </Card>
          </TabsContent>

          <TabsContent value="settings" className="grid gap-4">
            <Card className="p-4">
              <h3 className="text-sm font-medium">{t("config.display")}</h3>
              <p className="mt-1 text-xs text-muted-foreground">{t("config.displayHint")}</p>
              <div className="mt-3 grid gap-2">
                <Toggle label={t("config.collapseThinking")} checked={display.collapse_thinking} onChange={(checked) => void saveDisplay("collapse_thinking", checked)} />
                <Toggle label={t("config.collapseToolCalls")} checked={display.collapse_tool_calls} onChange={(checked) => void saveDisplay("collapse_tool_calls", checked)} />
                <Toggle label={t("config.collapseToolResults")} checked={display.collapse_tool_results} onChange={(checked) => void saveDisplay("collapse_tool_results", checked)} />
              </div>
            </Card>
            <Card className="p-4">
              <div className="flex items-center justify-between">
                <h3 className="text-sm font-medium">{t("config.embeddingModel")}</h3>
                <Badge variant="secondary">{embedding.enabled ? t("config.enabled") : t("config.disabled")}</Badge>
              </div>
              <p className="mt-1 text-xs text-muted-foreground">{t("config.embeddingHint")}</p>
              <form className="mt-4 grid gap-3 md:grid-cols-2" onSubmit={(event) => { event.preventDefault(); void saveEmbedding(); }}>
                <div className="md:col-span-2"><Toggle label={t("config.enabledLabel")} checked={embedding.enabled} onChange={(checked) => setEmbedding({ ...embedding, enabled: checked })} /></div>
                <Field label={t("config.baseUrl")}><Input value={embedding.base_url} onChange={(event) => setEmbedding({ ...embedding, base_url: event.target.value })} /></Field>
                <Field label={t("config.model")}><Input value={embedding.model} onChange={(event) => setEmbedding({ ...embedding, model: event.target.value })} /></Field>
                <Field label={t("config.batchSize")}><Input type="number" min={1} value={embedding.batch_size} onChange={(event) => setEmbedding({ ...embedding, batch_size: Number(event.target.value) })} /></Field>
                <Field label={t("config.timeoutSeconds")}><Input type="number" min={1} value={embedding.timeout_secs} onChange={(event) => setEmbedding({ ...embedding, timeout_secs: Number(event.target.value) })} /></Field>
                <div className="flex justify-end gap-2 md:col-span-2">
                  <Button type="button" variant="ghost" size="sm" onClick={() => void loadAll(activeAgent)}>{t("config.reload")}</Button>
                  <Button type="submit" size="sm" disabled={embeddingSaving}>{embeddingSaving ? t("config.saving") : t("config.save")}</Button>
                </div>
              </form>
            </Card>
          </TabsContent>
        </Tabs>}
      </div>
    </ScrollArea>
  );
}
