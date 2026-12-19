// Workspace file manager powered by the reusable Orca-style file manager.
// Renders compactly inside the ACP inspector and expands on demand into a full
// multi-pane file manager dialog (folder tree, Cards / Table / Split views,
// search, drag-and-drop upload, context menus, and file management).
// Protected entries (`inputs/`, `AUTONOMICS_MANIFEST.json`, `.git/`, read-only
// mounts) have write actions removed in menus and blocked in interceptors.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FolderPlus, Maximize2, RefreshCw, Upload } from "lucide-react";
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
import { openAcpWorkspaceFile } from "./acp-workspace-file-opener";
import {
  createAcpWorkspaceDir,
  deleteAcpWorkspaceFile,
  downloadAcpWorkspaceFile,
  fetchAcpWorkspaceFiles,
  renameAcpWorkspaceFile,
  uploadAcpWorkspaceFile,
} from "./acp-workspace-api";
import { fetchAcpGitStatus, type AcpGitStatus } from "./git/git-api";
import { gitStatusColor, gitStatusLabel } from "./git/git-status";
import { AcpPromptDialog } from "./acp-file-dialogs";
import {
  FileManager,
  type FileManagerActions,
  type FileManagerEntry,
  type FileManagerSource,
  type FileTreeDecoration,
} from "@/components/file-manager";

const joinRel = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

function makeWorkspaceSource(workspaceId: string): FileManagerSource {
  return {
    list: async (dir) => {
      const entries = await fetchAcpWorkspaceFiles(workspaceId, dir);
      return entries.map((entry) => ({
        path: entry.path,
        isDir: entry.is_dir,
        size: entry.len,
        modifiedAt: entry.modified_at == null ? null : entry.modified_at / 1000,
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
    download: (path) => downloadAcpWorkspaceFile(workspaceId, path),
  };
}

/** Workspace file manager: reusable tree component wired to the workspace gateway API. */
function WorkspaceSvarView(props: {
  workspaceId: string;
  dir: string;
  compact: boolean;
  fileDecorations: ReadonlyMap<string, FileTreeDecoration>;
  reloadKey?: unknown;
  requestedPath?: string | null;
  onDirChange: (dir: string) => void;
  onOpen: (entry: FileManagerEntry) => void;
  onRequestedHandled?: () => void;
  onBusyChange?: (busy: boolean) => void;
  registerActions?: (actions: FileManagerActions | null) => void;
}) {
  const { t } = useTranslation("acp");
  const source = useMemo(() => makeWorkspaceSource(props.workspaceId), [props.workspaceId]);
  return (
    <FileManager
      source={source}
      fileDecorations={props.fileDecorations}
      resetKey={props.workspaceId}
      initialPath={props.dir}
      reloadKey={props.reloadKey}
      requestedPath={props.requestedPath}
      onRequestedHandled={props.onRequestedHandled}
      onDirectoryChange={props.onDirChange}
      openFilesOnClick
      onOpenFile={props.onOpen}
      preview={false}
      onBusyChange={props.onBusyChange}
      onReady={props.registerActions}
      compact={props.compact}
      showFileDetails={!props.compact}
      rootLabel={t("workspace.filesRoot")}
      portalRoot={!props.compact}
    />
  );
}

export function AcpWorkspaceFiles(props: {
  fillHeight?: boolean;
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
  const [syncVersion, setSyncVersion] = useState(0);
  const [gitSnapshot, setGitSnapshot] = useState<{ workspaceId: string; status: AcpGitStatus | null }>();
  const { workspaceId, reloadKey } = props;
  useEffect(() => {
    if (busy) return;
    let active = true;
    void fetchAcpGitStatus(workspaceId).then(
      (status) => { if (active) setGitSnapshot({ workspaceId, status }); },
      () => { if (active) setGitSnapshot({ workspaceId, status: null }); },
    );
    return () => { active = false; };
  }, [workspaceId, reloadKey, busy, syncVersion]);

  const fileDecorations = useMemo(() => {
    const decorations = new Map<string, FileTreeDecoration>();
    if (gitSnapshot?.workspaceId !== workspaceId) return decorations;
    for (const { path, status } of gitSnapshot.status?.files ?? []) {
      decorations.set(path, {
        badge: gitStatusLabel(status),
        label: t(`workspace.fileStatus.${status}`, { defaultValue: status }),
        color: gitStatusColor(status),
      });
    }
    return decorations;
  }, [gitSnapshot, workspaceId, t]);

  const handleBusyChange = useCallback(
    (next: boolean) => {
      setBusy(next);
      props.onBusyChange?.(next);
    },
    [props.onBusyChange],
  );

  const actionsRef = useRef<FileManagerActions | null>(null);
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

  const openFile = (entry: FileManagerEntry) => {
    setExpanded(false);
    openAcpWorkspaceFile({ workspaceId: props.workspaceId, path: entry.path, writable: entry.writable !== false });
  };
  return (
    <div className={props.fillHeight ? "flex min-h-0 flex-1 flex-col gap-2" : "space-y-2"} data-testid="acp-workspace-files">
      <div className="flex shrink-0 items-center justify-between gap-1 px-2 py-1">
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
          size="icon-xs"
          variant="ghost"
          className="text-muted-foreground hover:bg-transparent dark:hover:bg-transparent"
          aria-label={t("workspace.openFileManager")}
          title={t("workspace.openFileManager")}
          data-testid="acp-workspace-files-expand"
          onClick={() => setExpanded(true)}
        >
          <Maximize2 aria-hidden className="size-3.5" />
        </Button>
      </div>

      {/* Embedded file manager in the workspace inspector */}
      {!expanded && (
        <div className={`overflow-hidden ${props.fillHeight ? "min-h-0 flex-1" : "h-[22rem]"}`}>
          <WorkspaceSvarView
            workspaceId={props.workspaceId}
            dir={props.dir}
            compact
            fileDecorations={fileDecorations}
            reloadKey={combinedReloadKey}
            requestedPath={props.requestedPath}
            onDirChange={props.onDirChange}
            onOpen={openFile}
            onRequestedHandled={props.onRequestedHandled}
            onBusyChange={handleBusyChange}
            registerActions={(actions) => {
              actionsRef.current = actions;
            }}
          />
        </div>
      )}

      {/* Full-size File Manager modal */}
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
                  fileDecorations={fileDecorations}
                  reloadKey={combinedReloadKey}
                  requestedPath={props.requestedPath}
                  onDirChange={props.onDirChange}
                  onOpen={openFile}
                  onRequestedHandled={props.onRequestedHandled}
                  onBusyChange={handleBusyChange}
                />
              )}
            </div>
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
