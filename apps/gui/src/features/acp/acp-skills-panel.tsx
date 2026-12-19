import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Download, Folder, GitBranch, Package, RefreshCw, Search, Sparkles, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import {
  fetchAcpSkillProviders,
  fetchAcpSkills,
  fetchInstalledAcpSkills,
  installAcpSkill,
  uninstallAcpSkill,
} from "./acp-api";
import { useAcpState } from "./acp-store";
import { AcpSystemSkillsPanel } from "./acp-system-skills-panel";
import type {
  InstallSkillScope,
  ManagedSkillInstall,
  SkillDiscoveryResult,
  SkillInstallSource,
  SkillProviderView,
} from "./acp-types";

export function AcpSkillsPanel() {
  const { t } = useTranslation("acp");
  const acp = useAcpState();

  const [result, setResult] = useState<SkillDiscoveryResult | null>(null);
  const [providers, setProviders] = useState<SkillProviderView[]>([]);
  const [installed, setInstalled] = useState<ManagedSkillInstall[]>([]);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState("");
  const [showInstall, setShowInstall] = useState(false);

  // Install form state
  const [sourceKind, setSourceKind] = useState<"git_hub" | "local_dir" | "archive">("git_hub");
  const [sourceValue, setSourceValue] = useState("");
  const [githubSubpath, setGithubSubpath] = useState("");
  const [scopeKind, setScopeKind] = useState<"global" | "workspace">("global");
  const [workspaceCwd, setWorkspaceCwd] = useState("");
  const [selectedProviders, setSelectedProviders] = useState<string[]>(["codex", "claude-code"]);
  const [installing, setInstalling] = useState(false);
  const [removingKey, setRemovingKey] = useState<string | null>(null);

  const load = useCallback(async (refresh = false) => {
    setLoading(true);
    try {
      const [scan, provs, managed] = await Promise.all([
        fetchAcpSkills({ refresh }),
        fetchAcpSkillProviders(),
        fetchInstalledAcpSkills(),
      ]);
      setResult(scan);
      setProviders(provs);
      setInstalled(managed);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load(false);
  }, [load, acp.skillsRevision]);

  const managedNames = useMemo(
    () => new Set(installed.map((entry) => entry.name)),
    [installed],
  );

  const filteredSkills = useMemo(() => {
    const items = result?.skills ?? [];
    const needle = query.trim().toLowerCase();
    if (!needle) return items;
    return items.filter(
      (skill) =>
        skill.name.toLowerCase().includes(needle) ||
        (skill.description?.toLowerCase().includes(needle) ?? false) ||
        skill.source_label.toLowerCase().includes(needle) ||
        skill.visible_to.some((p) => p.toLowerCase().includes(needle)),
    );
  }, [result, query]);

  const toggleProvider = (id: string) => {
    setSelectedProviders((prev) =>
      prev.includes(id) ? prev.filter((p) => p !== id) : [...prev, id],
    );
  };

  const handleInstall = async () => {
    if (installing || !sourceValue.trim()) return;
    setInstalling(true);
    try {
      const source: SkillInstallSource =
        sourceKind === "git_hub"
          ? {
              git_hub: {
                repo: sourceValue.trim(),
                path: githubSubpath.trim() || null,
              },
            }
          : sourceKind === "local_dir"
            ? { local_dir: { path: sourceValue.trim() } }
            : { archive: { path: sourceValue.trim() } };
      const scope: InstallSkillScope =
        scopeKind === "global"
          ? "global"
          : { workspace: { cwd: workspaceCwd.trim() } };
      const outcome = await installAcpSkill({
        source,
        scope,
        providers: selectedProviders,
      });
      toast.success(t("skills.installedToast", { name: outcome.name, status: outcome.status }));
      setSourceValue("");
      setGithubSubpath("");
      setShowInstall(false);
      await load(true);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setInstalling(false);
    }
  };

  const handleUninstall = async (entry: ManagedSkillInstall) => {
    const key = `${entry.name}:${entry.destination_identity}`;
    setRemovingKey(key);
    try {
      await uninstallAcpSkill({ name: entry.name, scope: entry.scope });
      toast.success(t("skills.uninstalledToast", { name: entry.name }));
      await load(true);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setRemovingKey(null);
    }
  };

  return (
    <div className="flex flex-col gap-5" data-testid="acp-skills-panel">
      {/* Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="relative min-w-0 w-full flex-1 sm:w-auto sm:min-w-[200px] sm:max-w-xs">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("skills.searchPlaceholder")}
            className="h-8 pl-8 text-xs"
          />
        </div>
        <div className="flex items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={loading}
            onClick={() => void load(true)}
          >
            <RefreshCw className={cn("size-3.5", loading && "animate-spin")} />
            {t("harnesses.refresh")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="default"
            onClick={() => setShowInstall((v) => !v)}
          >
            <Download className="size-3.5" />
            {t("skills.install")}
          </Button>
        </div>
      </div>

      {/* Transactional Install Form */}
      {showInstall && (
        <section className="space-y-3 rounded-xl border bg-card p-4 text-xs">
          <div className="flex flex-wrap items-center gap-1.5">
            {(
              [
                { id: "git_hub", icon: GitBranch },
                { id: "local_dir", icon: Folder },
                { id: "archive", icon: Package },
              ] as const
            ).map(({ id, icon: Icon }) => (
              <Button
                key={id}
                type="button"
                size="xs"
                variant={sourceKind === id ? "default" : "outline"}
                onClick={() => setSourceKind(id)}
              >
                <Icon className="size-3" />
                {t(`skills.source.${id}`)}
              </Button>
            ))}
          </div>

          <div className="grid gap-2 sm:grid-cols-2">
            <Input
              value={sourceValue}
              onChange={(e) => setSourceValue(e.target.value)}
              placeholder={
                sourceKind === "git_hub"
                  ? "owner/repo or https://github.com/..."
                  : sourceKind === "local_dir"
                    ? "/path/to/skill-folder"
                    : "/path/to/skill.tar.gz or .zip"
              }
              className="h-8 font-mono text-xs"
            />
            {sourceKind === "git_hub" && (
              <Input
                value={githubSubpath}
                onChange={(e) => setGithubSubpath(e.target.value)}
                placeholder={t("skills.githubSubpathPlaceholder")}
                className="h-8 font-mono text-xs"
              />
            )}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <span className="text-[11px] font-medium text-muted-foreground">
              {t("skills.scopeLabel")}
            </span>
            <Button
              type="button"
              size="xs"
              variant={scopeKind === "global" ? "secondary" : "outline"}
              onClick={() => setScopeKind("global")}
            >
              {t("skills.scopeGlobal")}
            </Button>
            <Button
              type="button"
              size="xs"
              variant={scopeKind === "workspace" ? "secondary" : "outline"}
              onClick={() => setScopeKind("workspace")}
            >
              {t("skills.scopeWorkspace")}
            </Button>
            {scopeKind === "workspace" && (
              <Input
                value={workspaceCwd}
                onChange={(e) => setWorkspaceCwd(e.target.value)}
                placeholder="/path/to/workspace"
                className="h-7 max-w-xs flex-1 font-mono text-xs"
              />
            )}
          </div>

          <div className="space-y-1.5">
            <span className="text-[11px] font-medium text-muted-foreground">
              {t("skills.targetProviders")}
            </span>
            <div className="flex flex-wrap gap-1.5">
              {providers.slice(0, 16).map((prov) => {
                const selected = selectedProviders.includes(prov.id);
                return (
                  <button
                    key={prov.id}
                    type="button"
                    onClick={() => toggleProvider(prov.id)}
                    className={cn(
                      "rounded border px-2 py-0.5 text-[11px] transition-colors",
                      selected
                        ? "border-primary/50 bg-primary/10 font-medium text-foreground"
                        : "border-border bg-muted/30 text-muted-foreground",
                    )}
                  >
                    {prov.display_name}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex justify-end gap-2">
            <Button type="button" size="xs" variant="ghost" onClick={() => setShowInstall(false)}>
              {t("harnesses.cancel")}
            </Button>
            <Button
              type="button"
              size="xs"
              disabled={installing || !sourceValue.trim()}
              onClick={() => void handleInstall()}
            >
              {installing ? t("skills.installing") : t("skills.installNow")}
            </Button>
          </div>
        </section>
      )}

      <AcpSystemSkillsPanel />

      {/* Managed Installs */}
      {installed.length > 0 && (
        <section className="space-y-2 rounded-xl border bg-card p-3.5 text-xs">
          <h4 className="font-medium">{t("skills.managedTitle", { count: installed.length })}</h4>
          <div className="space-y-1.5">
            {installed.map((entry) => {
              const key = `${entry.name}:${entry.destination_identity}`;
              return (
                <div
                  key={key}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-2.5 py-1.5"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-1.5">
                      <span className="font-medium">{entry.name}</span>
                      <Badge variant="outline" className="text-[10px]">
                        {entry.scope === "global" ? t("skills.scopeGlobal") : t("skills.scopeWorkspace")}
                      </Badge>
                    </div>
                    <div className="truncate font-mono text-[10px] text-muted-foreground">
                      {entry.canonical_path}
                    </div>
                  </div>
                  {!(entry.source && "system" in entry.source) && (
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost"
                      disabled={removingKey === key}
                      onClick={() => void handleUninstall(entry)}
                    >
                      <Trash2 className="size-3 text-destructive" />
                      {t("skills.uninstall")}
                    </Button>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      )}

      {/* Discovered Skills List */}
      <section className="space-y-2">
        <div className="flex items-center justify-between text-xs text-muted-foreground">
          <span>{t("skills.discoveredCount", { count: filteredSkills.length })}</span>
          <span>{t("skills.rootsScanned", { count: result?.sources.length ?? 0 })}</span>
        </div>
        {filteredSkills.length === 0 ? (
          <div className="rounded-xl border border-dashed p-5 text-center text-xs text-muted-foreground">
            {t("skills.empty")}
          </div>
        ) : (
          <div className="space-y-1.5">
            {filteredSkills.slice(0, 120).map((skill) => (
              <div
                key={skill.id}
                className="space-y-1.5 rounded-xl border bg-card p-3 text-xs"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Sparkles className="size-3.5 text-primary" />
                    <span className="font-medium">{skill.name}</span>
                    <Badge variant="outline" className="text-[10px]">
                      {skill.source_label}
                    </Badge>
                    {managedNames.has(skill.name) && (
                      <Badge variant="secondary" className="text-[10px]">
                        {t("skills.managedBadge")}
                      </Badge>
                    )}
                  </div>
                  <span className="font-mono text-[10px] text-muted-foreground">{skill.scope}</span>
                </div>
                {skill.description && (
                  <p className="line-clamp-2 text-[11px] text-muted-foreground">
                    {skill.description}
                  </p>
                )}
                {skill.visible_to.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1 pt-0.5">
                    {skill.visible_to.slice(0, 10).map((preset) => (
                      <span
                        key={preset}
                        className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground"
                      >
                        {preset}
                      </span>
                    ))}
                    {skill.visible_to.length > 10 && (
                      <span className="text-[10px] text-muted-foreground">
                        +{skill.visible_to.length - 10}
                      </span>
                    )}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
