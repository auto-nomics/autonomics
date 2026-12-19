// Tabbed asset inspector for the Data Lake view: clean header with copyable
// logical URI, version switcher, and three focused tabs (Files, Replicas,
// Versions & Lineage) to eliminate vertical clutter.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  BookOpen,
  CheckCircle2,
  Copy,
  FileText,
  GitBranch,
  HardDrive,
  Plus,
  RefreshCw,
  Server,
  Tag,
  Trash2,
  Undo2,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { openWikiEntry } from "@/features/wiki";
import { cn } from "@/lib/utils";
import {
  formatBytes,
  type DatalakeAssetDetail,
  type DatalakeLocation,
  type DatalakeReplica,
  type DatalakeVersion,
} from "./datalake-api";
import { SyncReplicaDialog } from "./datalake-dialogs";

function formatTimestamp(ms: number | null | undefined): string {
  if (!ms) return "";
  return new Date(ms).toLocaleString();
}

function replicaStatusDot(status: DatalakeReplica["status"]): string {
  switch (status) {
    case "available":
      return "bg-emerald-500";
    case "syncing":
      return "bg-amber-500";
    case "stale":
    case "missing":
      return "bg-destructive";
    default:
      return "bg-muted-foreground/40";
  }
}

export function DatalakeDetail({
  detail,
  locations,
  activeVersion,
  filesProfile,
  preview,
  lineage,
  busy,
  onSelectVersion,
  onPreviewFile,
  onClosePreview,
  onDeleteAsset,
  onUndropAsset,
  onAddTag,
  onRemoveTag,
  onVerifyReplica,
  onSetPrimaryReplica,
  onSyncReplica,
}: {
  detail: DatalakeAssetDetail;
  locations: DatalakeLocation[];
  activeVersion: DatalakeVersion | undefined;
  filesProfile: Record<string, unknown> | null;
  preview: { path: string; content: string; truncated: boolean; size: number } | null;
  lineage: Record<string, unknown> | null;
  busy: boolean;
  onSelectVersion: (version: number) => void;
  onPreviewFile: (path: string) => void;
  onClosePreview: () => void;
  onDeleteAsset: () => void;
  onUndropAsset: () => void;
  onAddTag: (tagName: string) => Promise<void>;
  onRemoveTag: (tagName: string) => void;
  onVerifyReplica: (replicaId: string) => void;
  onSetPrimaryReplica: (replicaId: string) => void;
  onSyncReplica: (input: {
    source_replica_id?: string;
    target_location_id: string;
    target_path: string;
    storage_mode: "managed" | "linked";
  }) => Promise<void>;
}) {
  const { t } = useTranslation("datalake");
  const versionItems = detail.versions.map((ver) => ({ value: String(ver.version), label: `v${ver.version} · ${formatBytes(ver.total_bytes)}` }));
  const [activeTab, setActiveTab] = useState("files");
  const [addingTag, setAddingTag] = useState(false);
  const [newTag, setNewTag] = useState("");
  const [syncDialogOpen, setSyncDialogOpen] = useState(false);

  const versionTag = activeVersion ? `v${activeVersion.version}` : "";
  const locationLabel = (id: string) =>
    locations.find((loc) => loc.id === id)?.name ?? id;

  const copyText = (text: string, successMessage: string) => {
    void navigator.clipboard?.writeText(text).then(
      () => toast.success(successMessage),
      () => {},
    );
  };

  const submitTag = async () => {
    const trimmed = newTag.trim();
    if (!trimmed || !versionTag) return;
    await onAddTag(trimmed);
    setNewTag("");
    setAddingTag(false);
  };

  const headers = Array.isArray(filesProfile?.headers)
    ? (filesProfile.headers as unknown[]).map(String)
    : [];
  const headerSample = Array.isArray(filesProfile?.header_sample)
    ? (filesProfile.header_sample as unknown[]).map(String)
    : [];
  const filesList = Array.isArray(filesProfile?.files)
    ? (filesProfile.files as Array<{ path: string; bytes: number }>)
    : [];
  const hasProfileContent =
    headers.length > 0 || headerSample.length > 0 || filesList.length > 0;

  return (
    <div className="mx-auto flex w-full max-w-4xl flex-col gap-5" data-testid="datalake-detail">
      {/* Header */}
      <header className="space-y-3">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="truncate text-lg font-semibold tracking-tight text-foreground">
                {detail.asset.title}
              </h2>
              {detail.asset.deleted_at && (
                <Badge variant="destructive" className="h-5 px-1.5 text-[10px]">
                  {t("list.deleted")}
                </Badge>
              )}
            </div>
            <button
              type="button"
              className="mt-1 inline-flex max-w-full items-center gap-1.5 rounded-md px-1.5 py-0.5 -ml-1.5 font-mono text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
              title={t("detail.copyUri")}
              onClick={() => copyText(detail.logical_uri, t("detail.copiedUri"))}
            >
              <span className="truncate">{detail.logical_uri}</span>
              <Copy className="size-3 shrink-0" />
            </button>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            {detail.versions.length > 1 ? (
              <Select
                items={versionItems}
                value={activeVersion ? String(activeVersion.version) : ""}
                onValueChange={(value) => onSelectVersion(Number(value))}
              >
                <SelectTrigger size="sm" aria-label={t("detail.versions.history")}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {versionItems.map((ver) => (
                    <SelectItem key={ver.value} value={ver.value}>{ver.label}</SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : activeVersion ? (
              <Badge variant="secondary" className="h-7 px-2 font-mono text-xs font-normal">
                v{activeVersion.version} · {formatBytes(activeVersion.total_bytes)}
              </Badge>
            ) : null}

            {detail.asset.deleted_at ? (
              <Button size="sm" variant="secondary" disabled={busy} onClick={onUndropAsset}>
                <Undo2 className="size-3.5" />
                {t("detail.restore")}
              </Button>
            ) : (
              <Button
                size="sm"
                variant="ghost"
                className="text-muted-foreground hover:text-destructive"
                disabled={busy}
                onClick={onDeleteAsset}
              >
                <Trash2 className="size-3.5" />
                {t("detail.moveToTrash")}
              </Button>
            )}
          </div>
        </div>

        {/* Compact metadata strip */}
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge variant="outline" className="text-[11px] font-normal text-muted-foreground">
            {detail.namespace.full_name}
          </Badge>
          <Badge variant="outline" className="text-[11px] font-normal text-muted-foreground">
            {detail.asset.kind}
          </Badge>
          {detail.asset.format && (
            <Badge variant="outline" className="text-[11px] font-normal text-muted-foreground">
              {detail.asset.format}
            </Badge>
          )}
          {detail.asset.tags.map((tag) => (
            <Badge key={tag} variant="secondary" className="text-[11px] font-normal">
              #{tag}
            </Badge>
          ))}
        </div>

        {detail.asset.description && (
          <p className="text-xs leading-relaxed text-muted-foreground">
            {detail.asset.description}
          </p>
        )}
      </header>

      {/* Tabs */}
      <Tabs value={activeTab} onValueChange={setActiveTab} className="gap-4">
        <TabsList variant="line" className="w-full justify-start border-b border-border/70 pb-1">
          <TabsTrigger value="files" className="flex-none border-0 px-3 text-xs">
            <FileText className="size-3.5" />
            {t("detail.tabs.files")}
            {activeVersion && activeVersion.file_count > 0 && (
              <span className="ml-0.5 text-[11px] text-muted-foreground">
                {activeVersion.file_count}
              </span>
            )}
          </TabsTrigger>
          <TabsTrigger value="replicas" className="flex-none border-0 px-3 text-xs">
            <HardDrive className="size-3.5" />
            {t("detail.tabs.replicas")}
            <span className="ml-0.5 text-[11px] text-muted-foreground">
              {detail.replicas.length}
            </span>
          </TabsTrigger>
          <TabsTrigger value="versions" className="flex-none border-0 px-3 text-xs">
            <GitBranch className="size-3.5" />
            {t("detail.tabs.versions")}
            <span className="ml-0.5 text-[11px] text-muted-foreground">
              {detail.versions.length}
            </span>
          </TabsTrigger>
        </TabsList>

        {/* Tab 1: Files & Schema */}
        <TabsContent value="files" className="space-y-4">
          {!hasProfileContent ? (
            <div className="rounded-lg border border-dashed border-border/80 px-4 py-8 text-center text-xs text-muted-foreground">
              {t("detail.files.noProfile")}
            </div>
          ) : (
            <>
              {headers.length > 0 && (
                <section className="space-y-2">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    {t("detail.files.headers")} ({headers.length})
                  </h3>
                  <div className="flex flex-wrap gap-1.5">
                    {headers.map((header, index) => (
                      <Badge
                        key={`${header}-${index}`}
                        variant="secondary"
                        className="font-mono text-[11px] font-normal"
                      >
                        {header}
                      </Badge>
                    ))}
                  </div>
                </section>
              )}

              {headerSample.length > 0 && (
                <section className="space-y-2">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    {t("detail.files.sample")}
                  </h3>
                  <pre className="max-h-40 overflow-auto rounded-lg border border-border/70 bg-muted/30 p-3 font-mono text-[11px] leading-relaxed">
                    {headerSample.join("\n")}
                  </pre>
                </section>
              )}

              {filesList.length > 0 && (
                <section className="space-y-2">
                  <h3 className="text-xs font-medium text-muted-foreground">
                    {t("detail.files.fileList")}
                  </h3>
                  <div className="divide-y divide-border/50 overflow-hidden rounded-lg border border-border/70">
                    {filesList.map((file) => {
                      const active = preview?.path === file.path;
                      return (
                        <button
                          key={file.path}
                          type="button"
                          className={cn(
                            "flex w-full items-center gap-2 px-3 py-2 text-left text-xs transition-colors hover:bg-accent/60",
                            active && "bg-accent",
                          )}
                          onClick={() => onPreviewFile(file.path)}
                        >
                          <FileText className="size-3.5 shrink-0 text-muted-foreground" />
                          <span className="min-w-0 flex-1 truncate font-mono text-[11px]">
                            {file.path}
                          </span>
                          <span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
                            {formatBytes(file.bytes)}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                  {filesProfile?.truncated === true && (
                    <p className="text-[11px] text-muted-foreground">
                      {t("detail.files.moreOmitted")}
                    </p>
                  )}
                </section>
              )}
            </>
          )}

          {preview && (
            <div className="overflow-hidden rounded-lg border border-border/80 bg-card">
              <div className="flex items-center gap-2 border-b border-border/70 bg-muted/30 px-3 py-1.5 text-xs">
                <span className="min-w-0 flex-1 truncate font-mono text-[11px]">
                  {preview.path}
                </span>
                <span className="shrink-0 text-[11px] text-muted-foreground">
                  {formatBytes(preview.size)}
                  {preview.truncated ? ` (${t("detail.files.previewTruncated")})` : ""}
                </span>
                <Button
                  size="icon-xs"
                  variant="ghost"
                  title={t("detail.files.closePreview")}
                  onClick={onClosePreview}
                >
                  <X className="size-3.5" />
                </Button>
              </div>
              <pre className="max-h-72 overflow-auto p-3 font-mono text-[11px] leading-relaxed">
                {preview.content}
              </pre>
            </div>
          )}
        </TabsContent>

        {/* Tab 2: Physical Replicas */}
        <TabsContent value="replicas" className="space-y-3">
          {detail.replicas.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border/80 px-4 py-8 text-center text-xs text-muted-foreground">
              {t("detail.replicas.empty")}
            </div>
          ) : (
            <div className="space-y-2">
              {detail.replicas.map((replica) => (
                <div
                  key={replica.id}
                  className="rounded-lg border border-border/70 bg-card/50 p-3 text-xs"
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={cn(
                        "size-2 shrink-0 rounded-full",
                        replicaStatusDot(replica.status),
                      )}
                    />
                    <Server className="size-3.5 shrink-0 text-muted-foreground" />
                    <span className="font-medium">
                      {replica.location_name ?? locationLabel(replica.location_id)}
                    </span>
                    {replica.is_primary && (
                      <Badge variant="secondary" className="h-5 px-1.5 text-[10px]">
                        {t("detail.replicas.primary")}
                      </Badge>
                    )}
                    <Badge variant="outline" className="h-5 px-1.5 text-[10px] font-normal">
                      {t(`storageMode.${replica.storage_mode}`)}
                    </Badge>
                    <Badge
                      variant={replica.status === "available" ? "outline" : "destructive"}
                      className="h-5 px-1.5 text-[10px] font-normal"
                    >
                      {t(`detail.replicas.status.${replica.status}`)}
                    </Badge>
                    {replica.network_zone && (
                      <Badge variant="outline" className="h-5 px-1.5 text-[10px] font-normal">
                        {replica.network_zone}
                      </Badge>
                    )}
                    <span className="ml-auto text-[11px] text-muted-foreground">
                      {replica.verified_at
                        ? t("detail.replicas.verifiedAt", {
                            time: formatTimestamp(replica.verified_at),
                          })
                        : t("detail.replicas.neverVerified")}
                    </span>
                  </div>

                  <div className="mt-2 flex items-center gap-1.5">
                    <code
                      className="min-w-0 flex-1 truncate rounded bg-muted/50 px-2 py-1 font-mono text-[11px] text-foreground/90"
                      title={replica.path}
                    >
                      {replica.path}
                    </code>
                    <Button
                      size="icon-xs"
                      variant="ghost"
                      title={t("detail.copyPath")}
                      onClick={() => copyText(replica.path, t("detail.copiedPath"))}
                    >
                      <Copy className="size-3.5" />
                    </Button>
                    <Button
                      size="xs"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => onVerifyReplica(replica.id)}
                    >
                      <CheckCircle2 className="size-3.5" />
                      {t("detail.replicas.verify")}
                    </Button>
                    {!replica.is_primary && (
                      <Button
                        size="xs"
                        variant="ghost"
                        disabled={busy}
                        onClick={() => onSetPrimaryReplica(replica.id)}
                      >
                        {t("detail.replicas.setPrimary")}
                      </Button>
                    )}
                  </div>
                </div>
              ))}
            </div>
          )}

          {activeVersion && (
            <div className="pt-1">
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                onClick={() => setSyncDialogOpen(true)}
              >
                <RefreshCw className="size-3.5" />
                {t("detail.replicas.syncReplica")}
              </Button>
            </div>
          )}
        </TabsContent>

        {/* Tab 3: Versions, Tags, Lineage & Wiki */}
        <TabsContent value="versions" className="space-y-5">
          {/* Versions */}
          <section className="space-y-2">
            <h3 className="text-xs font-medium text-muted-foreground">
              {t("detail.versions.history")}
            </h3>
            <div className="divide-y divide-border/50 overflow-hidden rounded-lg border border-border/70">
              {detail.versions.map((ver) => {
                const selected = activeVersion?.version === ver.version;
                return (
                  <button
                    key={ver.id}
                    type="button"
                    className={cn(
                      "flex w-full items-center gap-3 px-3 py-2 text-left text-xs transition-colors hover:bg-accent/60",
                      selected && "bg-accent",
                    )}
                    onClick={() => onSelectVersion(ver.version)}
                  >
                    <Badge
                      variant={selected ? "default" : "outline"}
                      className="h-5 px-1.5 font-mono text-[10px]"
                    >
                      v{ver.version}
                    </Badge>
                    <span className="text-foreground">
                      {t("detail.versions.filesCount", { count: ver.file_count })} ·{" "}
                      {formatBytes(ver.total_bytes)}
                    </span>
                    {ver.notes && (
                      <span className="min-w-0 flex-1 truncate text-muted-foreground">
                        {ver.notes}
                      </span>
                    )}
                    <span className="ml-auto shrink-0 text-[11px] text-muted-foreground">
                      {formatTimestamp(ver.created_at)}
                    </span>
                  </button>
                );
              })}
            </div>
          </section>

          {/* Version tags */}
          <section className="space-y-2">
            <h3 className="text-xs font-medium text-muted-foreground">
              {t("detail.versions.tags")}
            </h3>
            <div className="flex flex-wrap items-center gap-1.5">
              {detail.tags.map((tag) => (
                <Badge key={tag.tag_name} variant="secondary" className="gap-1 pr-1 text-xs font-normal">
                  <Tag className="size-3 text-muted-foreground" />
                  {tag.tag_name}
                  <button
                    type="button"
                    className="ml-0.5 rounded-sm p-0.5 text-muted-foreground hover:bg-background/60 hover:text-foreground"
                    title={t("detail.versions.removeTag")}
                    onClick={() => onRemoveTag(tag.tag_name)}
                  >
                    <X className="size-3" />
                  </button>
                </Badge>
              ))}

              {addingTag ? (
                <form
                  className="inline-flex items-center gap-1"
                  onSubmit={(e) => {
                    e.preventDefault();
                    void submitTag();
                  }}
                >
                  <Input
                    autoFocus
                    className="h-6 w-36 text-xs"
                    placeholder={t("detail.versions.tagPlaceholder")}
                    value={newTag}
                    disabled={busy}
                    onChange={(e) => setNewTag(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Escape") {
                        setAddingTag(false);
                        setNewTag("");
                      }
                    }}
                  />
                  <Button
                    type="submit"
                    size="xs"
                    disabled={busy || !newTag.trim() || !versionTag}
                  >
                    {versionTag}
                  </Button>
                  <Button
                    type="button"
                    size="icon-xs"
                    variant="ghost"
                    onClick={() => {
                      setAddingTag(false);
                      setNewTag("");
                    }}
                  >
                    <X className="size-3" />
                  </Button>
                </form>
              ) : (
                <Button
                  size="xs"
                  variant="outline"
                  disabled={!versionTag}
                  onClick={() => setAddingTag(true)}
                >
                  <Plus className="size-3" />
                  {t("detail.versions.addTag")}
                </Button>
              )}
            </div>
          </section>

          {/* Lineage */}
          <section className="space-y-2">
            <h3 className="text-xs font-medium text-muted-foreground">
              {t("detail.versions.lineage")}
            </h3>
            {detail.lineage_parents.length === 0 && detail.lineage_children.length === 0 ? (
              <p className="text-xs text-muted-foreground">{t("detail.versions.noLineage")}</p>
            ) : (
              <div className="space-y-1.5 rounded-lg border border-border/70 bg-muted/20 p-3 text-xs text-muted-foreground">
                {detail.lineage_parents.length > 0 && (
                  <div>
                    <span className="font-medium text-foreground">
                      {t("detail.versions.parents")}:{" "}
                    </span>
                    <span className="font-mono">{detail.lineage_parents.join(", ")}</span>
                  </div>
                )}
                {detail.lineage_children.length > 0 && (
                  <div>
                    <span className="font-medium text-foreground">
                      {t("detail.versions.children")}:{" "}
                    </span>
                    <span className="font-mono">{detail.lineage_children.join(", ")}</span>
                  </div>
                )}
                {lineage && Array.isArray((lineage as { nodes?: unknown }).nodes) && (
                  <div>
                    <span className="font-medium text-foreground">
                      {t("detail.versions.nodes")}:{" "}
                    </span>
                    {(lineage.nodes as Array<Record<string, unknown>>)
                      .map((node) => String(node.asset_title ?? node.version_id))
                      .join(" → ")}
                  </div>
                )}
              </div>
            )}
          </section>

          {/* Wiki entries */}
          <section className="space-y-2">
            <h3 className="text-xs font-medium text-muted-foreground">
              {t("detail.versions.wikiLinks")}
            </h3>
            {detail.asset.wiki_entry_ids.length === 0 ? (
              <p className="text-xs text-muted-foreground">{t("detail.versions.noWikiLinks")}</p>
            ) : (
              <div className="flex flex-wrap gap-1.5">
                {detail.asset.wiki_entry_ids.map((entryId) => {
                  const known = detail.wiki_entries?.find((entry) => entry.id === entryId);
                  return (
                    <Button
                      key={entryId}
                      size="xs"
                      variant="outline"
                      onClick={() =>
                        openWikiEntry(entryId, { title: known?.title ?? entryId })
                      }
                    >
                      <BookOpen className="size-3" />
                      {known?.title ?? entryId}
                    </Button>
                  );
                })}
              </div>
            )}
          </section>
        </TabsContent>
      </Tabs>

      <SyncReplicaDialog
        open={syncDialogOpen}
        onOpenChange={setSyncDialogOpen}
        assetTitle={detail.asset.title}
        versionTag={versionTag}
        locations={locations}
        busy={busy}
        onSubmit={async (input) => {
          await onSyncReplica({
            source_replica_id: detail.replicas[0]?.id || undefined,
            ...input,
          });
          setSyncDialogOpen(false);
        }}
      />
    </div>
  );
}
