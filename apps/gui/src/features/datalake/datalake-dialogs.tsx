// Focused modal dialogs for Data Lake actions: registering an asset (with
// progressive disclosure for advanced metadata), adding a remote location,
// creating a warehouse or namespace, and syncing a physical replica.
import { useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, FolderOpen, HardDrive, Link2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import type {
  DatalakeLocation,
  DatalakeRegisterRequest,
  DatalakeWarehouse,
} from "./datalake-api";
import {
  DataLakePathPicker,
  type DataLakePathPickerMode,
} from "./datalake-path-picker";

function inferTitleFromPath(rawPath: string): string {
  const cleaned = rawPath.trim().replace(/[\\/]+$/, "");
  if (!cleaned) return "";
  const base = cleaned.split(/[\\/]/).pop() ?? "";
  return base.replace(/\.[^.]+$/, "") || base;
}

function inferFormatFromPath(rawPath: string): string {
  const cleaned = rawPath.trim().toLowerCase();
  if (cleaned.endsWith(".csv") || cleaned.endsWith(".csv.gz")) return "csv";
  if (cleaned.endsWith(".tsv") || cleaned.endsWith(".tsv.gz")) return "tsv";
  if (cleaned.endsWith(".parquet")) return "parquet";
  if (cleaned.endsWith(".json") || cleaned.endsWith(".jsonl") || cleaned.endsWith(".ndjson")) return "json";
  if (cleaned.endsWith(".h5ad")) return "h5ad";
  if (cleaned.endsWith(".vcf") || cleaned.endsWith(".vcf.gz")) return "vcf";
  if (cleaned.endsWith(".bam") || cleaned.endsWith(".cram")) return "bam";
  if (cleaned.endsWith(".fastq") || cleaned.endsWith(".fastq.gz") || cleaned.endsWith(".fq.gz")) return "fastq";
  return "files";
}

/** Path input with a browse button backed by the shared FileManager picker. */
function PathField(props: {
  id: string;
  value: string;
  placeholder: string;
  onChange: (next: string) => void;
  mode?: DataLakePathPickerMode;
  disabled?: boolean;
  autoFocus?: boolean;
  browseDisabled?: boolean;
  browseTitle?: string;
}) {
  const { t } = useTranslation("datalake");
  const [pickerOpen, setPickerOpen] = useState(false);
  const pickerDisabled = Boolean(props.disabled || props.browseDisabled);
  return (
    <div className="flex items-center gap-1.5">
      <Input
        id={props.id}
        autoFocus={props.autoFocus}
        className="min-w-0 flex-1 font-mono text-xs"
        placeholder={props.placeholder}
        value={props.value}
        disabled={props.disabled}
        onChange={(e) => props.onChange(e.target.value)}
      />
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="h-8 shrink-0 gap-1"
        data-testid={`${props.id}-browse`}
        disabled={pickerDisabled}
        title={props.browseTitle ?? t("picker.browse")}
        onClick={() => setPickerOpen(true)}
      >
        <FolderOpen className="size-3.5" />
        <span className="hidden sm:inline">{t("picker.browse")}</span>
      </Button>
      <DataLakePathPicker
        open={pickerOpen}
        mode={props.mode ?? "any"}
        initialPath={props.value}
        onOpenChange={setPickerOpen}
        onPick={props.onChange}
      />
    </div>
  );
}

export function RegisterAssetDialog({
  open,
  onOpenChange,
  locations,
  namespaces,
  defaultNamespace,
  defaultLocationId,
  busy,
  onSubmit,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  locations: DatalakeLocation[];
  namespaces: string[];
  defaultNamespace?: string;
  defaultLocationId?: string;
  busy: boolean;
  onSubmit: (request: DatalakeRegisterRequest) => Promise<void>;
}) {
  const { t } = useTranslation("datalake");
  const locationItems = locations.map((loc) => ({ value: loc.id, label: `${loc.name}${loc.ssh_host ? ` (${loc.ssh_host})` : ""}` }));
  const [path, setPath] = useState("");
  const [title, setTitle] = useState("");
  const [titleTouched, setTitleTouched] = useState(false);
  const [storageMode, setStorageMode] = useState<"linked" | "managed">("linked");
  const [locationId, setLocationId] = useState(defaultLocationId || "local");
  const [namespace, setNamespace] = useState(defaultNamespace || "default");
  const [kind, setKind] = useState("dataset");
  const [format, setFormat] = useState("files");
  const [formatTouched, setFormatTouched] = useState(false);
  const [tags, setTags] = useState("");
  const [description, setDescription] = useState("");
  const [advancedOpen, setAdvancedOpen] = useState(false);

  useEffect(() => {
    if (!open) return;
    setPath("");
    setTitle("");
    setTitleTouched(false);
    setStorageMode("linked");
    setLocationId(defaultLocationId || "local");
    setNamespace(defaultNamespace || "default");
    setKind("dataset");
    setFormat("files");
    setFormatTouched(false);
    setTags("");
    setDescription("");
    setAdvancedOpen(false);
  }, [open, defaultNamespace, defaultLocationId]);

  const handlePathChange = (nextPath: string) => {
    setPath(nextPath);
    if (!titleTouched) {
      setTitle(inferTitleFromPath(nextPath));
    }
    if (!formatTouched) {
      setFormat(inferFormatFromPath(nextPath));
    }
  };

  const resolvedTitle = title.trim() || inferTitleFromPath(path);
  const canSubmit = !busy && Boolean(path.trim()) && Boolean(resolvedTitle);

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmit) return;
    void onSubmit({
      title: resolvedTitle,
      path: path.trim(),
      location_id: locationId || "local",
      namespace: namespace.trim() || "default",
      storage_mode: storageMode,
      kind: kind.trim() || "dataset",
      format: format.trim() || "files",
      tags: tags
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean),
      description: description.trim() || undefined,
    });
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!busy) onOpenChange(next); }}>
      <DialogContent className="sm:max-w-lg" data-testid="datalake-register-dialog">
        <DialogHeader>
          <DialogTitle>{t("dialogs.register.title")}</DialogTitle>
          <DialogDescription>{t("dialogs.register.description")}</DialogDescription>
        </DialogHeader>

        <form className="space-y-4" onSubmit={handleSubmit}>
          <div className="space-y-1.5">
            <Label htmlFor="dl-reg-path" className="text-xs">
              {t("dialogs.register.path")}
            </Label>
            <PathField
              id="dl-reg-path"
              autoFocus
              mode="any"
              placeholder={t("dialogs.register.pathPlaceholder")}
              value={path}
              disabled={busy}
              browseDisabled={locationId !== "local"}
              browseTitle={
                locationId !== "local" ? t("picker.localOnly") : undefined
              }
              onChange={handlePathChange}
            />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="dl-reg-title" className="text-xs">
              {t("dialogs.register.assetTitle")}
            </Label>
            <Input
              id="dl-reg-title"
              className="text-xs"
              placeholder={t("dialogs.register.assetTitlePlaceholder")}
              value={title}
              disabled={busy}
              onChange={(e) => {
                setTitle(e.target.value);
                setTitleTouched(e.target.value.trim().length > 0);
              }}
            />
          </div>

          {locations.length > 1 && (
            <div className="space-y-1.5">
              <Label htmlFor="dl-reg-location" className="text-xs">
                {t("dialogs.register.location")}
              </Label>
              <Select
                items={locationItems}
                value={locationId}
                disabled={busy}
                onValueChange={(value) => setLocationId(value ?? "")}>
                <SelectTrigger id="dl-reg-location" size="sm" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
{locationItems.map((loc) => (
                  <SelectItem key={loc.value} value={loc.value}>{loc.label}</SelectItem>
                ))}
                </SelectContent>
              </Select>
            </div>
          )}

          <div className="space-y-1.5">
            <Label className="text-xs">{t("dialogs.register.storageMode")}</Label>
            <div className="grid grid-cols-2 gap-2">
              <button
                type="button"
                disabled={busy}
                onClick={() => setStorageMode("linked")}
                className={cn(
                  "flex items-start gap-2 rounded-lg border p-2.5 text-left transition-colors",
                  storageMode === "linked"
                    ? "border-primary bg-primary/10 text-foreground"
                    : "border-border bg-transparent text-muted-foreground hover:bg-accent/50",
                )}
              >
                <Link2 className="mt-0.5 size-3.5 shrink-0" />
                <div className="min-w-0">
                  <div className="text-xs font-medium text-foreground">
                    {t("storageMode.linked")}
                  </div>
                  <div className="mt-0.5 text-[11px] text-muted-foreground">
                    {t("storageMode.linkedHint")}
                  </div>
                </div>
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => setStorageMode("managed")}
                className={cn(
                  "flex items-start gap-2 rounded-lg border p-2.5 text-left transition-colors",
                  storageMode === "managed"
                    ? "border-primary bg-primary/10 text-foreground"
                    : "border-border bg-transparent text-muted-foreground hover:bg-accent/50",
                )}
              >
                <HardDrive className="mt-0.5 size-3.5 shrink-0" />
                <div className="min-w-0">
                  <div className="text-xs font-medium text-foreground">
                    {t("storageMode.managed")}
                  </div>
                  <div className="mt-0.5 text-[11px] text-muted-foreground">
                    {t("storageMode.managedHint")}
                  </div>
                </div>
              </button>
            </div>
          </div>

          <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
            <CollapsibleTrigger className="flex items-center gap-1 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">
              <ChevronRight
                className={cn(
                  "size-3.5 transition-transform duration-150",
                  advancedOpen && "rotate-90",
                )}
              />
              {t("dialogs.register.moreOptions")}
              <span className="ml-1 font-normal text-[11px] text-muted-foreground/70">
                ({namespace || "default"} · {kind} · {format})
              </span>
            </CollapsibleTrigger>

            <CollapsibleContent className="mt-3 space-y-3 rounded-lg border border-border/60 bg-muted/20 p-3">
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <div className="space-y-1">
                  <Label htmlFor="dl-reg-ns" className="text-[11px] text-muted-foreground">
                    {t("dialogs.register.namespace")}
                  </Label>
                  <Input
                    id="dl-reg-ns"
                    list="dl-reg-ns-list"
                    className="h-7 text-xs"
                    placeholder={t("dialogs.register.namespacePlaceholder")}
                    value={namespace}
                    disabled={busy}
                    onChange={(e) => setNamespace(e.target.value)}
                  />
                  <datalist id="dl-reg-ns-list">
                    {namespaces.map((ns) => (
                      <option key={ns} value={ns} />
                    ))}
                  </datalist>
                </div>
                <div className="space-y-1">
                  <Label htmlFor="dl-reg-kind" className="text-[11px] text-muted-foreground">
                    {t("dialogs.register.kind")}
                  </Label>
                  <Input
                    id="dl-reg-kind"
                    list="dl-reg-kind-list"
                    className="h-7 text-xs"
                    value={kind}
                    disabled={busy}
                    onChange={(e) => setKind(e.target.value)}
                  />
                  <datalist id="dl-reg-kind-list">
                    <option value="dataset" />
                    <option value="cohort" />
                    <option value="reference" />
                    <option value="model" />
                    <option value="artifact" />
                  </datalist>
                </div>
                <div className="space-y-1">
                  <Label htmlFor="dl-reg-format" className="text-[11px] text-muted-foreground">
                    {t("dialogs.register.format")}
                  </Label>
                  <Input
                    id="dl-reg-format"
                    list="dl-reg-format-list"
                    className="h-7 text-xs"
                    value={format}
                    disabled={busy}
                    onChange={(e) => {
                      setFormat(e.target.value);
                      setFormatTouched(true);
                    }}
                  />
                  <datalist id="dl-reg-format-list">
                    <option value="files" />
                    <option value="csv" />
                    <option value="tsv" />
                    <option value="parquet" />
                    <option value="json" />
                    <option value="h5ad" />
                  </datalist>
                </div>
              </div>

              <div className="space-y-1">
                <Label htmlFor="dl-reg-tags" className="text-[11px] text-muted-foreground">
                  {t("dialogs.register.tags")}
                </Label>
                <Input
                  id="dl-reg-tags"
                  className="h-7 text-xs"
                  placeholder={t("dialogs.register.tagsPlaceholder")}
                  value={tags}
                  disabled={busy}
                  onChange={(e) => setTags(e.target.value)}
                />
              </div>

              <div className="space-y-1">
                <Label htmlFor="dl-reg-desc" className="text-[11px] text-muted-foreground">
                  {t("dialogs.register.notes")}
                </Label>
                <Textarea
                  id="dl-reg-desc"
                  rows={2}
                  className="min-h-14 resize-none text-xs"
                  placeholder={t("dialogs.register.notesPlaceholder")}
                  value={description}
                  disabled={busy}
                  onChange={(e) => setDescription(e.target.value)}
                />
              </div>
            </CollapsibleContent>
          </Collapsible>

          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={() => onOpenChange(false)}
            >
              {t("dialogs.cancel")}
            </Button>
            <Button type="submit" size="sm" disabled={!canSubmit}>
              {t("dialogs.register.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function AddLocationDialog({
  open,
  onOpenChange,
  busy,
  onSubmit,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  busy: boolean;
  onSubmit: (input: Partial<DatalakeLocation>) => Promise<void>;
}) {
  const { t } = useTranslation("datalake");
  const kindItems = [
    { value: "ssh_server", label: t("locationKind.ssh_server") },
    { value: "hpc_cluster", label: t("locationKind.hpc_cluster") },
    { value: "local", label: t("locationKind.local") },
  ];
  const [name, setName] = useState("");
  const [kind, setKind] = useState<DatalakeLocation["kind"]>("ssh_server");
  const [sshHost, setSshHost] = useState("");
  const [networkZone, setNetworkZone] = useState("");
  const [scheduler, setScheduler] = useState("");
  const [scratchRoot, setScratchRoot] = useState("");
  const [advancedOpen, setAdvancedOpen] = useState(false);

  useEffect(() => {
    if (!open) return;
    setName("");
    setKind("ssh_server");
    setSshHost("");
    setNetworkZone("");
    setScheduler("");
    setScratchRoot("");
    setAdvancedOpen(false);
  }, [open]);

  const needsHost = kind !== "local";
  const canSubmit = !busy && Boolean(name.trim()) && (!needsHost || Boolean(sshHost.trim()));

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmit) return;
    void onSubmit({
      name: name.trim(),
      kind,
      ssh_host: sshHost.trim() || null,
      network_zone: networkZone.trim() || null,
      scheduler: scheduler.trim() || null,
      default_scratch_root: scratchRoot.trim() || null,
    });
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!busy) onOpenChange(next); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("dialogs.location.title")}</DialogTitle>
          <DialogDescription>{t("dialogs.location.description")}</DialogDescription>
        </DialogHeader>

        <form className="space-y-3.5" onSubmit={handleSubmit}>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="dl-loc-name" className="text-xs">
                {t("dialogs.location.name")}
              </Label>
              <Input
                id="dl-loc-name"
                autoFocus
                className="text-xs"
                placeholder={t("dialogs.location.namePlaceholder")}
                value={name}
                disabled={busy}
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="dl-loc-kind" className="text-xs">
                {t("dialogs.location.kind")}
              </Label>
              <Select
                items={kindItems}
                value={kind}
                disabled={busy}
                onValueChange={(value) => setKind(value as DatalakeLocation["kind"])}>
                <SelectTrigger id="dl-loc-kind" size="default" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
              {kindItems.map((item) => (
                <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>
              ))}
                </SelectContent>
              </Select>
            </div>
          </div>

          {needsHost && (
            <div className="space-y-1.5">
              <Label htmlFor="dl-loc-host" className="text-xs">
                {t("dialogs.location.sshHost")}
              </Label>
              <Input
                id="dl-loc-host"
                className="font-mono text-xs"
                placeholder={t("dialogs.location.sshHostPlaceholder")}
                value={sshHost}
                disabled={busy}
                onChange={(e) => setSshHost(e.target.value)}
              />
            </div>
          )}

          <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
            <CollapsibleTrigger className="flex items-center gap-1 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">
              <ChevronRight
                className={cn(
                  "size-3.5 transition-transform duration-150",
                  advancedOpen && "rotate-90",
                )}
              />
              {t("dialogs.location.advanced")}
            </CollapsibleTrigger>
            <CollapsibleContent className="mt-2.5 space-y-2.5 rounded-lg border border-border/60 bg-muted/20 p-3">
              <div className="grid grid-cols-2 gap-2.5">
                <div className="space-y-1">
                  <Label htmlFor="dl-loc-zone" className="text-[11px] text-muted-foreground">
                    {t("dialogs.location.networkZone")}
                  </Label>
                  <Input
                    id="dl-loc-zone"
                    className="h-7 text-xs"
                    placeholder={t("dialogs.location.networkZonePlaceholder")}
                    value={networkZone}
                    disabled={busy}
                    onChange={(e) => setNetworkZone(e.target.value)}
                  />
                </div>
                <div className="space-y-1">
                  <Label htmlFor="dl-loc-sched" className="text-[11px] text-muted-foreground">
                    {t("dialogs.location.scheduler")}
                  </Label>
                  <Input
                    id="dl-loc-sched"
                    className="h-7 text-xs"
                    placeholder={t("dialogs.location.schedulerPlaceholder")}
                    value={scheduler}
                    disabled={busy}
                    onChange={(e) => setScheduler(e.target.value)}
                  />
                </div>
              </div>
              <div className="space-y-1">
                <Label htmlFor="dl-loc-scratch" className="text-[11px] text-muted-foreground">
                  {t("dialogs.location.scratchRoot")}
                </Label>
                <PathField
                  id="dl-loc-scratch"
                  mode="directory"
                  placeholder={t("dialogs.location.scratchRootPlaceholder")}
                  value={scratchRoot}
                  disabled={busy}
                  browseDisabled={kind !== "local"}
                  browseTitle={kind !== "local" ? t("picker.localOnly") : undefined}
                  onChange={setScratchRoot}
                />
              </div>
            </CollapsibleContent>
          </Collapsible>

          <DialogFooter>
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => onOpenChange(false)}>
              {t("dialogs.cancel")}
            </Button>
            <Button type="submit" size="sm" disabled={!canSubmit}>
              {t("dialogs.location.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function AddWarehouseDialog({
  open,
  onOpenChange,
  busy,
  onSubmit,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  busy: boolean;
  onSubmit: (input: { name: string; root_path: string }) => Promise<void>;
}) {
  const { t } = useTranslation("datalake");
  const [name, setName] = useState("");
  const [rootPath, setRootPath] = useState("");

  useEffect(() => {
    if (!open) return;
    setName("");
    setRootPath("");
  }, [open]);

  const canSubmit = !busy && Boolean(name.trim()) && Boolean(rootPath.trim());

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmit) return;
    void onSubmit({ name: name.trim(), root_path: rootPath.trim() });
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!busy) onOpenChange(next); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("dialogs.warehouse.title")}</DialogTitle>
          <DialogDescription>{t("dialogs.warehouse.description")}</DialogDescription>
        </DialogHeader>
        <form className="space-y-3.5" onSubmit={handleSubmit}>
          <div className="space-y-1.5">
            <Label htmlFor="dl-wh-name" className="text-xs">
              {t("dialogs.warehouse.name")}
            </Label>
            <Input
              id="dl-wh-name"
              autoFocus
              className="text-xs"
              placeholder={t("dialogs.warehouse.namePlaceholder")}
              value={name}
              disabled={busy}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="dl-wh-root" className="text-xs">
              {t("dialogs.warehouse.rootPath")}
            </Label>
            <PathField
              id="dl-wh-root"
              mode="directory"
              placeholder={t("dialogs.warehouse.rootPathPlaceholder")}
              value={rootPath}
              disabled={busy}
              onChange={setRootPath}
            />
          </div>
          <DialogFooter>
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => onOpenChange(false)}>
              {t("dialogs.cancel")}
            </Button>
            <Button type="submit" size="sm" disabled={!canSubmit}>
              {t("dialogs.warehouse.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function AddNamespaceDialog({
  warehouse,
  onOpenChange,
  busy,
  onSubmit,
}: {
  warehouse: DatalakeWarehouse | null;
  onOpenChange: (open: boolean) => void;
  busy: boolean;
  onSubmit: (warehouseId: string, fullName: string) => Promise<void>;
}) {
  const { t } = useTranslation("datalake");
  const [name, setName] = useState("");

  useEffect(() => {
    if (warehouse) setName("");
  }, [warehouse]);

  const canSubmit = !busy && Boolean(warehouse) && Boolean(name.trim());

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmit || !warehouse) return;
    void onSubmit(warehouse.id, name.trim());
  };

  return (
    <Dialog open={Boolean(warehouse)} onOpenChange={(next) => { if (!busy) onOpenChange(next); }}>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>{t("dialogs.namespace.title")}</DialogTitle>
          <DialogDescription>
            {t("dialogs.namespace.description", { warehouse: warehouse?.name ?? "" })}
          </DialogDescription>
        </DialogHeader>
        <form className="space-y-3.5" onSubmit={handleSubmit}>
          <div className="space-y-1.5">
            <Label htmlFor="dl-ns-name" className="text-xs">
              {t("dialogs.namespace.name")}
            </Label>
            <Input
              id="dl-ns-name"
              autoFocus
              className="text-xs"
              placeholder={t("dialogs.namespace.namePlaceholder")}
              value={name}
              disabled={busy}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
          <DialogFooter>
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => onOpenChange(false)}>
              {t("dialogs.cancel")}
            </Button>
            <Button type="submit" size="sm" disabled={!canSubmit}>
              {t("dialogs.namespace.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function SyncReplicaDialog({
  open,
  onOpenChange,
  assetTitle,
  versionTag,
  locations,
  busy,
  onSubmit,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  assetTitle: string;
  versionTag: string;
  locations: DatalakeLocation[];
  busy: boolean;
  onSubmit: (input: {
    target_location_id: string;
    target_path: string;
    storage_mode: "managed" | "linked";
  }) => Promise<void>;
}) {
  const { t } = useTranslation("datalake");
  const locationItems = locations.map((loc) => ({ value: loc.id, label: loc.name }));
  const modeItems = [
    { value: "managed", label: t("storageMode.managed") },
    { value: "linked", label: t("storageMode.linked") },
  ];
  const [locationId, setLocationId] = useState(locations[0]?.id ?? "local");
  const [mode, setMode] = useState<"managed" | "linked">("managed");
  const [targetPath, setTargetPath] = useState("");

  useEffect(() => {
    if (!open) return;
    setLocationId(locations.find((l) => l.id !== "local")?.id ?? locations[0]?.id ?? "local");
    setMode("managed");
    setTargetPath("");
  }, [open, locations]);

  const canSubmit = !busy && Boolean(targetPath.trim());

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!canSubmit) return;
    void onSubmit({
      target_location_id: locationId,
      target_path: targetPath.trim(),
      storage_mode: mode,
    });
  };

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!busy) onOpenChange(next); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("dialogs.sync.title")}</DialogTitle>
          <DialogDescription>
            {t("dialogs.sync.description", { title: assetTitle, version: versionTag })}
          </DialogDescription>
        </DialogHeader>
        <form className="space-y-3.5" onSubmit={handleSubmit}>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="dl-sync-loc" className="text-xs">
                {t("dialogs.sync.targetLocation")}
              </Label>
              <Select
                items={locationItems}
                value={locationId}
                disabled={busy}
                onValueChange={(value) => setLocationId(value ?? "")}>
                <SelectTrigger id="dl-sync-loc" size="default" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
{locationItems.map((loc) => (
                  <SelectItem key={loc.value} value={loc.value}>{loc.label}</SelectItem>
                ))}
                </SelectContent>
              </Select>
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="dl-sync-mode" className="text-xs">
                {t("dialogs.sync.storageMode")}
              </Label>
              <Select
                items={modeItems}
                value={mode}
                disabled={busy}
                onValueChange={(value) => setMode(value as "managed" | "linked")}>
                <SelectTrigger id="dl-sync-mode" size="default" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
              {modeItems.map((item) => (
                <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>
              ))}
                </SelectContent>
              </Select>
            </div>
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="dl-sync-path" className="text-xs">
              {t("dialogs.sync.targetPath")}
            </Label>
            <PathField
              id="dl-sync-path"
              autoFocus
              mode="directory"
              placeholder={t("dialogs.sync.targetPathPlaceholder")}
              value={targetPath}
              disabled={busy}
              browseDisabled={locationId !== "local"}
              browseTitle={
                locationId !== "local" ? t("picker.localOnly") : undefined
              }
              onChange={setTargetPath}
            />
          </div>
          <DialogFooter>
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => onOpenChange(false)}>
              {t("dialogs.cancel")}
            </Button>
            <Button type="submit" size="sm" disabled={!canSubmit}>
              {t("dialogs.sync.submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
