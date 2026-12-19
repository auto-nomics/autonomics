import { useTranslation } from "react-i18next";
import { DropdownMenu, DropdownMenuTrigger, DropdownMenuContent, DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  Ellipsis,
  BookOpen,
  ChevronRight,
  Code2,
  Download,
  FilePlus2,
  FileText,
  History,
  ListTree,
  Loader2,
  PanelLeft,
  Play,
  Plus,
  Save,
  Upload,
  Image,
  Trash2,
  X,
} from "lucide-react";
import { useTabSidebarToggle } from "@/app/workbench/editor-tab-api";
import { Button } from "@/components/ui/button";
import { ContainerSidebarLayout } from "@/components/ui/container-sidebar";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent } from "@/components/ui/sheet";
import { useIsMobile } from "@/hooks/use-mobile";
import {
  gatewayRequest,
  fetchManuscriptArtifact,
  GatewayHttpError,
  saveBinaryFile,
  probeGateway,
} from "@/gateway";
import type { BibArticle } from "@/types";
import { SourceEditor, SourceDiff } from "./source-editor";
import { PdfPreview, type LiveState, type PdfSync } from "./pdf-preview";
import {
  draftStorageKey,
  getDraft,
  readDrafts,
  writeDrafts,
  type Draft,
} from "./draft-recovery";
import {
  projectPath,
  type Project,
  type Detail,
  type Revision,
  type SourceFile,
  type GitCommit,
  type GitCommitDetail,
} from "./types";
import "./manuscripts.css";
type Build = {
  main_file: string;
  id: string;
  status: string;
  log: string;
  diagnostics: Array<{
    severity: string;
    message: string;
    file?: string;
    line?: number;
  }>;
  source_revisions: Record<string, number>;
  /** The build carries a source-to-PDF map. */
  synctex?: boolean;
  /** A live preview compiled unsaved text; it was not stored on the server. */
  draft?: boolean;
  synctex_base64?: string | null;
  pdf_base64?: string | null;
};
type Panel = "history" | "library" | "log" | null;
const fromBase64 = (text: string | null | undefined) =>
  text ? Uint8Array.from(atob(text), (character) => character.charCodeAt(0)) : null;
const LIVE_KEY = "manuscripts.livePreview";
const message = (error: unknown) =>
  error instanceof Error ? error.message : String(error);
export function ManuscriptsWorkspace({
  active = true,
  initialArticleIds = [],
}: {
  active?: boolean;
  initialArticleIds?: string[];
}) {
  const { t } = useTranslation("bibliography");
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const isMobile = useIsMobile();
  const [mobilePane, setMobilePane] = useState<"editor" | "preview">("editor");
  const [projects, setProjects] = useState<Project[]>([]),
    [detail, setDetail] = useState<Detail | null>(null),
    [path, setPath] = useState(""),
    [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [title, setTitle] = useState(""),
    [newFile, setNewFile] = useState(""),
    [showNewFile, setShowNewFile] = useState(false),
    [loading, setLoading] = useState(true),
    [busy, setBusy] = useState(""),
    [error, setError] = useState(""),
    [conflict, setConflict] = useState<SourceFile | null>(null);
  const [panel, setPanel] = useState<Panel>(null),
    [navigation, setNavigation] = useState<{ line: number; id: number }>(),
    [insertion, setInsertion] = useState<{ text: string; id: number }>();
  const [commits, setCommits] = useState<GitCommit[] | null>(null),
    [openCommit, setOpenCommit] = useState<string | null>(null),
    [commitDetail, setCommitDetail] = useState<GitCommitDetail | null>(null),
    [history, setHistory] = useState<Revision[]>([]),
    [query, setQuery] = useState(""),
    [articles, setArticles] = useState<BibArticle[]>([]),
    [build, setBuild] = useState<Build | null>(null),
    [preview, setPreview] = useState<{
      pdf: Uint8Array | null;
      synctex: Uint8Array | null;
    } | null>(null),
    [cursor, setCursor] = useState<PdfSync | null>(null),
    [live, setLive] = useState(() => localStorage.getItem(LIVE_KEY) !== "0"),
    [liveState, setLiveState] = useState<LiveState>("idle");
  const liveRun = useRef({ timer: 0, key: "", inFlight: false, queued: false });
  useTabSidebarToggle(() => setSidebarOpen((open) => !open), active && Boolean(detail));
  const [recoveryKey, setRecoveryKey] = useState("");
  const [recoveryError, setRecoveryError] = useState("");
  const [recovered, setRecovered] = useState(false);
  const uploadInput = useRef<HTMLInputElement>(null);
  const mutation = useRef({ epoch: 0, busy: false });
  const refreshRequest = useRef(0);
  const [agentChange, setAgentChange] = useState<{ projectId: string } | null>(null);
  const state = useRef({ detail, drafts, path });
  state.current = { detail, drafts, path };
  const file = detail?.files.find((file) => file.path === path),
    draft = getDraft(drafts, path),
    value =
      draft && draft.content !== draft.base.content
        ? draft.content
        : (file?.content ?? "");
  const dirty = Object.values(drafts).some(
    (draft) => draft.content !== draft.base.content,
  );
  const dirtyPath = (target: string) =>
    Boolean(
      getDraft(drafts, target) &&
      getDraft(drafts, target)!.content !==
        getDraft(drafts, target)!.base.content,
    );
  const run = async (label: string, action: () => Promise<void>) => {
    if (mutation.current.busy) return;
    mutation.current.busy = true;
    mutation.current.epoch++;
    setBusy(label);
    setError("");
    try {
      await action();
    } catch (error) {
      setError(message(error));
    } finally {
      mutation.current.busy = false;
      setBusy("");
    }
  };
  const refresh = useCallback(async (id: string) => {
    const epoch = mutation.current.epoch;
    const request = ++refreshRequest.current;
    const next: Detail = await gatewayRequest("GET", projectPath(id));
    if (
      state.current.detail?.project.id !== id ||
      epoch !== mutation.current.epoch ||
      request !== refreshRequest.current
    )
      return;
    // Retain locally edited files even if another collaborator deleted them.
    for (const draft of Object.values(state.current.drafts)) {
      if (
        draft.content !== draft.base.content &&
        !next.files.some((file) => file.path === draft.base.path)
      )
        next.files.push(draft.base);
    }
    setDetail(next);
  }, []);
  useEffect(() => {
    if (!active) return;
    let live = true;
    setLoading(true);
    gatewayRequest("GET", "/bib/manuscripts")
      .then((result) => {
        if (live) setProjects(result);
      })
      .catch((error) => {
        if (live) setError(message(error));
      })
      .finally(() => {
        if (live) setLoading(false);
      });
    return () => {
      live = false;
    };
  }, [active]);
  useEffect(() => {
    if (!recoveryKey || !detail) return;
    try {
      writeDrafts(recoveryKey, drafts);
      setRecoveryError("");
    } catch (error) {
      setRecoveryError(
        t("manuscripts.workspace.recovery.backupFailed", {
          message: message(error),
        }),
      );
    }
  }, [recoveryKey, drafts, detail?.project.id]);
  useEffect(() => {
    if (!dirty) return;
    const protect = (event: BeforeUnloadEvent) => {
      event.preventDefault();
    };
    window.addEventListener("beforeunload", protect);
    return () => window.removeEventListener("beforeunload", protect);
  }, [dirty]);
  useEffect(() => {
    if (!detail || !active) return;
    const id = detail.project.id;
    const timer = setInterval(() => {
      if (!mutation.current.busy) void refresh(id).catch(() => {});
    }, 10000);
    return () => clearInterval(timer);
  }, [detail?.project.id, active, refresh]);
  useEffect(() => {
    const onChange = (event: Event) => {
      const projectId = (event as CustomEvent<string>).detail;
      if (projectId === state.current.detail?.project.id) {
        setAgentChange({ projectId });
      }
    };
    window.addEventListener("autonomics:manuscript-changed", onChange);
    return () => window.removeEventListener("autonomics:manuscript-changed", onChange);
  }, []);
  useEffect(() => {
    if (!agentChange || agentChange.projectId !== detail?.project.id || busy) return;
    let current = true;
    void refresh(agentChange.projectId)
      .catch(() => {
        // The periodic refresh can recover after a transient connection error.
      })
      .finally(() => {
        if (current && !mutation.current.busy) {
          setAgentChange((pending) => pending === agentChange ? null : pending);
        }
      });
    return () => {
      current = false;
    };
  }, [agentChange, detail?.project.id, busy, refresh]);

  useEffect(() => {
    if (panel !== "history" || !detail) return;
    let live = true;
    gatewayRequest(
      "GET",
      `${projectPath(detail.project.id)}/history?path=${encodeURIComponent(path)}`,
    )
      .then((result) => {
        if (live) setHistory(result);
      })
      .catch((error) => {
        if (live) setError(message(error));
      });
    return () => {
      live = false;
    };
  }, [panel, path, detail?.project.id, file?.revision]);
  useEffect(() => {
    if (panel !== "library") return;
    let live = true;
    const timer = setTimeout(() => {
      gatewayRequest(
        "GET",
        `/bib/articles?query=${encodeURIComponent(query)}&limit=50&offset=0`,
      )
        .then((result) => {
          if (live) setArticles(result.articles ?? []);
        })
        .catch((error) => {
          if (live) setError(message(error));
        });
    }, 200);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [panel, query]);
  const open = async (project: Project) => {
    const next: Detail = await gatewayRequest("GET", projectPath(project.id));
    let restored: Record<string, Draft> = {};
    let key = "";
    try {
      const gateway = await probeGateway();
      key = draftStorageKey(
        gateway.addr,
        next.project.id,
        next.project.created_at,
      );
      restored = readDrafts(key);
    } catch (error) {
      key = ""; // Preserve unreadable recovery data for manual recovery.
      setRecoveryError(
        t("manuscripts.workspace.recovery.readFailed", {
          message: message(error),
        }),
      );
    }
    for (const draft of Object.values(restored)) {
      if (!next.files.some((file) => file.path === draft.base.path))
        next.files.push(draft.base);
    }
    setRecoveryKey(key);
    setRecovered(Object.keys(restored).length > 0);
    setDetail(next);
    setPath(Object.keys(restored)[0] ?? next.project.main_file);
    setCursor(null);
    setDrafts(restored);
    setConflict(null);
    setPreview(null);
    setBuild(null);
    setPanel(null);
    liveRun.current.key = "";
    try {
      const latest: Build = await gatewayRequest(
        "GET",
        `${projectPath(project.id)}/builds/latest`,
      );
      setBuild(latest);
      if (latest.status === "succeeded") {
        const pdf = await fetchManuscriptArtifact(project.id, latest.id, "pdf");
        setPreview({ pdf, synctex: fromBase64(latest.synctex_base64) });
      }
    } catch {
      /* A project may have no build yet. */
    }
  };
  const saveFile = async (target: string): Promise<boolean> => {
    const snapshot = state.current;
    const pending = getDraft(snapshot.drafts, target);
    if (
      !snapshot.detail ||
      !pending ||
      pending.content === pending.base.content
    )
      return true;
    const id = snapshot.detail.project.id;
    try {
      const saved: SourceFile = await gatewayRequest(
        "PUT",
        `${projectPath(id)}/files`,
        {
          path: target,
          content: pending.content,
          expected_revision: pending.base.revision,
        },
      );
      if (state.current.detail?.project.id !== id) return false;
      setDetail((current) =>
        current
          ? {
              ...current,
              files: current.files.map((file) =>
                file.path === target ? saved : file,
              ),
            }
          : current,
      );
      setDrafts((current) => {
        const latest = getDraft(current, target);
        if (!latest) return current;
        const next = { ...current };
        if (latest.content === saved.content) delete next[target];
        else next[target] = { content: latest.content, base: saved };
        return next;
      });
      return true;
    } catch (error) {
      if (
        (error instanceof GatewayHttpError && error.status === 409) ||
        message(error).includes("409") ||
        message(error).toLowerCase().includes("conflict")
      ) {
        const remote: Detail = await gatewayRequest("GET", projectPath(id));
        setConflict(
          remote.files.find((file) => file.path === target) ?? {
            ...pending.base,
            content: "",
            revision: 0,
          },
        );
        setError(t("manuscripts.workspace.recovery.conflictError"));
      } else setError(message(error));
      return false;
    }
  };
  const save = () =>
    void run(t("manuscripts.workspace.busy.saving"), async () => {
      await saveFile(path);
    });
  const compile = () =>
    void run(t("manuscripts.workspace.busy.compiling"), async () => {
      for (const target of Object.keys(state.current.drafts)) {
        if (!(await saveFile(target))) return;
      }
      const id = state.current.detail!.project.id;
      const result: Build = await gatewayRequest(
        "POST",
        `${projectPath(id)}/compile`,
        {},
      );
      setBuild(result);
      if (result.status === "succeeded") {
        const pdf = await fetchManuscriptArtifact(id, result.id, "pdf");
        setPreview({ pdf, synctex: fromBase64(result.synctex_base64) });
      } else setPanel("log");
    });
  // Live preview: compile the unsaved text once typing pauses. Drafts are not
  // stored, so a preview never replaces the project's own build; a draft that
  // fails to compile keeps the last good PDF and only flags the error.
  const draftKey = JSON.stringify(
    Object.values(drafts)
      .filter((item) => item.content !== item.base.content)
      .map((item) => [item.base.path, item.content]),
  );
  useEffect(() => {
    const run = liveRun.current;
    window.clearTimeout(run.timer);
    if (!live || !active || !detail) return;
    if (!draftKey || draftKey === run.key) return;
    run.timer = window.setTimeout(() => void runLivePreview(), 1200);
    return () => window.clearTimeout(run.timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draftKey, live, active, detail?.project.id]);
  const runLivePreview = async () => {
    const run = liveRun.current;
    if (run.inFlight) {
      run.queued = true;
      return;
    }
    const id = state.current.detail?.project.id;
    if (!id || draftKey === run.key || draftKey === "[]") return;
    run.key = draftKey;
    run.inFlight = true;
    setLiveState("running");
    try {
      const result: Build = await gatewayRequest(
        "POST",
        `${projectPath(id)}/compile`,
        { draft: Object.fromEntries(JSON.parse(draftKey)) },
      );
      if (state.current.detail?.project.id !== id) return;
      setBuild(result);
      if (result.status === "succeeded" && result.pdf_base64) {
        setPreview({
          pdf: fromBase64(result.pdf_base64),
          synctex: fromBase64(result.synctex_base64),
        });
        setLiveState("idle");
      } else setLiveState("failed");
    } catch (error) {
      if (error instanceof GatewayHttpError && error.status === 429) {
        // Both compile slots are taken: the same text is still worth a preview.
        run.key = "";
        run.timer = window.setTimeout(() => void runLivePreview(), 2000);
      } else {
        setLiveState("failed");
      }
    } finally {
      run.inFlight = false;
      if (run.queued) {
        run.queued = false;
        run.timer = window.setTimeout(() => void runLivePreview(), 0);
      }
    }
  };
  useEffect(() => {
    if (live && draftKey === "[]") setLiveState("idle");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draftKey, live]);
  const toggleLive = () => {
    const next = !live;
    setLive(next);
    localStorage.setItem(LIVE_KEY, next ? "1" : "0");
    setLiveState(next ? "idle" : "off");
  };
  // Project history: the commits are loaded when the panel opens, a commit's
  // changes when it is expanded.
  useEffect(() => {
    if (panel !== "history" || !detail || detail.git === false) return;
    const id = detail.project.id;
    let alive = true;
    void gatewayRequest("GET", `${projectPath(id)}/history/git`)
      .then((result: GitCommit[]) => {
        if (alive && state.current.detail?.project.id === id) setCommits(result);
      })
      .catch(() => {
        if (alive) setCommits([]);
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [panel, detail?.project.id, detail?.git, detail?.snapshot]);
  useEffect(() => {
    if (!openCommit || !detail) return;
    let alive = true;
    void gatewayRequest(
      "GET",
      `${projectPath(detail.project.id)}/history/git/${openCommit}`,
    )
      .then((result: GitCommitDetail) => {
        if (alive) setCommitDetail(result);
      })
      .catch(() => {
        if (alive) setCommitDetail(null);
      });
    return () => {
      alive = false;
    };
  }, [openCommit, detail?.project.id]);
  const update = (content: string) => {
    if (!file) return;
    setDrafts((current) => {
      const base = getDraft(current, path)?.base ?? file;
      const next = { ...current };
      if (content === base.content) delete next[path];
      else next[path] = { content, base };
      return next;
    });
  };
  if (!detail)
    return (
      <div className="manuscripts-home">
        <form
          className="manuscript-create"
          onSubmit={(event) => {
            event.preventDefault();
            if (title.trim())
              void run(t("manuscripts.workspace.busy.creating"), async () => {
                const project: Project = await gatewayRequest(
                  "POST",
                  "/bib/manuscripts",
                  { title: title.trim(), article_ids: initialArticleIds },
                );
                setProjects((current) => [project, ...current]);
                await open(project);
              });
          }}
        >
          <Input
            aria-label={t("manuscripts.workspace.home.titleAria")}
            placeholder={t("manuscripts.workspace.home.titlePlaceholder")}
            value={title}
            onChange={(event) => setTitle(event.target.value)}
          />
          <Button type="submit" disabled={!title.trim() || !!busy}>
            <Plus />
            {t("manuscripts.workspace.home.createButton")}
          </Button>
        </form>
        {error && (
          <p role="alert" className="manuscript-error">
            {error}
          </p>
        )}
        <div className="manuscript-list-heading">
          <span>{t("manuscripts.workspace.home.myManuscripts")}</span>
          <span>{t("manuscripts.workspace.home.projectCount", { n: projects.length })}</span>
        </div>
        {loading ? (
          <p className="manuscript-muted">{t("manuscripts.workspace.home.loading")}</p>
        ) : projects.length ? (
          <div className="manuscript-projects">
            {projects.map((project) => (
              <button
                key={project.id}
                className="manuscript-project"
                onClick={() => void run(t("manuscripts.workspace.busy.opening"), () => open(project))}
                disabled={!!busy}
              >
                <FileText size={24} strokeWidth={1.4} />
                <div>
                  <strong>{project.title}</strong>
                  <small>
                    {project.main_file} ·{" "}
                    {t("manuscripts.workspace.home.referenceCount", {
                      n: project.cited_count ?? 0,
                    })}
                  </small>
                </div>
                <ChevronRight size={16} />
              </button>
            ))}
          </div>
        ) : (
          <div className="manuscript-home-empty">
            <Code2 size={32} strokeWidth={1} />
            <h2>{t("manuscripts.workspace.home.emptyTitle")}</h2>
            <p>{t("manuscripts.workspace.home.emptyBody")}</p>
          </div>
        )}
      </div>
    );
  const outline = [
    ...value.matchAll(
      /\\(part|chapter|section|subsection|subsubsection)\*?\{([^}]+)\}/g,
    ),
  ].map((match) => ({
    title: match[2],
    depth: match[1].startsWith("sub") ? 1 : 0,
    line: value.slice(0, match.index).split("\n").length,
  }));
  const toggle = (next: Panel) => {
    setPanel(panel === next ? null : next);
    if (isMobile) setSidebarOpen(false);
  };
  return (
    <div className="manuscript-workspace">
      {recoveryError && (
        <div role="alert" className="manuscript-error">
          {recoveryError}
        </div>
      )}
      {recovered && dirty && (
        <div className="manuscript-recovered" role="status">
          {t("manuscripts.workspace.recovery.restoredBanner")}
        </div>
      )}
      {error && (
        <div role="alert" className="manuscript-error">
          {error}
          <button aria-label={t("manuscripts.workspace.editorPane.dismissErrorAria")} onClick={() => setError("")}>
            <X size={14} />
          </button>
        </div>
      )}
      {conflict && (
        <div className="manuscript-conflict">
          <strong>{t("manuscripts.workspace.recovery.conflictTitle", { path: conflict.path })}</strong>
          <p>{t("manuscripts.workspace.recovery.conflictBody")}</p>
          <SourceDiff
            original={conflict.content}
            proposed={getDraft(drafts, conflict.path)?.content ?? ""}
          />
          <Button
            size="sm"
            onClick={() => {
              setDrafts((current) => ({
                ...current,
                [conflict.path]: {
                  content:
                    getDraft(current, conflict.path)?.content ??
                    conflict.content,
                  base: conflict,
                },
              }));
              setDetail((current) =>
                current
                  ? {
                      ...current,
                      files: current.files.map((file) =>
                        file.path === conflict.path ? conflict : file,
                      ),
                    }
                  : current,
              );
              setConflict(null);
              setError("");
            }}
          >
            {t("manuscripts.workspace.recovery.conflictResolve")}
          </Button>
        </div>
      )}
      <ContainerSidebarLayout
        open={sidebarOpen}
        onOpenChange={setSidebarOpen}
        sidebarLabel={t("manuscripts.workspace.files.heading")}
        storageKey="autonomics.manuscripts.sidebar.width"
        defaultWidth={220}
        drawerBreakpoint={900}
        sidebar={
          <div className="manuscript-files">
            <div className="manuscript-pane-heading">
              <span>{t("manuscripts.workspace.files.heading")}</span>
              <div className="manuscript-inline">
                <Button
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("manuscripts.workspace.files.uploadAria")}
                  title={t("manuscripts.workspace.files.uploadTitle")}
                  disabled={!!busy}
                  onClick={() => uploadInput.current?.click()}
                >
                  <Upload />
                </Button>
                <input
                  hidden
                  ref={uploadInput}
                  type="file"
                  accept="image/png,image/jpeg,application/pdf"
                  onChange={(event) => {
                    const upload = event.target.files?.[0];
                    event.target.value = "";
                    if (!upload) return;
                    void run(t("manuscripts.workspace.busy.uploadingAsset"), async () => {
                      if (upload.size > 16 * 1024 * 1024)
                        throw new Error(t("manuscripts.workspace.files.assetTooLarge"));
                      const bytes = new Uint8Array(await upload.arrayBuffer());
                      let binary = "";
                      for (let offset = 0; offset < bytes.length; offset += 8192)
                        binary += String.fromCharCode(
                          ...bytes.subarray(offset, offset + 8192),
                        );
                      const assetPath = `figures/${upload.name}`;
                      const existing = detail.assets?.find(
                        (asset) => asset.path === assetPath,
                      );
                      if (existing)
                        throw new Error(t("manuscripts.workspace.files.assetExists"));
                      await gatewayRequest(
                        "PUT",
                        `${projectPath(detail.project.id)}/assets`,
                        {
                          path: assetPath,
                          data_base64: btoa(binary),
                          expected_revision: 0,
                        },
                      );
                      await refresh(detail.project.id);
                    });
                  }}
                />
                <Button
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("manuscripts.workspace.files.newFileAria")}
                  title={t("manuscripts.workspace.files.newFileTitle")}
                  onClick={() => setShowNewFile(!showNewFile)}
                >
                  <FilePlus2 />
                </Button>
              </div>
            </div>
            {showNewFile && (
              <form
                className="manuscript-new-file"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (newFile.trim())
                    void run(t("manuscripts.workspace.busy.creatingFile"), async () => {
                      const created: SourceFile = await gatewayRequest(
                        "PUT",
                        `${projectPath(detail.project.id)}/files`,
                        {
                          path: newFile.trim(),
                          content: "",
                          expected_revision: 0,
                        },
                      );
                      setDetail((current) =>
                        current
                          ? { ...current, files: [...current.files, created] }
                          : current,
                      );
                      setPath(created.path);
                      setNewFile("");
                      setShowNewFile(false);
                    });
                }}
              >
                <Input
                  aria-label={t("manuscripts.workspace.files.newFileAria")}
                  value={newFile}
                  onChange={(event) => setNewFile(event.target.value)}
                  placeholder="sections/methods.tex"
                />
                <Button type="submit" size="xs" disabled={!!busy}>
                  {t("manuscripts.workspace.files.createButton")}
                </Button>
              </form>
            )}
            <nav aria-label={t("manuscripts.workspace.files.filesNavAria")}>
              {detail.files.map((source) => (
                <button
                  key={source.path}
                  className={path === source.path ? "is-selected" : ""}
                  onClick={() => {
                    setPath(source.path);
                    if (isMobile) {
                      setSidebarOpen(false);
                      setMobilePane("editor");
                    }
                  }}
                >
                  <FileText size={14} />
                  <span>{source.path}</span>
                  {dirtyPath(source.path) && (
                    <span className="manuscript-dirty-mark">●</span>
                  )}
                </button>
              ))}
            </nav>
            {detail.assets?.map((asset) => (
              <div className="manuscript-asset" key={asset.path}>
                <button
                  title={t("manuscripts.workspace.files.insertAssetTitle")}
                  onClick={() =>
                    setInsertion({
                      text: `\\includegraphics{${asset.path}}`,
                      id: Date.now(),
                    })
                  }
                >
                  <Image size={14} />
                  <span>{asset.path}</span>
                </button>
                <Button
                  size="icon-xs"
                  variant="ghost"
                  aria-label={t("manuscripts.workspace.files.deleteAssetAria", { path: asset.path })}
                  disabled={!!busy}
                  onClick={() =>
                    void run(t("manuscripts.workspace.busy.deletingAsset"), async () => {
                      await gatewayRequest(
                        "DELETE",
                        `${projectPath(detail.project.id)}/assets`,
                        { path: asset.path, expected_revision: asset.revision },
                      );
                      await refresh(detail.project.id);
                    })
                  }
                >
                  <Trash2 />
                </Button>
              </div>
            ))}
            <div className="manuscript-outline">
              <div className="manuscript-pane-heading">
                <span>
                  <ListTree size={14} />
                  {t("manuscripts.workspace.files.outline")}
                </span>
              </div>
              {outline.length ? (
                outline.map((item, index) => (
                  <button
                    key={index}
                    style={{ paddingLeft: 14 + item.depth * 12 }}
                    onClick={() =>
                      setNavigation({ line: item.line, id: Date.now() })
                    }
                  >
                    {item.title}
                  </button>
                ))
              ) : (
                <p>{t("manuscripts.workspace.files.outlineEmpty")}</p>
              )}
            </div>
            <button
              className="manuscript-library-button"
              onClick={() => toggle("library")}
            >
              <BookOpen size={15} />
              {t("manuscripts.workspace.files.libraryButton")}<span>{detail.cited_count ?? 0}</span>
            </button>
          </div>
        }
      >
      <div className="manuscript-main">
        <section className="manuscript-source">
          <div className="manuscript-pane-heading">
            <div className="manuscript-inline min-w-0">
        <Button
          variant={sidebarOpen ? "secondary" : "ghost"}
          size="icon-sm"
          aria-label={t("manuscripts.workspace.files.heading")}
          aria-pressed={sidebarOpen}
          onClick={() => setSidebarOpen((open) => !open)}
        >
          <PanelLeft />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("manuscripts.workspace.editorPane.backAria")}
          disabled={!!busy}
          onClick={() => {
            if (dirty) {
              setError(t("manuscripts.workspace.recovery.backDirtyError"));
              return;
            }
            setDetail(null);
          }}
        >
          <ArrowLeft />
        </Button>
              <span className="truncate" title={detail.project.title}>{detail.project.title} · {path}</span>
              <span className={`manuscript-status-dot ${dirty ? "is-dirty" : ""}`} title={busy || (dirty ? t("manuscripts.workspace.editorPane.dirtyTitle") : t("manuscripts.workspace.editorPane.savedTitle"))} aria-label={busy || (dirty ? t("manuscripts.workspace.editorPane.dirtyTitle") : t("manuscripts.workspace.editorPane.savedTitle"))} />
            </div>
            <div className="manuscript-inline">
              <span className="max-md:hidden">LaTeX · r{draft?.base.revision ?? file?.revision ?? 0}</span>
              {isMobile && (
                <div className="manuscript-mobile-toggle" role="tablist" aria-label={t("manuscripts.workspace.editorPane.menuAria")}>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={mobilePane === "editor"}
                    className={mobilePane === "editor" ? "is-active" : ""}
                    onClick={() => setMobilePane("editor")}
                  >
                    {t("manuscripts.workspace.editorPane.mobileEditor")}
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={mobilePane === "preview"}
                    className={mobilePane === "preview" ? "is-active" : ""}
                    onClick={() => setMobilePane("preview")}
                  >
                    {t("manuscripts.workspace.editorPane.mobilePreview")}
                  </button>
                </div>
              )}
        <DropdownMenu>
          <DropdownMenuTrigger render={<Button variant="ghost" size="icon-sm" aria-label={t("manuscripts.workspace.editorPane.menuAria")} />}><Ellipsis /></DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-40">
          <DropdownMenuItem
            aria-label={t("manuscripts.workspace.editorPane.downloadAria")}
            title={t("manuscripts.workspace.editorPane.downloadTitle")}
            disabled={!!busy}
            onClick={() =>
              void run(t("manuscripts.workspace.busy.exporting"), async () => {
                for (const target of Object.keys(state.current.drafts)) {
                  if (!(await saveFile(target))) return;
                }
                const exported: { filename: string; data_base64: string } =
                  await gatewayRequest(
                    "GET",
                    `${projectPath(detail.project.id)}/export`,
                  );
                await saveBinaryFile(
                  exported.filename,
                  Uint8Array.from(atob(exported.data_base64), (character) =>
                    character.charCodeAt(0),
                  ),
                  "application/zip",
                );
              })
            }
          >
            <Download /> {t("manuscripts.workspace.editorPane.downloadItem")}
          </DropdownMenuItem>
          <DropdownMenuItem
            onClick={save}
            disabled={!dirtyPath(path) || !!busy}
          >
            <Save />
            {t("manuscripts.workspace.editorPane.save")}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={!!busy}
            onClick={compile}
          >
            {busy === t("manuscripts.workspace.busy.compiling") ? (
              <Loader2 className="animate-spin" />
            ) : (
              <Play />
            )}
            {t("manuscripts.workspace.editorPane.compile")}
          </DropdownMenuItem>
          <DropdownMenuItem
            aria-label={t("manuscripts.workspace.editorPane.historyAria")}
            title={t("manuscripts.workspace.editorPane.historyTitle")}
            onClick={() => toggle("history")}
          >
            <History /> {t("manuscripts.workspace.editorPane.historyItem")}
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => toggle("log")}><FileText /> {t("manuscripts.workspace.editorPane.logItem")}</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
            </div>
          </div>
          {isMobile && mobilePane === "preview" ? (
            <div className="manuscript-output manuscript-output-mobile">
              <PdfPreview
                bytes={preview?.pdf ?? null}
                title={detail.project.title}
                mainFile={detail.project.main_file}
                synctex={preview?.synctex ?? null}
                sync={cursor?.path === path ? cursor : null}
                live={live ? liveState : "off"}
                onToggleLive={toggleLive}
              />
            </div>
          ) : file ? (
            <SourceEditor
              key={detail.project.id}
              contextId={`manuscript:${detail.project.id}/${path}`}
              path={path}
              value={value}
              onChange={update}
              onSave={save}
              navigation={navigation}
              insertion={insertion}
              onSourceSelection={(line, range) =>
                setCursor({ path, line, range })
              }
              citations={{
                articleIds: detail.project.article_ids,
                bibContents: detail.files
                  .filter((file) => file.path.endsWith(".bib"))
                  .map((file) => file.content),
              }}
            />
          ) : (
            <p className="manuscript-muted">{t("manuscripts.workspace.editorPane.selectFile")}</p>
          )}

        </section>
        {!isMobile && (
          <div className="manuscript-output">
            <PdfPreview
              bytes={preview?.pdf ?? null}
              title={detail.project.title}
              mainFile={detail.project.main_file}
              synctex={preview?.synctex ?? null}
              sync={cursor?.path === path ? cursor : null}
              live={live ? liveState : "off"}
              onToggleLive={toggleLive}
            />
          </div>
        )}
        {panel && (
          isMobile ? (
            <Sheet open onOpenChange={(open) => { if (!open) setPanel(null); }}>
              <SheetContent side="bottom" showCloseButton={false} className="max-h-[80dvh] flex flex-col p-0 overflow-hidden">
                <aside className="manuscript-activity manuscript-activity-sheet">
                  <div className="manuscript-pane-heading">
                    <span>
                      {
                        {
                          history: t("manuscripts.workspace.panels.history"),
                          library: t("manuscripts.workspace.panels.library"),
                          log: t("manuscripts.log.title"),
                        }[panel]
                      }
                    </span>
                    <div className="manuscript-inline">
                      <Button
                        variant="ghost"
                        size="icon-xs"
                        aria-label={t("manuscripts.workspace.panels.closeAria")}
                        onClick={() => setPanel(null)}
                      >
                        <X />
                      </Button>
                    </div>
                  </div>
                  <div className="manuscript-activity-scroll">
                    {panel === "log" ? (
                      !build ? (
                        <p className="manuscript-muted">{t("manuscripts.log.noBuild")}</p>
                      ) : (
                        <>
                          <p className="manuscript-panel-intro">
                            {detail.project.title} · {t("manuscripts.log.buildLabel", { id: build.id })} · {build.status}
                          </p>
                          {build.diagnostics?.map((diagnostic, index) => (
                            <button
                              className="manuscript-diagnostic"
                              key={index}
                              onClick={() => {
                                if (diagnostic.file) setPath(diagnostic.file);
                                if (diagnostic.line) setNavigation({ line: diagnostic.line, id: Date.now() });
                                setMobilePane("editor");
                                setPanel(null);
                              }}
                            >
                              <strong>{diagnostic.severity}</strong> {diagnostic.message}
                              {diagnostic.file && <small>{diagnostic.file}:{diagnostic.line}</small>}
                            </button>
                          ))}
                          <pre className="manuscript-log">{build.log || t("manuscripts.log.noOutput")}</pre>
                        </>
                      )
                    ) : null}
                    {panel === "library" && (
                      <>
                        <div className="manuscript-library-search">
                          <Input
                            aria-label={t("manuscripts.workspace.panels.librarySearchAria")}
                            placeholder={t("manuscripts.workspace.panels.librarySearchPlaceholder")}
                            value={query}
                            onChange={(event) => setQuery(event.target.value)}
                          />
                        </div>
                        <p className="manuscript-panel-intro">
                          {t("manuscripts.workspace.panels.libraryIntro")}
                        </p>
                        {articles.map((article) => (
                          <button
                            className="manuscript-citation"
                            key={article.id}
                            disabled={!!busy}
                            onClick={() => {
                              const key = article.citekey;
                              if (!key) {
                                setError(t("manuscripts.workspace.panels.citationKeyMissing"));
                                return;
                              }
                              const citation = `\\cite{${key}}`;
                              if (path === "references.bib") {
                                setPath(detail.project.main_file);
                                setTimeout(
                                  () => setInsertion({ text: citation, id: Date.now() }),
                                  0,
                                );
                              } else
                                setInsertion({ text: citation, id: Date.now() });
                              setMobilePane("editor");
                              setPanel(null);
                            }}
                          >
                            <strong>{article.title}</strong>
                            <small>
                              {article.authors
                                ?.map((author) => author.last_name ?? author.name)
                                .join(", ")}{" "}
                              · {article.year ?? "—"}
                            </small>
                            <span>
                              <Plus size={12} />
                              {t("manuscripts.workspace.panels.insertCitation")}
                            </span>
                          </button>
                        ))}
                      </>
                    )}
                    {panel === "history" && (
                      <p className="manuscript-panel-intro">
                        {t("manuscripts.workspace.panels.historyIntro", { path })}
                      </p>
                    )}
                  </div>
                </aside>
              </SheetContent>
            </Sheet>
          ) : (
            <aside className="manuscript-activity">
            <div className="manuscript-pane-heading">
              <span>
                {
                  {
                    history: t("manuscripts.workspace.panels.history"),
                    library: t("manuscripts.workspace.panels.library"),
                    log: t("manuscripts.log.title"),
                  }[panel]
                }
              </span>
              <div className="manuscript-inline">
                <Button
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("manuscripts.workspace.panels.closeAria")}
                  onClick={() => setPanel(null)}
                >
                  <X />
                </Button>
              </div>
            </div>
            <div className="manuscript-activity-scroll">
              {panel === "history" && (
                <>
                  {detail.git !== false && (
                    <section className="manuscript-commits">
                      <p className="manuscript-panel-intro">
                        {t("manuscripts.workspace.panels.projectHistoryIntro")}
                      </p>
                      {(commits ?? []).length === 0 && (
                        <p className="manuscript-muted">
                          {t("manuscripts.workspace.panels.projectHistoryEmpty")}
                        </p>
                      )}
                      {commits?.map((commit) => (
                        <article
                          className={`manuscript-commit ${openCommit === commit.id ? "is-open" : ""}`}
                          key={commit.id}
                        >
                          <button
                            className="manuscript-commit-summary"
                            aria-expanded={openCommit === commit.id}
                            onClick={() => {
                              setOpenCommit(
                                openCommit === commit.id ? null : commit.id,
                              );
                            }}
                          >
                            <strong>{commit.message}</strong>
                            <small>
                              {commit.author} · {commit.created_at.replace("T", " ").slice(0, 16)} ·{" "}
                              {t("manuscripts.workspace.panels.commitFiles", { n: commit.changed })}
                            </small>
                          </button>
                          {openCommit === commit.id && (
                            <>
                              {(commitDetail?.id === commit.id
                                ? commitDetail.changes
                                : []
                              ).map((change) => (
                                <div className="manuscript-commit-change" key={change.path}>
                                  <strong>
                                    <span
                                      className={`manuscript-change-status is-${change.status}`}
                                    >
                                      {t(`manuscripts.workspace.panels.change_${change.status}`)}
                                    </span>{" "}
                                    {change.path}
                                  </strong>
                                  {change.binary ? (
                                    <p className="manuscript-muted">
                                      {t("manuscripts.workspace.panels.binaryChange")}
                                    </p>
                                  ) : (
                                    <SourceDiff
                                      original={change.before}
                                      proposed={change.after}
                                    />
                                  )}
                                </div>
                              ))}
                              <Button
                                size="xs"
                                variant="outline"
                                disabled={!!busy || dirty}
                                onClick={() =>
                                  void run(
                                    t("manuscripts.workspace.busy.restoringProject"),
                                    async () => {
                                      if (
                                        !window.confirm(
                                          t("manuscripts.workspace.panels.restoreProjectConfirm"),
                                        )
                                      )
                                        return;
                                      const next: Detail = await gatewayRequest(
                                        "POST",
                                        `${projectPath(detail.project.id)}/history/git/${commit.id}/restore`,
                                        { expected_snapshot: detail.snapshot },
                                      );
                                      await refresh(detail.project.id);
                                      setDetail(next);
                                      setOpenCommit(null);
                                    },
                                  )
                                }
                              >
                                {t("manuscripts.workspace.panels.restoreProject")}
                              </Button>
                            </>
                          )}
                        </article>
                      ))}
                    </section>
                  )}
                  <p className="manuscript-panel-intro">
                    {t("manuscripts.workspace.panels.historyIntro", { path })}
                  </p>
                  {history.map((revision) => (
                    <article className="manuscript-revision" key={revision.id}>
                      <div>
                        <strong>{t("manuscripts.workspace.panels.revisionLabel", { revision: revision.revision })}</strong>
                        <small>
                          {revision.actor} · {revision.created_at}
                        </small>
                      </div>
                      <p>{revision.message}</p>
                      <details>
                        <summary>{t("manuscripts.workspace.panels.viewSource")}</summary>
                        <pre>{revision.content}</pre>
                      </details>
                      <Button
                        size="xs"
                        variant="outline"
                        disabled={
                          !!busy ||
                          dirtyPath(path) ||
                          revision.revision === file?.revision
                        }
                        onClick={() =>
                          void run(t("manuscripts.workspace.busy.restoring"), async () => {
                            await gatewayRequest(
                              "POST",
                              `${projectPath(detail.project.id)}/restore`,
                              {
                                path,
                                revision: revision.revision,
                                expected_revision: file?.revision,
                              },
                            );
                            await refresh(detail.project.id);
                          })
                        }
                      >
                        {t("manuscripts.workspace.panels.restore")}
                      </Button>
                    </article>
                  ))}
                </>
              )}
              {panel === "library" && (
                <>
                  <Input
                    aria-label={t("manuscripts.workspace.panels.librarySearchAria")}
                    placeholder={t("manuscripts.workspace.panels.librarySearchPlaceholder")}
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                  />
                  <p className="manuscript-panel-intro">
                    {t("manuscripts.workspace.panels.libraryIntro")}
                  </p>
                  {articles.map((article) => (
                    <button
                      className="manuscript-citation"
                      key={article.id}
                      disabled={!!busy}
                      onClick={() => {
                        // Citations name the library's own citekey; the entry is
                        // looked up when the project is compiled.
                        const key = article.citekey;
                        if (!key)
                          throw new Error(
                            t("manuscripts.workspace.panels.citationKeyMissing"),
                          );
                        const citation = `\\cite{${key}}`;
                        if (path === "references.bib") {
                          setPath(detail.project.main_file);
                          setTimeout(
                            () => setInsertion({ text: citation, id: Date.now() }),
                            0,
                          );
                        } else
                          setInsertion({ text: citation, id: Date.now() });
                      }}
                    >
                      <strong>{article.title}</strong>
                      <small>
                        {article.authors
                          ?.map((author) => author.last_name ?? author.name)
                          .join(", ")}{" "}
                        · {article.year ?? "—"}
                      </small>
                      <span>
                        <Plus size={12} />
                        {t("manuscripts.workspace.panels.insertCitation")}
                      </span>
                    </button>
                  ))}
                </>
              )}

              {panel === "log" && (
                <>
                  {!build ? (
                    <p className="manuscript-muted">{t("manuscripts.log.noBuild")}</p>
                  ) : (
                    <>
                      <p className="manuscript-panel-intro">
                        {detail.project.title} · {t("manuscripts.log.buildLabel", { id: build.id })} · {build.status}
                      </p>
                      {build.diagnostics?.map((diagnostic, index) => (
                        <button
                          className="manuscript-diagnostic"
                          key={index}
                          onClick={() => {
                            if (diagnostic.file) setPath(diagnostic.file);
                            if (diagnostic.line) setNavigation({ line: diagnostic.line, id: Date.now() });
                            if (isMobile) {
                              setMobilePane("editor");
                              setPanel(null);
                            }
                          }}
                        >
                          <strong>{diagnostic.severity}</strong> {diagnostic.message}
                          {diagnostic.file && <small>{diagnostic.file}:{diagnostic.line}</small>}
                        </button>
                      ))}
                      <pre className="manuscript-log">{build.log || t("manuscripts.log.noOutput")}</pre>
                    </>
                  )}
                </>
              )}

            </div>
          </aside>
          )
        )}
      </div>
      </ContainerSidebarLayout>
    </div>
  );
}
