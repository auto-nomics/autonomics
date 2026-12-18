// A host folder browser powered by the reusable SVAR File Manager component.
// Directories are fetched lazily through the gateway's read-only host-directories
// endpoint; in the Tauri desktop shell, the native system folder dialog is also
// offered alongside.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp, Eye, EyeOff, FolderCheck, Home, Laptop, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  FileManager,
  type FileManagerActions,
  type FileManagerSource,
} from "@/components/file-manager";
import { fetchHostDirectory } from "@/lib/host-directory";
import { AcpHostPathInput } from "./acp-host-path-input";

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

/** Adapter path form is root-relative without its leading slash (`""` = `/`). */
const toRelHostPath = (abs: string) => normalizeHostPath(abs).replace(/^\/+/, "");
const toAbsHostPath = (rel: string) => {
  const norm = rel.replace(/^\/+/, "");
  return norm ? `/${norm}` : "/";
};

function makeHostSource(
  hidden: boolean,
  onMetadata: (meta: { home?: string; truncated: boolean }) => void,
): FileManagerSource {
  return {
    list: async (path) => {
      const dir = await fetchHostDirectory(toAbsHostPath(path), hidden);
      onMetadata({
        home: dir.home ? normalizeHostPath(dir.home) : undefined,
        truncated: dir.truncated,
      });
      return dir.entries.map((entry) => ({
        path: toRelHostPath(entry.path),
        isDir: true,
        readable: entry.readable,
      }));
    },
  };
}

interface ResolvedDirectory {
  key: number;
  path: string;
  hidden: boolean;
}

export function AcpHostFolderPicker(props: {
  open: boolean;
  /** Where the browser starts; the home directory when left out. */
  initialPath?: string;
  onOpenChange: (open: boolean) => void;
  onPick: (path: string) => void;
}) {
  const { t } = useTranslation("acp");
  const [resolved, setResolved] = useState<ResolvedDirectory | null>(null);
  const [currentPath, setCurrentPath] = useState("/");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [homePath, setHomePath] = useState<string | null>(null);
  const [truncated, setTruncated] = useState(false);
  const [resolving, setResolving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const [typed, setTyped] = useState("");

  const actionsRef = useRef<FileManagerActions | null>(null);
  const requestIdRef = useRef(0);
  const seedKeyRef = useRef(0);

  const handleReady = useCallback((actions: FileManagerActions | null) => {
    actionsRef.current = actions;
  }, []);

  const handleMetadata = useCallback((meta: { home?: string; truncated: boolean }) => {
    setTruncated(meta.truncated);
    if (meta.home) setHomePath(meta.home);
  }, []);

  const source = useMemo(
    () => makeHostSource(resolved?.hidden ?? false, handleMetadata),
    [resolved?.hidden, handleMetadata],
  );

  /** Resolves a starting directory, then resets the file manager at that path. */
  const openDirectory = useCallback((path: string | null, showHidden: boolean) => {
    const id = ++requestIdRef.current;
    setResolving(true);
    setError(null);
    setSelectedPath(null);
    fetchHostDirectory(path ?? undefined, showHidden)
      .then((dir) => {
        if (id !== requestIdRef.current) return;
        const norm = normalizeHostPath(dir.path);
        setHomePath(dir.home ? normalizeHostPath(dir.home) : null);
        setTruncated(dir.truncated);
        setCurrentPath(norm);
        setTyped(norm);
        setSelectedPath(null);
        setResolved({ key: ++seedKeyRef.current, path: toRelHostPath(norm), hidden: showHidden });
      })
      .catch((cause) => {
        if (id !== requestIdRef.current) return;
        setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (id === requestIdRef.current) setResolving(false);
      });
  }, []);

  useEffect(() => {
    if (!props.open) {
      requestIdRef.current++;
      actionsRef.current = null;
      setResolved(null);
      setError(null);
      setResolving(false);
      return;
    }
    setHidden(false);
    setError(null);
    openDirectory(props.initialPath ?? null, false);
  }, [props.open, props.initialPath, openDirectory]);

  const toggleHidden = () => {
    const next = !hidden;
    setHidden(next);
    openDirectory(currentPath, next);
  };

  const navigateToDirectory = (absPath: string) => {
    const rel = toRelHostPath(absPath);
    if (actionsRef.current) {
      void actionsRef.current.navigateTo(rel);
    } else {
      openDirectory(absPath, hidden);
    }
  };

  const navigateUp = () => {
    const up = parentOf(currentPath);
    if (!up) return;
    navigateToDirectory(up);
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
            disabled={resolving || !parentOf(currentPath)}
            onClick={navigateUp}
          >
            <ArrowUp className="size-3.5" />
          </Button>
          <AcpHostPathInput
            ariaLabel={t("workspace.rootPath")}
            inputClassName="h-7 bg-background pl-2"
            value={typed}
            showHidden={hidden}
            onChange={setTyped}
            onSelectPath={(path) => openDirectory(path, hidden)}
            onSubmit={(path) => openDirectory(path, hidden)}
            testId="acp-folder-picker-path"
          />
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("workspace.homeDir")}
            title={t("workspace.homeDir")}
            disabled={resolving || !homePath}
            onClick={() => homePath && navigateToDirectory(homePath)}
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

        {/* Reusable SVAR File Manager */}
        <div className="relative min-h-0 flex-1 overflow-hidden">
          {resolved ? (
            <FileManager
              source={source}
              resetKey={resolved.key}
              initialPath={resolved.path}
              readOnly
              preview
              rootLabel="/"
              portalRoot
              onDirectoryChange={(rel) => {
                const abs = toAbsHostPath(rel);
                setCurrentPath(abs);
                setTyped(abs);
                setSelectedPath(null);
              }}
              onSelect={(entry) => {
                setSelectedPath(entry ? toAbsHostPath(entry.path) : null);
              }}
              onReady={handleReady}
            />
          ) : (
            <div className="flex h-full items-center justify-center gap-2 text-xs text-muted-foreground">
              <Loader2 aria-hidden className="size-4 animate-spin" />
              <span>{t("workspace.loading")}</span>
            </div>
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
              disabled={!resolved || resolving || !effectivePath}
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
