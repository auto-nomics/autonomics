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
import {
  cleanAcpWorkspace,
  deleteAcpWorkspace,
  fetchAcpWorkspaceDiff,
  fetchAcpWorkspaceGit,
  fetchAcpWorkspaceOutputs,
  updateAcpWorkspace,
  type AcpGitDiff,
  type AcpGitInfo,
  type AcpProducedOutput,
} from "./acp-workspace-api";

const selectClass = "h-7 w-full min-w-0 rounded-md border border-input bg-background px-1.5 text-[11px]";

export function AcpWorkspacePanel(props: {
  workspace: AcpWorkspace;
  /** Fits under a session's own settings: fewer rows, no description. */
  compact?: boolean;
  /** Changes whenever the workspace's files may have changed. */
  reloadKey?: unknown;
  onNewSession?: (workspaceId: string) => void;
  onNewWorktree?: (workspaceId: string) => void;
}) {
  const { t } = useTranslation("acp");
  const { workspace } = props;
  const [busy, setBusy] = useState(false);
  const [dir, setDir] = useState("");
  const [requestedPath, setRequestedPath] = useState<string | null>(null);
  const [outputs, setOutputs] = useState<AcpProducedOutput[] | null>(null);
  const [git, setGit] = useState<AcpGitInfo | null>(null);
  const [diff, setDiff] = useState<AcpGitDiff | null>(null);
  const [diffPath, setDiffPath] = useState<string | null>(null);
  const [diffText, setDiffText] = useState<string | null>(null);
  const [addingMount, setAddingMount] = useState(false);
  const [mountForm, setMountForm] = useState({ path: "", alias: "", access: "read_only" as AcpMountAccess, link_skills: false, description: "" });
  const [deleting, setDeleting] = useState<{ delete_files: boolean; force: boolean; delete_branch: boolean } | null>(null);
  const [locations, setLocations] = useState<DatalakeLocation[]>([]);
  const [targetLocationId, setTargetLocationId] = useState(workspace.target_location_id ?? "");
  const [remoteRootPath, setRemoteRootPath] = useState(workspace.remote_root_path ?? "");
  const [dataAssets, setDataAssets] = useState<DatalakeAssetSummary[]>([]);
  const [mountKind, setMountKind] = useState<"external" | "data_pool">("external");
  const [poolAssetId, setPoolAssetId] = useState("");
  const [poolVersion, setPoolVersion] = useState("");

  useEffect(() => {
    setTargetLocationId(workspace.target_location_id ?? "");
    setRemoteRootPath(workspace.remote_root_path ?? "");
  }, [workspace.target_location_id, workspace.remote_root_path]);

  useEffect(() => {
    let active = true;
    void fetchDatalakeLocations()
      .then((found) => {
        if (active) setLocations(found);
      })
      .catch(() => {});
    void searchDatalakeAssets({ limit: 200 })
      .then((found) => {
        if (active) setDataAssets(found);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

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
  }, [workspace.id, workspace.kind, props.reloadKey]);

  useEffect(() => {
    let active = true;
    void fetchAcpWorkspaceGit(workspace.id)
      .then(async (info) => {
        if (!active) return;
        setGit(info);
        // The changed-file list is read with the branch: a repository with
        // no changes is still shown, with an empty list.
        setDiff(info ? await fetchAcpWorkspaceDiff(workspace.id) : null);
      })
      .catch(() => {
        if (active) {
          setGit(null);
          setDiff(null);
        }
      });
    return () => {
      active = false;
    };
  }, [workspace.id, workspace.kind, props.reloadKey]);

  const openDiff = async (path: string) => {
    setDiffPath(path);
    setDiffText(null);
    try {
      const result = await fetchAcpWorkspaceDiff(workspace.id, path);
      setDiffText(result?.diff ?? null);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const readOnly = (mount: AcpWorkspace["mounts"][number]) => (mount.access ?? "read_only") === "read_only";

  return (
    <div className="space-y-4" data-testid="acp-workspace-panel" data-workspace-kind={workspace.kind}>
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
              <Button size="xs" variant="secondary" disabled={busy || !git} title={!git ? t("workspace.worktreeNeedsGit") : undefined} onClick={() => props.onNewWorktree?.(workspace.id)}>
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
            <select
              aria-label="Target data-lake location"
              className={selectClass}
              value={targetLocationId}
              onChange={(event) => setTargetLocationId(event.target.value)}
            >
              <option value="">Local machine only</option>
              {locations.map((loc) => (
                <option key={loc.id} value={loc.id}>
                  {loc.name}{loc.network_zone ? ` · ${loc.network_zone}` : ""}{loc.ssh_host ? ` (${loc.ssh_host})` : ""}
                </option>
              ))}
            </select>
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
                      <select className={selectClass} value={poolAssetId} onChange={(event) => setPoolAssetId(event.target.value)}>
                        <option value="">Pick a data lake asset…</option>
                        {dataAssets.map((asset) => (
                          <option key={asset.id} value={asset.id}>{asset.title} ({asset.namespace}/{asset.slug})</option>
                        ))}
                      </select>
                      <Input placeholder="version or tag (e.g. v1 / paper-v1; empty = latest)" value={poolVersion} onChange={(event) => setPoolVersion(event.target.value)} />
                    </div>
                  )}
                  <div className="flex gap-1.5">
                    <Input aria-label={t("workspace.mountAlias")} placeholder={t("workspace.mountAliasPlaceholder")} value={mountForm.alias} onChange={(event) => setMountForm({ ...mountForm, alias: event.target.value })} />
                    <select aria-label={t("workspace.mountAccess")} className={cn(selectClass, "shrink-0")} value={mountForm.access} onChange={(event) => setMountForm({ ...mountForm, access: event.target.value as AcpMountAccess })}>
                      <option value="read_only">{t("workspace.access.read_only")}</option>
                      <option value="read_write">{t("workspace.access.read_write")}</option>
                    </select>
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

      <section>
        <InspectorHeading>{t("workspace.files")}</InspectorHeading>
        <AcpWorkspaceFiles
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

      {workspace.kind === "managed" && (
        <section data-testid="acp-workspace-outputs">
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

      {git && (
        <section data-testid="acp-workspace-git">
          <InspectorHeading>{t("workspace.changes")}</InspectorHeading>
          <Card size="sm" className="gap-0 py-0">
            <CardContent className="space-y-1.5 p-2.5 text-xs">
              <div className="flex items-center gap-1.5 text-muted-foreground">
                <Badge variant="outline" className="px-1 py-0 text-[9px]">{git.branch ?? t("workspace.detached")}</Badge>
                <span className="font-mono">{git.head_short}</span>
                {git.ahead != null && git.ahead > 0 && <span>↑{git.ahead}</span>}
                {git.behind != null && git.behind > 0 && <span>↓{git.behind}</span>}
                <span className="ml-auto">{t("workspace.dirtyCount", { count: git.dirty_count })}</span>
              </div>
              {!diff || diff.files.length === 0 ? (
                <p className="text-[11px] text-muted-foreground">{t("workspace.noChanges")}</p>
              ) : (
                <ul className="space-y-0.5">
                  {diff.files.map((file) => (
                    <li key={file.path}>
                      <button
                        type="button"
                        className={cn("flex w-full items-center gap-1.5 rounded-sm px-1 py-0.5 text-left hover:bg-accent", diffPath === file.path && "bg-accent")}
                        onClick={() => void openDiff(file.path)}
                      >
                        <Badge variant="outline" className="shrink-0 px-1 py-0 text-[9px]">{t(`workspace.fileStatus.${file.status}`, { defaultValue: file.status })}</Badge>
                        <span className="min-w-0 flex-1 truncate font-mono">{file.path}</span>
                        {file.additions != null && <span className="shrink-0 text-[10px] text-emerald-600 tabular-nums">+{file.additions}</span>}
                        {file.deletions != null && <span className="shrink-0 text-[10px] text-red-600 tabular-nums">-{file.deletions}</span>}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              {diffPath && (
                <div className="rounded-md border">
                  <div className="border-b px-2 py-1 font-mono text-[11px]">{diffPath}</div>
                  {diffText === null ? (
                    <p className="p-2 text-[11px] text-muted-foreground">{t("workspace.noDiff")}</p>
                  ) : (
                    <pre className="max-h-64 overflow-auto p-2 font-mono text-[10px]">{diffText}</pre>
                  )}
                </div>
              )}
            </CardContent>
          </Card>
        </section>
      )}

      <Dialog open={deleting !== null} onOpenChange={(open) => { if (!open) setDeleting(null); }}>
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
      </Dialog>
    </div>
  );
}
