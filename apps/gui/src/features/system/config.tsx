import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { gatewayRequest } from "@/gateway";
import {
  BookOpen,
  Bot,
  ChevronDown,
  Cpu,
  Code2,
  Database,
  KeyRound,
  Palette,
  RefreshCw,
  Server,
  SlidersHorizontal,
  Gauge,
  Sparkles,
  Terminal,
} from "lucide-react";
import { toast } from "sonner";
import type {
  AgentRuntimeConfigView,
  AgentRuntimeOverrides,
  CustomModelDraft,
  EmbeddingConfig,
  ModelRow,
  ProviderRow,
  StateSnapshot,
} from "@/types";
import { Badge } from "@/components/ui/badge";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import { useTheme } from "@/hooks/use-theme";
import { setThemeMode, type ThemeMode } from "@/lib/theme";
import { setLanguage } from "@/i18n";
import { languages } from "@/i18n/languages";
import { openPalette } from "@/app/workbench/command-registry";
import { AcpHarnessesView, AcpMcpPanel, AcpSkillsPanel, AcpUsageSettings } from "@/features/acp";
import { SelectionHarnessSettings, SelectionShortcutSettings } from "@/features/selection-assistant";
import { RemoteHostsPanel } from "./remote-hosts-panel";
import { ExternalResourcesPanel } from "./external-resources-panel";
import { GeminiOAuthPanel } from "./gemini-oauth-panel";
import { WikiPreferencesPanel } from "./wiki-preferences-panel";
import { GroupDraft, ModelGroupsEditor } from "./model-groups";
import { selectedGroup } from "./selection";
import {
  SettingsCard,
  SettingsCardFooter,
  SettingsEmptyRow,
  SettingsRow,
  SettingsSearchResults,
  SettingsSection,
  SettingsShell,
  type SettingsNavGroup,
  type SettingsSearchEntry,
} from "./settings-layout";

type Catalog = StateSnapshot["model_catalog"];
type DisplaySettings = StateSnapshot["display_settings"];

type SettingsTabId =
  | "general"
  | "external-resources"
  | "remote-hosts"
  | "appearance"
  | "monaco"
  | "wiki"
  | "models"
  | "agent"
  | "embedding"
  | "acp"
  | "acp-mcp"
  | "acp-skills"
  | "acp-usage";

function normalizeSettingsTab(tab?: string): SettingsTabId {
  switch (tab) {
    case "remote-hosts":
    case "general":
    case "external-resources":
    case "appearance":
    case "monaco":
    case "wiki":
    case "models":
    case "agent":
    case "embedding":
    case "acp":
    case "acp-mcp":
    case "acp-skills":
    case "acp-usage":
      return tab;
    case "wiki-preferences":
      return "wiki";
    case "external":
    case "resources":
      return "external-resources";
    case "mcp":
      return "acp-mcp";
    case "skills":
      return "acp-skills";
    case "usage":
      return "acp-usage";
    case "settings":
      return "appearance";
    default:
      return "models";
  }
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="grid gap-1.5">
      <span className="text-xs text-muted-foreground">{label}</span>
      {children}
    </label>
  );
}

function SwitchOption({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
}) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-lg border border-border/60 bg-background/60 px-3 py-2 text-xs">
      <span className="text-foreground">{label}</span>
      <Switch
        size="sm"
        aria-label={label}
        checked={checked}
        onCheckedChange={(next) => onChange(Boolean(next))}
      />
    </div>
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

const MonacoSettingsForm = lazy(() => import("@/components/editor/monaco-settings-form").then(module => ({ default: module.MonacoSettingsForm })));

export function ConfigView({
  activeAgent,
  display,
  saveDisplay,
  initialTab = "models",
  requestedTab,
  requestedTabNonce,
}: {
  activeAgent: string;
  display: DisplaySettings;
  saveDisplay: (key: keyof DisplaySettings, value: boolean) => Promise<void>;
  initialTab?: string;
  requestedTab?: string;
  requestedTabNonce?: number;
}) {
  const { t, i18n } = useTranslation("system");
  const { mode: themeMode } = useTheme();
  const [activeTab, setActiveTab] = useState<SettingsTabId>(() =>
    normalizeSettingsTab(requestedTab ?? initialTab),
  );
  const [searchQuery, setSearchQuery] = useState("");
  const [highlightedId, setHighlightedId] = useState<string | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const pendingFocusRef = useRef<string | null>(null);

  const [catalog, setCatalog] = useState<Catalog>({
    providers: [],
    models: [],
    groups: [],
    active_model: null,
  });
  const [groupDraft, setGroupDraft] = useState<GroupDraft | null>(null);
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
  const [chatgptAuthUrl, setChatgptAuthUrl] = useState<string | null>(null);
  const [apiKey, setApiKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [modelForm, setModelForm] = useState<CustomModelDraft | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [catalogBusy, setCatalogBusy] = useState<string | null>(null);
  const [runtimeSaving, setRuntimeSaving] = useState(false);
  const [embeddingSaving, setEmbeddingSaving] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const refreshCatalog = useCallback(async () => {
    const next = (await gatewayRequest("GET", "/model-config")) as Catalog;
    setCatalog(next);
    return next;
  }, []);

  useEffect(() => {
    const onChatgptNotice = (event: Event) => {
      const notice = (event as CustomEvent<{
        kind: string;
        result: { Ok?: unknown; Err?: string };
      }>).detail;
      if (notice.kind === "chatgpt_login") {
        setChatgptAuthUrl(null);
        if (notice.result.Err) toast.error(notice.result.Err);
        else toast.success(t("config.chatgpt.signedIn"));
      }
      void refreshCatalog().catch((cause) => toast.error(String(cause)));
    };
    window.addEventListener("autonomics:chatgpt-notice", onChatgptNotice);
    return () => window.removeEventListener("autonomics:chatgpt-notice", onChatgptNotice);
  }, [refreshCatalog, t]);

  const loadAll = useCallback(async (agent: string) => {
    setLoading(true);
    setError(null);
    try {
      const [catalogResponse, embeddingResponse] = await Promise.all([
        gatewayRequest("GET", "/model-config"),
        gatewayRequest("GET", "/embedding-config"),
      ]);
      setCatalog(catalogResponse);
      setEmbedding(embeddingResponse);
      if (agent) {
        const runtimeResponse = (await gatewayRequest(
          "GET",
          `/agents/${agent}/config`,
        )) as AgentRuntimeConfigView;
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
    if (requestedTab) {
      setActiveTab(normalizeSettingsTab(requestedTab));
      setSearchQuery("");
    }
  }, [requestedTab, requestedTabNonce]);

  useEffect(() => {
    void loadAll(activeAgent);
  }, [activeAgent, loadAll]);

  // Scroll to a targeted setting after jumping from search, or reset to top on tab switch.
  useEffect(() => {
    const target = pendingFocusRef.current;
    if (target) {
      pendingFocusRef.current = null;
      const frame = requestAnimationFrame(() => {
        const element = viewportRef.current?.querySelector<HTMLElement>(
          `[data-setting-id="${CSS.escape(target)}"]`,
        );
        if (element) {
          element.scrollIntoView({ behavior: "smooth", block: "center" });
        }
        setHighlightedId(target);
      });
      const timer = window.setTimeout(() => setHighlightedId(null), 1800);
      return () => {
        cancelAnimationFrame(frame);
        window.clearTimeout(timer);
      };
    }
    viewportRef.current?.scrollTo({ top: 0 });
  }, [activeTab, searchQuery]);

  const modelsFor = useMemo(() => (provider: string) => providerModels(catalog, provider), [catalog]);

  const saveProvider = async (providerName: string) => {
    const provider = catalog.providers.find((item) => item.name === providerName);
    if (!provider) return;
    const toastId = toast.loading(t("config.savingCredentials"));
    try {
      await gatewayRequest("PUT", "/model-config/provider", {
        name: providerName,
        provider_type: provider.provider_type,
        base_url: baseUrl,
        api_key: apiKey,
      });
      await refreshCatalog();
      setCredentialProvider("");
      toast.success(t("config.savedCredentials", { provider: providerName }), { id: toastId });
    } catch (cause) {
      toast.error(String(cause), { id: toastId });
    }
  };

  const saveModel = async () => {
    if (!modelForm) return;
    const modelName = modelForm.model_name.trim();
    const contextLength = Number(modelForm.context_length);
    const maxOutput = Number(modelForm.max_output_tokens);
    const inputPrice = Number(modelForm.input_token_price);
    const outputPrice = Number(modelForm.output_token_price);
    if (!modelName) {
      toast.error(t("config.modelNameRequired"));
      return;
    }
    if (!Number.isSafeInteger(contextLength) || contextLength <= 0) {
      toast.error(t("config.contextLengthPositive"));
      return;
    }
    if (!Number.isSafeInteger(maxOutput) || maxOutput <= 0) {
      toast.error(t("config.maxOutputPositive"));
      return;
    }
    if (![inputPrice, outputPrice].every((value) => Number.isFinite(value) && value >= 0)) {
      toast.error(t("config.pricesNonNegative"));
      return;
    }
    const toastId = toast.loading(t("config.savingModel"));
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
      toast.success(
        modelForm.original_model_name
          ? t("config.modelUpdated", { provider: modelForm.provider_name, model: modelName })
          : t("config.modelAdded", { provider: modelForm.provider_name, model: modelName }),
        { id: toastId },
      );
    } catch (cause) {
      toast.error(String(cause), { id: toastId });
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
      toast.success(t("config.deletedModel", { spec }));
    } catch (cause) {
      toast.error(String(cause));
    }
  };

  // `spec` is a model (`provider:model`) or a strategy group (`group:id`).
  const setActiveModel = async (spec: string) => {
    try {
      await gatewayRequest("PUT", "/model-config/active-model", { spec });
      await refreshCatalog();
    } catch (cause) {
      toast.error(String(cause));
    }
  };

  const fetchCatalog = async (provider: ProviderRow) => {
    setCatalogBusy(provider.name);
    const toastId = toast.loading(t("config.fetchingCatalog", { provider: provider.name }));
    try {
      await gatewayRequest(
        "POST",
        `/model-config/providers/${encodeURIComponent(provider.name)}/catalog`,
        { base_url: provider.base_url },
      );
      toast.success(t("config.fetchingCatalogDaemon", { provider: provider.name }), {
        id: toastId,
      });
    } catch (cause) {
      toast.error(String(cause), { id: toastId });
    } finally {
      setCatalogBusy(null);
    }
  };

  const saveRuntime = async () => {
    if (!activeAgent) return;
    setRuntimeSaving(true);
    try {
      const response = (await gatewayRequest("PUT", `/agents/${activeAgent}/config`, {
        runtime,
      })) as AgentRuntimeConfigView;
      setRuntime(response.runtime);
      setEffective(response.effective);
      toast.success(t("config.agentRuntimeSaved"));
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setRuntimeSaving(false);
    }
  };

  const saveEmbedding = async () => {
    setEmbeddingSaving(true);
    try {
      const response = await gatewayRequest("PUT", "/embedding-config", { config: embedding });
      setEmbedding(response.config ?? embedding);
      toast.success(t("config.embeddingSaved"));
    } catch (cause) {
      toast.error(String(cause));
    } finally {
      setEmbeddingSaving(false);
    }
  };

  const chatgptLogin = async () => {
    try {
      const response = await gatewayRequest("POST", "/model-config/chatgpt/login");
      setChatgptAuthUrl(response.url);
      window.open(response.url, "_blank", "noopener,noreferrer");
    } catch (cause) {
      toast.error(String(cause));
    }
  };

  const refreshChatgpt = async () => {
    try {
      const response = await gatewayRequest("POST", "/model-config/chatgpt/refresh");
      await refreshCatalog();
      if (response.refreshed) toast.success(t("config.tokenRefreshed"));
      else toast.info(t("config.tokenRefreshNotNeeded"));
    } catch (cause) {
      toast.error(String(cause));
    }
  };

  const refreshGemini = async () => {
    try {
      const response = await gatewayRequest("POST", "/model-config/gemini/refresh");
      await refreshCatalog();
      if (response.refreshed) toast.success(t("config.tokenRefreshed"));
      else toast.info(t("config.tokenRefreshNotNeeded"));
    } catch (cause) {
      toast.error(String(cause));
    }
  };

  const activeGroup = selectedGroup(catalog.active_model, catalog.groups ?? []);

  const searchIndex = useMemo<SettingsSearchEntry[]>(() => {
    const entries: SettingsSearchEntry[] = [
      {
        id: "general.language",
        tab: "general",
        tabLabel: t("config.tabs.general"),
        sectionLabel: t("config.tabs.general"),
        title: t("config.language"),
        description: t("config.languageHint"),
        keywords: "language locale english chinese i18n 语言 中文 英文",
        targetId: "language",
      },
      {
        id: "general.reload",
        tab: "general",
        tabLabel: t("config.tabs.general"),
        sectionLabel: t("config.tabs.general"),
        title: t("config.reloadConfig"),
        description: t("config.reloadConfigHint"),
        keywords: "reload sync refresh daemon configuration 同步 重新加载 刷新",
        targetId: "reload-config",
      },
      {
        id: "general.commandPalette",
        tab: "general",
        tabLabel: t("config.tabs.general"),
        sectionLabel: t("config.workspaceSection"),
        title: t("config.commandPalette"),
        description: t("config.commandPaletteHint"),
        keywords: "command palette shortcut ctrl+k quick open 命令面板 快捷键",
        targetId: "command-palette",
      },
      {
        id: "general.selectionHarness",
        tab: "general",
        tabLabel: t("config.tabs.general"),
        sectionLabel: t("config.workspaceSection"),
        title: t("context:assistant.harnessSettings"),
        description: t("context:assistant.harnessHint"),
        keywords: "selection assistant ACP harness 提问 改写",
        targetId: "selection-harness",
      },
      {
        id: "general.selectionShortcuts",
        tab: "general",
        tabLabel: t("config.tabs.general"),
        sectionLabel: t("config.workspaceSection"),
        title: t("context:assistant.shortcuts"),
        description: t("context:assistant.shortcutHint"),
        keywords: "selection assistant shortcut ACP 选区 快捷键",
        targetId: "selection-shortcuts",
      },
      {
        id: "appearance.theme",
        tab: "appearance",
        tabLabel: t("config.tabs.appearance"),
        sectionLabel: t("config.tabs.appearance"),
        title: t("config.appearance"),
        description: t("config.appearanceHint"),
        keywords: "theme dark light system color scheme 外观 主题 深色 浅色 配色",
        targetId: "color-theme",
      },
      {
        id: "appearance.collapseThinking",
        tab: "appearance",
        tabLabel: t("config.tabs.appearance"),
        sectionLabel: t("config.display"),
        title: t("config.collapseThinking"),
        description: t("config.collapseThinkingHint"),
        keywords: "display collapse thinking reasoning transcript 折叠 思考 显示",
        targetId: "collapse-thinking",
      },
      {
        id: "appearance.collapseToolCalls",
        tab: "appearance",
        tabLabel: t("config.tabs.appearance"),
        sectionLabel: t("config.display"),
        title: t("config.collapseToolCalls"),
        description: t("config.collapseToolCallsHint"),
        keywords: "display collapse tool calls transcript 折叠 工具调用",
        targetId: "collapse-tool-calls",
      },
      {
        id: "appearance.collapseToolResults",
        tab: "appearance",
        tabLabel: t("config.tabs.appearance"),
        sectionLabel: t("config.display"),
        title: t("config.collapseToolResults"),
        description: t("config.collapseToolResultsHint"),
        keywords: "display collapse tool results output transcript 折叠 工具结果",
        targetId: "collapse-tool-results",
      },
      {
        id: "appearance.showToolResults",
        tab: "appearance",
        tabLabel: t("config.tabs.appearance"),
        sectionLabel: t("config.display"),
        title: t("config.showToolResults"),
        description: t("config.showToolResultsHint"),
        keywords: "display show hide tool calls results output transcript 显示 隐藏 工具调用结果",
        targetId: "show-tool-results",
      },
      {
        id: "monaco.editor",
        tab: "monaco",
        tabLabel: t("monaco.tab"),
        sectionLabel: t("monaco.tab"),
        title: t("monaco.settings"),
        description: t("monaco.description"),
        keywords: "monaco editor font size tab width indentation word wrap line numbers minimap theme font family wrap column detect indentation spaces 编辑器 字体 字号 缩进 换行 换行列 行号 缩略图 主题 空格",
        targetId: "monaco-editor",
      },
      {
        id: "models.active",
        tab: "models",
        tabLabel: t("config.tabs.models"),
        sectionLabel: t("config.tabs.models"),
        title: t("config.activeModel"),
        description: t("config.chooseModelBelow"),
        keywords: "active default model catalog refresh 当前模型 默认模型 刷新目录",
        targetId: "active-model",
      },
      {
        id: "models.groups",
        tab: "models",
        tabLabel: t("config.tabs.models"),
        sectionLabel: t("config.groups"),
        title: t("config.groups"),
        description: t("config.groupsHint"),
        keywords: "strategy group failover weighted routing fallback 策略组 主备 加权 路由",
        targetId: "strategy-groups",
      },
      {
        id: "models.providers",
        tab: "models",
        tabLabel: t("config.tabs.models"),
        sectionLabel: t("config.providers"),
        title: t("config.providers"),
        description: t("config.providersHint"),
        keywords: "provider api key base url oauth chatgpt gemini openai anthropic ollama 服务商 密钥",
        targetId: "providers-section",
      },
      {
        id: "agent.useMemory",
        tab: "agent",
        tabLabel: t("config.tabs.agentRuntime"),
        sectionLabel: t("config.agentBehaviorSection"),
        title: t("config.useMemory"),
        description: t("config.useMemoryHint"),
        keywords: "agent runtime memory recall inherit 使用记忆 运行时",
        targetId: "agent-use-memory",
      },
      {
        id: "agent.generateMemory",
        tab: "agent",
        tabLabel: t("config.tabs.agentRuntime"),
        sectionLabel: t("config.agentBehaviorSection"),
        title: t("config.generateMemory"),
        description: t("config.generateMemoryHint"),
        keywords: "agent runtime memory generate write inherit 生成记忆 运行时",
        targetId: "agent-generate-memory",
      },
      {
        id: "agent.reasoningEffort",
        tab: "agent",
        tabLabel: t("config.tabs.agentRuntime"),
        sectionLabel: t("config.agentBehaviorSection"),
        title: t("config.reasoningEffort"),
        description: t("config.reasoningEffortHint"),
        keywords: "agent runtime reasoning effort thinking low medium high max 推理力度 思考",
        targetId: "agent-reasoning-effort",
      },
      {
        id: "embedding.service",
        tab: "embedding",
        tabLabel: t("config.tabs.embedding"),
        sectionLabel: t("config.embeddingModel"),
        title: t("config.embeddingModel"),
        description: t("config.embeddingHint"),
        keywords: "embedding semantic search vector ollama base url batch timeout 嵌入 语义搜索 向量",
        targetId: "embedding-enabled",
      },
      {
        id: "external.pubmed",
        tab: "external-resources",
        tabLabel: t("config.tabs.externalResources"),
        sectionLabel: t("config.externalResources.title"),
        title: t("config.externalResources.groups.pubmed.title"),
        description: t("config.externalResources.groups.pubmed.description"),
        keywords: "pubmed ncbi eutils api key email tool literature 文献 密钥 外部资源",
        targetId: "ext-pubmed",
      },
      {
        id: "external.openalex",
        tab: "external-resources",
        tabLabel: t("config.tabs.externalResources"),
        sectionLabel: t("config.externalResources.title"),
        title: t("config.externalResources.groups.openalex.title"),
        description: t("config.externalResources.groups.openalex.description"),
        keywords: "openalex api key literature 文献 密钥 外部资源",
        targetId: "ext-openalex",
      },
      {
        id: "external.crossref",
        tab: "external-resources",
        tabLabel: t("config.tabs.externalResources"),
        sectionLabel: t("config.externalResources.title"),
        title: t("config.externalResources.groups.crossref.title"),
        description: t("config.externalResources.groups.crossref.description"),
        keywords: "crossref mailto plus token doi polite pool literature 文献 密钥 外部资源",
        targetId: "ext-crossref",
      },
      {
        id: "external.s2",
        tab: "external-resources",
        tabLabel: t("config.tabs.externalResources"),
        sectionLabel: t("config.externalResources.title"),
        title: t("config.externalResources.groups.semanticScholar.title"),
        description: t("config.externalResources.groups.semanticScholar.description"),
        keywords: "semantic scholar s2 api key citations literature 文献 密钥 外部资源",
        targetId: "ext-semantic-scholar",
      },
      {
        id: "external.opengwas",
        tab: "external-resources",
        tabLabel: t("config.tabs.externalResources"),
        sectionLabel: t("config.externalResources.title"),
        title: t("config.externalResources.groups.opengwas.title"),
        description: t("config.externalResources.groups.opengwas.description"),
        keywords: "opengwas gwas ieugwas jwt token cache genomics 密钥 外部资源",
        targetId: "ext-opengwas",
      },
      {
        id: "wiki.viewMode",
        tab: "wiki",
        tabLabel: t("config.tabs.wiki"),
        sectionLabel: t("config.wikiPrefs.canvasSection"),
        title: t("config.wikiPrefs.defaultViewMode"),
        description: t("config.wikiPrefs.defaultViewModeHint"),
        keywords: "wiki canvas tiling bsp master-stack layout view 画布 平铺 布局 视图",
        targetId: "wiki-default-view-mode",
      },
      {
        id: "wiki.snapGrid",
        tab: "wiki",
        tabLabel: t("config.tabs.wiki"),
        sectionLabel: t("config.wikiPrefs.canvasSection"),
        title: t("config.wikiPrefs.snapToGrid"),
        description: t("config.wikiPrefs.snapToGridHint"),
        keywords: "wiki canvas snap grid align objects readonly 画布 吸附 网格 只读",
        targetId: "wiki-snap-grid",
      },
      {
        id: "wiki.editingMode",
        tab: "wiki",
        tabLabel: t("config.tabs.wiki"),
        sectionLabel: t("config.wikiPrefs.editorSection"),
        title: t("config.wikiPrefs.editingMode"),
        description: t("config.wikiPrefs.editingModeHint"),
        keywords: "wiki markdown editor live preview source outline spellcheck brackets 编辑器 实时预览 源码 大纲 拼写 双链",
        targetId: "wiki-editing-mode",
      },
      {
        id: "wiki.hoverPreview",
        tab: "wiki",
        tabLabel: t("config.tabs.wiki"),
        sectionLabel: t("config.wikiPrefs.readingSection"),
        title: t("config.wikiPrefs.hoverPreview"),
        description: t("config.wikiPrefs.hoverPreviewHint"),
        keywords: "wiki wikilink hover preview card properties tags aliases 悬停 预览 属性 标签 别名",
        targetId: "wiki-hover-preview",
      },
      {
        id: "acp.harnesses",
        tab: "acp",
        tabLabel: t("config.tabs.acpHarnesses"),
        sectionLabel: t("config.tabs.acpHarnesses"),
        title: t("config.tabs.acpHarnesses"),
        description: t("config.acpHint"),
        keywords: "acp harness external agent claude codex registry probe 外部 agent",
      },
      {
        id: "acp.mcp",
        tab: "acp-mcp",
        tabLabel: t("config.tabs.acpMcp"),
        sectionLabel: t("config.tabs.acpMcp"),
        title: t("config.tabs.acpMcp"),
        description: t("config.acpMcpHint"),
        keywords: "acp mcp server stdio http sse oauth vault relay 服务 工具",
      },
      {
        id: "acp.skills",
        tab: "acp-skills",
        tabLabel: t("config.tabs.acpSkills"),
        sectionLabel: t("config.tabs.acpSkills"),
        title: t("config.tabs.acpSkills"),
        description: t("config.acpSkillsHint"),
        keywords: "acp skill skills github install harness 技能 安装",
      },
      {
        id: "acp.usage",
        tab: "acp-usage",
        tabLabel: t("config.tabs.acpUsage"),
        sectionLabel: t("config.tabs.acpUsage"),
        title: t("config.tabs.acpUsage"),
        description: t("config.acpUsageHint"),
        keywords: "acp usage quota rate limit status bar claude codex 用量 额度 限流",
      },
    ];

    for (const provider of catalog.providers) {
      const models = providerModels(catalog, provider.name);
      entries.push({
        id: `provider:${provider.name}`,
        tab: "models",
        tabLabel: t("config.tabs.models"),
        sectionLabel: t("config.providers"),
        title: provider.name,
        description: `${models.length} ${models.length === 1 ? t("config.modelOne") : t("config.modelOther")} · ${provider.provider_type}`,
        keywords: [provider.provider_type, ...models.map((m) => m.model_name)].join(" "),
        targetId: `provider:${provider.name}`,
        providerName: provider.name,
      });
    }

    for (const group of catalog.groups ?? []) {
      entries.push({
        id: `group:${group.id}`,
        tab: "models",
        tabLabel: t("config.tabs.models"),
        sectionLabel: t("config.groups"),
        title: group.name,
        description: group.members.map((m) => `${m.provider_name}:${m.model_name}`).join(", "),
        keywords: `${group.strategy} strategy group 策略组`,
        targetId: "strategy-groups",
      });
    }

    return entries;
  }, [catalog, t]);

  const searchMatches = useMemo(() => {
    const needle = searchQuery.trim().toLowerCase();
    if (!needle) return [];
    return searchIndex.filter((entry) => {
      const haystack = `${entry.title} ${entry.description ?? ""} ${entry.sectionLabel} ${entry.tabLabel} ${entry.keywords ?? ""}`.toLowerCase();
      return haystack.includes(needle);
    });
  }, [searchIndex, searchQuery]);

  const matchedTabs = useMemo(
    () => new Set(searchMatches.map((entry) => entry.tab)),
    [searchMatches],
  );

  const navGroups = useMemo<SettingsNavGroup[]>(() => {
    const tabKeywords = (tab: SettingsTabId, base: string) =>
      matchedTabs.has(tab) && searchQuery.trim() ? `${base} ${searchQuery.trim()}` : base;

    return [
      {
        id: "options",
        title: t("config.nav.options"),
        items: [
          {
            id: "general",
            label: t("config.tabs.general"),
            icon: <SlidersHorizontal />,
            keywords: tabKeywords("general", "general language workspace reset reload 通用 语言 工作台"),
          },
          {
            id: "remote-hosts",
            label: t("config.tabs.remoteHosts"),
            icon: <Terminal />,
            keywords: "SSH hosts remote 远程主机",
          },
          {
            id: "external-resources",
            label: t("config.tabs.externalResources"),
            icon: <KeyRound />,
            keywords: tabKeywords(
              "external-resources",
              "external resources pubmed ncbi eutils openalex crossref semantic scholar s2 opengwas api key token 外部资源 文献 数据源 密钥",
            ),
          },
          {
            id: "appearance",
            label: t("config.tabs.appearance"),
            icon: <Palette />,
            keywords: tabKeywords("appearance", "appearance theme dark light display collapse thinking 外观 主题 显示 折叠"),
          },
          {
            id: "monaco",
            label: t("monaco.tab"),
            icon: <Code2 />,
            keywords: tabKeywords("monaco", "monaco editor options 编辑器 配置"),
          },
          {
            id: "wiki",
            label: t("config.tabs.wiki"),
            icon: <BookOpen />,
            keywords: tabKeywords(
              "wiki",
              "wiki canvas tiling markdown editor live preview source snap grid hover preview properties 知识库 画布 平铺 编辑器 预览",
            ),
          },
        ],
      },
      {
        id: "ai",
        title: t("config.nav.ai"),
        items: [
          {
            id: "models",
            label: t("config.tabs.models"),
            icon: <Cpu />,
            keywords: tabKeywords("models", "models providers api key oauth strategy group 模型 服务商 密钥 策略组"),
          },
          {
            id: "agent",
            label: t("config.tabs.agentRuntime"),
            icon: <Bot />,
            keywords: tabKeywords("agent", "agent runtime memory reasoning effort 运行时 记忆 推理"),
          },
          {
            id: "embedding",
            label: t("config.tabs.embedding"),
            icon: <Database />,
            keywords: tabKeywords("embedding", "embedding semantic search vector ollama 嵌入 语义搜索"),
          },
        ],
      },
      {
        id: "extensions",
        title: t("config.nav.extensions"),
        items: [
          {
            id: "acp",
            label: t("config.tabs.acpHarnesses"),
            icon: <Terminal />,
            keywords: tabKeywords("acp", "acp harness external claude codex registry 外部"),
          },
          {
            id: "acp-mcp",
            label: t("config.tabs.acpMcp"),
            icon: <Server />,
            keywords: tabKeywords("acp-mcp", "acp mcp servers stdio http sse oauth relay 服务"),
          },
          {
            id: "acp-skills",
            label: t("config.tabs.acpSkills"),
            icon: <Sparkles />,
            keywords: tabKeywords("acp-skills", "acp skills skill github install 技能"),
          },
          {
            id: "acp-usage",
            label: t("config.tabs.acpUsage"),
            icon: <Gauge />,
            keywords: tabKeywords("acp-usage", "acp usage quota rate limit 用量 额度"),
          },
        ],
      },
    ];
  }, [matchedTabs, searchQuery, t]);

  const handleSelectTab = useCallback((id: string) => {
    setActiveTab(normalizeSettingsTab(id));
    setSearchQuery("");
  }, []);

  const handleSelectSearchEntry = useCallback((entry: SettingsSearchEntry) => {
    if (entry.providerName) {
      setExpanded((current) => {
        const next = new Set(current);
        next.add(entry.providerName!);
        return next;
      });
    }
    pendingFocusRef.current = entry.targetId ?? null;
    setActiveTab(normalizeSettingsTab(entry.tab));
    setSearchQuery("");
  }, []);

  const runtimeOption = (
    key: keyof Pick<AgentRuntimeOverrides, "use_memory" | "generate_memory">,
    option: "inherit" | "on" | "off",
  ) => {
    const value = runtime[key];
    const active =
      option === "inherit" ? value == null : option === "on" ? value === true : value === false;
    const label =
      option === "inherit"
        ? t("config.inherit")
        : option === "on"
          ? t("config.optionOn")
          : t("config.optionOff");
    return (
      <Button
        key={option}
        type="button"
        size="xs"
        variant={active ? "default" : "ghost"}
        onClick={() =>
          setRuntime((current) => ({
            ...current,
            [key]: option === "inherit" ? null : option === "on",
          }))
        }
      >
        {label}
      </Button>
    );
  };

  const searching = searchQuery.trim().length > 0;
  const isWideTab =
    !searching &&
    (activeTab === "acp" ||
      activeTab === "acp-mcp" ||
      activeTab === "acp-skills" ||
      activeTab === "acp-usage");

  return (
    <SettingsShell
      groups={navGroups}
      activeTab={activeTab}
      onSelectTab={handleSelectTab}
      query={searchQuery}
      onQueryChange={setSearchQuery}
      searchPlaceholder={t("config.search")}
      searchClearLabel={t("config.searchClear")}
      searchEmptyLabel={t("config.searchEmpty")}
      navLabel={t("config.navLabel")}
      viewportLabel={t("config.title")}
      viewportRef={viewportRef}
      wide={isWideTab}
    >
      {loading && activeTab !== "monaco" && (
        <SettingsCard>
          <div className="px-5 py-4 text-sm text-muted-foreground" role="status">
            {t("config.loading")}
          </div>
        </SettingsCard>
      )}

      {error && activeTab !== "monaco" && (
        <SettingsCard>
          <SettingsRow
            title={t("config.loadFailed", { error })}
            className="text-destructive"
          >
            <Button size="sm" variant="outline" onClick={() => void loadAll(activeAgent)}>
              {t("config.tryAgain")}
            </Button>
          </SettingsRow>
        </SettingsCard>
      )}

      {searching && ((!loading && !error) || activeTab === "monaco") && (
        <SettingsSearchResults
          query={searchQuery}
          entries={searchMatches}
          onSelectEntry={handleSelectSearchEntry}
          title={t("config.searchResults")}
          emptyTitle={t("config.searchEmpty")}
          emptyHint={t("config.searchEmptyHint")}
        />
      )}

      {!loading && !error && !searching && activeTab === "general" && (
        <>
          <SettingsCard>
            <SettingsRow
              id="language"
              highlighted={highlightedId === "language"}
              title={t("config.language")}
              description={t("config.languageHint")}
            >
              <Select
                value={i18n.language === "en" ? "en" : "zh"}
                onValueChange={(value) => {
                  if (value === "zh" || value === "en") setLanguage(value);
                }}
              >
                <SelectTrigger aria-label={t("config.language")} className="min-w-36">
                  <SelectValue>
                    {() =>
                      languages.find((lang) => lang.value === (i18n.language === "en" ? "en" : "zh"))
                        ?.label ?? i18n.language
                    }
                  </SelectValue>
                </SelectTrigger>
                <SelectContent align="end" alignItemWithTrigger={false}>
                  {languages.map((lang) => (
                    <SelectItem key={lang.value} value={lang.value}>
                      {lang.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingsRow>
            <SettingsRow
              id="reload-config"
              highlighted={highlightedId === "reload-config"}
              title={t("config.reloadConfig")}
              description={t("config.reloadConfigHint")}
            >
              <Button
                size="sm"
                variant="secondary"
                className="border border-border/60"
                onClick={() =>
                  void loadAll(activeAgent).then(() => toast.success(t("config.configReloaded")))
                }
              >
                <RefreshCw /> {t("config.reload")}
              </Button>
            </SettingsRow>
          </SettingsCard>

          <SettingsSection heading={t("config.workspaceSection")}>
            <SettingsCard>
              <SettingsRow
                id="command-palette"
                highlighted={highlightedId === "command-palette"}
                title={t("config.commandPalette")}
                description={t("config.commandPaletteHint")}
              >
                <Button
                  size="sm"
                  variant="secondary"
                  className="border border-border/60"
                  onClick={() => openPalette("all")}
                >
                  {t("config.openButton")}
                </Button>
              </SettingsRow>
              <SettingsRow id="selection-harness" highlighted={highlightedId === "selection-harness"}
                title={t("context:assistant.harnessSettings")} description={t("context:assistant.harnessHint")}>
                <SelectionHarnessSettings models={catalog.models.filter(model => catalog.providers.some(provider =>
                  provider.name === model.provider_name && provider.id >= 0 && provider.provider_type.toLowerCase() !== "acp"))} />
              </SettingsRow>
              <SettingsRow id="selection-shortcuts" highlighted={highlightedId === "selection-shortcuts"}
                title={t("context:assistant.shortcuts")} description={t("context:assistant.shortcutHint")}>
                <SelectionShortcutSettings />
              </SettingsRow>
            </SettingsCard>
          </SettingsSection>
        </>
      )}

      {!searching && activeTab === "remote-hosts" && <RemoteHostsPanel />}

      {!loading && !error && !searching && activeTab === "external-resources" && (
        <ExternalResourcesPanel highlightedId={highlightedId} />
      )}

      {!loading && !error && !searching && activeTab === "wiki" && (
        <WikiPreferencesPanel highlightedId={highlightedId} />
      )}

      {!searching && activeTab === "monaco" && (
        <SettingsSection heading={t("monaco.settings")} description={t("monaco.description")}>
          <SettingsCard>
            <div data-setting-id="monaco-editor" className={cn("p-4 sm:p-5", highlightedId === "monaco-editor" && "bg-primary/8")}>
              <Suspense><MonacoSettingsForm /></Suspense>
            </div>
          </SettingsCard>
        </SettingsSection>
      )}

      {!loading && !error && !searching && activeTab === "appearance" && (
        <>
          <SettingsCard>
            <SettingsRow
              id="color-theme"
              highlighted={highlightedId === "color-theme"}
              title={t("config.appearance")}
              description={t("config.appearanceHint")}
            >
              <Select
                value={themeMode}
                onValueChange={(value) => {
                  if (value === "system" || value === "light" || value === "dark") {
                    setThemeMode(value as ThemeMode);
                  }
                }}
              >
                <SelectTrigger aria-label={t("config.appearance")} className="min-w-36">
                  <SelectValue>
                    {() =>
                      themeMode === "light"
                        ? t("config.themes.light")
                        : themeMode === "dark"
                          ? t("config.themes.dark")
                          : t("config.themes.system")
                    }
                  </SelectValue>
                </SelectTrigger>
                <SelectContent align="end" alignItemWithTrigger={false}>
                  <SelectItem value="system">{t("config.themes.system")}</SelectItem>
                  <SelectItem value="light">{t("config.themes.light")}</SelectItem>
                  <SelectItem value="dark">{t("config.themes.dark")}</SelectItem>
                </SelectContent>
              </Select>
            </SettingsRow>
          </SettingsCard>

          <SettingsSection heading={t("config.display")} description={t("config.displayHint")}>
            <SettingsCard>
              <SettingsRow
                id="collapse-thinking"
                highlighted={highlightedId === "collapse-thinking"}
                inlineOnMobile
                title={t("config.collapseThinking")}
                description={t("config.collapseThinkingHint")}
              >
                <Switch
                  aria-label={t("config.collapseThinking")}
                  checked={display.collapse_thinking}
                  onCheckedChange={(checked) => void saveDisplay("collapse_thinking", Boolean(checked))}
                />
              </SettingsRow>
              <SettingsRow
                id="collapse-tool-calls"
                highlighted={highlightedId === "collapse-tool-calls"}
                inlineOnMobile
                title={t("config.collapseToolCalls")}
                description={t("config.collapseToolCallsHint")}
              >
                <Switch
                  aria-label={t("config.collapseToolCalls")}
                  checked={display.collapse_tool_calls}
                  onCheckedChange={(checked) => void saveDisplay("collapse_tool_calls", Boolean(checked))}
                />
              </SettingsRow>
              <SettingsRow
                id="collapse-tool-results"
                highlighted={highlightedId === "collapse-tool-results"}
                inlineOnMobile
                title={t("config.collapseToolResults")}
                description={t("config.collapseToolResultsHint")}
              >
                <Switch
                  aria-label={t("config.collapseToolResults")}
                  checked={display.collapse_tool_results}
                  onCheckedChange={(checked) => void saveDisplay("collapse_tool_results", Boolean(checked))}
                />
              </SettingsRow>
              <SettingsRow
                id="show-tool-results"
                highlighted={highlightedId === "show-tool-results"}
                inlineOnMobile
                title={t("config.showToolResults")}
                description={t("config.showToolResultsHint")}
              >
                <Switch
                  aria-label={t("config.showToolResults")}
                  checked={!display.hide_tool_results}
                  onCheckedChange={(checked) => void saveDisplay("hide_tool_results", !checked)}
                />
              </SettingsRow>
            </SettingsCard>
          </SettingsSection>
        </>
      )}

      {!loading && !error && !searching && activeTab === "models" && (
        <>
          <SettingsCard>
            <SettingsRow
              id="active-model"
              highlighted={highlightedId === "active-model"}
              title={t("config.activeModel")}
              badge={
                <span
                  data-active-model
                  className="inline-flex items-center gap-1.5 rounded-md bg-secondary px-2 py-0.5 font-mono text-xs font-medium text-secondary-foreground break-all"
                >
                  {activeGroup ? (
                    <>
                      <span className="font-sans text-[11px] font-normal text-muted-foreground">
                        {t("config.groups")}
                      </span>
                      <span>{activeGroup.name}</span>
                    </>
                  ) : (
                    catalog.active_model ?? t("config.noModelSelected")
                  )}
                </span>
              }
              description={t("config.chooseModelBelow")}
            >
              <Button
                size="sm"
                variant="secondary"
                className="border border-border/60"
                onClick={() =>
                  void refreshCatalog()
                    .then(() => toast.success(t("config.catalogRefreshed")))
                    .catch((cause) => toast.error(String(cause)))
                }
              >
                <RefreshCw /> {t("config.refreshCatalog")}
              </Button>
            </SettingsRow>
          </SettingsCard>

          <ModelGroupsEditor
            providers={catalog.providers}
            models={catalog.models}
            groups={catalog.groups ?? []}
            activeModel={catalog.active_model}
            draft={groupDraft}
            onDraftChange={setGroupDraft}
            onSaved={refreshCatalog}
            onSetActive={setActiveModel}
          />

          <SettingsSection
            id="providers-section"
            heading={t("config.providers")}
            description={t("config.providersHint")}
          >
            <SettingsCard>
              {catalog.providers.length === 0 && (
                <SettingsEmptyRow>{t("config.noProviders")}</SettingsEmptyRow>
              )}
              {catalog.providers.map((provider) => {
                const open = expanded.has(provider.name);
                const models = modelsFor(provider.name);
                const token = catalog.openai_token;
                const configured = provider.provider_type === "openai" ? token?.present : Boolean(provider.api_key);
                const providerSettingId = `provider:${provider.name}`;
                return (
                  <div
                    key={provider.id}
                    data-setting-id={providerSettingId}
                    className={cn(highlightedId === providerSettingId && "bg-primary/8")}
                  >
                    <button
                      type="button"
                      className="flex w-full items-center gap-3 px-4 py-3.5 sm:px-5 text-left transition-colors hover:bg-accent/50 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
                      aria-expanded={open}
                      onClick={() =>
                        setExpanded((current) => {
                          const next = new Set(current);
                          if (next.has(provider.name)) next.delete(provider.name);
                          else next.add(provider.name);
                          return next;
                        })
                      }
                    >
                      <span className="min-w-0 flex-1">
                        <strong className="block truncate text-sm font-medium text-foreground">
                          {provider.name}
                        </strong>
                        <span className="mt-0.5 block text-xs text-muted-foreground">
                          {models.length} {models.length === 1 ? t("config.modelOne") : t("config.modelOther")} · {provider.provider_type}
                        </span>
                      </span>
                      <Badge variant={configured ? "secondary" : "outline"}>
                        {configured ? t("config.configured") : t("config.notConfigured")}
                      </Badge>
                      <ChevronDown
                        aria-hidden="true"
                        className={cn(
                          "size-4 shrink-0 text-muted-foreground transition-transform",
                          open && "rotate-180",
                        )}
                      />
                    </button>

                    {open && (
                      <div className="space-y-3 border-t border-border/50 bg-muted/20 px-4 py-4 sm:px-5 dark:bg-background/35">
                        {models.length > 0 ? (
                          <div className="overflow-hidden rounded-lg border border-border/70 bg-card divide-y divide-border/50">
                            {models.map((model) => {
                              const spec = `${provider.name}:${model.model_name}`;
                              return (
                                <div
                                  key={spec}
                                  className="flex flex-wrap items-center gap-2 px-3.5 py-2.5"
                                >
                                  <span
                                    className={cn(
                                      "text-xs",
                                      catalog.active_model === spec ? "text-primary" : "text-transparent",
                                    )}
                                  >
                                    ●
                                  </span>
                                  <span className="min-w-[8rem] flex-1 break-all text-sm font-medium">
                                    {model.model_name}
                                  </span>
                                  <span className="text-xs text-muted-foreground">
                                    {t("config.ctxCount", { count: model.context_length.toLocaleString() })}
                                  </span>
                                  <Button
                                    size="xs"
                                    variant={catalog.active_model === spec ? "secondary" : "outline"}
                                    disabled={catalog.active_model === spec}
                                    onClick={() => void setActiveModel(spec)}
                                  >
                                    {catalog.active_model === spec ? t("config.active") : t("config.activate")}
                                  </Button>
                                  {model.custom && (
                                    <>
                                      <Button
                                        size="xs"
                                        variant="ghost"
                                        onClick={() => {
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
                                        }}
                                      >
                                        {t("config.edit")}
                                      </Button>
                                      <Button
                                        size="xs"
                                        variant={confirmDelete === spec ? "destructive" : "ghost"}
                                        onClick={() => void deleteModel(provider.name, model.model_name)}
                                      >
                                        {confirmDelete === spec ? t("config.confirm") : t("config.delete")}
                                      </Button>
                                    </>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        ) : (
                          <p className="text-xs text-muted-foreground">{t("config.noModels")}</p>
                        )}

                        <div className="flex flex-wrap gap-2">
                          {provider.provider_type !== "openai" && (
                            <Button
                              size="sm"
                              variant="secondary"
                              className="border border-border/60"
                              onClick={() => {
                                const opening = credentialProvider !== provider.name;
                                setCredentialProvider(opening ? provider.name : "");
                                if (opening) {
                                  const isOAuthBlob =
                                    provider.provider_type === "gemini" &&
                                    provider.api_key.trim().startsWith("{");
                                  setApiKey(isOAuthBlob ? "" : provider.api_key);
                                  setBaseUrl(
                                    isOAuthBlob
                                      ? "https://generativelanguage.googleapis.com"
                                      : provider.base_url,
                                  );
                                  if (provider.provider_type === "gemini") setGeminiOAuthOpen(false);
                                }
                              }}
                            >
                              {provider.api_key ? t("config.editApiKey") : t("config.addApiKey")}
                            </Button>
                          )}
                          <Button
                            size="sm"
                            variant="outline"
                            onClick={() =>
                              setModelForm(
                                modelForm?.provider_name === provider.name && !modelForm.original_model_name
                                  ? null
                                  : newModelDraft(provider.name),
                              )
                            }
                          >
                            {modelForm?.provider_name === provider.name && !modelForm.original_model_name
                              ? t("config.cancelAdd")
                              : t("config.addModel")}
                          </Button>
                          {supportsRemoteCatalog(provider.provider_type) && (
                            <Button
                              size="sm"
                              variant="outline"
                              disabled={catalogBusy === provider.name}
                              onClick={() => void fetchCatalog(provider)}
                            >
                              {catalogBusy === provider.name ? t("config.fetching") : t("config.fetchCatalog")}
                            </Button>
                          )}
                        </div>

                        {provider.provider_type === "openai" && (
                          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/60 bg-card px-3.5 py-2.5 text-xs text-muted-foreground">
                            <span>
                              {!token?.present
                                ? t("config.chatgpt.notSignedIn")
                                : token.expired
                                  ? t("config.chatgpt.tokenExpired")
                                  : t("config.chatgpt.tokenActive")}
                            </span>
                            <div className="flex items-center gap-2">
                              {chatgptAuthUrl ? (
                                <a
                                  className={buttonVariants({ size: "xs", variant: "secondary" })}
                                  href={chatgptAuthUrl}
                                  target="_blank"
                                  rel="noreferrer"
                                >
                                  {t("config.chatgpt.openAuthorization")}
                                </a>
                              ) : (
                                <Button size="xs" variant="secondary" onClick={() => void chatgptLogin()}>
                                  {t("config.chatgpt.login")}
                                </Button>
                              )}
                              <Button size="xs" variant="outline" onClick={() => void refreshChatgpt()}>
                                {t("config.chatgpt.refreshToken")}
                              </Button>
                            </div>
                          </div>
                        )}

                        {provider.provider_type === "gemini" && (() => {
                          const geminiToken = catalog.gemini_token;
                          const detailParts = [
                            geminiToken?.oauth_type,
                            geminiToken?.project_id,
                            geminiToken?.tier_id,
                          ].filter(Boolean);
                          return (
                            <div className="space-y-2.5">
                              <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/60 bg-card px-3.5 py-2.5 text-xs text-muted-foreground">
                                <span>
                                  {!geminiToken?.present
                                    ? t("config.gemini.notSignedIn")
                                    : geminiToken.expired
                                      ? t("config.gemini.tokenExpired")
                                      : t("config.gemini.tokenActive")}
                                  {detailParts.length > 0 ? ` (${detailParts.join(" · ")})` : ""}
                                </span>
                                <div className="flex items-center gap-2">
                                  <Button
                                    size="xs"
                                    variant="secondary"
                                    onClick={() => {
                                      setCredentialProvider("");
                                      setGeminiOAuthOpen((prev) => !prev);
                                    }}
                                  >
                                    {geminiToken?.present
                                      ? t("config.gemini.reauth")
                                      : t("config.gemini.oauthLogin")}
                                  </Button>
                                  {geminiToken?.present && (
                                    <Button
                                      size="xs"
                                      variant="outline"
                                      onClick={() => void refreshGemini()}
                                    >
                                      {t("config.gemini.refreshToken")}
                                    </Button>
                                  )}
                                </div>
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
                                />
                              )}
                            </div>
                          );
                        })()}

                        {credentialProvider === provider.name && (
                          <form
                            className="grid gap-3 rounded-lg border border-border/70 bg-card p-4"
                            onSubmit={(event) => {
                              event.preventDefault();
                              void saveProvider(provider.name);
                            }}
                          >
                            <Field label={t("config.apiKey")}>
                              <Input
                                type="password"
                                value={apiKey}
                                onChange={(event) => setApiKey(event.target.value)}
                              />
                            </Field>
                            <Field label={t("config.baseUrl")}>
                              <Input
                                value={baseUrl}
                                onChange={(event) => setBaseUrl(event.target.value)}
                              />
                            </Field>
                            <div className="flex justify-end gap-2">
                              <Button
                                type="button"
                                size="sm"
                                variant="ghost"
                                onClick={() => setCredentialProvider("")}
                              >
                                {t("config.cancel")}
                              </Button>
                              <Button type="submit" size="sm">
                                {t("config.save")}
                              </Button>
                            </div>
                          </form>
                        )}

                        {modelForm?.provider_name === provider.name && (
                          <form
                            className="grid gap-3 rounded-lg border border-border/70 bg-card p-4"
                            onSubmit={(event) => {
                              event.preventDefault();
                              void saveModel();
                            }}
                          >
                            <h4 className="text-sm font-medium">
                              {modelForm.original_model_name
                                ? t("config.editModel", { name: modelForm.original_model_name })
                                : t("config.addCustomModel")}
                            </h4>
                            <div className="grid gap-3 md:grid-cols-2">
                              <Field label={t("config.modelName")}>
                                <Input
                                  value={modelForm.model_name}
                                  onChange={(event) =>
                                    setModelForm({ ...modelForm, model_name: event.target.value })
                                  }
                                />
                              </Field>
                              <Field label={t("config.contextLength")}>
                                <Input
                                  type="number"
                                  value={modelForm.context_length}
                                  onChange={(event) =>
                                    setModelForm({ ...modelForm, context_length: event.target.value })
                                  }
                                />
                              </Field>
                              <Field label={t("config.maxOutput")}>
                                <Input
                                  type="number"
                                  value={modelForm.max_output_tokens}
                                  onChange={(event) =>
                                    setModelForm({ ...modelForm, max_output_tokens: event.target.value })
                                  }
                                />
                              </Field>
                              <Field label={t("config.inputPrice")}>
                                <Input
                                  type="number"
                                  value={modelForm.input_token_price}
                                  onChange={(event) =>
                                    setModelForm({ ...modelForm, input_token_price: event.target.value })
                                  }
                                />
                              </Field>
                              <Field label={t("config.outputPrice")}>
                                <Input
                                  type="number"
                                  value={modelForm.output_token_price}
                                  onChange={(event) =>
                                    setModelForm({ ...modelForm, output_token_price: event.target.value })
                                  }
                                />
                              </Field>
                            </div>
                            <div className="grid gap-2 sm:grid-cols-2">
                              <SwitchOption
                                label={t("config.vision")}
                                checked={modelForm.vision_ability}
                                onChange={(checked) =>
                                  setModelForm({ ...modelForm, vision_ability: checked })
                                }
                              />
                              <SwitchOption
                                label={t("config.functionCalling")}
                                checked={modelForm.supports_function_calling}
                                onChange={(checked) =>
                                  setModelForm({ ...modelForm, supports_function_calling: checked })
                                }
                              />
                              <SwitchOption
                                label={t("config.streaming")}
                                checked={modelForm.supports_streaming}
                                onChange={(checked) =>
                                  setModelForm({ ...modelForm, supports_streaming: checked })
                                }
                              />
                              <SwitchOption
                                label={t("config.thinkingSupport")}
                                checked={modelForm.supports_thinking}
                                onChange={(checked) =>
                                  setModelForm({ ...modelForm, supports_thinking: checked })
                                }
                              />
                              <SwitchOption
                                label={t("config.thinkingEnabled")}
                                checked={modelForm.thinking_enabled}
                                onChange={(checked) =>
                                  setModelForm({ ...modelForm, thinking_enabled: checked })
                                }
                              />
                            </div>
                            <div className="flex justify-end gap-2">
                              <Button
                                type="button"
                                variant="ghost"
                                size="sm"
                                onClick={() => setModelForm(null)}
                              >
                                {t("config.cancel")}
                              </Button>
                              <Button type="submit" size="sm">
                                {t("config.saveModel")}
                              </Button>
                            </div>
                          </form>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </SettingsCard>
          </SettingsSection>
        </>
      )}

      {!loading && !error && !searching && activeTab === "agent" && (
        <>
          <SettingsCard>
            <SettingsRow
              title={t("config.activeAgent")}
              badge={<Badge variant="secondary">{activeAgent || t("config.noAgent")}</Badge>}
              description={activeAgent ? t("config.activeAgentHint") : t("config.selectAgentHint")}
            />
          </SettingsCard>

          {activeAgent && (
            <SettingsSection heading={t("config.agentBehaviorSection")}>
              <SettingsCard>
                <SettingsRow
                  id="agent-use-memory"
                  highlighted={highlightedId === "agent-use-memory"}
                  title={t("config.useMemory")}
                  badge={
                    <Badge variant="outline" className="text-[11px] font-normal">
                      {effective?.use_memory ? t("config.effectiveOn") : t("config.effectiveOff")}
                    </Badge>
                  }
                  description={t("config.useMemoryHint")}
                >
                  <div className="inline-flex rounded-md bg-secondary p-0.5">
                    {(["inherit", "on", "off"] as const).map((option) =>
                      runtimeOption("use_memory", option),
                    )}
                  </div>
                </SettingsRow>

                <SettingsRow
                  id="agent-generate-memory"
                  highlighted={highlightedId === "agent-generate-memory"}
                  title={t("config.generateMemory")}
                  badge={
                    <Badge variant="outline" className="text-[11px] font-normal">
                      {effective?.generate_memory ? t("config.effectiveOn") : t("config.effectiveOff")}
                    </Badge>
                  }
                  description={t("config.generateMemoryHint")}
                >
                  <div className="inline-flex rounded-md bg-secondary p-0.5">
                    {(["inherit", "on", "off"] as const).map((option) =>
                      runtimeOption("generate_memory", option),
                    )}
                  </div>
                </SettingsRow>

                <SettingsRow
                  id="agent-reasoning-effort"
                  highlighted={highlightedId === "agent-reasoning-effort"}
                  title={t("config.reasoningEffort")}
                  badge={
                    <Badge variant="outline" className="text-[11px] font-normal">
                      {effective?.reasoning_effort
                        ? t("config.effectiveValue", { value: effective.reasoning_effort })
                        : t("config.effectiveModelDefault")}
                    </Badge>
                  }
                  description={t("config.reasoningEffortHint")}
                >
                  <Select
                    value={runtime.reasoning_effort ?? "__inherit__"}
                    onValueChange={(value) => {
                      if (!value) return;
                      setRuntime({
                        ...runtime,
                        reasoning_effort: (value === "__inherit__"
                          ? null
                          : value) as AgentRuntimeOverrides["reasoning_effort"],
                      });
                    }}
                  >
                    <SelectTrigger aria-label={t("config.reasoningEffort")} className="min-w-36">
                      <SelectValue>
                        {() => runtime.reasoning_effort ?? t("config.inherit")}
                      </SelectValue>
                    </SelectTrigger>
                    <SelectContent align="end" alignItemWithTrigger={false}>
                      {[
                        "__inherit__",
                        "none",
                        "minimal",
                        "low",
                        "medium",
                        "high",
                        "xhigh",
                        "max",
                        "ultra",
                      ].map((value) => (
                        <SelectItem key={value} value={value}>
                          {value === "__inherit__" ? t("config.inherit") : value}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </SettingsRow>

                <SettingsCardFooter>
                  <Button variant="ghost" size="sm" onClick={() => setRuntime({})}>
                    {t("config.allInherit")}
                  </Button>
                  <Button size="sm" disabled={runtimeSaving} onClick={() => void saveRuntime()}>
                    {runtimeSaving ? t("config.saving") : t("config.save")}
                  </Button>
                </SettingsCardFooter>
              </SettingsCard>
            </SettingsSection>
          )}
        </>
      )}

      {!loading && !error && !searching && activeTab === "embedding" && (
        <form
          className="space-y-6"
          onSubmit={(event) => {
            event.preventDefault();
            void saveEmbedding();
          }}
        >
          <SettingsCard>
            <SettingsRow
              id="embedding-enabled"
              highlighted={highlightedId === "embedding-enabled"}
              inlineOnMobile
              title={t("config.embeddingModel")}
              badge={
                <Badge variant={embedding.enabled ? "secondary" : "outline"}>
                  {embedding.enabled ? t("config.enabled") : t("config.disabled")}
                </Badge>
              }
              description={t("config.embeddingHint")}
            >
              <Switch
                aria-label={t("config.enabledLabel")}
                checked={embedding.enabled}
                onCheckedChange={(checked) =>
                  setEmbedding({ ...embedding, enabled: Boolean(checked) })
                }
              />
            </SettingsRow>
          </SettingsCard>

          <SettingsSection heading={t("config.embeddingServiceSection")}>
            <SettingsCard>
              <SettingsRow
                title={t("config.baseUrl")}
                description={t("config.embeddingBaseUrlHint")}
              >
                <Input
                  aria-label={t("config.baseUrl")}
                  className="w-full sm:w-72"
                  value={embedding.base_url}
                  onChange={(event) => setEmbedding({ ...embedding, base_url: event.target.value })}
                />
              </SettingsRow>
              <SettingsRow title={t("config.model")} description={t("config.embeddingModelNameHint")}>
                <Input
                  aria-label={t("config.model")}
                  className="w-full sm:w-72"
                  value={embedding.model}
                  onChange={(event) => setEmbedding({ ...embedding, model: event.target.value })}
                />
              </SettingsRow>
              <SettingsRow title={t("config.batchSize")} description={t("config.batchSizeHint")}>
                <Input
                  aria-label={t("config.batchSize")}
                  className="w-28"
                  type="number"
                  min={1}
                  value={embedding.batch_size}
                  onChange={(event) =>
                    setEmbedding({ ...embedding, batch_size: Number(event.target.value) })
                  }
                />
              </SettingsRow>
              <SettingsRow
                title={t("config.timeoutSeconds")}
                description={t("config.timeoutSecondsHint")}
              >
                <Input
                  aria-label={t("config.timeoutSeconds")}
                  className="w-28"
                  type="number"
                  min={1}
                  value={embedding.timeout_secs}
                  onChange={(event) =>
                    setEmbedding({ ...embedding, timeout_secs: Number(event.target.value) })
                  }
                />
              </SettingsRow>
              <SettingsCardFooter>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => void loadAll(activeAgent)}
                >
                  {t("config.reload")}
                </Button>
                <Button type="submit" size="sm" disabled={embeddingSaving}>
                  {embeddingSaving ? t("config.saving") : t("config.save")}
                </Button>
              </SettingsCardFooter>
            </SettingsCard>
          </SettingsSection>
        </form>
      )}

      {!loading && !error && !searching && activeTab === "acp" && (
        <div data-settings-block="acp">
          <SettingsSection
            heading={t("config.tabs.acpHarnesses")}
            description={t("config.acpHint")}
          >
            <AcpHarnessesView embedded />
          </SettingsSection>
        </div>
      )}

      {!loading && !error && !searching && activeTab === "acp-mcp" && (
        <div data-settings-block="acp-mcp">
          <SettingsSection
            heading={t("config.tabs.acpMcp")}
            description={t("config.acpMcpHint")}
          >
            <AcpMcpPanel embedded />
          </SettingsSection>
        </div>
      )}

      {!loading && !error && !searching && activeTab === "acp-skills" && (
        <div data-settings-block="acp-skills">
          <SettingsSection
            heading={t("config.tabs.acpSkills")}
            description={t("config.acpSkillsHint")}
          >
            <AcpSkillsPanel />
          </SettingsSection>
        </div>
      )}

      {!loading && !error && !searching && activeTab === "acp-usage" && (
        <div data-settings-block="acp-usage">
          <SettingsSection
            heading={t("config.tabs.acpUsage")}
            description={t("config.acpUsageHint")}
          >
            <AcpUsageSettings />
          </SettingsSection>
        </div>
      )}
    </SettingsShell>
  );
}
