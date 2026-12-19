import { acpFileLocation } from "./acp-file-context";
import { openSelectionAssistant, readContextImage, supportsContextImage, useContextBasket, type ContextResource } from "@/features/context";
import { useCallback, useEffect, useLayoutEffect, useReducer, useRef, useState, type PointerEvent, type ReactNode } from "react";
import {
  ArrowUpRight, Circle, Eraser, GripVertical, Hand, Highlighter, MessageSquarePlus, Minus, Pencil,
  Plus, Redo2, Square, Trash2, Type, Undo2,
} from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Popover, PopoverContent } from "@/components/ui/popover";
import { Button } from "@/components/ui/button";
import { drawMarks, hitMark, type ImageSize, type Mark, type Point } from "./image-markup";

const DEFAULT_TOOLBAR_POSITION = { x: 50, y: 100 };

const TOOLS = {
  pen: Pencil, highlight: Highlighter, arrow: ArrowUpRight, rectangle: Square,
  ellipse: Circle, text: Type, eraser: Eraser,
};
type Tool = keyof typeof TOOLS;
type Mode = "grab" | "annotate" | "draw";
type History = { before: Mark[][]; marks: Mark[]; after: Mark[][] };

function updateHistory(history: History, action: Mark[] | "undo" | "redo"): History {
  const { before, marks, after } = history;
  if (action === "undo") {
    const previous = before.at(-1);
    return previous ? { before: before.slice(0, -1), marks: previous, after: [marks, ...after] } : history;
  }
  if (action === "redo") {
    const next = after[0];
    return next ? { before: [...before, marks], marks: next, after: after.slice(1) } : history;
  }
  return { before: [...before.slice(-49), marks], marks: action, after: [] };
}

function clampPercent(value: number) {
  return Math.min(100, Math.max(0, value));
}

type Gesture =
  | { pointer: number; pan: Point; scroll: Point }
  | { pointer: number; mark: Mark };

export function AcpWorkspaceImage({
  path, workspaceId, bytes, contentType, renderHeader, onCloseStateChange,
}: {
  path: string;
  workspaceId: string;
  bytes: Uint8Array<ArrayBuffer>;
  contentType: string;
  renderHeader: (controls: ReactNode) => ReactNode;
  onCloseStateChange: (dirty: boolean, saving: boolean) => void;
}) {
  const { t } = useTranslation("acp", { keyPrefix: "image" });
  const basket = useContextBasket();
  const { t: contextText } = useTranslation("context");
  const [source, setSource] = useState("");
  const [failed, setFailed] = useState(false);
  const [natural, setNatural] = useState<ImageSize>();
  const [viewport, setViewport] = useState<ImageSize>({ width: 0, height: 0 });
  const [zoom, setZoom] = useState<number | null>(null);
  const [mode, setMode] = useState<Mode>("grab");
  const [tool, setTool] = useState<Tool>("pen");
  const [color, setColor] = useState("#ff5656");
  const [{ before, marks, after }, edit] = useReducer(updateHistory, { before: [], marks: [], after: [] });
  const [preview, setPreview] = useState<Mark>();
  const [editor, setEditor] = useState<{ mark: Mark; index?: number; anchor: Point }>();
  const [toolbarPosition, setToolbarPosition] = useState(DEFAULT_TOOLBAR_POSITION);
  const [collecting, setCollecting] = useState(false);
  const textInput = useRef<HTMLTextAreaElement>(null);
  const anchor = useRef<HTMLSpanElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const image = useRef<HTMLImageElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const overlay = useRef<HTMLCanvasElement>(null);
  const gesture = useRef<Gesture | null>(null);
  const toolbarBounds = useRef<HTMLDivElement>(null);
  const toolbar = useRef<HTMLDivElement>(null);
  const toolbarDrag = useRef<{ pointer: number; offset: Point } | null>(null);

  useEffect(() => {
    const url = URL.createObjectURL(new Blob([bytes], { type: contentType }));
    setSource(url);
    return () => URL.revokeObjectURL(url);
  }, [bytes, contentType]);
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const measure = () => setViewport({ width: element.clientWidth, height: element.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    onCloseStateChange(Boolean(marks.length || editor?.mark.text?.trim()), false);
    return () => onCloseStateChange(false, false);
  }, [marks.length, editor, onCloseStateChange]);

  // Bound the drawing buffer independently of the displayed zoom.
  const ratio = natural ? Math.min(1, 2048 / Math.max(natural.width, natural.height)) : 1;
  const width = natural ? Math.max(1, Math.round(natural.width * ratio)) : 1;
  const height = natural ? Math.max(1, Math.round(natural.height * ratio)) : 1;
  const fit = natural ? Math.min(1, Math.max(1, viewport.width - 32) / natural.width, Math.max(1, viewport.height - 32) / natural.height) : 1;
  const scale = zoom ?? fit;
  const changeZoom = useCallback((factor: number) => {
    setZoom(current => Math.max(Math.min(fit, 0.05), Math.min(8, (current ?? fit) * factor)));
  }, [fit]);

  useEffect(() => {
    const element = scroller.current;
    if (!element) return;

    function onWheel(event: WheelEvent) {
      if (!event.ctrlKey) return;
      event.preventDefault();
      if (natural && event.deltaY !== 0) {
        changeZoom(event.deltaY < 0 ? 1.25 : 1 / 1.25);
      }
    }

    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, [changeZoom, natural]);

  useLayoutEffect(() => {
    const ctx = overlay.current?.getContext("2d");
    if (!ctx || !natural) return;
    ctx.clearRect(0, 0, width, height);
    const visible = [...marks];
    if (preview) visible.push(preview);
    if (editor) visible[editor.index ?? visible.length] = editor.mark;
    drawMarks(ctx, visible, { width, height }, editor?.mark);
  }, [natural, width, height, marks, preview, editor]);

  function point(event: PointerEvent<HTMLCanvasElement>): Point {
    const bounds = event.currentTarget.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(width, (event.clientX - bounds.left) / bounds.width * width)),
      y: Math.max(0, Math.min(height, (event.clientY - bounds.top) / bounds.height * height)),
    };
  }

  function start(event: PointerEvent<HTMLCanvasElement>) {
    if (event.button !== 0 || !event.isPrimary || editor || gesture.current) return;
    const position = point(event);
    const ctx = event.currentTarget.getContext("2d");
    const scroll = scroller.current;
    const erasing = mode === "draw" && tool === "eraser";
    const index = ctx ? hitMark(ctx, marks, position, { width, height }) : -1;
    if (erasing) {
      if (index >= 0) edit(marks.filter((_, i) => i !== index));
      return;
    }
    if (index >= 0 && (mode !== "draw" || tool === "text")) {
      setEditor({ mark: marks[index], index, anchor: position });
      return;
    }
    if (mode === "grab") {
      if (!scroll) return;
      gesture.current = {
        pointer: event.pointerId, pan: { x: event.clientX, y: event.clientY },
        scroll: { x: scroll.scrollLeft, y: scroll.scrollTop },
      };
    } else if (mode === "annotate" || tool === "text") {
      const kind = mode === "annotate" ? "note" : "text";
      const number = kind === "note" ? Math.max(0, ...marks.map(mark => mark.number ?? 0)) + 1 : undefined;
      setEditor({ anchor: position, mark: { kind, points: [position], color, number, text: "" } });
      return;
    } else if (tool !== "eraser") {
      const mark = { kind: tool, points: [position], color };
      gesture.current = { pointer: event.pointerId, mark };
      setPreview(mark);
    }
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function move(event: PointerEvent<HTMLCanvasElement>) {
    const active = gesture.current;
    if (active?.pointer !== event.pointerId) return;
    if ("pan" in active) {
      scroller.current?.scrollTo(active.scroll.x + active.pan.x - event.clientX, active.scroll.y + active.pan.y - event.clientY);
    } else {
      const mark = extend(active.mark, point(event));
      active.mark = mark;
      setPreview(mark);
    }
  }

  function extend(mark: Mark, position: Point): Mark {
    const freehand = mark.kind === "pen" || mark.kind === "highlight";
    const last = mark.points.at(-1)!;
    if (freehand && Math.hypot(last.x - position.x, last.y - position.y) < 0.75) return mark;
    return { ...mark, points: [...(freehand ? mark.points : mark.points.slice(0, 1)), position] };
  }

  function finish(event: PointerEvent<HTMLCanvasElement>, commit: boolean) {
    const active = gesture.current;
    if (active?.pointer !== event.pointerId) return;
    gesture.current = null;
    setPreview(undefined);
    if (commit && "mark" in active) {
      const mark = extend(active.mark, point(event));
      edit([...marks, mark]);
    }
  }

  function snapshot() {
    if (!image.current || !natural) throw new Error(t("loadFailed"));
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error(t("exportFailed"));
    ctx.drawImage(image.current, 0, 0, width, height);
    drawMarks(ctx, marks, { width, height });
    return canvas;
  }

  async function collect(target?: HTMLElement) {
    setCollecting(true);
    try {
      const original = !marks.length && supportsContextImage(contentType);
      const content = original ? await readContextImage(new Blob([bytes], { type: contentType })) : snapshot().toDataURL("image/png");
      if (content === "data:,") throw new Error(t("exportFailed"));
      const resource: ContextResource = {
        kind: "image", id: crypto.randomUUID(), title: path.split("/").pop() ?? path,
        scope: original && natural ? `${natural.width} × ${natural.height}` : `${width} × ${height}`, source: `acp:${workspaceId}/${path}`,
        location: { ...acpFileLocation(workspaceId, path), originalSize: natural, markupCanvas: { width, height }, marks },
        content,
        description: marks.filter(mark => mark.text).map(mark =>
          mark.kind === "note" ? `${mark.number}. ${mark.text}` : mark.text).join("\n"),
      };
      const owner = root.current;
      if (target && owner) {
        openSelectionAssistant({ owner, resource, anchor: () => target.isConnected ? target.getBoundingClientRect() : null });
      } else if (!target) {
        basket?.add(resource);
        toast.success(contextText("tray.collected"));
      }
    } catch {
      toast.error(t("exportFailed"));
    } finally {
      setCollecting(false);
    }
  }

  async function copy() {
    try {
      const canvas = snapshot();
      await navigator.clipboard.write([new ClipboardItem({
        "image/png": new Promise<Blob>((resolve, reject) =>
          canvas.toBlob(blob => blob ? resolve(blob) : reject(new Error(t("exportFailed"))), "image/png")),
      })]);
      toast.success(t("copied"));
    } catch {
      toast.error(t("copyFailed"));
    }
  }

  function startToolbarDrag(event: PointerEvent<HTMLButtonElement>) {
    const bounds = toolbar.current?.getBoundingClientRect();
    if (!bounds || !event.isPrimary || event.button !== 0) return;
    toolbarDrag.current = {
      pointer: event.pointerId,
      offset: { x: event.clientX - bounds.left, y: event.clientY - bounds.top },
    };
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function moveToolbar(event: PointerEvent<HTMLButtonElement>) {
    const drag = toolbarDrag.current;
    const bounds = toolbarBounds.current?.getBoundingClientRect();
    const bar = toolbar.current?.getBoundingClientRect();
    if (drag?.pointer !== event.pointerId || !bounds || !bar) return;
    const freeWidth = bounds.width - bar.width;
    const freeHeight = bounds.height - bar.height;
    setToolbarPosition(current => ({
      x: freeWidth > 0 ? clampPercent((event.clientX - bounds.left - drag.offset.x) / freeWidth * 100) : current.x,
      y: freeHeight > 0 ? clampPercent((event.clientY - bounds.top - drag.offset.y) / freeHeight * 100) : current.y,
    }));
  }

  function stopToolbarDrag(event: PointerEvent<HTMLButtonElement>) {
    if (toolbarDrag.current?.pointer === event.pointerId) toolbarDrag.current = null;
  }

  function toolButton(label: string, Icon: typeof Hand, action: () => void, options: { pressed?: boolean; disabled?: boolean } = {}) {
    return <Button key={label} size="icon-sm" variant={options.pressed ? "secondary" : "ghost"}
      aria-label={label} aria-pressed={options.pressed} title={label} disabled={options.disabled} onClick={action}><Icon /></Button>;
  }

  return (
    <div ref={root} className="flex min-h-0 flex-1 flex-col" data-testid="acp-workspace-image"
      onKeyDown={event => {
        if (event.target instanceof HTMLElement && event.target.closest("input,textarea,select")) return;
        if (editor || !(event.ctrlKey || event.metaKey) || event.altKey || event.key.toLowerCase() !== "z") return;
        event.preventDefault();
        edit(event.shiftKey ? "redo" : "undo");
      }}>
      {renderHeader(<div className="flex min-w-0 items-center gap-1 overflow-x-auto whitespace-nowrap [scrollbar-width:none]">
        {toolButton(t("zoomOut"), Minus, () => changeZoom(1 / 1.25), { disabled: !natural })}
        <output className="min-w-12 text-center text-xs tabular-nums">{Math.round(scale * 100)}%</output>
        {toolButton(t("zoomIn"), Plus, () => changeZoom(1.25), { disabled: !natural })}
        <Button size="sm" variant="ghost" disabled={!natural} onClick={() => setZoom(null)}>{t("fit")}</Button>
        <Button size="sm" variant="ghost" disabled={!natural} onClick={() => setZoom(1)}>100%</Button>
        {natural && <span className="mx-1 shrink-0 text-xs tabular-nums text-muted-foreground">{natural.width} × {natural.height}</span>}
      </div>)}

      <div className="relative flex min-h-0 flex-1 flex-col">
        <div className="min-h-0 flex-1 overflow-auto overscroll-contain bg-muted/35" ref={scroller} tabIndex={0} aria-label={t("viewport")}>
          {failed ? <p role="alert" className="p-4 text-destructive">{t("loadFailed")}</p> : (
            <div className="grid min-h-full min-w-full w-max place-items-center p-4">
              <div className="relative shrink-0" style={natural ? { width: natural.width * scale, height: natural.height * scale } : undefined}>
                {source && <img ref={image} src={source} alt={path} draggable={false}
                  className={natural ? "block size-full select-none" : "invisible absolute size-px"}
                  onLoad={event => {
                    const { naturalWidth, naturalHeight } = event.currentTarget;
                    if (!naturalWidth || !naturalHeight) setFailed(true);
                    else setNatural({ width: naturalWidth, height: naturalHeight });
                  }} onError={() => setFailed(true)} />}
                {editor && <span ref={anchor} className="pointer-events-none absolute size-px"
                  style={{ left: editor.anchor.x / width * 100 + "%", top: editor.anchor.y / height * 100 + "%" }} />}
                {natural && <canvas ref={overlay} width={width} height={height} aria-hidden="true" data-testid="image-markup-canvas"
                  className={`absolute inset-0 size-full touch-none ${mode === "grab" ? "cursor-grab active:cursor-grabbing" : "cursor-crosshair"}`}
                  onPointerDown={start} onPointerMove={move} onPointerUp={event => finish(event, true)}
                  onPointerCancel={event => finish(event, false)} onLostPointerCapture={event => finish(event, false)} />}
              </div>
            </div>
          )}
        </div>
        <div className="pointer-events-none absolute inset-3 z-10" ref={toolbarBounds}>
          <div ref={toolbar} role="group" aria-label={t("toolbar")}
            className="pointer-events-auto absolute flex max-h-full w-max max-w-full flex-wrap items-center gap-1 overflow-auto rounded-xl border bg-popover p-1 text-popover-foreground shadow-lg"
            style={{
              left: `${toolbarPosition.x}%`,
              top: `${toolbarPosition.y}%`,
              transform: `translate(-${toolbarPosition.x}%, -${toolbarPosition.y}%)`,
            }}>
            <button type="button" aria-label={t("moveToolbar")} title={t("moveToolbar")}
              className="inline-flex size-7 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring active:cursor-grabbing"
              onPointerDown={startToolbarDrag} onPointerMove={moveToolbar}
              onPointerUp={stopToolbarDrag} onPointerCancel={stopToolbarDrag} onLostPointerCapture={stopToolbarDrag}
              onDoubleClick={() => setToolbarPosition(DEFAULT_TOOLBAR_POSITION)}
              onKeyDown={event => {
                const step = event.shiftKey ? 20 : 5;
                switch (event.key) {
                  case "ArrowLeft": setToolbarPosition(({ x, y }) => ({ x: clampPercent(x - step), y })); break;
                  case "ArrowRight": setToolbarPosition(({ x, y }) => ({ x: clampPercent(x + step), y })); break;
                  case "ArrowUp": setToolbarPosition(({ x, y }) => ({ x, y: clampPercent(y - step) })); break;
                  case "ArrowDown": setToolbarPosition(({ x, y }) => ({ x, y: clampPercent(y + step) })); break;
                  case "Home": setToolbarPosition(DEFAULT_TOOLBAR_POSITION); break;
                  default: return;
                }
                event.preventDefault();
                event.stopPropagation();
              }}>
              <GripVertical className="size-4" aria-hidden="true" />
            </button>
            {([["grab", Hand], ["annotate", MessageSquarePlus], ["draw", Pencil]] as const).map(([item, Icon]) =>
              <Button key={item} size="sm" variant={mode === item ? "secondary" : "ghost"} aria-pressed={mode === item}
                disabled={!natural || Boolean(editor)} onClick={() => setMode(item)}><Icon />{t(item)}</Button>)}
            {mode === "draw" && (Object.entries(TOOLS) as [Tool, typeof Hand][]).map(([item, Icon]) =>
              toolButton(t(item), Icon, () => setTool(item), { pressed: tool === item, disabled: Boolean(editor) }))}
            {mode !== "grab" && <input type="color" className="size-7 rounded border bg-background p-0.5"
              aria-label={t("color")} title={t("color")} value={color} onChange={event => setColor(event.target.value)} />}
            <div className="mx-1 h-5 border-l" />
            {toolButton(t("undo"), Undo2, () => edit("undo"), { disabled: !before.length || Boolean(editor) })}
            {toolButton(t("redo"), Redo2, () => edit("redo"), { disabled: !after.length || Boolean(editor) })}
            {toolButton(t("clear"), Trash2, () => edit([]), { disabled: !marks.length || Boolean(editor) })}
            <Button size="sm" variant="outline" disabled={!marks.length || Boolean(editor || preview)} onClick={() => void copy()}>{t("copy")}</Button>
            <Button size="sm" variant="outline" disabled={!basket || !natural || collecting || Boolean(editor || preview)} onClick={() => void collect()}>{contextText("tray.add")}</Button>
            <Button size="sm" variant="outline" data-selection-assistant-trigger disabled={!natural || collecting || Boolean(editor || preview)}
              onClick={event => void collect(event.currentTarget)}>{contextText("assistant.modeAsk")}</Button>
          </div>
        </div>
      </div>

      {editor && <Popover open onOpenChange={open => { if (!open) setEditor(undefined); }}>
        <PopoverContent container={root.current} anchor={anchor} initialFocus={editor.mark.text !== undefined ? textInput : true} sideOffset={16} aria-label={t(editor.mark.kind === "note" ? "annotate" : editor.mark.kind)}>
          <form className="flex flex-col gap-2" onSubmit={event => {
            event.preventDefault();
            const mark = { ...editor.mark, text: editor.mark.text?.trim() };
            if (mark.text === "") return;
            if (editor.index === undefined) edit([...marks, mark]);
            else if (mark.text !== marks[editor.index].text || mark.color !== marks[editor.index].color) {
              edit(marks.map((item, index) => index === editor.index ? mark : item));
            }
            setEditor(undefined);
          }}>
            <div className="flex items-center gap-2">
              <input type="color" className="size-6 rounded border bg-background p-0.5" aria-label={t("color")}
                value={editor.mark.color} onChange={event => setEditor({ ...editor, mark: { ...editor.mark, color: event.target.value } })} />
              <span className="font-medium">{t(editor.mark.kind === "note" ? "annotate" : editor.mark.kind)} {editor.mark.number}</span>
              {editor.index !== undefined && <Button className="ml-auto" type="button" variant="ghost" size="icon-sm"
                aria-label={t("deleteMark")} title={t("deleteMark")} onClick={() => {
                  edit(marks.filter((_, index) => index !== editor.index));
                  setEditor(undefined);
                }}><Trash2 /></Button>}
            </div>
            {editor.mark.text !== undefined && <textarea ref={textInput} rows={editor.mark.kind === "note" ? 3 : 1}
              aria-label={t(editor.mark.kind === "note" ? "noteText" : "labelText")}
              placeholder={t(editor.mark.kind === "note" ? "noteText" : "labelText")}
              className="resize-y rounded-md border bg-background px-2 py-1.5 text-sm"
              maxLength={editor.mark.kind === "note" ? 2000 : 160}
              onKeyDown={event => {
                if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  event.currentTarget.form?.requestSubmit();
                }
              }}
              value={editor.mark.text} onChange={event => setEditor({ ...editor, mark: { ...editor.mark, text: event.target.value } })} />}
            <div className="flex justify-end gap-2">
              <Button type="button" size="sm" variant="ghost" onClick={() => setEditor(undefined)}>{t("cancel")}</Button>
              <Button type="submit" size="sm" disabled={editor.mark.text?.trim() === ""}>{t("apply")}</Button>
            </div>
          </form>
        </PopoverContent>
      </Popover>}
    </div>
  );
}
