import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { bundledPdfAssets } from "@/components/pdf-assets";
import {
  ChevronLeft,
  ChevronRight,
  Download,
  FileText,
  Maximize2,
  Minus,
  Plus,
  Zap,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { saveBinaryFile } from "@/gateway";
import { locate, locateSelection, parseSynctex, type SynctexLocation, type SynctexMap } from "./synctex";
import { locateSelectedText } from "./pdf-selection";
pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

export type PdfSync = {
  path: string;
  line: number;
  range: { startLine: number; endLine: number; text: string } | null;
};
type PdfMark = { left: number; top: number; width: number; height: number };

/** Live preview: off by choice, idle, compiling, or the last draft failed. */
export type LiveState = "off" | "idle" | "running" | "failed";

// Pages are rendered once they come near the viewport and stay rendered.
const LOOKAHEAD = "150% 0px";

/** A page's distance from the top of the scrolling area, whatever its
 * positioned ancestor is. */
function topIn(scroller: HTMLElement, element: HTMLElement) {
  return (
    element.getBoundingClientRect().top -
    scroller.getBoundingClientRect().top +
    scroller.scrollTop
  );
}

function PdfPage({
  document,
  number,
  zoom,
  width,
  height,
  render,
  register,
  marks,
  persistent,
}: {
  document: pdfjs.PDFDocumentProxy;
  number: number;
  zoom: number;
  /** Page size in points; placeholders use the first page's size. */
  width: number;
  height: number;
  render: boolean;
  register: (element: HTMLDivElement | null) => void;
  marks?: PdfMark[];
  persistent: boolean;
}) {
  const { t } = useTranslation("bibliography");
  const canvas = useRef<HTMLCanvasElement>(null);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    if (!render) return;
    let alive = true;
    let task: pdfjs.RenderTask | undefined;
    setReady(false);
    void document
      .getPage(number)
      .then((page) => {
        if (!alive || !canvas.current) return;
        const viewport = page.getViewport({ scale: zoom });
        const ratio = Math.min(window.devicePixelRatio || 1, 2);
        const target = canvas.current;
        target.dataset.rendered = "false";
        target.width = viewport.width * ratio;
        target.height = viewport.height * ratio;
        target.style.width = `${viewport.width}px`;
        target.style.height = `${viewport.height}px`;
        task = page.render({
          canvasContext: target.getContext("2d")!,
          viewport,
          transform: [ratio, 0, 0, ratio, 0, 0],
        });
        return task.promise.then(() => {
          if (alive) {
            target.dataset.rendered = "true";
            setReady(true);
          }
        });
      })
      .catch(() => {
        /* A cancelled or failed render leaves the page blank; zooming retries. */
      });
    return () => {
      alive = false;
      task?.cancel();
    };
  }, [document, number, zoom, render]);
  return (
    <div
      ref={register}
      data-page={number}
      className="manuscript-page"
      style={{ width: width * zoom, height: height * zoom }}
    >
      <canvas
        ref={canvas}
        aria-label={t("manuscripts.pdf.pageAria", { page: number })}
        hidden={!ready}
      />
      {!ready && <div className="manuscript-page-pending">{number}</div>}
      {marks?.map((mark, index) => (
        <span
          key={index}
          className={persistent ? "manuscript-sync-mark is-selection" : "manuscript-sync-mark"}
          style={mark}
          aria-hidden="true"
        />
      ))}
    </div>
  );
}

export function PdfPreview({
  bytes,
  title,
  mainFile,
  synctex = null,
  sync = null,
  live = "off",
  onToggleLive,
}: {
  bytes: Uint8Array | null;
  title: string;
  /** Needed to read the SyncTeX map, whose main-file entries are unnamed. */
  mainFile?: string;
  /** The map of the build the displayed PDF came from. */
  synctex?: Uint8Array | null;
  /** Follow the source cursor or selection. */
  sync?: PdfSync | null;
  live?: LiveState;
  onToggleLive?: () => void;
}) {
  const { t } = useTranslation("bibliography");
  const preview = useRef<HTMLElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const pages = useRef(new Map<number, HTMLDivElement>());
  const [fit, setFit] = useState(true);
  const [document, setDocument] = useState<pdfjs.PDFDocumentProxy | null>(null),
    [current, setCurrent] = useState(1),
    [zoom, setZoom] = useState(1),
    [size, setSize] = useState({ width: 595, height: 842 }),
    [rendered, setRendered] = useState<ReadonlySet<number>>(new Set()),
    [map, setMap] = useState<SynctexMap | null>(null),
    [marks, setMarks] = useState<ReadonlyMap<number, PdfMark[]>>(new Map()),
    [error, setError] = useState("");
  const count = document?.numPages ?? 0;

  useEffect(() => {
    const element = preview.current;
    if (!element) return;
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey && !event.metaKey) return;
      event.preventDefault();
      if (!document || event.deltaY === 0) return;
      setFit(false);
      setZoom(current =>
        Math.max(0.2, Math.min(3, current * Math.exp(-event.deltaY * 0.002))),
      );
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, [document]);

  useEffect(() => {
    setError("");
    setDocument(null);
    setCurrent(1);
    setRendered(new Set());
    if (!bytes) return;
    let alive = true;
    const task = pdfjs.getDocument({
      data: bytes.slice(),
      verbosity: pdfjs.VerbosityLevel.ERRORS,
      // CJK text needs the character maps; without them only Latin fragments render.
      ...bundledPdfAssets,
    });
    void task.promise
      .then(async (pdf) => {
        const first = await pdf.getPage(1);
        const viewport = first.getViewport({ scale: 1 });
        if (alive) {
          setSize({ width: viewport.width, height: viewport.height });
          setDocument(pdf);
        }
      })
      .catch((error) => {
        if (alive) setError(String(error));
      });
    return () => {
      alive = false;
      void task.destroy();
    };
  }, [bytes]);

  useEffect(() => {
    setMap(null);
    if (!synctex) return;
    let alive = true;
    void parseSynctex(synctex).then((parsed) => {
      if (alive) setMap(parsed);
    });
    return () => {
      alive = false;
    };
  }, [synctex]);

  // Fit the page width to the pane; a narrower pane or a new document refits.
  useEffect(() => {
    if (!document || !fit || !scroller.current) return;
    let alive = true;
    const resize = () => {
      if (alive && scroller.current)
        setZoom(
          Math.max(
            0.2,
            Math.min(3, (scroller.current.clientWidth - 44) / size.width),
          ),
        );
    };
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(scroller.current);
    return () => {
      alive = false;
      observer.disconnect();
    };
  }, [document, size, fit]);

  // Render pages only as they approach the viewport.
  useEffect(() => {
    const root = scroller.current;
    if (!root) return;
    const observer = new IntersectionObserver(
      (entries) => {
        const entering = entries
          .filter((entry) => entry.isIntersecting)
          .map((entry) => Number((entry.target as HTMLElement).dataset.page));
        if (entering.length)
          setRendered((previous) => {
            const next = new Set(previous);
            for (const page of entering) next.add(page);
            return next.size === previous.size ? previous : next;
          });
      },
      { root, rootMargin: LOOKAHEAD },
    );
    for (const element of pages.current.values()) observer.observe(element);
    return () => observer.disconnect();
  }, [count]);

  // The page under the reading line is the one shown in the footer.
  useEffect(() => {
    const root = scroller.current;
    if (!root) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const probe = root.scrollTop + root.clientHeight * 0.28;
      let page = 1;
      for (const [number, element] of pages.current)
        if (topIn(root, element) <= probe) page = number;
      setCurrent(page);
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    update();
    root.addEventListener("scroll", schedule, { passive: true });
    return () => {
      root.removeEventListener("scroll", schedule);
      if (frame) cancelAnimationFrame(frame);
    };
  }, [count, zoom]);

  useEffect(() => {
    setMarks(new Map());
    if (!sync || !document) return;
    const root = scroller.current;
    if (!root) return;

    let current = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const show = (locations: SynctexLocation[]) => {
      if (!current) return;
      const first = locations[0];
      const element = first && pages.current.get(first.page);
      if (!element) return;

      const pageMarks = new Map<number, PdfMark[]>();
      for (const box of locations) {
        const mark = {
          left: box.x * zoom,
          top: Math.max(0, box.y - box.height) * zoom,
          width: box.width * zoom,
          height: Math.max(box.height + box.depth, 10) * zoom,
        };
        const existing = pageMarks.get(box.page);
        if (existing) existing.push(mark);
        else pageMarks.set(box.page, [mark]);
      }

      const offset = !sync.range && first.line > sync.line
        ? 0
        : Math.max(0, first.y - first.height) * zoom - root.clientHeight * 0.28;
      root.scrollTo({ top: Math.max(0, topIn(root, element) + offset), behavior: "smooth" });
      setMarks(pageMarks);
      if (!sync.range) timer = setTimeout(() => setMarks(new Map()), 1600);
    };

    if (sync.range) {
      const anchors = map ? locateSelection(map, sync.path, sync.range, mainFile ?? "") : [];
      const cursor = map && locate(map, sync.path, sync.line, mainFile ?? "");
      void locateSelectedText(document, sync.range.text, anchors.length ? anchors : cursor ? [cursor] : [])
        .then(show)
        .catch(() => {});
    } else if (map) {
      const box = locate(map, sync.path, sync.line, mainFile ?? "");
      if (box) show([{ ...box, width: Math.max(box.width, 24) }]);
    }
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [sync, map, document, zoom, mainFile]);

  const goTo = (page: number) => {
    const root = scroller.current;
    const element = pages.current.get(Math.max(1, Math.min(count, page)));
    if (root) root.scrollTo({ top: element ? topIn(root, element) : 0, behavior: "smooth" });
    else if (element) element.scrollIntoView({ behavior: "smooth" });
  };
  const download = () => {
    if (bytes)
      void saveBinaryFile(`${title}.pdf`, bytes, "application/pdf").catch(
        (error) => setError(String(error)),
      );
  };
  const liveLabel = {
    off: "manuscripts.pdf.liveOffTitle",
    idle: "manuscripts.pdf.liveOnTitle",
    running: "manuscripts.pdf.liveRunningTitle",
    failed: "manuscripts.pdf.liveFailedTitle",
  }[live];
  return (
    <section ref={preview} className="manuscript-preview" aria-label={t("manuscripts.pdf.sectionAria")}>
      <div className="manuscript-pane-heading">
        <span>
          <FileText size={14} /> {t("manuscripts.pdf.heading")}
        </span>
        <div className="manuscript-inline">
          {onToggleLive && (
            <Button
              variant="ghost"
              size="icon-xs"
              className={`manuscript-live-toggle is-${live}`}
              aria-pressed={live !== "off"}
              title={t(liveLabel)}
              aria-label={t(liveLabel)}
              onClick={onToggleLive}
            >
              <Zap />
            </Button>
          )}
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label={t("manuscripts.pdf.fitAria")}
            title={t("manuscripts.pdf.fitTitle")}
            onClick={() => setFit(true)}
          >
            <Maximize2 />
          </Button>
          <Button
            variant="ghost"
            size="icon-xs"
            title={t("manuscripts.pdf.zoomOutTitle")}
            aria-label={t("manuscripts.pdf.zoomOutAria")}
            onClick={() => {
              setFit(false);
              setZoom(Math.max(0.2, zoom - 0.1));
            }}
          >
            <Minus />
          </Button>
          <span>{Math.round(zoom * 100)}%</span>
          <Button
            variant="ghost"
            size="icon-xs"
            title={t("manuscripts.pdf.zoomInTitle")}
            aria-label={t("manuscripts.pdf.zoomInAria")}
            onClick={() => {
              setFit(false);
              setZoom(Math.min(3, zoom + 0.1));
            }}
          >
            <Plus />
          </Button>
          <Button
            variant="ghost"
            size="icon-xs"
            title={t("manuscripts.pdf.downloadTitle")}
            aria-label={t("manuscripts.pdf.downloadAria")}
            disabled={!bytes}
            onClick={download}
          >
            <Download />
          </Button>
        </div>
      </div>
      {error && (
        <p role="alert" className="manuscript-error">
          {error}
        </p>
      )}
      {document ? (
        <>
          <div ref={scroller} className="manuscript-paper-scroll">
            {Array.from({ length: count }, (_, index) => index + 1).map((number) => (
              <PdfPage
                key={number}
                document={document}
                number={number}
                zoom={zoom}
                width={size.width}
                height={size.height}
                render={rendered.has(number)}
                register={(element) => {
                  if (element) pages.current.set(number, element);
                  else pages.current.delete(number);
                }}
                marks={marks.get(number)}
                persistent={Boolean(sync?.range)}
              />
            ))}
          </div>
          <div className="manuscript-pagination">
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label={t("manuscripts.pdf.prevAria")}
              disabled={current <= 1}
              onClick={() => goTo(current - 1)}
            >
              <ChevronLeft />
            </Button>
            <span>
              {current} / {count}
            </span>
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label={t("manuscripts.pdf.nextAria")}
              disabled={current >= count}
              onClick={() => goTo(current + 1)}
            >
              <ChevronRight />
            </Button>
          </div>
        </>
      ) : (
        <div className="manuscript-preview-empty">
          <FileText size={36} strokeWidth={1} />
          <h3>{t("manuscripts.pdf.emptyTitle")}</h3>
          <p>{t("manuscripts.pdf.emptyBody")}</p>
          <small>Tectonic · XeTeX / BibTeX</small>
        </div>
      )}
    </section>
  );
}
