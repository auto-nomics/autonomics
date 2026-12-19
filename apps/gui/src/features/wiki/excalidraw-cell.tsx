import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Excalidraw } from "@excalidraw/excalidraw";
import "@excalidraw/excalidraw/index.css";
import { ChevronDown, Pencil, Send } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useContextBasket } from "@/features/context";
import { getResolvedTheme } from "@/lib/theme";
import type { AttachmentBody } from "./cell-kinds";
import {
  acquireExcalidrawPreview,
  downloadBlob,
  downloadText,
  drawingFilename,
  drawingTitle,
  emptyScene,
  loadScene,
  pickSavedAppState,
  renderScenePng,
  renderSceneSvg,
  sceneIsDark,
  serializeScene,
  type DrawingPreview,
  type Scene,
} from "./excalidraw-scene";
import type { ExcalidrawElement } from "@excalidraw/excalidraw/element/types";
import { getWikiExcalidraw, saveWikiExcalidraw } from "./wiki-api";
import type { ExcalidrawAttachmentResponse } from "./wiki-types";

const excalidrawLanguage = (): string => {
  const language = document.documentElement.lang || navigator.language;
  return language.toLowerCase().startsWith("en") ? "en" : "zh-CN";
};

/** A drawing's scene as the editor shows it; the paper follows the scene, not the app. */
function useScene(entryId: string, attachmentId: string | undefined) {
  const [scene, setScene] = useState<Scene | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!attachmentId) {
      setScene(emptyScene(getResolvedTheme() === "dark"));
      return;
    }
    let active = true;
    setScene(null);
    getWikiExcalidraw(entryId, attachmentId)
      .then((data) => loadScene(data.source))
      .then((scene) => {
        if (active) setScene(scene);
      })
      .catch((cause) => {
        if (active) setError(String(cause));
      });
    return () => {
      active = false;
    };
  }, [entryId, attachmentId]);
  return { scene, error };
}

/** The static face of a drawing cell: a vector preview, never the editor. */
export function ExcalidrawCellView({ body, onEdit }: { body: AttachmentBody; onEdit?: () => void }) {
  const { t } = useTranslation("wiki");
  const basket = useContextBasket();
  const [preview, setPreview] = useState<DrawingPreview | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    let active = true;
    setPreview(null);
    setError("");
    const resource = acquireExcalidrawPreview(body.entry_id, body.attachment_id);
    void resource.promise.then(
      (next) => {
        if (active) setPreview(next);
      },
      (cause) => {
        if (active) setError(String(cause));
      },
    );
    return () => {
      active = false;
      resource.release();
    };
  }, [body.entry_id, body.attachment_id]);

  function sendToAgent() {
    if (!basket?.available) {
      toast.error(t("drawing.noAgent"));
      return;
    }
    const title = preview?.title ?? drawingTitle(body.filename);
    const words = preview?.words ?? [];
    basket.add({
      kind: "evidence",
      id: `wiki-excalidraw:${body.entry_id}:${body.attachment_id}:${Date.now()}`,
      title: `${t("drawing.agentTitle")} · ${title}`,
      scope: "Wiki 绘图",
      source: `wiki-excalidraw://${body.entry_id}/${body.attachment_id}`,
      location: { uri: `wiki:${body.entry_id}`, entryId: body.entry_id, attachmentId: body.attachment_id },
      content: [
        `Wiki 绘图：${title}`,
        `entry_id: ${body.entry_id}`,
        `attachment_id: ${body.attachment_id}`,
        words.length ? `图中文字：\n${words.join("\n")}` : null,
        t("drawing.agentHint"),
      ]
        .filter(Boolean)
        .join("\n\n"),
    });
    toast.success(t("context:tray.collected"));
  }

  if (error) return <p role="alert" className="m-0 text-sm text-destructive">{error}</p>;

  return (
    <div className="group relative flex h-full min-h-0 w-full flex-col" data-wiki-excalidraw-view={body.attachment_id}>
      {preview ? (
        <img
          src={preview.url}
          alt={preview.title}
          draggable={false}
          className="m-auto block max-h-full min-h-0 max-w-full rounded-sm border border-border/60 object-contain"
        />
      ) : (
        <p role="status" className="m-auto text-xs text-muted-foreground">{t("drawing.rendering")}</p>
      )}
      <div className="wiki-drawing-tools" data-wiki-excalidraw-tools="">
        {onEdit && (
          <Button size="icon-xs" variant="ghost" aria-label={t("drawing.edit")} title={t("drawing.edit")} onClick={onEdit}>
            <Pencil />
          </Button>
        )}
        <Button size="icon-xs" variant="ghost" aria-label={t("context:tray.add")} title={t("context:tray.add")} onClick={sendToAgent}>
          <Send />
        </Button>
      </div>
    </div>
  );
}

/** Edit a drawing in place and save it as an immutable attachment revision. */
export function ExcalidrawCellEditor({ entryId, attachmentId, initialFilename, saving: parentSaving, onCancel, onSave }: {
  entryId: string;
  attachmentId?: string;
  initialFilename?: string;
  saving?: boolean;
  onCancel: () => void;
  onSave: (result: ExcalidrawAttachmentResponse) => Promise<boolean>;
}) {
  const { t } = useTranslation("wiki");
  const { scene: loaded, error: loadError } = useScene(entryId, attachmentId);
  const [title, setTitle] = useState(initialFilename ? drawingTitle(initialFilename) : t("drawing.defaultTitle"));
  const [previousId, setPreviousId] = useState(attachmentId);
  const [mount, setMount] = useState(0);
  const [seed, setSeed] = useState<Scene | null>(null);
  const [sceneDirty, setSceneDirty] = useState(false);
  const [titleDirty, setTitleDirty] = useState(false);
  const dirty = sceneDirty || titleDirty;
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [savingNow, setSavingNow] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const [mermaidOpen, setMermaidOpen] = useState(false);
  const [mermaidCode, setMermaidCode] = useState("flowchart LR\n  A[原始数据] --> B[质控]\n  B --> C[差异分析]\n  C --> D[通路富集]");
  const [importError, setImportError] = useState("");
  const [saveError, setSaveError] = useState("");
  // `onChange` fires on every pointer move; the scene lives in a ref, not state.
  const latest = useRef<Scene>(emptyScene(false));
  // The elements as last loaded, imported or saved. The editor reports every
  // selection and scroll; only a change to the elements makes the drawing dirty.
  const baseline = useRef("");
  const loading = !loaded && !seed && !loadError;

  useEffect(() => {
    if (!loaded) return;
    latest.current = loaded;
    baseline.current = JSON.stringify(loaded.elements);
  }, [loaded]);

  function track(elements: readonly ExcalidrawElement[]) {
    latest.current = { ...latest.current, elements };
    setSceneDirty(JSON.stringify(elements) !== baseline.current);
  }

  const shown = seed ?? loaded;

  async function commit(): Promise<boolean> {
    if (savingNow) return false;
    setSavingNow(true);
    setSaveError("");
    try {
      const source = serializeScene(latest.current);
      const result = await saveWikiExcalidraw(entryId, drawingFilename(title), source, previousId);
      setPreviousId(result.attachment.attachment_id ?? result.attachment.id);
      const ok = await onSave(result);
      if (ok) {
        baseline.current = JSON.stringify(latest.current.elements);
        setSceneDirty(false);
        setTitleDirty(false);
      }
      return ok;
    } catch (cause) {
      setSaveError(String(cause));
      return false;
    } finally {
      setSavingNow(false);
    }
  }

  async function exportAs(kind: "svg" | "png" | "json") {
    setExporting(true);
    setImportError("");
    const name = drawingTitle(drawingFilename(title)) || "drawing";
    try {
      const current = latest.current;
      if (kind === "json") {
        downloadText(serializeScene(current), `${name}.excalidraw`);
      } else if (kind === "svg") {
        downloadBlob(new Blob([await renderSceneSvg(current)], { type: "image/svg+xml" }), `${name}.svg`);
      } else {
        downloadBlob(await renderScenePng(current), `${name}.png`);
      }
    } catch (cause) {
      setImportError(String(cause));
    } finally {
      setExporting(false);
    }
  }

  /** Replace the scene and remount the editor on it. */
  function adopt(next: Scene) {
    latest.current = next;
    setSeed(next);
    setMount((value) => value + 1);
    setSceneDirty(true);
    setImportError("");
    setMermaidOpen(false);
  }

  async function importFile(file: File) {
    setImportError("");
    try {
      adopt(await loadScene(await file.text()));
    } catch (cause) {
      setImportError(`${t("drawing.importFailed")} ${String(cause)}`);
    }
  }

  async function importMermaid() {
    setImportError("");
    setExporting(true);
    try {
      const { parseMermaidToExcalidraw } = await import("@excalidraw/mermaid-to-excalidraw");
      const { elements, files } = await parseMermaidToExcalidraw(mermaidCode);
      // The converter yields skeletons by design; loading them is what binds text to shapes.
      adopt(await loadScene(JSON.stringify({
        type: "excalidraw",
        elements,
        appState: pickSavedAppState(latest.current.appState),
        files,
      })));
    } catch (cause) {
      setImportError(`${t("drawing.mermaidFailed")} ${String(cause)}`);
    } finally {
      setExporting(false);
    }
  }

  function requestCancel() {
    if (dirty) setConfirmDiscard(true);
    else onCancel();
  }

  function onKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "s") {
      event.preventDefault();
      event.stopPropagation();
      void commit();
    }
  }

  if (loadError) {
    return (
      <div className="flex flex-col gap-2 text-sm">
        <p role="alert" className="m-0 text-xs text-destructive">{t("drawing.loadFailed")} {loadError}</p>
        <div className="flex justify-end gap-2 border-t pt-2"><Button size="sm" variant="ghost" onClick={onCancel}>取消</Button></div>
      </div>
    );
  }

  const busy = savingNow || Boolean(parentSaving);
  const filename = drawingFilename(title);

  return (
    <div className="flex h-full min-h-0 flex-col gap-2 text-sm" data-wiki-excalidraw-editor="" onKeyDownCapture={onKeyDown}>
      <div className="flex flex-wrap items-center gap-2">
        <input
          aria-label={t("drawing.title")}
          className="min-w-32 flex-1 rounded border bg-background px-2 py-1 text-sm"
          value={title}
          onChange={(event) => { setTitle(event.currentTarget.value); setTitleDirty(true); }}
        />
        {dirty && <span className="text-xs text-muted-foreground">{t("drawing.unsaved")}</span>}
        <input
          ref={fileInput}
          type="file"
          accept=".excalidraw,application/json"
          className="hidden"
          data-wiki-excalidraw-import=""
          onChange={(event) => {
            const file = event.currentTarget.files?.[0];
            event.currentTarget.value = "";
            if (file) void importFile(file);
          }}
        />
        <Button size="sm" variant="outline" disabled={loading || busy} onClick={() => fileInput.current?.click()}>
          {t("drawing.importFile")}
        </Button>
        <Button size="sm" variant="outline" disabled={loading || busy} onClick={() => setMermaidOpen((open) => !open)}>
          {t("drawing.importMermaid")}
        </Button>
        <div className="relative flex items-center" onMouseLeave={() => setExportOpen(false)}>
          <Button size="sm" variant="outline" aria-expanded={exportOpen} disabled={loading || exporting}
            onClick={() => setExportOpen((open) => !open)}>
            {t("drawing.export")} <ChevronDown />
          </Button>
          {exportOpen && (
            <div className="absolute right-0 top-full z-10 mt-1 flex flex-col rounded-md border bg-popover p-1 shadow-md">
              {(["svg", "png", "json"] as const).map((kind) => (
                <Button key={kind} size="sm" variant="ghost" className="justify-start"
                  onClick={() => { setExportOpen(false); void exportAs(kind); }}>
                  {kind === "json" ? ".excalidraw" : kind.toUpperCase()}
                </Button>
              ))}
            </div>
          )}
        </div>
        {confirmDiscard ? (
          <div className="flex items-center gap-1" role="alert">
            <span className="text-xs">{t("drawing.discardQuestion")}</span>
            <Button size="sm" variant="destructive" disabled={busy} onClick={onCancel}>{t("drawing.discard")}</Button>
            <Button size="sm" variant="ghost" onClick={() => setConfirmDiscard(false)}>{t("drawing.keepEditing")}</Button>
          </div>
        ) : (
          <>
            <Button size="sm" variant="ghost" disabled={busy} onClick={requestCancel}>{t("drawing.cancel")}</Button>
            <Button size="sm" data-wiki-excalidraw-save="" disabled={busy || loading || !filename} onClick={() => void commit()}>
              {t("drawing.save")}
            </Button>
          </>
        )}
      </div>
      {mermaidOpen && (
        <div className="flex flex-col gap-1.5 rounded-md border bg-background/60 p-2">
          <textarea
            aria-label={t("drawing.mermaidCode")}
            spellCheck={false}
            rows={5}
            className="w-full resize-y rounded border bg-background p-2 font-mono text-xs"
            value={mermaidCode}
            onChange={(event) => setMermaidCode(event.currentTarget.value)}
          />
          <div className="flex gap-2">
            <Button size="sm" disabled={exporting || !mermaidCode.trim()} onClick={() => void importMermaid()}>{t("drawing.mermaidConvert")}</Button>
            <Button size="sm" variant="ghost" onClick={() => setMermaidOpen(false)}>{t("drawing.cancel")}</Button>
          </div>
        </div>
      )}
      {importError && <p role="alert" className="m-0 text-xs text-destructive">{importError}</p>}
      {saveError && <p role="alert" className="m-0 text-xs text-destructive">{saveError}</p>}
      <div className="min-h-48 flex-1 overflow-hidden rounded-md border [&_.excalidraw]:h-full [&_.excalidraw]:w-full" data-wiki-excalidraw-canvas="">
        {shown && (
          <Excalidraw
            key={mount}
            theme={sceneIsDark(shown.appState) ? "dark" : "light"}
            langCode={excalidrawLanguage()}
            initialData={{
              elements: [...shown.elements],
              appState: { ...shown.appState },
              files: shown.files,
              scrollToContent: true,
            }}
            onChange={(elements, appState, files) => {
              latest.current = { ...latest.current, appState, files };
              track(elements);
            }}
            UIOptions={{
              canvasActions: {
                loadScene: false,
                saveToActiveFile: false,
                export: { saveFileToDisk: false },
              },
            }}
            validateEmbeddable={false}
          />
        )}
      </div>
      <p className="m-0 shrink-0 text-xs text-muted-foreground">{t("drawing.editorHint")}</p>
    </div>
  );
}

/** A drawing referenced from Markdown in a reading view: its preview only. */
export function WikiExcalidrawBlock({ source }: { source: string }) {
  const { t } = useTranslation("wiki");
  const body = parseDrawingBlock(source);
  if (!body) return <p role="alert" className="text-sm text-destructive">{t("drawing.invalidReference")}</p>;
  return <ExcalidrawCellView key={`${body.entry_id}/${body.attachment_id}`} body={body} />;
}

const DRAWING_URI = /^wiki-excalidraw:\/\/([0-9a-f-]{36})\/([0-9a-f-]{36})$/i;

/** The attachment and title a `wiki-excalidraw` block names; `null` if it names none. */
export function parseDrawingBlock(source: string): AttachmentBody | null {
  const lines = source.trim().split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  const match = lines[0] ? DRAWING_URI.exec(lines[0]) : null;
  if (!match) return null;
  const titleLine = lines.slice(1).find((line) => /^title[ \t]+/i.test(line));
  const title = titleLine ? titleLine.replace(/^title[ \t]+/i, "").trim() : "";
  return {
    entry_id: match[1].toLowerCase(),
    attachment_id: match[2].toLowerCase(),
    filename: `${title || "drawing"}.excalidraw`,
  };
}
