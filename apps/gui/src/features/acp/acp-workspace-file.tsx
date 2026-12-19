import { acpFileLocation } from "./acp-file-context";
import type { SourceRange } from "@/features/context";
import { AddToContext } from "@/features/context";
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Download, Loader2, Pencil, Save } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { toast } from "sonner";
import { PdfPreview } from "@/features/bibliography";
import { DelimitedFileViewer, LoadedFileViewer, classifyAttachment } from "@/features/reader";
import { GatewayHttpError } from "@/gateway";
import { ACP_PREVIEW_TEXT_LIMIT, downloadAcpWorkspaceFile, fetchAcpWorkspaceFileBytes, saveAcpWorkspaceText } from "./acp-workspace-api";

import { AcpWorkspaceImage } from "./acp-workspace-image";
import type { AcpWorkspaceFileSpec } from "./acp-workspace-file-opener";

const loadMonacoTextEditor = () => import("@/components/editor/monaco-text-editor");
const MonacoTextEditor = lazy(() => loadMonacoTextEditor().then(module => ({ default: module.MonacoTextEditor })));

const FILE_VIEW_LIMIT = 32 * 1024 * 1024;

function editableText(bytes: Uint8Array) {
  try {
    const original = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
    const bom = original.startsWith("\uFEFF") ? "\uFEFF" : "";
    const text = original.slice(bom.length);
    const eol = text.match(/\r\n|\r|\n/)?.[0] ?? "\n";
    if (text.includes("\0") || text.split(eol).some((line) => /[\r\n]/.test(line))) {
      return null;
    }
    return { original, bom, eol, text: text.replace(/\r\n|\r/g, "\n") };
  } catch {
    return null;
  }
}

export function AcpWorkspaceFile({ workspaceId, path, writable, position, onCloseStateChange, onSelectionChange }: AcpWorkspaceFileSpec & {
  onCloseStateChange: (dirty: boolean, saving: boolean) => void;
  onSelectionChange: (text: string, lines?: string, ranges?: readonly SourceRange[]) => void;
}) {
  const { t } = useTranslation("acp");
  const location = acpFileLocation(workspaceId, path);
  const file = useMemo(() => classifyAttachment({ filename: path }), [path]);
  const [languageCheck, setLanguageCheck] = useState<{ path: string; isText: boolean }>();
  useEffect(() => {
    if (file.kind !== "file") return;
    let cancelled = false;
    void loadMonacoTextEditor().then(({ monacoLanguageForPath }) => {
      if (!cancelled) setLanguageCheck({ path, isText: monacoLanguageForPath(path) !== "plaintext" });
    }).catch((error: unknown) => {
      if (!cancelled) {
        setLanguageCheck({ path, isText: false });
        toast.error(String(error));
      }
    });
    return () => { cancelled = true; };
  }, [file.kind, path]);
  const classified = file.kind === "file" && languageCheck?.path === path && languageCheck.isText
    ? { ...file, kind: "text" as const, viewable: true }
    : file;
  const delimited = classified.kind === "table" && /^(csv|tsv|tab)$/.test(classified.extension);
  const [editingTableText, setEditingTableText] = useState(false);
  const showEditor = classified.kind === "text" || editingTableText;
  const [loaded, setLoaded] = useState<Awaited<ReturnType<typeof fetchAcpWorkspaceFileBytes>> | null>(null);
  const [loadError, setLoadError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [original, setOriginal] = useState("");
  const [savedText, setSavedText] = useState("");
  const [draft, setDraft] = useState("");
  const draftRef = useRef("");
  const updateDraft = (value: string) => {
    draftRef.current = value;
    setDraft(value);
  };
  const [saveError, setSaveError] = useState("");
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const read = useCallback((signal: AbortSignal) =>
    fetchAcpWorkspaceFileBytes(workspaceId, path, FILE_VIEW_LIMIT, signal), [workspaceId, path]);
  const openSource = useCallback(async (signal: AbortSignal) => {
    const result = await read(signal);
    if (result.tooLarge) throw new Error(t("workspace.fileTooLarge"));
    // The table browser can request ranges from this immutable snapshot.
    return { size: result.bytes.length, read: async (start: number, end: number) => {
      signal.throwIfAborted();
      return result.bytes.slice(start, end);
    } };
  }, [read, t]);

  useEffect(() => {
    if (classified.kind === "file" || (delimited && !showEditor)) return;
    const controller = new AbortController();
    setLoaded(null);
    setLoadError("");
    const limit = showEditor ? ACP_PREVIEW_TEXT_LIMIT : FILE_VIEW_LIMIT;
    void fetchAcpWorkspaceFileBytes(workspaceId, path, limit, controller.signal).then((result) => {
      if (controller.signal.aborted) return;
      const content = showEditor && !result.tooLarge ? editableText(result.bytes) : null;
      setLoaded(result);
      setOriginal(content?.original ?? "");
      setSavedText(content?.text ?? "");
      updateDraft(content?.text ?? "");
    }).catch((error: unknown) => {
      if (!controller.signal.aborted) setLoadError(String(error));
    });
    return () => controller.abort();
  }, [attempt, classified.kind, delimited, showEditor, path, workspaceId]);

  const content = useMemo(() => showEditor && loaded && !loaded.tooLarge
    ? editableText(loaded.bytes)
    : null, [showEditor, loaded]);
  const dirty = Boolean(content && savedText !== draft);
  useLayoutEffect(() => {
    onCloseStateChange(dirty, saving);
  }, [dirty, saving, onCloseStateChange]);

  const save = async () => {
    const submittedDraft = draftRef.current;
    if (!writable || !content || submittedDraft === savedText || savingRef.current) return;
    const text = content.bom + submittedDraft.replaceAll("\n", content.eol);
    savingRef.current = true;
    setSaving(true);
    setSaveError("");
    try {
      await saveAcpWorkspaceText(workspaceId, path, original, text);
      setOriginal(text);
      setSavedText(submittedDraft);
    } catch (error) {
      setSaveError(error instanceof GatewayHttpError && error.status === 412
        ? t("workspace.fileEditConflict")
        : error instanceof GatewayHttpError && error.status === 413
          ? t("workspace.fileTooLarge")
          : String(error));
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const loading = <div className="grid flex-1 place-items-center" role="status" aria-label={t("workspace.loading")}><Loader2 className="size-5 animate-spin" /></div>;
  const fallback = <p className="p-4 text-muted-foreground">{t("workspace.noPreview")}</p>;
  const renderHeader = (controls?: ReactNode) => (
    <header className="tab-header flex items-center justify-between gap-2 border-b px-4">
      <h2 className={`truncate font-mono text-sm ${controls ? "min-w-20 flex-1" : "min-w-0"}`} title={path}>{path}</h2>
      {controls}
      <div className="flex shrink-0 items-center gap-2">
        {dirty && <span role="status" className="text-xs text-muted-foreground">{t("workspace.fileUnsaved")}</span>}
        {showEditor && writable && content && (
          <Button variant="ghost" size="icon-sm" aria-label={t("workspace.saveFile")} title={t("workspace.saveFile")} disabled={!dirty || saving} onClick={() => void save()}>
            <Save aria-hidden />
          </Button>
        )}
        {!showEditor && writable && delimited && (
          <Button variant="ghost" size="icon-sm" aria-label={t("workspace.editFile")} title={t("workspace.editFile")} onClick={() => { setLoaded(null); setEditingTableText(true); }}>
            <Pencil aria-hidden />
          </Button>
        )}
        <AddToContext iconOnly resource={{ kind: "file", id: JSON.stringify([workspaceId, path]), title: path, scope: t("workspace.fileReference"), source: `acp:${workspaceId}/${path}`, location, content: path }} />
        <Button variant="ghost" size="icon-sm" aria-label={t("workspace.download")} title={t("workspace.download")} onClick={() => void downloadAcpWorkspaceFile(workspaceId, path).catch((error: unknown) => toast.error(String(error)))}>
          <Download aria-hidden />
        </Button>
      </div>
    </header>
  );
  const showImage = classified.kind === "image" && !loadError && loaded && !loaded.tooLarge;
  let body;
  if (classified.kind === "file") {
    body = languageCheck?.path === path ? fallback : loading;
  } else if (delimited && !showEditor) {
    body = <DelimitedFileViewer filename={path} openSource={openSource} />;
  } else if (loadError) {
    body = <div className="space-y-3 p-4">
      <p role="alert" className="text-destructive">{loadError}</p>
      <Button variant="secondary" onClick={() => setAttempt((value) => value + 1)}>{t("workspace.reload")}</Button>
    </div>;
  } else if (!loaded) {
    body = loading;
  } else if (loaded.tooLarge) {
    body = <p className="p-4 text-muted-foreground">{t("workspace.fileTooLarge")}</p>;
  } else if (showEditor) {
    body = content
      ? <Suspense fallback={loading}>
          <MonacoTextEditor
            path={path}
            initialText={content.text}
            position={position}
            ariaLabel={writable ? t("workspace.editFile") : path}
            readOnly={!writable}
            onChange={updateDraft}
            onSave={() => void save()}
            onSelectionChange={onSelectionChange}
            selectionSource={() => {
              const current = acpFileLocation(workspaceId, path);
              return { title: path.split("/").at(-1) ?? path, source: current.uri, location: current };
            }}
          />
        </Suspense>
      : <p className="p-4 text-muted-foreground">{t("workspace.fileEditUnsupported")}</p>;
  } else if (classified.kind === "image") {
    body = <AcpWorkspaceImage workspaceId={workspaceId} path={path} bytes={loaded.bytes}
      contentType={loaded.contentType} renderHeader={renderHeader} onCloseStateChange={onCloseStateChange} />;
  } else if (classified.kind === "pdf") {
    body = (
      <Suspense fallback={loading}>
        <PdfPreview bytes={loaded.bytes} title={(path.split("/").pop() ?? path).replace(/\.pdf$/i, "")} />
      </Suspense>
    );
  } else {
    body = <LoadedFileViewer classified={classified} filename={path} bytes={loaded.bytes} contentType={loaded.contentType} fallback={fallback} />;
  }

  return (
    <section data-context-location={JSON.stringify(location)}
      data-testid="acp-workspace-file"
      aria-label={path}
      className="flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-background"
      onKeyDownCapture={(event) => {
        if (
          showEditor && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s" &&
          !(event.target instanceof Element && event.target.closest(".monaco-editor"))
        ) {
          event.preventDefault();
          void save();
        }
      }}
    >
      {!showImage && renderHeader()}
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden">{body}</div>
      {saveError && <p role="alert" className="border-t px-4 py-2 text-destructive">{saveError}</p>}
    </section>
  );
}
