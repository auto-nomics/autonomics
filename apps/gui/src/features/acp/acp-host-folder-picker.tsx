// A host folder browser powered by SVAR React File Manager (`@svar-ui/react-filemanager`).
// Directories are fetched lazily through the gateway's read-only host-directories
// endpoint; in the Tauri desktop shell, the native system folder dialog is also
// offered alongside.
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp, Eye, EyeOff, FolderCheck, Home, Laptop, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Filemanager, type IApi, type IEntity } from "@svar-ui/react-filemanager";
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
import { fetchHostDirectory, type HostDirectory, type HostDirectoryEntry } from "./acp-workspace-api";
import { AcpSvarShell, svarFileIcon } from "./acp-svar-filemanager";

const isTauri = () => typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);

function normalizeHostPath(path: string): string {
  if (!path || path === "/") return "/";
  return path.replace(/\/+$/, "") || "/";
}

function parentOf(path: string): string | null {
  const norm = normalizeHostPath(path);
  if (norm === "/") return null;
  const idx = norm.lastIndexOf("/");
  return idx <= 0 ? "/" : norm.slice(0, idx);
}

interface HostEntity extends IEntity {
  readable?: boolean;
}

function entryToEntity(entry: HostDirectoryEntry): HostEntity {
  return {
    id: normalizeHostPath(entry.path),
    type: "folder",
    // Unreadable folders cannot be opened, so do not mark them lazy.
    lazy: entry.readable,
    readable: entry.readable,
  };
}

/** Seeds ancestor folders from `/` down to `dir.path` plus `dir.entries` so
 *  SVAR renders the full breadcrumb trail and tree path immediately. */
function seedTreeForDirectory(dir: HostDirectory): HostEntity[] {
  const target = normalizeHostPath(dir.path);
  const items: HostEntity[] = [];
  const seen = new Set<string>();

  if (target !== "/") {
    const parts = target.split("/").filter(Boolean);
    let acc = "";
    for (let i = 0; i < parts.length; i++) {
      acc += `/${parts[i]}`;
      if (!seen.has(acc)) {
        seen.add(acc);
        items.push({
          id: acc,
          type: "folder",
          open: true,
          // Ancestors above the target haven't had their sibling folders listed yet.
          lazy: i < parts.length - 1,
          readable: true,
        });
      }
    }
  }

  for (const entry of dir.entries) {
    const id = normalizeHostPath(entry.path);
    if (!seen.has(id)) {
      seen.add(id);
      items.push(entryToEntity(entry));
    }
  }

  return items;
}

interface SeedState {
  key: number;
  path: string;
  data: HostEntity[];
  panels: [{ path: string; selected: string[] }, { path: string; selected: string[] }];
}

export function AcpHostFolderPicker(props: {
  open: boolean;
  /** Where the browser starts; the home directory when left out. */
  initialPath?: string;
  onOpenChange: (open: boolean) => void;
  onPick: (path: string) => void;
}) {
  const { t } = useTranslation("acp");
  const [seed, setSeed] = useState<SeedState | null>(null);
  const [currentPath, setCurrentPath] = useState("/");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [homePath, setHomePath] = useState<string | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [typed, setTyped] = useState("");

  const apiRef = useRef<IApi | null>(null);
  const hiddenRef = useRef(hidden);
  hiddenRef.current = hidden;
  const loadedDirsRef = useRef<Set<string>>(new Set());
  const unreadableRef = useRef<Set<string>>(new Set());
  const requestIdRef = useRef(0);
  const seedKeyRef = useRef(0);

  /** Loads a directory from scratch and resets the SVAR tree around it. */
  const openDirectory = useCallback((path: string | null, showHidden: boolean) => {
    const id = ++requestIdRef.current;
    setLoading(true);
    setError(null);
    fetchHostDirectory(path ?? undefined, showHidden)
      .then((dir) => {
        if (id !== requestIdRef.current) return;
        const norm = normalizeHostPath(dir.path);
        const nextUnreadable = new Set<string>();
        for (const entry of dir.entries) {
          if (!entry.readable) nextUnreadable.add(normalizeHostPath(entry.path));
        }
        unreadableRef.current = nextUnreadable;
        loadedDirsRef.current = new Set([norm]);
        setHomePath(dir.home ? normalizeHostPath(dir.home) : null);
        setCurrentPath(norm);
        setSelectedPath(null);
        setTyped(norm);
        setTruncated(dir.truncated);
        setSeed({
          key: ++seedKeyRef.current,
          path: norm,
          data: seedTreeForDirectory(dir),
          panels: [
            { path: norm, selected: [] },
            { path: norm, selected: [] },
          ],
        });
      })
      .catch((cause) => {
        if (id !== requestIdRef.current) return;
        setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (id === requestIdRef.current) setLoading(false);
      });
  }, []);

  /** Lazily loads one folder's children into the active SVAR Filemanager instance. */
  const loadFolderChildren = useCallback(async (folderId: string, api: IApi) => {
    const norm = normalizeHostPath(folderId);
    if (unreadableRef.current.has(norm)) return;
    setLoading(true);
    try {
      const dir = await fetchHostDirectory(norm, hiddenRef.current);
      loadedDirsRef.current.add(norm);
      for (const entry of dir.entries) {
        if (!entry.readable) unreadableRef.current.add(normalizeHostPath(entry.path));
      }
      setTruncated(dir.truncated);
      setError(null);
      api.exec("provide-data", {
        id: norm,
        data: dir.entries.map(entryToEntity),
      });
    } catch (cause) {
      const msg = cause instanceof Error ? cause.message : String(cause);
      setError(msg);
      toast.error(msg);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!props.open) {
      apiRef.current = null;
      return;
    }
    setHidden(false);
    hiddenRef.current = false;
    setError(null);
    openDirectory(props.initialPath ?? null, false);
  }, [props.open, props.initialPath, openDirectory]);

  const toggleHidden = () => {
    const next = !hidden;
    setHidden(next);
    hiddenRef.current = next;
    openDirectory(currentPath, next);
  };

  const loadFolderChildrenRef = useRef(loadFolderChildren);
  loadFolderChildrenRef.current = loadFolderChildren;
  const tRef = useRef(t);
  tRef.current = t;

  const handleInit = useCallback((api: IApi) => {
    apiRef.current = api;

    // Block entering or selecting folders this process cannot read.
    api.intercept("set-path", (ev) => {
      const target = normalizeHostPath(ev.id);
      if (unreadableRef.current.has(target)) {
        toast.error(tRef.current("workspace.unreadable"));
        return false;
      }
      return true;
    });

    api.intercept("open-tree-folder", (ev) => {
      const target = normalizeHostPath(ev.id);
      if (unreadableRef.current.has(target)) {
        toast.error(tRef.current("workspace.unreadable"));
        return false;
      }
      return true;
    });

    api.intercept("select-file", (ev) => {
      if (ev.id && unreadableRef.current.has(normalizeHostPath(ev.id))) {
        return false;
      }
      return true;
    });

    api.on("request-data", (ev) => {
      void loadFolderChildrenRef.current(ev.id, api);
    });

    api.on("open-tree-folder", (ev) => {
      const target = normalizeHostPath(ev.id);
      if (ev.mode && !loadedDirsRef.current.has(target)) {
        void loadFolderChildrenRef.current(target, api);
      }
    });

    api.on("set-path", (ev) => {
      const target = normalizeHostPath(ev.id);
      setCurrentPath(target);
      setTyped(target);
      setSelectedPath(ev.selected?.[0] ? normalizeHostPath(ev.selected[0]) : null);
      if (!loadedDirsRef.current.has(target)) {
        void loadFolderChildrenRef.current(target, api);
      }
    });

    api.on("select-file", () => {
      const state = api.getState();
      const panel =
        state.activePanel !== undefined ? state.panels?.[state.activePanel] : undefined;
      const picked = panel?.selected?.[0] ? normalizeHostPath(panel.selected[0]) : null;
      if (picked && !unreadableRef.current.has(picked)) {
        setSelectedPath(picked);
      } else {
        setSelectedPath(null);
      }
    });
  }, []);

  const navigateUp = () => {
    const up = parentOf(currentPath);
    if (!up) return;
    if (apiRef.current) {
      void apiRef.current.exec("set-path", { id: up });
    } else {
      openDirectory(up, hidden);
    }
  };

  const pickSystem = async () => {
    try {
      const dialog = await import("@tauri-apps/plugin-dialog");
      const picked = await dialog.open({ directory: true, multiple: false, title: t("workspace.pickFolder") });
      if (typeof picked === "string") props.onPick(picked);
    } catch {
      // System dialog unavailable or dismissed; keep the embedded browser open.
    }
  };

  const effectivePath = selectedPath ?? currentPath;

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent
        className="flex h-[min(44rem,86vh)] w-[min(64rem,94vw)] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-[min(64rem,94vw)]"
        data-testid="acp-folder-picker"
      >
        <DialogHeader className="shrink-0 gap-0.5 border-b bg-background px-4 py-3">
          <DialogTitle className="text-sm font-semibold">{t("workspace.pickFolder")}</DialogTitle>
          <DialogDescription className="text-xs">{t("workspace.pickFolderDesc")}</DialogDescription>
        </DialogHeader>

        {/* Address bar & host shortcuts */}
        <div className="flex shrink-0 items-center gap-1.5 border-b bg-muted/40 px-3 py-1.5">
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("workspace.goUp")}
            title={t("workspace.goUp")}
            disabled={loading || !parentOf(currentPath)}
            onClick={navigateUp}
          >
            <ArrowUp className="size-3.5" />
          </Button>
          <Input
            aria-label={t("workspace.rootPath")}
            className="h-7 bg-background pl-2 font-mono text-xs"
            value={typed}
            onChange={(event) => setTyped(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && typed.trim()) {
                openDirectory(typed.trim(), hidden);
              }
            }}
          />
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("workspace.homeDir")}
            title={t("workspace.homeDir")}
            disabled={loading || !homePath}
            onClick={() => homePath && openDirectory(homePath, hidden)}
          >
            <Home className="size-3.5" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={hidden ? t("workspace.hideHidden") : t("workspace.showHidden")}
            title={hidden ? t("workspace.hideHidden") : t("workspace.showHidden")}
            aria-pressed={hidden}
            onClick={toggleHidden}
          >
            {hidden ? <EyeOff className="size-3.5" /> : <Eye className="size-3.5" />}
          </Button>
        </div>

        {error && (
          <div role="alert" className="shrink-0 border-b bg-destructive/10 px-4 py-1.5 text-xs text-destructive">
            {error}
          </div>
        )}

        {/* SVAR React File Manager */}
        <div className="relative min-h-0 flex-1 overflow-hidden">
          {!seed ? (
            <div className="flex h-full items-center justify-center gap-2 text-xs text-muted-foreground">
              <Loader2 aria-hidden className="size-4 animate-spin" />
              <span>{t("workspace.loading")}</span>
            </div>
          ) : (
            <AcpSvarShell rootLabel="/" portalRoot>
              <Filemanager
                key={seed.key}
                data={seed.data}
                panels={seed.panels}
                activePanel={0}
                mode="table"
                readonly
                icons={svarFileIcon}
                menuOptions={(mode) => (mode === "add" ? [] : false)}
                init={handleInit}
              />
            </AcpSvarShell>
          )}
        </div>

        <DialogFooter className="mx-0 mb-0 shrink-0 items-center justify-between gap-2 border-t bg-muted/40 px-4 py-2.5 sm:justify-between">
          <div className="flex min-w-0 flex-1 items-center gap-2 text-xs text-muted-foreground">
            <FolderCheck aria-hidden className="size-4 shrink-0 text-primary" />
            <code
              className="min-w-0 truncate rounded bg-muted px-2 py-0.5 font-mono text-xs text-foreground"
              title={effectivePath}
              data-testid="acp-folder-picker-current"
            >
              {effectivePath}
            </code>
            {truncated && <span className="shrink-0 text-[11px]">{t("workspace.truncated")}</span>}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {isTauri() && (
              <Button variant="outline" size="sm" onClick={() => void pickSystem()}>
                <Laptop className="size-3.5" />
                {t("workspace.systemDialog")}
              </Button>
            )}
            <Button variant="ghost" size="sm" onClick={() => props.onOpenChange(false)}>
              {t("workspace.cancel")}
            </Button>
            <Button
              size="sm"
              data-testid="acp-folder-picker-select"
              disabled={!seed || !effectivePath}
              onClick={() => props.onPick(effectivePath)}
            >
              {t("workspace.selectFolder")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
