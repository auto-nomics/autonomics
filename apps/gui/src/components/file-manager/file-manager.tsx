// Adapter-driven file manager: a lazy directory cache projected
// into a single flattened, virtualized tree with inline folders, keyboard
// navigation, search, drag-and-drop upload, context menus and inline dialogs.
// Supply a `FileManagerSource` to browse a host directory, a workspace, or an
// in-memory tree with the same component.
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import {
  ChevronRight,
  CircleAlert,
  FolderPlus,
  ListCollapse,
  Loader2,
  RefreshCw,
  Search,
  Upload,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { FILE_TREE_ROW_HEIGHT, FileTreeRow } from "./file-tree-row";
import {
  EMPTY_DIR_CACHE,
  buildFileTree,
  findCachedEntry,
  joinRel,
  leafName,
  normalizeEntry,
  normalizeRel,
  parentPathOf,
  sortEntries,
  type DirCacheEntry,
  type FlatNode,
} from "./tree";
import type {
  FileManagerActions,
  FileManagerEntry,
  FileManagerProps,
  FileManagerSource,
} from "./types";

const errorText = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

type PendingDialog =
  | { kind: "new-folder" }
  | { kind: "rename"; node: FlatNode }
  | { kind: "delete"; nodes: FlatNode[] }
  | null;

function FileManagerDialog(props: {
  dialog: PendingDialog;
  busy: boolean;
  currentDir: string;
  rootLabel: string;
  onCancel: () => void;
  onSubmit: (name?: string) => void;
}) {
  const { t } = useTranslation("file-manager");
  const [value, setValue] = useState("");
  const dialog = props.dialog;

  useEffect(() => {
    if (!dialog) return;
    setValue(dialog.kind === "rename" ? leafName(dialog.node.path) : "");
  }, [dialog]);

  if (!dialog) return null;

  const isDelete = dialog.kind === "delete";
  const title =
    dialog.kind === "new-folder"
      ? t("newFolderTitle")
      : dialog.kind === "rename"
        ? t("renameTitle")
        : t("deleteTitle");
  const description =
    dialog.kind === "new-folder"
      ? t("newFolderDesc", { dir: props.currentDir || props.rootLabel })
      : dialog.kind === "rename"
        ? dialog.node.path
        : dialog.nodes.length === 1
          ? t("deleteConfirm", { name: dialog.nodes[0]?.path ?? "" })
          : t("deleteConfirmMany", { count: dialog.nodes.length });
  const valid =
    isDelete ||
    (value.trim().length > 0 && !value.includes("/") && !value.includes("\\") && value.trim() !== "." && value.trim() !== "..");

  const submit = () => {
    if (!valid || props.busy) return;
    props.onSubmit(isDelete ? undefined : value.trim());
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !props.busy) props.onCancel(); }}>
      <DialogContent className="sm:max-w-md" data-testid="file-manager-dialog" data-kind={dialog.kind}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription className="break-all font-mono text-[11px]">
            {description}
          </DialogDescription>
        </DialogHeader>
        {!isDelete && (
          <Input
            autoFocus
            aria-label={dialog.kind === "new-folder" ? t("newFolderLabel") : t("renameLabel")}
            className="text-xs"
            value={value}
            disabled={props.busy}
            onChange={(event) => setValue(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                submit();
              }
            }}
          />
        )}
        <DialogFooter>
          <Button type="button" variant="ghost" size="sm" disabled={props.busy} onClick={props.onCancel}>
            {t("cancel")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant={isDelete ? "destructive" : "default"}
            data-testid="file-manager-dialog-submit"
            disabled={!valid || props.busy}
            onClick={submit}
          >
            {isDelete ? t("delete") : t("ok")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function FileManager(props: FileManagerProps) {
  const { t } = useTranslation("file-manager");
  const readOnly = Boolean(props.readOnly);
  const compact = Boolean(props.compact);

  const [cache, setCache] = useState<Record<string, DirCacheEntry>>({});
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [currentDir, setCurrentDir] = useState("");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [dialog, setDialog] = useState<PendingDialog>(null);
  const [ready, setReady] = useState(false);
  const [dragOverDir, setDragOverDir] = useState<string | null>(null);

  const cacheRef = useRef(cache);
  const expandedRef = useRef(expanded);
  const currentDirRef = useRef(currentDir);
  const selectedPathRef = useRef<string | null>(selectedPath);
  const generationRef = useRef(0);
  const inflightRef = useRef(new Map<string, Promise<boolean>>());
  const scrollRef = useRef<HTMLDivElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const sourceRef = useRef<FileManagerSource>(props.source);
  sourceRef.current = props.source;

  const latestRef = useRef({
    initialPath: props.initialPath ?? "",
    readOnly,
    compact,
    rootLabel: props.rootLabel ?? t("rootLabel"),
    t,
    onDirectoryChange: props.onDirectoryChange,
    onSelect: props.onSelect,
    onOpenFile: props.onOpenFile,
    openFilesOnClick: props.openFilesOnClick,
    onDeleted: props.onDeleted,
    onRequestedHandled: props.onRequestedHandled,
    onBusyChange: props.onBusyChange,
  });
  latestRef.current = {
    initialPath: props.initialPath ?? "",
    readOnly,
    compact,
    rootLabel: props.rootLabel ?? t("rootLabel"),
    t,
    onDirectoryChange: props.onDirectoryChange,
    onSelect: props.onSelect,
    onOpenFile: props.onOpenFile,
    openFilesOnClick: props.openFilesOnClick,
    onDeleted: props.onDeleted,
    onRequestedHandled: props.onRequestedHandled,
    onBusyChange: props.onBusyChange,
  };

  const updateCache = useCallback(
    (updater: (prev: Record<string, DirCacheEntry>) => Record<string, DirCacheEntry>) => {
      const next = updater(cacheRef.current);
      cacheRef.current = next;
      setCache(next);
    },
    [],
  );

  const updateExpanded = useCallback(
    (updater: (prev: Set<string>) => Set<string>) => {
      const next = updater(expandedRef.current);
      expandedRef.current = next;
      setExpanded(next);
    },
    [],
  );

  const setDir = useCallback((dir: string, notify = true) => {
    const next = normalizeRel(dir);
    if (currentDirRef.current === next) return;
    currentDirRef.current = next;
    setCurrentDir(next);
    if (notify) latestRef.current.onDirectoryChange?.(next);
  }, []);

  const selectPath = useCallback((path: string | null, notify = true) => {
    const next = path == null ? null : normalizeRel(path);
    if (selectedPathRef.current === next) return;
    selectedPathRef.current = next;
    setSelectedPath(next);
    if (notify) {
      if (!next) {
        latestRef.current.onSelect?.(null);
      } else {
        const entry = findCachedEntry(cacheRef.current, next);
        if (entry) latestRef.current.onSelect?.(entry);
      }
    }
  }, []);

  const findEntry = useCallback((path: string): FileManagerEntry | null => {
    const norm = normalizeRel(path);
    if (!norm) return null;
    return findCachedEntry(cacheRef.current, norm) ?? null;
  }, []);

  const isProtectedPath = useCallback((path: string): boolean => {
    if (readOnly) return true;
    let cursor = normalizeRel(path);
    while (cursor) {
      const entry = findCachedEntry(cacheRef.current, cursor);
      if (entry && entry.writable === false) return true;
      if (entry && entry.readable === false) return true;
      cursor = parentPathOf(cursor);
    }
    return false;
  }, [readOnly]);

  const loadDir = useCallback(
    (dirPath: string, options: { force?: boolean } = {}): Promise<boolean> => {
      const dir = normalizeRel(dirPath);
      const generation = generationRef.current;
      const existing = cacheRef.current[dir];
      if (!options.force && existing?.loaded) return Promise.resolve(true);
      const inflight = inflightRef.current.get(dir);
      if (inflight && !options.force) return inflight;
      // A lazily opened deep path may not be present in its parent's listing
      // (or the parent may be an unexpanded host root); synthesize the folder row
      // so the flattened tree can keep the expanded ancestor chain visible.
      if (dir) {
        const parent = parentPathOf(dir);
        updateCache((prev) => {
          const parentState = prev[parent];
          if (!parentState) return prev;
          if (parentState.entries.some((item) => normalizeRel(item.path) === dir)) return prev;
          const synthetic: FileManagerEntry = {
            path: dir,
            isDir: true,
            writable: true,
            readable: true,
          };
          return {
            ...prev,
            [parent]: {
              ...parentState,
              entries: sortEntries([...parentState.entries, synthetic]),
            },
          };
        });
      }
      updateCache((prev) => ({
        ...prev,
        [dir]: { ...(prev[dir] ?? EMPTY_DIR_CACHE), loading: true, error: null },
      }));
      const promise = sourceRef.current
        .list(dir)
        .then((entries) => {
          if (generation !== generationRef.current) return false;
          const normalized = sortEntries(entries.map(normalizeEntry));
          updateCache((prev) => ({
            ...prev,
            [dir]: { entries: normalized, loaded: true, loading: false, error: null },
          }));
          return true;
        })
        .catch((cause) => {
          if (generation !== generationRef.current) return false;
          updateCache((prev) => ({
            ...prev,
            [dir]: {
              ...(prev[dir] ?? EMPTY_DIR_CACHE),
              loading: false,
              error: errorText(cause),
            },
          }));
          return false;
        })
        .finally(() => {
          if (inflightRef.current.get(dir) === promise) inflightRef.current.delete(dir);
        });
      inflightRef.current.set(dir, promise);
      return promise;
    },
    [updateCache],
  );

  const reloadLoadedDirs = useCallback(async () => {
    const dirs = Object.entries(cacheRef.current)
      .filter(([, entry]) => entry.loaded || entry.loading)
      .map(([dir]) => dir);
    if (!dirs.includes("")) dirs.unshift("");
    await Promise.all(dirs.map((dir) => loadDir(dir, { force: true })));
  }, [loadDir]);

  // Bootstrap (and full reset) on resetKey changes.
  const prevResetKeyRef = useRef(props.resetKey);
  useLayoutEffect(() => {
    prevResetKeyRef.current = props.resetKey;
    const generation = ++generationRef.current;
    inflightRef.current.clear();
    cacheRef.current = {};
    expandedRef.current = new Set();
    selectedPathRef.current = null;
    setCache({});
    setExpanded(new Set());
    setSelectedPath(null);
    setQuery("");
    setReady(false);
    setDialog(null);

    const initial = normalizeRel(latestRef.current.initialPath);
    currentDirRef.current = initial;
    setCurrentDir(initial);

    const bootstrap = async () => {
      const rootOk = await loadDir("");
      if (generation !== generationRef.current) return;
      if (rootOk && initial) {
        const parts = initial.split("/").filter(Boolean);
        let acc = "";
        for (const part of parts) {
          acc = acc ? `${acc}/${part}` : part;
          updateExpanded((prev) => {
            const next = new Set(prev);
            next.add(acc);
            return next;
          });
          await loadDir(acc);
          if (generation !== generationRef.current) return;
        }
      }
      if (generation !== generationRef.current) return;
      if (rootOk && initial) {
        // If the caller started at a file path, enter its folder instead.
        const entry = findEntry(initial);
        if (entry && !entry.isDir) {
          const parent = parentPathOf(initial);
          setDir(parent, false);
          selectPath(initial, false);
        } else {
          setDir(initial, false);
        }
      }
      setReady(true);
    };
    void bootstrap();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.resetKey]);

  // Reload loaded directories when an external change bumps `reloadKey`.
  const prevReloadKeyRef = useRef(props.reloadKey);
  useEffect(() => {
    if (prevReloadKeyRef.current === props.reloadKey) return;
    prevReloadKeyRef.current = props.reloadKey;
    if (!ready) return;
    void reloadLoadedDirs();
  }, [props.reloadKey, ready, reloadLoadedDirs]);

  const expandAncestors = useCallback(
    async (targetPath: string, includeTarget: boolean): Promise<boolean> => {
      const norm = normalizeRel(targetPath);
      const ancestors = includeTarget ? norm : parentPathOf(norm);
      if (!ancestors) return await loadDir("");
      const parts = ancestors.split("/").filter(Boolean);
      let acc = "";
      for (const part of parts) {
        acc = acc ? `${acc}/${part}` : part;
        updateExpanded((prev) => {
          if (prev.has(acc)) return prev;
          const next = new Set(prev);
          next.add(acc);
          return next;
        });
        const ok = await loadDir(acc);
        if (!ok) return false;
      }
      return true;
    },
    [loadDir, updateExpanded],
  );

  const revealPath = useCallback(
    async (rawPath: string) => {
      const target = normalizeRel(rawPath);
      const parent = parentPathOf(target);
      await loadDir("");
      if (parent) {
        await expandAncestors(parent, true);
      }
      const ok = await loadDir(parent);
      if (!ok) return;
      setDir(parent);
      selectPath(target);
      const entry = findEntry(target);
      if (entry?.isDir) {
        updateExpanded((prev) => new Set(prev).add(target));
        await loadDir(target);
        setDir(target);
      }
    },
    [expandAncestors, findEntry, loadDir, selectPath, setDir, updateExpanded],
  );

  // Navigate & select when a caller asks to reveal a specific path.
  useEffect(() => {
    if (!ready || !props.requestedPath) return;
    const requestedPath = props.requestedPath;
    let active = true;
    void (async () => {
      try {
        await revealPath(requestedPath);
        if (!active) return;
        latestRef.current.onRequestedHandled?.();
      } catch (cause) {
        if (active) toast.error(errorText(cause));
      }
    })();
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.requestedPath, ready, revealPath]);

  const openDialogFor = useCallback((next: PendingDialog) => setDialog(next), []);

  const setBusyState = useCallback((next: boolean) => {
    setBusy(next);
    latestRef.current.onBusyChange?.(next);
  }, []);

  const runMutation = useCallback(
    async (task: () => Promise<void>) => {
      setBusyState(true);
      try {
        await task();
      } catch (cause) {
        toast.error(errorText(cause));
      } finally {
        setBusyState(false);
      }
    },
    [setBusyState],
  );

  const createFolderIn = useCallback(
    async (parentDir: string, name: string) => {
      if (latestRef.current.readOnly) return;
      if (isProtectedPath(parentDir)) {
        toast.error(latestRef.current.t("protectedHint"));
        return;
      }
      const trimmed = name.trim().replace(/^\/+|\/+$/g, "");
      if (!trimmed) return;
      const createFolder = sourceRef.current.createFolder;
      if (!createFolder) return;
      await runMutation(async () => {
        await createFolder(normalizeRel(parentDir), trimmed);
        updateExpanded((prev) => new Set(prev).add(normalizeRel(parentDir)));
        await loadDir(parentDir, { force: true });
      });
    },
    [isProtectedPath, loadDir, runMutation, updateExpanded],
  );

  const uploadFilesTo = useCallback(
    async (parentDir: string, files: File[]) => {
      if (latestRef.current.readOnly) return;
      if (isProtectedPath(parentDir)) {
        toast.error(latestRef.current.t("protectedHint"));
        return;
      }
      const source = sourceRef.current;
      if (!source.uploadFile || files.length === 0) return;
      await runMutation(async () => {
        for (const file of files) {
          const safeName = file.name.replace(/[\\/]/g, "_");
          await source.uploadFile!(normalizeRel(parentDir), safeName, file);
        }
        toast.success(latestRef.current.t("uploaded", { count: files.length }));
        updateExpanded((prev) => new Set(prev).add(normalizeRel(parentDir)));
        await loadDir(parentDir, { force: true });
      });
    },
    [isProtectedPath, loadDir, runMutation, updateExpanded],
  );

  const renameNode = useCallback(
    async (node: FlatNode, rawName: string) => {
      const source = sourceRef.current;
      if (!source.rename) return;
      const name = rawName.trim();
      if (!name || name === leafName(node.path)) return;
      const parent = parentPathOf(node.path);
      const destination = joinRel(parent, name);
      if (isProtectedPath(node.path) || isProtectedPath(destination)) {
        toast.error(latestRef.current.t("protectedHint"));
        return;
      }
      await runMutation(async () => {
        await source.rename!(node.path, destination);
        const destParent = parentPathOf(destination);
        if (selectedPathRef.current === node.path) selectPath(destination, false);
        if (expandedRef.current.has(node.path)) {
          updateExpanded((prev) => {
            const next = new Set(prev);
            next.delete(node.path);
            next.add(destination);
            return next;
          });
        }
        await Promise.all([loadDir(parent, { force: true }), destParent !== parent ? loadDir(destParent, { force: true }) : Promise.resolve(true)]);
      });
    },
    [isProtectedPath, loadDir, runMutation, selectPath, updateExpanded],
  );

  const deleteNodes = useCallback(
    async (nodes: FlatNode[]) => {
      const source = sourceRef.current;
      if (!source.delete || nodes.length === 0) return;
      if (nodes.some((node) => isProtectedPath(node.path))) {
        toast.error(latestRef.current.t("protectedHint"));
        return;
      }
      await runMutation(async () => {
        const parents = new Set<string>();
        const deleted: string[] = [];
        for (const node of nodes) {
          await source.delete!(node.path, node.entry.isDir);
          deleted.push(node.path);
          parents.add(parentPathOf(node.path));
        }
        if (selectedPathRef.current && deleted.some((path) => selectedPathRef.current === path || selectedPathRef.current?.startsWith(`${path}/`))) {
          selectPath(null, false);
        }
        updateExpanded((prev) => new Set([...prev].filter((dir) => !deleted.some((path) => dir === path || dir.startsWith(`${path}/`)))));
        updateCache((prev) => {
          const next = { ...prev };
          for (const path of deleted) {
            for (const key of Object.keys(next)) {
              if (key === path || key.startsWith(`${path}/`)) delete next[key];
            }
          }
          return next;
        });
        latestRef.current.onDeleted?.(deleted);
        await Promise.all([...parents].map((parent) => loadDir(parent, { force: true })));
      });
    },
    [isProtectedPath, loadDir, runMutation, selectPath, updateCache, updateExpanded],
  );

  // Imperative actions for host toolbars.
  const actions = useMemo<FileManagerActions>(
    () => ({
      refresh: async () => {
        await runMutation(async () => {
          await reloadLoadedDirs();
        });
      },
      navigateTo: async (path, options) => {
        await runMutation(async () => {
          const target = normalizeRel(path);
          await loadDir("");
          await expandAncestors(target, true);
          const ok = await loadDir(target);
          if (!ok) return;
          setDir(target);
          const selected = options?.selected?.[0];
          if (selected) {
            await revealPath(selected);
          } else {
            selectPath(null);
          }
        });
      },
      createFolder: async (name) => {
        await createFolderIn(currentDirRef.current, name);
      },
      uploadFiles: async (files) => {
        await uploadFilesTo(currentDirRef.current, files);
      },
    }),
    [createFolderIn, expandAncestors, loadDir, reloadLoadedDirs, revealPath, runMutation, selectPath, setDir, uploadFilesTo],
  );

  const onReady = props.onReady;
  const onReadyRef = useRef(onReady);
  onReadyRef.current = onReady;
  useEffect(() => {
    onReadyRef.current?.(actions);
    return () => onReadyRef.current?.(null);
  }, [actions]);

  const { nodes: flatRows, indexByPath } = useMemo(
    () => buildFileTree(cache, expanded, query),
    [cache, expanded, query],
  );
  const treeId = useId();
  const selectedIndex = selectedPath === null ? undefined : indexByPath.get(selectedPath);
  const getItemKey = useCallback((index: number) => flatRows[index]?.path ?? index, [flatRows]);
  const virtualizer = useVirtualizer({
    count: flatRows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => FILE_TREE_ROW_HEIGHT,
    overscan: 12,
    getItemKey,
    rangeExtractor: (range) => {
      const indices = defaultRangeExtractor(range);
      if (selectedIndex === undefined || indices.includes(selectedIndex)) return indices;
      // Keep the ARIA active descendant mounted when the user scrolls away.
      return selectedIndex < indices[0] ? [selectedIndex, ...indices] : [...indices, selectedIndex];
    },
    useFlushSync: false,
  });

  useLayoutEffect(() => {
    if (ready && selectedIndex !== undefined) {
      virtualizer.scrollToIndex(selectedIndex, { align: "auto" });
    }
  }, [ready, selectedPath, selectedIndex, virtualizer]);

  const keyboardContainerRef = useRef<HTMLDivElement>(null);
  const focusTree = useCallback(() => keyboardContainerRef.current?.focus({ preventScroll: true }), []);
  const requestRename = useCallback((node: FlatNode) => setDialog({ kind: "rename", node }), []);
  const requestDelete = useCallback((node: FlatNode) => setDialog({ kind: "delete", nodes: [node] }), []);

  const toggleFolder = useCallback(
    async (node: FlatNode, options: { enter?: boolean } = {}) => {
      const path = node.path;
      const isExpanded = expandedRef.current.has(path);
      if (isExpanded) {
        updateExpanded((prev) => {
          const next = new Set(prev);
          next.delete(path);
          return next;
        });
      } else {
        updateExpanded((prev) => new Set(prev).add(path));
        void loadDir(path);
        if (options.enter) {
          setDir(path);
        }
      }
      if (options.enter) {
        if (!isExpanded) {
          // Expanding from a double-click enters the folder as the active directory.
          setDir(path);
        } else {
          setDir(path);
        }
        selectPath(path);
      }
    },
    [loadDir, selectPath, setDir, updateExpanded],
  );

  const selectForContext = useCallback(
    (node: FlatNode) => {
      if (node.entry.readable === false) return;
      selectPath(node.path);
    },
    [selectPath],
  );

  const handleRowClick = useCallback(
    (node: FlatNode) => {
      focusTree();
      const entry = node.entry;
      if (entry.readable === false) {
        toast.error(latestRef.current.t("unreadable"));
        return;
      }
      selectPath(node.path);
      if (!entry.isDir && latestRef.current.openFilesOnClick) {
        latestRef.current.onOpenFile?.(entry);
        return;
      }
      if (node.searchResult) {
        // Reveal the match in the tree before opening it.
        void revealPath(node.path);
      }
    },
    [focusTree, revealPath, selectPath],
  );

  const handleRowDoubleClick = useCallback(
    (node: FlatNode) => {
      const entry = node.entry;
      if (entry.readable === false) {
        toast.error(latestRef.current.t("unreadable"));
        return;
      }
      if (node.searchResult) {
        void (async () => {
          await revealPath(node.path);
          setQuery("");
          if (!entry.isDir) latestRef.current.onOpenFile?.(entry);
        })();
        return;
      }
      if (entry.isDir) {
        void toggleFolder(node, { enter: true });
      } else {
        selectPath(node.path);
        latestRef.current.onOpenFile?.(entry);
      }
    },
    [revealPath, selectPath, toggleFolder],
  );

  const handleChevron = useCallback(
    (event: ReactMouseEvent, node: FlatNode) => {
      event.stopPropagation();
      focusTree();
      if (node.entry.readable === false) {
        toast.error(latestRef.current.t("unreadable"));
        return;
      }
      // Clicking the chevron enters the directory as the active location as well.
      void toggleFolder(node, { enter: true });
    },
    [focusTree, toggleFolder],
  );

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      const target = event.target as HTMLElement;
      if (event.defaultPrevented || (target !== event.currentTarget && !target.matches("[data-file-row]"))) return;
      if (flatRows.length === 0 || event.altKey || event.ctrlKey || event.metaKey) return;

      const currentIndex = selectedPathRef.current === null
        ? undefined
        : indexByPath.get(selectedPathRef.current);
      if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
        event.preventDefault();
        const lastIndex = flatRows.length - 1;
        const nextIndex = event.key === "Home" ? 0
          : event.key === "End" ? lastIndex
          : event.key === "ArrowDown" ? Math.min(lastIndex, (currentIndex ?? -1) + 1)
          : Math.max(0, (currentIndex ?? flatRows.length) - 1);
        selectPath(flatRows[nextIndex].path);
        virtualizer.scrollToIndex(nextIndex, { align: "auto" });
        return;
      }
      if (currentIndex === undefined) return;
      const selected = flatRows[currentIndex];
      if (event.key === "ArrowRight" && selected.entry.isDir && !selected.searchResult) {
        event.preventDefault();
        if (selected.entry.readable === false) return;
        if (!expandedRef.current.has(selected.path)) {
          void toggleFolder(selected);
        } else {
          const child = flatRows[currentIndex + 1];
          if (child?.parentPath === selected.path) selectPath(child.path);
        }
        return;
      }
      if (event.key === "ArrowLeft" && !selected.searchResult) {
        event.preventDefault();
        if (selected.entry.isDir && expandedRef.current.has(selected.path)) {
          void toggleFolder(selected);
        } else if (selected.parentPath && indexByPath.has(selected.parentPath)) {
          selectPath(selected.parentPath);
        }
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        handleRowDoubleClick(selected);
        return;
      }
      if (event.key === "F2" && !readOnly && sourceRef.current.rename && !isProtectedPath(selected.path)) {
        event.preventDefault();
        requestRename(selected);
        return;
      }
      if ((event.key === "Delete" || event.key === "Backspace") && !readOnly && sourceRef.current.delete) {
        event.preventDefault();
        requestDelete(selected);
      }
    },
    [flatRows, handleRowDoubleClick, indexByPath, isProtectedPath, readOnly, requestDelete, requestRename, selectPath, toggleFolder, virtualizer],
  );

  const submitDialog = useCallback(
    (name?: string) => {
      if (!dialog) return;
      if (dialog.kind === "new-folder") {
        const parent = currentDirRef.current;
        setDialog(null);
        void createFolderIn(parent, name ?? "");
        return;
      }
      if (dialog.kind === "rename") {
        const node = dialog.node;
        setDialog(null);
        void renameNode(node, name ?? "");
        return;
      }
      const nodes = dialog.nodes;
      setDialog(null);
      void deleteNodes(nodes);
    },
    [createFolderIn, deleteNodes, dialog, renameNode],
  );

  const uploadInput = readOnly ? null : (
    <input
      ref={fileInputRef}
      type="file"
      multiple
      className="hidden"
      data-testid="file-manager-upload-input"
      onChange={(event) => {
        const files = Array.from(event.target.files ?? []);
        event.target.value = "";
        if (files.length > 0) void uploadFilesTo(currentDirRef.current, files);
      }}
    />
  );

  const rootError = cache[""]?.error ?? null;
  const rootLoaded = cache[""]?.loaded ?? false;
  const currentRootLabel = props.rootLabel ?? t("rootLabel");
  const breadcrumbs = useMemo(() => {
    const segments = currentDir ? currentDir.split("/").filter(Boolean) : [];
    const items: { label: string; path: string }[] = [{ label: currentRootLabel, path: "" }];
    let acc = "";
    for (const segment of segments) {
      acc = acc ? `${acc}/${segment}` : segment;
      items.push({ label: segment, path: acc });
    }
    return items;
  }, [currentDir, currentRootLabel]);

  const toolbar = compact ? null : (
    <div
      className="flex h-9 shrink-0 items-center gap-1 px-2"
      data-testid="file-manager-toolbar"
    >
      <span className="min-w-0 flex-1 truncate text-xs font-medium" title={currentRootLabel}>
        {currentRootLabel}
      </span>
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        aria-label={t("search")}
        title={t("search")}
        aria-pressed={searchOpen}
        data-testid="file-manager-search-toggle"
        onClick={() => {
          setSearchOpen((open) => !open);
          setQuery("");
        }}
      >
        <Search className="size-3.5" />
      </Button>
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        aria-label={t("collapseAll")}
        title={t("collapseAll")}
        data-testid="file-manager-collapse-all"
        disabled={expanded.size === 0}
        onClick={() => updateExpanded(() => new Set())}
      >
        <ListCollapse className="size-3.5" />
      </Button>
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        aria-label={t("refresh")}
        title={t("refresh")}
        data-testid="file-manager-refresh"
        disabled={busy}
        onClick={() => void actions.refresh()}
      >
        {busy ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
      </Button>
      {!readOnly && props.source.createFolder && (
        <Button
          type="button"
          size="icon-xs"
          variant="ghost"
          aria-label={t("newFolder")}
          title={t("newFolder")}
          data-testid="file-manager-new-folder"
          disabled={busy}
          onClick={() => openDialogFor({ kind: "new-folder" })}
        >
          <FolderPlus className="size-3.5" />
        </Button>
      )}
      {!readOnly && props.source.uploadFile && (
        <Button
          type="button"
          size="icon-xs"
          variant="ghost"
          aria-label={t("upload")}
          title={t("upload")}
          data-testid="file-manager-upload"
          disabled={busy}
          onClick={() => fileInputRef.current?.click()}
        >
          <Upload className="size-3.5" />
        </Button>
      )}
      {uploadInput}
    </div>
  );

  const searchStrip = !compact && searchOpen ? (
    <div className="flex shrink-0 items-center gap-1 px-2 py-1">
      <div className="relative min-w-0 flex-1">
        <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
        <Input
          ref={searchInputRef}
          autoFocus
          aria-label={t("searchPlaceholder")}
          className="h-7 pl-7 pr-7 text-xs"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              setQuery("");
              setSearchOpen(false);
            }
          }}
        />
        {query && (
          <button
            type="button"
            aria-label={t("clearSearch")}
            className="absolute top-1/2 right-1.5 -translate-y-1/2 rounded-sm p-0.5 text-muted-foreground hover:text-foreground"
            onClick={() => setQuery("")}
          >
            <X className="size-3.5" />
          </button>
        )}
      </div>
    </div>
  ) : null;

  const breadcrumbBar = (
    <div
      className="flex h-7 shrink-0 items-center gap-0.5 overflow-x-auto px-2 text-[11px] text-muted-foreground"
      data-testid="file-manager-breadcrumb"
    >
      {breadcrumbs.map((item, index) => (
        <span key={item.path || "__root"} className="flex shrink-0 items-center gap-0.5">
          {index > 0 && <ChevronRight aria-hidden className="size-3 opacity-60" />}
          <button
            type="button"
            className="max-w-44 truncate rounded px-1 py-0.5 hover:bg-accent hover:text-foreground"
            onClick={() => {
              setQuery("");
              setDir(item.path);
              selectPath(null);
            }}
          >
            {item.label}
          </button>
        </span>
      ))}
    </div>
  );

  const content = (
    <div
      className={cn(
        "flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden text-xs",
        props.className,
      )}
      data-testid="file-manager"
      data-compact={compact ? "true" : undefined}
    >
      {toolbar}
      {compact && uploadInput}
      {searchStrip}
      {(!compact || currentDir !== "") && breadcrumbBar}
      {(props.showFileDetails || query.trim()) && (
        <div className="flex shrink-0 items-center gap-1 px-2 py-1 text-[10px] text-muted-foreground">
          <span className="min-w-0 flex-1 truncate">
            {query.trim() && t("searchResults", { count: flatRows.length })}
          </span>
          {props.showFileDetails && (
            <>
              <span className="w-16 shrink-0 text-right">{t("size")}</span>
              <span className="w-28 shrink-0 text-right sm:w-40">{t("modified")}</span>
            </>
          )}
        </div>
      )}
      <div
        ref={keyboardContainerRef}
        role="tree"
        aria-label={currentRootLabel}
        aria-busy={!ready}
        aria-activedescendant={ready && selectedIndex !== undefined ? `${treeId}-${selectedIndex}` : undefined}
        className="relative flex min-h-0 flex-1 flex-col overflow-hidden outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring"
        tabIndex={0}
        onKeyDown={handleKeyDown}
        onDragOver={(event) => {
          if (readOnly || !props.source.uploadFile) return;
          if (!event.dataTransfer.types.includes("Files")) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = "copy";
          if (dragOverDir === null) setDragOverDir(currentDirRef.current);
        }}
        onDragLeave={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragOverDir(null);
        }}
        onDrop={(event) => {
          if (readOnly || !props.source.uploadFile) return;
          const files = Array.from(event.dataTransfer.files ?? []);
          if (files.length === 0) return;
          event.preventDefault();
          const target = dragOverDir ?? currentDirRef.current;
          setDragOverDir(null);
          void uploadFilesTo(target, files);
        }}
      >
        <div ref={scrollRef} className="min-h-0 flex-1 overflow-auto" data-testid="file-manager-scroll">
          {!ready ? (
            <div className="flex h-full items-center justify-center gap-1.5 text-xs text-muted-foreground">
              <Loader2 aria-hidden className="size-4 animate-spin" />
              <span>{t("loading")}</span>
            </div>
          ) : rootError && !rootLoaded ? (
            <div role="alert" className="flex h-full flex-col items-center justify-center gap-2 p-4 text-center text-xs">
              <CircleAlert className="size-5 text-destructive" />
              <p className="text-destructive">{rootError}</p>
              <p className="text-muted-foreground">{t("error")}</p>
              <Button size="xs" variant="outline" onClick={() => { void loadDir("", { force: true }); }}>
                {t("retry")}
              </Button>
            </div>
          ) : flatRows.length === 0 ? (
            <div className="flex h-full items-center justify-center p-4 text-xs text-muted-foreground">
              {query.trim() ? t("noResults") : t("empty")}
            </div>
          ) : (
            <div className="relative w-full" style={{ height: `${virtualizer.getTotalSize()}px` }}>
              {virtualizer.getVirtualItems().map((virtualRow) => {
                const node = flatRows[virtualRow.index];
                if (!node) return null;
                return (
                  <FileTreeRow
                    key={virtualRow.key}
                    node={node}
                    showFileDetails={props.showFileDetails}
                    decoration={node.entry.isDir ? undefined : props.fileDecorations?.get(node.path)}
                    id={`${treeId}-${virtualRow.index}`}
                    index={virtualRow.index}
                    top={virtualRow.start}
                    isSelected={selectedPath === node.path}
                    isDirExpanded={node.entry.isDir && expanded.has(node.path)}
                    dirState={node.entry.isDir ? cache[node.path] : undefined}
                    writable={!isProtectedPath(node.path)}
                    dropTarget={node.entry.isDir && dragOverDir === node.path}
                    source={props.source}
                    openFilesOnClick={props.openFilesOnClick}
                    onClick={handleRowClick}
                    onOpen={handleRowDoubleClick}
                    onContextSelect={selectForContext}
                    onToggle={handleChevron}
                    onRename={requestRename}
                    onDelete={requestDelete}
                  />
                );
              })}
            </div>
          )}
        </div>
      </div>
      <FileManagerDialog
        dialog={dialog}
        busy={busy}
        currentDir={currentDir}
        rootLabel={currentRootLabel}
        onCancel={() => setDialog(null)}
        onSubmit={submitDialog}
      />
    </div>
  );

  return content;
}
