import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Copy,
  Globe,
  MoreHorizontal,
  Play,
  Plus,
  Radar,
  RefreshCw,
  Search,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { GatewayHttpError } from "@/gateway";
import { AcpAdapterVersionPanel } from "./acp-adapter-version-panel";
import { AcpNativeCliPanel, type NativeCliPanelProps } from "./acp-native-cli-panel";
import { AcpRunnersPanel } from "./acp-runners-panel";
import {
  applyAcpAdapterVersion,
  checkAcpAdapterVersion,
  createAcpHarness,
  deployAcpRegistryHarness,
  deleteAcpHarness,
  discoverAcpHarnesses,
  fetchAcpRegistry,
  probeAcpDraft,
  probeAcpHarness,
  restoreAcpBinaryDeployment,
  updateAcpHarness,
} from "./acp-api";
import { AcpAgentIcon } from "./acp-agent-icon";
import { NewAcpSessionDialog } from "./acp-sidebar";
import {
  ensureAcpLoaded,
  getAcpState,
  refreshAcpOverview,
  useAcpState,
} from "./acp-store";
import type {
  HarnessConfig,
  HarnessInput,
  HarnessPreset,
  McpAccessMode,
  PermissionMode,
  ProbeResult,
  RegistryAgentEntry,
} from "./acp-types";

type AvailableSource = "builtin" | "registry";
type EnvRow = { key: string; value: string };

type HarnessDraft = {
  id: string | null;
  launchRevision?: number;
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
  mcpAccess: McpAccessMode;
  enabled: boolean;
};

type UnifiedRow = {
  key: string;
  name: string;
  presetId: string | null;
  command: string;
  args: string[];
  env: Record<string, string>;
  harness: HarnessConfig | null;
  preset: HarnessPreset | null;
  registry: RegistryAgentEntry | null;
  preferFallback: boolean;
  dimmed: boolean;
  canQuickEnable: boolean;
  description: string;
};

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
    mcpAccess: "read_only",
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
    mcpAccess: "read_only",
    enabled: true,
  };
}

function draftFromRegistry(entry: RegistryAgentEntry): HarnessDraft {
  return {
    id: null,
    name: entry.name,
    preset: entry.preset ?? entry.id,
    command: entry.command ?? "",
    argsText: entry.args.join("\n"),
    envRows: Object.entries(entry.env).map(([key, value]) => ({ key, value })),
    envRemoveText: "",
    defaultCwd: "",
    authMethod: "",
    permissionMode: "ask",
    attachMcp: true,
    mcpAccess: "read_only",
    enabled: true,
  };
}

function draftFromHarness(h: HarnessConfig): HarnessDraft {
  return {
    id: h.id,
    launchRevision: h.launch_revision,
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
    mcpAccess: h.mcp_access ?? "read_only",
    enabled: h.enabled,
  };
}

function matchesSavedDraft(draft: HarnessDraft, harness: HarnessConfig): boolean {
  return JSON.stringify(draft) === JSON.stringify(draftFromHarness(harness));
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
    mcp_access: draft.mcpAccess,
    enabled: draft.enabled,
  };
}

function harnessToInput(h: HarnessConfig, enabled: boolean): HarnessInput {
  return {
    name: h.name,
    preset: h.preset ?? null,
    command: h.command,
    args: h.args,
    env: h.env,
    env_remove: h.env_remove,
    default_cwd: h.default_cwd ?? null,
    auth_method: h.auth_method ?? null,
    permission_mode: h.permission_mode,
    attach_mcp: h.attach_mcp,
    mcp_access: h.mcp_access ?? "read_only",
    enabled,
  };
}

function formatCommandPreview(
  command: string,
  args: string[],
  env: Record<string, string>,
): string {
  const parts = [command, ...args];
  for (const [key, value] of Object.entries(env)) {
    if (key) parts.push(`${key}=${value}`);
  }
  return parts.filter(Boolean).join(" ");
}

function PermissionModeIcon({ mode }: { mode: PermissionMode }) {
  if (mode === "auto_allow_all") {
    return <ShieldAlert className="size-3.5 shrink-0 text-amber-500" />;
  }
  if (mode === "auto_allow_workspace") {
    return <ShieldCheck className="size-3.5 shrink-0 text-sky-500" />;
  }
  return <Shield className="size-3.5 shrink-0 text-muted-foreground" />;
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
            <Badge key={cap} variant="outline" className="font-mono text-[10px]">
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

function HarnessInlineForm({
  draft,
  onChange,
  showNameField = false,
  preset = null,
  probeResult,
  probing,
  saving,
  saveDisabled = false,
  confirmDelete,
  onProbe,
  onSave,
  onCancel,
  onDelete,
  saveLabel,
}: {
  draft: HarnessDraft;
  onChange: (next: HarnessDraft) => void;
  showNameField?: boolean;
  preset?: HarnessPreset | null;
  probeResult?: ProbeResult | null;
  probing: boolean;
  saving: boolean;
  saveDisabled?: boolean;
  confirmDelete?: boolean;
  onProbe: () => void;
  onSave: () => void;
  onCancel: () => void;
  onDelete?: () => void;
  saveLabel: string;
}) {
  const { t } = useTranslation("acp");
  const mcpAccessItems = [
    { value: "read_only", label: t("mcpAccess.read_only") },
    { value: "curate", label: t("mcpAccess.curate") },
    { value: "full", label: t("mcpAccess.full") },
  ];
  const permissionModeItems = [
    { value: "ask", label: t("permissions.ask") },
    { value: "auto_allow_workspace", label: t("permissions.auto_allow_workspace") },
    { value: "auto_allow_all", label: t("permissions.auto_allow_all") },
  ];
  const [copiedInstall, setCopiedInstall] = useState(false);
  const [envOpen, setEnvOpen] = useState(
    () => draft.envRows.length > 0 || draft.envRemoveText.trim().length > 0,
  );

  const copyInstallHint = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedInstall(true);
      setTimeout(() => setCopiedInstall(false), 1500);
    } catch {
      toast.error("Clipboard unavailable");
    }
  };

  return (
    <div className="space-y-4">
      {showNameField && (
        <div className="grid gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">
            {t("harnesses.name")}
          </span>
          <Input
            value={draft.name}
            onChange={(e) => onChange({ ...draft, name: e.target.value })}
            placeholder={t("harnesses.namePlaceholder")}
          />
        </div>
      )}

      {/* Permissions row — Orca style */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <span className="text-xs font-medium text-muted-foreground">
            {t("harnesses.permissionMode")}
          </span>
          {preset?.supports_wire_permission_modes && (
            <Badge variant="outline" className="gap-1 text-[10px] font-normal">
              <Sparkles className="size-2.5" />
              {t("harnesses.wirePermBadge")}
            </Badge>
          )}
        </div>

        <div className="flex items-center gap-2">
          <PermissionModeIcon mode={draft.permissionMode} />
          <Select
            items={permissionModeItems}
            value={draft.permissionMode}
            onValueChange={(value) =>
              onChange({
                ...draft,
                permissionMode: value as PermissionMode,
              })
            }
          >
            <SelectTrigger
              aria-label={t("harnesses.permissionMode")}
              size="sm"
              className={cn(
                draft.permissionMode === "auto_allow_all" &&
                  "text-amber-600 dark:text-amber-400",
              )}
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {permissionModeItems.map((mode) => (
                <SelectItem key={mode.value} value={mode.value}>{mode.label}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>

      {/* Command */}
      <div className="space-y-1.5">
        <label className="grid gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">
            {t("harnesses.command")}
          </span>
          <Input
            value={draft.command}
            onChange={(e) => onChange({ ...draft, command: e.target.value })}
            placeholder={t("harnesses.commandPlaceholder")}
            className="font-mono text-xs"
          />
        </label>
        <div className="space-y-1 text-xs text-muted-foreground">
          {preset?.resolved_path && (
            <p className="font-mono text-[11px] text-emerald-600 dark:text-emerald-400">
              {t("harnesses.resolvedPathHint", { path: preset.resolved_path })}
            </p>
          )}
          <p>{t("harnesses.commandHint")}</p>
          {preset?.install_hint && !preset.detected && (
            <div className="flex flex-wrap items-center gap-2 pt-0.5">
              <span>{t("harnesses.installHintLabel")}:</span>
              <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] text-foreground">
                {preset.install_hint}
              </code>
              <Button
                type="button"
                size="xs"
                variant="ghost"
                onClick={() => void copyInstallHint(preset.install_hint!)}
              >
                {copiedInstall ? <Check className="size-3" /> : <Copy className="size-3" />}
                {copiedInstall ? t("harnesses.copied") : t("harnesses.copyInstallCommand")}
              </Button>
            </div>
          )}
        </div>
      </div>

      {/* Arguments */}
      <label className="grid gap-1.5">
        <span className="text-xs font-medium text-muted-foreground">
          {t("harnesses.args")}
        </span>
        <Textarea
          rows={2}
          value={draft.argsText}
          onChange={(e) => onChange({ ...draft, argsText: e.target.value })}
          placeholder={t("harnesses.argsPlaceholder")}
          className="min-h-14 font-mono text-xs"
        />
      </label>

      {/* Default CWD & Auth Method */}
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="grid gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">
            {t("harnesses.defaultCwd")}
          </span>
          <Input
            value={draft.defaultCwd}
            onChange={(e) => onChange({ ...draft, defaultCwd: e.target.value })}
            placeholder={t("harnesses.defaultCwdPlaceholder")}
            className="font-mono text-xs"
          />
        </label>

        <label className="grid gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">
            {t("harnesses.authMethod")}
          </span>
          <Input
            value={draft.authMethod}
            onChange={(e) => onChange({ ...draft, authMethod: e.target.value })}
            placeholder={t("harnesses.authMethodPlaceholder")}
            className="font-mono text-xs"
          />
        </label>
      </div>

      {/* Attach local ARE MCP */}
      <div className="space-y-2.5 rounded-lg border border-border/60 bg-background/50 px-3 py-2">
        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <p className="text-xs font-medium">{t("harnesses.attachMcp")}</p>
            <p className="text-[11px] text-muted-foreground">
              {t("harnesses.attachMcpHint")}
            </p>
          </div>
          <Switch
            size="sm"
            checked={draft.attachMcp}
            onCheckedChange={(checked) =>
              onChange({ ...draft, attachMcp: Boolean(checked) })
            }
          />
        </div>
        {draft.attachMcp && (
          <div className="flex items-center justify-between gap-4 border-t border-border/50 pt-2">
            <div className="min-w-0">
              <p className="text-xs font-medium">{t("mcpAccess.label")}</p>
              <p className="text-[11px] text-muted-foreground">
                {t("mcpAccess.harnessHint")}
              </p>
            </div>
            <Select
              items={mcpAccessItems}
              value={draft.mcpAccess}
              onValueChange={(value) =>
                onChange({ ...draft, mcpAccess: value as McpAccessMode })
              }
            >
              <SelectTrigger size="sm">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {[
                { value: "read_only", label: t("mcpAccess.read_only") },
                { value: "curate", label: t("mcpAccess.curate") },
                { value: "full", label: t("mcpAccess.full") },
              ].map((access) => (
                <SelectItem key={access.value} value={access.value}>{access.label}</SelectItem>
              ))}
              </SelectContent>
            </Select>
          </div>
        )}
      </div>

      {/* Collapsible Environment Variables */}
      <div className="rounded-lg border border-border/60 bg-background/40">
        <button
          type="button"
          onClick={() => setEnvOpen((prev) => !prev)}
          className="flex w-full items-center justify-between px-3 py-2 text-xs font-medium text-muted-foreground hover:text-foreground"
        >
          <span>
            {t("harnesses.advancedEnv")}
            {draft.envRows.length > 0 ? ` (${draft.envRows.length})` : ""}
          </span>
          {envOpen ? (
            <ChevronDown className="size-3.5" />
          ) : (
            <ChevronRight className="size-3.5" />
          )}
        </button>
        {envOpen && (
          <div className="space-y-3 border-t border-border/60 px-3 pb-3 pt-2.5">
            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs text-muted-foreground">
                  {t("harnesses.env")}
                </span>
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  onClick={() =>
                    onChange({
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
                      onChange({ ...draft, envRows: next });
                    }}
                  />
                  <Input
                    value={row.value}
                    placeholder={t("harnesses.envValPlaceholder")}
                    className="font-mono text-xs"
                    onChange={(e) => {
                      const next = [...draft.envRows];
                      next[idx] = { ...row, value: e.target.value };
                      onChange({ ...draft, envRows: next });
                    }}
                  />
                  <Button
                    type="button"
                    size="icon-sm"
                    variant="ghost"
                    onClick={() =>
                      onChange({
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
                  onChange({ ...draft, envRemoveText: e.target.value })
                }
                placeholder={t("harnesses.envRemovePlaceholder")}
                className="font-mono text-xs"
              />
            </label>
          </div>
        )}
      </div>

      {probeResult && (
        <ProbeResultPanel
          result={probeResult}
          onPickAuthMethod={(id) => onChange({ ...draft, authMethod: id })}
        />
      )}

      {/* Footer buttons */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3 max-md:sticky max-md:bottom-0 max-md:z-10 max-md:-mx-3 max-md:bg-card/95 max-md:px-3 max-md:py-2.5 max-md:backdrop-blur-sm">
        <div className="flex items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={probing || !draft.command.trim()}
            onClick={onProbe}
          >
            <Activity className={cn("size-3.5", probing && "animate-pulse")} />
            {probing ? t("harnesses.probing") : t("harnesses.probe")}
          </Button>
          {draft.id && onDelete && (
            <Button
              type="button"
              size="sm"
              variant={confirmDelete ? "destructive" : "ghost"}
              onClick={onDelete}
            >
              <Trash2 className="size-3.5" />
              {confirmDelete ? t("harnesses.confirmDelete") : t("harnesses.delete")}
            </Button>
          )}
        </div>

        <div className="flex items-center gap-2">
          <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
            {t("harnesses.cancel")}
          </Button>
          <Button
            type="button"
            size="sm"
            disabled={saving || saveDisabled || !draft.name.trim() || !draft.command.trim()}
            onClick={onSave}
          >
            {saving ? t("harnesses.saving") : saveLabel}
          </Button>
        </div>
      </div>
    </div>
  );
}

function AgentRow({
  row,
  expanded,
  draft,
  probeResult,
  probing,
  saving,
  toggling,
  confirmDelete,
  onToggleExpand,
  onToggleEnabled,
  onDraftChange,
  onProbe,
  onSave,
  onCancel,
  onDelete,
  onDuplicate,
  onNewSession,
  onVersionChanged,
  onVersionConflict,
  onReloadDraft,
  onDeploy,
  nativeDeployment,
  deployLabel,
  deploying = false,
}: {
  row: UnifiedRow;
  expanded: boolean;
  draft: HarnessDraft | null;
  probeResult: ProbeResult | null;
  probing: boolean;
  saving: boolean;
  toggling: boolean;
  confirmDelete: boolean;
  onToggleExpand: () => void;
  onToggleEnabled: (next: boolean) => void;
  onDraftChange: (next: HarnessDraft) => void;
  onProbe: () => void;
  onSave: () => void;
  onCancel: () => void;
  onDelete: () => void;
  onDuplicate: () => void;
  onNewSession: () => void;
  onVersionChanged?: (revision: number) => Promise<void>;
  onVersionConflict?: () => Promise<void>;
  onReloadDraft?: () => void;
  onDeploy?: () => void;
  nativeDeployment?: NativeCliPanelProps;
  deployLabel?: string;
  deploying?: boolean;
}) {
  const { t } = useTranslation("acp");
  const h = row.harness;
  const commandPreview = formatCommandPreview(row.command, row.args, row.env);
  const subtitle = commandPreview || row.description;
  const switchChecked = h ? h.enabled : false;
  const staleDraft = !!h && !!draft && draft.launchRevision !== h.launch_revision;
  const isCustom = Boolean(h && !row.preset && !row.registry);

  const copyText = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.success(t("harnesses.copied"));
    } catch {
      toast.error("Clipboard unavailable");
    }
  };

  return (
    <div>
      <div className="flex items-center justify-between gap-3 px-4 py-3 transition-colors hover:bg-accent/35">
        <button
          type="button"
          onClick={onToggleExpand}
          aria-expanded={expanded}
          className="flex min-w-0 flex-1 items-center gap-3 rounded-md text-left focus-visible:outline-2 focus-visible:outline-ring"
        >
          <AcpAgentIcon
            preset={row.presetId}
            name={row.name}
            dimmed={row.dimmed && !h}
            custom={isCustom}
          />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-2">
              <span className="truncate text-sm font-medium text-foreground">
                {row.name}
              </span>
              {isCustom && (
                <Badge variant="outline" className="h-4 px-1.5 text-[10px] font-normal">
                  {t("harnesses.customBadge")}
                </Badge>
              )}
              {!h && row.preferFallback && row.preset?.fallback_command && (
                <Badge variant="secondary" className="h-4 px-1.5 font-mono text-[10px] font-normal">
                  {row.preset.fallback_command}
                </Badge>
              )}
              {!h && row.registry && (
                <Badge variant="secondary" className="h-4 px-1.5 font-mono text-[10px] font-normal">
                  {row.registry.runnable
                    ? t("harnesses.registryRunnable", { dist: row.registry.distribution })
                    : t("harnesses.registryBinary")}
                </Badge>
              )}
            </div>
            <p className="mt-0.5 truncate font-mono text-xs text-muted-foreground">
              {subtitle}
            </p>
          </div>
        </button>

        <div className="flex shrink-0 items-center gap-2">
          {onDeploy && (
            <Button type="button" size="sm" variant="outline" disabled={deploying} onClick={onDeploy}>
              {deploying ? t("harnesses.deploying") : deployLabel}
            </Button>
          )}
          <Switch
            aria-label={row.name}
            checked={switchChecked}
            disabled={toggling}
            onCheckedChange={(checked) => onToggleEnabled(Boolean(checked))}
          />

          <DropdownMenu>
            <DropdownMenuTrigger
              aria-label={t("harnesses.moreActions")}
              className="inline-flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
            >
              <MoreHorizontal className="size-4" />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-44">
              {h && h.enabled && (
                <DropdownMenuItem onClick={onNewSession}>
                  <Play className="size-3.5" />
                  {t("harnesses.newSession")}
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onClick={onProbe}>
                <Activity className="size-3.5" />
                {t("harnesses.probe")}
              </DropdownMenuItem>
              <DropdownMenuItem onClick={onToggleExpand}>
                {expanded ? t("harnesses.collapseRow") : t("harnesses.edit")}
              </DropdownMenuItem>
              {commandPreview && (
                <DropdownMenuItem onClick={() => void copyText(commandPreview)}>
                  <Copy className="size-3.5" />
                  {t("harnesses.copyCommand")}
                </DropdownMenuItem>
              )}
              {row.preset?.install_hint && (
                <DropdownMenuItem
                  onClick={() => void copyText(row.preset!.install_hint!)}
                >
                  <Copy className="size-3.5" />
                  {t("harnesses.copyInstallCommand")}
                </DropdownMenuItem>
              )}
              {h && (
                <>
                  <DropdownMenuItem onClick={onDuplicate}>
                    <Plus className="size-3.5" />
                    {t("harnesses.duplicate")}
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" onClick={onDelete}>
                    <Trash2 className="size-3.5" />
                    {confirmDelete
                      ? t("harnesses.confirmDelete")
                      : t("harnesses.delete")}
                  </DropdownMenuItem>
                </>
              )}
            </DropdownMenuContent>
          </DropdownMenu>

          <button
            type="button"
            aria-label={expanded ? t("harnesses.collapseRow") : t("harnesses.expandRow")}
            aria-expanded={expanded}
            onClick={onToggleExpand}
            className={cn(
              "inline-flex size-7 items-center justify-center rounded-md transition-colors focus-visible:outline-2 focus-visible:outline-ring",
              expanded
                ? "border border-border bg-secondary text-foreground"
                : "text-muted-foreground hover:bg-accent hover:text-foreground",
            )}
          >
            {expanded ? (
              <ChevronDown className="size-4" />
            ) : (
              <ChevronRight className="size-4" />
            )}
          </button>
        </div>
      </div>

      {expanded && draft && (
        <div className="px-4 pb-4 pt-1 sm:pl-[60px]">
          {(h?.command === "npx" || h?.command === "uvx") && onVersionChanged && onVersionConflict && (
            <AcpAdapterVersionPanel
              harness={h}
              onChanged={onVersionChanged}
              onConflict={onVersionConflict}
            />
          )}
          {staleDraft && (
            <div role="alert" className="mb-3 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
              <span>{t("harnesses.adapterVersion.staleDraft")}</span>
              <Button type="button" size="sm" variant="outline" onClick={onReloadDraft}>
                {t("harnesses.adapterVersion.reloadDraft")}
              </Button>
            </div>
          )}
          {nativeDeployment && <AcpNativeCliPanel {...nativeDeployment} />}
          {row.registry && !row.registry.installable && !nativeDeployment && (
            <p className="mb-3 text-xs text-muted-foreground">
              {t(row.registry.distribution === "binary"
                ? row.registry.archive_url
                  ? "harnesses.registryMissingDigest"
                  : "harnesses.registryMissingPlatform"
                : "harnesses.registryPackageUnavailable")}
            </p>
          )}
          <HarnessInlineForm
            draft={draft}
            onChange={onDraftChange}
            showNameField={isCustom}
            preset={row.preset}
            probeResult={probeResult}
            probing={probing}
            saving={saving}
            saveDisabled={staleDraft}
            confirmDelete={confirmDelete}
            onProbe={onProbe}
            onSave={onSave}
            onCancel={onCancel}
            onDelete={h ? onDelete : undefined}
            saveLabel={h ? t("harnesses.save") : t("harnesses.addAndEnable")}
          />
        </div>
      )}
    </div>
  );
}

/** `embedded`: rendered inside the unified Settings scroll page. */
export function AcpHarnessesView({ embedded = false }: { embedded?: boolean }) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();

  const [query, setQuery] = useState("");
  const [availableSource, setAvailableSource] = useState<AvailableSource>("builtin");
  const [registryEntries, setRegistryEntries] = useState<RegistryAgentEntry[]>([]);
  const [registryLoaded, setRegistryLoaded] = useState(false);
  const [registryLoading, setRegistryLoading] = useState(false);
  const [registryError, setRegistryError] = useState<string | null>(null);

  const [expandedKeys, setExpandedKeys] = useState<Set<string>>(new Set());
  const [drafts, setDrafts] = useState<Record<string, HarnessDraft>>({});
  const [customDraft, setCustomDraft] = useState<HarnessDraft | null>(null);
  const [customProbe, setCustomProbe] = useState<ProbeResult | null>(null);
  const [customProbing, setCustomProbing] = useState(false);

  const [savingKey, setSavingKey] = useState<string | null>(null);
  const [togglingKey, setTogglingKey] = useState<string | null>(null);
  const [probingKey, setProbingKey] = useState<string | null>(null);
  const [probeResults, setProbeResults] = useState<Record<string, ProbeResult>>({});
  const [confirmDeleteKey, setConfirmDeleteKey] = useState<string | null>(null);
  const [discovering, setDiscovering] = useState(false);
  const [deployingKey, setDeployingKey] = useState<string | null>(null);

  const [launchHarnessId, setLaunchHarnessId] = useState<string | undefined>(undefined);
  const [newSessionOpen, setNewSessionOpen] = useState(false);

  useEffect(() => {
    ensureAcpLoaded();
  }, []);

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
    if (availableSource === "registry" && !registryLoaded && !registryLoading) {
      void loadRegistry(false);
    }
  }, [availableSource, registryLoaded, registryLoading]);

  const presetById = useMemo(() => {
    const map = new Map<string, HarnessPreset>();
    for (const p of acp.presets) map.set(p.id, p);
    return map;
  }, [acp.presets]);

  const configuredPresetIds = useMemo(
    () => new Set(acp.harnesses.map((h) => h.preset).filter(Boolean) as string[]),
    [acp.harnesses],
  );

  const { installedRows, availableRows, detectedCount } = useMemo(() => {
    const installed: UnifiedRow[] = [];
    const available: UnifiedRow[] = [];
    const installedPresetSet = new Set<string>();

    for (const h of acp.harnesses) {
      const preset = h.preset ? presetById.get(h.preset) ?? null : null;
      if (h.preset) installedPresetSet.add(h.preset);
      installed.push({
        key: `cfg:${h.id}`,
        name: h.name,
        presetId: h.preset ?? null,
        command: h.command,
        args: h.args,
        env: h.env,
        harness: h,
        preset,
        registry: null,
        preferFallback: false,
        dimmed: false,
        canQuickEnable: true,
        description: preset?.description ?? h.command,
      });
    }

    for (const preset of acp.presets) {
      if (configuredPresetIds.has(preset.id)) continue;
      const isLocallyInstalled =
        preset.detected || (preset.availability === "fallback" && preset.host_cli_detected);
      const preferFallback =
        !preset.detected &&
        preset.availability === "fallback" &&
        Boolean(preset.fallback_command);
      const command =
        preferFallback && preset.fallback_command ? preset.fallback_command : preset.command;
      const args =
        preferFallback && preset.fallback_command ? preset.fallback_args : preset.args;

      const row: UnifiedRow = {
        key: `preset:${preset.id}`,
        name: preset.name,
        presetId: preset.id,
        command,
        args,
        env: preset.env,
        harness: null,
        preset,
        registry: null,
        preferFallback,
        dimmed: !isLocallyInstalled,
        canQuickEnable: isLocallyInstalled || preset.availability === "fallback",
        description: preset.description,
      };

      if (isLocallyInstalled) {
        installedPresetSet.add(preset.id);
        installed.push(row);
      } else {
        available.push(row);
      }
    }

    const detected = acp.presets.filter(
      (p) => p.detected || (p.availability === "fallback" && p.host_cli_detected),
    ).length;

    return {
      installedRows: installed,
      availableRows: available,
      detectedCount: Math.max(detected, installed.length),
    };
  }, [acp.harnesses, acp.presets, configuredPresetIds, presetById]);

  const registryRows = useMemo<UnifiedRow[]>(() => {
    return registryEntries.map((entry) => ({
      key: `registry:${entry.id}`,
      name: entry.name,
      presetId: entry.preset ?? entry.id,
      command: entry.command ?? "",
      args: entry.args,
      env: entry.env,
      harness: null,
      preset: null,
      registry: entry,
      preferFallback: false,
      dimmed: !entry.runnable,
      canQuickEnable: Boolean(entry.command && entry.runnable),
      description: entry.description,
    }));
  }, [registryEntries]);

  const matchesQuery = (row: UnifiedRow) => {
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      row.name.toLowerCase().includes(q) ||
      (row.presetId ?? "").toLowerCase().includes(q) ||
      row.command.toLowerCase().includes(q) ||
      row.description.toLowerCase().includes(q)
    );
  };

  const filteredInstalled = useMemo(
    () => installedRows.filter(matchesQuery),
    [installedRows, query],
  );
  const filteredAvailable = useMemo(
    () => availableRows.filter(matchesQuery),
    [availableRows, query],
  );
  const filteredRegistry = useMemo(
    () => registryRows.filter(matchesQuery),
    [registryRows, query],
  );

  const seedDraftForRow = (row: UnifiedRow): HarnessDraft => {
    if (row.harness) return draftFromHarness(row.harness);
    if (row.preset) return draftFromPreset(row.preset, row.preferFallback);
    if (row.registry) return draftFromRegistry(row.registry);
    return emptyDraft();
  };

  const openRow = (row: UnifiedRow) => {
    setExpandedKeys((prev) => new Set(prev).add(row.key));
    setDrafts((prev) => (prev[row.key] ? prev : { ...prev, [row.key]: seedDraftForRow(row) }));
  };

  const closeRow = (key: string) => {
    setExpandedKeys((prev) => {
      const next = new Set(prev);
      next.delete(key);
      return next;
    });
    setDrafts((prev) => {
      const { [key]: _removed, ...rest } = prev;
      return rest;
    });
    setConfirmDeleteKey((cur) => (cur === key ? null : cur));
  };

  const toggleExpandRow = (row: UnifiedRow) => {
    if (expandedKeys.has(row.key)) {
      closeRow(row.key);
    } else {
      openRow(row);
    }
  };

  const handleToggleEnabled = async (row: UnifiedRow, next: boolean) => {
    if (togglingKey === row.key) return;

    if (row.harness) {
      setTogglingKey(row.key);
      try {
        const updated = await updateAcpHarness(
          row.harness.id,
          harnessToInput(row.harness, next),
          row.harness.launch_revision,
        );
        await refreshAcpOverview({ silent: true });
        setDrafts((prev) =>
          prev[row.key] ? { ...prev, [row.key]: { ...prev[row.key], enabled: updated.enabled } } : prev,
        );
      } catch (cause) {
        if (cause instanceof GatewayHttpError && cause.status === 409) {
          await refreshAcpOverview();
          toast.error(t("harnesses.adapterVersion.conflict"));
        } else {
          toast.error(cause instanceof Error ? cause.message : String(cause));
        }
      } finally {
        setTogglingKey(null);
      }
      return;
    }

    if (!next) return;

    if (!row.canQuickEnable) {
      openRow(row);
      toast.message(t("harnesses.unavailableToggleHint"));
      return;
    }

    setTogglingKey(row.key);
    try {
      const draft = drafts[row.key] ?? seedDraftForRow(row);
      const saved = await createAcpHarness(draftToInput({ ...draft, enabled: true }));
      await refreshAcpOverview({ silent: true });
      toast.success(t("harnesses.saved", { name: saved.name }));
      closeRow(row.key);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setTogglingKey(null);
    }
  };

  const handleSaveRow = async (row: UnifiedRow) => {
    const draft = drafts[row.key];
    if (!draft || savingKey === row.key || (row.harness && draft.launchRevision !== row.harness.launch_revision)) return;
    const input = draftToInput(draft);
    if (!input.name || !input.command) {
      toast.error("Name and command are required");
      return;
    }
    setSavingKey(row.key);
    try {
      const saved = draft.id
        ? await updateAcpHarness(draft.id, input, draft.launchRevision)
        : await createAcpHarness({ ...input, enabled: true });
      await refreshAcpOverview();
      const targetKey = `cfg:${saved.id}`;
      if (probeResults[row.key] && targetKey !== row.key) {
        setProbeResults((prev) => ({ ...prev, [targetKey]: prev[row.key] }));
      }
      closeRow(row.key);
      toast.success(t("harnesses.saved", { name: saved.name }));
    } catch (cause) {
      if (cause instanceof GatewayHttpError && cause.status === 409) {
        await refreshAcpOverview();
        toast.error(t("harnesses.adapterVersion.conflict"));
      } else {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      setSavingKey(null);
    }
  };

  const handleProbeRow = async (row: UnifiedRow) => {
    if (probingKey === row.key) return;
    openRow(row);
    setProbingKey(row.key);
    try {
      const activeDraft = drafts[row.key];
      const res = row.harness && (!activeDraft || matchesSavedDraft(activeDraft, row.harness))
        ? await probeAcpHarness(row.harness.id)
        : await probeAcpDraft(draftToInput(activeDraft ?? seedDraftForRow(row)));
      setProbeResults((prev) => ({ ...prev, [row.key]: res }));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setProbingKey(null);
    }
  };

  const handleVersionChanged = async (row: UnifiedRow, revision: number) => {
    const previous = row.harness;
    if (!previous) return;
    setProbeResults((existing) => {
      const { [row.key]: _removed, ...remaining } = existing;
      return remaining;
    });
    await refreshAcpOverview();
    const latest = getAcpState().harnesses.find((harness) => harness.id === previous.id);
    if (!latest || latest.launch_revision !== revision) return;
    setDrafts((existing) => {
      const draft = existing[row.key];
      return draft && matchesSavedDraft(draft, previous)
        ? { ...existing, [row.key]: draftFromHarness(latest) }
        : existing;
    });
  };

  const registryHarness = (entry: RegistryAgentEntry) =>
    acp.harnesses.find((harness) => harness.preset === entry.id)
    ?? acp.harnesses.find((harness) => harness.preset === entry.preset);

  const handleDeploy = async (row: UnifiedRow) => {
    if (deployingKey) return;
    setDeployingKey(row.key);
    try {
      if (row.registry) {
        const existing = registryHarness(row.registry);
        const saved = await deployAcpRegistryHarness(row.registry, existing);
        toast.success(t("harnesses.deployed", { name: saved.name }));
      } else {
        const seed = row.preset ? draftFromPreset(row.preset, true) : seedDraftForRow(row);
        const saved = await createAcpHarness(draftToInput(seed));
        const release = await checkAcpAdapterVersion(saved.id);
        if (release.status === "available") {
          await applyAcpAdapterVersion(saved.id, release.current.revision, release.candidate_version, true);
        } else {
          if (!release.current.configured_version) {
            throw new Error(t("harnesses.noDeployableVersion"));
          }
          const verification = await probeAcpHarness(saved.id);
          if (!verification.ok) {
            throw new Error(verification.error ?? t("harnesses.adapterVersion.failed"));
          }
        }
        toast.success(t("harnesses.deployed", { name: saved.name }));
        closeRow(row.key);
      }
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      await refreshAcpOverview();
      setDeployingKey(null);
    }
  };

  const restoreBinaryDeployment = async (row: UnifiedRow) => {
    if (deployingKey || !row.harness || row.harness.launch_revision === undefined) return;
    setDeployingKey(row.key);
    try {
      const saved = await restoreAcpBinaryDeployment(row.harness.id, row.harness.launch_revision);
      await handleVersionChanged(row, saved.launch_revision ?? 0);
      toast.success(t("harnesses.binaryRestored", { name: saved.name }));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
      await refreshAcpOverview();
    } finally {
      setDeployingKey(null);
    }
  };

  const nativeProps = (row: UnifiedRow): NativeCliPanelProps | undefined => {
    const harness = row.harness ?? (row.registry ? registryHarness(row.registry) : undefined);
    if (harness?.command === "npx" || harness?.command === "uvx") return undefined;
    const deploymentSource = harness?.command.replaceAll("\\", "/")
      .match(/\/acp-deployments\/([^/]+)\//)?.[1];
    const id = row.registry?.id ?? deploymentSource ?? row.presetId;
    if (!id || !(row.preset?.native_deployable || row.registry?.has_native_release || deploymentSource)) {
      return undefined;
    }
    return {
      id,
      harness,
      onDeployed: async (saved) => {
        if (row.harness) {
          await handleVersionChanged(row, saved.launch_revision ?? 0);
        } else {
          closeRow(row.key);
          await refreshAcpOverview();
        }
        toast.success(t("harnesses.deployed", { name: saved.name }));
      },
      onConflict: () => refreshAcpOverview(),
    };
  };

  const deployProps = (row: UnifiedRow) => {
    if (row.harness?.previous_deployed_command && row.harness.launch_revision !== undefined) {
      return {
        onDeploy: () => void restoreBinaryDeployment(row),
        deployLabel: t("harnesses.restoreBinary"),
        deploying: deployingKey === row.key,
      };
    }
    if (row.registry?.installable) {
      const version = row.registry.version;
      const alreadyConfigured = Boolean(registryHarness(row.registry));
      return {
        onDeploy: () => void handleDeploy(row),
        deployLabel: t(
          alreadyConfigured ? "harnesses.deployRegistryUpdate" : "harnesses.deployRegistry",
          { version },
        ),
        deploying: deployingKey === row.key,
      };
    }
    const fallback = row.preset?.fallback_command;
    if (!row.harness && !row.preset?.detected
      && (row.preset?.fallback_deployable ?? row.preferFallback)
      && (fallback === "npx" || fallback === "uvx")) {
      return {
        onDeploy: () => void handleDeploy(row),
        deployLabel: t("harnesses.deployPackage"),
        deploying: deployingKey === row.key,
      };
    }
    return {};
  };

  const handleDeleteRow = async (row: UnifiedRow) => {
    if (!row.harness) return;
    if (confirmDeleteKey !== row.key) {
      setConfirmDeleteKey(row.key);
      if (!expandedKeys.has(row.key)) openRow(row);
      return;
    }
    try {
      await deleteAcpHarness(row.harness.id);
      await refreshAcpOverview();
      closeRow(row.key);
      toast.success(t("harnesses.deleted"));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleDuplicateRow = (row: UnifiedRow) => {
    const base = seedDraftForRow(row);
    setCustomDraft({
      ...base,
      id: null,
      preset: "custom",
      name: `${base.name} (Copy)`,
    });
    setCustomProbe(null);
  };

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

  const handleSaveCustom = async () => {
    if (!customDraft || savingKey === "custom") return;
    const input = draftToInput(customDraft);
    if (!input.name || !input.command) {
      toast.error("Name and command are required");
      return;
    }
    setSavingKey("custom");
    try {
      const saved = await createAcpHarness(input);
      await refreshAcpOverview();
      setCustomDraft(null);
      setCustomProbe(null);
      toast.success(t("harnesses.saved", { name: saved.name }));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSavingKey(null);
    }
  };

  const handleProbeCustom = async () => {
    if (!customDraft || customProbing) return;
    setCustomProbing(true);
    try {
      const res = await probeAcpDraft(draftToInput(customDraft));
      setCustomProbe(res);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCustomProbing(false);
    }
  };

  const body = (
    <div
      className={
        embedded
          ? "flex flex-col gap-6"
          : "mx-auto flex w-full max-w-3xl flex-col gap-6 px-4 pb-16 pt-4 sm:px-6 sm:pt-6"
      }
    >
      {!embedded && (
        <div className="space-y-1">
          <h1 className="text-base font-semibold tracking-tight">
            {t("harnesses.title")}
          </h1>
          <p className="text-xs text-muted-foreground">{t("harnesses.subtitle")}</p>
        </div>
      )}

      {/* Compact top toolbar: search + scan & import + add custom */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="relative min-w-0 w-full flex-1 sm:w-auto sm:min-w-[200px] sm:max-w-xs">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("harnesses.searchPlaceholder")}
            className="h-8 pl-8 pr-7 text-xs"
          />
          {query && (
            <button
              type="button"
              onClick={() => setQuery("")}
              className="absolute right-2 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
            >
              <X className="size-3.5" />
            </button>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={discovering}
            onClick={() => void handleDiscover()}
          >
            <Radar className={cn("size-3.5", discovering && "animate-spin")} />
            {discovering ? t("harnesses.scanning") : t("harnesses.scanLocal")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
              setCustomDraft(emptyDraft());
              setCustomProbe(null);
            }}
          >
            <Plus className="size-3.5" />
            {t("harnesses.addCustom")}
          </Button>
        </div>
      </div>

      {/* Inline custom harness creation card */}
      {customDraft && (
        <section className="rounded-xl bg-card p-4 ring-1 ring-primary/40">
          <div className="mb-3 flex items-center justify-between gap-2">
            <h3 className="text-sm font-semibold">{t("harnesses.formCreateTitle")}</h3>
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              onClick={() => {
                setCustomDraft(null);
                setCustomProbe(null);
              }}
            >
              <X className="size-4" />
            </Button>
          </div>
          <HarnessInlineForm
            draft={customDraft}
            onChange={setCustomDraft}
            showNameField
            probeResult={customProbe}
            probing={customProbing}
            saving={savingKey === "custom"}
            onProbe={() => void handleProbeCustom()}
            onSave={() => void handleSaveCustom()}
            onCancel={() => {
              setCustomDraft(null);
              setCustomProbe(null);
            }}
            saveLabel={t("harnesses.save")}
          />
        </section>
      )}

      <AcpRunnersPanel harnesses={acp.harnesses} onChanged={() => refreshAcpOverview({ silent: true })} />

      {/* Section 1: Installed (Orca style) */}
      <section className="space-y-2.5">
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-2.5">
            <h3 className="text-sm font-semibold tracking-tight">
              {t("harnesses.installedTitle")}
            </h3>
            <span className="rounded-full bg-muted px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
              {t("harnesses.detectedCount", { count: detectedCount })}
            </span>
          </div>

          <button
            type="button"
            onClick={() => void refreshAcpOverview()}
            className="inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
          >
            <RefreshCw className={cn("size-3.5", acp.loading && "animate-spin")} />
            {t("harnesses.refresh")}
          </button>
        </div>

        <div className="divide-y divide-border/60 rounded-xl bg-card ring-1 ring-foreground/10">
          {filteredInstalled.length === 0 ? (
            <p className="px-4 py-4 text-xs text-muted-foreground">
              {query.trim() ? t("harnesses.noInstalled") : t("harnesses.empty")}
            </p>
          ) : (
            filteredInstalled.map((row) => (
              <AgentRow
                key={row.key}
                {...deployProps(row)}
                nativeDeployment={nativeProps(row)}
                row={row}
                expanded={expandedKeys.has(row.key)}
                draft={drafts[row.key] ?? null}
                probeResult={probeResults[row.key] ?? null}
                probing={probingKey === row.key}
                saving={savingKey === row.key}
                toggling={togglingKey === row.key}
                confirmDelete={confirmDeleteKey === row.key}
                onToggleExpand={() => toggleExpandRow(row)}
                onToggleEnabled={(next) => void handleToggleEnabled(row, next)}
                onDraftChange={(next) =>
                  setDrafts((prev) => ({ ...prev, [row.key]: next }))
                }
                onProbe={() => void handleProbeRow(row)}
                onSave={() => void handleSaveRow(row)}
                onCancel={() => closeRow(row.key)}
                onDelete={() => void handleDeleteRow(row)}
                onDuplicate={() => handleDuplicateRow(row)}
                onVersionChanged={(revision) => handleVersionChanged(row, revision)}
                onVersionConflict={() => refreshAcpOverview()}
                onReloadDraft={() => {
                  setDrafts((previous) => ({ ...previous, [row.key]: seedDraftForRow(row) }));
                  setProbeResults((previous) => {
                    const { [row.key]: _removed, ...remaining } = previous;
                    return remaining;
                  });
                }}
                onNewSession={() => {
                  if (!row.harness) return;
                  setLaunchHarnessId(row.harness.id);
                  setNewSessionOpen(true);
                }}
              />
            ))
          )}
        </div>
      </section>

      {/* Section 2: Available to install (Orca style + Built-in / ACP Registry toggle) */}
      <section className="space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2.5">
            <h3 className="text-sm font-semibold tracking-tight">
              {t("harnesses.availableTitle")}
            </h3>
            <span className="rounded-full bg-muted px-2.5 py-0.5 text-xs font-medium text-muted-foreground">
              {t("harnesses.availableCount", {
                count:
                  availableSource === "registry"
                    ? filteredRegistry.length
                    : filteredAvailable.length,
              })}
            </span>
          </div>

          <div className="flex items-center gap-2">
            {availableSource === "registry" && (
              <button
                type="button"
                disabled={registryLoading}
                onClick={() => void loadRegistry(true)}
                className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-50"
              >
                <RefreshCw
                  className={cn("size-3", registryLoading && "animate-spin")}
                />
                {t("harnesses.registryRefresh")}
              </button>
            )}

            <div className="inline-flex rounded-lg bg-muted p-0.5 text-xs">
              <button
                type="button"
                onClick={() => setAvailableSource("builtin")}
                className={cn(
                  "rounded-md px-2.5 py-1 font-medium transition-colors",
                  availableSource === "builtin"
                    ? "bg-background text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {t("harnesses.sourceBuiltin")}
              </button>
              <button
                type="button"
                onClick={() => setAvailableSource("registry")}
                className={cn(
                  "inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition-colors",
                  availableSource === "registry"
                    ? "bg-background text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <Globe className="size-3" />
                {t("harnesses.sourceRegistry")}
              </button>
            </div>
          </div>
        </div>

        <div className="divide-y divide-border/60 rounded-xl bg-card ring-1 ring-foreground/10">
          {availableSource === "registry" ? (
            <>
              {registryLoading && (
                <p className="px-4 py-4 text-xs text-muted-foreground">
                  {t("harnesses.registryLoading")}
                </p>
              )}
              {registryError && (
                <p className="px-4 py-4 text-xs text-destructive">
                  {registryError}
                </p>
              )}
              {!registryLoading && !registryError && filteredRegistry.length === 0 && (
                <p className="px-4 py-4 text-xs text-muted-foreground">
                  {t("harnesses.registryEmpty")}
                </p>
              )}
              {filteredRegistry.map((row) => (
                <AgentRow
                  key={row.key}
                  {...deployProps(row)}
                  nativeDeployment={nativeProps(row)}
                  row={row}
                  expanded={expandedKeys.has(row.key)}
                  draft={drafts[row.key] ?? null}
                  probeResult={probeResults[row.key] ?? null}
                  probing={probingKey === row.key}
                  saving={savingKey === row.key}
                  toggling={togglingKey === row.key}
                  confirmDelete={false}
                  onToggleExpand={() => toggleExpandRow(row)}
                  onToggleEnabled={(next) => void handleToggleEnabled(row, next)}
                  onDraftChange={(next) =>
                    setDrafts((prev) => ({ ...prev, [row.key]: next }))
                  }
                  onProbe={() => void handleProbeRow(row)}
                  onSave={() => void handleSaveRow(row)}
                  onCancel={() => closeRow(row.key)}
                  onDelete={() => {}}
                  onDuplicate={() => handleDuplicateRow(row)}
                  onNewSession={() => {}}
                />
              ))}
            </>
          ) : filteredAvailable.length === 0 ? (
            <p className="px-4 py-4 text-xs text-muted-foreground">
              {t("harnesses.noAvailable")}
            </p>
          ) : (
            filteredAvailable.map((row) => (
              <AgentRow
                key={row.key}
                {...deployProps(row)}
                nativeDeployment={nativeProps(row)}
                row={row}
                expanded={expandedKeys.has(row.key)}
                draft={drafts[row.key] ?? null}
                probeResult={probeResults[row.key] ?? null}
                probing={probingKey === row.key}
                saving={savingKey === row.key}
                toggling={togglingKey === row.key}
                confirmDelete={false}
                onToggleExpand={() => toggleExpandRow(row)}
                onToggleEnabled={(next) => void handleToggleEnabled(row, next)}
                onDraftChange={(next) =>
                  setDrafts((prev) => ({ ...prev, [row.key]: next }))
                }
                onProbe={() => void handleProbeRow(row)}
                onSave={() => void handleSaveRow(row)}
                onCancel={() => closeRow(row.key)}
                onDelete={() => {}}
                onDuplicate={() => handleDuplicateRow(row)}
                onNewSession={() => {}}
              />
            ))
          )}
        </div>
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
