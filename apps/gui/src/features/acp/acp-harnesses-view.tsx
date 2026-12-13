import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  CheckCircle2,
  Globe,
  Pencil,
  Play,
  Plus,
  Radar,
  RefreshCw,
  Search,
  Sparkles,
  Terminal,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { ScrollArea } from "@/components/ui/scroll-area";
import { cn } from "@/lib/utils";
import {
  createAcpHarness,
  deleteAcpHarness,
  discoverAcpHarnesses,
  fetchAcpRegistry,
  probeAcpDraft,
  probeAcpHarness,
  updateAcpHarness,
} from "./acp-api";
import {
  ensureAcpLoaded,
  refreshAcpOverview,
  useAcpState,
} from "./acp-store";
import { NewAcpSessionDialog } from "./acp-sidebar";
import type {
  HarnessConfig,
  HarnessInput,
  HarnessPreset,
  PermissionMode,
  ProbeResult,
  RegistryAgentEntry,
} from "./acp-types";

type CatalogTab = "detected" | "all" | "flagship" | "coding" | "ecosystem" | "registry";

type EnvRow = { key: string; value: string };

type HarnessDraft = {
  id: string | null;
  name: string;
  preset: string | null;
  command: string;
  argsText: string;
  envRows: EnvRow[];
  envRemoveText: string;
  defaultCwd: string;
  authMethod: string;
  permissionMode: PermissionMode;
  attachMcp: boolean;
  enabled: boolean;
};

const selectClass =
  "h-8 w-full rounded-md border border-input bg-background px-2 text-sm";

function emptyDraft(): HarnessDraft {
  return {
    id: null,
    name: "",
    preset: "custom",
    command: "",
    argsText: "",
    envRows: [],
    envRemoveText: "",
    defaultCwd: "",
    authMethod: "",
    permissionMode: "ask",
    attachMcp: true,
    enabled: true,
  };
}

function draftFromPreset(preset: HarnessPreset, useFallback: boolean): HarnessDraft {
  const command =
    useFallback && preset.fallback_command ? preset.fallback_command : preset.command;
  const args =
    useFallback && preset.fallback_command ? preset.fallback_args : preset.args;
  return {
    id: null,
    name: preset.name,
    preset: preset.id,
    command,
    argsText: args.join("\n"),
    envRows: Object.entries(preset.env).map(([key, value]) => ({ key, value })),
    envRemoveText: preset.env_remove.join(", "),
    defaultCwd: "",
    authMethod: "",
    permissionMode: "ask",
    attachMcp: true,
    enabled: true,
  };
}

function draftFromRegistry(entry: RegistryAgentEntry): HarnessDraft {
  return {
    id: null,
    name: entry.name,
    preset: entry.id,
    command: entry.command ?? "",
    argsText: entry.args.join("\n"),
    envRows: Object.entries(entry.env).map(([key, value]) => ({ key, value })),
    envRemoveText: "",
    defaultCwd: "",
    authMethod: "",
    permissionMode: "ask",
    attachMcp: true,
    enabled: true,
  };
}

function draftFromHarness(h: HarnessConfig): HarnessDraft {
  return {
    id: h.id,
    name: h.name,
    preset: h.preset ?? null,
    command: h.command,
    argsText: h.args.join("\n"),
    envRows: Object.entries(h.env).map(([key, value]) => ({ key, value })),
    envRemoveText: h.env_remove.join(", "),
    defaultCwd: h.default_cwd ?? "",
    authMethod: h.auth_method ?? "",
    permissionMode: h.permission_mode,
    attachMcp: h.attach_mcp,
    enabled: h.enabled,
  };
}

function draftToInput(draft: HarnessDraft): HarnessInput {
  const args = draft.argsText
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  const env: Record<string, string> = {};
  for (const row of draft.envRows) {
    const key = row.key.trim();
    if (key) env[key] = row.value;
  }
  const env_remove = draft.envRemoveText
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  return {
    name: draft.name.trim(),
    preset: draft.preset,
    command: draft.command.trim(),
    args,
    env,
    env_remove,
    default_cwd: draft.defaultCwd.trim() || null,
    auth_method: draft.authMethod.trim() || null,
    permission_mode: draft.permissionMode,
    attach_mcp: draft.attachMcp,
    enabled: draft.enabled,
  };
}

function ProbeResultPanel({
  result,
  onPickAuthMethod,
}: {
  result: ProbeResult;
  onPickAuthMethod?: (id: string) => void;
}) {
  const { t } = useTranslation("acp");
  const caps = result.capabilities;
  const capBadges: string[] = [];
  if (caps) {
    if (caps.mcp_http) capBadges.push("HTTP MCP");
    if (caps.mcp_sse) capBadges.push("SSE MCP");
    if (caps.load_session) capBadges.push("loadSession");
    if (caps.resume_session) capBadges.push("resume");
    if (caps.close_session) capBadges.push("close");
    if (caps.fork_session) capBadges.push("fork");
    if (caps.additional_directories) capBadges.push("additionalDirs");
    if (caps.prompt_image) capBadges.push("image");
    if (caps.prompt_embedded_context) capBadges.push("embeddedContext");
  }

  return (
    <div
      className={cn(
        "space-y-2 rounded-lg border p-3 text-xs",
        result.ok
          ? "border-emerald-500/40 bg-emerald-500/5"
          : "border-destructive/40 bg-destructive/5",
      )}
    >
      <div className="flex flex-wrap items-center gap-2">
        {result.ok ? (
          <CheckCircle2 className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
        ) : (
          <XCircle className="size-4 shrink-0 text-destructive" />
        )}
        <span className="font-medium">
          {result.ok
            ? t("harnesses.probeOk", {
                version: result.protocol_version ?? 1,
                ms: result.latency_ms,
              })
            : t("harnesses.probeFail", { ms: result.latency_ms })}
        </span>
        {result.agent_info && (
          <Badge variant="secondary" className="text-[11px]">
            {result.agent_info.title || result.agent_info.name}
            {result.agent_info.version ? ` v${result.agent_info.version}` : ""}
          </Badge>
        )}
      </div>

      {result.error && (
        <p className="font-mono text-destructive break-all">{result.error}</p>
      )}

      {capBadges.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-muted-foreground">
            {t("harnesses.probeCapabilities")}:
          </span>
          {capBadges.map((cap) => (
            <Badge key={cap} variant="outline" className="text-[10px] font-mono">
              {cap}
            </Badge>
          ))}
        </div>
      )}

      {result.auth_methods.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-muted-foreground">
            {t("harnesses.probeAuthMethods")}:
          </span>
          {result.auth_methods.map((method) =>
            onPickAuthMethod ? (
              <button
                key={method.id}
                type="button"
                title={method.description ?? method.id}
                onClick={() => onPickAuthMethod(method.id)}
                className="rounded border bg-background px-1.5 py-0.5 font-mono text-[10px] hover:border-primary hover:text-primary"
              >
                {method.name} ({method.id})
              </button>
            ) : (
              <Badge
                key={method.id}
                variant="outline"
                title={method.description ?? method.id}
                className="text-[10px]"
              >
                {method.name}
              </Badge>
            ),
          )}
        </div>
      )}

      {result.stderr.length > 0 && (
        <details className="rounded border bg-background/70 p-2">
          <summary className="cursor-pointer font-medium text-muted-foreground">
            {t("harnesses.probeStderr", { count: result.stderr.length })}
          </summary>
          <pre className="mt-1.5 max-h-40 overflow-auto font-mono text-[11px] whitespace-pre-wrap text-muted-foreground">
            {result.stderr.join("\n")}
          </pre>
        </details>
      )}
    </div>
  );
}

/** `embedded`: rendered as a Settings panel tab, which owns the outer scroll. */
export function AcpHarnessesView({ embedded = false }: { embedded?: boolean }) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();

  const [catalogTab, setCatalogTab] = useState<CatalogTab>("flagship");
  const [query, setQuery] = useState("");
  const [registryEntries, setRegistryEntries] = useState<RegistryAgentEntry[]>([]);
  const [registryLoaded, setRegistryLoaded] = useState(false);
  const [registryLoading, setRegistryLoading] = useState(false);
  const [registryError, setRegistryError] = useState<string | null>(null);

  const [draft, setDraft] = useState<HarnessDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [discovering, setDiscovering] = useState(false);
  const [quickAddingId, setQuickAddingId] = useState<string | null>(null);
  const [probingId, setProbingId] = useState<string | null>(null);
  const [probeResults, setProbeResults] = useState<Record<string, ProbeResult>>({});
  const [draftProbe, setDraftProbe] = useState<ProbeResult | null>(null);
  const [draftProbing, setDraftProbing] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [launchHarnessId, setLaunchHarnessId] = useState<string | undefined>(undefined);
  const [newSessionOpen, setNewSessionOpen] = useState(false);

  useEffect(() => {
    ensureAcpLoaded();
  }, []);

  const configuredPresetIds = useMemo(
    () => new Set(acp.harnesses.map((h) => h.preset).filter(Boolean)),
    [acp.harnesses],
  );

  const detectedCount = useMemo(
    () =>
      acp.presets.filter(
        (p) => p.detected || (p.availability === "fallback" && p.host_cli_detected),
      ).length,
    [acp.presets],
  );

  const loadRegistry = async (refresh = false) => {
    setRegistryLoading(true);
    setRegistryError(null);
    try {
      const list = await fetchAcpRegistry(refresh);
      setRegistryEntries(list);
      setRegistryLoaded(true);
    } catch (cause) {
      setRegistryError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setRegistryLoading(false);
    }
  };

  useEffect(() => {
    if (catalogTab === "registry" && !registryLoaded && !registryLoading) {
      void loadRegistry(false);
    }
  }, [catalogTab, registryLoaded, registryLoading]);

  const filteredPresets = useMemo(() => {
    const q = query.trim().toLowerCase();
    return acp.presets.filter((preset) => {
      if (catalogTab === "detected") {
        const ready =
          preset.detected ||
          (preset.availability === "fallback" && preset.host_cli_detected);
        if (!ready) return false;
      } else if (
        catalogTab === "flagship" ||
        catalogTab === "coding" ||
        catalogTab === "ecosystem"
      ) {
        if (preset.category !== catalogTab) return false;
      }
      if (!q) return true;
      return (
        preset.name.toLowerCase().includes(q) ||
        preset.id.toLowerCase().includes(q) ||
        preset.command.toLowerCase().includes(q) ||
        preset.description.toLowerCase().includes(q)
      );
    });
  }, [acp.presets, catalogTab, query]);

  const filteredRegistry = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return registryEntries;
    return registryEntries.filter(
      (entry) =>
        entry.name.toLowerCase().includes(q) ||
        entry.id.toLowerCase().includes(q) ||
        entry.description.toLowerCase().includes(q) ||
        (entry.command ?? "").toLowerCase().includes(q),
    );
  }, [registryEntries, query]);

  const handleDiscover = async () => {
    if (discovering) return;
    setDiscovering(true);
    try {
      const result = await discoverAcpHarnesses();
      await refreshAcpOverview();
      if (result.added.length > 0) {
        toast.success(
          t("harnesses.discoveredToast", {
            scanned: result.scanned,
            added: result.added.length,
            skipped: result.skipped_existing.length,
          }),
        );
      } else {
        toast.message(t("harnesses.discoveredNone", { scanned: result.scanned }));
      }
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDiscovering(false);
    }
  };

  const handleQuickAddPreset = async (preset: HarnessPreset, useFallback: boolean) => {
    setQuickAddingId(preset.id);
    try {
      const saved = await createAcpHarness(draftToInput(draftFromPreset(preset, useFallback)));
      await refreshAcpOverview();
      toast.success(t("harnesses.saved", { name: saved.name }));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setQuickAddingId(null);
    }
  };

  const handleSave = async () => {
    if (!draft || saving) return;
    const input = draftToInput(draft);
    if (!input.name || !input.command) {
      toast.error("Name and command are required");
      return;
    }
    setSaving(true);
    try {
      const saved = draft.id
        ? await updateAcpHarness(draft.id, input)
        : await createAcpHarness(input);
      await refreshAcpOverview();
      toast.success(t("harnesses.saved", { name: saved.name }));
      setDraft(null);
      setDraftProbe(null);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const handleProbeSaved = async (id: string) => {
    setProbingId(id);
    try {
      const res = await probeAcpHarness(id);
      setProbeResults((prev) => ({ ...prev, [id]: res }));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setProbingId(null);
    }
  };

  const handleProbeDraft = async () => {
    if (!draft || draftProbing) return;
    setDraftProbing(true);
    try {
      const res = await probeAcpDraft(draftToInput(draft));
      setDraftProbe(res);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDraftProbing(false);
    }
  };

  const handleDelete = async (id: string) => {
    if (confirmDeleteId !== id) {
      setConfirmDeleteId(id);
      return;
    }
    try {
      await deleteAcpHarness(id);
      await refreshAcpOverview();
      setConfirmDeleteId(null);
      if (draft?.id === id) setDraft(null);
      toast.success(t("harnesses.deleted"));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const HeadingTag = embedded ? "h2" : "h1";
  const body = (
    <div
      className={
        embedded
          ? "flex flex-col gap-6"
          : "mx-auto flex w-full max-w-5xl flex-col gap-6 p-4 sm:p-6"
      }
    >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <HeadingTag
              className={cn(
                "flex items-center gap-2 font-semibold",
                embedded ? "text-base" : "text-lg",
              )}
            >
              <Terminal className={cn("text-primary", embedded ? "size-4" : "size-5")} />
              {t("harnesses.title")}
            </HeadingTag>
            <p className="text-xs text-muted-foreground">{t("harnesses.subtitle")}</p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              size="sm"
              variant="secondary"
              disabled={discovering}
              onClick={() => void handleDiscover()}
            >
              <Radar className={cn("size-3.5", discovering && "animate-spin")} />
              {discovering ? t("harnesses.scanning") : t("harnesses.scanLocal")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              onClick={() => void refreshAcpOverview()}
            >
              <RefreshCw className={cn("size-3.5", acp.loading && "animate-spin")} />
              {t("sidebar.refresh")}
            </Button>
            <Button
              size="sm"
              onClick={() => {
                setDraft(emptyDraft());
                setDraftProbe(null);
              }}
            >
              <Plus className="size-3.5" />
              {t("harnesses.addCustom")}
            </Button>
          </div>
        </div>

        {/* Create / Edit Form */}
        {draft && (
          <Card className="space-y-4 border-primary/40 p-4">
            <div className="flex items-center justify-between gap-2">
              <h2 className="text-sm font-semibold">
                {draft.id
                  ? t("harnesses.formEditTitle", { name: draft.name })
                  : t("harnesses.formCreateTitle")}
              </h2>
              <Button
                size="icon-sm"
                variant="ghost"
                onClick={() => {
                  setDraft(null);
                  setDraftProbe(null);
                }}
              >
                <X className="size-4" />
              </Button>
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <label className="grid gap-1">
                <span className="text-xs text-muted-foreground">
                  {t("harnesses.name")}
                </span>
                <Input
                  value={draft.name}
                  onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                  placeholder={t("harnesses.namePlaceholder")}
                />
              </label>

              <label className="grid gap-1">
                <span className="text-xs text-muted-foreground">
                  {t("harnesses.command")}
                </span>
                <Input
                  value={draft.command}
                  onChange={(e) => setDraft({ ...draft, command: e.target.value })}
                  placeholder={t("harnesses.commandPlaceholder")}
                  className="font-mono text-xs"
                />
              </label>
            </div>

            <div className="grid gap-3 sm:grid-cols-2">
              <label className="grid gap-1">
                <span className="text-xs text-muted-foreground">
                  {t("harnesses.args")}
                </span>
                <Textarea
                  rows={3}
                  value={draft.argsText}
                  onChange={(e) => setDraft({ ...draft, argsText: e.target.value })}
                  placeholder={t("harnesses.argsPlaceholder")}
                  className="font-mono text-xs"
                />
              </label>

              <div className="grid gap-3">
                <label className="grid gap-1">
                  <span className="text-xs text-muted-foreground">
                    {t("harnesses.defaultCwd")}
                  </span>
                  <Input
                    value={draft.defaultCwd}
                    onChange={(e) =>
                      setDraft({ ...draft, defaultCwd: e.target.value })
                    }
                    placeholder={t("harnesses.defaultCwdPlaceholder")}
                    className="font-mono text-xs"
                  />
                </label>

                <label className="grid gap-1">
                  <span className="text-xs text-muted-foreground">
                    {t("harnesses.authMethod")}
                  </span>
                  <Input
                    value={draft.authMethod}
                    onChange={(e) =>
                      setDraft({ ...draft, authMethod: e.target.value })
                    }
                    placeholder={t("harnesses.authMethodPlaceholder")}
                    className="font-mono text-xs"
                  />
                </label>
              </div>
            </div>

            <label className="grid gap-1">
              <span className="text-xs text-muted-foreground">
                {t("harnesses.permissionMode")}
              </span>
              <select
                className={selectClass}
                value={draft.permissionMode}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    permissionMode: e.target.value as PermissionMode,
                  })
                }
              >
                <option value="ask">{t("permissions.ask")}</option>
                <option value="auto_allow_workspace">
                  {t("permissions.auto_allow_workspace")}
                </option>
                <option value="auto_allow_all">
                  {t("permissions.auto_allow_all")}
                </option>
              </select>
            </label>

            {/* Environment Variables */}
            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs text-muted-foreground">
                  {t("harnesses.env")}
                </span>
                <Button
                  size="xs"
                  variant="outline"
                  onClick={() =>
                    setDraft({
                      ...draft,
                      envRows: [...draft.envRows, { key: "", value: "" }],
                    })
                  }
                >
                  <Plus className="size-3" />
                  {t("harnesses.addEnv")}
                </Button>
              </div>
              {draft.envRows.map((row, idx) => (
                <div key={idx} className="flex items-center gap-2">
                  <Input
                    value={row.key}
                    placeholder={t("harnesses.envKeyPlaceholder")}
                    className="font-mono text-xs"
                    onChange={(e) => {
                      const next = [...draft.envRows];
                      next[idx] = { ...row, key: e.target.value };
                      setDraft({ ...draft, envRows: next });
                    }}
                  />
                  <Input
                    value={row.value}
                    placeholder={t("harnesses.envValPlaceholder")}
                    className="font-mono text-xs"
                    onChange={(e) => {
                      const next = [...draft.envRows];
                      next[idx] = { ...row, value: e.target.value };
                      setDraft({ ...draft, envRows: next });
                    }}
                  />
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    onClick={() =>
                      setDraft({
                        ...draft,
                        envRows: draft.envRows.filter((_, i) => i !== idx),
                      })
                    }
                  >
                    <X className="size-3.5" />
                  </Button>
                </div>
              ))}
            </div>

            <label className="grid gap-1">
              <span className="text-xs text-muted-foreground">
                {t("harnesses.envRemove")}
              </span>
              <Input
                value={draft.envRemoveText}
                onChange={(e) =>
                  setDraft({ ...draft, envRemoveText: e.target.value })
                }
                placeholder={t("harnesses.envRemovePlaceholder")}
                className="font-mono text-xs"
              />
            </label>

            <div className="flex flex-wrap gap-4 text-sm">
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={draft.attachMcp}
                  onChange={(e) =>
                    setDraft({ ...draft, attachMcp: e.target.checked })
                  }
                  className="size-4 accent-[var(--primary)]"
                />
                <span>{t("harnesses.attachMcp")}</span>
              </label>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={draft.enabled}
                  onChange={(e) =>
                    setDraft({ ...draft, enabled: e.target.checked })
                  }
                  className="size-4 accent-[var(--primary)]"
                />
                <span>{t("harnesses.enabled")}</span>
              </label>
            </div>

            {draftProbe && (
              <ProbeResultPanel
                result={draftProbe}
                onPickAuthMethod={(id) =>
                  setDraft((cur) => (cur ? { ...cur, authMethod: id } : cur))
                }
              />
            )}

            <div className="flex flex-wrap items-center justify-end gap-2 border-t pt-3">
              <Button
                size="sm"
                variant="outline"
                disabled={draftProbing || !draft.command.trim()}
                onClick={() => void handleProbeDraft()}
              >
                <Activity className="size-3.5" />
                {draftProbing ? t("harnesses.probing") : t("harnesses.probe")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => {
                  setDraft(null);
                  setDraftProbe(null);
                }}
              >
                {t("harnesses.cancel")}
              </Button>
              <Button
                size="sm"
                disabled={saving || !draft.name.trim() || !draft.command.trim()}
                onClick={() => void handleSave()}
              >
                {saving ? t("harnesses.saving") : t("harnesses.save")}
              </Button>
            </div>
          </Card>
        )}

        {/* Configured Harnesses */}
        <section className="space-y-2.5">
          <h2 className="text-sm font-semibold">
            {t("harnesses.configuredTitle")} ({acp.harnesses.length})
          </h2>

          {acp.harnesses.length === 0 ? (
            <Card className="p-4 text-sm text-muted-foreground">
              {t("harnesses.empty")}
            </Card>
          ) : (
            <div className="flex flex-col gap-3">
              {acp.harnesses.map((h) => {
                const probe = probeResults[h.id];
                return (
                  <Card key={h.id} className="space-y-3 p-4">
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="min-w-0 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <strong className="text-sm">{h.name}</strong>
                          {h.preset && (
                            <Badge variant="secondary" className="text-[10px]">
                              {h.preset}
                            </Badge>
                          )}
                          <Badge variant="outline" className="text-[10px]">
                            {t(`permissions.${h.permission_mode}`)}
                          </Badge>
                          {h.attach_mcp && (
                            <Badge variant="outline" className="text-[10px]">
                              {t("harnesses.mcpTag")}
                            </Badge>
                          )}
                          {h.auth_method && (
                            <Badge variant="outline" className="font-mono text-[10px]">
                              auth:{h.auth_method}
                            </Badge>
                          )}
                          {!h.enabled && (
                            <Badge variant="destructive" className="text-[10px]">
                              {t("sidebar.disabled")}
                            </Badge>
                          )}
                        </div>
                        <code className="block break-all rounded bg-muted px-2 py-1 font-mono text-xs">
                          {[h.command, ...h.args].join(" ")}
                        </code>
                        {h.default_cwd && (
                          <p className="font-mono text-[11px] text-muted-foreground">
                            cwd: {h.default_cwd}
                          </p>
                        )}
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        <Button
                          size="xs"
                          variant="default"
                          disabled={!h.enabled}
                          onClick={() => {
                            setLaunchHarnessId(h.id);
                            setNewSessionOpen(true);
                          }}
                        >
                          <Play className="size-3" />
                          {t("harnesses.newSession")}
                        </Button>
                        <Button
                          size="xs"
                          variant="outline"
                          disabled={probingId === h.id}
                          onClick={() => void handleProbeSaved(h.id)}
                        >
                          <Activity className="size-3" />
                          {probingId === h.id
                            ? t("harnesses.probing")
                            : t("harnesses.probe")}
                        </Button>
                        <Button
                          size="xs"
                          variant="ghost"
                          onClick={() => {
                            setDraft(draftFromHarness(h));
                            setDraftProbe(null);
                          }}
                        >
                          <Pencil className="size-3" />
                          {t("harnesses.edit")}
                        </Button>
                        {confirmDeleteId === h.id ? (
                          <>
                            <Button
                              size="xs"
                              variant="destructive"
                              onClick={() => void handleDelete(h.id)}
                            >
                              {t("harnesses.confirmDelete")}
                            </Button>
                            <Button
                              size="xs"
                              variant="ghost"
                              onClick={() => setConfirmDeleteId(null)}
                            >
                              {t("harnesses.cancel")}
                            </Button>
                          </>
                        ) : (
                          <Button
                            size="xs"
                            variant="ghost"
                            onClick={() => void handleDelete(h.id)}
                          >
                            <Trash2 className="size-3" />
                          </Button>
                        )}
                      </div>
                    </div>

                    {probe && <ProbeResultPanel result={probe} />}
                  </Card>
                );
              })}
            </div>
          )}
        </section>

        {/* Orca-Aligned Full Harness Catalog + Live ACP Registry */}
        <section className="space-y-3">
          <div className="flex flex-wrap items-end justify-between gap-2">
            <div>
              <h2 className="text-sm font-semibold">{t("harnesses.presetsTitle")}</h2>
              <p className="text-xs text-muted-foreground">
                {t("harnesses.presetsHint")}
              </p>
            </div>
            <div className="relative w-full sm:w-64">
              <Search className="pointer-events-none absolute left-2.5 top-2 size-3.5 text-muted-foreground" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("harnesses.searchPlaceholder")}
                className="h-8 pl-8 text-xs"
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-1.5 border-b pb-2">
            {(
              [
                { id: "flagship", label: t("harnesses.tabs.flagship") },
                { id: "detected", label: `${t("harnesses.tabs.detected")} (${detectedCount})` },
                { id: "coding", label: t("harnesses.tabs.coding") },
                { id: "ecosystem", label: t("harnesses.tabs.ecosystem") },
                { id: "all", label: `${t("harnesses.tabs.all")} (${acp.presets.length})` },
                { id: "registry", label: t("harnesses.tabs.registry"), icon: Globe },
              ] as const
            ).map((tab) => (
              <Button
                key={tab.id}
                size="xs"
                variant={catalogTab === tab.id ? "secondary" : "ghost"}
                onClick={() => setCatalogTab(tab.id)}
              >
                {"icon" in tab && <tab.icon className="size-3" />}
                {tab.label}
              </Button>
            ))}

            {catalogTab === "registry" && (
              <Button
                size="xs"
                variant="outline"
                className="ml-auto"
                disabled={registryLoading}
                onClick={() => void loadRegistry(true)}
              >
                <RefreshCw
                  className={cn("size-3", registryLoading && "animate-spin")}
                />
                {t("harnesses.registryRefresh")}
              </Button>
            )}
          </div>

          {catalogTab === "registry" ? (
            <div className="space-y-3">
              {registryLoading && (
                <p className="text-xs text-muted-foreground">
                  {t("harnesses.registryLoading")}
                </p>
              )}
              {registryError && (
                <Card className="border-destructive/40 bg-destructive/5 p-3 text-xs text-destructive">
                  {registryError}
                </Card>
              )}
              {!registryLoading && filteredRegistry.length === 0 && !registryError && (
                <Card className="p-4 text-xs text-muted-foreground">
                  {t("harnesses.registryEmpty")}
                </Card>
              )}
              <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
                {filteredRegistry.map((entry) => (
                  <Card
                    key={entry.id}
                    className="flex flex-col justify-between gap-2.5 p-3"
                  >
                    <div className="space-y-1">
                      <div className="flex items-center justify-between gap-2">
                        <strong className="truncate text-sm">{entry.name}</strong>
                        <Badge
                          variant={entry.runnable ? "secondary" : "outline"}
                          className={cn(
                            "shrink-0 text-[10px]",
                            entry.runnable &&
                              "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
                          )}
                        >
                          {entry.runnable
                            ? t("harnesses.registryRunnable", {
                                dist: entry.distribution,
                              })
                            : t("harnesses.registryBinary")}
                        </Badge>
                      </div>
                      <p className="line-clamp-2 text-xs text-muted-foreground">
                        {entry.description}
                      </p>
                      {entry.command && (
                        <code className="block truncate rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]">
                          {[entry.command, ...entry.args].join(" ")}
                        </code>
                      )}
                    </div>
                    <div className="flex items-center gap-1.5">
                      <Button
                        size="xs"
                        variant="outline"
                        className="flex-1"
                        onClick={() => {
                          setDraft(draftFromRegistry(entry));
                          setDraftProbe(null);
                        }}
                      >
                        <Plus className="size-3" />
                        {t("harnesses.usePreset")}
                      </Button>
                    </div>
                  </Card>
                ))}
              </div>
            </div>
          ) : (
            <div className="grid gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
              {filteredPresets.map((preset) => {
                const alreadyAdded = configuredPresetIds.has(preset.id);
                const preferFallback =
                  !preset.detected &&
                  preset.availability === "fallback" &&
                  Boolean(preset.fallback_command);
                const statusBadge = preset.detected ? (
                  <Badge
                    variant="secondary"
                    title={preset.resolved_path ?? undefined}
                    className="shrink-0 border-emerald-500/40 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300"
                  >
                    {t("harnesses.detected")}
                  </Badge>
                ) : preset.availability === "fallback" && preset.host_cli_detected ? (
                  <Badge
                    variant="secondary"
                    title={preset.resolved_path ?? undefined}
                    className="shrink-0 border-sky-500/40 bg-sky-500/10 text-[10px] text-sky-700 dark:text-sky-300"
                  >
                    {t("harnesses.cliWithFallback")}
                  </Badge>
                ) : preset.availability === "fallback" ? (
                  <Badge
                    variant="outline"
                    title={preset.resolved_path ?? undefined}
                    className="shrink-0 text-[10px]"
                  >
                    {t("harnesses.viaFallback")}
                  </Badge>
                ) : (
                  <Badge variant="outline" className="shrink-0 text-[10px] opacity-70">
                    {t("harnesses.notDetected")}
                  </Badge>
                );

                return (
                  <Card
                    key={preset.id}
                    className="flex flex-col justify-between gap-2.5 p-3"
                  >
                    <div className="space-y-1">
                      <div className="flex items-center justify-between gap-1.5">
                        <strong className="truncate text-sm">{preset.name}</strong>
                        {statusBadge}
                      </div>
                      <p className="text-xs text-muted-foreground">
                        {preset.description}
                      </p>
                      <code className="block truncate rounded bg-muted px-1.5 py-0.5 font-mono text-[11px]">
                        {preferFallback && preset.fallback_command
                          ? [preset.fallback_command, ...preset.fallback_args].join(" ")
                          : [preset.command, ...preset.args].join(" ")}
                      </code>
                      <div className="flex flex-wrap gap-1 pt-0.5">
                        {alreadyAdded && (
                          <Badge variant="secondary" className="text-[10px]">
                            {t("harnesses.configuredBadge")}
                          </Badge>
                        )}
                        {preset.supports_wire_permission_modes && (
                          <Badge variant="outline" className="text-[10px]">
                            <Sparkles className="mr-0.5 size-2.5" />
                            {t("harnesses.wirePermBadge")}
                          </Badge>
                        )}
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5">
                      {(preset.detected || preset.availability === "fallback") &&
                        !alreadyAdded && (
                          <Button
                            size="xs"
                            variant="default"
                            disabled={quickAddingId === preset.id}
                            onClick={() =>
                              void handleQuickAddPreset(preset, preferFallback)
                            }
                          >
                            <Plus className="size-3" />
                            {t("harnesses.quickAdd")}
                          </Button>
                        )}
                      <Button
                        size="xs"
                        variant="outline"
                        className="flex-1"
                        onClick={() => {
                          setDraft(draftFromPreset(preset, preferFallback));
                          setDraftProbe(null);
                        }}
                      >
                        {preferFallback && preset.fallback_command
                          ? t("harnesses.useFallback", {
                              runner: preset.fallback_command,
                            })
                          : t("harnesses.usePreset")}
                      </Button>
                    </div>
                  </Card>
                );
              })}
            </div>
          )}
        </section>
      </div>
  );

  const dialog = (
    <NewAcpSessionDialog
      open={newSessionOpen}
      onOpenChange={setNewSessionOpen}
      initialHarnessId={launchHarnessId}
    />
  );

  if (embedded) {
    return (
      <>
        {body}
        {dialog}
      </>
    );
  }

  return (
    <ScrollArea className="min-h-0 flex-1">
      {body}
      {dialog}
    </ScrollArea>
  );
}
