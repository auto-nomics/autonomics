// Reusable SVAR-backed file manager. Supply a `FileManagerSource` adapter to
// browse any backend (HTTP sandbox, host filesystem, in-memory tree…). Handles
// lazy directory loading, protected/read-only entries, download, upload,
// rename/move, delete, preview selection callbacks and i18n.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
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
import { FileManagerShell, fileManagerIcon } from "./svar-shell";
import type {
  FileManagerActions,
  FileManagerEntry,
  FileManagerProps,
  FileManagerSource,
} from "./types";

const toId = (rel: string) => (rel ? `/${rel.replace(/^\/+/, "")}` : "/");
const toPath = (id: string) => id.replace(/^\/+/, "");
const parentIdOf = (id: string) => {
  const clean = toId(toPath(id));
  if (clean === "/") return "/";
  const idx = clean.lastIndexOf("/");
  return idx <= 0 ? "/" : clean.slice(0, idx);
};
const leafOf = (path: string) => path.split("/").filter(Boolean).pop() ?? path;
const joinPath = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);
const errorMessage = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

interface SvarEntity extends IEntity {
  writable?: boolean;
  readable?: boolean;
  childrenCount?: number;
}

function entryToEntity(entry: FileManagerEntry): SvarEntity {
  const rel = toPath(entry.path);
  return {
    id: toId(rel),
    type: entry.isDir ? "folder" : "file",
    size: entry.isDir ? undefined : entry.size,
    date: entry.modifiedAt != null ? new Date(entry.modifiedAt * 1000) : undefined,
    lazy: entry.isDir && entry.readable !== false,
    writable: entry.writable,
    readable: entry.readable,
    childrenCount: entry.children ?? undefined,
  };
}

export function FileManager(props: FileManagerProps) {
  const { t } = useTranslation("file-manager");
  const [seed, setSeed] = useState<{
    key: number;
    data: SvarEntity[];
    panels: [{ path: string; selected: string[] }, { path: string; selected: string[] }];
  } | null>(null);
  const [error, setError] = useState<string | null>(null);

  const apiRef = useRef<IApi | null>(null);
  const sourceRef = useRef<FileManagerSource>(props.source);
  sourceRef.current = props.source;
  const entriesMapRef = useRef<Map<string, FileManagerEntry>>(new Map());
  const loadedDirsRef = useRef<Set<string>>(new Set());
  const activeDirRef = useRef<string>("/");
  const seedKeyRef = useRef(0);
  const loadSeqRef = useRef(0);

  const isProtected = useCallback((id: string): boolean => {
    const norm = toId(toPath(id));
    if (norm === "/") return false;
    const direct = entriesMapRef.current.get(norm);
    if (direct && direct.writable === false) return true;
    // Anything nested inside a protected folder (e.g. `/inputs/...`, `/.git/...`) is also protected.
    let cursor = parentIdOf(norm);
    while (cursor !== "/") {
      const ancestor = entriesMapRef.current.get(cursor);
      if (ancestor && ancestor.writable === false) return true;
      cursor = parentIdOf(cursor);
    }
    return false;
  }, []);

  const recordEntries = useCallback((entries: FileManagerEntry[]) => {
    for (const entry of entries) {
      entriesMapRef.current.set(toId(entry.path), entry);
    }
  }, []);

  const fetchAndProvide = useCallback(
    async (folderId: string, api?: IApi | null) => {
      const targetId = toId(toPath(folderId));
      const rel = toPath(targetId);
      const list = await sourceRef.current.list(rel);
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
    [recordEntries],
  );

  // Full reset whenever `resetKey` changes: clears caches and seeds the tree
  // from the root down to `initialPath` so breadcrumbs/tree show immediately.
  useEffect(() => {
    const seq = ++loadSeqRef.current;
    const source = sourceRef.current;
    entriesMapRef.current.clear();
    loadedDirsRef.current.clear();
    setError(null);
    const initialDirId = toId(latestRef.current.initialPath ?? "");

    const bootstrap = async () => {
      const rootEntries = await source.list("");
      if (seq !== loadSeqRef.current) return;
      recordEntries(rootEntries);
      loadedDirsRef.current.add("/");

      const allEntities: SvarEntity[] = rootEntries.map(entryToEntity);
      const seen = new Set(allEntities.map((item) => item.id));

      // If starting inside a subfolder, preload its chain so breadcrumbs & listing appear immediately.
      if (initialDirId !== "/") {
        const parts = toPath(initialDirId).split("/").filter(Boolean);
        let acc = "";
        for (const part of parts) {
          acc = acc ? `${acc}/${part}` : part;
          const accId = toId(acc);
          if (!seen.has(accId)) {
            seen.add(accId);
            allEntities.push({
              id: accId,
              type: "folder",
              open: true,
              lazy: false,
              readable: true,
              writable: !isProtected(accId),
            });
          } else {
            const existing = allEntities.find((item) => item.id === accId);
            if (existing) {
              existing.open = true;
              existing.lazy = false;
            }
          }
          const sub = await source.list(acc);
          if (seq !== loadSeqRef.current) return;
          recordEntries(sub);
          loadedDirsRef.current.add(accId);
          const ancestor = entriesMapRef.current.get(accId);
          if (ancestor) {
            const existing = allEntities.find((item) => item.id === accId);
            if (existing) {
              Object.assign(existing, entryToEntity(ancestor), { open: true, lazy: false });
            }
          }
          for (const entry of sub) {
            const eid = toId(entry.path);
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
        panels: [
          { path: initialDirId, selected: [] },
          { path: initialDirId, selected: [] },
        ],
      });
    };

    bootstrap().catch((cause) => {
      if (seq !== loadSeqRef.current) return;
      setError(errorMessage(cause));
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.resetKey]);

  // Reload the active folder when an external change bumps `reloadKey`.
  const prevReloadKeyRef = useRef(props.reloadKey);
  useEffect(() => {
    if (prevReloadKeyRef.current === props.reloadKey) return;
    prevReloadKeyRef.current = props.reloadKey;
    if (!apiRef.current) return;
    void fetchAndProvide(activeDirRef.current).catch(() => {});
  }, [props.reloadKey, fetchAndProvide]);

  // Navigate & select when a caller asks to reveal a specific file.
  useEffect(() => {
    if (!props.requestedPath || !apiRef.current) return;
    const targetRel = toPath(props.requestedPath);
    const targetId = toId(targetRel);
    const parentId = parentIdOf(targetId);
    const api = apiRef.current;

    void (async () => {
      try {
        const list = await fetchAndProvide(parentId, api);
        activeDirRef.current = parentId;
        latestRef.current.onDirectoryChange?.(toPath(parentId));
        await api.exec("set-path", { id: parentId, selected: [targetId] });
        const found = list.find((entry) => toPath(entry.path) === targetRel);
        if (found && !found.isDir) {
          latestRef.current.onSelect?.(found);
        }
        latestRef.current.onRequestedHandled?.();
      } catch (cause) {
        toast.error(errorMessage(cause));
      }
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.requestedPath, fetchAndProvide]);

  const runMutation = useCallback(async (task: () => Promise<void>) => {
    latestRef.current.onBusyChange?.(true);
    try {
      await task();
    } catch (cause) {
      toast.error(errorMessage(cause));
    } finally {
      latestRef.current.onBusyChange?.(false);
    }
  }, []);

  const actions = useMemo<FileManagerActions>(
    () => ({
      refresh: async () => {
        await runMutation(async () => {
          await fetchAndProvide(activeDirRef.current);
        });
      },
      navigateTo: async (path, options) => {
        const targetId = toId(path);
        const api = apiRef.current;
        if (!api) return;
        await runMutation(async () => {
          await fetchAndProvide(targetId, api);
          await api.exec("set-path", {
            id: targetId,
            selected: options?.selected?.map((item) => toId(item)),
          });
        });
      },
      createFolder: async (name) => {
        const parentId = activeDirRef.current;
        if (latestRef.current.readOnly) return;
        if (isProtected(parentId)) {
          toast.error(latestRef.current.t("protectedHint"));
          return;
        }
        const trimmed = name.trim().replace(/^\/+|\/+$/g, "");
        if (!trimmed) return;
        await runMutation(async () => {
          if (!sourceRef.current.createFolder) return;
          await sourceRef.current.createFolder(toPath(parentId), trimmed);
          await fetchAndProvide(parentId);
        });
      },
      uploadFiles: async (files) => {
        const parentId = activeDirRef.current;
        if (latestRef.current.readOnly) return;
        if (isProtected(parentId)) {
          toast.error(latestRef.current.t("protectedHint"));
          return;
        }
        await runMutation(async () => {
          if (!sourceRef.current.uploadFile) return;
          for (const file of files) {
            const safeName = file.name.replace(/[\\/]/g, "_");
            await sourceRef.current.uploadFile(toPath(parentId), safeName, file);
          }
          toast.success(latestRef.current.t("uploaded", { count: files.length }));
          await fetchAndProvide(parentId);
        });
      },
    }),
    [fetchAndProvide, isProtected, runMutation],
  );

  const { onReady } = props;
  useEffect(() => {
    onReady?.(actions);
    return () => onReady?.(null);
  }, [actions, onReady]);

  const menuOptions = useCallback(
    (mode: TContextMenuType, item?: IParsedEntity): IFileMenuOption[] | false => {
      if (props.readOnly) return mode === "add" ? [] : false;

      const state = apiRef.current?.getState();
      const activePanel = state?.panels?.[state.activePanel ?? 0];
      const currentPanelId = activePanel?.path ?? activeDirRef.current;
      const source = sourceRef.current;

      if (mode === "add") {
        if (isProtected(currentPanelId)) return [];
        const items: IFileMenuOption[] = [];
        if (source.createFolder) {
          items.push({ icon: "wxi-folder", text: "Add new folder", id: "add-folder" });
        }
        if (source.uploadFile) {
          items.push({ icon: "wxi-upload", text: "Upload file", id: "upload", comp: "upload" });
        }
        return items;
      }

      if (mode === "body") {
        if (isProtected(currentPanelId)) return false;
        return [{ icon: "wxi-content-paste", text: "Paste", hotkey: "Ctrl+V", id: "paste" }];
      }

      if (mode === "file") {
        if (!item) return false;
        const items: IFileMenuOption[] = [];
        if (source.download) {
          items.push({ icon: "wxi-download", text: "Download", hotkey: "Ctrl+D", id: "download" });
        }
        if (isProtected(item.id) || !source.rename || !source.delete) return items;
        return [
          ...items,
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
    [isProtected, props.readOnly],
  );

  const extraInfo = useCallback((file: IParsedEntity): IExtraInfo | null => {
    const entry = entriesMapRef.current.get(file.id);
    if (!entry || !entry.isDir || entry.children == null) return null;
    return {
      Size: "—",
      Count: String(entry.children),
    };
  }, []);

  const latestRef = useRef({
    initialPath: props.initialPath ?? "",
    readOnly: Boolean(props.readOnly),
    onDirectoryChange: props.onDirectoryChange,
    onSelect: props.onSelect,
    onOpenFile: props.onOpenFile,
    onDeleted: props.onDeleted,
    onRequestedHandled: props.onRequestedHandled,
    onBusyChange: props.onBusyChange,
    fetchAndProvide,
    isProtected,
    runMutation,
    t,
  });
  latestRef.current = {
    initialPath: props.initialPath ?? "",
    readOnly: Boolean(props.readOnly),
    onDirectoryChange: props.onDirectoryChange,
    onSelect: props.onSelect,
    onOpenFile: props.onOpenFile,
    onDeleted: props.onDeleted,
    onRequestedHandled: props.onRequestedHandled,
    onBusyChange: props.onBusyChange,
    fetchAndProvide,
    isProtected,
    runMutation,
    t,
  };

  // Keep `init` referentially stable so SVAR never re-initializes and drops selection on parent re-renders.
  const handleInit = useCallback((api: IApi) => {
    apiRef.current = api;
    const source = () => sourceRef.current;

    const isUnreadable = (id: string) => entriesMapRef.current.get(toId(toPath(id)))?.readable === false;

    // Block entering or selecting folders the backend marked unreadable.
    api.intercept("set-path", (ev) => {
      if (isUnreadable(ev.id)) {
        toast.error(latestRef.current.t("unreadable"));
        return false;
      }
      return true;
    });
    api.intercept("open-tree-folder", (ev) => {
      if (isUnreadable(ev.id)) {
        toast.error(latestRef.current.t("unreadable"));
        return false;
      }
      return true;
    });
    api.intercept("select-file", (ev) => {
      if (ev.id && isUnreadable(ev.id)) return false;
      return true;
    });

    api.on("request-data", (ev) => {
      void latestRef.current.fetchAndProvide(ev.id, api).catch((cause) => {
        toast.error(errorMessage(cause));
      });
    });

    api.on("open-tree-folder", (ev) => {
      const target = toId(toPath(ev.id));
      if (ev.mode && !loadedDirsRef.current.has(target)) {
        void latestRef.current.fetchAndProvide(target, api).catch((cause) => {
          toast.error(errorMessage(cause));
        });
      }
    });

    api.on("set-path", (ev) => {
      const target = toId(toPath(ev.id));
      activeDirRef.current = target;
      latestRef.current.onDirectoryChange?.(toPath(target));
      if (!loadedDirsRef.current.has(target)) {
        void latestRef.current.fetchAndProvide(target, api).catch((cause) => {
          toast.error(errorMessage(cause));
        });
      }
    });

    api.on("select-file", (ev) => {
      const state = api.getState();
      const panel = state.activePanel !== undefined ? state.panels?.[state.activePanel] : undefined;
      const pickedRaw = panel?.selected?.[0] ?? ev.id;
      if (!pickedRaw) {
        latestRef.current.onSelect?.(null);
        return;
      }
      const entry = entriesMapRef.current.get(toId(toPath(pickedRaw)));
      if (entry && entry.readable !== false) {
        latestRef.current.onSelect?.(entry);
      }
    });

    api.on("open-file", (ev) => {
      const entry = entriesMapRef.current.get(toId(toPath(ev.id)));
      if (entry && !entry.isDir) {
        latestRef.current.onOpenFile?.(entry);
      }
    });

    api.on("download-file", (ev) => {
      const download = source().download;
      if (!download) return;
      void download(toPath(ev.id)).catch((cause) => toast.error(errorMessage(cause)));
    });

    // Intercept all mutations so the adapter backend remains the single source of truth.
    api.intercept("create-file", (ev) => {
      if (latestRef.current.readOnly) return false;
      const parentId = toId(toPath(ev.parent || "/"));
      if (latestRef.current.isProtected(parentId)) {
        toast.error(latestRef.current.t("protectedHint"));
        return false;
      }
      const rawName = (ev.file?.name ?? "").trim();
      if (!rawName) return false;
      const parentRel = toPath(parentId);
      const currentSource = source();
      void latestRef.current.runMutation(async () => {
        if (ev.file.type === "folder") {
          if (!currentSource.createFolder) return;
          await currentSource.createFolder(parentRel, rawName.replace(/^\/+|\/+$/g, ""));
        } else if (ev.file.file instanceof File) {
          if (!currentSource.uploadFile) return;
          const safeName = rawName.replace(/[\\/]/g, "_");
          await currentSource.uploadFile(parentRel, safeName, ev.file.file);
          toast.success(latestRef.current.t("uploaded", { count: 1 }));
        } else {
          if (!currentSource.uploadFile) return;
          const safeName = rawName.replace(/[\\/]/g, "_");
          await currentSource.uploadFile(parentRel, safeName, new Blob([]));
        }
        await latestRef.current.fetchAndProvide(parentId, api);
      });
      return false;
    });

    api.intercept("rename-file", (ev) => {
      if (latestRef.current.readOnly) return false;
      const fromId = toId(toPath(ev.id));
      if (latestRef.current.isProtected(fromId)) {
        toast.error(latestRef.current.t("protectedHint"));
        return false;
      }
      const nextName = (ev.name ?? "").trim();
      if (!nextName) return false;
      const parentId = parentIdOf(fromId);
      const toRel = nextName.includes("/")
        ? nextName.replace(/^\/+/, "")
        : joinPath(toPath(parentId), nextName);
      const toIdValue = toId(toRel);
      if (latestRef.current.isProtected(toIdValue)) {
        toast.error(latestRef.current.t("protectedHint"));
        return false;
      }
      const currentSource = source();
      void latestRef.current.runMutation(async () => {
        if (!currentSource.rename) return;
        await currentSource.rename(toPath(fromId), toPath(toIdValue));
        await latestRef.current.fetchAndProvide(parentId, api);
        const destParentId = parentIdOf(toIdValue);
        if (destParentId !== parentId) {
          await latestRef.current.fetchAndProvide(destParentId, api);
        }
      });
      return false;
    });

    api.intercept("move-files", (ev) => {
      if (latestRef.current.readOnly) return false;
      const targetId = toId(toPath(ev.target || "/"));
      if (latestRef.current.isProtected(targetId) || ev.ids.some((id) => latestRef.current.isProtected(id))) {
        toast.error(latestRef.current.t("protectedHint"));
        return false;
      }
      const currentSource = source();
      void latestRef.current.runMutation(async () => {
        if (!currentSource.rename) return;
        const parentsToReload = new Set<string>([targetId]);
        for (const rawId of ev.ids) {
          const fromId = toId(toPath(rawId));
          const fromParent = parentIdOf(fromId);
          if (fromParent === targetId) continue;
          parentsToReload.add(fromParent);
          const toRel = joinPath(toPath(targetId), leafOf(toPath(fromId)));
          await currentSource.rename(toPath(fromId), toRel);
        }
        for (const dirId of parentsToReload) {
          await latestRef.current.fetchAndProvide(dirId, api);
        }
      });
      return false;
    });

    api.intercept("copy-files", () => false);

    api.intercept("delete-files", (ev) => {
      if (latestRef.current.readOnly) return false;
      if (ev.ids.some((id) => latestRef.current.isProtected(id))) {
        toast.error(latestRef.current.t("protectedHint"));
        return false;
      }
      const currentSource = source();
      void latestRef.current.runMutation(async () => {
        if (!currentSource.delete) return;
        const parentsToReload = new Set<string>();
        const deletedRels: string[] = [];
        for (const rawId of ev.ids) {
          const id = toId(toPath(rawId));
          const rel = toPath(id);
          const entry = entriesMapRef.current.get(id);
          const isDir = entry ? entry.isDir : api.getFile(id)?.type === "folder";
          await currentSource.delete(rel, isDir);
          deletedRels.push(rel);
          parentsToReload.add(parentIdOf(id));
          entriesMapRef.current.delete(id);
        }
        latestRef.current.onDeleted?.(deletedRels);
        for (const dirId of parentsToReload) {
          await latestRef.current.fetchAndProvide(dirId, api);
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
        <span>{t("loading")}</span>
      </div>
    );
  }

  return (
    <FileManagerShell
      rootLabel={props.rootLabel ?? t("rootLabel")}
      compact={props.compact}
      portalRoot={props.portalRoot ?? !props.compact}
      className={props.className}
    >
      <Filemanager
        key={seed.key}
        data={seed.data}
        panels={seed.panels}
        activePanel={0}
        mode="table"
        readonly={props.readOnly}
        preview={props.preview ?? !props.compact}
        icons={fileManagerIcon}
        menuOptions={menuOptions}
        extraInfo={extraInfo}
        init={handleInit}
      />
    </FileManagerShell>
  );
}
