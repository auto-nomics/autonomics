// Host file/folder picker dialog for Data Lake path inputs, powered by the
// reusable SVAR File Manager component. Paths are listed lazily through the
// gateway's host-directories endpoint (files included only when allowed).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp, Eye, EyeOff, FolderCheck, Home, Loader2 } from "lucide-react";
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
import {
  FileManager,
  type FileManagerActions,
  type FileManagerEntry,
  type FileManagerSource,
} from "@/components/file-manager";
import { fetchHostDirectory } from "@/lib/host-directory";

function normalizeHostPath(path: string): string {
  if (!path || path === "/") return "/";
  return path.replace(/\/+$/, "") || "/";
}

function trimTrailingSlashes(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed === "/" || trimmed === "~") return trimmed;
  return trimmed.replace(/\/+$/, "");
}

function parentOf(path: string): string | null {
  const norm = normalizeHostPath(path);
  if (norm === "/") return null;
  const idx = norm.lastIndexOf("/");
  return idx <= 0 ? "/" : norm.slice(0, idx);
}

function parentCandidate(raw: string): string | null {
  const clean = trimTrailingSlashes(raw);
  if (!clean || clean === "/" || clean === "~") return null;
  const slash = clean.lastIndexOf("/");
  if (slash === -1) return "~";
  if (slash === 0) return "/";
  return clean.slice(0, slash) || "/";
}

function leafName(raw: string): string {
  const clean = trimTrailingSlashes(raw);
  if (!clean || clean === "/" || clean === "~") return "";
  const slash = clean.lastIndexOf("/");
  return slash === -1 ? clean : clean.slice(slash + 1);
}

/** Adapter path form is root-relative without its leading slash (`""` = `/`). */
const toRelHostPath = (abs: string) => normalizeHostPath(abs).replace(/^\/+/, "");
const toAbsHostPath = (rel: string) => {
  const norm = rel.replace(/^\/+/, "");
  return norm ? `/${norm}` : "/";
};

function makeHostSource(
  includeFiles: boolean,
  hidden: boolean,
  onMetadata: (meta: { home?: string; truncated: boolean }) => void,
): FileManagerSource {
  return {
    list: async (path) => {
      const dir = await fetchHostDirectory(toAbsHostPath(path), hidden, includeFiles);
      onMetadata({
        home: dir.home ? normalizeHostPath(dir.home) : undefined,
        truncated: dir.truncated,
      });
      return dir.entries.map((entry) => ({
        path: toRelHostPath(entry.path),
        isDir: entry.is_dir ?? true,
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

export type DataLakePathPickerMode = "any" | "directory";

export function DataLakePathPicker(props: {
  open: boolean;
  /** Where the browser starts (a path or its parent directory). */
  initialPath?: string;
  /** `any` lets files and folders be selected; `directory` lists folders only. */
  mode?: DataLakePathPickerMode;
  onOpenChange: (open: boolean) => void;
  onPick: (path: string) => void;
}) {
  const { t } = useTranslation("datalake");
  const includeFiles = (props.mode ?? "any") !== "directory";
  const [resolved, setResolved] = useState<ResolvedDirectory | null>(null);
  const [ready, setReady] = useState(false);
  const [pendingRel, setPendingRel] = useState<string | null>(null);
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
    setReady(Boolean(actions));
  }, []);

  const handleMetadata = useCallback(
    (meta: { home?: string; truncated: boolean }) => {
      setTruncated(meta.truncated);
      if (meta.home) setHomePath(meta.home);
    },
    [],
  );

  const source = useMemo(
    () => makeHostSource(includeFiles, resolved?.hidden ?? false, handleMetadata),
    [includeFiles, resolved?.hidden, handleMetadata],
  );

  const applyDirectory = useCallback(
    (dir: Awaited<ReturnType<typeof fetchHostDirectory>>, showHidden: boolean) => {
      const canonical = normalizeHostPath(dir.path);
      setHomePath(dir.home ? normalizeHostPath(dir.home) : null);
      setTruncated(dir.truncated);
      setCurrentPath(canonical);
      setTyped(canonical);
      setSelectedPath(null);
      setReady(false);
      setPendingRel(null);
      setResolved({
        key: ++seedKeyRef.current,
        path: toRelHostPath(canonical),
        hidden: showHidden,
      });
    },
    [],
  );

  /** Opens a starting directory; falls back to its parent when a file was typed. */
  const openLocation = useCallback(
    async (rawPath: string | null, showHidden: boolean) => {
      const id = ++requestIdRef.current;
      setResolving(true);
      setError(null);
      setSelectedPath(null);
      setReady(false);
      setPendingRel(null);
      try {
        const initial = rawPath?.trim();
        if (!initial) {
          const dir = await fetchHostDirectory(undefined, showHidden, includeFiles);
          if (id !== requestIdRef.current) return;
          applyDirectory(dir, showHidden);
          return;
        }
        try {
          const dir = await fetchHostDirectory(initial, showHidden, includeFiles);
          if (id !== requestIdRef.current) return;
          applyDirectory(dir, showHidden);
          return;
        } catch (exactError) {
          const leaf = leafName(initial);
          let candidate = parentCandidate(initial);
          while (candidate) {
            try {
              const dir = await fetchHostDirectory(candidate, showHidden, includeFiles);
              if (id !== requestIdRef.current) return;
              const canonicalDir = normalizeHostPath(dir.path);
              const requestedRel = leaf
                ? [toRelHostPath(canonicalDir), leaf].filter(Boolean).join("/")
                : null;
              applyDirectory(dir, showHidden);
              if (requestedRel) setPendingRel(requestedRel);
              return;
            } catch {
              candidate = parentCandidate(candidate);
            }
          }
          try {
            const dir = await fetchHostDirectory(undefined, showHidden, includeFiles);
            if (id !== requestIdRef.current) return;
            applyDirectory(dir, showHidden);
            return;
          } catch {
            if (id !== requestIdRef.current) return;
            setError(exactError instanceof Error ? exactError.message : String(exactError));
          }
        }
      } catch (cause) {
        if (id !== requestIdRef.current) return;
        setError(cause instanceof Error ? cause.message : String(cause));
      } finally {
        if (id === requestIdRef.current) setResolving(false);
      }
    },
    [applyDirectory, includeFiles],
  );

  useEffect(() => {
    if (!props.open) {
      requestIdRef.current++;
      actionsRef.current = null;
      setResolved(null);
      setPendingRel(null);
      setReady(false);
      setError(null);
      setResolving(false);
      return;
    }
    setHidden(false);
    setError(null);
    void openLocation(props.initialPath || null, false);
  }, [props.open, props.initialPath, openLocation]);

  const toggleHidden = () => {
    const next = !hidden;
    setHidden(next);
    void openLocation(currentPath, next);
  };

  const navigateToDirectory = (absPath: string) => {
    const rel = toRelHostPath(absPath);
    if (actionsRef.current) {
      void actionsRef.current.navigateTo(rel);
    } else {
      void openLocation(absPath, hidden);
    }
  };

  const navigateUp = () => {
    const up = parentOf(currentPath);
    if (up) navigateToDirectory(up);
  };

  const effectivePath = selectedPath ?? currentPath;

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent
        className="flex h-[min(44rem,86vh)] w-[min(64rem,94vw)] max-w-none flex-col gap-0 overflow-hidden p-0 sm:max-w-[min(64rem,94vw)]"
        data-testid="datalake-path-picker"
      >
        <DialogHeader className="shrink-0 gap-0.5 border-b bg-background px-4 py-3">
          <DialogTitle className="text-sm font-semibold">
            {includeFiles ? t("picker.titleFile") : t("picker.titleDirectory")}
          </DialogTitle>
          <DialogDescription className="text-xs">
            {includeFiles ? t("picker.descriptionFile") : t("picker.descriptionDirectory")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex shrink-0 items-center gap-1.5 border-b bg-muted/40 px-3 py-1.5">
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("picker.up")}
            title={t("picker.up")}
            disabled={resolving || !parentOf(currentPath)}
            onClick={navigateUp}
          >
            <ArrowUp className="size-3.5" />
          </Button>
          <Input
            aria-label={t("picker.path")}
            className="h-7 min-w-0 flex-1 bg-background font-mono text-xs"
            value={typed}
            disabled={resolving}
            onChange={(event) => setTyped(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                void openLocation(typed, hidden);
              }
            }}
          />
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={t("picker.home")}
            title={t("picker.home")}
            disabled={resolving || !homePath}
            onClick={() => homePath && navigateToDirectory(homePath)}
          >
            <Home className="size-3.5" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={hidden ? t("picker.hideHidden") : t("picker.showHidden")}
            title={hidden ? t("picker.hideHidden") : t("picker.showHidden")}
            aria-pressed={hidden}
            onClick={toggleHidden}
          >
            {hidden ? <EyeOff className="size-3.5" /> : <Eye className="size-3.5" />}
          </Button>
        </div>

        {error && (
          <div
            role="alert"
            className="shrink-0 border-b bg-destructive/10 px-4 py-1.5 text-xs text-destructive"
          >
            {error}
          </div>
        )}

        <div className="relative min-h-0 flex-1 overflow-hidden">
          {resolved ? (
            <FileManager
              key={resolved.key}
              source={source}
              resetKey={resolved.key}
              initialPath={resolved.path}
              requestedPath={ready ? pendingRel : null}
              onRequestedHandled={() => setPendingRel(null)}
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
              onSelect={(entry: FileManagerEntry | null) => {
                setSelectedPath(entry ? toAbsHostPath(entry.path) : null);
              }}
              onOpenFile={(entry) => {
                if (!entry.isDir) {
                  props.onPick(toAbsHostPath(entry.path));
                  props.onOpenChange(false);
                }
              }}
              onReady={handleReady}
            />
          ) : (
            <div className="flex h-full items-center justify-center gap-2 text-xs text-muted-foreground">
              {resolving ? (
                <Loader2 aria-hidden className="size-4 animate-spin" />
              ) : null}
              <span>{t("picker.loading")}</span>
            </div>
          )}
        </div>

        <DialogFooter className="mx-0 mb-0 shrink-0 items-center justify-between gap-2 border-t bg-muted/40 px-4 py-2.5 sm:justify-between">
          <div className="flex min-w-0 flex-1 items-center gap-2 text-xs text-muted-foreground">
            <FolderCheck aria-hidden className="size-4 shrink-0 text-primary" />
            <code
              className="min-w-0 truncate rounded bg-muted px-2 py-0.5 font-mono text-xs text-foreground"
              title={effectivePath}
              data-testid="datalake-path-picker-current"
            >
              {effectivePath}
            </code>
            {!selectedPath && (
              <span className="hidden shrink-0 text-[11px] xl:inline">
                {t("picker.currentDirHint")}
              </span>
            )}
            {truncated && (
              <span className="shrink-0 text-[11px]">{t("picker.truncated")}</span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button variant="ghost" size="sm" onClick={() => props.onOpenChange(false)}>
              {t("dialogs.cancel")}
            </Button>
            <Button
              size="sm"
              data-testid="datalake-path-picker-select"
              disabled={!resolved || resolving || !effectivePath}
              onClick={() => {
                props.onPick(effectivePath);
                props.onOpenChange(false);
              }}
            >
              {includeFiles ? t("picker.select") : t("picker.selectDirectory")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
