// Data Lake workbench panel: simplified navigation sidebar (namespaces,
// locations, recycle bin), single-row search & register toolbar, unified empty
// states, and master-detail inspector with modal workflows.
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Database,
  Folder,
  FolderPlus,
  HardDrive,
  Layers,
  Loader2,
  MoreHorizontal,
  PanelLeft,
  Plus,
  RefreshCw,
  Search,
  Server,
  Trash2,
  Wifi,
  WifiOff,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { useEditorSidebarToggle } from "@/app/workbench/sidebar-toggle-registry";
import type { EditorId } from "@/app/workbench/workbench-store";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ContainerSidebarLayout } from "@/components/ui/container-sidebar";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { cn } from "@/lib/utils";
import {
  createDatalakeLocation,
  createDatalakeNamespace,
  createDatalakeWarehouse,
  deleteDatalakeAsset,
  fetchDatalakeFilePreview,
  fetchDatalakeFiles,
  fetchDatalakeLineage,
  fetchDatalakeLocations,
  fetchDatalakeNamespaces,
  fetchDatalakeWarehouses,
  inspectDatalakeAsset,
  probeDatalakeLocation,
  registerDatalakeAsset,
  removeDatalakeTag,
  searchDatalakeAssets,
  setDatalakeTag,
  setPrimaryDatalakeReplica,
  syncDatalakeReplica,
  undropDatalakeAsset,
  verifyDatalakeReplica,
  type DatalakeAssetDetail,
  type DatalakeAssetSummary,
  type DatalakeLocation,
  type DatalakeNamespace,
  type DatalakeRegisterRequest,
  type DatalakeVersion,
  type DatalakeWarehouse,
} from "./datalake-api";
import { DatalakeDetail } from "./datalake-detail";
import {
  AddLocationDialog,
  AddNamespaceDialog,
  AddWarehouseDialog,
  RegisterAssetDialog,
} from "./datalake-dialogs";

export function DatalakeView({
  editorId,
  initialAssetId,
  initialWikiEntryId,
}: {
  editorId?: EditorId;
  initialAssetId?: string | null;
  initialWikiEntryId?: string | null;
}) {
  const { t } = useTranslation("datalake");
  const [sidebarOpen, setSidebarOpen] = useState(true);
  useEditorSidebarToggle(editorId, () => setSidebarOpen((open) => !open));

  const [locations, setLocations] = useState<DatalakeLocation[]>([]);
  const [warehouses, setWarehouses] = useState<DatalakeWarehouse[]>([]);
  const [namespacesByWarehouse, setNamespacesByWarehouse] = useState<
    Record<string, DatalakeNamespace[]>
  >({});
  const [assets, setAssets] = useState<DatalakeAssetSummary[]>([]);
  const [loadingAssets, setLoadingAssets] = useState(false);

  const [query, setQuery] = useState("");
  const [namespaceFilter, setNamespaceFilter] = useState<string>("");
  const [locationFilter, setLocationFilter] = useState<string>("");
  const [zoneFilter, setZoneFilter] = useState<string>("");
  const [showTrash, setShowTrash] = useState(false);
  const [wikiFilter, setWikiFilter] = useState<string | null>(initialWikiEntryId ?? null);

  const [selectedAssetId, setSelectedAssetId] = useState<string | null>(
    initialAssetId ?? null,
  );
  const [detail, setDetail] = useState<DatalakeAssetDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [selectedVersion, setSelectedVersion] = useState<number | null>(null);
  const [filesProfile, setFilesProfile] = useState<Record<string, unknown> | null>(null);
  const [preview, setPreview] = useState<{
    path: string;
    content: string;
    truncated: boolean;
    size: number;
  } | null>(null);
  const [lineage, setLineage] = useState<Record<string, unknown> | null>(null);
  const [busy, setBusy] = useState(false);

  // Modal dialog states
  const [registerOpen, setRegisterOpen] = useState(false);
  const [locationDialogOpen, setLocationDialogOpen] = useState(false);
  const [warehouseDialogOpen, setWarehouseDialogOpen] = useState(false);
  const [namespaceTargetWarehouse, setNamespaceTargetWarehouse] =
    useState<DatalakeWarehouse | null>(null);

  const refreshTree = useCallback(async () => {
    try {
      const [locs, whs] = await Promise.all([
        fetchDatalakeLocations(),
        fetchDatalakeWarehouses(),
      ]);
      setLocations(locs);
      setWarehouses(whs);
      const entries = await Promise.all(
        whs.map(
          async (wh) =>
            [wh.id, await fetchDatalakeNamespaces(wh.id).catch(() => [])] as const,
        ),
      );
      setNamespacesByWarehouse(Object.fromEntries(entries));
    } catch (error) {
      toast.error((error as Error).message);
    }
  }, []);

  useEffect(() => {
    void refreshTree();
  }, [refreshTree]);

  const loadAssets = useCallback(async () => {
    setLoadingAssets(true);
    try {
      const found = await searchDatalakeAssets({
        query: query.trim() || undefined,
        namespace: namespaceFilter || undefined,
        location_id: locationFilter || undefined,
        network_zone: zoneFilter || undefined,
        wiki_entry_id: wikiFilter || undefined,
        include_deleted: showTrash,
        limit: 200,
      });
      setAssets(found);
      setSelectedAssetId((current) => {
        if (current && found.some((item) => item.id === current)) return current;
        return found[0]?.id ?? null;
      });
    } catch (error) {
      toast.error((error as Error).message);
    } finally {
      setLoadingAssets(false);
    }
  }, [query, namespaceFilter, locationFilter, zoneFilter, wikiFilter, showTrash]);

  useEffect(() => {
    const timer = window.setTimeout(() => void loadAssets(), 180);
    return () => window.clearTimeout(timer);
  }, [loadAssets]);

  const loadDetail = useCallback(async () => {
    if (!selectedAssetId) {
      setDetail(null);
      return;
    }
    setDetailLoading(true);
    setPreview(null);
    try {
      const found = await inspectDatalakeAsset(selectedAssetId);
      setDetail(found);
      setSelectedVersion((prev) => {
        if (prev && found.versions.some((v) => v.version === prev)) return prev;
        return found.asset.latest_version ?? found.versions[0]?.version ?? null;
      });
    } catch (error) {
      setDetail(null);
      toast.error((error as Error).message);
    } finally {
      setDetailLoading(false);
    }
  }, [selectedAssetId]);

  useEffect(() => {
    void loadDetail();
  }, [loadDetail]);

  const activeVersion: DatalakeVersion | undefined = useMemo(() => {
    if (!detail) return undefined;
    return (
      detail.versions.find((v) => v.version === selectedVersion) ??
      detail.versions[0]
    );
  }, [detail, selectedVersion]);

  const versionTag = activeVersion ? `v${activeVersion.version}` : undefined;

  useEffect(() => {
    if (!selectedAssetId || !versionTag) {
      setFilesProfile(null);
      setLineage(null);
      return;
    }
    let active = true;
    void fetchDatalakeFiles(selectedAssetId, versionTag)
      .then((profile) => {
        if (active) setFilesProfile(profile);
      })
      .catch(() => {
        if (active) setFilesProfile(null);
      });
    void fetchDatalakeLineage(selectedAssetId, versionTag)
      .then((graph) => {
        if (active) setLineage(graph as Record<string, unknown>);
      })
      .catch(() => {
        if (active) setLineage(null);
      });
    return () => {
      active = false;
    };
  }, [selectedAssetId, versionTag]);

  const run = async <T,>(
    action: () => Promise<T>,
    after?: (result: T) => Promise<void> | void,
  ) => {
    setBusy(true);
    try {
      const result = await action();
      await after?.(result);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const zones = useMemo(
    () =>
      Array.from(
        new Set(
          locations
            .map((l) => l.network_zone)
            .filter((z): z is string => Boolean(z)),
        ),
      ),
    [locations],
  );
  const zoneItems = [{ value: "", label: t("toolbar.allZones") }, ...zones.map((zone) => ({ value: zone, label: zone }))];

  const namespaceOptions = useMemo(
    () =>
      Array.from(
        new Set(
          warehouses.flatMap((w) =>
            (namespacesByWarehouse[w.id] ?? []).map((ns) => ns.full_name),
          ),
        ),
      ),
    [warehouses, namespacesByWarehouse],
  );

  const hasFilters = Boolean(
    query.trim() || namespaceFilter || locationFilter || zoneFilter || wikiFilter,
  );
  const isAllSelected = !namespaceFilter && !locationFilter && !zoneFilter && !wikiFilter && !showTrash;

  const clearAllFilters = () => {
    setQuery("");
    setNamespaceFilter("");
    setLocationFilter("");
    setZoneFilter("");
    setWikiFilter(null);
    setShowTrash(false);
  };

  const selectedLocationName =
    locations.find((l) => l.id === locationFilter)?.name ?? locationFilter;

  const defaultWarehouse = warehouses[0] ?? null;

  const handleRegisterAsset = async (request: DatalakeRegisterRequest) => {
    await run(
      () => registerDatalakeAsset(request),
      async (result) => {
        setRegisterOpen(false);
        await refreshTree();
        await loadAssets();
        const id = result?.asset?.id;
        if (id) {
          setSelectedAssetId(id);
          setSelectedVersion(null);
        }
        toast.success(t("dialogs.register.success"));
      },
    );
  };

  const handleCreateLocation = async (input: Partial<DatalakeLocation>) => {
    await run(
      () => createDatalakeLocation(input),
      async () => {
        setLocationDialogOpen(false);
        await refreshTree();
        toast.success(t("dialogs.location.success"));
      },
    );
  };

  const handleCreateWarehouse = async (input: { name: string; root_path: string }) => {
    await run(
      () => createDatalakeWarehouse(input),
      async () => {
        setWarehouseDialogOpen(false);
        await refreshTree();
        toast.success(t("dialogs.warehouse.success"));
      },
    );
  };

  const handleCreateNamespace = async (warehouseId: string, fullName: string) => {
    await run(
      () => createDatalakeNamespace(warehouseId, { full_name: fullName }),
      async () => {
        setNamespaceTargetWarehouse(null);
        await refreshTree();
        toast.success(t("dialogs.namespace.success"));
      },
    );
  };

  const sidebar = (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Sidebar Header */}
      <div className="tab-header flex items-center gap-2 overflow-x-auto border-b px-3">
        <Database className="size-4 text-muted-foreground" />
        <span className="text-xs font-semibold tracking-tight">{t("title")}</span>
        <span className="flex-1" />
        <Button
          size="icon-xs"
          variant="ghost"
          title={t("sidebar.refresh")}
          onClick={() => void refreshTree().then(loadAssets)}
        >
          <RefreshCw className="size-3.5" />
        </Button>
      </div>

      {/* Sidebar Body */}
      <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-2 py-3 text-xs">
        {/* Overview */}
        <button
          type="button"
          className={cn(
            "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left font-medium transition-colors",
            isAllSelected
              ? "bg-accent text-accent-foreground"
              : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
          )}
          onClick={clearAllFilters}
        >
          <Layers className="size-3.5 shrink-0" />
          <span className="min-w-0 flex-1 truncate">{t("sidebar.allAssets")}</span>
        </button>

        {/* Namespaces */}
        <section className="space-y-1">
          <div className="flex items-center gap-1 px-2 text-[11px] font-medium text-muted-foreground">
            <span className="flex-1">
              {warehouses.length > 1 ? t("sidebar.warehouses") : t("sidebar.namespaces")}
            </span>
            {defaultWarehouse && warehouses.length <= 1 && (
              <Button
                size="icon-xs"
                variant="ghost"
                title={t("sidebar.addNamespace")}
                onClick={() => setNamespaceTargetWarehouse(defaultWarehouse)}
              >
                <Plus className="size-3.5" />
              </Button>
            )}
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    title={t("sidebar.moreStorage")}
                  />
                }
              >
                <MoreHorizontal className="size-3.5" />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                {defaultWarehouse && (
                  <DropdownMenuItem
                    onClick={() => setNamespaceTargetWarehouse(defaultWarehouse)}
                  >
                    <FolderPlus className="size-3.5" />
                    {t("sidebar.addNamespace")}
                  </DropdownMenuItem>
                )}
                <DropdownMenuItem onClick={() => setWarehouseDialogOpen(true)}>
                  <HardDrive className="size-3.5" />
                  {t("sidebar.addWarehouse")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>

          {warehouses.length <= 1 ? (
            <div className="space-y-0.5">
              {namespaceOptions.length === 0 ? (
                <p className="px-2 py-1 text-[11px] text-muted-foreground/70">
                  {t("sidebar.emptyNamespaces")}
                </p>
              ) : (
                namespaceOptions.map((nsName) => {
                  const active = namespaceFilter === nsName && !showTrash;
                  return (
                    <button
                      key={nsName}
                      type="button"
                      className={cn(
                        "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left transition-colors",
                        active
                          ? "bg-accent font-medium text-accent-foreground"
                          : "text-foreground/80 hover:bg-accent/60 hover:text-foreground",
                      )}
                      onClick={() => {
                        setShowTrash(false);
                        setNamespaceFilter(active ? "" : nsName);
                      }}
                    >
                      <Folder className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="min-w-0 flex-1 truncate">{nsName}</span>
                    </button>
                  );
                })
              )}
            </div>
          ) : (
            <div className="space-y-2.5">
              {warehouses.map((wh) => {
                const nsList = namespacesByWarehouse[wh.id] ?? [];
                return (
                  <div key={wh.id} className="space-y-0.5">
                    <div className="flex items-center gap-1.5 px-2 py-0.5 text-[11px] text-muted-foreground">
                      <span className="min-w-0 flex-1 truncate font-medium text-foreground/80">
                        {wh.name}
                      </span>
                      <Button
                        size="icon-xs"
                        variant="ghost"
                        title={t("sidebar.addNamespace")}
                        onClick={() => setNamespaceTargetWarehouse(wh)}
                      >
                        <Plus className="size-3" />
                      </Button>
                    </div>
                    <div className="space-y-0.5 pl-2">
                      {nsList.map((ns) => {
                        const active = namespaceFilter === ns.full_name && !showTrash;
                        return (
                          <button
                            key={ns.id}
                            type="button"
                            className={cn(
                              "flex w-full items-center gap-2 rounded-md px-2 py-1 text-left transition-colors",
                              active
                                ? "bg-accent font-medium text-accent-foreground"
                                : "text-foreground/80 hover:bg-accent/60 hover:text-foreground",
                            )}
                            onClick={() => {
                              setShowTrash(false);
                              setNamespaceFilter(active ? "" : ns.full_name);
                            }}
                          >
                            <Folder className="size-3.5 shrink-0 text-muted-foreground" />
                            <span className="min-w-0 flex-1 truncate">{ns.full_name}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Locations */}
        <section className="space-y-1">
          <div className="flex items-center gap-1 px-2 text-[11px] font-medium text-muted-foreground">
            <span className="flex-1">{t("sidebar.locations")}</span>
            <Button
              size="icon-xs"
              variant="ghost"
              title={t("sidebar.addLocation")}
              onClick={() => setLocationDialogOpen(true)}
            >
              <Plus className="size-3.5" />
            </Button>
          </div>
          <div className="space-y-0.5">
            {locations.map((loc) => {
              const active = locationFilter === loc.id && !showTrash;
              const online = loc.id === "local" || Boolean(loc.last_reachable_at);
              return (
                <div
                  key={loc.id}
                  className={cn(
                    "group flex items-center gap-1 rounded-md px-2 py-1.5 transition-colors",
                    active ? "bg-accent text-accent-foreground" : "hover:bg-accent/60",
                  )}
                >
                  <button
                    type="button"
                    className="flex min-w-0 flex-1 items-center gap-2 text-left"
                    title={`${loc.name}${loc.ssh_host ? ` (${loc.ssh_host})` : ""}`}
                    onClick={() => {
                      setShowTrash(false);
                      setLocationFilter(active ? "" : loc.id);
                    }}
                  >
                    <span
                      className={cn(
                        "size-2 shrink-0 rounded-full",
                        online ? "bg-emerald-500" : "bg-muted-foreground/40",
                      )}
                      title={online ? t("sidebar.online") : t("sidebar.offline")}
                    />
                    <span className="min-w-0 flex-1 truncate">{loc.name}</span>
                    {loc.network_zone && (
                      <Badge
                        variant="outline"
                        className="h-4 shrink-0 px-1 py-0 text-[9px] font-normal"
                      >
                        {loc.network_zone}
                      </Badge>
                    )}
                  </button>
                  {loc.id !== "local" && (
                    <Button
                      size="icon-xs"
                      variant="ghost"
                      className="opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
                      title={t("sidebar.probe")}
                      disabled={busy}
                      onClick={() =>
                        void run(
                          () => probeDatalakeLocation(loc.id),
                          async () => {
                            await refreshTree();
                          },
                        )
                      }
                    >
                      {online ? <Wifi className="size-3" /> : <WifiOff className="size-3" />}
                    </Button>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      </div>

      {/* Sidebar Footer: Recycle Bin */}
      <div className="shrink-0 border-t p-2">
        <button
          type="button"
          className={cn(
            "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors",
            showTrash
              ? "bg-accent font-medium text-accent-foreground"
              : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
          )}
          onClick={() => setShowTrash((v) => !v)}
        >
          <Trash2 className="size-3.5 shrink-0" />
          <span className="min-w-0 flex-1 truncate">{t("sidebar.recycleBin")}</span>
        </button>
      </div>
    </div>
  );

  return (
    <div className="flex min-h-0 min-w-0 flex-1" data-testid="datalake-view">
      <ContainerSidebarLayout
        open={sidebarOpen}
        onOpenChange={setSidebarOpen}
        sidebarLabel={t("title")}
        storageKey="autonomics.datalake.sidebar.width"
        defaultWidth={232}
        minWidth={190}
        maxWidth={340}
        sidebar={sidebar}
      >
        {/* Single-row top toolbar */}
        <div className="tab-header flex items-center gap-2 overflow-x-auto border-b px-3">
          <Button
            size="icon-sm"
            variant="ghost"
            aria-pressed={sidebarOpen}
            className="shrink-0 text-muted-foreground"
            onClick={() => setSidebarOpen((open) => !open)}
          >
            <PanelLeft className="size-4" />
          </Button>

          <div className="relative min-w-0 flex-1">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              className="h-8 pr-7 pl-8 text-xs"
              placeholder={t("toolbar.searchPlaceholder")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
            {query && (
              <button
                type="button"
                aria-label={t("toolbar.clearSearch")}
                className="absolute top-1/2 right-2 -translate-y-1/2 rounded-sm p-0.5 text-muted-foreground hover:text-foreground"
                onClick={() => setQuery("")}
              >
                <X className="size-3.5" />
              </button>
            )}
          </div>

          {zones.length > 0 && (
            <Select items={zoneItems} value={zoneFilter} onValueChange={(value) => setZoneFilter(value ?? "")}>
              <SelectTrigger size="sm" className="w-32 shrink-0" aria-label={t("toolbar.allZones")}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {zoneItems.map((zone) => (
                  <SelectItem key={zone.value} value={zone.value}>{zone.label}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}

          <Button
            size="sm"
            className="shrink-0"
            data-testid="datalake-register-toggle"
            onClick={() => setRegisterOpen(true)}
          >
            <Plus className="size-3.5" />
            {t("toolbar.register")}
          </Button>
        </div>

        {/* Active filter bar (only rendered when filters are active) */}
        {(namespaceFilter || locationFilter || zoneFilter || wikiFilter || showTrash) && (
          <div className="flex flex-wrap items-center gap-1.5 border-b bg-muted/20 px-3 py-1.5 text-xs">
            {showTrash && (
              <Badge variant="secondary" className="gap-1 pr-1 text-[11px] font-normal">
                <Trash2 className="size-3" />
                {t("toolbar.filterTrash")}
                <button
                  type="button"
                  className="ml-0.5 rounded-sm p-0.5 hover:bg-background/60"
                  onClick={() => setShowTrash(false)}
                >
                  <X className="size-3" />
                </button>
              </Badge>
            )}
            {namespaceFilter && (
              <Badge variant="secondary" className="gap-1 pr-1 text-[11px] font-normal">
                <Folder className="size-3" />
                {namespaceFilter}
                <button
                  type="button"
                  className="ml-0.5 rounded-sm p-0.5 hover:bg-background/60"
                  onClick={() => setNamespaceFilter("")}
                >
                  <X className="size-3" />
                </button>
              </Badge>
            )}
            {locationFilter && (
              <Badge variant="secondary" className="gap-1 pr-1 text-[11px] font-normal">
                <Server className="size-3" />
                {selectedLocationName}
                <button
                  type="button"
                  className="ml-0.5 rounded-sm p-0.5 hover:bg-background/60"
                  onClick={() => setLocationFilter("")}
                >
                  <X className="size-3" />
                </button>
              </Badge>
            )}
            {zoneFilter && (
              <Badge variant="secondary" className="gap-1 pr-1 text-[11px] font-normal">
                {zoneFilter}
                <button
                  type="button"
                  className="ml-0.5 rounded-sm p-0.5 hover:bg-background/60"
                  onClick={() => setZoneFilter("")}
                >
                  <X className="size-3" />
                </button>
              </Badge>
            )}
            {wikiFilter && (
              <Badge variant="secondary" className="gap-1 pr-1 text-[11px] font-normal">
                {t("toolbar.filterWiki")}: {wikiFilter.slice(0, 8)}
                <button
                  type="button"
                  className="ml-0.5 rounded-sm p-0.5 hover:bg-background/60"
                  onClick={() => setWikiFilter(null)}
                >
                  <X className="size-3" />
                </button>
              </Badge>
            )}
            <button
              type="button"
              className="ml-auto text-[11px] text-muted-foreground transition-colors hover:text-foreground"
              onClick={clearAllFilters}
            >
              {t("toolbar.clearFilters")}
            </button>
          </div>
        )}

        {/* Main workspace: unified empty state OR clean master-detail */}
        {!loadingAssets && assets.length === 0 ? (
          <div className="flex min-h-0 flex-1 items-center justify-center p-6">
            <Empty className="max-w-md border-0">
              <EmptyHeader>
                <EmptyMedia variant="icon" className="size-11 rounded-xl">
                  {showTrash ? (
                    <Trash2 className="size-5 text-muted-foreground" />
                  ) : (
                    <Database className="size-5 text-muted-foreground" />
                  )}
                </EmptyMedia>
                <EmptyTitle className="text-base">
                  {showTrash
                    ? t("empty.trashEmptyTitle")
                    : hasFilters
                      ? t("empty.noMatchTitle")
                      : t("empty.noAssetsTitle")}
                </EmptyTitle>
                <EmptyDescription className="text-xs">
                  {showTrash
                    ? t("empty.trashEmptyDescription")
                    : hasFilters
                      ? t("empty.noMatchDescription")
                      : t("empty.noAssetsDescription")}
                </EmptyDescription>
              </EmptyHeader>
              <EmptyContent className="flex-row justify-center">
                {hasFilters || showTrash ? (
                  <Button size="sm" variant="outline" onClick={clearAllFilters}>
                    {t("toolbar.clearFilters")}
                  </Button>
                ) : (
                  <>
                    <Button size="sm" onClick={() => setRegisterOpen(true)}>
                      <Plus className="size-3.5" />
                      {t("empty.registerFirst")}
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => setLocationDialogOpen(true)}
                    >
                      <Server className="size-3.5" />
                      {t("empty.addNode")}
                    </Button>
                  </>
                )}
              </EmptyContent>
            </Empty>
          </div>
        ) : (
          <div className="flex min-h-0 min-w-0 flex-1">
            {/* Asset list column */}
            <div className="flex w-72 shrink-0 flex-col border-r">
              <div className="flex h-8 shrink-0 items-center justify-between border-b bg-muted/20 px-3 text-[11px] text-muted-foreground">
                <span>
                  {loadingAssets
                    ? t("list.searching")
                    : t("list.count", { count: assets.length })}
                </span>
                {loadingAssets && <Loader2 className="size-3 animate-spin" />}
              </div>
              <div className="min-h-0 flex-1 divide-y divide-border/40 overflow-y-auto">
                {assets.map((asset) => {
                  const selected = selectedAssetId === asset.id;
                  return (
                    <button
                      key={asset.id}
                      type="button"
                      data-testid="datalake-asset-row"
                      className={cn(
                        "block w-full px-3 py-2.5 text-left text-xs transition-colors hover:bg-accent/50",
                        selected && "bg-accent/80",
                      )}
                      onClick={() => {
                        setSelectedAssetId(asset.id);
                        setSelectedVersion(null);
                      }}
                    >
                      <div className="flex items-center gap-1.5">
                        <span className="min-w-0 flex-1 truncate font-medium text-foreground">
                          {asset.title}
                        </span>
                        <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                          v{asset.latest_version}
                        </span>
                      </div>
                      <div className="mt-0.5 flex items-center gap-1.5 truncate text-[11px] text-muted-foreground">
                        <span className="truncate">
                          {asset.namespace}/{asset.slug}
                        </span>
                      </div>
                      {(asset.locations.length > 0 ||
                        asset.network_zones.length > 0 ||
                        asset.deleted_at) && (
                        <div className="mt-1.5 flex flex-wrap items-center gap-1 text-[10px] text-muted-foreground">
                          {asset.locations.length > 0 && (
                            <span>
                              {t("list.replicasCount", { count: asset.locations.length })}
                            </span>
                          )}
                          {asset.network_zones.map((zone) => (
                            <Badge
                              key={zone}
                              variant="outline"
                              className="h-4 px-1 py-0 text-[9px] font-normal"
                            >
                              {zone}
                            </Badge>
                          ))}
                          {asset.deleted_at && (
                            <Badge
                              variant="destructive"
                              className="h-4 px-1 py-0 text-[9px]"
                            >
                              {t("list.deleted")}
                            </Badge>
                          )}
                        </div>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>

            {/* Asset detail column */}
            <div className="min-h-0 min-w-0 flex-1 overflow-y-auto p-5 md:p-6">
              {!selectedAssetId ? (
                <div className="grid h-full place-items-center text-xs text-muted-foreground">
                  <div className="text-center">
                    <Database className="mx-auto mb-2 size-7 opacity-40" />
                    {t("empty.selectPrompt")}
                  </div>
                </div>
              ) : detailLoading && !detail ? (
                <div className="flex items-center gap-2 text-xs text-muted-foreground">
                  <Loader2 className="size-4 animate-spin" />
                  {t("detail.loading")}
                </div>
              ) : !detail ? (
                <p className="text-xs text-muted-foreground">{t("detail.loadFailed")}</p>
              ) : (
                <DatalakeDetail
                  detail={detail}
                  locations={locations}
                  activeVersion={activeVersion}
                  filesProfile={filesProfile}
                  preview={preview}
                  lineage={lineage}
                  busy={busy}
                  onSelectVersion={(ver) => {
                    setSelectedVersion(ver);
                    setPreview(null);
                  }}
                  onPreviewFile={(filePath) => {
                    void run(async () => {
                      const found = await fetchDatalakeFilePreview(
                        detail.asset.id,
                        filePath,
                        versionTag,
                      );
                      setPreview({
                        path: filePath,
                        content: found.content,
                        truncated: found.truncated,
                        size: found.size,
                      });
                    });
                  }}
                  onClosePreview={() => setPreview(null)}
                  onDeleteAsset={() => {
                    void run(
                      () => deleteDatalakeAsset(detail.asset.id),
                      async () => {
                        await loadDetail();
                        await loadAssets();
                      },
                    );
                  }}
                  onUndropAsset={() => {
                    void run(
                      () => undropDatalakeAsset(detail.asset.id),
                      async () => {
                        await loadDetail();
                        await loadAssets();
                      },
                    );
                  }}
                  onAddTag={async (tagName) => {
                    if (!versionTag) return;
                    await run(
                      () => setDatalakeTag(detail.asset.id, tagName, versionTag),
                      loadDetail,
                    );
                  }}
                  onRemoveTag={(tagName) => {
                    void run(
                      () => removeDatalakeTag(detail.asset.id, tagName),
                      loadDetail,
                    );
                  }}
                  onVerifyReplica={(replicaId) => {
                    void run(() => verifyDatalakeReplica(replicaId), loadDetail);
                  }}
                  onSetPrimaryReplica={(replicaId) => {
                    void run(() => setPrimaryDatalakeReplica(replicaId), loadDetail);
                  }}
                  onSyncReplica={async (input) => {
                    if (!versionTag) return;
                    await run(
                      () =>
                        syncDatalakeReplica(detail.asset.id, {
                          version: versionTag,
                          ...input,
                        }),
                      async () => {
                        await loadDetail();
                        await loadAssets();
                        toast.success(t("dialogs.sync.success"));
                      },
                    );
                  }}
                />
              )}
            </div>
          </div>
        )}
      </ContainerSidebarLayout>

      {/* Dialogs */}
      <RegisterAssetDialog
        open={registerOpen}
        onOpenChange={setRegisterOpen}
        locations={locations}
        namespaces={namespaceOptions}
        defaultNamespace={namespaceFilter || "default"}
        defaultLocationId={locationFilter || "local"}
        busy={busy}
        onSubmit={handleRegisterAsset}
      />

      <AddLocationDialog
        open={locationDialogOpen}
        onOpenChange={setLocationDialogOpen}
        busy={busy}
        onSubmit={handleCreateLocation}
      />

      <AddWarehouseDialog
        open={warehouseDialogOpen}
        onOpenChange={setWarehouseDialogOpen}
        busy={busy}
        onSubmit={handleCreateWarehouse}
      />

      <AddNamespaceDialog
        warehouse={namespaceTargetWarehouse}
        onOpenChange={(open) => {
          if (!open) setNamespaceTargetWarehouse(null);
        }}
        busy={busy}
        onSubmit={handleCreateNamespace}
      />
    </div>
  );
}
