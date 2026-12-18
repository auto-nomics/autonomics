// Workspace file manager powered by SVAR React File Manager (`@svar-ui/react-filemanager`).
// Renders compactly inside the ACP inspector and expands on demand into a full
// multi-pane file manager dialog (folder tree, Cards / Table / Split views,
// search, drag-and-drop upload, context menus, info panel, and inline preview).
// Protected entries (`inputs/`, `AUTONOMICS_MANIFEST.json`, `.git/`, read-only
// mounts) have write actions removed in menus and blocked in interceptors.
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { FolderPlus, Loader2, Maximize2, RefreshCw, Upload } from "lucide-react";
import { toast } from "sonner";
import {
  Filemanager,
  type IApi,
  type IEntity,
  type IExtraInfo,
  type IFileMenuOption,
  type IParsedEntity,
  type TContextMenuType,
} from "@svar-ui/react-filemanager";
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
  type AcpWorkspaceFile,
} from "./acp-workspace-api";
import { AcpFilePreview, AcpPromptDialog, type AcpFilePreview as Preview } from "./acp-file-preview";
import { AcpSvarShell, svarFileIcon } from "./acp-svar-filemanager";

const toSvarId = (rel: string) => (rel ? `/${rel.replace(/^\/+/, "")}` : "/");
const toRelPath = (id: string) => id.replace(/^\/+/, "");
const parentIdOf = (id: string) => {
  const clean = toSvarId(toRelPath(id));
  if (clean === "/") return "/";
  const idx = clean.lastIndexOf("/");
  return idx <= 0 ? "/" : clean.slice(0, idx);
};
const leafOf = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
const joinRel = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

interface WorkspaceEntity extends IEntity {
  writable?: boolean;
  childrenCount?: number;
}

function entryToEntity(entry: AcpWorkspaceFile): WorkspaceEntity {
  return {
    id: toSvarId(entry.path),
    type: entry.is_dir ? "folder" : "file",
    size: entry.is_dir ? undefined : entry.len,
    date: entry.modified_at ? new Date(entry.modified_at * 1000) : undefined,
    lazy: entry.is_dir,
    writable: entry.writable,
    childrenCount: entry.children ?? undefined,
  };
}

/** Shared SVAR Filemanager instance wired directly to the ACP workspace gateway API. */
function WorkspaceSvarView(props: {
  workspaceId: string;
  dir: string;
  compact: boolean;
  reloadKey?: unknown;
  requestedPath?: string | null;
  onDirChange: (dir: string) => void;
  onPreview: (entry: AcpWorkspaceFile) => void;
  onPreviewCleared: (deletedRelPaths: string[]) => void;
  onRequestedHandled?: () => void;
  onBusyChange?: (busy: boolean) => void;
  registerActions?: (actions: { refresh: () => void; createFolder: (name: string) => Promise<void>; uploadFiles: (files: File[]) => Promise<void> } | null) => void;
}) {
  const { t } = useTranslation("acp");
  const [seed, setSeed] = useState<{
    key: number;
    data: WorkspaceEntity[];
    path: string;
    panels: [{ path: string; selected: string[] }, { path: string; selected: string[] }];
  } | null>(null);
  const [error, setError] = useState<string | null>(null);

  const apiRef = useRef<IApi | null>(null);
  const entriesMapRef = useRef<Map<string, AcpWorkspaceFile>>(new Map());
  const loadedDirsRef = useRef<Set<string>>(new Set());
  const activeDirRef = useRef<string>(toSvarId(props.dir));
  const seedKeyRef = useRef(0);
  const loadSeqRef = useRef(0);

  const isProtected = useCallback((id: string): boolean => {
    const norm = toSvarId(toRelPath(id));
    if (norm === "/") return false;
    const direct = entriesMapRef.current.get(norm);
    if (direct && !direct.writable) return true;
    // Anything nested inside a protected folder (e.g. `/inputs/...`, `/.git/...`) is also protected.
    let cursor = parentIdOf(norm);
    while (cursor !== "/") {
      const ancestor = entriesMapRef.current.get(cursor);
      if (ancestor && !ancestor.writable) return true;
      cursor = parentIdOf(cursor);
    }
    return false;
  }, []);

  const recordEntries = useCallback((entries: AcpWorkspaceFile[]) => {
    for (const entry of entries) {
      entriesMapRef.current.set(toSvarId(entry.path), entry);
    }
  }, []);

  const fetchAndProvide = useCallback(
    async (folderId: string, api?: IApi | null) => {
      const targetId = toSvarId(toRelPath(folderId));
      const rel = toRelPath(targetId);
      const list = await fetchAcpWorkspaceFiles(props.workspaceId, rel);
      recordEntries(list);
      loadedDirsRef.current.add(targetId);
      const targetApi = api ?? apiRef.current;
      if (targetApi) {
        targetApi.exec("provide-data", {
          id: targetId,
          data: list.map(entryToEntity),
        });
      }
      return list;
    },
    [props.workspaceId, recordEntries],
  );

  // Initial seed whenever workspaceId changes (or compact/full instance mounts).
  useEffect(() => {
    const seq = ++loadSeqRef.current;
    entriesMapRef.current.clear();
    loadedDirsRef.current.clear();
    setError(null);
    const initialDirId = toSvarId(props.dir);

    const bootstrap = async () => {
      const rootEntries = await fetchAcpWorkspaceFiles(props.workspaceId, "");
      if (seq !== loadSeqRef.current) return;
      recordEntries(rootEntries);
      loadedDirsRef.current.add("/");

      const allEntities: WorkspaceEntity[] = rootEntries.map(entryToEntity);
      const seen = new Set(allEntities.map((item) => item.id));

      // If starting inside a subfolder, preload its chain so breadcrumbs & listing appear immediately.
      if (initialDirId !== "/") {
        const parts = toRelPath(initialDirId).split("/").filter(Boolean);
        let acc = "";
        for (const part of parts) {
          acc = acc ? `${acc}/${part}` : part;
          const accId = toSvarId(acc);
          if (!seen.has(accId)) {
            seen.add(accId);
            allEntities.push({ id: accId, type: "folder", open: true, writable: !isProtected(accId) });
          } else {
            const existing = allEntities.find((item) => item.id === accId);
            if (existing) {
              existing.open = true;
              existing.lazy = false;
            }
          }
          const sub = await fetchAcpWorkspaceFiles(props.workspaceId, acc);
          if (seq !== loadSeqRef.current) return;
          recordEntries(sub);
          loadedDirsRef.current.add(accId);
          for (const entry of sub) {
            const eid = toSvarId(entry.path);
            if (!seen.has(eid)) {
              seen.add(eid);
              allEntities.push(entryToEntity(entry));
            }
          }
        }
      }

      activeDirRef.current = initialDirId;
      setSeed({
        key: ++seedKeyRef.current,
        data: allEntities,
        path: initialDirId,
        panels: [
          { path: initialDirId, selected: [] },
          { path: initialDirId, selected: [] },
        ],
      });
    };

    bootstrap().catch((cause) => {
      if (seq !== loadSeqRef.current) return;
      setError(cause instanceof Error ? cause.message : String(cause));
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.workspaceId]);

  // Reload the active folder when external SSE / workspace actions bump `reloadKey`.
  const prevReloadKeyRef = useRef(props.reloadKey);
  useEffect(() => {
    if (prevReloadKeyRef.current === props.reloadKey) return;
    prevReloadKeyRef.current = props.reloadKey;
    if (!apiRef.current) return;
    void fetchAndProvide(activeDirRef.current).catch(() => {});
  }, [props.reloadKey, fetchAndProvide]);

  // Navigate & preview when an Output item is clicked in the Workspace panel.
  useEffect(() => {
    if (!props.requestedPath || !apiRef.current) return;
    const targetRel = props.requestedPath;
    const targetId = toSvarId(targetRel);
    const parentId = parentIdOf(targetId);
    const api = apiRef.current;

    void (async () => {
      try {
        const list = await fetchAndProvide(parentId, api);
        activeDirRef.current = parentId;
        props.onDirChange(toRelPath(parentId));
        await api.exec("set-path", { id: parentId, selected: [targetId] });
        const found = list.find((entry) => entry.path === targetRel);
        if (found && !found.is_dir) {
          props.onPreview(found);
        }
        props.onRequestedHandled?.();
      } catch (cause) {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      }
    })();
  }, [props.requestedPath, fetchAndProvide, props.onDirChange, props.onPreview, props.onRequestedHandled]);

  const runMutation = useCallback(
    async (task: () => Promise<void>) => {
      props.onBusyChange?.(true);
      try {
        await task();
      } catch (cause) {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      } finally {
        props.onBusyChange?.(false);
      }
    },
    [props.onBusyChange],
  );

  // Expose quick-toolbar actions (Refresh, New Folder, Upload) to the parent header.
  useEffect(() => {
    if (!props.registerActions) return;
    props.registerActions({
      refresh: () => {
        void runMutation(async () => {
          await fetchAndProvide(activeDirRef.current);
        });
      },
      createFolder: async (name: string) => {
        const parentId = activeDirRef.current;
        if (isProtected(parentId)) {
          toast.error(t("workspace.protectedHint"));
          return;
        }
        const trimmed = name.trim().replace(/^\/+|\/+$/g, "");
        if (!trimmed) return;
        await runMutation(async () => {
          await createAcpWorkspaceDir(props.workspaceId, joinRel(toRelPath(parentId), trimmed));
          await fetchAndProvide(parentId);
        });
      },
      uploadFiles: async (files: File[]) => {
        const parentId = activeDirRef.current;
        if (isProtected(parentId)) {
          toast.error(t("workspace.protectedHint"));
          return;
        }
        await runMutation(async () => {
          for (const file of files) {
            const safeName = file.name.replace(/[\\/]/g, "_");
            await uploadAcpWorkspaceFile(props.workspaceId, joinRel(toRelPath(parentId), safeName), file);
          }
          toast.success(t("workspace.uploaded", { count: files.length }));
          await fetchAndProvide(parentId);
        });
      },
    });
    return () => props.registerActions?.(null);
  }, [props.registerActions, props.workspaceId, fetchAndProvide, isProtected, runMutation, t]);

  const downloadById = useCallback(
    async (id: string) => {
      const rel = toRelPath(id);
      try {
        const { bytes, contentType } = await fetchAcpWorkspaceFileBytes(props.workspaceId, rel, Number.POSITIVE_INFINITY);
        const url = URL.createObjectURL(new Blob([bytes], { type: contentType }));
        const link = document.createElement("a");
        link.href = url;
        link.download = leafOf(rel);
        link.click();
        URL.revokeObjectURL(url);
      } catch (cause) {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      }
    },
    [props.workspaceId],
  );

  const menuOptions = useCallback(
    (mode: TContextMenuType, item?: IParsedEntity): IFileMenuOption[] | false => {
      const state = apiRef.current?.getState();
      const activePanel = state?.panels?.[state.activePanel ?? 0];
      const currentPanelId = activePanel?.path ?? activeDirRef.current;

      if (mode === "add") {
        if (isProtected(currentPanelId)) return [];
        return [
          { icon: "wxi-folder", text: "Add new folder", id: "add-folder" },
          { icon: "wxi-upload", text: "Upload file", id: "upload", comp: "upload" },
        ];
      }

      if (mode === "body") {
        if (isProtected(currentPanelId)) return false;
        return [{ icon: "wxi-content-paste", text: "Paste", hotkey: "Ctrl+V", id: "paste" }];
      }

      if (mode === "file") {
        if (!item) return false;
        if (isProtected(item.id)) {
          return [{ icon: "wxi-download", text: "Download", hotkey: "Ctrl+D", id: "download" }];
        }
        return [
          { icon: "wxi-download", text: "Download", hotkey: "Ctrl+D", id: "download" },
          { icon: "wxi-content-cut", text: "Cut", hotkey: "Ctrl+X", id: "move" },
          { comp: "separator" },
          { icon: "wxi-edit", text: "Rename", hotkey: "Ctrl+R", id: "rename" },
          { icon: "wxi-delete-outline", text: "Delete", hotkey: "Delete", id: "delete" },
        ];
      }

      if (mode === "folder") {
        if (!item || isProtected(item.id)) return false;
        return [
          { icon: "wxi-content-cut", text: "Cut", hotkey: "Ctrl+X", id: "move" },
          { icon: "wxi-content-paste", text: "Paste", hotkey: "Ctrl+V", id: "paste" },
          { comp: "separator" },
          { icon: "wxi-edit", text: "Rename", hotkey: "Ctrl+R", id: "rename" },
          { icon: "wxi-delete-outline", text: "Delete", hotkey: "Delete", id: "delete" },
        ];
      }

      if (mode === "multiselect") {
        const ids: string[] = activePanel?.selected ?? [];
        if (ids.some((id) => isProtected(id))) return false;
        return [
          { icon: "wxi-content-cut", text: "Cut", hotkey: "Ctrl+X", id: "move" },
          { comp: "separator" },
          { icon: "wxi-delete-outline", text: "Delete", hotkey: "Delete", id: "delete" },
        ];
      }

      return false;
    },
    [isProtected],
  );

  const extraInfo = useCallback(
    (file: IParsedEntity): IExtraInfo | null => {
      const entry = entriesMapRef.current.get(file.id);
      if (!entry) return null;
      if (entry.is_dir && entry.children != null) {
        return {
          Size: "—",
          Count: String(entry.children),
        };
      }
      return null;
    },
    [],
  );

  const latestRef = useRef({
    workspaceId: props.workspaceId,
    onDirChange: props.onDirChange,
    onPreview: props.onPreview,
    onPreviewCleared: props.onPreviewCleared,
    fetchAndProvide,
    downloadById,
    isProtected,
    runMutation,
    t,
  });
  latestRef.current = {
    workspaceId: props.workspaceId,
    onDirChange: props.onDirChange,
    onPreview: props.onPreview,
    onPreviewCleared: props.onPreviewCleared,
    fetchAndProvide,
    downloadById,
    isProtected,
    runMutation,
    t,
  };

  // Keep `init` referentially stable so SVAR never re-initializes and drops selection on parent re-renders.
  const handleInit = useCallback((api: IApi) => {
    apiRef.current = api;

    api.on("request-data", (ev) => {
      void latestRef.current.fetchAndProvide(ev.id, api).catch((cause) => {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      });
    });

    api.on("open-tree-folder", (ev) => {
      const target = toSvarId(toRelPath(ev.id));
      if (ev.mode && !loadedDirsRef.current.has(target)) {
        void latestRef.current.fetchAndProvide(target, api).catch((cause) => {
          toast.error(cause instanceof Error ? cause.message : String(cause));
        });
      }
    });

    api.on("set-path", (ev) => {
      const target = toSvarId(toRelPath(ev.id));
      activeDirRef.current = target;
      latestRef.current.onDirChange(toRelPath(target));
      if (!loadedDirsRef.current.has(target)) {
        void latestRef.current.fetchAndProvide(target, api).catch((cause) => {
          toast.error(cause instanceof Error ? cause.message : String(cause));
        });
      }
    });

    api.on("select-file", (ev) => {
      if (!ev.id) return;
      const entry = entriesMapRef.current.get(toSvarId(toRelPath(ev.id)));
      if (entry && !entry.is_dir) {
        latestRef.current.onPreview(entry);
      }
    });

    api.on("open-file", (ev) => {
      const entry = entriesMapRef.current.get(toSvarId(toRelPath(ev.id)));
      if (entry && !entry.is_dir) {
        latestRef.current.onPreview(entry);
      }
    });

    api.on("download-file", (ev) => {
      void latestRef.current.downloadById(ev.id);
    });

    // Intercept all mutations so the gateway remains the single source of truth.
    api.intercept("create-file", (ev) => {
      const { workspaceId, isProtected: checkProtected, runMutation: exec, fetchAndProvide: reload, t: tr } =
        latestRef.current;
      const parentId = toSvarId(toRelPath(ev.parent || "/"));
      if (checkProtected(parentId)) {
        toast.error(tr("workspace.protectedHint"));
        return false;
      }
      const rawName = (ev.file?.name ?? "").trim();
      if (!rawName) return false;
      void exec(async () => {
        if (ev.file.type === "folder") {
          const rel = joinRel(toRelPath(parentId), rawName.replace(/^\/+|\/+$/g, ""));
          await createAcpWorkspaceDir(workspaceId, rel);
        } else if (ev.file.file instanceof File) {
          const safeName = rawName.replace(/[\\/]/g, "_");
          await uploadAcpWorkspaceFile(workspaceId, joinRel(toRelPath(parentId), safeName), ev.file.file);
          toast.success(tr("workspace.uploaded", { count: 1 }));
        } else {
          const safeName = rawName.replace(/[\\/]/g, "_");
          await uploadAcpWorkspaceFile(workspaceId, joinRel(toRelPath(parentId), safeName), new Blob([]));
        }
        await reload(parentId, api);
      });
      return false;
    });

    api.intercept("rename-file", (ev) => {
      const { workspaceId, isProtected: checkProtected, runMutation: exec, fetchAndProvide: reload, t: tr } =
        latestRef.current;
      const fromId = toSvarId(toRelPath(ev.id));
      if (checkProtected(fromId)) {
        toast.error(tr("workspace.protectedHint"));
        return false;
      }
      const nextName = (ev.name ?? "").trim();
      if (!nextName) return false;
      const parentId = parentIdOf(fromId);
      const toRel = nextName.includes("/")
        ? nextName.replace(/^\/+/, "")
        : joinRel(toRelPath(parentId), nextName);
      if (checkProtected(toSvarId(toRel))) {
        toast.error(tr("workspace.protectedHint"));
        return false;
      }
      void exec(async () => {
        await renameAcpWorkspaceFile(workspaceId, toRelPath(fromId), toRel);
        await reload(parentId, api);
        const destParentId = parentIdOf(toSvarId(toRel));
        if (destParentId !== parentId) {
          await reload(destParentId, api);
        }
      });
      return false;
    });

    api.intercept("move-files", (ev) => {
      const { workspaceId, isProtected: checkProtected, runMutation: exec, fetchAndProvide: reload, t: tr } =
        latestRef.current;
      const targetId = toSvarId(toRelPath(ev.target || "/"));
      if (checkProtected(targetId) || ev.ids.some((id) => checkProtected(id))) {
        toast.error(tr("workspace.protectedHint"));
        return false;
      }
      void exec(async () => {
        const parentsToReload = new Set<string>([targetId]);
        for (const rawId of ev.ids) {
          const fromId = toSvarId(toRelPath(rawId));
          const fromParent = parentIdOf(fromId);
          if (fromParent === targetId) continue;
          parentsToReload.add(fromParent);
          const toRel = joinRel(toRelPath(targetId), leafOf(fromId));
          await renameAcpWorkspaceFile(workspaceId, toRelPath(fromId), toRel);
        }
        for (const dirId of parentsToReload) {
          await reload(dirId, api);
        }
      });
      return false;
    });

    api.intercept("copy-files", () => false);

    api.intercept("delete-files", (ev) => {
      const { workspaceId, isProtected: checkProtected, runMutation: exec, fetchAndProvide: reload, onPreviewCleared: clearDeleted, t: tr } =
        latestRef.current;
      if (ev.ids.some((id) => checkProtected(id))) {
        toast.error(tr("workspace.protectedHint"));
        return false;
      }
      void exec(async () => {
        const parentsToReload = new Set<string>();
        const deletedRels: string[] = [];
        for (const rawId of ev.ids) {
          const id = toSvarId(toRelPath(rawId));
          const rel = toRelPath(id);
          const entry = entriesMapRef.current.get(id);
          const isDir = entry ? entry.is_dir : api.getFile(id)?.type === "folder";
          await deleteAcpWorkspaceFile(workspaceId, rel, isDir);
          deletedRels.push(rel);
          parentsToReload.add(parentIdOf(id));
          entriesMapRef.current.delete(id);
        }
        clearDeleted(deletedRels);
        for (const dirId of parentsToReload) {
          await reload(dirId, api);
        }
      });
      return false;
    });
  }, []);

  if (error) {
    return (
      <div role="alert" className="p-3 text-xs text-destructive">
        {error}
      </div>
    );
  }

  if (!seed) {
    return (
      <div className="flex h-full min-h-40 items-center justify-center gap-1.5 text-xs text-muted-foreground">
        <Loader2 aria-hidden className="size-4 animate-spin" />
        <span>{t("workspace.loading")}</span>
      </div>
    );
  }

  return (
    <AcpSvarShell rootLabel={t("workspace.filesRoot")} compact={props.compact} portalRoot={!props.compact}>
      <Filemanager
        key={seed.key}
        data={seed.data}
        panels={seed.panels}
        activePanel={0}
        mode="table"
        preview={!props.compact}
        icons={svarFileIcon}
        menuOptions={menuOptions}
        extraInfo={extraInfo}
        init={handleInit}
      />
    </AcpSvarShell>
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

  const actionsRef = useRef<{
    refresh: () => void;
    createFolder: (name: string) => Promise<void>;
    uploadFiles: (files: File[]) => Promise<void>;
  } | null>(null);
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
        const { bytes, contentType } = await fetchAcpWorkspaceFileBytes(props.workspaceId, rel, Number.POSITIVE_INFINITY);
        const url = URL.createObjectURL(new Blob([bytes], { type: contentType }));
        const link = document.createElement("a");
        link.href = url;
        link.download = leafOf(rel);
        link.click();
        URL.revokeObjectURL(url);
      } catch (cause) {
        toast.error(cause instanceof Error ? cause.message : String(cause));
      }
    },
    [props.workspaceId],
  );

  const openPreview = useCallback(
    async (entry: AcpWorkspaceFile) => {
      const seq = ++previewSeqRef.current;
      clearPreview();
      const kind = acpPreviewKind(entry.path);
      if (kind === "none") {
        setPreview({ kind: "none", path: entry.path });
        return;
      }
      const limit = kind === "image" ? ACP_PREVIEW_IMAGE_LIMIT : ACP_PREVIEW_TEXT_LIMIT;
      if (entry.len > limit) {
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
