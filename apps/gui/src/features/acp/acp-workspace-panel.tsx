// ACP workspace panel, for the inspector column: what one workspace holds.
// Its header and actions, its mounts, the file panel, the deliverables in
// `outputs/`, and its Git changes.
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, Database, FolderOpen, GitFork, Hammer, Link2, Lock, Pin, PinOff, Plus, Server, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { InspectorHeading } from "@/features/agent";
import { cn } from "@/lib/utils";
import type { AcpMountAccess, AcpWorkspace } from "./acp-types";
import {
  fetchDatalakeLocations,
  promoteToDatalake,
  searchDatalakeAssets,
  type DatalakeAssetSummary,
  type DatalakeLocation,
} from "@/features/datalake/datalake-api";
import { AcpHostPathInput } from "./acp-host-path-input";
import { AcpWorkspaceFiles } from "./acp-workspace-files";
import { AcpWorkspaceGit } from "./acp-workspace-git";
import {
  cleanAcpWorkspace,
  deleteAcpWorkspace,
  fetchAcpWorkspaceOutputs,
  updateAcpWorkspace,
  type AcpProducedOutput,
} from "./acp-workspace-api";

const selectClass = "h-7 w-full min-w-0 rounded-md px-1.5 text-[11px]";

export function AcpWorkspacePanel(props: {
  workspace: AcpWorkspace;
  section?: "settings" | "files";
  /** Fits under a session's own settings: fewer rows, no description. */
  compact?: boolean;
  /** Changes whenever the workspace's files may have changed. */
  reloadKey?: unknown;
  /** Show the Git changes inline (the right sidebar shows it in its own tab). */
  includeGit?: boolean;
  onNewSession?: (workspaceId: string) => void;
  onNewWorktree?: (workspaceId: string) => void;
}) {
  const { t } = useTranslation("acp");
  const { workspace } = props;
  const fillHeight = props.section === "files";
  const showSettings = !fillHeight;
  const showFiles = props.section !== "settings";
  const [busy, setBusy] = useState(false);
  const [dir, setDir] = useState("");
  const [requestedPath, setRequestedPath] = useState<string | null>(null);
  const [outputs, setOutputs] = useState<AcpProducedOutput[] | null>(null);
  const [hasGit, setHasGit] = useState<boolean | null>(null);
  const [addingMount, setAddingMount] = useState(false);
  const [mountForm, setMountForm] = useState({ path: "", alias: "", access: "read_only" as AcpMountAccess, link_skills: false, description: "" });
  const [deleting, setDeleting] = useState<{ delete_files: boolean; force: boolean; delete_branch: boolean } | null>(null);
  const [locations, setLocations] = useState<DatalakeLocation[]>([]);
  const [targetLocationId, setTargetLocationId] = useState(workspace.target_location_id ?? "");
  const [remoteRootPath, setRemoteRootPath] = useState(workspace.remote_root_path ?? "");
  const [dataAssets, setDataAssets] = useState<DatalakeAssetSummary[]>([]);
  const [mountKind, setMountKind] = useState<"external" | "data_pool">("external");
  const [poolAssetId, setPoolAssetId] = useState("");
  const mountAccessItems = [
    { value: "read_only", label: t("workspace.access.read_only") },
    { value: "read_write", label: t("workspace.access.read_write") },
  ];
  const targetLocationItems = [
    { value: "", label: "Local machine only" },
    ...locations.map((loc) => ({
      value: loc.id,
      label: `${loc.name}${loc.network_zone ? ` · ${loc.network_zone}` : ""}${loc.ssh_host ? ` (${loc.ssh_host})` : ""}`,
    })),
  ];
  const dataAssetItems = [
    { value: "", label: "Pick a data lake asset…" },
    ...dataAssets.map((asset) => ({ value: asset.id, label: `${asset.title} (${asset.namespace}/${asset.slug})` })),
  ];
  const [poolVersion, setPoolVersion] = useState("");

  useEffect(() => {
    setTargetLocationId(workspace.target_location_id ?? "");
    setRemoteRootPath(workspace.remote_root_path ?? "");
  }, [workspace.target_location_id, workspace.remote_root_path]);

  useEffect(() => {
    if (!showSettings) return;
    let active = true;
    void fetchDatalakeLocations()
      .then((found) => {
        if (active) setLocations(found);
      })
      .catch(() => {});
    if (!props.compact) void searchDatalakeAssets({ limit: 200 })
      .then((found) => {
        if (active) setDataAssets(found);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [showSettings, props.compact]);

  const run = async (action: () => Promise<unknown>, after?: () => Promise<void> | void) => {
    setBusy(true);
    try {
      await action();
      await after?.();
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (!showFiles) return;
    if (workspace.kind !== "managed") {
      setOutputs([]);
      return;
    }
    let active = true;
    void fetchAcpWorkspaceOutputs(workspace.id)
      .then((result) => {
        if (active) setOutputs(result.entries);
      })
      .catch(() => {
        if (active) setOutputs(null);
      });
    return () => {
      active = false;
    };
  }, [showFiles, workspace.id, workspace.kind, props.reloadKey]);

  const readOnly = (mount: AcpWorkspace["mounts"][number]) => (mount.access ?? "read_only") === "read_only";

  return (
    <div className={cn("space-y-4", fillHeight && "flex min-h-0 flex-1 flex-col")} data-testid={showFiles ? "acp-workspace-panel" : "acp-workspace-settings"} data-workspace-kind={workspace.kind}>
      {showSettings && (
        <>
          <section>
            <InspectorHeading>{t("workspace.title")}</InspectorHeading>
            <Card className="p-2.5 text-xs">
              <div className="flex items-start gap-2">
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="min-w-0 truncate font-medium" title={workspace.name}>{workspace.name}</span>
                    <Badge variant="outline" className="shrink-0 px-1 py-0 text-[9px]">{t(`workspace.kind.${workspace.kind}`)}</Badge>
                  </div>
                  <div className="mt-1 flex items-center gap-1 text-muted-foreground">
                    <code className="min-w-0 truncate font-mono text-[11px]" title={workspace.root_path}>{workspace.root_path}</code>
                    <Button
                      size="icon-xs"
                      variant="ghost"
                      aria-label={t("workspace.copyPath")}
                      title={t("workspace.copyPath")}
                      onClick={() => void navigator.clipboard?.writeText(workspace.root_path).then(() => toast.success(t("workspace.pathCopied")), () => {})}
                    >
                      <Copy className="size-3" />
                    </Button>
                  </div>
                  {workspace.kind === "worktree" && workspace.git_branch && (
                    <div className="mt-1 flex items-center gap-1 text-muted-foreground">
                      <GitFork aria-hidden className="size-3" />
                      <span className="truncate">{workspace.git_branch}</span>
                      {workspace.base_branch && <span className="truncate text-muted-foreground/70">← {workspace.base_branch}</span>}
                    </div>
                  )}
                </div>
                <Button
                  size="icon-xs"
                  variant="ghost"
                  aria-label={t(workspace.pinned ? "workspace.unpin" : "workspace.pin")}
                  title={t(workspace.pinned ? "workspace.unpin" : "workspace.pin")}
                  disabled={busy}
                  onClick={() => void run(() => updateAcpWorkspace(workspace.id, { pinned: !workspace.pinned }))}
                >
                  {workspace.pinned ? <PinOff className="size-3.5" /> : <Pin className="size-3.5" />}
                </Button>
              </div>
              <div className="mt-2 grid grid-cols-2 gap-1.5">
                {props.onNewSession && (
                  <Button size="xs" variant="secondary" data-testid="acp-workspace-new-session" onClick={() => props.onNewSession?.(workspace.id)}>
                    <Plus className="size-3" />{t("workspace.newSession")}
                  </Button>
                )}
                {props.onNewWorktree && (
                  <Button size="xs" variant="secondary" disabled={busy || !hasGit} title={!hasGit ? t("workspace.worktreeNeedsGit") : undefined} onClick={() => props.onNewWorktree?.(workspace.id)}>
                    <GitFork className="size-3" />{t("workspace.newWorktree")}
                  </Button>
                )}
                {workspace.kind === "managed" && (
                  <Button size="xs" variant="secondary" disabled={busy} onClick={() => void run(() => cleanAcpWorkspace(workspace.id))}>
                    <Hammer className="size-3" />{t("workspace.cleanWork")}
                  </Button>
                )}
                <Button
                  size="xs"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => void run(() => updateAcpWorkspace(workspace.id, { archived: !workspace.archived }))}
                >
                  {workspace.archived ? t("workspace.unarchive") : t("workspace.archive")}
                </Button>
                <Button size="xs" variant="destructive" disabled={busy} data-testid="acp-workspace-delete" onClick={() => setDeleting({ delete_files: false, force: false, delete_branch: false })}>
                  <Trash2 className="size-3" />{t("workspace.deleteWorkspace")}
                </Button>
              </div>
            </Card>
          </section>

          <section data-testid="acp-workspace-target">
            <InspectorHeading><span className="inline-flex items-center gap-1"><Server className="size-3" />Remote target & data pool</span></InspectorHeading>
            <Card size="sm" className="gap-0 py-0">
              <CardContent className="space-y-1.5 p-2.5 text-xs">
                <Select
                  items={targetLocationItems}
                  value={targetLocationId}
                  onValueChange={(value) => setTargetLocationId(value ?? "")}
                >
                  <SelectTrigger aria-label="Target data-lake location" className={selectClass}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {targetLocationItems.map((item) => (
                      <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                {targetLocationId && targetLocationId !== "local" && (
                  <Input
                    aria-label="Remote root path"
                    placeholder="/scratch/workspaces/..."
                    value={remoteRootPath}
                    onChange={(event) => setRemoteRootPath(event.target.value)}
                  />
                )}
                <Button
                  size="xs"
                  variant="secondary"
                  className="w-full"
                  disabled={busy}
                  onClick={() =>
                    void run(
                      () =>
                        updateAcpWorkspace(workspace.id, {
                          target_location_id: targetLocationId || null,
                          remote_root_path: targetLocationId && targetLocationId !== "local" ? (remoteRootPath.trim() || null) : null,
                        }),
                      () => {
                        toast.success("Workspace target updated");
                      },
                    )
                  }
                >
                  Save target
                </Button>
                {workspace.target_location_id && (
                  <div className="text-[11px] text-muted-foreground">
                    Target: <span className="font-mono">{workspace.target_location_id}</span>
                    {workspace.remote_root_path && <> · <span className="font-mono">{workspace.remote_root_path}</span></>}
                  </div>
                )}
              </CardContent>
            </Card>
          </section>

          <section>
            <InspectorHeading>{t("workspace.mounts")}</InspectorHeading>
            <Card size="sm" className="gap-0 py-0">
              <CardContent className="space-y-1.5 p-2.5 text-xs">
                {workspace.mounts.length === 0 && <p className="text-[11px] text-muted-foreground">{t("workspace.mountsEmpty")}</p>}
                {workspace.mounts.map((mount) => (
                  <div key={`${mount.alias ?? ""}:${mount.path}`} className="flex items-center gap-1.5" data-testid="acp-workspace-mount">
                    {readOnly(mount) ? <Lock aria-hidden className="size-3 shrink-0 text-muted-foreground" /> : <FolderOpen aria-hidden className="size-3 shrink-0 text-muted-foreground" />}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1">
                        {mount.alias && <span className="truncate font-mono">{mount.alias}</span>}
                        <Badge variant="outline" className="shrink-0 px-1 py-0 text-[9px]">{t(`workspace.access.${readOnly(mount) ? "read_only" : "read_write"}`)}</Badge>
                        {mount.link_skills && <Badge variant="outline" className="shrink-0 px-1 py-0 text-[9px]">{t("workspace.linkSkills")}</Badge>}
                      </div>
                      <div className="truncate text-[11px] text-muted-foreground" title={mount.path}>{mount.path}</div>
                      {mount.data_pool && (
                        <div className="mt-1 space-y-0.5 text-[10px] text-muted-foreground">
                          <div className="flex flex-wrap items-center gap-1">
                            <Badge variant="outline" className="px-1 py-0 text-[9px]">
                              {mount.data_pool.status.replaceAll("_", " ")}
                            </Badge>
                            <span className="font-mono">{mount.data_pool.logical_uri}@v{mount.data_pool.version}</span>
                          </div>
                          {mount.data_pool.remote_path && (
                            <div className="truncate font-mono" title={mount.data_pool.remote_path}>
                              remote: {mount.data_pool.remote_path}
                            </div>
                          )}
                          {(mount.data_pool.ssh_host || mount.data_pool.network_zone || mount.data_pool.scheduler) && (
                            <div className="truncate">
                              {[mount.data_pool.ssh_host, mount.data_pool.network_zone, mount.data_pool.scheduler].filter(Boolean).join(" · ")}
                            </div>
                          )}
                        </div>
                      )}
                      {mount.description && !props.compact && <div className="text-[11px] text-muted-foreground/80">{mount.description}</div>}
                    </div>
                    <Button
                      size="icon-xs"
                      variant="ghost"
                      aria-label={t("workspace.removeMount")}
                      title={t("workspace.removeMount")}
                      disabled={busy}
                      onClick={() =>
                        void run(() =>
                          updateAcpWorkspace(workspace.id, {
                            mounts: workspace.mounts.filter((item) => item !== mount),
                          }),
                        )
                      }
                    >
                      <Trash2 className="size-3" />
                    </Button>
                  </div>
                ))}
                {!props.compact && (
                  addingMount ? (
                    <div className="space-y-1.5 rounded-md border p-2" data-testid="acp-workspace-mount-form">
                      <div className="flex gap-1">
                        <Button size="xs" variant={mountKind === "external" ? "secondary" : "ghost"} onClick={() => setMountKind("external")}>Directory</Button>
                        <Button size="xs" variant={mountKind === "data_pool" ? "secondary" : "ghost"} onClick={() => setMountKind("data_pool")}>Data lake asset</Button>
                      </div>
                      {mountKind === "external" ? (
                        <AcpHostPathInput
                          ariaLabel={t("workspace.mountPath")}
                          placeholder={t("workspace.mountPathPlaceholder")}
                          value={mountForm.path}
                          onChange={(path) => setMountForm({ ...mountForm, path })}
                          onSelectPath={(path) => setMountForm({ ...mountForm, path })}
                        />
                      ) : (
                        <div className="space-y-1.5">
                          <Select items={dataAssetItems} value={poolAssetId} onValueChange={(value) => setPoolAssetId(value ?? "")}>
                            <SelectTrigger aria-label="Pick a data lake asset…" className={selectClass}>
                              <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                              {dataAssetItems.map((asset) => (
                                <SelectItem key={asset.value} value={asset.value}>{asset.label}</SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                          <Input placeholder="version or tag (e.g. v1 / paper-v1; empty = latest)" value={poolVersion} onChange={(event) => setPoolVersion(event.target.value)} />
                        </div>
                      )}
                      <div className="flex gap-1.5">
                        <Input aria-label={t("workspace.mountAlias")} placeholder={t("workspace.mountAliasPlaceholder")} value={mountForm.alias} onChange={(event) => setMountForm({ ...mountForm, alias: event.target.value })} />
                        <Select
                          items={mountAccessItems}
                          value={mountForm.access}
                          onValueChange={(value) => setMountForm({ ...mountForm, access: value as AcpMountAccess })}
                        >
                          <SelectTrigger aria-label={t("workspace.mountAccess")} className={cn(selectClass, "shrink-0")}>
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            {mountAccessItems.map((access) => (
                              <SelectItem key={access.value} value={access.value}>{access.label}</SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                      </div>
                      <Input aria-label={t("workspace.mountDescription")} placeholder={t("workspace.mountDescriptionPlaceholder")} value={mountForm.description} onChange={(event) => setMountForm({ ...mountForm, description: event.target.value })} />
                      <label className="flex items-center gap-1.5 text-[11px]">
                        <Checkbox checked={mountForm.link_skills} onCheckedChange={(checked) => setMountForm({ ...mountForm, link_skills: Boolean(checked) })} />
                        {t("workspace.linkSkills")}
                      </label>
                      <div className="flex justify-end gap-1.5">
                        <Button size="xs" variant="ghost" disabled={busy} onClick={() => setAddingMount(false)}>{t("workspace.cancel")}</Button>
                        <Button
                          size="xs"
                          disabled={busy || (mountKind === "external" ? mountForm.path.trim().length === 0 : !poolAssetId)}
                          onClick={() =>
                            void run(
                              () =>
                                updateAcpWorkspace(workspace.id, {
                                  mounts: [
                                    ...workspace.mounts,
                                    mountKind === "data_pool"
                                      ? {
                                          path: "",
                                          alias: mountForm.alias.trim() || null,
                                          access: "read_only" as AcpMountAccess,
                                          source: {
                                            kind: "data_pool" as const,
                                            dataset_id: poolAssetId,
                                            version: poolVersion.trim() || null,
                                          },
                                          link_skills: mountForm.link_skills,
                                          description: mountForm.description.trim() || null,
                                        }
                                      : {
                                          path: mountForm.path.trim(),
                                          alias: mountForm.alias.trim() || null,
                                          access: mountForm.access,
                                          source: { kind: "external_dir" as const },
                                          link_skills: mountForm.link_skills,
                                          description: mountForm.description.trim() || null,
                                        },
                                  ],
                                }),
                              () => {
                                setAddingMount(false);
                                setMountForm({ path: "", alias: "", access: "read_only", link_skills: false, description: "" });
                                setPoolAssetId("");
                                setPoolVersion("");
                              },
                            )
                          }
                        >
                          {mountKind === "data_pool" ? <Database className="size-3" /> : <Link2 className="size-3" />}
                          {t("workspace.addMount")}
                        </Button>
                      </div>
                    </div>
                  ) : (
                    <Button size="xs" variant="secondary" className="w-full" disabled={busy} onClick={() => setAddingMount(true)}>
                      <Link2 className="size-3" />{t("workspace.addMount")}
                    </Button>
                  )
                )}
              </CardContent>
            </Card>
          </section>
        </>
      )}

      {showFiles && (
        <section className={fillHeight ? "flex min-h-0 flex-1 flex-col" : undefined}>
          <InspectorHeading className="shrink-0">{t("workspace.files")}</InspectorHeading>
          <AcpWorkspaceFiles
            fillHeight={fillHeight}
            workspaceId={workspace.id}
            dir={dir}
            onDirChange={(next) => {
              setDir(next);
              setRequestedPath(null);
            }}
            reloadKey={props.reloadKey}
            requestedPath={requestedPath}
            onBusyChange={setBusy}
          />
        </section>
      )}

      {showFiles && workspace.kind === "managed" && (
        <section className={fillHeight ? "max-h-1/3 shrink-0 overflow-y-auto" : undefined} data-testid="acp-workspace-outputs">
          <InspectorHeading>{t("workspace.outputs")}</InspectorHeading>
          <Card size="sm" className="gap-0 py-0">
            <CardContent className="space-y-1 p-2 text-xs">
              {outputs === null ? (
                <p className="text-[11px] text-muted-foreground">{t("workspace.outputsUnavailable")}</p>
              ) : outputs.length === 0 ? (
                <p className="text-[11px] text-muted-foreground">{t("workspace.outputsEmpty")}</p>
              ) : (
                outputs.map((entry) => (
                  <button
                    key={entry.rel_path}
                    type="button"
                    className="flex w-full items-center gap-1.5 rounded-sm px-1 py-0.5 text-left hover:bg-accent"
                    title={entry.rel_path}
                    data-testid="acp-workspace-output"
                    onClick={() => {
                      setDir(entry.rel_path.split("/").slice(0, -1).join("/"));
                      setRequestedPath(entry.rel_path);
                    }}
                  >
                    <span className="min-w-0 flex-1 truncate font-mono">{entry.rel_path.replace(/^outputs\//, "")}</span>
                    <span className="shrink-0 text-[10px] tabular-nums text-muted-foreground">{entry.size} B</span>
                  </button>
                ))
              )}
              <Button
                size="xs"
                variant="secondary"
                className="mt-1.5 w-full"
                data-testid="acp-workspace-promote"
                disabled={busy || outputs === null || outputs.length === 0}
                onClick={() =>
                  void run(async () => {
                    const result = await promoteToDatalake({
                      workspace_id: workspace.id,
                      namespace: workspace.tags[0] || "promoted",
                    });
                    const uri = result.logical_uri ?? (result.asset?.id ? `datalake://${result.asset.id}` : "");
                    toast.success(`Promoted to data lake: ${uri}`);
                    return result;
                  })
                }
              >
                <Database className="size-3" /> Promote to Data Lake
              </Button>
            </CardContent>
          </Card>
        </section>
      )}

      {props.includeGit !== false && (
        <AcpWorkspaceGit workspaceId={workspace.id} reloadKey={props.reloadKey} onGitChange={setHasGit} />
      )}

      {showSettings && <Dialog open={deleting !== null} onOpenChange={(open) => { if (!open) setDeleting(null); }}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t("workspace.deleteWorkspaceTitle")}</DialogTitle>
            <DialogDescription>{t("workspace.deleteWorkspaceDesc", { name: workspace.name })}</DialogDescription>
          </DialogHeader>
          <div className="space-y-1.5 text-xs">
            {workspace.kind === "managed" && (
              <label className="flex items-center gap-1.5">
                <Checkbox checked={deleting?.delete_files ?? false} onCheckedChange={(checked) => setDeleting((current) => current && { ...current, delete_files: Boolean(checked) })} />
                {t("workspace.deleteFilesToo")}
              </label>
            )}
            {workspace.kind === "worktree" && (
              <>
                <p className="text-muted-foreground">{t("workspace.deleteWorktreeNote")}</p>
                <label className="flex items-center gap-1.5">
                  <Checkbox checked={deleting?.force ?? false} onCheckedChange={(checked) => setDeleting((current) => current && { ...current, force: Boolean(checked) })} />
                  {t("workspace.forceDiscard")}
                </label>
                <label className="flex items-center gap-1.5">
                  <Checkbox checked={deleting?.delete_branch ?? false} onCheckedChange={(checked) => setDeleting((current) => current && { ...current, delete_branch: Boolean(checked) })} />
                  {t("workspace.deleteBranch")}
                </label>
              </>
            )}
          </div>
          <DialogFooter>
            <Button variant="ghost" disabled={busy} onClick={() => setDeleting(null)}>{t("workspace.cancel")}</Button>
            <Button variant="destructive" disabled={busy} onClick={() => void run(() => deleteAcpWorkspace(workspace.id, deleting ?? undefined), () => setDeleting(null))}>
              {t("workspace.deleteWorkspace")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>}
    </div>
  );
}
