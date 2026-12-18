// Workspace file manager powered by SVAR React File Manager (`@svar-ui/react-filemanager`).
// Renders compactly inside the ACP inspector and expands on demand into a full
// multi-pane file manager dialog (folder tree, Cards / Table / Split views,
// search, drag-and-drop upload, context menus, info panel, and inline preview).
// Protected entries (`inputs/`, `AUTONOMICS_MANIFEST.json`, `.git/`, read-only
// mounts) have write actions removed in menus and blocked in interceptors.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FolderPlus, Loader2, Maximize2, RefreshCw, Upload } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { pickUploadFiles } from "@/gateway";
import {
  ACP_PREVIEW_IMAGE_LIMIT,
  ACP_PREVIEW_TEXT_LIMIT,
  acpPreviewKind,
  createAcpWorkspaceDir,
  deleteAcpWorkspaceFile,
  fetchAcpWorkspaceFileBytes,
  fetchAcpWorkspaceFiles,
  renameAcpWorkspaceFile,
  uploadAcpWorkspaceFile,
} from "./acp-workspace-api";
import { AcpFilePreview, AcpPromptDialog, type AcpFilePreview as Preview } from "./acp-file-preview";
import {
  FileManager,
  type FileManagerActions,
  type FileManagerEntry,
  type FileManagerSource,
} from "@/components/file-manager";

const leafOf = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
const joinRel = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

async function downloadWorkspaceFile(workspaceId: string, rel: string) {
  const { bytes, contentType } = await fetchAcpWorkspaceFileBytes(workspaceId, rel, Number.POSITIVE_INFINITY);
  const url = URL.createObjectURL(new Blob([bytes], { type: contentType }));
  const link = document.createElement("a");
  link.href = url;
  link.download = leafOf(rel);
  link.click();
  URL.revokeObjectURL(url);
}

function makeWorkspaceSource(workspaceId: string): FileManagerSource {
  return {
    list: async (dir) => {
      const entries = await fetchAcpWorkspaceFiles(workspaceId, dir);
      return entries.map((entry) => ({
        path: entry.path,
        isDir: entry.is_dir,
        size: entry.len,
        modifiedAt: entry.modified_at,
        writable: entry.writable,
        children: entry.children ?? undefined,
      }));
    },
    createFolder: (parent, name) => createAcpWorkspaceDir(workspaceId, joinRel(parent, name)),
    uploadFile: async (parent, name, file) => {
      await uploadAcpWorkspaceFile(workspaceId, joinRel(parent, name), file);
    },
    rename: (from, to) => renameAcpWorkspaceFile(workspaceId, from, to),
    delete: (path, isDir) => deleteAcpWorkspaceFile(workspaceId, path, isDir),
    download: (path) => downloadWorkspaceFile(workspaceId, path),
  };
}

/** Workspace file manager: reusable SVAR component wired to the workspace gateway API. */
function WorkspaceSvarView(props: {
  workspaceId: string;
  dir: string;
  compact: boolean;
  reloadKey?: unknown;
  requestedPath?: string | null;
  onDirChange: (dir: string) => void;
  onPreview: (entry: FileManagerEntry) => void;
  onPreviewCleared: (deletedRelPaths: string[]) => void;
  onRequestedHandled?: () => void;
  onBusyChange?: (busy: boolean) => void;
  registerActions?: (actions: FileManagerActions | null) => void;
}) {
  const { t } = useTranslation("acp");
  const source = useMemo(() => makeWorkspaceSource(props.workspaceId), [props.workspaceId]);
  return (
    <FileManager
      source={source}
      resetKey={props.workspaceId}
      initialPath={props.dir}
      reloadKey={props.reloadKey}
      requestedPath={props.requestedPath}
      onRequestedHandled={props.onRequestedHandled}
      onDirectoryChange={props.onDirChange}
      onSelect={(entry) => {
        if (entry && !entry.isDir) props.onPreview(entry);
      }}
      onOpenFile={(entry) => {
        if (!entry.isDir) props.onPreview(entry);
      }}
      onDeleted={props.onPreviewCleared}
      onBusyChange={props.onBusyChange}
      onReady={props.registerActions}
      compact={props.compact}
      rootLabel={t("workspace.filesRoot")}
      portalRoot={!props.compact}
    />
  );
}

export function AcpWorkspaceFiles(props: {
  workspaceId: string;
  dir: string;
  onDirChange: (dir: string) => void;
  /** Opens this file inside its folder (used when clicking an output). */
  requestedPath?: string | null;
  onRequestedHandled?: () => void;
  /** Changes whenever the workspace's files may have changed. */
  reloadKey?: unknown;
  onBusyChange?: (busy: boolean) => void;
}) {
  const { t } = useTranslation("acp");
  const [expanded, setExpanded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [creatingDir, setCreatingDir] = useState(false);
  const [dirName, setDirName] = useState("");
  const [preview, setPreview] = useState<Preview | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [syncVersion, setSyncVersion] = useState(0);

  const handleBusyChange = useCallback(
    (next: boolean) => {
      setBusy(next);
      props.onBusyChange?.(next);
    },
    [props.onBusyChange],
  );

  const actionsRef = useRef<FileManagerActions | null>(null);
  const previewUrlRef = useRef<string | null>(null);
  const previewSeqRef = useRef(0);

  const clearPreview = useCallback(() => {
    if (previewUrlRef.current) {
      URL.revokeObjectURL(previewUrlRef.current);
      previewUrlRef.current = null;
    }
    setPreview(null);
  }, []);

  useEffect(() => {
    clearPreview();
  }, [props.workspaceId, clearPreview]);

  useEffect(() => clearPreview, [clearPreview]);

  const downloadRel = useCallback(
    async (rel: string) => {
      try {
        await downloadWorkspaceFile(props.workspaceId, rel);
      } catch (cause) {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      }
    },
    [props.workspaceId],
  );

  const openPreview = useCallback(
    async (entry: FileManagerEntry) => {
      const seq = ++previewSeqRef.current;
      clearPreview();
      const kind = acpPreviewKind(entry.path);
      if (kind === "none") {
        setPreview({ kind: "none", path: entry.path });
        return;
      }
      const limit = kind === "image" ? ACP_PREVIEW_IMAGE_LIMIT : ACP_PREVIEW_TEXT_LIMIT;
      if ((entry.size ?? 0) > limit) {
        setPreview({ kind: "none", path: entry.path });
        return;
      }
      setPreviewLoading(true);
      try {
        const { bytes, contentType, tooLarge } = await fetchAcpWorkspaceFileBytes(props.workspaceId, entry.path, limit);
        if (seq !== previewSeqRef.current) return;
        if (tooLarge) {
          setPreview({ kind: "none", path: entry.path });
          return;
        }
        if (kind === "image") {
          const url = URL.createObjectURL(new Blob([bytes], { type: contentType }));
          previewUrlRef.current = url;
          setPreview({ kind: "image", path: entry.path, url });
        } else {
          setPreview({ kind: "text", path: entry.path, text: new TextDecoder("utf-8").decode(bytes) });
        }
      } catch (cause) {
        if (seq !== previewSeqRef.current) return;
        toast.error(cause instanceof Error ? cause.message : String(cause));
      } finally {
        if (seq === previewSeqRef.current) setPreviewLoading(false);
      }
    },
    [props.workspaceId, clearPreview],
  );

  const handlePreviewCleared = useCallback(
    (deletedRels: string[]) => {
      setPreview((current) => {
        if (!current) return current;
        if (deletedRels.some((rel) => current.path === rel || current.path.startsWith(`${rel}/`))) {
          if (previewUrlRef.current) {
            URL.revokeObjectURL(previewUrlRef.current);
            previewUrlRef.current = null;
          }
          return null;
        }
        return current;
      });
    },
    [],
  );

  const upload = async () => {
    try {
      const picked = await pickUploadFiles();
      if (!picked.length) return;
      const files = picked.filter((item): item is File => item instanceof File);
      if (!files.length) {
        toast.info(t("workspace.uploadNativeUnsupported"));
        return;
      }
      await actionsRef.current?.uploadFiles(files);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const combinedReloadKey = `${String(props.reloadKey ?? "")}:${syncVersion}`;

  return (
    <div className="space-y-2" data-testid="acp-workspace-files">
      <div className="flex items-center justify-between gap-1 rounded-md border bg-muted/30 px-2 py-1">
        <div className="flex items-center gap-1">
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("workspace.upload")}
            title={t("workspace.upload")}
            disabled={busy}
            onClick={() => void upload()}
          >
            <Upload className="size-3.5" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("workspace.newDir")}
            title={t("workspace.newDir")}
            disabled={busy}
            onClick={() => setCreatingDir(true)}
          >
            <FolderPlus className="size-3.5" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("workspace.reload")}
            title={t("workspace.reload")}
            disabled={busy}
            onClick={() => actionsRef.current?.refresh()}
          >
            <RefreshCw className="size-3.5" />
          </Button>
        </div>
        <Button
          size="xs"
          variant="outline"
          className="h-6 shrink-0 gap-1 px-1.5 text-[11px]"
          title={t("workspace.openFileManager")}
          data-testid="acp-workspace-files-expand"
          onClick={() => setExpanded(true)}
        >
          <Maximize2 className="size-3" />
          {t("workspace.expandFileManager")}
        </Button>
      </div>

      {/* Embedded SVAR File Manager in the workspace inspector */}
      {!expanded && (
        <div className="h-[22rem] overflow-hidden rounded-md border bg-background">
          <WorkspaceSvarView
            workspaceId={props.workspaceId}
            dir={props.dir}
            compact
            reloadKey={combinedReloadKey}
            requestedPath={props.requestedPath}
            onDirChange={props.onDirChange}
            onPreview={(entry) => void openPreview(entry)}
            onPreviewCleared={handlePreviewCleared}
            onRequestedHandled={props.onRequestedHandled}
            onBusyChange={handleBusyChange}
            registerActions={(actions) => {
              actionsRef.current = actions;
            }}
          />
        </div>
      )}

      {!expanded && previewLoading && (
        <div className="flex items-center gap-1.5 rounded-lg border px-2.5 py-2 text-xs text-muted-foreground">
          <Loader2 aria-hidden className="size-3.5 animate-spin" />
          <span>{t("workspace.loading")}</span>
        </div>
      )}
      {!expanded && preview && (
        <AcpFilePreview
          preview={preview}
          busy={busy}
          onClose={clearPreview}
          onDownload={(path) => void downloadRel(path)}
        />
      )}

      {/* Full-size File Manager modal powered by SVAR React File Manager */}
      <Dialog
        open={expanded}
        onOpenChange={(open) => {
          setExpanded(open);
          if (!open) setSyncVersion((v) => v + 1);
        }}
      >
        <DialogContent
          className="flex h-[min(48rem,88vh)] w-[min(76rem,94vw)] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-[min(76rem,94vw)]"
          data-testid="acp-workspace-files-modal"
        >
          <DialogHeader className="shrink-0 gap-0.5 border-b bg-background px-4 py-3">
            <DialogTitle className="text-sm font-semibold">{t("workspace.files")}</DialogTitle>
            <DialogDescription className="text-xs">{t("workspace.fileManagerDesc")}</DialogDescription>
          </DialogHeader>
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <div className="min-h-0 flex-1 overflow-hidden">
              {expanded && (
                <WorkspaceSvarView
                  workspaceId={props.workspaceId}
                  dir={props.dir}
                  compact={false}
                  reloadKey={combinedReloadKey}
                  requestedPath={props.requestedPath}
                  onDirChange={props.onDirChange}
                  onPreview={(entry) => void openPreview(entry)}
                  onPreviewCleared={handlePreviewCleared}
                  onRequestedHandled={props.onRequestedHandled}
                  onBusyChange={handleBusyChange}
                />
              )}
            </div>
            {(preview || previewLoading) && (
              <div className="max-h-56 shrink-0 overflow-auto border-t bg-muted/20 p-3">
                {previewLoading && !preview ? (
                  <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
                    <Loader2 aria-hidden className="size-3.5 animate-spin" />
                    <span>{t("workspace.loading")}</span>
                  </div>
                ) : (
                  preview && (
                    <AcpFilePreview
                      preview={preview}
                      busy={busy}
                      onClose={clearPreview}
                      onDownload={(path) => void downloadRel(path)}
                    />
                  )
                )}
              </div>
            )}
          </div>
        </DialogContent>
      </Dialog>

      {creatingDir && (
        <AcpPromptDialog
          title={t("workspace.newDir")}
          description={t("workspace.newDirDesc", { dir: props.dir || t("workspace.filesRoot") })}
          label={t("workspace.newDirName")}
          value={dirName}
          valid={dirName.trim().length > 0 && !dirName.includes("..")}
          busy={busy}
          onValueChange={setDirName}
          onCancel={() => {
            setCreatingDir(false);
            setDirName("");
          }}
          onSubmit={() => {
            const name = dirName.trim();
            if (!name) return;
            void actionsRef.current?.createFolder(name).then(() => {
              setCreatingDir(false);
              setDirName("");
            });
          }}
        />
      )}
    </div>
  );
}
