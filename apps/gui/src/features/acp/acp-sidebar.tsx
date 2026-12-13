import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  Folder,
  Plus,
  Radar,
  RefreshCw,
  ShieldAlert,
  SlidersHorizontal,
  Square,
  Terminal,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import {
  createAcpSession,
  deleteAcpSession,
  discoverAcpHarnesses,
  stopAcpSession,
} from "./acp-api";
import {
  cacheAcpSessionDetail,
  closeAcpSessionTab,
  ensureAcpLoaded,
  openAcpHarnessesTab,
  openAcpSessionTab,
  refreshAcpOverview,
  useAcpState,
} from "./acp-store";
import type { PermissionMode, SessionStatus, SessionSummary } from "./acp-types";

const selectClass =
  "h-8 w-full rounded-md border border-input bg-background px-2 text-sm";

function statusDotClass(status: SessionStatus): string {
  switch (status) {
    case "running":
      return "bg-emerald-500 animate-pulse";
    case "starting":
      return "bg-sky-500 animate-pulse";
    case "waiting_permission":
      return "bg-amber-500 animate-pulse";
    case "idle":
      return "bg-emerald-500/75";
    case "error":
      return "bg-destructive";
    case "stopped":
    default:
      return "bg-muted-foreground/40";
  }
}

function folderBasename(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || path;
}

export function NewAcpSessionDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initialHarnessId?: string;
}) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const enabledHarnesses = useMemo(
    () => acp.harnesses.filter((h) => h.enabled),
    [acp.harnesses],
  );
  const recentCwds = useMemo(() => {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const s of acp.sessions) {
      if (s.cwd && !seen.has(s.cwd)) {
        seen.add(s.cwd);
        out.push(s.cwd);
      }
      if (out.length >= 5) break;
    }
    return out;
  }, [acp.sessions]);

  const [harnessId, setHarnessId] = useState("");
  const [title, setTitle] = useState("");
  const [cwd, setCwd] = useState("");
  const [additionalDirsText, setAdditionalDirsText] = useState("");
  const [permissionMode, setPermissionMode] = useState<PermissionMode>("ask");
  const [attachMcp, setAttachMcp] = useState(true);
  const [creating, setCreating] = useState(false);

  useEffect(() => {
    if (!props.open) return;
    ensureAcpLoaded();
    const chosen =
      enabledHarnesses.find((h) => h.id === props.initialHarnessId) ??
      enabledHarnesses[0];
    if (chosen) {
      setHarnessId(chosen.id);
      setCwd(chosen.default_cwd ?? "");
      setPermissionMode(chosen.permission_mode);
      setAttachMcp(chosen.attach_mcp);
    } else {
      setHarnessId("");
    }
    setTitle("");
    setAdditionalDirsText("");
  }, [props.open, props.initialHarnessId, enabledHarnesses]);

  const onSelectHarness = (nextId: string) => {
    setHarnessId(nextId);
    const target = enabledHarnesses.find((h) => h.id === nextId);
    if (target) {
      if (target.default_cwd) setCwd(target.default_cwd);
      setPermissionMode(target.permission_mode);
      setAttachMcp(target.attach_mcp);
    }
  };

  const handleCreate = async () => {
    if (!harnessId || creating) return;
    setCreating(true);
    try {
      const additional_dirs = additionalDirsText
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      const detail = await createAcpSession({
        harness_id: harnessId,
        title: title.trim() || undefined,
        cwd: cwd.trim() || undefined,
        additional_dirs,
        permission_mode: permissionMode,
        attach_mcp: attachMcp,
      });
      cacheAcpSessionDetail(detail);
      props.onOpenChange(false);
      openAcpSessionTab(detail.id, detail.title);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCreating(false);
    }
  };

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("newSessionDialog.title")}</DialogTitle>
          <DialogDescription>{t("newSessionDialog.description")}</DialogDescription>
        </DialogHeader>

        {enabledHarnesses.length === 0 ? (
          <div className="space-y-3 py-2 text-sm text-muted-foreground">
            <p>{t("newSessionDialog.noEnabledHarness")}</p>
            <Button
              size="sm"
              onClick={() => {
                props.onOpenChange(false);
                openAcpHarnessesTab();
              }}
            >
              {t("sidebar.configureHarness")}
            </Button>
          </div>
        ) : (
          <div className="grid gap-3 py-1">
            <label className="grid gap-1">
              <span className="text-xs font-medium text-muted-foreground">
                {t("newSessionDialog.harness")}
              </span>
              <select
                className={selectClass}
                value={harnessId}
                onChange={(e) => onSelectHarness(e.target.value)}
              >
                {enabledHarnesses.map((h) => (
                  <option key={h.id} value={h.id}>
                    {h.name} ({h.command})
                  </option>
                ))}
              </select>
            </label>

            <label className="grid gap-1">
              <span className="text-xs font-medium text-muted-foreground">
                {t("newSessionDialog.sessionTitle")}
              </span>
              <Input
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder={t("newSessionDialog.sessionTitlePlaceholder")}
              />
            </label>

            <div className="grid gap-1">
              <label className="grid gap-1">
                <span className="text-xs font-medium text-muted-foreground">
                  {t("newSessionDialog.cwd")}
                </span>
                <Input
                  value={cwd}
                  onChange={(e) => setCwd(e.target.value)}
                  placeholder={t("newSessionDialog.cwdPlaceholder")}
                  className="font-mono text-xs"
                />
              </label>
              {recentCwds.length > 0 && (
                <div className="flex flex-wrap items-center gap-1 pt-0.5">
                  <span className="text-[11px] text-muted-foreground">
                    {t("newSessionDialog.recentCwds")}:
                  </span>
                  {recentCwds.map((dir) => (
                    <button
                      key={dir}
                      type="button"
                      title={dir}
                      onClick={() => setCwd(dir)}
                      className="rounded border bg-muted/50 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
                    >
                      {folderBasename(dir)}
                    </button>
                  ))}
                </div>
              )}
            </div>

            <label className="grid gap-1">
              <span className="text-xs font-medium text-muted-foreground">
                {t("newSessionDialog.additionalDirs")}
              </span>
              <Textarea
                rows={2}
                value={additionalDirsText}
                onChange={(e) => setAdditionalDirsText(e.target.value)}
                placeholder={t("newSessionDialog.additionalDirsPlaceholder")}
                className="font-mono text-xs"
              />
            </label>

            <label className="grid gap-1">
              <span className="text-xs font-medium text-muted-foreground">
                {t("newSessionDialog.permissionMode")}
              </span>
              <select
                className={selectClass}
                value={permissionMode}
                onChange={(e) => setPermissionMode(e.target.value as PermissionMode)}
              >
                <option value="ask">{t("permissions.ask")}</option>
                <option value="auto_allow_workspace">
                  {t("permissions.auto_allow_workspace")}
                </option>
                <option value="auto_allow_all">{t("permissions.auto_allow_all")}</option>
              </select>
            </label>

            <label className="flex items-start gap-2 rounded-md border p-2.5 text-xs">
              <input
                type="checkbox"
                checked={attachMcp}
                onChange={(e) => setAttachMcp(e.target.checked)}
                className="mt-0.5 size-4 accent-[var(--primary)]"
              />
              <span className="grid gap-0.5">
                <span className="font-medium text-foreground">
                  {t("newSessionDialog.attachMcp")}
                </span>
                <span className="text-muted-foreground">
                  {t("newSessionDialog.attachMcpHint")}
                </span>
              </span>
            </label>
          </div>
        )}

        <DialogFooter>
          <Button variant="ghost" onClick={() => props.onOpenChange(false)}>
            {t("newSessionDialog.cancel")}
          </Button>
          {enabledHarnesses.length > 0 && (
            <Button disabled={!harnessId || creating} onClick={() => void handleCreate()}>
              {creating ? t("newSessionDialog.creating") : t("newSessionDialog.create")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function AcpSidebar(props: { headerEnd?: ReactNode }) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const [newOpen, setNewOpen] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);

  useEffect(() => {
    ensureAcpLoaded();
  }, []);

  const handleScanLocal = async () => {
    if (scanning) return;
    setScanning(true);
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
      setScanning(false);
    }
  };

  const pendingSessions = useMemo(
    () => acp.sessions.filter((s) => s.pending_permissions_count > 0),
    [acp.sessions],
  );
  const totalPending = pendingSessions.reduce(
    (sum, s) => sum + s.pending_permissions_count,
    0,
  );

  const handleStop = async (session: SessionSummary) => {
    try {
      await stopAcpSession(session.id);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleDelete = async (session: SessionSummary) => {
    if (confirmDeleteId !== session.id) {
      setConfirmDeleteId(session.id);
      return;
    }
    try {
      await deleteAcpSession(session.id);
      closeAcpSessionTab(session.id);
      setConfirmDeleteId(null);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  return (
    <div
      role="group"
      aria-label={t("sidebar.title")}
      className="flex min-h-0 flex-1 flex-col"
    >
      <div className="flex h-9 shrink-0 items-center gap-1 border-b px-2">
        <span className="truncate text-xs font-semibold tracking-wide text-muted-foreground uppercase">
          {t("sidebar.title")}
        </span>
        <span className="flex-1" />
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("sidebar.newSession")}
          title={t("sidebar.newSession")}
          onClick={() => setNewOpen(true)}
        >
          <Plus className="size-4" />
        </Button>
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("sidebar.manageHarnesses")}
          title={t("sidebar.manageHarnesses")}
          onClick={openAcpHarnessesTab}
        >
          <SlidersHorizontal className="size-4" />
        </Button>
        <Button
          size="icon-sm"
          variant="ghost"
          aria-label={t("sidebar.refresh")}
          title={t("sidebar.refresh")}
          onClick={() => void refreshAcpOverview()}
        >
          <RefreshCw className={cn("size-3.5", acp.loading && "animate-spin")} />
        </Button>
        {props.headerEnd}
      </div>

      {totalPending > 0 && (
        <div className="shrink-0 border-b bg-amber-500/10 px-2.5 py-2">
          <div className="flex items-center gap-1.5 text-xs font-medium text-amber-700 dark:text-amber-300">
            <ShieldAlert className="size-3.5 shrink-0" />
            <span>{t("sidebar.pendingPermissions", { count: totalPending })}</span>
          </div>
          <div className="mt-1 flex flex-col gap-1">
            {pendingSessions.map((session) => (
              <button
                key={session.id}
                type="button"
                onClick={() => openAcpSessionTab(session.id, session.title)}
                className="flex items-center justify-between gap-2 rounded bg-background/80 px-2 py-1 text-left text-xs hover:bg-accent"
              >
                <span className="truncate font-medium">{session.title}</span>
                <Badge variant="outline" className="shrink-0 text-[10px]">
                  {session.pending_permissions_count}
                </Badge>
              </button>
            ))}
          </div>
        </div>
      )}

      <ScrollArea className="min-h-0 flex-1">
        <div className="flex flex-col gap-3 p-2">
          {acp.error && (
            <p className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive">
              {acp.error}
            </p>
          )}

          {acp.loaded && acp.harnesses.length === 0 ? (
            <div className="rounded-lg border border-dashed p-3 text-xs">
              <p className="font-medium text-foreground">
                {t("sidebar.noHarnessesTitle")}
              </p>
              <p className="mt-1 text-muted-foreground">
                {t("sidebar.noHarnessesDesc")}
              </p>
              <div className="mt-2.5 flex flex-col gap-1.5">
                <Button
                  size="sm"
                  className="w-full"
                  disabled={scanning}
                  onClick={() => void handleScanLocal()}
                >
                  <Radar className={cn("size-3.5", scanning && "animate-spin")} />
                  {scanning ? t("sidebar.scanning") : t("sidebar.scanLocal")}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  className="w-full"
                  onClick={openAcpHarnessesTab}
                >
                  <SlidersHorizontal className="size-3.5" />
                  {t("sidebar.configureHarness")}
                </Button>
              </div>
            </div>
          ) : (
            <>
              <div>
                <div className="mb-1 flex items-center justify-between px-1">
                  <span className="text-[11px] font-medium text-muted-foreground uppercase">
                    {t("sidebar.sessionsSection")} ({acp.sessions.length})
                  </span>
                </div>

                {acp.sessions.length === 0 ? (
                  <div className="rounded-lg border border-dashed p-3 text-xs">
                    <p className="font-medium">{t("sidebar.noSessionsTitle")}</p>
                    <p className="mt-1 text-muted-foreground">
                      {t("sidebar.noSessionsDesc")}
                    </p>
                    <Button
                      size="sm"
                      variant="outline"
                      className="mt-2 w-full"
                      onClick={() => setNewOpen(true)}
                    >
                      <Plus className="size-3.5" />
                      {t("sidebar.newSession")}
                    </Button>
                  </div>
                ) : (
                  <div className="flex flex-col gap-1">
                    {acp.sessions.map((session) => (
                      <div
                        key={session.id}
                        className="group relative flex flex-col gap-1 rounded-md border border-transparent px-2 py-1.5 transition-colors hover:border-border hover:bg-accent/60"
                      >
                        <button
                          type="button"
                          onClick={() => openAcpSessionTab(session.id, session.title)}
                          className="flex w-full items-start gap-2 text-left"
                        >
                          <span
                            title={t(`status.${session.status}`)}
                            className={cn(
                              "mt-1.5 size-2 shrink-0 rounded-full",
                              statusDotClass(session.status),
                            )}
                          />
                          <span className="min-w-0 flex-1">
                            <span className="flex items-center gap-1.5">
                              <span className="truncate text-xs font-medium text-foreground">
                                {session.title}
                              </span>
                              {session.pending_permissions_count > 0 && (
                                <Badge
                                  variant="destructive"
                                  className="h-4 px-1 text-[10px]"
                                >
                                  {session.pending_permissions_count}
                                </Badge>
                              )}
                            </span>
                            <span className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                              <span className="truncate">{session.harness_name}</span>
                              <span aria-hidden>·</span>
                              <span
                                title={session.cwd}
                                className="inline-flex min-w-0 items-center gap-0.5 truncate font-mono"
                              >
                                <Folder className="size-2.5 shrink-0" />
                                <span className="truncate">
                                  {folderBasename(session.cwd)}
                                </span>
                              </span>
                            </span>
                          </span>
                        </button>

                        <div className="flex items-center justify-end gap-1 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                          {session.live && (
                            <Button
                              size="xs"
                              variant="ghost"
                              title={t("sidebar.stopProcess")}
                              onClick={() => void handleStop(session)}
                            >
                              <Square className="size-3" />
                            </Button>
                          )}
                          {confirmDeleteId === session.id ? (
                            <>
                              <Button
                                size="xs"
                                variant="destructive"
                                onClick={() => void handleDelete(session)}
                              >
                                {t("sidebar.confirmDelete")}
                              </Button>
                              <Button
                                size="xs"
                                variant="ghost"
                                onClick={() => setConfirmDeleteId(null)}
                              >
                                {t("sidebar.cancel")}
                              </Button>
                            </>
                          ) : (
                            <Button
                              size="xs"
                              variant="ghost"
                              title={t("sidebar.deleteSession")}
                              onClick={() => void handleDelete(session)}
                            >
                              <Trash2 className="size-3" />
                            </Button>
                          )}
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div>
                <div className="mb-1 flex items-center justify-between px-1">
                  <span className="text-[11px] font-medium text-muted-foreground uppercase">
                    {t("sidebar.harnessesSection")} ({acp.harnesses.length})
                  </span>
                  <button
                    type="button"
                    onClick={openAcpHarnessesTab}
                    className="text-[11px] text-primary hover:underline"
                  >
                    {t("sidebar.manageHarnesses")}
                  </button>
                </div>
                <div className="flex flex-col gap-1">
                  {acp.harnesses.map((h) => (
                    <button
                      key={h.id}
                      type="button"
                      onClick={openAcpHarnessesTab}
                      className="flex items-center gap-2 rounded-md px-2 py-1 text-left text-xs hover:bg-accent/60"
                    >
                      <Terminal className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="min-w-0 flex-1 truncate font-medium">
                        {h.name}
                      </span>
                      {!h.enabled && (
                        <Badge variant="outline" className="text-[10px]">
                          {t("sidebar.disabled")}
                        </Badge>
                      )}
                    </button>
                  ))}
                </div>
              </div>
            </>
          )}
        </div>
      </ScrollArea>

      <NewAcpSessionDialog open={newOpen} onOpenChange={setNewOpen} />
    </div>
  );
}
