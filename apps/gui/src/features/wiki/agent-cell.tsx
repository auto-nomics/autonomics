import { useAgentContextBinding } from "@/app/workbench/agent-context-binding";
import { DraftContextAttachments, serializeContext, useAgentContextDraft } from "@/features/context";
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import {
  AlertTriangle,
  ArrowLeftRight,
  Bot,
  Check,
  CircleDashed,
  ExternalLink,
  Layers,
  Loader2,
  Plus,
  Search,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useWorkbenchRuntime } from "@/app/workbench/runtime-context";
import { openAgentEditor } from "@/app/workbench/workbench-store";
import { appAlert } from "@/app/app-alert-dialog";
import { gatewayRequest } from "@/gateway";
import {
  AgentComposer,
  AgentStatusIcon,
  AgentTranscript,
  QueuedMessages,
  TokenUsageBadge,
  leafName,
  modelShortLabel,
  statusLabel,
} from "@/features/agent";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectSeparator,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { cn } from "@/lib/utils";
import type { StoredAgent } from "@/types";
import type { AgentBody } from "./cell-kinds";

type PickerMode = "select" | "create";

const DEFAULT_MODEL_VALUE = "__default__";

function normalizeParentPath(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "/root";
  const withoutTrailing = trimmed.replace(/\/+$/, "");
  return withoutTrailing || "/";
}

function sanitizeQuickName(raw: string): string {
  const stripped = raw.trim().replace(/^\/+/, "");
  const lastSegment = stripped.split("/").filter(Boolean).pop() ?? "";
  return lastSegment.replace(/\s+/g, "_");
}

function formatRelativeTime(timestampMs: number | undefined, language: string): string {
  if (!timestampMs || !Number.isFinite(timestampMs)) return "";
  const diffSec = Math.round((timestampMs - Date.now()) / 1000);
  const absSec = Math.abs(diffSec);
  if (absSec < 45) {
    return language.toLowerCase().startsWith("zh") ? "刚刚" : "just now";
  }
  try {
    const rtf = new Intl.RelativeTimeFormat(language || undefined, { numeric: "auto", style: "narrow" });
    if (absSec < 3600) return rtf.format(Math.round(diffSec / 60), "minute");
    if (absSec < 86400) return rtf.format(Math.round(diffSec / 3600), "hour");
    if (absSec < 86400 * 30) return rtf.format(Math.round(diffSec / 86400), "day");
  } catch {
    // Fallback to short date below.
  }
  try {
    return new Date(timestampMs).toLocaleDateString(language || undefined, {
      month: "short",
      day: "numeric",
    });
  } catch {
    return "";
  }
}

function AgentPickerPanel({
  initialMode = "select",
  currentAgentId,
  currentAgentPath,
  saving,
  onSelect,
  onCancel,
}: {
  initialMode?: PickerMode;
  currentAgentId?: string;
  currentAgentPath?: string;
  saving?: boolean;
  onSelect: (handle: AgentBody) => Promise<boolean>;
  onCancel: () => void;
}) {
  const { t, i18n } = useTranslation(["wiki", "agent"]);
  const runtime = useWorkbenchRuntime();
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const nameInputRef = useRef<HTMLInputElement | null>(null);
  const parentListId = useRef(`agent-cell-parents-${Math.random().toString(36).slice(2, 8)}`).current;

  const [mode, setMode] = useState<PickerMode>(initialMode);
  const [query, setQuery] = useState("");

  // Create form state
  const [agentName, setAgentName] = useState("");
  const [parentPath, setParentPath] = useState("/root");
  const [modelSpec, setModelSpec] = useState<string>(DEFAULT_MODEL_VALUE);
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);

  useEffect(() => {
    setMode(initialMode);
  }, [initialMode]);

  useEffect(() => {
    void runtime.refreshStoredAgents("");
    return () => {
      if (searchTimer.current) clearTimeout(searchTimer.current);
    };
  }, [runtime.refreshStoredAgents]);

  // Fetch the model catalog when entering create mode.
  useEffect(() => {
    if (mode !== "create") return;
    void runtime.loadModelCatalog().catch(() => {
      /* Default host model remains selectable if catalog is unavailable. */
    });
  }, [mode, runtime.loadModelCatalog]);

  useEffect(() => {
    if (mode === "create") {
      nameInputRef.current?.focus();
    }
  }, [mode]);

  const searchStoredDebounced = (value: string) => {
    setQuery(value);
    if (searchTimer.current) clearTimeout(searchTimer.current);
    searchTimer.current = setTimeout(() => {
      void runtime.refreshStoredAgents(value);
    }, 220);
  };

  const clearSearch = () => {
    setQuery("");
    if (searchTimer.current) clearTimeout(searchTimer.current);
    void runtime.refreshStoredAgents("");
  };

  const storedByKey = useMemo(() => {
    const byId = new Map<string, StoredAgent>();
    const byName = new Map<string, StoredAgent>();
    for (const item of runtime.storedAgents) {
      byId.set(item.id, item);
      byName.set(item.name, item);
    }
    return { byId, byName };
  }, [runtime.storedAgents]);

  const livePaths = useMemo(() => new Set(runtime.agents.map((agent) => agent.path)), [runtime.agents]);

  const storedOnly = useMemo(() => {
    return runtime.storedAgents
      .filter((stored) => {
        if (runtime.agents.some((agent) => agent.agent_id === stored.id)) return false;
        return !livePaths.has(stored.name);
      })
      .sort((a, b) => (b.last_active || 0) - (a.last_active || 0));
  }, [runtime.storedAgents, runtime.agents, livePaths]);

  const totalCount = runtime.agents.length + storedOnly.length;

  const isCurrent = (id?: string | null, path?: string) =>
    Boolean(
      (currentAgentId && id && currentAgentId === id) ||
        (currentAgentPath && path && currentAgentPath === path),
    );

  const parentSuggestions = useMemo(() => {
    const set = new Set<string>(["/root"]);
    for (const agent of runtime.agents) {
      if (agent.path.startsWith("/")) set.add(agent.path);
    }
    return Array.from(set);
  }, [runtime.agents]);

  const normalizedParent = normalizeParentPath(parentPath);
  const trimmedName = agentName.trim();
  const hasInvalidParent = !normalizedParent.startsWith("/");
  const hasInvalidName = Boolean(trimmedName) && /[\s/]/.test(trimmedName);
  const resolvedPath = trimmedName
    ? `${normalizedParent === "/" ? "" : normalizedParent}/${trimmedName}`
    : `${normalizedParent === "/" ? "" : normalizedParent}/…`;

  const existingMatch = useMemo(() => {
    if (!trimmedName || hasInvalidName || hasInvalidParent) return null;
    const live = runtime.agents.find((agent) => agent.path === resolvedPath);
    if (live) {
      return {
        agent_id: live.agent_id ?? runtime.storedIds[live.path] ?? "",
        agent_path: live.path,
      };
    }
    const stored = storedByKey.byName.get(resolvedPath);
    if (stored) {
      return {
        agent_id: stored.id,
        agent_path: stored.name,
      };
    }
    return null;
  }, [trimmedName, hasInvalidName, hasInvalidParent, resolvedPath, runtime.agents, runtime.storedIds, storedByKey]);

  const selectedModelLabel = useMemo(() => {
    if (modelSpec === DEFAULT_MODEL_VALUE) return t("wiki:agentCell.defaultModel");
    if (modelSpec.startsWith("group:")) {
      const id = modelSpec.slice("group:".length);
      const group = runtime.modelGroups.find((item) => item.id === id);
      return group ? group.name : modelSpec;
    }
    const [provider, ...rest] = modelSpec.split(":");
    const modelName = rest.join(":");
    return modelName ? `${modelName} · ${provider}` : modelSpec;
  }, [modelSpec, runtime.modelGroups, t]);

  const openQuickCreate = (raw: string) => {
    const candidate = sanitizeQuickName(raw);
    if (candidate) setAgentName(candidate);
    if (query) {
      setQuery("");
      if (searchTimer.current) clearTimeout(searchTimer.current);
      void runtime.refreshStoredAgents("");
    }
    setCreateError(null);
    setMode("create");
  };

  const handlePanelKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onCancel();
    }
  };

  const canSubmitCreate =
    Boolean(trimmedName) && !hasInvalidName && !hasInvalidParent && !existingMatch && !creating && !saving;

  const handleCreateSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmitCreate) return;
    setCreating(true);
    setCreateError(null);
    try {
      const created = await gatewayRequest("POST", "/agents", {
        name: trimmedName,
        parent_path: normalizedParent,
        model_spec: modelSpec === DEFAULT_MODEL_VALUE ? null : modelSpec,
      });
      const createdPath = typeof created?.path === "string" && created.path ? created.path : resolvedPath;
      let createdId = "";
      try {
        const ctx: { agent_id?: string } = await gatewayRequest(
          "GET",
          `/agents/${encodeURIComponent(createdPath)}/context`,
        );
        if (typeof ctx?.agent_id === "string") createdId = ctx.agent_id;
      } catch {
        // Binding with path still hydrates agent_id in AgentCell.
      }
      void runtime.refreshStoredAgents("");
      const ok = await onSelect({ agent_id: createdId, agent_path: createdPath });
      if (!ok) {
        setCreateError(t("wiki:agentCell.createFailed", { reason: "Bind failed" }));
      }
    } catch (cause) {
      setCreateError(t("wiki:agentCell.createFailed", { reason: String(cause) }));
    } finally {
      setCreating(false);
    }
  };

  const quickCreateCandidate = sanitizeQuickName(query);

  return (
    <div
      className="flex h-full min-h-0 flex-1 flex-col text-sm"
      data-agent-cell-picker=""
      data-agent-cell-picker-mode={mode}
      onKeyDown={handlePanelKeyDown}
    >
      {/* Top mode switcher + Cancel */}
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border/50 pb-2.5">
        <div
          role="tablist"
          aria-label={t("wiki:agentCell.emptyTitle")}
          className="inline-flex items-center rounded-lg border border-border/60 bg-muted/40 p-0.5"
        >
          <button
            type="button"
            role="tab"
            aria-selected={mode === "select"}
            disabled={creating}
            onClick={() => {
              if (query) {
                setQuery("");
                if (searchTimer.current) clearTimeout(searchTimer.current);
                void runtime.refreshStoredAgents("");
              }
              setMode("select");
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
              mode === "select"
                ? "bg-background text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <Search className="size-3.5" />
            <span>{t("wiki:agentCell.tabSelect")}</span>
            {totalCount > 0 && (
              <span className="rounded-full bg-muted px-1.5 py-0 text-[10px] tabular-nums text-muted-foreground">
                {totalCount}
              </span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={mode === "create"}
            disabled={saving}
            onClick={() => {
              setCreateError(null);
              setMode("create");
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
              mode === "create"
                ? "bg-background text-foreground shadow-xs"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <Plus className="size-3.5" />
            <span>{t("wiki:agentCell.tabCreate")}</span>
          </button>
        </div>

        <Button
          type="button"
          size="xs"
          variant="ghost"
          disabled={saving || creating}
          onClick={onCancel}
        >
          {t("wiki:common.cancel")}
        </Button>
      </div>

      {mode === "select" ? (
        <Command loop className="jump-palette-command flex min-h-0 flex-1 flex-col rounded-none! bg-transparent p-0">
          <div className="shrink-0 pt-2.5 pb-1.5">
            <CommandInput
              variant="palette"
              autoFocus
              value={query}
              placeholder={t("wiki:agentCell.searchPlaceholder")}
              onValueChange={searchStoredDebounced}
              wrapperClassName="px-2.5 py-0.5"
              className="h-8 py-1 text-sm"
              trailing={
                query ? (
                  <button
                    type="button"
                    aria-label={t("wiki:agentCell.clearSearch")}
                    onClick={clearSearch}
                    className="ml-1 inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                  >
                    <X className="size-3.5" />
                  </button>
                ) : undefined
              }
            />
          </div>

          <CommandList className="min-h-0 flex-1 max-h-none overflow-y-auto px-0 py-1 [scrollbar-gutter:stable]">
            <CommandEmpty className="py-10">
              <div className="flex flex-col items-center justify-center gap-3 px-4 text-center">
                <p className="m-0 text-xs text-muted-foreground">{t("wiki:agentCell.emptySearch")}</p>
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  onClick={() => openQuickCreate(query)}
                >
                  <Plus className="size-3.5" />
                  {quickCreateCandidate
                    ? t("wiki:agentCell.quickCreate", { name: quickCreateCandidate })
                    : t("wiki:agentCell.createNewAction")}
                </Button>
              </div>
            </CommandEmpty>

            {runtime.agents.length > 0 && (
              <CommandGroup
                heading={t("wiki:agentCell.runningGroup", { count: runtime.agents.length })}
                className="px-0 py-1"
              >
                {runtime.agents.map((agent) => {
                  const id = agent.agent_id ?? runtime.storedIds[agent.path] ?? "";
                  const storedMeta = (id ? storedByKey.byId.get(id) : undefined) ?? storedByKey.byName.get(agent.path);
                  const current = isCurrent(id, agent.path);
                  const model = modelShortLabel(agent.model ?? storedMeta?.config_json.preferred_model);
                  const name = leafName(agent.path) || agent.path;
                  return (
                    <CommandItem
                      key={agent.path}
                      shape="palette-row"
                      disabled={saving}
                      value={`${name} ${agent.path} ${model ?? ""}`}
                      data-checked={current ? "true" : undefined}
                      className="mx-0 gap-2.5 px-2.5 py-2"
                      onSelect={() => {
                        void onSelect({ agent_id: id, agent_path: agent.path });
                      }}
                    >
                      <span className="relative flex size-7 shrink-0 items-center justify-center rounded-md border border-border/50 bg-muted/35">
                        <AgentStatusIcon status={runtime.statuses[agent.path]} />
                        <span
                          aria-hidden="true"
                          className="absolute -right-0.5 -bottom-0.5 size-2 rounded-full bg-emerald-500 ring-2 ring-card"
                        />
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate font-medium text-foreground">{name}</span>
                          {current && (
                            <span className="shrink-0 rounded bg-primary/15 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                              {t("wiki:agentCell.currentBadge")}
                            </span>
                          )}
                        </div>
                        <div className="truncate font-mono text-[11px] text-muted-foreground/75" title={agent.path}>
                          {agent.path}
                        </div>
                      </div>
                      <div className="ml-auto flex shrink-0 items-center gap-1.5">
                        {model && (
                          <span
                            title={agent.model ?? storedMeta?.config_json.preferred_model ?? undefined}
                            className="max-w-28 truncate rounded border border-border/40 bg-muted/30 px-1.5 py-0.5 text-[10px] text-muted-foreground"
                          >
                            {model}
                          </span>
                        )}
                        {current && <Check className="size-3.5 shrink-0 text-primary" />}
                      </div>
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}

            {storedOnly.length > 0 && (
              <CommandGroup
                heading={t("wiki:agentCell.storedGroup", { count: storedOnly.length })}
                className="px-0 py-1"
              >
                {storedOnly.map((stored) => {
                  const current = isCurrent(stored.id, stored.name);
                  const model = modelShortLabel(stored.config_json.preferred_model);
                  const relativeTime = formatRelativeTime(stored.last_active, i18n.language);
                  const name = leafName(stored.name) || stored.name;
                  return (
                    <CommandItem
                      key={stored.id}
                      shape="palette-row"
                      disabled={saving}
                      value={`${name} ${stored.name} ${model ?? ""}`}
                      data-checked={current ? "true" : undefined}
                      className="mx-0 gap-2.5 px-2.5 py-2"
                      onSelect={() => {
                        void onSelect({ agent_id: stored.id, agent_path: stored.name });
                      }}
                    >
                      <span className="flex size-7 shrink-0 items-center justify-center rounded-md border border-border/40 bg-muted/20 text-muted-foreground">
                        <CircleDashed className="size-3.5" />
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate font-medium text-foreground">{name}</span>
                          {current && (
                            <span className="shrink-0 rounded bg-primary/15 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                              {t("wiki:agentCell.currentBadge")}
                            </span>
                          )}
                        </div>
                        <div className="truncate font-mono text-[11px] text-muted-foreground/75" title={stored.name}>
                          {stored.name}
                        </div>
                      </div>
                      <div className="ml-auto flex shrink-0 items-center gap-1.5">
                        {model && (
                          <span
                            title={stored.config_json.preferred_model}
                            className="hidden max-w-28 truncate rounded border border-border/40 bg-muted/30 px-1.5 py-0.5 text-[10px] text-muted-foreground md:inline"
                          >
                            {model}
                          </span>
                        )}
                        {relativeTime && (
                          <span className="text-[11px] tabular-nums text-muted-foreground/70">
                            {relativeTime}
                          </span>
                        )}
                        {current && <Check className="size-3.5 shrink-0 text-primary" />}
                      </div>
                    </CommandItem>
                  );
                })}
              </CommandGroup>
            )}
          </CommandList>

          <div className="flex shrink-0 items-center justify-between gap-2 border-t border-border/50 pt-2 text-[11px] text-muted-foreground">
            <span className="hidden truncate sm:inline">{t("wiki:agentCell.keyboardHint")}</span>
            <button
              type="button"
              onClick={() => openQuickCreate(query)}
              className="ml-auto inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              <Plus className="size-3" />
              <span>
                {quickCreateCandidate
                  ? t("wiki:agentCell.quickCreate", { name: quickCreateCandidate })
                  : t("wiki:agentCell.createNewAction")}
              </span>
            </button>
          </div>
        </Command>
      ) : (
        <form
          onSubmit={(e) => void handleCreateSubmit(e)}
          className="flex min-h-0 flex-1 flex-col"
          data-agent-cell-creator=""
        >
          <div className="min-h-0 flex-1 overflow-y-auto py-3 pr-0.5">
            <div className="mx-auto flex w-full max-w-xl flex-col gap-4">
              {/* Name & Parent Path */}
              <div className="space-y-1.5">
                <label htmlFor="agent-cell-name-input" className="block text-xs font-medium text-foreground">
                  {t("wiki:agentCell.nameLabel")}
                </label>
                <div className="flex flex-col gap-1.5 sm:flex-row sm:items-center">
                  <Input
                    aria-label={t("wiki:agentCell.parentAria")}
                    list={parentListId}
                    value={parentPath}
                    placeholder={t("wiki:agentCell.parentPlaceholder")}
                    disabled={creating}
                    onChange={(event) => {
                      setParentPath(event.target.value);
                      setCreateError(null);
                    }}
                    className="h-9 font-mono text-xs sm:w-44"
                  />
                  <datalist id={parentListId}>
                    {parentSuggestions.map((item) => (
                      <option key={item} value={item} />
                    ))}
                  </datalist>
                  <span className="hidden font-mono text-sm text-muted-foreground/60 sm:inline">/</span>
                  <Input
                    id="agent-cell-name-input"
                    ref={nameInputRef}
                    value={agentName}
                    placeholder={t("wiki:agentCell.namePlaceholder")}
                    disabled={creating}
                    onChange={(event) => {
                      setAgentName(event.target.value);
                      setCreateError(null);
                    }}
                    aria-invalid={hasInvalidName || Boolean(existingMatch)}
                    className="h-9 flex-1 text-sm"
                    required
                  />
                </div>
                {hasInvalidParent ? (
                  <p className="m-0 text-[11px] text-destructive">{t("wiki:agentCell.invalidParent")}</p>
                ) : hasInvalidName ? (
                  <p className="m-0 text-[11px] text-destructive">{t("wiki:agentCell.invalidName")}</p>
                ) : existingMatch ? (
                  <div className="flex items-center justify-between gap-2 rounded-md border border-amber-500/35 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-600 dark:text-amber-400">
                    <span className="truncate">
                      {t("wiki:agentCell.duplicatePathWarning", { path: resolvedPath })}
                    </span>
                    <Button
                      type="button"
                      size="xs"
                      variant="outline"
                      disabled={saving}
                      onClick={() => void onSelect(existingMatch)}
                    >
                      {t("wiki:agentCell.useExisting")}
                    </Button>
                  </div>
                ) : (
                  <p className="m-0 truncate font-mono text-[11px] text-muted-foreground">
                    {t("wiki:agentCell.pathPreview", { path: resolvedPath })}
                  </p>
                )}
              </div>

              {/* Optional Model Selector */}
              <div className="space-y-1.5">
                <span className="block text-xs font-medium text-foreground">
                  {t("wiki:agentCell.modelLabel")}
                </span>
                <Select
                  value={modelSpec}
                  onValueChange={(value) => {
                    if (value) setModelSpec(value);
                  }}
                  disabled={creating}
                >
                  <SelectTrigger className="h-9 w-full" aria-label={t("wiki:agentCell.modelLabel")}>
                    <SelectValue>{() => selectedModelLabel}</SelectValue>
                  </SelectTrigger>
                  <SelectContent align="start" alignItemWithTrigger={false}>
                    <SelectGroup>
                      <SelectItem value={DEFAULT_MODEL_VALUE}>{t("wiki:agentCell.defaultModel")}</SelectItem>
                    </SelectGroup>
                    {runtime.modelGroups.length > 0 && (
                      <>
                        <SelectSeparator />
                        <SelectGroup>
                          <SelectLabel>{t("wiki:agentCell.modelGroupsLabel")}</SelectLabel>
                          {runtime.modelGroups.map((group) => (
                            <SelectItem key={group.id} value={`group:${group.id}`}>
                              <Layers className="size-3.5 text-muted-foreground" />
                              <span>{group.name}</span>
                            </SelectItem>
                          ))}
                        </SelectGroup>
                      </>
                    )}
                    {runtime.modelCatalog.length > 0 && (
                      <>
                        <SelectSeparator />
                        <SelectGroup>
                          <SelectLabel>{t("wiki:agentCell.modelsLabel")}</SelectLabel>
                          {runtime.modelCatalog.map((row) => {
                            const spec = `${row.provider_name}:${row.model_name}`;
                            return (
                              <SelectItem key={spec} value={spec}>
                                <span className="truncate">{row.model_name}</span>
                                <span className="ml-1 text-xs text-muted-foreground">{row.provider_name}</span>
                              </SelectItem>
                            );
                          })}
                        </SelectGroup>
                      </>
                    )}
                  </SelectContent>
                </Select>
              </div>

              {createError && (
                <div
                  role="alert"
                  className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
                >
                  <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                  <span className="min-w-0 flex-1 break-words">{createError}</span>
                </div>
              )}
            </div>
          </div>

          <div className="flex shrink-0 items-center justify-between gap-2 border-t border-border/50 pt-2.5">
            <span className="min-w-0 truncate font-mono text-[11px] text-muted-foreground" title={resolvedPath}>
              {resolvedPath}
            </span>
            <Button type="submit" size="sm" disabled={!canSubmitCreate} className="shrink-0">
              {creating ? (
                <>
                  <Loader2 className="size-3.5 animate-spin" />
                  {t("wiki:agentCell.creating")}
                </>
              ) : (
                <>
                  <Plus className="size-3.5" />
                  {t("wiki:agentCell.createAndBind")}
                </>
              )}
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}

/**
 * Embedded Agent cell inside a wiki entry.
 *
 * Keeps only the reference handle (`agent_id`, `agent_path`) in `wiki_cells`;
 * full conversation history and execution live in `agent.db` and the runtime
 * store. Reuses `AgentTranscript`, `QueuedMessages` and `AgentComposer` from
 * `@/features/agent`, showing the composer input box ONLY while the cell is in
 * edit mode.
 */
export function AgentCell({
  body,
  editing,
  saving,
  fullscreen = false,
  onStartEdit,
  onCancelEdit,
  onBind,
}: {
  body: AgentBody | null;
  editing: boolean;
  saving: boolean;
  fullscreen?: boolean;
  onStartEdit: () => void;
  onCancelEdit: () => void;
  onBind: (next: AgentBody) => Promise<boolean>;
}) {
  const { t } = useTranslation(["wiki", "agent"]);
  const runtime = useWorkbenchRuntime();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [picking, setPicking] = useState(false);
  const [pickerInitialMode, setPickerInitialMode] = useState<PickerMode>("select");
  const [missing, setMissing] = useState(false);

  // Close the inline switcher whenever edit mode closes.
  useEffect(() => {
    if (!editing) {
      setPicking(false);
      setPickerInitialMode("select");
    }
  }, [editing]);

  // Agent cells keep no unsaved document draft (the composer draft lives in
  // the runtime store per agent), so clicking anywhere outside the cell
  // releases edit mode and hides the composer.
  useEffect(() => {
    if (!editing) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      const cell = rootRef.current?.closest("[data-canvas-cell-boundary], [data-cell-kind='agent']") ?? rootRef.current;
      if (cell?.contains(target)) return;
      if (
        target instanceof Element
        && target.closest(
          "[role='dialog'], [role='alertdialog'], [role='menu'], [role='listbox'], [data-slot='popover-content'], [data-slot='dialog-content'], [data-slot='select-content'], [data-slot='dropdown-menu-content'], [data-canvas-maximize-toggle]",
        )
      ) {
        return;
      }
      onCancelEdit();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [editing, onCancelEdit]);

  // Follow live renames by stable `agent_id` when available.
  const liveMatch = body?.agent_id
    ? runtime.agents.find((agent) => agent.agent_id === body.agent_id)
    : body?.agent_path
      ? runtime.agents.find((agent) => agent.path === body.agent_path)
      : undefined;
  const storedMatch = body?.agent_id
    ? runtime.storedAgents.find((stored) => stored.id === body.agent_id)
    : undefined;
  const agentPath = liveMatch?.path ?? storedMatch?.name ?? body?.agent_path ?? "";
  const agentId = liveMatch?.agent_id ?? body?.agent_id ?? "";

  useEffect(() => {
    let cancelled = false;
    setMissing(false);
    if (!runtime.connected || !agentPath) return;
    void runtime.ensureAgentContext(agentPath, agentId || undefined).then((result) => {
      if (!cancelled) setMissing(Boolean(result.missing));
    });
    return () => {
      cancelled = true;
    };
  }, [runtime.connected, agentPath, agentId, runtime.ensureAgentContext]);

  const refreshEffort = useCallback(() => {
    if (editing && agentPath && !missing) {
      void runtime.refreshAgentEffort(agentPath);
    }
  }, [editing, agentPath, missing, runtime.refreshAgentEffort]);

  useEffect(() => {
    if (editing && agentPath && !missing) {
      void runtime.refreshAgentEffort(agentPath);
    }
  }, [editing, agentPath, missing, runtime.refreshAgentEffort]);

  const handleSelectAgent = async (handle: AgentBody): Promise<boolean> => {
    const ok = await onBind({ agent_id: handle.agent_id, agent_path: handle.agent_path });
    if (ok) {
      setPicking(false);
      setMissing(false);
    }
    return ok;
  };

  const openUnboundPicker = (initial: PickerMode) => {
    setPickerInitialMode(initial);
    onStartEdit();
  };

  // Unbound cell: read mode invites selecting or creating an agent; edit mode opens the unified panel.
  if (!body || !agentPath) {
    if (!editing) {
      return (
        <div
          className="flex h-full min-h-[160px] flex-1 flex-col items-center justify-center gap-3.5 px-4 py-6 text-center"
          data-agent-cell-empty=""
        >
          <div className="flex size-10 items-center justify-center rounded-xl border border-border/60 bg-muted/40 text-muted-foreground">
            <Bot className="size-5" />
          </div>
          <div className="space-y-1">
            <p className="m-0 text-sm font-medium text-foreground">{t("wiki:agentCell.emptyTitle")}</p>
            <p className="m-0 max-w-sm text-xs leading-relaxed text-muted-foreground">
              {t("wiki:agentCell.emptyDescription")}
            </p>
          </div>
          <div className="flex flex-wrap items-center justify-center gap-2">
            <Button type="button" size="sm" variant="default" onClick={() => openUnboundPicker("select")}>
              <Search className="size-3.5" />
              {t("wiki:agentCell.selectExistingAction")}
            </Button>
            <Button type="button" size="sm" variant="outline" onClick={() => openUnboundPicker("create")}>
              <Plus className="size-3.5" />
              {t("wiki:agentCell.createNewAction")}
            </Button>
          </div>
        </div>
      );
    }
    return (
      <div ref={rootRef} className="flex h-full min-h-0 flex-1 min-w-0 flex-col">
        <AgentPickerPanel
          initialMode={pickerInitialMode}
          saving={saving}
          onSelect={handleSelectAgent}
          onCancel={onCancelEdit}
        />
      </div>
    );
  }

  const contextId = runtime.activeContexts[agentPath] ?? runtime.contexts[agentPath]?.id ?? null;
  const assigned = useAgentContextDraft(agentPath, contextId);
  const binding = useAgentContextBinding(JSON.stringify([agentPath, contextId]));
  const status = runtime.statuses[agentPath];
  const running = statusLabel(status);
  const messages = runtime.messages[agentPath] ?? [];
  const historyLoading = runtime.historyLoading[agentPath] ?? false;
  const streaming = runtime.streaming[agentPath] ?? null;
  const queued = runtime.queuedMessages[agentPath] ?? [];
  const usage = runtime.usage[agentPath] ?? null;
  const modelInfo = runtime.agentModels[agentPath];
  const currentModelSpec = liveMatch?.model ?? modelInfo?.model ?? null;
  const displayName = leafName(agentPath) || agentPath;
  const busy = runtime.sendingPaths[agentPath] ? "send" : runtime.busy === "send" ? null : runtime.busy;

  const openInTab = () => {
    runtime.selectAgent(agentPath);
    openAgentEditor(agentPath);
  };

  const handleBranch = (role: "user" | "assistant", text: string) => {
    void runtime
      .branchFrom(agentPath, role, text)
      .then((branchPath) => {
        if (branchPath) {
          runtime.selectAgent(branchPath);
          openAgentEditor(branchPath);
        }
      })
      .catch((cause) =>
        void appAlert({
          title: t("common:alert.operationFailed", { defaultValue: "操作失败" }),
          description: String(cause),
          destructive: true,
        }),
      );
  };

  const fillHeight = fullscreen || (editing && picking);

  return (
    <div
      ref={rootRef}
      className={fillHeight ? "flex h-full min-h-0 flex-1 min-w-0 flex-col" : "flex min-h-full min-w-0 flex-col"}
      data-agent-cell={agentPath}
    >
      <div
        className="flex h-8 shrink-0 items-center gap-2 border-b border-border/50 px-1 text-xs text-muted-foreground"
        data-agent-cell-header=""
      >
        <AgentStatusIcon status={status} />
        <span className="truncate font-medium text-foreground" title={agentPath}>
          {displayName}
        </span>
        {displayName !== agentPath && (
          <span className="hidden min-w-0 truncate text-[11px] text-muted-foreground/80 sm:inline" title={agentPath}>
            {agentPath}
          </span>
        )}
        {currentModelSpec && (
          <>
            <span>·</span>
            <span className="shrink-0 truncate max-w-40" title={currentModelSpec}>
              {currentModelSpec}
            </span>
          </>
        )}
        <span>·</span>
        <span className="shrink-0">{missing ? t("wiki:agentCell.deleted") : running}</span>
        {usage && <TokenUsageBadge usage={usage} className="hidden shrink-0 md:inline-flex" />}

        <div className="ml-auto flex shrink-0 items-center gap-1">
          {!missing && (
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              title={t("wiki:agentCell.openInTab")}
              aria-label={t("wiki:agentCell.openInTab")}
              onClick={openInTab}
            >
              <ExternalLink className="size-3" />
            </Button>
          )}
          {editing && (
            <>
              <Button
                type="button"
                size="xs"
                variant={picking ? "secondary" : "ghost"}
                onClick={() => {
                  setPickerInitialMode("select");
                  setPicking((open) => !open);
                }}
              >
                <ArrowLeftRight className="size-3" />
                {t("wiki:agentCell.switchAgent")}
              </Button>
              <Button type="button" size="xs" variant="ghost" onClick={onCancelEdit}>
                {t("wiki:agentCell.done")}
              </Button>
            </>
          )}
        </div>
      </div>

      {editing && picking ? (
        <div className="flex min-h-0 flex-1 flex-col pt-2.5">
          <AgentPickerPanel
            initialMode={pickerInitialMode}
            currentAgentId={agentId}
            currentAgentPath={agentPath}
            saving={saving}
            onSelect={handleSelectAgent}
            onCancel={() => setPicking(false)}
          />
        </div>
      ) : missing ? (
        <div className={fullscreen ? "flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-3 text-sm" : "flex flex-col gap-2 p-3 text-sm"}>
          <div className="flex items-center gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
            <AlertTriangle className="size-4 shrink-0" />
            <span className="flex-1">{t("wiki:agentCell.missingNotice", { path: agentPath })}</span>
            {editing ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => {
                  setPickerInitialMode("select");
                  setPicking(true);
                }}
              >
                {t("wiki:agentCell.reselect")}
              </Button>
            ) : (
              <Button type="button" size="xs" variant="outline" onClick={onStartEdit}>
                {t("wiki:agentCell.switchAgent")}
              </Button>
            )}
          </div>
          {body.transcript?.trim() && (
            <div className="max-h-64 overflow-y-auto rounded-md border bg-muted/20 p-3 text-xs whitespace-pre-wrap text-muted-foreground">
              {body.transcript}
            </div>
          )}
        </div>
      ) : (
        <>
          <AgentTranscript
            messages={messages}
            historyLoading={historyLoading}
            streaming={streaming}
            status={status}
            display={runtime.display}
            onBranch={handleBranch}
            emptyMessage={editing ? t("agent:transcript.empty") : t("wiki:agentCell.emptyTranscriptReadonly")}
            autoHeight={!fullscreen}
            contentClassName={fullscreen ? "space-y-3 py-3 px-2" : "space-y-3 py-3 px-0"}
          />

          {editing && (
            <div
              className={
                fullscreen
                  ? "shrink-0 pt-2"
                  : "sticky bottom-0 z-10 -mx-3.5 mt-auto -mb-3 shrink-0 bg-card/95 px-3.5 pt-2 pb-3 backdrop-blur-sm"
              }
              data-agent-cell-composer=""
            >
              <QueuedMessages messages={queued} />
              <AgentComposer
                hasAssignedContext={Boolean(assigned?.resources.length)}
                contextControl={binding.control}
                contextAttachments={<DraftContextAttachments resources={assigned?.resources ?? []} onRemove={item => assigned?.remove(item)}>{binding.attachments}</DraftContextAttachments>}
                activeAgent={agentPath}
                draft={runtime.drafts[agentPath] ?? ""}
                busy={busy}
                streamingActive={streaming !== null}
                status={status}
                currentModelSpec={currentModelSpec}
                modelCatalog={runtime.modelCatalog}
                modelGroups={runtime.modelGroups}
                modelInfo={modelInfo}
                onLoadModelCatalog={runtime.loadModelCatalog}
                onChangeModel={runtime.setAgentModel}
                agentEffort={runtime.agentEfforts[agentPath]}
                onRefreshEffort={refreshEffort}
                onChangeEffort={runtime.setAgentEffort}
                onDraftChange={(value) => runtime.setDraftFor(agentPath, value)}
                onSend={() => {
                  const items = assigned?.resources ?? [];
                  const bound = binding.getResource();
                  void runtime.sendMessageTo(agentPath, serializeContext(bound ? [...items, bound] : items)).then(ok => { if (ok) assigned?.clearSent(items); });
                }}
                onCancel={() =>
                  void gatewayRequest("POST", `/agents/${agentPath}/cancel`).catch((cause) =>
                    void appAlert({
                      title: t("common:alert.operationFailed", { defaultValue: "操作失败" }),
                      description: String(cause),
                      destructive: true,
                    }),
                  )
                }
                onCompact={() =>
                  void gatewayRequest("POST", `/agents/${agentPath}/compact`).catch((cause) =>
                    void appAlert({
                      title: t("common:alert.operationFailed", { defaultValue: "操作失败" }),
                      description: String(cause),
                      destructive: true,
                    }),
                  )
                }
              />
            </div>
          )}
        </>
      )}
    </div>
  );
}
