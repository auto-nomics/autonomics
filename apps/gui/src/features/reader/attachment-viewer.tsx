/**
 * Attachment viewer: opens non-PDF attachments (images, tables, text files,
 * audio/video, arbitrary files) for a bibliography record.
 *
 * Same bridge pattern as `reader-opener.ts`: the workbench registers the
 * real opener (one editor tab per attachment); without one (feature mount
 * harnesses) the component is hosted directly by the caller.
 */
import { readContextImage, supportsContextImage, useContextBasket, type ContextLocation } from "@/features/context";
import { toast } from "sonner";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Download, File as FileIcon, Loader2, Minus, Plus, RotateCw, Table2 } from "lucide-react";
import { i18next } from "./i18n";
import "./attachment-viewer.css";
import { downloadBibAttachment, fetchBibFulltextRaw, openBibAttachmentPreview } from "@/gateway";
import { classifyAttachment, formatLabel, type ClassifiedAttachment } from "./attachment-kind";
import { parseXls, parseXlsx, type TableSheet } from "./tabular";
import { AttachmentTableGrid } from "./table-preview/attachment-table-grid";
import { DelimitedFilePreview } from "./table-preview/delimited-file-preview";

const { t } = i18next;

export type AttachmentViewerSpec = {
  articleId: string;
  /** Tab title (usually the article title). */
  title: string;
  attachmentKey: string;
  expectedHash?: string | null;
  filename: string;
  contentType?: string | null;
  /** Stored format tag: "pdf" | "html" | "txt" | "other". */
  fileFormat?: string | null;
  fileSize?: number | null;
};

type AttachmentOpener = (spec: AttachmentViewerSpec) => void;

let opener: AttachmentOpener | null = null;

export function registerAttachmentOpener(implementation: AttachmentOpener): void {
  opener = implementation;
}

export function hasAttachmentOpener(): boolean {
  return opener !== null;
}

export function openAttachmentViewer(spec: AttachmentViewerSpec): boolean {
  if (!opener) return false;
  opener(spec);
  return true;
}

/** Byte size below which a text-like attachment is shown inline. */
const MAX_TEXT_PREVIEW_BYTES = 1024 * 1024;

function formatBytes(size: number | null | undefined): string | null {
  if (size == null || !Number.isFinite(size)) return null;
  if (size < 1024) return `${size} B`;
  if (size < 1024 * 1024) return `${(size / 1024).toFixed(0)} KB`;
  return `${(size / (1024 * 1024)).toFixed(1)} MB`;
}

type Loaded = { bytes: Uint8Array; contentType: string };

function useAttachmentBytes(spec: AttachmentViewerSpec, enabled: boolean) {
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    setLoaded(null);
    setError(null);
    void fetchBibFulltextRaw(spec.articleId, spec.attachmentKey, spec.expectedHash ?? null)
      .then((result) => { if (!disposed) setLoaded(result); })
      .catch((cause: unknown) => { if (!disposed) setError(String(cause)); });
    return () => { disposed = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, spec.articleId, spec.attachmentKey, spec.expectedHash, attempt]);
  return { loaded, error, retry: () => setAttempt((value) => value + 1) };
}

function Centered({ children }: { children: ReactNode }) {
  return (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-sm text-muted-foreground">
      {children}
    </div>
  );
}

function ViewerError({ message, onRetry }: { message: string; onRetry: () => void }) {
  return (
    <Centered>
      <p className="max-w-xl break-words text-destructive">{t("reader:attachmentViewer.openFailed", { error: message })}</p>
      <button type="button" onClick={onRetry} className="inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs hover:bg-accent">
        <RotateCw className="size-3.5" />{t("reader:attachmentViewer.retry")}
      </button>
    </Centered>
  );
}

// ---------------------------------------------------------------------------
// Image
// ---------------------------------------------------------------------------

function ImageViewer({ bytes, contentType, name, location }: { bytes: Uint8Array; contentType: string; name: string; location?: ContextLocation }) {
  const basket = useContextBasket();
  const [collecting, setCollecting] = useState(false);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [natural, setNatural] = useState<{ width: number; height: number } | null>(null);
  const [viewport, setViewport] = useState({ width: 0, height: 0 });
  /** `null` follows the viewport (fit); a number pins the zoom. */
  const [zoom, setZoom] = useState<number | null>(null);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const drag = useRef<{ pointerId: number; x: number; y: number; originX: number; originY: number } | null>(null);

  const fitScale = useMemo(() => {
    if (!natural || !viewport.width || !viewport.height) return 1;
    return Math.min(viewport.width / natural.width, viewport.height / natural.height, 1);
  }, [natural, viewport]);
  const scale = zoom ?? fitScale;

  useEffect(() => {
    const node = viewportRef.current;
    if (!node) return;
    const measure = () => setViewport({ width: node.clientWidth, height: node.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  const clampPan = useCallback((next: { x: number; y: number }, atScale: number) => {
    if (!natural) return next;
    const width = natural.width * atScale;
    const height = natural.height * atScale;
    const maxX = Math.max(0, (width - viewport.width) / 2);
    const maxY = Math.max(0, (height - viewport.height) / 2);
    return { x: Math.min(maxX, Math.max(-maxX, next.x)), y: Math.min(maxY, Math.max(-maxY, next.y)) };
  }, [natural, viewport]);

  const setZoomAt = useCallback((next: number) => {
    const clamped = Math.min(16, Math.max(0.05, next));
    setPan((current) => clampPan(current, clamped));
    setZoom(clamped);
  }, [clampPan]);

  const url = useMemo(() => URL.createObjectURL(new Blob([bytes as BlobPart], { type: contentType || "image/png" })), [bytes, contentType]);
  useEffect(() => () => URL.revokeObjectURL(url), [url]);

  return (
    <div className="attachment-viewer">
      <div className="attachment-viewer-toolbar">
        <strong>{name}</strong>
        {natural && <span className="attachment-viewer-meta">{natural.width} × {natural.height}</span>}
        <span className="ml-auto flex items-center gap-1">
          {basket && supportsContextImage(contentType) && <button type="button" disabled={collecting}
            onClick={() => {
              setCollecting(true);
              void readContextImage(new Blob([bytes as BlobPart], { type: contentType })).then(content => {
                basket.add({ kind: "image", id: crypto.randomUUID(), title: name, source: location?.uri ?? name, location,
                  scope: natural ? `${natural.width} × ${natural.height}` : "", content });
                toast.success(t("context:tray.collected"));
              }).catch(() => toast.error(t("agent:image.readFailed"))).finally(() => setCollecting(false));
            }}>{t("context:tray.add")}</button>}
          <button type="button" aria-label={t("reader:image.zoomOutAria")} onClick={() => setZoomAt(scale / 1.25)}><Minus /></button>
          <output aria-live="polite">{Math.round(scale * 100)}%</output>
          <button type="button" aria-label={t("reader:image.zoomInAria")} onClick={() => setZoomAt(scale * 1.25)}><Plus /></button>
          <button type="button" onClick={() => { setZoom(null); setPan({ x: 0, y: 0 }); }}>{t("reader:image.fit")}</button>
          <button type="button" onClick={() => { setZoomAt(1); setPan({ x: 0, y: 0 }); }}>100%</button>
        </span>
      </div>
      <div
        ref={viewportRef}
        className="attachment-viewer-stage attachment-viewer-checkerboard"
        tabIndex={0}
        aria-label={t("reader:image.viewportAria")}
        onWheel={(event) => {
          event.preventDefault();
          // Pin the zoom around the cursor's point on the image.
          const rect = event.currentTarget.getBoundingClientRect();
          const originX = event.clientX - rect.left - rect.width / 2 - pan.x;
          const originY = event.clientY - rect.top - rect.height / 2 - pan.y;
          const next = Math.min(16, Math.max(0.05, scale * (event.deltaY < 0 ? 1.1 : 1 / 1.1)));
          setZoom(next);
          setPan(clampPan({
            x: event.clientX - rect.left - rect.width / 2 - originX * (next / scale),
            y: event.clientY - rect.top - rect.height / 2 - originY * (next / scale),
          }, next));
        }}
        onPointerDown={(event) => {
          if (!natural || natural.width * scale <= viewport.width && natural.height * scale <= viewport.height) return;
          drag.current = { pointerId: event.pointerId, x: event.clientX, y: event.clientY, originX: pan.x, originY: pan.y };
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          const state = drag.current;
          if (!state || state.pointerId !== event.pointerId) return;
          setPan(clampPan({
            x: state.originX + event.clientX - state.x,
            y: state.originY + event.clientY - state.y,
          }, scale));
        }}
        onPointerUp={(event) => { if (drag.current?.pointerId === event.pointerId) drag.current = null; }}
        onPointerCancel={() => { drag.current = null; }}
        onDoubleClick={() => {
          if (zoom !== null) { setZoom(null); setPan({ x: 0, y: 0 }); } else setZoomAt(1);
        }}
      >
        <img
          src={url}
          alt={name}
          draggable={false}
          style={{
            visibility: natural ? "visible" : "hidden",
            width: natural ? natural.width * scale : undefined,
            height: natural ? natural.height * scale : undefined,
            transform: `translate(${pan.x}px, ${pan.y}px)`,
          }}
          onLoad={(event) => {
            const image = event.currentTarget;
            setNatural(image.naturalWidth ? { width: image.naturalWidth, height: image.naturalHeight } : null);
          }}
        />
      </div>
      <p className="attachment-viewer-hint">{t("reader:attachmentViewer.imageHint")}</p>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Table
// ---------------------------------------------------------------------------

function TableView({ sheets }: { sheets: TableSheet[] }) {
  const [active, setActive] = useState(0);
  const sheet = sheets[Math.min(active, sheets.length - 1)];
  if (!sheet) {
    return <Centered><Table2 className="size-8 opacity-40" />{t("reader:attachmentViewer.emptyTable")}</Centered>;
  }
  return (
    <div className="attachment-viewer">
      {sheets.length > 1 && (
        <div className="attachment-viewer-toolbar attachment-viewer-tabs" role="tablist">
          {sheets.map((item, index) => (
            <button key={`${item.name}-${index}`} type="button" role="tab" aria-selected={index === active}
              className={index === active ? "is-active" : undefined} onClick={() => setActive(index)}>
              {item.name || `Sheet ${index + 1}`}
            </button>
          ))}
        </div>
      )}
      <div className="attachment-viewer-meta-bar">
        <span>{t("reader:attachmentViewer.tableShape", { rows: sheet.rows.length + sheet.truncated, columns: sheet.columns })}</span>
        {sheet.truncated > 0 && <span className="text-amber-600 dark:text-amber-400">{t("reader:attachmentViewer.tableTruncated", { shown: sheet.rows.length, total: sheet.rows.length + sheet.truncated })}</span>}
      </div>
      <AttachmentTableGrid
        key={active}
        header={sheet.header}
        sampleRows={sheet.rows}
        rowCount={sheet.rows.length}
        columnCount={sheet.columns}
        getRow={(row) => sheet.rows[row]}
      />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Text / media / generic file
// ---------------------------------------------------------------------------

function TextViewer({ bytes, name, truncated }: { bytes: Uint8Array; name: string; truncated: boolean }) {
  const text = useMemo(() => new TextDecoder("utf-8", { fatal: true }).decode(bytes), [bytes]);
  const lines = text.split(/\r?\n/).length;
  return (
    <div className="attachment-viewer">
      <div className="attachment-viewer-toolbar">
        <strong>{name}</strong>
        <span className="attachment-viewer-meta">{t("reader:attachmentViewer.textShape", { lines, bytes: bytes.length })}</span>
        {truncated && <span className="text-amber-600 dark:text-amber-400">{t("reader:attachmentViewer.textTruncated")}</span>}
      </div>
      <pre className="attachment-viewer-text">{text}</pre>
    </div>
  );
}

function MediaViewer({ bytes, contentType, isAudio }: { bytes: Uint8Array; contentType: string; isAudio: boolean }) {
  const url = useMemo(() => URL.createObjectURL(new Blob([bytes as BlobPart], { type: contentType })), [bytes, contentType]);
  useEffect(() => () => URL.revokeObjectURL(url), [url]);
  return (
    <div className="attachment-viewer attachment-viewer-center">
      {isAudio
        ? <audio controls src={url} />
        : <video controls src={url} className="max-h-full max-w-full" />}
      <p className="attachment-viewer-hint">{t("reader:attachmentViewer.mediaHint")}</p>
    </div>
  );
}

function FileViewer({ spec }: { spec: AttachmentViewerSpec }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await downloadBibAttachment(spec.articleId, spec.filename, spec.attachmentKey, spec.expectedHash ?? null);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Centered>
      <FileIcon className="size-10 opacity-40" />
      <p className="max-w-xl break-all font-medium">{spec.filename}</p>
      <p className="text-xs">{[formatLabel(classifyAttachment(spec)), formatBytes(spec.fileSize), spec.contentType].filter(Boolean).join(" · ")}</p>
      <p className="max-w-md text-xs">{t("reader:attachmentViewer.noPreview")}</p>
      <button type="button" disabled={busy} onClick={() => void save()}
        className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-xs text-primary-foreground disabled:opacity-60">
        {busy ? <Loader2 className="size-3.5 animate-spin" /> : <Download className="size-3.5" />}
        {t("reader:attachmentViewer.download")}
      </button>
      {error && <p className="text-destructive">{error}</p>}
    </Centered>
  );
}

// ---------------------------------------------------------------------------
// Root
// ---------------------------------------------------------------------------

function SheetLoader({ bytes, extension }: { bytes: Uint8Array; extension: string }) {
  const [sheets, setSheets] = useState<TableSheet[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let disposed = false;
    setSheets(null);
    setError(null);
    void (async () => {
      try {
        const parsed = extension === "xls" ? await parseXls(bytes) : await parseXlsx(bytes);
        if (disposed) return;
        setSheets(parsed);
      } catch (cause) {
        if (!disposed) setError(String(cause));
      }
    })();
    return () => { disposed = true; };
  }, [bytes, extension, attempt]);
  if (error) return <ViewerError message={error} onRetry={() => setAttempt((value) => value + 1)} />;
  if (!sheets) return <Centered><Loader2 className="size-8 animate-spin" /></Centered>;
  return <TableView sheets={sheets} />;
}

export function AttachmentViewer({ spec }: { spec: AttachmentViewerSpec }) {
  const classified = classifyAttachment({ contentType: spec.contentType, filename: spec.filename, fileFormat: spec.fileFormat });
  const delimited = classified.kind === "table" && !/^(xlsx|xlsm|xls)$/.test(classified.extension);
  const needsBytes = !delimited && classified.viewable && classified.kind !== "file" && classified.kind !== "pdf";
  const { loaded, error, retry } = useAttachmentBytes(spec, needsBytes);
  const bytes = loaded?.bytes ?? null;
  const contentType = loaded?.contentType || spec.contentType || "application/octet-stream";

  const openSource = useCallback((signal: AbortSignal) =>
    openBibAttachmentPreview(spec.articleId, spec.attachmentKey, spec.expectedHash ?? null, signal),
  [spec.articleId, spec.attachmentKey, spec.expectedHash]);
  const location = { uri: `bib:${spec.articleId}/${spec.attachmentKey}`, articleId: spec.articleId,
    attachmentKey: spec.attachmentKey, contentHash: spec.expectedHash, filename: spec.filename };
  if (delimited) return <div className="flex min-h-0 flex-1 flex-col" data-context-location={JSON.stringify(location)}>
    <DelimitedFileViewer filename={spec.filename} contentType={spec.contentType} openSource={openSource} />
  </div>;
  if (classified.kind === "pdf") {
    // Should not reach here (the bibliography list routes PDFs to the reader); keep a graceful exit.
    return <Centered><FileIcon className="size-8 opacity-40" />{t("reader:attachmentViewer.pdfInReader")}</Centered>;
  }
  if (!needsBytes) return <FileViewer spec={spec} />;
  if (error) return <ViewerError message={error} onRetry={retry} />;
  if (!bytes) return <Centered><Loader2 className="size-8 animate-spin" /></Centered>;

  return <div className="flex min-h-0 flex-1 flex-col" data-context-location={JSON.stringify(location)}><LoadedFileViewer key={JSON.stringify([spec.articleId, spec.attachmentKey])}
    classified={classified} filename={spec.filename} bytes={bytes} contentType={contentType}
    location={location} fallback={<FileViewer spec={spec} />} /></div>;
}

export function DelimitedFileViewer(props: Pick<Parameters<typeof DelimitedFilePreview>[0],
  "filename" | "contentType" | "openSource">) {
  return <DelimitedFilePreview {...props}
    loading={<Centered><Loader2 className="size-8 animate-spin" /></Centered>}
    renderError={(message, retry) => <ViewerError message={message} onRetry={retry} />}
  />;
}

export function LoadedFileViewer({ classified, filename, bytes, contentType, fallback, location }: {
  location?: ContextLocation;
  classified: ClassifiedAttachment;
  filename: string;
  bytes: Uint8Array;
  contentType: string;
  fallback: ReactNode;
}) {
  switch (classified.kind) {
    case "image":
      return <ImageViewer bytes={bytes} contentType={contentType} name={filename} location={location} />;
    case "table":
      return <SheetLoader bytes={bytes} extension={classified.extension} />;
    case "media": {
      const isAudio = contentType.startsWith("audio/") || !contentType.startsWith("video/") && /^(mp3|wav|ogg|m4a|aac|flac|opus)$/.test(classified.extension);
      return <MediaViewer bytes={bytes} contentType={contentType} isAudio={isAudio} />;
    }
    case "text": {
      const truncated = bytes.length > MAX_TEXT_PREVIEW_BYTES;
      let text: Uint8Array = bytes;
      if (truncated) text = bytes.slice(0, MAX_TEXT_PREVIEW_BYTES);
      // A text-typed legacy record may still hold binary bytes; do not render them.
      const looksBinary = text.length > 0 && text.slice(0, 4096).includes(0);
      if (looksBinary) return fallback;
      try {
        return <TextViewer bytes={text} name={filename} truncated={truncated} />;
      } catch {
        return fallback;
      }
    }
    default:
      return fallback;
  }
}
